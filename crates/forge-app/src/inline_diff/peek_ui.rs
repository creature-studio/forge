//! Anchored Git change preview. Rendering is stateless: the caller owns the
//! selected source line, scroll offset, and mouse capture rectangle.
use super::{DiffLineKind, DiffSide, Hunk};
use ratatui::{
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Clear, Paragraph},
    Frame,
};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

const SURFACE: Color = Color::Rgb(23, 27, 35);
const HEADER: Color = Color::Rgb(31, 37, 47);
const BORDER: Color = Color::Rgb(72, 82, 97);
const MUTED: Color = Color::Rgb(138, 151, 169);
const FG: Color = Color::Rgb(210, 221, 234);
const GREEN: Color = Color::Rgb(110, 215, 155);
const RED: Color = Color::Rgb(240, 137, 143);
const BLUE: Color = Color::Rgb(120, 176, 245);
const MAX_WIDTH: u16 = 96;
const MAX_ROWS: usize = 12;
const HOVER_BG: Color = Color::Rgb(53, 64, 79);
const STAGE_HOVER: Color = Color::Rgb(35, 70, 53);
const UNSTAGE_HOVER: Color = Color::Rgb(37, 58, 84);
const DISCARD_HOVER: Color = Color::Rgb(83, 44, 49);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Action {
    StageToggle,
    Discard,
    Next,
    Previous,
    Close,
}

fn button_width(popup: Rect) -> u16 {
    // One character plus symmetric breathing room when the pane allows it.
    if popup.width >= 32 {
        3
    } else {
        2
    }
}

impl Action {
    fn presentation(
        self,
        side: DiffSide,
    ) -> (&'static str, &'static str, &'static str, Color, Color) {
        match self {
            Self::StageToggle if side == DiffSide::Staged => {
                ("−", "Unstage Change", "-", BLUE, UNSTAGE_HOVER)
            }
            Self::StageToggle => ("+", "Stage Change", "+", GREEN, STAGE_HOVER),
            Self::Discard => ("↶", "Discard Change", "x", RED, DISCARD_HOVER),
            Self::Next => ("↓", "Next Change", "n", FG, HOVER_BG),
            Self::Previous => ("↑", "Previous Change", "p", FG, HOVER_BG),
            Self::Close => ("×", "Close Peek", "Esc", FG, HOVER_BG),
        }
    }
}

fn toolbar(popup: Rect, side: DiffSide) -> impl Iterator<Item = (Action, Rect)> {
    let actions = [
        Action::Close,
        Action::Previous,
        Action::Next,
        Action::Discard,
        Action::StageToggle,
    ];
    actions
        .into_iter()
        .filter(move |action| *action != Action::Discard || side == DiffSide::Unstaged)
        .enumerate()
        .map(move |(i, action)| {
            let right = popup.right().saturating_sub(1);
            let width = button_width(popup);
            let x = right.saturating_sub((i as u16 + 1) * width);
            (action, Rect::new(x, popup.y, width, 1))
        })
}

pub(super) fn hit(popup: Rect, side: DiffSide, point: ratatui::layout::Position) -> Option<Action> {
    toolbar(popup, side).find_map(|(action, rect)| rect.contains(point).then_some(action))
}

fn clipped(text: &str, width: usize) -> String {
    if text.width() <= width {
        return text.to_owned();
    }
    if width == 0 {
        return String::new();
    }
    let mut result = String::new();
    let mut count = 0;
    for c in text.chars() {
        let w = c.width().unwrap_or(0);
        if count + w >= width {
            break;
        }
        result.push(if c.is_control() { ' ' } else { c });
        count += w;
    }
    result.push('…');
    result
}

fn rectangle(area: Rect, anchor: usize, scroll: usize, hunk: &Hunk) -> Option<Rect> {
    if area.width < 20 || area.height < 5 || hunk.lines.is_empty() {
        return None;
    }
    let visible = hunk.lines.len().min(MAX_ROWS);
    let height = (visible as u16 + 4).min(area.height);
    let width = area.width.saturating_sub(5).min(MAX_WIDTH);
    if width < 14 {
        return None;
    }
    let relative = anchor.saturating_sub(scroll) as u16;
    let anchor_y = area.y.saturating_add(relative);
    let space_below = area.bottom().saturating_sub(anchor_y.saturating_add(1));
    let space_above = anchor_y.saturating_sub(area.y);
    let y = if space_below >= height {
        anchor_y + 1
    } else if space_above >= height {
        anchor_y - height
    } else {
        area.bottom().saturating_sub(height)
    };
    Some(Rect::new(area.x + 5, y, width, height))
}

fn paint_row(frame: &mut Frame<'_>, rect: Rect, glyph: &str, style: Style) {
    for y in rect.y..rect.bottom() {
        for x in rect.x..rect.right() {
            frame.buffer_mut()[(x, y)]
                .set_symbol(glyph)
                .set_style(style);
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw(
    frame: &mut Frame<'_>,
    area: Rect,
    anchor: usize,
    source_scroll: usize,
    hunk: &Hunk,
    side: DiffSide,
    hunk_number: usize,
    hunk_count: usize,
    scroll_offset: usize,
    selected_source: Option<usize>,
    selected_rows: &std::collections::HashSet<usize>,
    is_hovered: impl Fn(Rect) -> bool,
) -> Option<(Rect, usize)> {
    let popup = rectangle(area, anchor, source_scroll, hunk)?;
    let visible_rows = popup.height.saturating_sub(4) as usize;
    let max_offset = hunk.lines.len().saturating_sub(visible_rows);
    let offset = scroll_offset.min(max_offset);
    let accent = if side == DiffSide::Staged {
        BLUE
    } else {
        GREEN
    };
    let side_label = if side == DiffSide::Staged {
        "STAGED"
    } else {
        "WORKTREE"
    };
    let add = hunk
        .lines
        .iter()
        .filter(|(kind, _)| *kind == DiffLineKind::Add)
        .count();
    let del = hunk
        .lines
        .iter()
        .filter(|(kind, _)| *kind == DiffLineKind::Delete)
        .count();

    frame.render_widget(Clear, popup);
    paint_row(frame, popup, " ", Style::default().fg(FG).bg(SURFACE));
    let left = popup.x;
    let right = popup.right() - 1;
    let top = popup.y;
    let bottom = popup.bottom() - 1;
    let outline = Style::default().fg(BORDER).bg(SURFACE);
    for y in top..=bottom {
        frame.buffer_mut()[(left, y)]
            .set_symbol("│")
            .set_style(outline);
        frame.buffer_mut()[(right, y)]
            .set_symbol("│")
            .set_style(outline);
    }
    for x in left..=right {
        frame.buffer_mut()[(x, top)]
            .set_symbol("─")
            .set_style(outline);
        frame.buffer_mut()[(x, bottom)]
            .set_symbol("─")
            .set_style(outline);
    }
    for (x, y, glyph) in [
        (left, top, "╭"),
        (right, top, "╮"),
        (left, bottom, "╰"),
        (right, bottom, "╯"),
    ] {
        frame.buffer_mut()[(x, y)]
            .set_symbol(glyph)
            .set_style(outline);
    }
    // A quiet surface and a narrow left accent separate Peek from the source.
    for y in top + 1..bottom {
        frame.buffer_mut()[(left, y)]
            .set_symbol("▏")
            .set_style(Style::default().fg(accent).bg(SURFACE));
    }
    for x in left + 1..right {
        frame.buffer_mut()[(x, top + 1)]
            .set_symbol(" ")
            .set_style(Style::default().bg(HEADER));
        frame.buffer_mut()[(x, top + 2)]
            .set_symbol("─")
            .set_style(Style::default().fg(BORDER).bg(SURFACE));
    }
    let title = Line::from(vec![
        Span::styled(" ◆ ", Style::default().fg(accent).bg(HEADER)),
        Span::styled(
            "Changes",
            Style::default()
                .fg(FG)
                .bg(HEADER)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!("  {side_label}"),
            Style::default().fg(accent).bg(HEADER),
        ),
    ]);
    // The title and icon strip share one calm header surface.
    paint_row(
        frame,
        Rect::new(left + 1, top, popup.width - 2, 1),
        " ",
        Style::default().bg(HEADER),
    );
    let actions_width = toolbar(popup, side)
        .map(|(_, rect)| rect.width)
        .sum::<u16>();
    let title_width = popup.width.saturating_sub(actions_width + 2);
    frame.render_widget(
        Paragraph::new(title),
        Rect::new(left + 1, top, title_width, 1),
    );
    let mut hovered = None;
    let selection_count = selected_rows.len();
    let selection_label = |verb: &str| {
        format!(
            "{verb} {selection_count} selected row{}",
            if selection_count == 1 { "" } else { "s" }
        )
    };
    let selected_stage_label = selection_label(if side == DiffSide::Staged {
        "Unstage"
    } else {
        "Stage"
    });
    let selected_discard_label = selection_label("Discard");
    for (action, rect) in toolbar(popup, side) {
        let (glyph, mut label, shortcut, color, hover_bg) = action.presentation(side);
        if selection_count > 0 {
            if action == Action::StageToggle {
                label = &selected_stage_label;
            }
            if action == Action::Discard {
                label = &selected_discard_label;
            }
        }
        let hot = is_hovered(rect);
        let inactive = hunk_count <= 1 && matches!(action, Action::Next | Action::Previous);
        let fg = if inactive {
            MUTED
        } else if hot || action == Action::StageToggle {
            color
        } else {
            MUTED
        };
        let bg = if hot {
            if inactive {
                HOVER_BG
            } else {
                hover_bg
            }
        } else {
            HEADER
        };
        let style = Style::default().fg(fg).bg(bg);
        // Paint the entire clickable cell, not merely the glyph.
        paint_row(frame, rect, " ", style);
        let x = rect.x + 1;
        frame.buffer_mut()[(x, rect.y)]
            .set_symbol(glyph)
            .set_style(if hot && !inactive {
                style.add_modifier(Modifier::BOLD)
            } else {
                style
            });
        if hot {
            hovered = Some((
                rect,
                if inactive { "No other changes" } else { label },
                if inactive { None } else { Some(shortcut) },
            ));
        }
    }
    let focus = selected_source
        .map(|n| format!("L{n}  ·  "))
        .unwrap_or_default();
    let summary = clipped(
        &format!(
            " Change {hunk_number}/{hunk_count} · {side_label} · {focus}{}",
            if selection_count > 0 {
                format!("{selection_count} selected")
            } else {
                hunk.header.clone()
            }
        ),
        popup.width.saturating_sub(5) as usize,
    );
    frame.render_widget(
        Paragraph::new(summary).style(Style::default().fg(MUTED).bg(HEADER)),
        Rect::new(left + 2, top + 1, popup.width.saturating_sub(4), 1),
    );
    // Deletion rows all anchor to the same surviving source line. Select
    // just one diff row to avoid an entire deleted block looking focused.
    let focused_row = selected_source.and_then(|source| {
        hunk.row_lines
            .iter()
            .enumerate()
            .find(|(i, line)| **line == Some(source) && hunk.lines[*i].0 == DiffLineKind::Add)
            .or_else(|| {
                hunk.row_lines.iter().enumerate().find(|(i, line)| {
                    **line == Some(source) && hunk.lines[*i].0 != DiffLineKind::Context
                })
            })
            .map(|(i, _)| i)
    });
    for (row, (kind, content)) in hunk
        .lines
        .iter()
        .enumerate()
        .skip(offset)
        .take(visible_rows)
    {
        let y = top + 3 + (row - offset) as u16;
        let source = hunk.row_lines.get(row).copied().flatten();
        let focused = Some(row) == focused_row;
        let selected = selected_rows.contains(&row);
        let (fg, mut bg, symbol) = match kind {
            DiffLineKind::Add => (
                Color::Rgb(188, 231, 205),
                if focused {
                    Color::Rgb(37, 80, 60)
                } else {
                    Color::Rgb(27, 51, 42)
                },
                "+",
            ),
            DiffLineKind::Delete => (
                Color::Rgb(245, 190, 194),
                if focused {
                    Color::Rgb(88, 45, 52)
                } else {
                    Color::Rgb(55, 36, 44)
                },
                "−",
            ),
            _ => (FG, SURFACE, " "),
        };
        if selected {
            bg = Color::Rgb(45, 70, 99);
        }
        let content_area = Rect::new(left + 1, y, popup.width - 2, 1);
        paint_row(frame, content_area, " ", Style::default().bg(bg).fg(fg));
        if focused || selected {
            frame.buffer_mut()[(left, y)]
                .set_symbol("┃")
                .set_style(Style::default().fg(accent).bg(bg));
        }
        let number = if *kind == DiffLineKind::Delete {
            "  ·".to_owned()
        } else {
            source.map_or_else(|| "  ·".to_owned(), |n| n.to_string())
        };
        let number = format!("{number:>5}");
        frame.render_widget(
            Paragraph::new(number)
                .style(Style::default().fg(if focused { FG } else { MUTED }).bg(bg)),
            Rect::new(left + 2, y, 5.min(popup.width.saturating_sub(4)), 1),
        );
        frame.render_widget(
            Paragraph::new(symbol).style(
                Style::default()
                    .fg(match kind {
                        DiffLineKind::Add => GREEN,
                        DiffLineKind::Delete => RED,
                        _ => MUTED,
                    })
                    .bg(bg)
                    .add_modifier(Modifier::BOLD),
            ),
            Rect::new(left + 8, y, 1, 1),
        );
        let shown = if matches!(kind, DiffLineKind::Add | DiffLineKind::Delete) {
            content.get(1..).unwrap_or(content)
        } else {
            content.as_str()
        };
        let text_width = popup.width.saturating_sub(13);
        let shown = clipped(shown, text_width as usize);
        frame.render_widget(
            Paragraph::new(shown).style(Style::default().fg(fg).bg(bg)),
            Rect::new(left + 10, y, text_width, 1),
        );
    }
    // The right border becomes a compact position indicator for long hunks.
    if hunk.lines.len() > visible_rows && visible_rows > 0 {
        let travel = visible_rows.saturating_sub(1);
        let row =
            offset.saturating_mul(travel) / hunk.lines.len().saturating_sub(visible_rows).max(1);
        frame.buffer_mut()[(right, top + 3 + row as u16)]
            .set_symbol("┃")
            .set_style(Style::default().fg(accent).bg(SURFACE));
    }
    let footer = format!(
        " +{add}  −{del}  ·  {}–{} / {} ",
        offset + 1,
        (offset + visible_rows).min(hunk.lines.len()),
        hunk.lines.len()
    );
    let footer = if selection_count > 0 {
        format!(" {selection_count} selected · click/drag · Ctrl/Shift ")
    } else {
        footer
    };
    let footer = clipped(&footer, popup.width.saturating_sub(5) as usize);
    frame.render_widget(
        Paragraph::new(footer).style(Style::default().fg(accent).bg(SURFACE)),
        Rect::new(left + 2, bottom, popup.width.saturating_sub(4), 1),
    );
    if popup.width >= 70 {
        frame.render_widget(
            Paragraph::new(if side == DiffSide::Staged {
                "− Unstage · n/p · Esc"
            } else {
                "+ Stage · x Discard · n/p · Esc"
            })
            .style(Style::default().fg(MUTED).bg(SURFACE)),
            Rect::new(right - 32, bottom, 31, 1),
        );
    }
    if let Some((rect, label, shortcut)) = hovered {
        let hint = forge_ui::Tooltip::new(label).shortcut(shortcut);
        let style = Style::default().fg(FG).bg(HEADER);
        let border = Style::default().fg(BORDER);
        // Prefer the source area above the popup, leaving the diff body
        // visible. Near the upper edge the shared tooltip flips below.
        let above = Rect::new(area.x, area.y, area.width, popup.y.saturating_sub(area.y));
        if hint.draw(frame, rect, above, style, border).is_none() {
            hint.draw(frame, rect, area, style, border);
        }
    }
    Some((popup, offset))
}

#[cfg(test)]
mod tests {
    use super::*;
    use forge_model::{DiffHunk, FileDiff};
    use std::sync::Arc;

    fn test_review() -> (DiffHunk, Arc<FileDiff>) {
        (
            DiffHunk {
                start: 0,
                end: 0,
                header: "@@".into(),
            },
            Arc::new(FileDiff {
                repo_root: Default::default(),
                path: "test".into(),
                side: DiffSide::Unstaged,
                lines: vec![],
                full_new_lines: None,
            }),
        )
    }

    #[test]
    fn long_and_wide_text_is_clipped_without_splitting_chinese() {
        assert_eq!(clipped("中文abc", 4), "中…");
        assert_eq!(clipped("abcd", 3), "ab…");
        assert_eq!(clipped("x", 2), "x");
    }

    #[test]
    fn selected_line_is_unique_and_popup_shows_patch_metadata() {
        let (review, diff) = test_review();
        let hunk = Hunk {
            review,
            diff,
            header: "@@ -30,4 +30,6 @@ fn run()".into(),
            lines: vec![
                (DiffLineKind::Context, " old".into()),
                (DiffLineKind::Delete, "-removed one".into()),
                (DiffLineKind::Delete, "-removed two".into()),
                (DiffLineKind::Add, "+new 中文".into()),
                (DiffLineKind::Context, " next".into()),
            ],
            patch_rows: vec![],
            row_lines: vec![Some(30), Some(31), Some(31), Some(31), Some(32)],
            marks: vec![],
        };
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(110, 23)).unwrap();
        let mut position = None;
        term.draw(|frame| {
            position = draw(
                frame,
                Rect::new(5, 2, 100, 20),
                31,
                30,
                &hunk,
                DiffSide::Unstaged,
                3,
                7,
                0,
                Some(31),
                &Default::default(),
                |_| false,
            );
        })
        .unwrap();
        let (popup, _) = position.unwrap();
        assert!(popup.width <= MAX_WIDTH);
        let display: String = term
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(display.contains("Changes") && display.contains("WORKTREE"));
        assert!(display.contains("Change 3/7") && display.contains("@@ -30,4"));
        assert!(
            display.contains("new 中 文") && display.contains("+1") && display.contains("−2"),
            "rendered peek: {display}"
        );
        // The two deleted lines share source anchor 31, but only the added
        // line should receive the selected-row background emphasis.
        let first_deleted_y = popup.y + 4;
        let second_deleted_y = popup.y + 5;
        let added_y = popup.y + 6;
        let x = popup.x + 12;
        let cells = term.backend().buffer();
        assert_eq!(
            cells[(x, first_deleted_y)].bg,
            cells[(x, second_deleted_y)].bg
        );
        assert_ne!(cells[(x, first_deleted_y)].bg, cells[(x, added_y)].bg);
        assert_eq!(cells[(popup.x, added_y)].symbol(), "┃");
        let close = toolbar(popup, DiffSide::Unstaged)
            .find(|(action, _)| *action == Action::Close)
            .unwrap()
            .1;
        assert_eq!(cells[(close.x + 1, close.y)].symbol(), "×");
    }

    #[test]
    fn toolbar_hit_regions_match_visible_actions_and_do_not_overlap() {
        for side in [DiffSide::Staged, DiffSide::Unstaged] {
            for width in [15, 30, 96] {
                let popup = Rect::new(10, 4, width, 8);
                let items = toolbar(popup, side).collect::<Vec<_>>();
                assert_eq!(items.len(), if side == DiffSide::Staged { 4 } else { 5 });
                for (action, rect) in &items {
                    for x in rect.x..rect.right() {
                        assert_eq!(
                            hit(popup, side, ratatui::layout::Position::new(x, rect.y)),
                            Some(*action)
                        );
                        assert_eq!(
                            hit(popup, side, ratatui::layout::Position::new(x, rect.y + 1)),
                            None
                        );
                        assert_eq!(
                            items
                                .iter()
                                .filter(|(_, other)| other
                                    .contains(ratatui::layout::Position::new(x, rect.y)))
                                .count(),
                            1
                        );
                    }
                }
                assert_eq!(
                    hit(
                        popup,
                        side,
                        ratatui::layout::Position::new(popup.x, popup.y)
                    ),
                    None
                );
            }
        }
    }

    #[test]
    fn popup_stays_in_pane_and_avoids_anchor_when_room_exists() {
        let (review, diff) = test_review();
        let hunk = Hunk {
            review,
            diff,
            header: "@@".into(),
            lines: vec![(DiffLineKind::Add, "+x".into()); 32],
            patch_rows: vec![],
            row_lines: vec![Some(1); 32],
            marks: vec![],
        };
        let pane = Rect::new(10, 3, 120, 35);
        let near_top = rectangle(pane, 4, 3, &hunk).unwrap();
        assert_eq!(near_top.y, 5);
        let near_bottom = rectangle(pane, 30, 3, &hunk).unwrap();
        assert!(near_bottom.bottom() <= pane.y + 27);
        assert_eq!(near_top.width, MAX_WIDTH);
        assert!(rectangle(Rect::new(0, 0, 20, 4), 1, 0, &hunk).is_none());
    }
}
