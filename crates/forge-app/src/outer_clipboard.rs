//! Read-only outer OSC 5522 paste relay. Unsolicited paste offers identify
//! the user's target; data must carry our unique request id. Neither the
//! payload nor the password enters input tracing or persisted state.
//! A Group target is one exact draft (see `group_chat`); it only ever accepts
//! an image, never text, and never leaves the clipboard payload in the draft.
use base64::{engine::general_purpose::STANDARD, Engine};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
const LIMIT: usize = 4 * 1024 * 1024;
const TTL: Duration = Duration::from_secs(8);
static NEXT: AtomicU64 = AtomicU64::new(1);

/// The user's paste target. A Group draft id is distinct from every terminal id.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Owner {
    Terminal(u64),
    Group(u64),
}
#[derive(Default)]
pub(super) struct OuterClipboard {
    pending: Option<Pending>,
}
struct Pending {
    owner: Owner,
    expires: Instant,
    image_target: Option<(u64, forge_runtime::image_attachment::ImageOwner)>,
    phase: Phase,
}
enum Phase {
    Offer {
        password: String,
        listing: Vec<u8>,
    },
    Fetch {
        id: String,
        mime: &'static str,
        data: Vec<u8>,
        accepted: bool,
    },
}
pub(super) enum Action {
    None,
    Query(String),
    Paste {
        image_target: Option<(u64, forge_runtime::image_attachment::ImageOwner)>,
        owner: Owner,
        mime: &'static str,
        data: Vec<u8>,
    },
}
impl OuterClipboard {
    pub(super) fn cancel(&mut self) {
        self.pending = None;
    }
    pub(super) fn expired(&self) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|p| Instant::now() >= p.expires)
    }
    #[cfg(test)]
    pub(super) fn receive(&mut self, owner: Option<Owner>, body: &str) -> Action {
        self.receive_bound(owner, body, || None)
    }
    pub(super) fn receive_bound(
        &mut self,
        owner: Option<Owner>,
        body: &str,
        capture: impl FnOnce() -> Option<(u64, forge_runtime::image_attachment::ImageOwner)>,
    ) -> Action {
        let Some(owner) = owner else {
            self.cancel();
            return Action::None;
        };
        if self.expired() || self.pending.as_ref().is_some_and(|p| p.owner != owner) {
            self.cancel();
        }
        if body.len() > 8180 || !body.is_ascii() {
            self.cancel();
            return Action::None;
        }
        let (meta, data) = body.split_once(';').unwrap_or((body, ""));
        let field = |key| {
            meta.split(':')
                .filter_map(|s| s.split_once('='))
                .find(|(k, _)| *k == key)
                .map(|(_, v)| v)
        };
        if field("type") != Some("read") || field("loc") == Some("primary") {
            return Action::None;
        }
        let status = field("status").unwrap_or("");
        let id = field("id").unwrap_or("");
        if id.is_empty() && status == "OK" {
            let Some(password) = field("pw")
                .filter(|p| p.len() <= 256 && STANDARD.decode(p).is_ok_and(|b| !b.is_empty()))
            else {
                return Action::None;
            };
            self.pending = Some(Pending {
                owner,
                expires: Instant::now() + TTL,
                image_target: capture(),
                phase: Phase::Offer {
                    password: password.to_owned(),
                    listing: Vec::new(),
                },
            });
            return Action::None;
        }
        let Some(mut pending) = self.pending.take() else {
            return Action::None;
        };
        let mut action = Action::None;
        let keep = match &mut pending.phase {
            Phase::Offer { password, listing } => {
                if !id.is_empty() || field("pw").is_some_and(|p| p != password) {
                    true
                } else if status == "DATA" && field("mime") == Some("Lg==") {
                    match STANDARD.decode(data) {
                        Ok(bytes) if listing.len() + bytes.len() <= 1024 => {
                            listing.extend(bytes);
                            true
                        }
                        _ => false,
                    }
                } else if status == "DONE" {
                    let text = matches!(pending.owner, Owner::Terminal(_));
                    let mime = std::str::from_utf8(listing).ok().and_then(|list| {
                        ["image/png", "image/jpeg", "text/plain"]
                            .into_iter()
                            .filter(|m| text || *m != "text/plain")
                            .find(|m| list.split_ascii_whitespace().any(|t| t == *m))
                    });
                    if let Some(mime) = mime {
                        let id = format!(
                            "forge-{}-{}",
                            std::process::id(),
                            NEXT.fetch_add(1, Ordering::Relaxed)
                        );
                        let query = format!(
                            "\x1b]5522;type=read:id={id}:pw={password}:name=UGFzdGUgZXZlbnQ=;{}\x1b\\",
                            STANDARD.encode(mime)
                        );
                        pending.phase = Phase::Fetch {
                            id,
                            mime,
                            data: Vec::new(),
                            accepted: false,
                        };
                        action = Action::Query(query);
                        true
                    } else {
                        false
                    }
                } else {
                    false
                }
            }
            Phase::Fetch {
                id: expected,
                mime,
                data: received,
                accepted,
            } => {
                if id != expected {
                    true
                } else if status == "OK" && !*accepted {
                    *accepted = true;
                    true
                } else if status == "DATA" && *accepted {
                    let correct = field("mime")
                        .and_then(|m| STANDARD.decode(m).ok())
                        .is_some_and(|m| m == mime.as_bytes());
                    match STANDARD.decode(data) {
                        Ok(bytes)
                            if correct
                                && bytes.len() <= 4096
                                && received.len() + bytes.len() <= LIMIT =>
                        {
                            received.extend(bytes);
                            true
                        }
                        _ => false,
                    }
                } else if status == "DONE" && *accepted {
                    if !received.is_empty() {
                        action = Action::Paste {
                            image_target: pending.image_target,
                            owner,
                            mime,
                            data: std::mem::take(received),
                        };
                    }
                    false
                } else {
                    false
                }
            }
        };
        if keep {
            self.pending = Some(pending);
        }
        action
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn offer_queries_image_and_only_matching_owner_id_completes() {
        let mut r = OuterClipboard::default();
        r.receive(Some(Owner::Terminal(7)), "type=read:status=OK:pw=cHc=");
        r.receive(
            Some(Owner::Terminal(7)),
            "type=read:status=DATA:mime=Lg==;aW1hZ2UvcG5n",
        );
        let Action::Query(q) = r.receive(Some(Owner::Terminal(7)), "type=read:status=DONE") else {
            panic!("query")
        };
        let id = q.split("id=").nth(1).unwrap().split(':').next().unwrap();
        assert!(q.contains("pw=cHc="));
        assert!(matches!(
            r.receive(Some(Owner::Terminal(7)), "type=read:status=OK:id=wrong"),
            Action::None
        ));
        r.receive(
            Some(Owner::Terminal(7)),
            &format!("type=read:status=OK:id={id}"),
        );
        r.receive(
            Some(Owner::Terminal(7)),
            &format!("type=read:status=DATA:id={id}:mime=aW1hZ2UvcG5n;AQID"),
        );
        let Action::Paste {
            owner, mime, data, ..
        } = r.receive(
            Some(Owner::Terminal(7)),
            &format!("type=read:status=DONE:id={id}"),
        )
        else {
            panic!("paste")
        };
        assert_eq!(
            (owner, mime, data),
            (Owner::Terminal(7), "image/png", vec![1, 2, 3])
        );
        assert!(matches!(
            r.receive(
                Some(Owner::Terminal(7)),
                &format!("type=read:status=DONE:id={id}")
            ),
            Action::None
        ));
    }
    #[test]
    fn focus_change_cancels_and_unrequested_data_is_discarded() {
        let mut r = OuterClipboard::default();
        r.receive(Some(Owner::Terminal(1)), "type=read:status=OK:pw=cHc=");
        r.receive(
            Some(Owner::Terminal(1)),
            "type=read:status=DATA:mime=Lg==;dGV4dC9wbGFpbg==",
        );
        assert!(matches!(
            r.receive(Some(Owner::Terminal(2)), "type=read:status=DONE"),
            Action::None
        ));
        assert!(matches!(
            r.receive(
                Some(Owner::Terminal(1)),
                "type=read:status=DATA:id=evil;AQID"
            ),
            Action::None
        ));
    }
    #[test]
    fn group_owner_accepts_only_its_exact_draft_and_never_text() {
        let offer = |r: &mut OuterClipboard, o: Owner, types: &str| {
            r.receive(Some(o), "type=read:status=OK:pw=cHc=");
            r.receive(
                Some(o),
                &format!("type=read:status=DATA:mime=Lg==;{}", STANDARD.encode(types)),
            );
            r.receive(Some(o), "type=read:status=DONE")
        };
        let mut r = OuterClipboard::default();
        assert!(matches!(
            offer(&mut r, Owner::Group(5), "text/plain"),
            Action::None
        ));
        let Action::Query(q) = offer(&mut r, Owner::Group(5), "text/plain image/jpeg") else {
            panic!("query")
        };
        assert!(q.contains(&STANDARD.encode("image/jpeg")));
        let id = q.split("id=").nth(1).unwrap().split(':').next().unwrap();
        // A draft or terminal with the same number is a different owner.
        for other in [Owner::Group(6), Owner::Terminal(5)] {
            assert!(matches!(
                r.receive(Some(other), &format!("type=read:status=DONE:id={id}")),
                Action::None
            ));
        }
        assert!(r.pending.is_none());
        let Action::Query(q) = offer(&mut r, Owner::Group(5), "image/png") else {
            panic!("query")
        };
        let id = q.split("id=").nth(1).unwrap().split(':').next().unwrap();
        r.receive(
            Some(Owner::Group(5)),
            &format!("type=read:status=OK:id={id}"),
        );
        r.receive(
            Some(Owner::Group(5)),
            &format!("type=read:status=DATA:id={id}:mime=aW1hZ2UvcG5n;AQID"),
        );
        let Action::Paste { owner, mime, .. } = r.receive(
            Some(Owner::Group(5)),
            &format!("type=read:status=DONE:id={id}"),
        ) else {
            panic!("paste")
        };
        assert_eq!((owner, mime), (Owner::Group(5), "image/png"));
    }
}
