//! Read-only outer OSC 5522 paste relay. Unsolicited paste offers identify
//! the user's target; data must carry our unique request id. Neither the
//! payload nor the password enters input tracing or persisted state.
use base64::{engine::general_purpose::STANDARD, Engine};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
const LIMIT: usize = 4 * 1024 * 1024;
const TTL: Duration = Duration::from_secs(8);
static NEXT: AtomicU64 = AtomicU64::new(1);

#[derive(Default)]
pub(super) struct OuterClipboard {
    pending: Option<Pending>,
}
struct Pending {
    owner: u64,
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
        owner: u64,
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
    pub(super) fn receive(&mut self, owner: Option<u64>, body: &str) -> Action {
        self.receive_bound(owner, body, || None)
    }
    pub(super) fn receive_bound(
        &mut self,
        owner: Option<u64>,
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
                    let mime = std::str::from_utf8(listing).ok().and_then(|list| {
                        ["image/png", "image/jpeg", "text/plain"]
                            .into_iter()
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
        r.receive(Some(7), "type=read:status=OK:pw=cHc=");
        r.receive(Some(7), "type=read:status=DATA:mime=Lg==;aW1hZ2UvcG5n");
        let Action::Query(q) = r.receive(Some(7), "type=read:status=DONE") else {
            panic!("query")
        };
        let id = q.split("id=").nth(1).unwrap().split(':').next().unwrap();
        assert!(q.contains("pw=cHc="));
        assert!(matches!(
            r.receive(Some(7), "type=read:status=OK:id=wrong"),
            Action::None
        ));
        r.receive(Some(7), &format!("type=read:status=OK:id={id}"));
        r.receive(
            Some(7),
            &format!("type=read:status=DATA:id={id}:mime=aW1hZ2UvcG5n;AQID"),
        );
        let Action::Paste {
            owner, mime, data, ..
        } = r.receive(Some(7), &format!("type=read:status=DONE:id={id}"))
        else {
            panic!("paste")
        };
        assert_eq!((owner, mime, data), (7, "image/png", vec![1, 2, 3]));
        assert!(matches!(
            r.receive(Some(7), &format!("type=read:status=DONE:id={id}")),
            Action::None
        ));
    }
    #[test]
    fn focus_change_cancels_and_unrequested_data_is_discarded() {
        let mut r = OuterClipboard::default();
        r.receive(Some(1), "type=read:status=OK:pw=cHc=");
        r.receive(Some(1), "type=read:status=DATA:mime=Lg==;dGV4dC9wbGFpbg==");
        assert!(matches!(
            r.receive(Some(2), "type=read:status=DONE"),
            Action::None
        ));
        assert!(matches!(
            r.receive(Some(1), "type=read:status=DATA:id=evil;AQID"),
            Action::None
        ));
    }
}
