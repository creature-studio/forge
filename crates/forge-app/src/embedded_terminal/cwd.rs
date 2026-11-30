//! Decode passive OSC 7 metadata. Never performs filesystem or UI operations.
use std::path::PathBuf;
use std::sync::OnceLock;

/// Read the direct child cwd only when making a recovery snapshot.
/// No shell hooks, polling, or changes to the user's startup files.
pub(super) fn process_directory(pid: Option<u32>) -> Option<PathBuf> {
    #[cfg(target_os = "linux")]
    {
        let path = std::fs::read_link(format!("/proc/{}/cwd", pid?)).ok()?;
        (path.is_absolute() && path.is_dir()).then_some(path)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = pid;
        None
    }
}

pub(super) fn parse_local_report(payload: &[u8]) -> Option<PathBuf> {
    static HOST: OnceLock<String> = OnceLock::new();
    let host = HOST.get_or_init(|| gethostname::gethostname().to_string_lossy().into_owned());
    parse(payload, host)
}

fn parse(payload: &[u8], local_host: &str) -> Option<PathBuf> {
    if payload.len() > 8192 {
        return None;
    }
    let uri = std::str::from_utf8(payload).ok()?.strip_prefix("file://")?;
    let (host, tail) = uri.split_once('/')?;
    if !(host.is_empty()
        || host.eq_ignore_ascii_case("localhost")
        || (!local_host.is_empty() && host.eq_ignore_ascii_case(local_host)))
    {
        return None;
    }
    // Reject raw query/fragment and ambiguous UNC-like paths.
    if tail.starts_with('/') || tail.contains(['?', '#', '\\']) {
        return None;
    }
    let mut bytes = vec![b'/'];
    let mut encoded = tail.as_bytes().iter().copied();
    while let Some(byte) = encoded.next() {
        if byte == b'%' {
            let hi = char::from(encoded.next()?).to_digit(16)?;
            let lo = char::from(encoded.next()?).to_digit(16)?;
            let decoded = ((hi << 4) | lo) as u8;
            // Encoded separators are ambiguous and are not emitted by normal shell hooks.
            if matches!(decoded, b'/' | b'\\') {
                return None;
            }
            bytes.push(decoded);
        } else {
            bytes.push(byte);
        }
    }
    let path = String::from_utf8(bytes).ok()?;
    if path.chars().any(char::is_control) {
        return None;
    }
    #[cfg(windows)]
    let path = path.strip_prefix('/')?;
    let path = PathBuf::from(path);
    path.is_absolute().then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_remote_and_invalid_reports() {
        for uri in [
            "https://localhost/tmp",
            "file://remote/tmp",
            "file://localhost//server/share",
            "file:///tmp/%0A",
            "file:///tmp/%zz",
            "file:///tmp/%2fetc",
            "file:///tmp?query",
            "file://user@localhost/tmp",
        ] {
            assert_eq!(parse(uri.as_bytes(), "myhost"), None, "{uri}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn accepts_local_uri_and_utf8_percent_encoding() {
        for host in ["", "localhost", "MYHOST"] {
            let uri = format!("file://{host}/tmp/a%20b/%E4%B8%AD");
            assert_eq!(
                parse(uri.as_bytes(), "myhost"),
                Some(PathBuf::from("/tmp/a b/中"))
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn accepts_local_drive_uri() {
        assert_eq!(
            parse(b"file:///C:/Users/a%20b", "host"),
            Some(PathBuf::from("C:/Users/a b"))
        );
        assert_eq!(parse(b"file:///home/linux", "host"), None);
    }
}
