//! Positive local guard for an explicit image paste into a verified Codex PTY.
//! Check the live cursor and its adjacent footer, not the bottom of the screen:
//! no-alt-screen Codex can leave many blank rows below its composer.
use std::path::Path;

fn project_footer(line: &str, cwd: &Path) -> bool {
    let Some((model, place)) = line.trim().rsplit_once(" · ") else {
        return false;
    };
    if model.is_empty() || model.chars().count() > 100 {
        return false;
    }
    let place = place.trim();
    if Path::new(place).is_absolute() {
        return Path::new(place) == cwd;
    }
    if place == "~" || place.starts_with("~/") {
        return std::env::var_os("HOME").is_some_and(|home| {
            let dir = std::path::PathBuf::from(home);
            let rendered = place
                .strip_prefix("~/")
                .map_or(dir.clone(), |s| dir.join(s));
            rendered == cwd
        });
    }
    false
}

pub fn accepts(screen: &vt100::Screen, cwd: &Path) -> bool {
    if !screen.bracketed_paste() || screen.scrollback() != 0 || screen.hide_cursor() {
        return false;
    }
    let (row, col) = screen.cursor_position();
    let (rows, cols) = screen.size();
    if row >= rows.get() {
        return false;
    }
    let mut lines = screen.rows(0, cols.get()).skip(row as usize);
    let Some(line) = lines.next() else {
        return false;
    };
    let aligned = line.trim_start();
    let Some(rest) = aligned.strip_prefix('›') else {
        return false;
    };
    if (!rest.is_empty() && !rest.starts_with(' '))
        || (col as usize) < line.len().saturating_sub(aligned.len()) + 2
    {
        return false;
    }
    let tail = rest.trim_start();
    if tail.starts_with('/')
        || tail.split_once(['.', ')']).is_some_and(|(n, t)| {
            !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()) && t.starts_with(' ')
        })
    {
        return false;
    }
    // Only inspect rows adjacent to the live caret; hints in old output or
    // elsewhere on a modal are not evidence that the composer is focused.
    let hints: Vec<_> = lines
        .by_ref()
        .take(4)
        .filter(|s| !s.trim().is_empty())
        .collect();
    if lines.any(|s| !s.trim().is_empty())
        || hints.is_empty()
        || hints.iter().any(|s| {
            let s = s.to_ascii_lowercase();
            [
                "enter to confirm",
                "esc to cancel",
                "to select",
                "enter to continue",
            ]
            .iter()
            .any(|v| s.contains(v))
        })
    {
        return false;
    }
    let near_footer = hints.first().is_some_and(|s| project_footer(s, cwd));
    let shortcuts = hints.iter().any(|s| {
        let s = s.trim().to_ascii_lowercase();
        s.starts_with("? for shortcuts")
            || s.starts_with("← for agents · ? for shortcuts")
            || (s.ends_with("context left") && s.contains('%'))
    });
    near_footer || shortcuts
}

#[cfg(test)]
mod tests {
    use super::*;
    const REPO: &str = if cfg!(windows) {
        "C:/fixture/repo"
    } else {
        "/fixture/repo"
    };
    const OTHER_REPO: &str = if cfg!(windows) {
        "C:/other/repo"
    } else {
        "/other/repo"
    };
    fn check(row: u16, col: u16, visible: bool, mode: bool, body: &str) -> bool {
        let mut p = vt100::Parser::default();
        if mode {
            p.process(b"\x1b[?2004h");
        }
        p.process(body.as_bytes());
        p.process(format!("\x1b[{row};{col}H").as_bytes());
        if !visible {
            p.process(b"\x1b[?25l");
        }
        accepts(p.screen(), Path::new(REPO))
    }
    #[test]
    fn no_alt_screen_blank_and_existing_draft_are_composers() {
        let blank =
            format!("\x1b[8;1H› Ask Codex to do anything\x1b[10;1H  fixture-only default · {REPO}");
        let draft = format!("\x1b[8;1H› draft-ok\x1b[10;1H  fixture-only default · {REPO}");
        assert!(check(8, 3, true, true, &blank));
        assert!(check(8, 11, true, true, &draft));
        assert!(check(
            19,
            4,
            true,
            true,
            "\x1b[19;1H› x\x1b[21;1H? for shortcuts"
        ));
        assert!(!check(8, 3, false, true, &blank));
        assert!(!check(8, 3, true, false, &blank));
        assert!(!check(7, 3, true, true, &blank));
        assert!(!check(
            8,
            3,
            true,
            true,
            &format!("\x1b[8;1H› x\x1b[10;1Hfixture · {OTHER_REPO}")
        ));
        assert!(!check(
            8,
            3,
            true,
            true,
            "\x1b[8;1H› x\x1b[14;1H? for shortcuts"
        ));
    }
    #[test]
    fn menus_login_and_approval_are_not_attachment_targets() {
        assert!(!check(
            16,
            4,
            true,
            true,
            &format!("\x1b[7;1H› /model\x1b[16;1H› /\x1b[18;1Hfixture · {REPO}")
        ));
        assert!(!check(
            8,
            3,
            true,
            true,
            &format!("\x1b[8;1H› 1. Yes\x1b[10;1Hfixture · {REPO}")
        ));
        assert!(!check(
            8,
            3,
            true,
            true,
            "\x1b[6;1HAsk Codex to do anything\x1b[8;1HSign in\x1b[10;1H? for shortcuts"
        ));
        assert!(!check(
            8,
            3,
            true,
            true,
            &format!("\x1b[8;1H› x\x1b[10;1Hfixture · {REPO}\x1b[11;1HEnter to confirm")
        ));
    }
}
