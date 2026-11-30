//! Parse explicit source-location candidates from displayed terminal cells.
//! The caller chooses the base directory and validates the filesystem target.
use std::{ops::Range, path::PathBuf, sync::OnceLock};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Location {
    pub path: PathBuf,
    pub line: usize,
    pub column: Option<usize>,
}

pub(super) fn at(text: &str, byte: usize) -> Option<Location> {
    static PATTERN: OnceLock<regex::Regex> = OnceLock::new();
    let pattern = PATTERN.get_or_init(|| {
        regex::Regex::new(r#"(?:"[^"\r\n]+"|'[^'\r\n]+'|[^\s"'<>|:(),;]+(?::[\\/][^\s"'<>|:(),;]+)?):[0-9]+(?::[0-9]+)?"#).unwrap()
    });
    let span = pattern
        .find_iter(text)
        .find(|m| m.range().contains(&byte))?;
    // A substring of an unsupported URL, malformed token or location
    // must not be silently reinterpreted as a valid local file.
    if text[..span.start()]
        .chars()
        .next_back()
        .is_some_and(|c| !c.is_whitespace() && !matches!(c, '(' | '[' | '{' | '='))
    {
        return None;
    }
    if text[span.end()..]
        .chars()
        .next()
        .is_some_and(|c| !c.is_whitespace() && !matches!(c, ')' | ']' | '}' | ',' | ';' | ':'))
    {
        return None;
    }
    parse(span.as_str())
}

fn parse(token: &str) -> Option<Location> {
    let (prefix, last) = token.rsplit_once(':')?;
    let last: usize = last.parse().ok().filter(|n| *n > 0)?;
    let (path, line, column) = if let Some((path, number)) = prefix.rsplit_once(':') {
        if number.bytes().all(|b| b.is_ascii_digit()) {
            (
                path,
                number.parse::<usize>().ok().filter(|n| *n > 0)?,
                Some(last),
            )
        } else {
            (prefix, last, None)
        }
    } else {
        (prefix, last, None)
    };
    let path = path
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .or_else(|| path.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))
        .unwrap_or(path);
    if path.is_empty()
        || path.contains("://")
        || path.chars().any(char::is_control)
        || (!path.contains(['/', '\\', '.']))
    {
        return None;
    }
    Some(Location {
        path: PathBuf::from(path),
        line,
        column,
    })
}

/// Translate a terminal-cell click into a byte offset, including wide glyphs.
pub(super) fn row_offset(cells: &[Option<vt100::Cell>], column: usize) -> (String, Option<usize>) {
    let mut text = String::new();
    let mut selected = None;
    let mut previous: Option<Range<usize>> = None;
    for (x, cell) in cells.iter().enumerate() {
        if cell.as_ref().is_some_and(|c| c.is_wide_continuation()) {
            if x == column {
                selected = previous.as_ref().map(|r| r.start);
            }
            continue;
        }
        let start = text.len();
        let symbol = cell.as_ref().map(|c| c.contents()).unwrap_or("");
        text.push_str(if symbol.is_empty() { " " } else { symbol });
        if x == column {
            selected = Some(start);
        }
        previous = Some(start..text.len());
    }
    (text, selected)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_explicit_location_tokens() {
        let text = "  --> src/main.rs:42:9";
        assert_eq!(
            at(text, 12),
            Some(Location {
                path: "src/main.rs".into(),
                line: 42,
                column: Some(9)
            })
        );
        let quoted = r#" "/tmp/a b.rs":7"#;
        assert_eq!(at(quoted, 8).unwrap().path, PathBuf::from("/tmp/a b.rs"));
        let windows = r" C:\src\main.rs:19:2";
        assert_eq!(at(windows, 7).unwrap().line, 19);
        assert!(at("https://example.com:80", 12).is_none());
        assert!(at("src/a.rs:0", 5).is_none());
        assert!(at("src/a.rs:9:0", 5).is_none());
        assert!(at("12:34", 1).is_none());
    }
}
