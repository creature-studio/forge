//! Strict Group-only evidence for AGY empty and Auto-mode composers.
//! Sampled from an actual root OSC Idle frame. Never infer native readiness
//! from a text-only prompt or expand the generic automatic-input path.
use forge_app::PromptState;
use forge_runtime::{program_status::Phase, FrameInfo, Row};

const PLACEHOLDER: &str = "Auto mode: edits & safe commands auto-approved (shift+tab to cycle)";
const FOOTER_LEFT: &str = "? for shortcuts";
const FOOTER_RIGHT: &str = "auto · Gemini Neon · medium";
// The observed theme's exact colors, rather than approximated grey text.
// An unknown theme/mode is intentionally not positive evidence.
const BORDER: u32 = 0x13c4043;
const PROMPT: u32 = 0x18ab4f8;
const GREY: u32 = 0x19aa0a6;
const MODE: u32 = 0x1f9ab00;

fn styled(row: &Row, start: usize, text: &str, fg: u32) -> bool {
    let Some(cells) = row.cells.get(start..start + text.chars().count()) else {
        return false;
    };
    cells.iter().zip(text.chars()).all(|(cell, ch)| {
        cell.0.chars().eq(std::iter::once(ch)) && cell.1 == fg && cell.2 == 0 && cell.3 == 0
    })
}

fn blank(row: &Row, start: usize, end: usize) -> bool {
    row.cells.get(start..end).is_some_and(|cells| {
        cells
            .iter()
            .all(|c| (c.0.is_empty() || c.0 == " ") && c.1 == 0 && c.2 == 0 && c.3 == 0)
    })
}

fn border(row: &Row) -> bool {
    row.cells
        .iter()
        .all(|c| c.0 == "─" && c.1 == BORDER && c.2 == 0 && c.3 == 0)
}

fn empty_cells(row: &Row, start: usize, end: usize) -> bool {
    row.cells.get(start..end).is_some_and(|cells| {
        cells
            .iter()
            .all(|c| c.0.is_empty() && c.1 == 0 && c.2 == 0 && c.3 == 0)
    })
}

pub(super) fn composer_ready(frame: &FrameInfo, rows: &[(u16, Row)], state: PromptState) -> bool {
    let v = &frame.view;
    // Waiting alone proves nothing. Only a contemporaneous original OSC Idle
    // record and the exact actual input placeholder can fill this gap.
    if !matches!(state, PromptState::Waiting | PromptState::Ready)
        || frame.program_status.phase != Some(Phase::Idle)
        || frame.program_status.generation == 0
        || frame.eof
        || frame.exit_code.is_some()
        || v.hide_cursor
        || v.alternate_screen
        || v.scrollback != 0
        || v.reply_overflow
        || v.mouse_mode != "None"
        || !v.bracketed_paste
        || v.application_keypad
        || v.application_cursor
    {
        return false;
    }
    let (r, col) = (usize::from(v.cursor.0), usize::from(v.cursor.1));
    let width = usize::from(v.cols);
    let count = usize::from(v.rows);
    if col != 2
        || r == 0
        || r + 2 >= count
        || width < PLACEHOLDER.len() + 2
        || rows.len() != count
        || rows
            .iter()
            .enumerate()
            .any(|(i, (n, row))| usize::from(*n) != i || row.cells.len() != width)
    {
        return false;
    }
    let row = |i: usize| &rows[i].1;
    let before = row(r - 1);
    let input = row(r);
    let after = row(r + 1);
    let footer = row(r + 2);
    if [before, input, after, footer].iter().any(|row| row.wrapped)
        || input.cells.first().is_none_or(|cell| cell.0 != ">")
        || !empty_cells(input, 1, 2)
        || rows[r + 3..]
            .iter()
            .any(|(_, row)| row.wrapped || !blank(row, 0, width))
    {
        return false;
    }

    // A visibly blank draft of literal spaces can otherwise be trimmed into
    // ">" by the legacy detector. Require actual unprinted cells, not spaces.
    // If a future renderer erases draft whitespace to identical terminal cells,
    // screen evidence alone cannot distinguish it; no stronger claim is made.
    let bare = empty_cells(input, 2, width);
    let described = styled(input, 2, PLACEHOLDER, GREY)
        && empty_cells(input, 2 + PLACEHOLDER.chars().count(), width);
    let known_theme = input.cells[0].1 == PROMPT || before.cells[0].1 == BORDER;
    let left = FOOTER_LEFT.chars().count();
    let right = width - FOOTER_RIGHT.chars().count();
    let known_box = border(before)
        && border(after)
        && styled(input, 0, ">", PROMPT)
        && right > left
        && styled(footer, 0, FOOTER_LEFT, GREY)
        && blank(footer, left, right)
        && styled(footer, right, "auto", MODE)
        && styled(footer, right + 4, " · Gemini Neon · medium", GREY);
    // Real AGY 1.6.3 can place either form near the top or the bottom. No
    // fixed row offset is required. The previous generic near-bottom path
    // remains available for older empty-composer themes, but cannot bypass
    // native Idle, literal-space rejection, or known-theme structural checks.
    let default_border = |row: &Row| {
        row.cells
            .iter()
            .all(|c| c.0 == "─" && c.1 == 0 && c.2 == 0 && c.3 == 0)
    };
    let legacy_default = state == PromptState::Ready
        && bare
        && !known_theme
        && styled(input, 0, ">", 0)
        && default_border(before)
        && default_border(after)
        && styled(footer, 0, FOOTER_LEFT, 0)
        && empty_cells(footer, left, width);
    if !((known_box && (bare || described)) || legacy_default) {
        return false;
    }
    // A visible dialog or active running cue vetoes this positive evidence.
    // A passive welcome banner may contain "esc to dismiss"; that alone is
    // not an approval/menu. We never send Escape or approval keys.
    let cues = [
        "esc to interrupt",
        "[stop]",
        "permission required",
        "permission request",
        "approval required",
        "approval request",
        "requires approval",
        "allow once",
        "always allow",
        "approve this",
        "trust this",
        "enter select",
        "enter to select",
        "enter confirm",
        "enter to confirm",
        "esc skip",
        "esc cancel",
        "esc to cancel",
        "select a model",
        "choose a model",
        "waiting for response",
        "thinking…",
    ];
    !rows[..r - 1].iter().any(|(_, row)| {
        let text = row
            .cells
            .iter()
            .map(|c| c.0.as_str())
            .collect::<String>()
            .to_ascii_lowercase();
        cues.iter().any(|cue| text.contains(cue))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use forge_runtime::{program_status::ProgramStatus, Cell, ViewInfo};
    fn sample() -> (FrameInfo, Vec<(u16, Row)>) {
        let mut rows: Vec<_> = (0..43)
            .map(|i| {
                (
                    i,
                    Row {
                        wrapped: false,
                        cells: vec![Cell(String::new(), 0, 0, 0); 144],
                    },
                )
            })
            .collect();
        let write = |row: &mut Row, start: usize, s: &str, fg| {
            for (i, c) in s.chars().enumerate() {
                row.cells[start + i] = Cell(c.to_string(), fg, 0, 0);
            }
        };
        write(&mut rows[11].1, 0, &"─".repeat(144), BORDER);
        write(&mut rows[12].1, 0, ">", PROMPT);
        write(&mut rows[12].1, 2, PLACEHOLDER, GREY);
        write(&mut rows[13].1, 0, &"─".repeat(144), BORDER);
        write(&mut rows[14].1, 0, FOOTER_LEFT, GREY);
        write(&mut rows[14].1, 117, "auto", MODE);
        write(&mut rows[14].1, 121, " · Gemini Neon · medium", GREY);
        write(
            &mut rows[5].1,
            0,
            "Introducing Gemini Helium · esc to dismiss",
            GREY,
        );
        let frame = FrameInfo {
            view: ViewInfo {
                revision: 44,
                output_cursor: 0,
                rows: 43,
                cols: 144,
                scrollback: 0,
                scrollback_len: 0,
                next_row: 43,
                cursor: (12, 2),
                hide_cursor: false,
                cursor_style: String::new(),
                alternate_screen: false,
                application_keypad: false,
                application_cursor: false,
                bracketed_paste: true,
                mouse_mode: "None".into(),
                mouse_encoding: String::new(),
                title: None,
                reply_overflow: false,
            },
            program_status: ProgramStatus {
                phase: Some(Phase::Idle),
                generation: 2,
            },
            row_hashes: vec![],
            eof: false,
            exit_code: None,
        };
        (frame, rows)
    }
    #[test]
    fn real_163_auto_placeholder_requires_native_idle_and_exact_style() {
        let (frame, rows) = sample();
        assert!(composer_ready(&frame, &rows, PromptState::Waiting));
        for phase in [
            None,
            Some(Phase::Working),
            Some(Phase::Blocked),
            Some(Phase::Error),
            Some(Phase::Done),
        ] {
            let mut f = frame.clone();
            f.program_status.phase = phase;
            assert!(!composer_ready(&f, &rows, PromptState::Waiting));
        }
        for state in [PromptState::Blocked, PromptState::Failed] {
            assert!(!composer_ready(&frame, &rows, state));
        }
        let mut f = frame.clone();
        f.view.cursor = (12, 3);
        assert!(!composer_ready(&f, &rows, PromptState::Waiting));
        let mut f = frame.clone();
        f.view.hide_cursor = true;
        assert!(!composer_ready(&f, &rows, PromptState::Waiting));
        let mut draft = rows.clone();
        // Identical text with normal input style and caret returned Home.
        for c in &mut draft[12].1.cells[2..69] {
            c.1 = 0;
        }
        assert!(!composer_ready(&frame, &draft, PromptState::Waiting));
        let mut edited = rows.clone();
        edited[12].1.cells[69] = Cell("x".into(), GREY, 0, 0);
        assert!(!composer_ready(&frame, &edited, PromptState::Waiting));
        let mut unknown = rows.clone();
        unknown[12].1.cells[2].1 = 0x1808080;
        assert!(!composer_ready(&frame, &unknown, PromptState::Waiting));
        let mut permission = rows.clone();
        for (i, c) in "Permission required, enter to confirm".chars().enumerate() {
            permission[9].1.cells[i] = Cell(c.to_string(), 0, 0, 0);
        }
        assert!(!composer_ready(&frame, &permission, PromptState::Waiting));
        let mut menu = rows.clone();
        for (i, c) in "Select a model · Enter select".chars().enumerate() {
            menu[15].1.cells[i] = Cell(c.to_string(), 0, 0, 0);
        }
        assert!(!composer_ready(&frame, &menu, PromptState::Waiting));
        let mut wrapped = rows.clone();
        wrapped[12].1.wrapped = true;
        assert!(!composer_ready(&frame, &wrapped, PromptState::Waiting));
    }
    #[test]
    fn bare_composer_at_actual_row8_and_bottom_rejects_printed_spaces_and_unsafe_modes() {
        let (frame, rows) = sample();
        for target in [8usize, 40] {
            let mut f = frame.clone();
            f.view.cursor = (target as u16, 2);
            let mut shape = rows.clone();
            for (_, row) in &mut shape {
                row.cells.fill(Cell(String::new(), 0, 0, 0));
            }
            for (i, source) in (11..=14).enumerate() {
                shape[target - 1 + i].1 = rows[source].1.clone();
            }
            shape[target].1.cells[2..].fill(Cell(String::new(), 0, 0, 0));
            let state = if target == 8 {
                PromptState::Waiting
            } else {
                PromptState::Ready
            };
            assert!(composer_ready(&f, &shape, state));
            let mut spaces = shape.clone();
            spaces[target].1.cells[2] = Cell(" ".into(), 0, 0, 0);
            assert!(!composer_ready(&f, &spaces, state));
            let mut styled_blank = shape.clone();
            styled_blank[target].1.cells[2].1 = GREY;
            assert!(!composer_ready(&f, &styled_blank, state));
            let mut draft = shape.clone();
            draft[target].1.cells[2] = Cell("x".into(), 0, 0, 0);
            assert!(!composer_ready(&f, &draft, state));
            let mut shifted = f.clone();
            shifted.view.cursor.1 = 3;
            assert!(!composer_ready(&shifted, &shape, state));
            let mut scrolled = f.clone();
            scrolled.view.scrollback = 1;
            assert!(!composer_ready(&scrolled, &shape, state));
            let mut menu = f.clone();
            menu.view.mouse_mode = "Press".into();
            assert!(!composer_ready(&menu, &shape, state));
            let mut no_paste = f.clone();
            no_paste.view.bracketed_paste = false;
            assert!(!composer_ready(&no_paste, &shape, state));
            let mut alternate = f.clone();
            alternate.view.alternate_screen = true;
            assert!(!composer_ready(&alternate, &shape, state));
            let mut unknown_theme = shape.clone();
            unknown_theme[target].1.cells[0].1 = 0x1808080;
            unknown_theme[target - 1].1.cells[0].1 = 0x1808080;
            assert!(!composer_ready(&f, &unknown_theme, state));

            let mut unset = f.clone();
            unset.program_status.phase = None;
            assert!(!composer_ready(&unset, &shape, state));
            let mut busy = f.clone();
            busy.program_status.phase = Some(Phase::Working);
            assert!(!composer_ready(&busy, &shape, state));
            let mut wrong = shape.clone();
            wrong[target + 1].1.cells[0].1 = 0;
            assert!(!composer_ready(&f, &wrong, state));
        }
    }
}
