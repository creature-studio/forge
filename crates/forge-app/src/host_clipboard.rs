//! Unified host clipboard access with headless/remote-terminal fallbacks.
//!
//! On Linux without a reachable X11 server (e.g. remote SSH/xterm, headless
//! hosts, stale `DISPLAY`), `arboard::Clipboard` either fails or blocks until
//! an X11 timeout. This module:
//! - skips X11 immediately when `DISPLAY` is unset;
//! - cools down after an X11 transport/timeout failure for the same `DISPLAY`
//!   so subsequent copy/paste gestures never hang;
//! - supports Wayland (`wl-copy` / `wl-paste`) when `WAYLAND_DISPLAY` is set;
//! - falls back to OSC 52 (stdout-locked) for clipboard writes so copy works
//!   in remote xterm / SSH / tmux sessions.

use std::io::Write;
use std::time::{Duration, Instant};

#[cfg(target_os = "linux")]
use std::ffi::{OsStr, OsString};
#[cfg(target_os = "linux")]
use std::sync::{Mutex, OnceLock};

const X11_COOLDOWN: Duration = Duration::from_secs(60);
#[cfg(all(target_os = "linux", not(test)))]
const MAX_PASTE_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CopyOutcome {
    Native,
    Osc52,
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ReadOutcome {
    Text(String),
    Empty,
    Unavailable,
}

#[derive(Default)]
struct X11CooldownState {
    #[cfg(target_os = "linux")]
    entry: Option<(OsString, Instant)>,
}

impl X11CooldownState {
    #[cfg(target_os = "linux")]
    fn is_blocked(&self, display: &OsStr, now: Instant) -> bool {
        self.entry
            .as_ref()
            .is_some_and(|(d, until)| d.as_os_str() == display && now < *until)
    }

    #[cfg(target_os = "linux")]
    fn mark_blocked(&mut self, display: OsString, now: Instant) {
        self.entry = Some((display, now + X11_COOLDOWN));
    }
}

#[cfg(target_os = "linux")]
fn x11_cooldown() -> &'static Mutex<X11CooldownState> {
    static STATE: OnceLock<Mutex<X11CooldownState>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(X11CooldownState::default()))
}

#[cfg(target_os = "linux")]
fn current_x11_display() -> Option<OsString> {
    std::env::var_os("DISPLAY").filter(|v| !v.is_empty())
}

#[cfg(all(target_os = "linux", not(test)))]
fn has_wayland_display() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty())
}

fn is_transport_error(err: &arboard::Error) -> bool {
    !matches!(
        err,
        arboard::Error::ContentNotAvailable
            | arboard::Error::ClipboardOccupied
            | arboard::Error::ConversionFailure
    )
}

#[cfg(all(target_os = "linux", not(test)))]
fn note_x11_failure() {
    if let Some(display) = current_x11_display() {
        if let Ok(mut guard) = x11_cooldown().lock() {
            guard.mark_blocked(display, Instant::now());
        }
    }
}

#[cfg(not(all(target_os = "linux", not(test))))]
#[allow(dead_code)]
fn note_x11_failure() {}

/// Try to open the native desktop clipboard (`arboard`).
///
/// On Linux this returns `None` immediately when `DISPLAY` is unset or when
/// X11 recently failed with a transport/timeout error for the current `DISPLAY`.
pub(crate) fn try_open_native() -> Option<arboard::Clipboard> {
    #[cfg(target_os = "linux")]
    let display = {
        let display = current_x11_display()?;
        if x11_cooldown()
            .lock()
            .is_ok_and(|guard| guard.is_blocked(&display, Instant::now()))
        {
            return None;
        }
        display
    };
    match arboard::Clipboard::new() {
        Ok(cb) => Some(cb),
        Err(_) => {
            #[cfg(target_os = "linux")]
            if let Ok(mut guard) = x11_cooldown().lock() {
                guard.mark_blocked(display, Instant::now());
            }
            None
        }
    }
}

#[cfg(all(target_os = "linux", not(test)))]
fn wl_copy(text: &str) -> bool {
    use std::process::{Command, Stdio};
    if !has_wayland_display() {
        return false;
    }
    let Ok(mut child) = Command::new("timeout")
        .args(["-s", "KILL", "0.5", "wl-copy"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    if let Some(mut stdin) = child.stdin.take() {
        if stdin.write_all(text.as_bytes()).is_err() {
            let _ = child.kill();
            let _ = child.wait();
            return false;
        }
    }
    child.wait().is_ok_and(|s| s.success())
}

#[cfg(all(target_os = "linux", not(test)))]
fn wl_paste_text() -> Option<String> {
    use std::io::Read;
    use std::process::{Command, Stdio};
    if !has_wayland_display() {
        return None;
    }
    let mut child = Command::new("timeout")
        .args(["-s", "KILL", "0.5", "wl-paste", "--no-newline"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut bytes = Vec::new();
    let read = child
        .stdout
        .take()?
        .take(MAX_PASTE_BYTES as u64 + 1)
        .read_to_end(&mut bytes);
    let status = child.wait().ok()?;
    if !status.success() || read.is_err() || bytes.len() > MAX_PASTE_BYTES {
        return None;
    }
    String::from_utf8(bytes).ok()
}

fn write_osc52_to(out: &mut impl Write, text: &str) -> bool {
    crossterm::execute!(
        out,
        crossterm::clipboard::CopyToClipboard::to_clipboard_from(text)
    )
    .and_then(|_| out.flush())
    .is_ok()
}

/// Write `text` to the outer terminal clipboard via OSC 52.
#[cfg(not(test))]
fn write_osc52(text: &str) -> bool {
    let mut stdout = std::io::stdout().lock();
    write_osc52_to(&mut stdout, text)
}

fn copy_with(native: impl FnOnce() -> bool, osc52: impl FnOnce() -> bool) -> CopyOutcome {
    if native() {
        CopyOutcome::Native
    } else if osc52() {
        CopyOutcome::Osc52
    } else {
        CopyOutcome::Unavailable
    }
}

/// Copy `text` to the native desktop clipboard, falling back to OSC 52.
pub(crate) fn copy_text(text: &str) -> CopyOutcome {
    #[cfg(test)]
    {
        let _ = text;
        CopyOutcome::Unavailable
    }
    #[cfg(not(test))]
    {
        copy_with(
            || {
                #[cfg(target_os = "linux")]
                if wl_copy(text) {
                    return true;
                }
                if let Some(mut cb) = try_open_native() {
                    match cb.set_text(text.to_owned()) {
                        Ok(()) => return true,
                        Err(err) if is_transport_error(&err) => note_x11_failure(),
                        Err(_) => {}
                    }
                }
                false
            },
            || write_osc52(text),
        )
    }
}

/// Copy `text` using a cached `arboard::Clipboard` handle (used by the editor),
/// falling back to OSC 52 when native clipboard is unavailable.
/// Returns `true` if the native desktop clipboard accepted the text.
pub(crate) fn write_cached_or_osc52(cached: &mut Option<arboard::Clipboard>, text: &str) -> bool {
    #[cfg(test)]
    {
        let _ = (cached, text);
        false
    }
    #[cfg(not(test))]
    {
        #[cfg(target_os = "linux")]
        if wl_copy(text) {
            return true;
        }
        if cached.is_none() {
            *cached = try_open_native();
        }
        let native = match cached.as_mut() {
            Some(cb) => match cb.set_text(text.to_owned()) {
                Ok(()) => true,
                Err(err) => {
                    if is_transport_error(&err) {
                        *cached = None;
                        note_x11_failure();
                    }
                    false
                }
            },
            None => false,
        };
        if !native {
            let _ = write_osc52(text);
        }
        native
    }
}

/// Read text from the native desktop clipboard using a cached handle (editor).
pub(crate) fn read_cached(cached: &mut Option<arboard::Clipboard>) -> Option<String> {
    #[cfg(test)]
    {
        let _ = cached;
        None
    }
    #[cfg(not(test))]
    {
        #[cfg(target_os = "linux")]
        if let Some(text) = wl_paste_text() {
            return Some(text);
        }
        if cached.is_none() {
            *cached = try_open_native();
        }
        match cached.as_mut()?.get_text() {
            Ok(text) => Some(text),
            Err(err) => {
                if is_transport_error(&err) {
                    *cached = None;
                    note_x11_failure();
                }
                None
            }
        }
    }
}

fn classify_read(result: Result<String, arboard::Error>) -> (ReadOutcome, bool) {
    match result {
        Ok(text) if text.is_empty() => (ReadOutcome::Empty, false),
        Ok(text) => (ReadOutcome::Text(text), false),
        Err(arboard::Error::ContentNotAvailable) => (ReadOutcome::Empty, false),
        Err(err) => (ReadOutcome::Unavailable, is_transport_error(&err)),
    }
}

/// Read text from the host clipboard for one-shot paste actions (e.g. terminal `Ctrl+Shift+V`).
pub(crate) fn read_text() -> ReadOutcome {
    #[cfg(test)]
    {
        ReadOutcome::Unavailable
    }
    #[cfg(not(test))]
    {
        #[cfg(target_os = "linux")]
        if let Some(text) = wl_paste_text() {
            return if text.is_empty() {
                ReadOutcome::Empty
            } else {
                ReadOutcome::Text(text)
            };
        }
        let Some(mut cb) = try_open_native() else {
            return ReadOutcome::Unavailable;
        };
        let (outcome, transport_err) = classify_read(cb.get_text());
        if transport_err {
            note_x11_failure();
        }
        outcome
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transport_error_classification_ignores_empty_or_busy() {
        assert!(!is_transport_error(&arboard::Error::ContentNotAvailable));
        assert!(!is_transport_error(&arboard::Error::ClipboardOccupied));
        assert!(!is_transport_error(&arboard::Error::ConversionFailure));
        assert!(is_transport_error(&arboard::Error::ClipboardNotSupported));
        assert!(is_transport_error(&arboard::Error::Unknown {
            description: "X11 server connection timed out because it was unreachable".into(),
        }));
    }

    #[test]
    fn copy_fallback_prefers_native_then_osc52() {
        assert_eq!(copy_with(|| true, || false), CopyOutcome::Native);
        assert_eq!(copy_with(|| false, || true), CopyOutcome::Osc52);
        assert_eq!(copy_with(|| false, || false), CopyOutcome::Unavailable);
    }

    #[test]
    fn osc52_writer_emits_base64_sequence() {
        let mut buf = Vec::new();
        assert!(write_osc52_to(&mut buf, "hello"));
        let seq = String::from_utf8(buf).expect("valid utf8");
        assert!(seq.starts_with("\x1b]52;c;"));
        assert!(seq.contains("aGVsbG8="));
    }

    #[test]
    fn read_classification_separates_empty_from_transport_failure() {
        assert_eq!(
            classify_read(Ok("abc".into())),
            (ReadOutcome::Text("abc".into()), false)
        );
        assert_eq!(
            classify_read(Ok(String::new())),
            (ReadOutcome::Empty, false)
        );
        assert_eq!(
            classify_read(Err(arboard::Error::ContentNotAvailable)),
            (ReadOutcome::Empty, false)
        );
        assert_eq!(
            classify_read(Err(arboard::Error::Unknown {
                description: "X11 server connection timed out because it was unreachable".into(),
            })),
            (ReadOutcome::Unavailable, true)
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn x11_cooldown_blocks_same_display_until_expiry() {
        let mut state = X11CooldownState::default();
        let t0 = Instant::now();
        let d1 = OsString::from("localhost:10.0");
        let d2 = OsString::from(":0");

        assert!(!state.is_blocked(&d1, t0));
        state.mark_blocked(d1.clone(), t0);

        assert!(state.is_blocked(&d1, t0 + Duration::from_secs(1)));
        assert!(!state.is_blocked(&d2, t0 + Duration::from_secs(1)));
        assert!(!state.is_blocked(&d1, t0 + X11_COOLDOWN));
    }
}
