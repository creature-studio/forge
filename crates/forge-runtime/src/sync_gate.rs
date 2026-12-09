//! Shared synchronized-frame gate for the native and raw-stream clients.
use std::time::{Duration, Instant};
#[derive(Debug, Default)]
pub struct FrameGate {
    pub filled: usize,
    pub active: bool,
    pub started: Option<Instant>,
}

impl FrameGate {
    pub const START: [u8; 8] = *b"\x1b[?2026h";
    pub const END: [u8; 8] = *b"\x1b[?2026l";
    pub const MAX_HOLD: Duration = Duration::from_millis(250);

    pub fn expire_if_due(&mut self) -> bool {
        if self.active && self.started.is_some_and(|t| t.elapsed() >= Self::MAX_HOLD) {
            self.active = false;
            self.started = None;
            true
        } else {
            false
        }
    }

    /// The parser must process the bytes regardless; returns whether the UI
    /// may publish its updated screen after processing this chunk.
    pub fn accept(&mut self, mut bytes: &[u8]) -> bool {
        let mut committed = self.expire_if_due();
        while !bytes.is_empty() {
            // Plain output cannot change the gate. Only examine candidate
            // escapes, retaining a partial prefix across PTY reads.
            if self.filled == 0 {
                let Some(start) = bytes.iter().position(|&byte| byte == b'\x1b') else {
                    break;
                };
                bytes = &bytes[start..];
            }
            let byte = bytes[0];
            bytes = &bytes[1..];
            if self.filled == Self::START.len() - 1 {
                if byte == Self::START[self.filled] {
                    self.active = true;
                    self.started = Some(Instant::now());
                } else if byte == Self::END[self.filled] {
                    self.active = false;
                    self.started = None;
                    committed = true;
                }
                self.filled = usize::from(byte == b'\x1b');
            } else if byte == Self::START[self.filled] {
                self.filled += 1;
            } else {
                self.filled = usize::from(byte == b'\x1b');
            }
        }
        committed || !self.active
    }
}

#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct GateState {
    pub prefix: usize,
    pub remaining_ms: u64,
}
impl FrameGate {
    pub fn checkpoint(&self) -> GateState {
        GateState {
            prefix: self.filled,
            remaining_ms: self.started.filter(|_| self.active).map_or(0, |t| {
                Self::MAX_HOLD.saturating_sub(t.elapsed()).as_millis() as u64
            }),
        }
    }
    pub fn restore(state: GateState) -> Self {
        let remaining = Duration::from_millis(state.remaining_ms).min(Self::MAX_HOLD);
        let active = !remaining.is_zero();
        Self {
            filled: state.prefix.min(Self::START.len() - 1),
            active,
            started: active.then(|| Instant::now() - (Self::MAX_HOLD - remaining)),
        }
    }
}
