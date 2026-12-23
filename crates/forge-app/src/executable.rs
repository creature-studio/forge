//! Shell-safe command prefix for text typed into Agent terminals.
use std::path::Path;

const DELETED_SUFFIX: &[u8] = b" (deleted)";

/// The Forge command a reminder should tell an Agent to run.
///
/// Linux reports a replaced or removed binary as `/path/forge (deleted)`
/// through `/proc/self/exe`; that string is not an executable path. Use the
/// real path when it still exists (a rebuild normally recreates it), else the
/// bare `forge` name resolved through PATH. The result is always quoted.
pub fn command() -> String {
    let path = std::env::current_exe().ok();
    from_path(path.as_deref(), |p| p.is_file())
}

fn from_path(path: Option<&Path>, exists: impl Fn(&Path) -> bool) -> String {
    let usable = path.and_then(|path| {
        let text = path.to_str()?;
        match text.as_bytes().strip_suffix(DELETED_SUFFIX) {
            // The marker is ASCII, so the remaining prefix is valid UTF-8.
            Some(rest) => {
                let rest = Path::new(std::str::from_utf8(rest).ok()?);
                exists(rest).then(|| rest.to_owned())
            }
            None => Some(path.to_owned()),
        }
    });
    match usable.as_deref().and_then(Path::to_str) {
        Some(text) => shell_words::quote(text).into_owned(),
        None => "forge".to_owned(),
    }
}

/// Render command examples to the same executable used by launch/wake.
pub fn render_commands(text: &str) -> String {
    text.replace("`forge ", &format!("`{} ", command()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deleted_marker_is_never_emitted() {
        let deleted = Path::new("/opt/my tools/forge (deleted)");
        assert_eq!(
            from_path(Some(deleted), |p| p == Path::new("/opt/my tools/forge")),
            "'/opt/my tools/forge'"
        );
        assert_eq!(from_path(Some(deleted), |_| false), "forge");
    }

    #[test]
    fn live_and_unknown_paths_are_quoted_or_fall_back() {
        assert_eq!(
            from_path(Some(Path::new("/opt/forge")), |_| false),
            "/opt/forge"
        );
        assert_eq!(
            from_path(Some(Path::new("/o'p t/forge")), |_| true),
            "'/o'\\''p t/forge'"
        );
        assert_eq!(from_path(None, |_| true), "forge");
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            let bad = Path::new(std::ffi::OsStr::from_bytes(b"/opt/\xff/forge"));
            assert_eq!(from_path(Some(bad), |_| true), "forge");
        }
    }
}
