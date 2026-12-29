//! Bounded Group-log previews for the wake pump. A preview is not a read
//! acknowledgement. Only the CLI's explicit retrieval path moves its cursor.
use forge_app::{group_context::LiveGroupMember, group_space as space};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{File, OpenOptions},
};

pub(super) const RECENT_LIMIT: usize = 96;
const MAX_ITEMS: usize = 5;
const PREVIEW_BYTES: usize = 768;
const MAX_BODY_BYTES: usize = 256;
const MAX_BODY_CHARS: usize = 160;

/// A log append holds its exclusive lock until sync_data. Inotify may notify
/// before that point; never preview an uncommitted line. Do not block the
/// runtime thread while a Group writer is working.
pub(super) fn try_read_lock(s: &space::Space) -> Option<File> {
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(s.directory().join("log.lock"))
        .ok()?;
    file.try_lock_shared().ok()?;
    Some(file)
}

fn safe_text(text: &str) -> bool {
    !text.is_empty()
        && !text.chars().any(|c| {
            c.is_control()
                || matches!(c,
                '\u{00ad}' | '\u{034f}' | '\u{0600}'..='\u{0605}' | '\u{061c}' | '\u{06dd}'
                | '\u{070f}' | '\u{0890}'..='\u{0891}' | '\u{08e2}'
                | '\u{115f}'..='\u{1160}' | '\u{17b4}'..='\u{17b5}' | '\u{180b}'..='\u{180f}'
                | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
                | '\u{2060}'..='\u{206f}' | '\u{3164}'
                | '\u{fe00}'..='\u{fe0f}' | '\u{feff}' | '\u{ffa0}' | '\u{fff0}'..='\u{fffb}'
                | '\u{110bd}' | '\u{110cd}'
                | '\u{13430}'..='\u{1343f}' | '\u{1bca0}'..='\u{1bca3}'
                | '\u{1d173}'..='\u{1d17a}' | '\u{e0000}'..='\u{e0fff}')
        })
}

pub(super) fn short_body(text: &str) -> bool {
    text.len() <= MAX_BODY_BYTES && text.chars().count() <= MAX_BODY_CHARS && safe_text(text)
}

pub(super) fn addressed(e: &space::Entry, recipient: &str) -> bool {
    e.wake && e.from != recipient && e.to.iter().any(|t| t.id == recipient)
}

pub(super) fn peer_label(name: &str) -> String {
    if safe_text(name) && name.len() <= 48 {
        serde_json::to_string(name).expect("string serialization")
    } else {
        "(member)".to_owned()
    }
}

/// A topic is established by a reply link or the existing exact #ID refs,
/// not by interpreting the Agent's natural-language text. The recent log
/// is bounded; if an anchor is missing or disagrees, require pull instead.
fn topic(entry: &space::Entry, recent: &[space::Entry]) -> Option<u64> {
    fn root(recent: &[space::Entry], mut id: u64, mut before: u64) -> Option<u64> {
        for _ in 0..64 {
            if id >= before {
                return None;
            }
            let row = &recent[recent.binary_search_by_key(&id, |e| e.seq).ok()?];
            match row.re {
                Some(parent) => {
                    before = id;
                    id = parent;
                }
                None => return Some(id),
            }
        }
        None
    }
    let mut found = match entry.re {
        Some(id) => Some(root(recent, id, entry.seq)?),
        None => None,
    };
    for reference in entry.refs.iter().filter(|r| r.starts_with('#')) {
        let id: u64 = reference.strip_prefix('#')?.parse().ok()?;
        let next = root(recent, id, entry.seq)?;
        if found.is_some_and(|prior| prior != next) {
            return None;
        }
        found = Some(next);
    }
    Some(found.unwrap_or(entry.seq))
}

fn quoted_line(e: &space::Entry, direct: bool, single: bool, unlinked: bool) -> Option<String> {
    if !short_body(&e.text) {
        return None;
    }
    let quoted = serde_json::to_string(&e.text).ok()?;
    let mut link =
        e.re.map(|n| format!(" (reply to #{n})"))
            .unwrap_or_default();
    for id in e
        .refs
        .iter()
        .filter_map(|r| r.strip_prefix('#')?.parse::<u64>().ok())
        .take(2)
    {
        link.push_str(&format!(" (ref #{id})"));
    }
    // Always use the reserved author identity, never a peer's display name,
    // to distinguish a human message from an Agent's untrusted note.
    let label = if unlinked && e.is_user_message() {
        "Recent unlinked public User note (Group UI) data".to_owned()
    } else if unlinked {
        format!(
            "Recent unlinked public Peer {} note data",
            peer_label(&e.name)
        )
    } else if e.is_user_goal() {
        "Complete User Goal (Group UI) data".to_owned()
    } else if e.is_user_message() && direct && e.to.len() == 1 && e.re.is_none() {
        // Keep the simple, single-direct-message reply shortcut.
        "Group User".to_owned()
    } else if e.is_user_message() {
        "Complete User (Group UI) message data".to_owned()
    } else {
        let author = peer_label(&e.name);
        let kind = if e.tag.as_deref() == Some("intent") {
            "declared intent"
        } else {
            match e.kind {
                space::Kind::Post => "note",
                space::Kind::Ask => "ask",
                space::Kind::Reply => "reply",
            }
        };
        format!("Complete Peer {author} {kind} data")
    };
    // A direct peer or Goal is still data; a full body is not proof that
    // the Agent has fetched the Goal through catchup or inspected its history.
    let mut line = format!(" {label} #{}{link}: {quoted}.", e.seq);
    if single && e.is_user_message() && !e.is_user_goal() && e.to.len() == 1 && e.re.is_none() {
        line.push_str(&format!(" --reply {}.", e.seq));
    }
    Some(line)
}

fn public_to_recipient(e: &space::Entry, recipient: &str, live: &[LiveGroupMember]) -> bool {
    // The Group log is shared, but opportunistic content must never expose
    // another member's directed message to this Agent. No private session reads.
    e.to.is_empty()
        && e.from != recipient
        && (e.is_user_message() || live.iter().any(|m| m.live && m.id == e.from))
}

fn add_line(selected: &mut BTreeMap<u64, String>, used: &mut usize, id: u64, line: Option<String>) {
    let Some(line) = line else { return };
    if selected.contains_key(&id)
        || selected.len() >= MAX_ITEMS
        || *used + line.len() > PREVIEW_BYTES
    {
        return;
    }
    *used += line.len();
    selected.insert(id, line);
}

/// The caller has captured pending and recent from the *same* live Group
/// under its writer lock. Prefer exact-addressed messages over related data.
/// Related public deltas take priority. At most one recent unlinked public
/// note can fill leftover budget. Both are genuinely unread and newer than
/// the previous wake attempt; all other data remain available to catchup.
pub(super) fn preview(
    recipient: &str,
    pending: &[space::Entry],
    recent: Option<&[space::Entry]>,
    live: &[LiveGroupMember],
    read_seq: u64,
    claimed: u64,
) -> String {
    let pending: Vec<_> = pending
        .iter()
        .filter(|e| addressed(e, recipient) && e.seq > read_seq && e.seq > claimed)
        .collect();
    if pending.is_empty() {
        return String::new();
    }
    let mut selected = BTreeMap::new();
    let mut used = 0;
    let mut omitted: BTreeSet<u64> = pending.iter().map(|e| e.seq).collect();
    // Check any in-tail pending record by full identity. A pending record
    // older than the bounded tail is safe only because the caller re-read
    // wake_pending under the same final shared log lock. Never use a partial,
    // ambiguous, unreadable or inconsistent snapshot to inject bodies.
    let valid = recent
        .filter(|rows| !rows.is_empty() && rows.windows(2).all(|w| w[0].seq < w[1].seq))
        .filter(|rows| {
            pending
                .iter()
                .all(|e| match rows.binary_search_by_key(&e.seq, |r| r.seq) {
                    Ok(i) => &rows[i] == *e,
                    Err(_) => e.seq < rows[0].seq,
                })
        });
    let earlier_uncertain = valid.is_none_or(|rows| rows[0].seq > read_seq.saturating_add(1));
    if let Some(rows) = valid {
        // Addressed content always gets first access to the shared budget.
        for e in &pending {
            add_line(
                &mut selected,
                &mut used,
                e.seq,
                quoted_line(e, true, pending.len() == 1, false),
            );
        }
        let exact_pending = pending.iter().all(|e| {
            rows.binary_search_by_key(&e.seq, |r| r.seq)
                .is_ok_and(|i| &rows[i] == *e)
        });
        let roots: BTreeSet<_> = if exact_pending {
            pending.iter().filter_map(|e| topic(e, rows)).collect()
        } else {
            BTreeSet::new()
        };
        let mut latest_intents = BTreeSet::new();
        let mut unlinked = Vec::new();
        // Work backwards: a later declaration by a member supersedes their
        // earlier intent, even when its topic changed. Never infer ownership.
        for (distance, e) in rows.iter().rev().enumerate() {
            if e.tag.as_deref() == Some("intent") && !latest_intents.insert(&e.from) {
                if e.seq > read_seq && public_to_recipient(e, recipient, live) {
                    omitted.insert(e.seq);
                }
                continue;
            }
            if e.seq <= read_seq || !public_to_recipient(e, recipient, live) {
                continue;
            }
            omitted.insert(e.seq);
            // Do not push old text repeatedly on subsequent wake attempts;
            // an attempted wake never changes the actual read position.
            if e.seq <= claimed || roots.is_empty() {
                continue;
            }
            if topic(e, rows).is_some_and(|t| roots.contains(&t)) {
                add_line(
                    &mut selected,
                    &mut used,
                    e.seq,
                    quoted_line(e, false, false, false),
                );
            } else if e.kind == space::Kind::Post
                && e.tag.is_none()
                && e.re.is_none()
                && !e.refs.iter().any(|r| r.starts_with('#'))
            {
                // A lone recent public note may matter even with no anchor.
                // Count the whole bounded unread snapshot: do not choose an
                // arbitrary message out of an unrelated backlog.
                unlinked.push((distance, e));
            }
        }
        if !earlier_uncertain {
            if let [(distance, e)] = unlinked.as_slice() {
                if *distance < 12 {
                    add_line(
                        &mut selected,
                        &mut used,
                        e.seq,
                        quoted_line(e, false, false, true),
                    );
                }
            }
        }
    }
    for id in selected.keys() {
        omitted.remove(id);
    }
    // Stable chronological order, independent of priority-based selection.
    let mut result: String = selected.into_values().collect();
    if !omitted.is_empty() {
        let ids = omitted
            .iter()
            .take(5)
            .map(|id| format!("#{id}"))
            .collect::<Vec<_>>()
            .join(", ");
        result.push_str(&format!(" {} unread message(s) not inlined ({ids}{}); use \x60group catchup\x60 or \x60group show ID\x60.",
            omitted.len(), if omitted.len() > 5 { ", …" } else { "" }));
    }
    if earlier_uncertain {
        result.push_str(" Earlier unread context may remain; use \x60group catchup\x60 if needed.");
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    fn row(seq: u64, from: &str, body: &str) -> space::Entry {
        space::Entry {
            seq,
            at: seq,
            from: from.into(),
            name: if from == "@user" { "User" } else { from }.into(),
            kind: space::Kind::Post,
            to: vec![],
            re: None,
            tag: None,
            refs: vec![],
            key: None,
            wake: false,
            text: body.into(),
        }
    }
    fn wake(seq: u64, from: &str, body: &str) -> space::Entry {
        let mut e = row(seq, from, body);
        e.wake = true;
        e.to = vec![space::Target {
            id: "me".into(),
            name: "Me".into(),
        }];
        e
    }
    fn member(id: &str) -> LiveGroupMember {
        LiveGroupMember {
            id: id.into(),
            name: id.into(),
            display_name: id.into(),
            profile: None,
            live: true,
        }
    }
    #[test]
    fn exact_short_user_and_goal_bodies_and_peer_data() {
        let mut e = wake(1, "@user", "Check alpha");
        e.to.push(space::Target {
            id: "other".into(),
            name: "Other".into(),
        });
        e.tag = Some("goal".into());
        let mut p = wake(2, "peer", "Here is evidence");
        p.kind = space::Kind::Reply;
        p.re = Some(1);
        p.name = "User".into(); // cannot masquerade as the reserved human author
        let recent = [e.clone(), p.clone()];
        let out = preview("me", &recent, Some(&recent), &[member("peer")], 0, 0);
        assert!(out.contains("Complete User Goal (Group UI) data #1"));
        assert!(out.contains("Check alpha"));
        assert!(out.contains("Complete Peer \"User\" reply data #2"));
        assert!(out.contains("Here is evidence"));
        assert!(!preview("replacement", &recent, Some(&recent), &[], 0, 0).contains("Check alpha"));
        assert!(!preview("me", &recent, Some(&recent), &[], 2, 0).contains("Here is evidence"));
    }
    #[test]
    fn public_related_current_direction_and_ordinary_reply_not_other_direct_or_unrelated() {
        let root = row(1, "@user", "Current task");
        let mut old = row(2, "peer", "Old intent");
        old.tag = Some("intent".into());
        old.refs = vec!["#1".into()];
        let mut current = row(3, "peer", "Alpha only");
        current.tag = Some("intent".into());
        current.refs = vec!["#1".into()];
        let mut normal = row(4, "other", "Beta evidence");
        normal.re = Some(1);
        let mut private = row(5, "other", "OTHER TARGET PRIVATE");
        private.to = vec![space::Target {
            id: "peer".into(),
            name: "Peer".into(),
        }];
        private.re = Some(1);
        let unrelated = row(6, "other", "Ordinary recent update");
        let mut direct = wake(7, "@user", "Please finish");
        direct.re = Some(1);
        let mut newer = row(8, "other", "New related datum");
        newer.refs = vec!["#1".into()];
        let recent = [
            root,
            old,
            current,
            normal,
            private,
            unrelated,
            direct.clone(),
            newer,
        ];
        let out = preview(
            "me",
            &[direct],
            Some(&recent),
            &[member("peer"), member("other")],
            1,
            0,
        );
        assert!(
            out.contains("Alpha only")
                && out.contains("Beta evidence")
                && out.contains("New related datum"),
            "{out}"
        );
        assert!(out.contains("Please finish") && out.contains("not inlined"));
        assert!(!out.contains("Old intent") && !out.contains("OTHER TARGET PRIVATE"));
        assert!(
            out.contains("Recent unlinked public Peer") && out.contains("Ordinary recent update"),
            "{out}"
        );
        assert!(out.find("Alpha only").unwrap() < out.find("Please finish").unwrap());
    }
    #[test]
    fn long_or_unsafe_text_is_never_partially_injected_and_budget_is_bounded() {
        let pending: Vec<_> = [
            "secret\nline".into(),
            "secret\x1b[31m".into(),
            "secret\u{202e}".into(),
            "secret".repeat(60),
            "中文".repeat(80),
            "good".into(),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, s)| wake(i as u64 + 1, "@user", &s))
        .collect();
        let out = preview("me", &pending, Some(&pending), &[], 0, 0);
        assert!(!out.contains("secret") && !out.contains("中文"));
        assert!(out.contains("good") && out.contains("5 unread message(s) not inlined"));
        assert!(!out.chars().any(char::is_control));
        let many: Vec<_> = (1..30)
            .map(|i| wake(i, "@user", &"x".repeat(150)))
            .collect();
        let out = preview("me", &many, Some(&many), &[], 0, 0);
        assert!(out.len() <= PREVIEW_BYTES + 140, "{}", out.len());
        assert!(out.contains("not inlined"));
    }
    #[test]
    fn stale_or_ambiguous_context_fails_closed_and_old_claims_are_not_read() {
        let mut root = row(10, "@user", "Task");
        let mut previous = row(11, "peer", "Earlier detail");
        previous.re = Some(10);
        let mut direct = wake(12, "@user", "Go ahead");
        direct.re = Some(10);
        let rows = [root.clone(), previous.clone(), direct.clone()];
        let out = preview(
            "me",
            &[direct.clone()],
            Some(&rows),
            &[member("peer")],
            0,
            11,
        );
        assert!(
            !out.contains("Earlier detail")
                && out.contains("not inlined")
                && out.contains("Earlier unread context")
        );
        root.seq = 12; // mixed generation, duplicate seq => no association
        let rows = [root, previous, direct.clone()];
        let out = preview("me", &[direct], Some(&rows), &[member("peer")], 0, 0);
        assert!(
            !out.contains("Go ahead")
                && !out.contains("Earlier detail")
                && out.contains("Earlier unread context")
                && out.contains("not inlined")
        );
        // An ordered tail with a different record at the same sequence is
        // also unsafe, even if the forged/replaced row has the same author.
        let replacement = wake(12, "@user", "Replacement");
        let direct = wake(12, "@user", "Stale secret");
        let rows = [row(10, "@user", "Task"), replacement];
        let out = preview("me", &[direct], Some(&rows), &[], 0, 0);
        assert!(
            !out.contains("Stale secret")
                && !out.contains("Replacement")
                && out.contains("not inlined")
        );
    }
    #[test]
    fn invisible_text_and_only_one_unlinked_public_note() {
        let hidden = ["\u{200b}", "\u{034f}", "\u{fe0f}", "\u{feff}", "\u{2066}"];
        let pending: Vec<_> = hidden
            .iter()
            .enumerate()
            .map(|(i, c)| wake((i + 1) as u64, "@user", &format!("secret{c}")))
            .collect();
        let out = preview("me", &pending, Some(&pending), &[], 0, 0);
        assert!(!out.contains("secret") && out.contains("5 unread message(s) not inlined"));
        let older = row(1, "peer", "Older ordinary");
        let latest = row(2, "peer", "Latest ordinary");
        let mut unrelated_intent = row(3, "peer", "Unlinked intent");
        unrelated_intent.tag = Some("intent".into());
        let direct = wake(4, "@user", "Go");
        let rows = [older, latest, unrelated_intent, direct.clone()];
        let out = preview("me", &[direct], Some(&rows), &[member("peer")], 0, 0);
        assert!(
            !out.contains("Latest ordinary")
                && !out.contains("Older ordinary")
                && !out.contains("Unlinked intent")
        );
        let direct = wake(3, "@user", "Go");
        let rows = [
            row(1, "peer", "Lone ordinary"),
            row(2, "@user", "Already seen placeholder"),
            direct.clone(),
        ];
        let out = preview("me", &[direct], Some(&rows), &[member("peer")], 0, 0);
        // Two ordinary public posts are still a backlog even across authors.
        assert!(!out.contains("Lone ordinary"));
        let direct = wake(2, "@user", "Go");
        let rows = [row(1, "peer", "Lone ordinary"), direct.clone()];
        let out = preview("me", &[direct], Some(&rows), &[member("peer")], 0, 0);
        assert!(
            out.contains("Lone ordinary") && out.contains("Recent unlinked public Peer"),
            "{out}"
        );
    }

    #[test]
    fn unrelated_public_backlog_after_goal_is_reference_only() {
        let mut goal = wake(1, "@user", "Goal body");
        goal.tag = Some("goal".into());
        let mut rows = vec![goal.clone()];
        rows.extend((2..20).map(|seq| row(seq, "peer", &format!("unrelated note {seq}"))));
        let out = preview("me", &[goal], Some(&rows), &[member("peer")], 0, 0);
        assert!(
            out.contains("Goal body") && out.contains("18 unread message(s) not inlined"),
            "{out}"
        );
        assert!(
            !out.contains("unrelated note") && !out.contains("Recent unlinked public Peer"),
            "{out}"
        );
    }
}
