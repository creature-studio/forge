//! Replayable @all coordination. Only explicit recipient responses count.
//! A timeout yields the floor but cannot supply consent to start work.
use super::{Entry, Kind};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

// A lexical workspace-relative claim. Never resolve files during log replay.
fn write_path(reference: &str) -> Option<String> {
    let path = reference.strip_prefix("write:")?.replace('\\', "/");
    if path.starts_with('/') || path.contains(':') {
        return None;
    }
    let mut parts = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => continue,
            ".." => return None,
            _ => parts.push(part),
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

const TURN_MS: u64 = 120_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Phase {
    Consult,
    Review,
    Work,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Claim {
    pub seq: u64,
    pub at: u64,
    pub phase: Phase,
}

#[derive(Debug, PartialEq)]
enum Response {
    Discussion,
    Review,
    Work,
    Pass,
}

#[derive(Debug)]
pub struct Round {
    pub post: Entry,
    responses: Vec<(usize, Response, Entry)>,
    start: u64,
    next: usize,
}

impl Round {
    /// A newer human message supersedes the pending round. Never reinterpret
    /// older posts that happened to mention all members as coordinated sends.
    pub fn observe(current: &mut Option<Self>, entry: &Entry) -> bool {
        if entry.is_user_message() {
            *current = entry.is_broadcast().then(|| Self {
                post: entry.clone(),
                responses: vec![],
                start: entry.at,
                next: 0,
            });
            return true;
        }
        let Some(round) = current else { return false };
        let index = round.turn(entry.at);
        if round.post.to.get(index).is_none_or(|t| t.id != entry.from) {
            return false;
        }
        let response = if entry.kind == Kind::Reply && entry.re == Some(round.post.seq) {
            Response::Discussion
        } else if entry.kind == Kind::Post
            && entry.tag.as_deref() == Some("intent")
            && entry.to.is_empty()
            && entry.re.is_none()
            && entry.refs.len() >= 2
            && entry.refs[0] == format!("#{}", round.post.seq)
        {
            match entry.refs[1].as_str() {
                "plan:review" if entry.refs.len() == 2 => Response::Review,
                "plan:work" if entry.refs[2..].iter().all(|r| write_path(r).is_some()) => {
                    Response::Work
                }
                "plan:pass" if entry.refs.len() == 2 => Response::Pass,
                _ => return false,
            }
        } else {
            return false;
        };
        round.responses.push((index, response, entry.clone()));
        round.start = entry.at;
        round.next = index + 1;
        true
    }

    fn turn(&self, now: u64) -> usize {
        self.next
            .saturating_add((now.saturating_sub(self.start) / TURN_MS) as usize)
    }

    pub fn responses(&self) -> impl Iterator<Item = &Entry> {
        self.responses.iter().map(|(_, _, e)| e)
    }

    // Both the chat card and final delivery use the same decision. Compare
    // declarations across authors only. Similar prose is not proof of overlap.
    fn work_check(&self) -> Result<(), String> {
        let mut owners = BTreeMap::new();
        for (_, response, entry) in &self.responses {
            match response {
                Response::Pass => continue,
                Response::Work => {}
                _ => return Err("Mixed intentions".into()),
            }
            let scope = entry.text.split_whitespace().collect::<Vec<_>>().join(" ");
            let keys = std::iter::once(("scope", scope.to_lowercase())).chain(
                entry
                    .refs
                    .iter()
                    .skip(2)
                    .filter_map(|r| write_path(r))
                    .map(|p| ("file", p)),
            );
            for key in keys {
                if let Some(previous) = owners.insert(key, entry.seq) {
                    if previous != entry.seq {
                        return Err(format!("Scope conflict #{previous} and #{}", entry.seq));
                    }
                }
            }
        }
        Ok(())
    }

    pub fn phase(&self, member: &str, now: u64) -> Option<Claim> {
        let index = self.post.to.iter().position(|t| t.id == member)?;
        let phase = if self.turn(now) == index {
            Phase::Consult
        } else {
            if self.responses.len() != self.post.to.len()
                || now.saturating_sub(self.start) >= TURN_MS
            {
                return None;
            }
            match self.responses[index].1 {
                Response::Work if self.work_check().is_ok() => Phase::Work,
                Response::Review => Phase::Review,
                _ => return None,
            }
        };
        Some(Claim {
            seq: self.post.seq,
            at: self.post.at,
            phase,
        })
    }

    pub fn waiting(&self, now: u64) -> Option<&str> {
        self.post.to.get(self.turn(now)).map(|t| t.id.as_str())
    }

    pub fn summary(&self, now: u64) -> String {
        let total = self.post.to.len();
        let count = self.responses.len();
        let status = if let Some(target) = self.post.to.get(self.turn(now)) {
            format!("Awaiting {}", target.name)
        } else if count < total {
            "Incomplete · no work notice".into()
        } else if self.responses.iter().any(|(_, r, _)| *r == Response::Work) {
            match self.work_check() {
                Ok(()) => "Work scopes declared".into(),
                Err(reason) => format!("{reason} · no work notice"),
            }
        } else if self
            .responses
            .iter()
            .any(|(_, r, _)| *r == Response::Review)
        {
            "Read-only review".into()
        } else {
            "Discussion".into()
        };
        format!("{count}/{total} responses · {status}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::group_space::Target;

    #[test]
    fn replay_checks_scope_and_file_claims_across_members() {
        let post = Entry {
            seq: 1,
            at: 1,
            from: "@user".into(),
            name: "User".into(),
            kind: Kind::Post,
            to: ["a", "b"]
                .map(|id| Target {
                    id: id.into(),
                    name: id.into(),
                })
                .to_vec(),
            re: None,
            tag: Some("coordinate".into()),
            refs: vec![],
            key: None,
            wake: true,
            text: "@all implement".into(),
        };
        let mut a = post.clone();
        a.from = "a".into();
        a.seq = 2;
        a.to.clear();
        a.tag = Some("intent".into());
        a.text = "Cache layer".into();
        a.refs = [
            "#1",
            "plan:work",
            "write:src/cache.rs",
            "write:./src/cache.rs",
        ]
        .map(String::from)
        .to_vec();
        for (scope, path, status, allow) in [
            (
                "cache   LAYER",
                "write:tests.rs",
                "Scope conflict #2 and #3",
                false,
            ),
            (
                "tests",
                r"write:.\src\cache.rs",
                "Scope conflict #2 and #3",
                false,
            ),
            (
                "tests",
                "write:src//cache.rs",
                "Scope conflict #2 and #3",
                false,
            ),
            ("tests", "write:../cache.rs", "Awaiting b", false),
            ("tests", "plan:pass", "Awaiting b", false),
            (
                "tests",
                "write:tests/cache.rs",
                "Work scopes declared",
                true,
            ),
        ] {
            let mut b = a.clone();
            b.from = "b".into();
            b.seq = 3;
            b.text = scope.into();
            b.refs.truncate(2);
            b.refs.push(path.into());
            let mut round = None;
            for entry in [&post, &a, &b] {
                Round::observe(&mut round, entry);
            }
            let round = round.unwrap();
            assert!(round.summary(2).contains(status), "{path}");
            for member in ["a", "b"] {
                assert_eq!(
                    round
                        .phase(member, 2)
                        .is_some_and(|c| c.phase == Phase::Work),
                    allow
                );
            }
        }
    }
}
