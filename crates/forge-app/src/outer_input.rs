//! Repair a fragmented outer SGR mouse report before routing it to a modal
//! or nested PTY. Crossterm can emit a standalone Escape when a read ends
//! immediately after ESC. The remaining bytes then look like typed keys.
//! A short, event-driven grace window disambiguates this case.
use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use std::time::{Duration, Instant};

const ESC_GRACE: Duration = Duration::from_millis(80);
const REPORT_GRACE: Duration = Duration::from_millis(250);
const MAX_REPORT_BYTES: usize = 32;

#[derive(Default)]
pub(super) struct OuterInput {
    pending: Option<Pending>,
}

struct Pending {
    prefix: Vec<Event>,
    phase: Phase,
    deadline: Instant,
}

enum Phase {
    Escape,
    Bracket,
    Mouse {
        bytes: usize,
    },
    OscPrefix {
        matched: usize,
    },
    OscBody {
        bytes: String,
        escape: bool,
        invalid: bool,
    },
}

impl OuterInput {
    pub(super) fn deadline(&self) -> Option<Instant> {
        self.pending.as_ref().map(|p| p.deadline)
    }

    /// Replay genuine Escape / Alt+[ in order. Never replay a recognized
    /// mouse prefix, even if its remaining bytes are malformed or missing.
    fn finish(&mut self) -> Vec<Event> {
        match self.pending.take() {
            Some(p) if !matches!(p.phase, Phase::Mouse { .. } | Phase::OscBody { .. }) => p.prefix,
            _ => Vec::new(),
        }
    }

    pub(super) fn expire(&mut self, now: Instant) -> Vec<Event> {
        if self.deadline().is_some_and(|deadline| now >= deadline) {
            self.finish()
        } else {
            Vec::new()
        }
    }

    pub(super) fn push(&mut self, event: Event, now: Instant) -> Vec<Event> {
        let mut out = self.expire(now);
        // Resize and key-release reports can be interleaved by the host;
        // neither is evidence of a separate typing action.
        let key = match &event {
            Event::Key(key) if key.kind == KeyEventKind::Press => Some(*key),
            Event::Mouse(_) | Event::Paste(_) => None,
            _ => {
                out.push(event);
                return out;
            }
        };
        let ch = key.and_then(|key| match key.code {
            KeyCode::Char(ch)
                if key.modifiers.is_empty() || key.modifiers == KeyModifiers::SHIFT =>
            {
                Some(ch)
            }
            _ => None,
        });
        if let Some(p) = &mut self.pending {
            match (&mut p.phase, ch) {
                (Phase::Escape, Some(']')) => {
                    p.prefix.push(event);
                    p.phase = Phase::OscPrefix { matched: 0 };
                    p.deadline = now + ESC_GRACE;
                    return out;
                }
                (Phase::OscPrefix { matched }, Some(c))
                    if b"5522;".get(*matched) == Some(&(c as u8)) && c.is_ascii() =>
                {
                    *matched += 1;
                    p.prefix.push(event);
                    p.deadline = now + ESC_GRACE;
                    if *matched == 5 {
                        p.prefix.clear();
                        p.phase = Phase::OscBody {
                            bytes: String::new(),
                            escape: false,
                            invalid: false,
                        };
                        p.deadline = now + Duration::from_secs(2);
                    }
                    return out;
                }
                (
                    Phase::OscBody {
                        bytes,
                        escape,
                        invalid,
                    },
                    _,
                ) => {
                    let end = key.is_some_and(|k| {
                        (k.code == KeyCode::Char('g') && k.modifiers == KeyModifiers::CONTROL)
                            || (k.code == KeyCode::Char('\\') && k.modifiers == KeyModifiers::ALT)
                            || (*escape && k.code == KeyCode::Char('\\') && k.modifiers.is_empty())
                    });
                    if end {
                        out.push(Event::ClipboardResponse(if *invalid {
                            String::new()
                        } else {
                            std::mem::take(bytes)
                        }));
                        self.pending = None;
                        return out;
                    }
                    if key.is_some_and(|k| k.code == KeyCode::Esc) {
                        *escape = true;
                    } else if let Some(c) = ch.filter(|c| c.is_ascii_graphic()) {
                        if *escape || bytes.len() >= 8180 {
                            *invalid = true;
                        } else if !*invalid {
                            bytes.push(c);
                        }
                        *escape = false;
                    } else {
                        *invalid = true;
                    }
                    p.deadline = now + Duration::from_secs(2);
                    return out;
                }
                (Phase::Escape, Some('[')) => {
                    p.prefix.push(event);
                    p.phase = Phase::Bracket;
                    p.deadline = now + ESC_GRACE;
                    return out;
                }
                (Phase::Bracket, Some('<')) => {
                    p.prefix.clear();
                    p.phase = Phase::Mouse { bytes: 0 };
                    p.deadline = now + REPORT_GRACE;
                    return out;
                }
                (Phase::Mouse { .. }, Some('M' | 'm')) => {
                    // A recovered report is intentionally dropped, not
                    // synthesized as a click that might confirm a dialog.
                    self.pending = None;
                    return out;
                }
                (Phase::Mouse { bytes }, Some(c)) if c.is_ascii_digit() || c == ';' => {
                    *bytes += 1;
                    if *bytes >= MAX_REPORT_BYTES {
                        // Bounded recovery: malformed input cannot keep the
                        // parser collecting without limit.
                        self.pending = None;
                    }
                    return out;
                }
                _ => out.extend(self.finish()),
            }
        }
        let phase = match key {
            Some(KeyEvent {
                code: KeyCode::Esc,
                modifiers: KeyModifiers::NONE,
                ..
            }) => Some(Phase::Escape),
            Some(KeyEvent {
                code: KeyCode::Char(']'),
                modifiers: KeyModifiers::ALT,
                ..
            }) => Some(Phase::OscPrefix { matched: 0 }),
            Some(KeyEvent {
                code: KeyCode::Char('['),
                modifiers: KeyModifiers::ALT,
                ..
            }) => Some(Phase::Bracket),
            _ => None,
        };
        if let Some(phase) = phase {
            self.pending = Some(Pending {
                prefix: vec![event],
                phase,
                deadline: now + ESC_GRACE,
            });
        } else {
            out.push(event);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn key(code: KeyCode) -> Event {
        Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
    }
    #[test]
    fn split_mouse_does_not_emit_escape_or_keyboard_tail() {
        let mut input = OuterInput::default();
        let now = Instant::now();
        for start in [
            key(KeyCode::Esc),
            Event::Key(KeyEvent::new(KeyCode::Char('['), KeyModifiers::ALT)),
        ] {
            let tail = if start == key(KeyCode::Esc) {
                "[<35;75;8M"
            } else {
                "<0;12;4m"
            };
            assert!(input.push(start, now).is_empty());
            for (i, ch) in tail.chars().enumerate() {
                assert!(input
                    .push(
                        key(KeyCode::Char(ch)),
                        now + Duration::from_millis(12 + i as u64)
                    )
                    .is_empty());
            }
            assert!(input.deadline().is_none());
        }
    }
    #[test]
    fn real_escape_and_ordinary_typing_are_preserved() {
        let mut input = OuterInput::default();
        let now = Instant::now();
        let esc = key(KeyCode::Esc);
        let x = key(KeyCode::Char('x'));
        assert!(input.push(esc.clone(), now).is_empty());
        assert_eq!(input.expire(now + ESC_GRACE), vec![esc.clone()]);
        assert!(input.push(esc.clone(), now).is_empty());
        assert_eq!(input.push(x.clone(), now), vec![esc.clone(), x.clone()]);
        assert_eq!(
            input.push(key(KeyCode::Char('[')), now),
            vec![key(KeyCode::Char('['))]
        );
        let paste = Event::Paste("[<35;75;8M".into());
        assert_eq!(input.push(paste.clone(), now), vec![paste]);
        assert!(input.push(esc.clone(), now).is_empty());
        let bracket = key(KeyCode::Char('['));
        assert!(input.push(bracket.clone(), now).is_empty());
        assert_eq!(input.push(x.clone(), now), vec![esc, bracket, x]);
    }
    #[test]
    fn incomplete_mouse_prefix_expires_without_releasing_escape() {
        let mut input = OuterInput::default();
        let now = Instant::now();
        for code in [
            KeyCode::Esc,
            KeyCode::Char('['),
            KeyCode::Char('<'),
            KeyCode::Char('3'),
        ] {
            assert!(input.push(key(code), now).is_empty());
        }
        assert!(input.expire(now + REPORT_GRACE).is_empty());
        assert!(input.deadline().is_none());
    }
}
