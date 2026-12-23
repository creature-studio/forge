//! A PTY screen alone cannot distinguish an empty Droid input from a draft
//! of spaces with its caret moved Home. Retain only an epoch and a transition
//! marker: never keep input bytes here.
use crate::program_status::{Phase, ProgramStatus};
use crate::state::Terminal;

#[derive(Default)]
pub(super) struct Stamp {
    pub(super) epoch: u64,
    pub(super) mark: Option<Mark>,
}
#[derive(Clone, Copy)]
pub(super) enum Mark {
    Submit(u64, u64),
    Clear(u64, u64),
}
#[derive(Clone, Copy)]
pub(super) enum Action {
    Submit,
    Clear,
}
impl Action {
    pub(super) fn from_input(profile: Option<&str>, data: &[u8]) -> Option<Self> {
        if profile != Some("agent:droid") {
            return None;
        }
        if matches!(data, b"\x15" | b"\x7f" | b"\x08") {
            return Some(Self::Clear);
        }
        let body = data.strip_suffix(b"\r")?;
        let body = if body.starts_with(b"\x1b[200~") {
            body.strip_prefix(b"\x1b[200~")?
                .strip_suffix(b"\x1b[201~")?
        } else {
            body
        };
        std::str::from_utf8(body)
            .ok()?
            .chars()
            .all(|c| !c.is_control())
            .then_some(Self::Submit)
    }
    pub(super) fn observed(self, t: &Terminal) -> Option<Mark> {
        let (status, _) = t.wake_status();
        if !matches!(status.phase, Some(Phase::Idle | Phase::Done)) {
            return None;
        }
        Some(match self {
            Self::Submit => Mark::Submit(status.generation, t.wake_scope()),
            Self::Clear => Mark::Clear(t.revision(), t.wake_scope()),
        })
    }
}
impl Stamp {
    pub(super) fn permits(
        &self,
        placeholder: bool,
        revision: u64,
        status: ProgramStatus,
        working: Option<u64>,
        scope: u64,
    ) -> bool {
        match self.mark {
            None => placeholder && self.epoch == 0 && status.phase == Some(Phase::Idle),
            Some(Mark::Clear(before, observed)) => {
                observed == scope
                    && placeholder
                    && revision > before
                    && matches!(status.phase, Some(Phase::Idle | Phase::Done))
            }
            Some(Mark::Submit(before, observed)) => {
                observed == scope
                    && status.phase == Some(Phase::Done)
                    && working.is_some_and(|g| before < g && g < status.generation)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn st(p: Phase, g: u64) -> ProgramStatus {
        ProgramStatus {
            phase: Some(p),
            generation: g,
        }
    }
    #[test]
    fn real_enter_is_distinct_from_editing_or_multiline_paste() {
        let action = |b: &[u8]| Action::from_input(Some("agent:droid"), b);
        for yes in [b"\r".as_slice(), b"hello\r", b"\x1b[200~hello\x1b[201~\r"] {
            assert!(matches!(action(yes), Some(Action::Submit)));
        }
        for no in [
            b" hello ".as_slice(),
            b"\x1b\r",
            b"a\nb\r",
            b"\x1b[200~x\r",
            b"\x1b[200~x\x1b[201~",
            b"\x1b[H",
        ] {
            assert!(action(no).is_none());
        }
        assert!(matches!(action(b"\x15"), Some(Action::Clear)));
        assert!(Action::from_input(Some("agent:codex"), b"\r").is_none());
    }
    #[test]
    fn bare_requires_a_new_completed_turn_and_no_intervening_input() {
        let mut stamp = Stamp::default();
        assert!(stamp.permits(true, 2, st(Phase::Idle, 1), None, 0));
        assert!(!stamp.permits(false, 2, st(Phase::Idle, 1), None, 0));
        stamp.epoch = 1;
        stamp.mark = Some(Mark::Submit(2, 0));
        assert!(stamp.permits(false, 41, st(Phase::Done, 4), Some(3), 0));
        assert!(!stamp.permits(false, 41, st(Phase::Done, 2), Some(1), 0));
        assert!(!stamp.permits(false, 41, st(Phase::Blocked, 4), Some(3), 0));
        assert!(!stamp.permits(false, 41, st(Phase::Done, 4), None, 0));
        stamp.mark = None;
        stamp.epoch += 1;
        assert!(!stamp.permits(false, 41, st(Phase::Done, 4), Some(3), 0));
        assert!(!stamp.permits(true, 41, st(Phase::Idle, 1), None, 0));
        stamp.mark = Some(Mark::Clear(41, 0));
        assert!(!stamp.permits(true, 41, st(Phase::Idle, 1), None, 0));
        assert!(stamp.permits(true, 42, st(Phase::Idle, 1), None, 0));
        assert!(!stamp.permits(false, 42, st(Phase::Done, 4), Some(3), 0));
    }
    #[test]
    fn old_scope_never_authorizes_a_reminder_even_after_new_native_reports() {
        let mut stamp = Stamp {
            epoch: 4,
            mark: Some(Mark::Submit(2, 7)),
        };
        assert!(!stamp.permits(false, 60, st(Phase::Done, 11), Some(10), 8));
        stamp.mark = Some(Mark::Clear(42, 7));
        assert!(!stamp.permits(true, 60, st(Phase::Idle, 11), None, 8));
    }
}
