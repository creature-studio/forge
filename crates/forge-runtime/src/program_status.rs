//! OSC 7501 program-status root record, shared by local PTYs and the runtime.
//! Reports are advisory only: never execute a command or approve a request.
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

impl ProgramStatus {
    /// Handle a parsed OSC, returning true only for the feature query.
    /// This first implementation keeps the terminal's root record only;
    /// child records and their untrusted optional metadata are ignored.
    pub fn osc(&mut self, params: &[&[u8]]) -> bool {
        let [b"7501", body] = params else {
            return false;
        };
        if *body == b"?" {
            return true;
        }
        if body.len() > 4087 {
            return false;
        }
        let Ok(body) = std::str::from_utf8(body) else {
            return false;
        };
        let mut state = None;
        let mut id = "";
        for pair in body.split(':') {
            let Some((key, value)) = pair.split_once('=') else {
                continue;
            };
            if !value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.,+/=-".contains(&b))
            {
                if key == "id" || key == "state" {
                    return false;
                }
                continue;
            }
            match key {
                "state" => state = Some(value),
                "id" => id = value,
                _ => {}
            }
        }
        if !id.is_empty() {
            return false;
        }
        let phase = match state {
            Some("idle") => Some(Phase::Idle),
            Some("working") => Some(Phase::Working),
            Some("blocked") => Some(Phase::Blocked),
            Some("done") => Some(Phase::Done),
            Some("error") => Some(Phase::Error),
            Some("clear") => None,
            _ => return false,
        };
        if self.phase != phase {
            self.phase = phase;
            self.generation = self.generation.wrapping_add(1);
        }
        false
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
