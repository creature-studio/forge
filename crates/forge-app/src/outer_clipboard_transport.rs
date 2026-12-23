//! Outer OSC 5522 traffic alone may cross an explicitly enabled tmux passthrough.
use std::io::{self, Write};
use std::sync::OnceLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Transport {
    Disabled,
    Direct,
    Tmux,
}

pub(crate) fn current() -> Transport {
    static CURRENT: OnceLock<Transport> = OnceLock::new();
    *CURRENT.get_or_init(detect)
}

impl Transport {
    pub(crate) fn available(self) -> bool {
        self != Self::Disabled
    }

    fn frame(self, bytes: &[u8]) -> io::Result<Vec<u8>> {
        match self {
            Self::Disabled => Err(io::Error::other("Outer rich clipboard unavailable")),
            Self::Direct => Ok(bytes.to_vec()),
            Self::Tmux => {
                // tmux treats each doubled ESC as one literal byte within DCS.
                let mut out = b"\x1bPtmux;".to_vec();
                for &byte in bytes {
                    if byte == 0x1b {
                        out.push(byte);
                    }
                    out.push(byte);
                }
                out.extend_from_slice(b"\x1b\\");
                Ok(out)
            }
        }
    }

    pub(crate) fn write_mode(self, out: &mut impl Write, enabled: bool) -> io::Result<()> {
        out.write_all(&self.frame(if enabled {
            b"\x1b[?5522h"
        } else {
            b"\x1b[?5522l"
        })?)
    }

    pub(crate) fn write_query(self, out: &mut impl Write, query: &[u8]) -> io::Result<()> {
        // Only this module's existing outbound OSC 5522 read requests are
        // eligible. Do not expose generic raw passthrough to inner programs.
        if !query.starts_with(b"\x1b]5522;type=read:")
            || !query.ends_with(b"\x1b\\")
            || query[2..query.len() - 2]
                .iter()
                .any(|b| !b.is_ascii_graphic())
        {
            return Err(io::Error::other("Invalid outer clipboard query"));
        }
        out.write_all(&self.frame(query)?)
    }
}

#[cfg(unix)]
fn detect() -> Transport {
    use std::io::IsTerminal;
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Transport::Disabled;
    }
    let Some(tmux) = std::env::var_os("TMUX").filter(|s| !s.is_empty()) else {
        // A detached/incomplete tmux environment cannot prove permission.
        if std::env::var_os("TMUX_PANE").is_some()
            || std::env::var("TERM").is_ok_and(|s| s.starts_with("tmux"))
        {
            return Transport::Disabled;
        }
        return Transport::Direct;
    };
    let Some(socket) = tmux_socket(&tmux) else {
        return Transport::Disabled;
    };
    let Ok(pane) = std::env::var("TMUX_PANE") else {
        return Transport::Disabled;
    };
    if !pane
        .strip_prefix('%')
        .is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
    {
        return Transport::Disabled;
    }
    // Query only the inherited pane on the inherited local socket, without
    // creating a server or modifying any user option. Verify the actual TTY
    // rather than trusting TERM/TMUX_PANE alone (these may be stale).
    let Some(info) = query_tmux(socket, &pane) else {
        return Transport::Disabled;
    };
    let Some((tty, allow)) = info.trim_end().rsplit_once(' ') else {
        return Transport::Disabled;
    };
    if matches!(allow, "on" | "all") && same_tty(tty) {
        Transport::Tmux
    } else {
        Transport::Disabled
    }
}

#[cfg(unix)]
fn tmux_socket(tmux: &std::ffi::OsStr) -> Option<&std::ffi::OsStr> {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::FileTypeExt;
    let mut fields = tmux.as_bytes().rsplitn(3, |b| *b == b',');
    let session = fields.next()?;
    let pid = fields.next()?;
    if [session, pid]
        .iter()
        .any(|s| s.is_empty() || !s.iter().all(u8::is_ascii_digit))
    {
        return None;
    }
    let socket = std::ffi::OsStr::from_bytes(fields.next()?);
    let path = std::path::Path::new(socket);
    (path.is_absolute() && std::fs::metadata(path).is_ok_and(|m| m.file_type().is_socket()))
        .then_some(socket)
}

#[cfg(unix)]
fn same_tty(pane_tty: &str) -> bool {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    let Ok(pane) = std::fs::metadata(pane_tty) else {
        return false;
    };
    ["/dev/fd/0", "/dev/fd/1"].iter().all(|fd| {
        std::fs::metadata(fd).is_ok_and(|m| {
            m.file_type().is_char_device()
                && pane.file_type().is_char_device()
                && (m.dev(), m.rdev(), m.ino()) == (pane.dev(), pane.rdev(), pane.ino())
        })
    })
}

#[cfg(unix)]
fn query_tmux(socket: &std::ffi::OsStr, pane: &str) -> Option<String> {
    use std::io::Read;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};
    let mut child = Command::new("tmux")
        .arg("-S")
        .arg(socket)
        .args([
            "display-message",
            "-p",
            "-t",
            pane,
            "#{pane_tty} #{allow-passthrough}",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let until = Instant::now() + Duration::from_millis(400);
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(None) if Instant::now() < until => std::thread::sleep(Duration::from_millis(5)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let mut output = String::new();
    child
        .stdout
        .take()?
        .take(4096)
        .read_to_string(&mut output)
        .ok()?;
    Some(output)
}

#[cfg(not(unix))]
fn detect() -> Transport {
    Transport::Disabled
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn transport_frames_only_outer_5522() {
        let mut out = Vec::new();
        Transport::Direct.write_mode(&mut out, true).unwrap();
        assert_eq!(out, b"\x1b[?5522h");
        out.clear();
        Transport::Tmux.write_mode(&mut out, false).unwrap();
        assert_eq!(out, b"\x1bPtmux;\x1b\x1b[?5522l\x1b\\");
        let query = b"\x1b]5522;type=read:id=fixture:pw=cHc=;aW1hZ2UvcG5n\x1b\\";
        out.clear();
        Transport::Tmux.write_query(&mut out, query).unwrap();
        assert_eq!(
            out,
            b"\x1bPtmux;\x1b\x1b]5522;type=read:id=fixture:pw=cHc=;aW1hZ2UvcG5n\x1b\x1b\\\x1b\\"
        );
        assert!(
            Transport::Tmux
                .write_query(&mut out, b"\x1b]7501;working\x1b\\")
                .is_err()
        );
        assert!(
            Transport::Tmux
                .write_query(&mut out, b"\x1b]5522;type=read:\x1b]52;foo\x1b\\")
                .is_err()
        );
        assert!(Transport::Disabled.write_mode(&mut out, true).is_err());
    }

    #[test]
    #[ignore = "isolated tmux or direct PTY fixture only"]
    fn actual_transport() {
        let expected = std::env::var("FORGE_TEST_OUTER_TRANSPORT").unwrap();
        assert_eq!(format!("{:?}", detect()), expected);
        // Exercise the real output method only inside the caller's isolated
        // PTY. The probe captures synthetic bytes, never user clipboard data.
        if detect().available() {
            let mut out = io::stdout().lock();
            detect().write_mode(&mut out, true).unwrap();
            detect()
                .write_query(
                    &mut out,
                    b"\x1b]5522;type=read:id=fixture:pw=cHc=;aW1hZ2UvcG5n\x1b\\",
                )
                .unwrap();
            detect().write_mode(&mut out, false).unwrap();
            out.flush().unwrap();
        }
    }
}
