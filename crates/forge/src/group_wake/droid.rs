//! Positive evidence only for Factory Droid's rendered (not physical) caret.
//! Unknown layouts stay pending. No screen text is parsed as an instruction.
use forge_runtime::{program_status::Phase, FrameInfo, Row};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Empty {
    Placeholder,
    Bare,
}

fn text(row: &Row) -> String {
    row.cells
        .iter()
        .map(|c| if c.0.is_empty() { " " } else { c.0.as_str() })
        .collect()
}

fn border(row: &Row, left: &str, right: &str) -> bool {
    let a = &row.cells;
    !row.wrapped
        && a.len() >= 24
        && a.first().is_some_and(|c| c.0 == left)
        && a.last().is_some_and(|c| c.0 == right)
        && a[1..a.len() - 1].iter().all(|c| c.0 == "─")
}

fn help(line: &str) -> bool {
    let mut line = line.trim();
    if let Some(timer) = line.strip_prefix("[⏱ ") {
        let Some((duration, rest)) = timer.split_once("] ") else {
            return false;
        };
        if duration.is_empty()
            || duration.len() > 16
            || !duration
                .chars()
                .all(|c| c.is_ascii_digit() || "dhms. ".contains(c))
        {
            return false;
        }
        line = rest;
    }
    line.strip_prefix("? for help")
        .is_some_and(|suffix| matches!(suffix.trim(), "" | "IDE ◌"))
}

fn tokens(line: &str) -> bool {
    let Some((path, numbers)) = line
        .trim()
        .strip_suffix(" tokens")
        .and_then(|s| s.rsplit_once(' '))
    else {
        return false;
    };
    path.contains('@')
        && path.contains(':')
        && numbers.split_once('/').is_some_and(|(a, b)| {
            [a, b]
                .iter()
                .all(|v| *v == "--" || (!v.is_empty() && v.bytes().all(|c| c.is_ascii_digit())))
        })
}

fn blank(c: &forge_runtime::Cell) -> bool {
    c.0 == " " || c.0.is_empty()
}

fn composer(row: &Row) -> Option<Empty> {
    let c = &row.cells;
    if row.wrapped
        || c.len() < 24
        || c[0].0 != "│"
        || !blank(&c[1])
        || c[2].0 != ">"
        || !blank(&c[3])
        || c.last()?.0 != "│"
        || c[4].3 != 16
    {
        return None;
    }
    let body = &c[4..c.len() - 1];
    let end = body.iter().rposition(|c| !blank(c));
    match end {
        None if body[1..].iter().all(|c| c.3 == 0) => Some(Empty::Bare),
        Some(end)
            if end > 4
                && body[0].0 == "T"
                && body[1..=end].iter().all(|c| c.3 == 2)
                && body[end + 1..].iter().all(|c| c.3 == 0) =>
        {
            let ghost: String = body[..=end].iter().map(|c| c.0.as_str()).collect();
            let words = ghost.strip_prefix("Try \"")?.strip_suffix('"')?;
            (!words.trim().is_empty() && !words.contains('"')).then_some(Empty::Placeholder)
        }
        _ => None,
    }
}

pub(super) fn classify(frame: &FrameInfo, rows: &[(u16, Row)]) -> Option<Empty> {
    let view = &frame.view;
    if frame.eof
        || frame.exit_code.is_some()
        || view.reply_overflow
        || !view.hide_cursor
        || view.alternate_screen
        || !view.bracketed_paste
        || view.scrollback != 0
        || view.cursor.1 != 0
        || !matches!(frame.program_status.phase, Some(Phase::Idle | Phase::Done))
        || rows.len() != usize::from(view.rows)
        || rows
            .iter()
            .enumerate()
            .any(|(i, (n, r))| usize::from(*n) != i || r.cells.len() != usize::from(view.cols))
    {
        return None;
    }
    // Anchor the box on the *active* bottom help + token rows, not any old
    // rounded box in agent output. Menus, multiline input and unknown themes/layouts fail closed.
    let last = rows
        .iter()
        .rposition(|(_, r)| r.cells.iter().any(|c| !blank(c)))?;
    if last < 4
        || usize::from(view.cursor.0) < last
        || !tokens(&text(&rows[last].1))
        || !help(&text(&rows[last - 1].1))
        || !border(&rows[last - 2].1, "╰", "╯")
        || !border(&rows[last - 4].1, "╭", "╮")
    {
        return None;
    }
    composer(&rows[last - 3].1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use forge_runtime::Cell;
    fn row(s: &str) -> Row {
        Row {
            wrapped: false,
            cells: s.chars().map(|c| Cell(c.to_string(), 0, 0, 0)).collect(),
        }
    }
    #[test]
    fn real_placeholder_is_not_a_literal_user_draft() {
        let mut r = row("│ > Try \"Review this branch\"        │");
        r.cells[4].3 = 16;
        for c in &mut r.cells[5..=27] {
            c.3 = 2;
        }
        assert_eq!(composer(&r), Some(Empty::Placeholder));
        r.cells[7].3 = 0;
        assert_eq!(composer(&r), None);
        for c in &mut r.cells {
            c.3 = 0;
        }
        r.cells[28].3 = 16;
        assert_eq!(composer(&r), None);
        r.cells[4].3 = 16;
        assert_eq!(composer(&r), None);
    }
    #[test]
    fn bare_cursor_is_evidence_not_authority() {
        let mut r = row("│ >                              │");
        r.cells[4].3 = 16;
        assert_eq!(composer(&r), Some(Empty::Bare)); // Caller must check submit + working→done + input epoch.
        r.cells[4].3 = 0;
        r.cells[5].3 = 16;
        assert_eq!(composer(&r), None);
        r.cells[4].3 = 16;
        r.cells[5].3 = 0;
        r.cells[7].0 = "x".into();
        assert_eq!(composer(&r), None);
        r.wrapped = true;
        assert_eq!(composer(&r), None);
    }
    #[test]
    fn footer_rejects_menus_and_accepts_observed_timer() {
        assert!(help("? for help            IDE ◌"));
        assert!(help("[⏱ 7s] ? for help      IDE ◌"));
        assert!(!help("Enter to approve    ? for help"));
        assert!(!help("? for help · choose"));
        assert!(tokens("user@host:/repo 13050/239000 tokens"));
        assert!(tokens("user@host:/repo --/-- tokens"));
        assert!(!tokens("Select an option"));
        assert!(!tokens("user@host:/repo abc/2 tokens"));
    }
}
