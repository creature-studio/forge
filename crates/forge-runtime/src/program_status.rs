//! OSC 7501 advisory status for this PTY's root program. Child records
//! never advance the root. Nothing here interprets reports as commands.
use base64::{
    alphabet,
    engine::{
        general_purpose::{GeneralPurpose, GeneralPurposeConfig},
        DecodePaddingMode,
    },
    Engine as _,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Idle,
    Working,
    Blocked,
    Done,
    Error,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProgramStatus {
    pub phase: Option<Phase>,
    pub generation: u64,
}

pub const QUERY_REPLY: &[u8] =
    b"\x1b]7501;?:states=idle,working,done,blocked,error:kinds=permission,question,auth\x1b\\";

pub(crate) enum OscEvent {
    Other,
    Query,
    Boundary,
}

fn valid_text(bytes: &[u8], encoded_cap: usize, decoded_cap: usize) -> bool {
    if bytes.len() > encoded_cap {
        return false;
    }
    const B64: GeneralPurpose = GeneralPurpose::new(
        &alphabet::STANDARD,
        GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
    );
    let Ok(decoded) = B64.decode(bytes) else {
        return false;
    };
    decoded.len() <= decoded_cap
        && std::str::from_utf8(&decoded).is_ok_and(|s| !s.chars().any(char::is_control))
}

impl ProgramStatus {
    fn replace(&mut self, next: Option<Phase>) {
        if self.phase != next {
            self.phase = next;
            self.generation = self.generation.wrapping_add(1);
        }
    }

    /// A full terminal reset clears even terminal outcomes. Soft reset and
    /// alternate-screen switches are deliberately not command boundaries.
    pub fn full_reset(&mut self) {
        self.replace(None);
    }

    /// At a shell prompt or real EOF, previous active work must not survive.
    /// Completed/error records remain useful to an attaching client.
    pub fn end_activity(&mut self) {
        if matches!(self.phase, Some(Phase::Working | Phase::Blocked)) {
            self.replace(None);
        }
    }

    pub(crate) fn at_end(mut self, ended: bool) -> Self {
        if ended {
            self.end_activity();
        }
        self
    }

    /// A terminal which had a native record but explicitly lost it is not
    /// evidence that its previous composer is newly ready for automatic input.
    pub fn cleared_native_record(self) -> bool {
        self.phase.is_none() && self.generation != 0
    }

    pub fn osc(&mut self, params: &[&[u8]]) -> bool {
        matches!(self.observe(params), OscEvent::Query)
    }

    pub(crate) fn observe(&mut self, params: &[&[u8]]) -> OscEvent {
        if matches!(params, [b"133", b"A", ..]) {
            self.end_activity();
            return OscEvent::Boundary;
        }
        let [b"7501", body] = params else {
            return OscEvent::Other;
        };
        if *body == b"?" {
            return OscEvent::Query;
        }
        if body.len() > 4087 {
            return OscEvent::Other;
        }
        let mut state = None;
        let mut addressed = false;
        for pair in body.split(|&c| c == b':') {
            let Some(i) = pair.iter().position(|&c| c == b'=') else {
                continue;
            };
            let key = pair[..i].trim_ascii();
            let val = pair[i + 1..].trim_ascii();
            if key.len() > 16 {
                return OscEvent::Other;
            }
            if key.is_empty() || !key.iter().all(u8::is_ascii_lowercase) {
                continue;
            }
            // Presence, not a nonempty value, means "not the root". Even a
            // malformed id must not downgrade a child report to a root update.
            if key == b"id" {
                addressed = true;
            }
            if !val
                .iter()
                .all(|b| b.is_ascii_alphanumeric() || b"_.,+/=-".contains(b))
            {
                continue;
            }
            match key {
                b"state" => state = Some(val),
                b"msg" if !valid_text(val, 2732, 2048) => return OscEvent::Other,
                b"title" if !valid_text(val, 256, 192) => return OscEvent::Other,
                b"app" if val.len() > 32 => return OscEvent::Other,
                b"id" if val.len() > 128 => return OscEvent::Other,
                _ => {}
            }
        }
        if addressed {
            return OscEvent::Other;
        }
        match state {
            Some(b"idle") => self.replace(Some(Phase::Idle)),
            Some(b"working") => self.replace(Some(Phase::Working)),
            Some(b"blocked") => self.replace(Some(Phase::Blocked)),
            Some(b"done") => self.replace(Some(Phase::Done)),
            Some(b"error") => self.replace(Some(Phase::Error)),
            Some(b"clear") => {
                self.full_reset();
                return OscEvent::Boundary;
            }
            _ => {}
        }
        OscEvent::Other
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn root_status_query_clear_and_duplicate_reports() {
        let mut status = ProgramStatus::default();
        assert!(status.osc(&[b"7501", b"?"]));
        assert!(!status.osc(&[b"7501", b"state=working:app=antigravity"]));
        assert_eq!(status.phase, Some(Phase::Working));
        let generation = status.generation;
        status.osc(&[b"7501", b"state=working:progress=40"]);
        assert_eq!(status.generation, generation);
        status.osc(&[b"7501", b"state=blocked:id=child"]);
        status.osc(&[b"7501", b"state=invalid"]);
        assert_eq!(status.phase, Some(Phase::Working));
        status.osc(&[b"7501", b"state=blocked:kind=permission"]);
        assert_eq!(status.phase, Some(Phase::Blocked));
        status.osc(&[b"7501", b"state=done"]);
        assert_eq!(status.phase, Some(Phase::Done));
        status.osc(&[b"7501", b"state=error"]);
        assert_eq!(status.phase, Some(Phase::Error));
        status.osc(&[b"7501", b"state=clear"]);
        assert_eq!(status.phase, None);
    }
}
