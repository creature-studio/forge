//! File-local find overlay and source-coordinate match highlighting.
use super::*;
use ratatui::{layout::Rect, style::Style, Frame};
use unicode_width::UnicodeWidthStr;

pub(super) fn highlight_file_find_matches(
    frame: &mut Frame<'_>,
    area: Rect,
    model: &App,
    theme: &forge_theme::Theme,
) {
    let find = &model.preview_state.find;
    if find.open && find.diff && matches!(model.preview_state.preview_mode, PreviewMode::Diff) {
        let scroll = model.preview_state.presentation.preview_scroll;
        let x = model.preview_state.presentation.preview_scroll_x;
        let first = find.matches.partition_point(|hit| hit.line <= scroll);
        for (index, hit) in find.matches.iter().enumerate().skip(first) {
            let row = hit.line - 1 - scroll;
            if row >= usize::from(area.height) {
                break;
            }
            let Some(column) = hit.column else { continue };
            for window in column.windows(area.width.into()) {
                let start = hit.start.saturating_sub(x);
                let end = hit
                    .end
                    .max(hit.start + 1)
                    .saturating_sub(x)
                    .min(window.len());
                for dx in start..end {
                    let pos = (area.x + (window.start + dx) as u16, area.y + row as u16);
                    if let Some(cell) = frame.buffer_mut().cell_mut(pos) {
                        if find.active == Some(index) {
                            cell.set_bg(forge_ui::to_color(theme.warning))
                                .set_fg(forge_ui::to_color(theme.panel_bg));
                        } else {
                            cell.set_bg(forge_ui::to_color(theme.selection_bg));
                        }
                    }
                }
            }
        }
        return;
    }
    if !find.open
        || find.matches.is_empty()
        || !matches!(model.preview_state.preview_mode, PreviewMode::File)
        || model.markdown_available() && !model.preview_state.markdown_code
    {
        return;
    }
    let cache = &model.preview_state.presentation.text_rows;
    let scroll = model.preview_state.presentation.preview_scroll;
    let bottom = scroll.saturating_add(area.height as usize);
    let mut index = find.matches.partition_point(|m| {
        cache
            .source_row_range(m.line)
            .is_some_and(|r| r.end <= scroll)
    });
    while index < find.matches.len() {
        let first = &find.matches[index];
        let Some(range) = cache.source_row_range(first.line) else {
            break;
        };
        if range.start >= bottom {
            break;
        }
        let stop = find.matches[index..].partition_point(|m| m.line == first.line) + index;
        if range.end > scroll {
            let mut byte_at = 0usize;
            let mut content_started = false;
            let mut current_hit = index;
            for visual_row in range {
                let Some(row) = cache.rows().get(visual_row) else {
                    continue;
                };
                let mut x = 0usize;
                for grapheme in row.styled_graphemes(Style::default()) {
                    let w = UnicodeWidthStr::width(grapheme.symbol);
                    if !content_started {
                        if grapheme.symbol == "│" {
                            content_started = true;
                        }
                        x += w;
                        continue;
                    }
                    let next = byte_at + grapheme.symbol.len();
                    if visual_row >= scroll && visual_row < bottom && w > 0 {
                        while current_hit < stop && find.matches[current_hit].end <= byte_at {
                            current_hit += 1;
                        }
                        if current_hit < stop
                            && find.matches[current_hit].start < next
                            && find.matches[current_hit].end > byte_at
                        {
                            let absolute_index = current_hit;
                            for dx in 0..w {
                                if x + dx < area.width as usize {
                                    let px = area.x + (x + dx) as u16;
                                    let py = area.y + (visual_row - scroll) as u16;
                                    if let Some(cell) = frame.buffer_mut().cell_mut((px, py)) {
                                        let active = find.active == Some(absolute_index);
                                        cell.set_bg(forge_ui::to_color(if active {
                                            theme.warning
                                        } else {
                                            theme.selection_bg
                                        }));
                                        if active {
                                            cell.set_fg(forge_ui::to_color(theme.panel_bg));
                                        }
                                    }
                                }
                            }
                        }
                    }
                    byte_at = next;
                    x += w;
                }
            }
        }
        index = stop;
    }
}

pub(super) fn draw_file_find_bar(
    frame: &mut Frame<'_>,
    area: Rect,
    model: &mut App,
    p: Palette,
) -> Rect {
    use crate::find_bar::{Field, Panel};
    let f = &mut model.preview_state.find;
    f.bar = if f.open {
        crate::find_bar::draw(
            frame,
            area,
            Panel {
                title: if f.diff {
                    " Find in Diff "
                } else {
                    " Find in file "
                },
                query: Field {
                    text: &f.query,
                    caret: f.cursor,
                    selection: f.selection(),
                },
                replacement: None,
                replace_focused: false,
                focused: f.input_active,
                match_case: f.match_case,
                whole_word: f.whole_word,
                regex: f.regex,
                error: f.error.as_deref(),
                pending: f.pending.is_some(),
                current: f.active,
                count: f.matches.len(),
                capped: f.capped,
            },
            p,
        )
    } else {
        Default::default()
    };
    f.bar.rect
}

#[cfg(test)]
mod tests {
    use super::*;
    use forge_ui::{PreviewView, TextLang};
    use ratatui::{backend::TestBackend, Terminal};

    #[tokio::test]
    async fn diff_find_pans_both_context_marks_without_painting_the_gutters() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = create_workspace_at(ColorMode::Ansi16, dir.path().to_owned());
        app.preview_state.preview_mode = PreviewMode::Diff;
        app.preview_state.presentation.preview_scroll = 2;
        app.preview_state.presentation.preview_scroll_x = 5;
        let find = &mut app.preview_state.find;
        find.open = true;
        find.diff = true;
        find.matches = vec![super::file_find::FileMatch {
            line: 3,
            column: Some(forge_ui::DiffColumn::Both),
            start: 4,
            end: 9,
        }];
        find.active = Some(0);
        let theme = forge_theme::Theme::modern_ide();
        let mut terminal = Terminal::new(TestBackend::new(32, 2)).unwrap();
        terminal
            .draw(|frame| {
                highlight_file_find_matches(frame, frame.area(), &app, &theme);
            })
            .unwrap();
        let marked: Vec<_> = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .enumerate()
            .filter_map(|(i, cell)| (cell.bg == forge_ui::to_color(theme.warning)).then_some(i))
            .collect();
        assert_eq!(marked, [7, 8, 9, 10, 23, 24, 25, 26]);
    }

    #[tokio::test]
    async fn selected_preview_query_uses_visible_selection_colors() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = create_workspace_at(ColorMode::Ansi16, dir.path().to_owned());
        app.preview_state.find.open = true;
        app.preview_state.find.input_active = true;
        app.preview_state.find.query = "a中文z".into();
        app.preview_state.find.cursor = 7;
        app.preview_state.find.anchor = Some(1);
        let p = crate::view::workspace_palette();
        let mut terminal = Terminal::new(TestBackend::new(70, 5)).unwrap();
        terminal
            .draw(|frame| {
                let area = frame.area();
                draw_file_find_bar(frame, area, &mut app, p);
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        for c in ["中", "文"] {
            assert!(buffer
                .content()
                .iter()
                .any(|cell| cell.symbol() == c && cell.bg == p.selection));
        }
        assert!(buffer
            .content()
            .iter()
            .any(|cell| cell.symbol() == "z" && cell.bg != p.selection));
    }

    #[tokio::test]
    async fn find_highlights_match_after_cjk_wrap_without_coloring_gutter() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = create_workspace_at(ColorMode::Ansi16, dir.path().to_owned());
        let source = "前缀中文".to_string() + &"a".repeat(12) + "needle尾部";
        let start = source.find("needle").unwrap();
        app.preview_state.find.open = true;
        app.preview_state.find.path = dir.path().join("code.log");
        app.preview_state.find.matches = vec![super::file_find::FileMatch {
            line: 1,
            column: None,
            start,
            end: start + 6,
        }];
        app.preview_state.find.active = Some(0);
        let theme = forge_theme::Theme::modern_ide();
        app.preview_state.presentation.text_rows.ensure(
            &theme,
            &[source],
            false,
            100,
            TextLang::Plain,
            22,
        );
        assert!(app.preview_state.presentation.text_rows.line_count() > 1);
        assert!(
            app.preview_state
                .presentation
                .text_rows
                .source_byte_to_row(1, start)
                > app.preview_state.presentation.text_rows.source_to_row(1),
            "visual find navigation must land on a continuation row"
        );
        let area = Rect::new(0, 0, 22, 5);
        let mut terminal = Terminal::new(TestBackend::new(22, 5)).unwrap();
        terminal
            .draw(|frame| {
                let mut scroll = 0;
                let mut cache = forge_ui::SplitRowsCache::default();
                forge_ui::draw_preview(
                    frame,
                    area,
                    &theme,
                    PreviewView::TextRows {
                        rows: app.preview_state.presentation.text_rows.rows(),
                    },
                    &mut scroll,
                    &mut cache,
                );
                highlight_file_find_matches(frame, area, &app, &theme);
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        let active_bg = forge_ui::to_color(theme.warning);
        let highlighted = buffer
            .content()
            .iter()
            .filter(|cell| cell.bg == active_bg)
            .map(|cell| cell.symbol().to_owned())
            .collect::<String>();
        assert_eq!(highlighted, "needle");
        assert_ne!(
            buffer.cell((4, 0)).unwrap().bg,
            active_bg,
            "gutter unaffected"
        );
    }
}
