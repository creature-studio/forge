use forge_runtime::{program_status::Phase, FrameInfo, Row};

const PLACEHOLDER: &str = "Build anything";

// An unfocused Grok leaves the hidden cursor in the transcript. Only the
// observed placeholder paint and exact shortcuts layout identify this input.
fn placeholder_origin(rows: &[(u16, Row)]) -> Option<(usize, usize)> {
    let r = rows.len().checked_sub(4)?;
    let cells = &rows[r].1.cells;
    let left = cells.iter().position(|c| c.0 == "│")?;
    let col = left + 4;
    let hint = cells.get(col..col + PLACEHOLDER.len())?;
    if !hint
        .iter()
        .zip(PLACEHOLDER.bytes())
        .all(|(c, b)| c.0.as_bytes() == [b] && (c.1, c.2, c.3) == (0x014e4e4e, 0x01141414, 0))
    {
        return None;
    }
    Some((r, col))
}

pub(super) fn composer_ready(frame: &FrameInfo, rows: &[(u16, Row)]) -> bool {
    let view = &frame.view;
    let origin = if view.hide_cursor {
        if !view.bracketed_paste || frame.program_status.phase != Some(Phase::Done) {
            return false;
        }
        let Some(origin) = placeholder_origin(rows) else {
            return false;
        };
        origin
    } else {
        (usize::from(view.cursor.0), usize::from(view.cursor.1))
    };
    if rows.len() != usize::from(view.rows)
        || rows.iter().enumerate().any(|(i, (n, row))| {
            usize::from(*n) != i
                || row.cells.len() != usize::from(view.cols)
                || (i.abs_diff(origin.0) <= 1 && row.wrapped)
        })
    {
        return false;
    }
    let mut text: Vec<String> = rows
        .iter()
        .map(|(_, row)| {
            row.cells
                .iter()
                .map(|cell| {
                    if cell.0.is_empty() {
                        " "
                    } else {
                        cell.0.as_str()
                    }
                })
                .collect::<String>()
                .trim_end()
                .to_owned()
        })
        .collect();
    if view.hide_cursor {
        if text[origin.0 + 3].trim_start() != "Ctrl+.:shortcuts" {
            return false;
        }
        // Normalize only the local snapshot for the existing box and menu checks.
        text[origin.0] = text[origin.0].replacen(PLACEHOLDER, &" ".repeat(PLACEHOLDER.len()), 1);
    }
    forge_app::grok_group_wake_prompt(&text, origin, view.alternate_screen)
}

#[cfg(test)]
mod tests {
    use super::*;
    use forge_runtime::Cell;

    #[test]
    fn placeholder_requires_the_entire_painted_hint() {
        let cells = " │ ❯ Build anything  │"
            .chars()
            .map(|c| Cell(c.to_string(), 0x014e4e4e, 0x01141414, 0))
            .collect();
        let mut rows = vec![
            (
                0,
                Row {
                    wrapped: false,
                    cells
                }
            );
            4
        ];
        assert_eq!(placeholder_origin(&rows), Some((0, 5)));
        rows[0].1.cells[18].1 = 0;
        assert_eq!(placeholder_origin(&rows), None);
        rows[0].1.cells[18].1 = 0x014e4e4e;
        rows[0].1.cells[18].0 = "x".into();
        assert_eq!(placeholder_origin(&rows), None);
        rows[0].1.cells.truncate(18);
        assert_eq!(placeholder_origin(&rows), None);
    }
}
