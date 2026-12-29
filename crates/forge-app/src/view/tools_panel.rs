//! Tool panel, search results and settings rendering.
use super::*;

pub(super) fn draw_tools(frame: &mut Frame<'_>, area: Rect, model: &mut App, p: Palette) {
    let p = dialog::modal_palette(p);
    if model
        .tools
        .panel
        .as_ref()
        .is_some_and(|panel| matches!(panel.kind, tools::PanelKind::Settings))
    {
        draw_settings(frame, area, model, p);
        return;
    }
    if model
        .tools
        .panel
        .as_ref()
        .is_some_and(|panel| matches!(panel.kind, tools::PanelKind::PathPicker(_)))
    {
        super::path_picker::draw_path_picker(frame, area, model, p);
        return;
    }
    if model
        .tools
        .panel
        .as_ref()
        .is_some_and(|panel| matches!(panel.kind, tools::PanelKind::Workspaces))
    {
        draw_workspaces(frame, area, model, p);
        return;
    }
    let escape_label = model.tools_escape_label();
    let loading = model.tools.pending_read.is_some();
    let context = model.tools.content_context.as_ref();
    let context_path = model.tools.context_path.as_deref();
    let Some(panel) = &mut model.tools.panel else {
        return;
    };
    if let Some(mode) = dialog::FormMode::from_panel(&panel.kind) {
        dialog::draw_form(frame, area, panel, p, mode);
        return;
    }
    if matches!(panel.kind, tools::PanelKind::Text) {
        dialog::draw_result(frame, area, panel, p);
        return;
    }
    if panel.is_menu_dropdown() {
        draw_dropdown_menu(frame, panel, p);
        return;
    }
    panel.area = area;
    panel.form_cancel = Rect::default();
    panel.form_submit = Rect::default();
    let border_help = if matches!(panel.kind, tools::PanelKind::Content) {
        format!(" Esc {escape_label} · ↑/↓ Results · Ctrl+PgUp/PgDn Context ")
    } else if panel.rows.is_empty() {
        format!(" Esc {escape_label} ")
    } else if matches!(panel.kind, tools::PanelKind::Commands) {
        format!(" ↑/↓ Select · Enter Run · Esc {escape_label} ")
    } else {
        format!(" ↑/↓ Select · Enter Open · Esc {escape_label} ")
    };
    let inner = dialog::list_body(dialog::draw_shell(
        frame,
        area,
        &panel.title,
        &border_help,
        p,
    ));
    let input_height = if panel.is_input() { 2 } else { 0 };
    let list_height = if panel.rows.is_empty() {
        0
    } else if matches!(
        panel.kind,
        tools::PanelKind::Commands
            | tools::PanelKind::Files
            | tools::PanelKind::Workspaces
            | tools::PanelKind::Sessions
            | tools::PanelKind::Git(_)
    ) {
        // Compact dialogs devote space to the available choices rather than
        // a large empty context/details region.
        inner
            .height
            .saturating_sub(input_height + 3)
            .min(panel.rows.len().min(u16::MAX as usize) as u16)
            .max(1)
    } else {
        (inner.height.saturating_sub(input_height + 3) / 2).max(1)
    };
    let rows = Layout::vertical([
        Constraint::Length(input_height),
        Constraint::Length(1),
        Constraint::Length(list_height),
        Constraint::Min(0),
    ])
    .split(inner);
    if panel.is_input() {
        let value = panel.input.value();
        let cursor = panel.input.visual_cursor();
        let start = cursor.saturating_sub(rows[0].width.saturating_sub(4) as usize);
        let mut skipped = 0;
        let mut skipped_chars = 0;
        let text: String = value
            .chars()
            .skip_while(|ch| {
                let width = unicode_width::UnicodeWidthChar::width(*ch).unwrap_or(0);
                if skipped + width <= start {
                    skipped += width;
                    skipped_chars += 1;
                    true
                } else {
                    false
                }
            })
            .collect();
        let selection = panel.query_selection_chars();
        if let Some(selection) = selection {
            let mut spans = vec![Span::raw("> ")];
            for (index, ch) in text.chars().enumerate() {
                let selected = selection.contains(&(skipped_chars + index));
                let style = if selected {
                    Style::default().fg(p.on_accent).bg(p.selection)
                } else {
                    Style::default()
                };
                spans.push(Span::styled(ch.to_string(), style));
            }
            frame.render_widget(Paragraph::new(Line::from(spans)), rows[0]);
        } else {
            frame.render_widget(Paragraph::new(format!("> {text}")), rows[0]);
        }
        if matches!(panel.kind, tools::PanelKind::Content) && rows[0].height > 1 {
            let mut flags = Vec::new();
            for (label, enabled) in [
                ("Alt+C Case", panel.match_case),
                ("Alt+W Word", panel.whole_word),
                ("Alt+R Regex", panel.regex),
            ] {
                flags.push(Span::styled(
                    format!(" {} {} ", if enabled { "✓" } else { "·" }, label),
                    Style::default()
                        .fg(if enabled { p.accent } else { p.fg_dim })
                        .add_modifier(if enabled {
                            Modifier::BOLD
                        } else {
                            Modifier::empty()
                        }),
                ));
            }
            frame.render_widget(
                Paragraph::new(Line::from(flags)),
                Rect::new(rows[0].x, rows[0].y + 1, rows[0].width, 1),
            );
        }
        if rows[0].width > 2 {
            frame.set_cursor_position((
                rows[0].x + 2 + (cursor.saturating_sub(skipped) as u16).min(rows[0].width - 3),
                rows[0].y,
            ));
        }
    }
    let message = if loading
        && !matches!(
            panel.kind,
            tools::PanelKind::Files | tools::PanelKind::Content
        ) {
        format!("Loading… {}", panel.message)
    } else if panel.message.is_empty() && matches!(panel.kind, tools::PanelKind::Content) {
        panel.detail.clone()
    } else {
        panel.message.clone()
    };
    let message_color = if panel.message.is_empty() {
        p.fg_dim
    } else {
        p.warning
    };
    frame.render_widget(
        Paragraph::new(message).style(Style::default().fg(message_color)),
        rows[1],
    );
    if matches!(panel.kind, tools::PanelKind::Content) {
        let body = Rect::new(
            inner.x,
            rows[2].y,
            inner.width,
            inner.bottom().saturating_sub(rows[2].y),
        );
        draw_content_search(
            frame,
            body,
            panel,
            model.files.root(),
            context_path,
            context,
            loading,
            p,
        );
        return;
    }
    let previous_height = panel.list_area.height;
    panel.list_area = rows[2];
    if previous_height != panel.list_area.height {
        panel.show_selected();
    }
    panel.list_offset = panel.list_offset.min(
        panel
            .rows
            .len()
            .saturating_sub(panel.list_area.height as usize),
    );
    let offset = panel.list_offset;
    for (i, row) in panel
        .rows
        .iter()
        .enumerate()
        .skip(offset)
        .take(rows[2].height as usize)
    {
        let label = if matches!(panel.kind, tools::PanelKind::Files) {
            quick_path_caption(&row.label, rows[2].width.saturating_sub(2) as usize)
        } else {
            row.label
                .chars()
                .map(|c| if c.is_control() { ' ' } else { c })
                .collect()
        };
        let style = if i == panel.selected {
            Style::default()
                .fg(p.on_accent)
                .bg(p.selection)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(p.fg)
        };
        frame.render_widget(
            Paragraph::new(format!(
                "{} {label}",
                if i == panel.selected { "›" } else { " " }
            ))
            .style(style),
            Rect::new(rows[2].x, rows[2].y + (i - offset) as u16, rows[2].width, 1),
        );
    }
    let detail_lines = wrap_detail(&panel.detail, rows[3].width.max(1) as usize);
    panel.scroll_limit = detail_lines.len().saturating_sub(rows[3].height as usize);
    let details = Paragraph::new(detail_lines);
    panel.scroll = panel.scroll.min(panel.scroll_limit);
    frame.render_widget(
        details
            .scroll((panel.scroll.min(u16::MAX as usize) as u16, 0))
            .style(Style::default().fg(p.fg_dim)),
        rows[3],
    );
}

/// Full-line and excerpt highlights share one range renderer. In an excerpt,
/// offsets are measured against its original line, not the displayed label.
pub(super) fn content_line(
    text: &str,
    width: usize,
    matcher: Option<&forge_fs::workspace::ContentMatcher>,
    p: Palette,
) -> Line<'static> {
    let ranges = matcher.map(|m| m.ranges(text)).unwrap_or_default();
    content_line_ranges(text, width, &ranges, 0, p)
}

fn content_line_ranges(
    text: &str,
    width: usize,
    ranges: &[std::ops::Range<usize>],
    text_start: usize,
    p: Palette,
) -> Line<'static> {
    use unicode_segmentation::UnicodeSegmentation;
    use unicode_width_editor::UnicodeWidthStr;
    if width == 0 {
        return Line::default();
    }
    let text_end = text_start.saturating_add(text.len());
    // Clip exact source ranges to this known excerpt; do not rerun a regex
    // against clipped text, where word boundaries and ^/$ would change.
    let local: Vec<_> = ranges
        .iter()
        .filter_map(|r| {
            if r.end < text_start || r.start > text_end || r.start > r.end {
                return None;
            }
            let start = r.start.saturating_sub(text_start).min(text.len());
            let end = r.end.saturating_sub(text_start).min(text.len());
            (text.is_char_boundary(start) && text.is_char_boundary(end)).then_some(start..end)
        })
        .collect();
    let safe_width = |part: &str| {
        if part.chars().any(char::is_control) {
            part.chars()
                .map(|c| if c.is_control() { ' ' } else { c })
                .collect::<String>()
                .width()
        } else {
            part.width()
        }
    };
    // Regex can match only a combining mark (or a codepoint inside
    // an emoji). Start at the surrounding grapheme in the complete line,
    // but do not measure or iterate its possibly multi-megabyte prefix.
    let (match_start, match_width) = local.first().map_or((0, 0), |r| {
        let floor = |pos| {
            let mut cursor = unicode_segmentation::GraphemeCursor::new(pos, text.len(), true);
            if cursor.is_boundary(text, 0).unwrap_or(true) {
                pos
            } else {
                cursor.prev_boundary(text, 0).ok().flatten().unwrap_or(pos)
            }
        };
        let ceil = |pos| {
            let mut cursor = unicode_segmentation::GraphemeCursor::new(pos, text.len(), true);
            if cursor.is_boundary(text, 0).unwrap_or(true) {
                pos
            } else {
                cursor.next_boundary(text, 0).ok().flatten().unwrap_or(pos)
            }
        };
        let start = floor(r.start);
        let end = if r.is_empty() { start } else { ceil(r.end) };
        // A very long match needn't have its exact width measured merely
        // to decide the amount of preceding context. It still retains its
        // original range and the visible part is highlighted precisely.
        let measured = if end - start > width.saturating_mul(16) {
            width
        } else {
            safe_width(&text[start..end]).min(width)
        };
        (start, measured)
    });
    let left_context = (width / 3).min(width.saturating_sub(1).saturating_sub(match_width));
    let mut window_start = match_start;
    let mut context_cells = 0usize;
    let mut cursor = unicode_segmentation::GraphemeCursor::new(match_start, text.len(), true);
    // Work backwards only as many graphemes as can fit in the viewport.
    // The step budget also bounds a run of zero-width graphemes.
    for _ in 0..width.saturating_mul(4) {
        if context_cells >= left_context || window_start == 0 {
            break;
        }
        let Some(previous) = cursor.prev_boundary(text, 0).ok().flatten() else {
            break;
        };
        let size = safe_width(&text[previous..window_start]);
        if context_cells.saturating_add(size) > left_context {
            break;
        }
        context_cells += size;
        window_start = previous;
    }
    let mut used = 0usize;
    let mut spans = Vec::new();
    // Prioritize the actual match in a one-cell pane instead of an ellipsis.
    if (window_start > 0 || text_start > 0) && width > 1 && match_width < width {
        spans.push(Span::raw("…"));
        used += 1;
    }
    for (offset, segment) in text[window_start..]
        .grapheme_indices(true)
        .take(width.saturating_mul(4).saturating_add(32))
    {
        let byte = window_start + offset;
        let size = safe_width(segment);
        if used.saturating_add(size) > width {
            break;
        }
        let end_byte = byte + segment.len();
        let style = if local
            .iter()
            .any(|r| r.start < end_byte && byte < r.end && !r.is_empty())
        {
            Style::default()
                .fg(p.bg)
                .bg(p.warning)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default()
        };
        used += size;
        let text = if segment.chars().any(char::is_control) {
            segment
                .chars()
                .map(|c| if c.is_control() { ' ' } else { c })
                .collect()
        } else {
            segment.to_owned()
        };
        spans.push(Span::styled(text, style));
    }
    Line::from(spans)
}

/// Relative paths retain their trailing parent and basename, rather than
/// overflowing the matched source or silently collapsing distinct paths.
fn search_path_tail(path: &Path, root: &Path, width: usize) -> String {
    use unicode_segmentation::UnicodeSegmentation;
    use unicode_width_editor::UnicodeWidthStr;
    let text: String = path
        .strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    if text.width() <= width {
        return text;
    }
    if width == 0 {
        return String::new();
    }
    let mut total = 1;
    let mut start = text.len();
    for (offset, g) in text.grapheme_indices(true).rev() {
        if total + g.width() > width {
            break;
        }
        total += g.width();
        start = offset;
    }
    format!("…{}", &text[start..])
}

// Keep the complete path whenever it fits. On narrow terminals never
// leave the user with only a shared directory prefix: show the filename
// first, then the beginning and end of its parent for disambiguation.
fn quick_path_caption(label: &str, width: usize) -> String {
    use unicode_segmentation::UnicodeSegmentation;
    use unicode_width_editor::UnicodeWidthStr;
    fn middle(s: &str, width: usize) -> String {
        if s.width() <= width {
            return s.to_owned();
        }
        if width == 0 {
            return String::new();
        }
        let prefix_budget = (width - 1) / 2;
        let (mut lead, mut lead_w) = (0, 0);
        for (at, g) in s.grapheme_indices(true) {
            if lead_w + g.width() > prefix_budget {
                break;
            }
            lead_w += g.width();
            lead = at + g.len();
        }
        let tail_budget = width - lead_w - 1;
        let (mut tail, mut tail_w) = (s.len(), 0);
        for (at, g) in s.grapheme_indices(true).rev() {
            if at < lead || tail_w + g.width() > tail_budget {
                break;
            }
            tail_w += g.width();
            tail = at;
        }
        format!("{}…{}", &s[..lead], &s[tail..])
    }
    let label: String = label
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    if label.width() <= width {
        return label;
    }
    let path = Path::new(&label);
    let (Some(name), Some(parent)) = (
        path.file_name().and_then(|s| s.to_str()),
        path.parent().and_then(Path::to_str),
    ) else {
        return middle(&label, width);
    };
    if width < 12 || parent.is_empty() {
        return middle(name, width);
    }
    let name = middle(name, width * 2 / 3);
    let dir = middle(parent, width.saturating_sub(name.width() + 2));
    format!("{name}  {dir}")
}

fn search_location(
    row: &tools::ToolRow,
) -> Option<(&Path, usize, Option<&forge_fs::workspace::SearchHit>)> {
    match &row.value {
        tools::RowValue::Content(hit) => Some((hit.path.as_path(), hit.line, Some(hit.as_ref()))),
        tools::RowValue::File(path, line) => Some((path.as_path(), *line, None)),
        _ => None,
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_content_search(
    frame: &mut Frame<'_>,
    area: Rect,
    panel: &mut tools::Panel,
    root: &Path,
    context_path: Option<&Path>,
    context: Option<&std::result::Result<forge_fs::workspace::ContentContext, String>>,
    updating: bool,
    p: Palette,
) {
    use unicode_width_editor::UnicodeWidthStr;
    let panes = if area.width >= 95 {
        Layout::horizontal([Constraint::Percentage(42), Constraint::Percentage(58)]).split(area)
    } else {
        Layout::vertical([Constraint::Percentage(45), Constraint::Percentage(55)]).split(area)
    };
    // Production scans capture one compiled matcher in the panel. Only older
    // hand-built File rows have no source ranges/matcher; retain their fixture
    // compatibility without compiling on every real repaint.
    let fallback_matcher = if panel.matcher.is_none()
        && !updating
        && !panel.message.starts_with("Failed:")
        && !panel.input.value().is_empty()
        && panel
            .rows
            .iter()
            .any(|row| matches!(&row.value, tools::RowValue::File(_, _)))
    {
        let options = forge_fs::workspace::SearchOptions {
            regex: panel.regex,
            match_case: panel.match_case,
            whole_word: panel.whole_word,
            ..Default::default()
        };
        forge_fs::workspace::ContentMatcher::with_options(panel.input.value(), &options).ok()
    } else {
        None
    };
    let compiled_matcher = panel.matcher.clone();
    let matcher = compiled_matcher.as_deref().or(fallback_matcher.as_ref());
    let list_block = Block::default().borders(Borders::ALL).title(format!(
        " {} results{} ",
        panel.rows.len(),
        if updating { " · Updating" } else { "" }
    ));
    let list = list_block.inner(panes[0]);
    frame.render_widget(list_block, panes[0]);
    let previous_height = panel.list_area.height;
    panel.list_area = list;
    if previous_height != list.height {
        panel.show_selected();
    }
    panel.list_offset = panel
        .list_offset
        .min(panel.rows.len().saturating_sub(list.height as usize));
    let offset = panel.list_offset;
    for (index, row) in panel
        .rows
        .iter()
        .enumerate()
        .skip(offset)
        .take(list.height as usize)
    {
        let location = search_location(row);
        let boundary = index == offset
            || location.map(|l| l.0)
                != panel
                    .rows
                    .get(index.saturating_sub(1))
                    .and_then(search_location)
                    .map(|l| l.0);
        let active = index == panel.selected;
        let style = if active {
            Style::default()
                .fg(p.on_accent)
                .bg(p.selection)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(p.fg)
        };
        let marker = if active {
            "› "
        } else if boundary {
            "◆ "
        } else {
            "│ "
        };
        let width = list.width.saturating_sub(2) as usize;
        let mut line = if let Some((path, number, Some(hit))) = location {
            let suffix = format!(":{number}  ");
            let path_budget = (width / 2).min(28).saturating_sub(suffix.width());
            let path_label = search_path_tail(path, root, path_budget);
            // Retain a path + line number on each one-row hit. The result
            // geometry remains identical for mouse selection/double-click.
            let prefix = if path_label.is_empty() {
                format!("{number}  ")
            } else {
                format!("{path_label}{suffix}")
            };
            let available = width.saturating_sub(prefix.width());
            let mut line = if hit.text.is_empty() {
                Line::from(Span::styled("(empty line)", Style::default().fg(p.fg_dim)))
            } else {
                content_line_ranges(&hit.text, available, &hit.match_ranges, hit.text_start, p)
            };
            line.spans.insert(
                0,
                Span::styled(
                    prefix,
                    Style::default().fg(if active { p.on_accent } else { p.fg_dim }),
                ),
            );
            line
        } else {
            content_line(&row.label, width, matcher, p)
        };
        line.spans.insert(0, Span::raw(marker));
        frame.render_widget(
            Paragraph::new(line).style(style),
            Rect::new(list.x, list.y + (index - offset) as u16, list.width, 1),
        );
    }
    let selected = panel.rows.get(panel.selected).and_then(|row| {
        search_location(row).map(|(path, line, hit)| (path, line, hit, row.label.as_str()))
    });
    let title = selected
        .map(|(path, line, hit, _)| {
            let count = panel
                .rows
                .iter()
                .filter(|row| search_location(row).is_some_and(|l| l.0 == path))
                .count();
            let full_line = context
                .filter(|_| context_path == Some(path))
                .and_then(|c| c.as_ref().ok())
                .and_then(|c| c.lines.get(line.saturating_sub(1)));
            // The character position remains available during context I/O. Real hits
            // are measured once on the scan worker, not once per frame on a long row.
            let column = hit
                .map(|h| h.first_column)
                .or_else(|| {
                    let text = full_line?;
                    let start = matcher?.ranges(text).first()?.start;
                    text.get(..start).map(|prefix| prefix.chars().count() + 1)
                })
                .map(|column| format!(":{column}"))
                .unwrap_or_default();
            let unit = if count == 1 {
                "matching line"
            } else {
                "matching lines"
            };
            let suffix = format!(":{line}{column} · {count} {unit} ");
            let path_budget = (panes[1].width as usize).saturating_sub(suffix.width() + 3);
            let path_label = search_path_tail(path, root, path_budget);
            format!(" {path_label}{suffix}")
        })
        .unwrap_or_else(|| " Context ".into());
    let block = Block::default().borders(Borders::ALL).title(title);
    let preview = block.inner(panes[1]);
    frame.render_widget(block, panes[1]);
    let Some((path, selected_line, hit, fallback)) = selected else {
        frame.render_widget(Paragraph::new("Type to search\nSelect a result to preview surrounding code\nEnter opens the exact line"), preview);
        panel.scroll_limit = 0;
        panel.scroll = 0;
        return;
    };
    let context = if context_path == Some(path) {
        context
    } else {
        None
    };
    match context {
        Some(Ok(context)) => {
            let height = preview.height as usize;
            let start = selected_line
                .saturating_sub(1)
                .saturating_sub((height / 2).min(5));
            panel.scroll_limit = context.lines.len().saturating_sub(start + height);
            panel.scroll = panel.scroll.min(panel.scroll_limit);
            for (index, text) in context
                .lines
                .iter()
                .enumerate()
                .skip(start + panel.scroll)
                .take(height)
            {
                let active = index + 1 == selected_line;
                let prefix = format!("{}{:>5} │ ", if active { "›" } else { " " }, index + 1);
                let width = preview.width.saturating_sub(9) as usize;
                // Selected result already carries exact full-line ranges.
                // In particular, do not rescan a 2 MiB line on every frame.
                let mut line = if let Some(hit) = hit.filter(|_| active) {
                    content_line_ranges(text, width, &hit.match_ranges, 0, p)
                } else {
                    content_line(text, width, matcher, p)
                };
                line.spans.insert(
                    0,
                    Span::styled(
                        prefix,
                        Style::default().fg(if active { p.accent } else { p.fg_dim }),
                    ),
                );
                let style = if active {
                    Style::default().bg(p.selection).fg(p.on_accent)
                } else {
                    Style::default().fg(p.fg)
                };
                frame.render_widget(
                    Paragraph::new(line).style(style),
                    Rect::new(
                        preview.x,
                        preview.y + (index - start - panel.scroll) as u16,
                        preview.width,
                        1,
                    ),
                );
            }
        }
        other => {
            let message = match other {
                Some(Err(error)) => error.as_str(),
                _ => "Loading context…",
            };
            panel.scroll_limit = 0;
            panel.scroll = 0;
            // An exact selected hit remains useful while the context file is
            // loading, even if the current matcher is no longer available.
            let excerpt = if let Some(hit) = hit {
                content_line_ranges(
                    &hit.text,
                    preview.width as usize,
                    &hit.match_ranges,
                    hit.text_start,
                    p,
                )
            } else {
                content_line(fallback, preview.width as usize, matcher, p)
            };
            frame.render_widget(
                Paragraph::new(vec![Line::from(message.to_owned()), excerpt])
                    .style(Style::default().fg(p.fg_dim)),
                preview,
            );
        }
    }
}

pub(super) fn draw_workspaces(frame: &mut Frame<'_>, area: Rect, model: &mut App, p: Palette) {
    use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

    fn safe_line(s: &str) -> String {
        s.chars()
            .map(|ch| if ch.is_control() { ' ' } else { ch })
            .collect()
    }

    fn clip_head(s: &str, max_width: usize) -> String {
        if s.width() <= max_width {
            return s.to_owned();
        }
        if max_width == 0 {
            return String::new();
        }
        if max_width == 1 {
            return "…".to_owned();
        }
        let mut used = 0;
        let mut out = String::new();
        for ch in s.chars() {
            let w = ch.width().unwrap_or(0);
            if used + w + 1 > max_width {
                break;
            }
            out.push(ch);
            used += w;
        }
        out.push('…');
        out
    }

    fn clip_tail(s: &str, max_width: usize) -> String {
        if s.width() <= max_width {
            return s.to_owned();
        }
        if max_width == 0 {
            return String::new();
        }
        let mut used = 1;
        let suffix: String = s
            .chars()
            .rev()
            .take_while(|ch| {
                used += ch.width().unwrap_or(0);
                used <= max_width
            })
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        format!("…{suffix}")
    }

    fn abbreviate_home(path: &Path) -> String {
        if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
            let home_path = Path::new(&home);
            if path == home_path {
                return "~".to_owned();
            }
            if let Ok(rel) = path.strip_prefix(home_path) {
                return format!("~/{}", rel.display());
            }
        }
        path.display().to_string()
    }

    fn paint_text(frame: &mut Frame<'_>, rect: Rect, text: &str, style: Style) {
        let rect = rect.intersection(frame.area());
        if rect.width == 0 || rect.height == 0 {
            return;
        }
        let buf = frame.buffer_mut();
        buf.set_style(rect, style);
        buf.set_stringn(rect.x, rect.y, text, rect.width as usize, style);
    }

    fn paint_spans(frame: &mut Frame<'_>, rect: Rect, spans: &[(&str, Style)], fill: Style) {
        let rect = rect.intersection(frame.area());
        if rect.width == 0 || rect.height == 0 {
            return;
        }
        let buf = frame.buffer_mut();
        buf.set_style(rect, fill);
        let mut x = rect.x;
        let right = rect.right();
        for (text, style) in spans {
            let remaining = right.saturating_sub(x) as usize;
            if remaining == 0 {
                break;
            }
            let (end_x, _) = buf.set_stringn(x, rect.y, text, remaining, *style);
            x = end_x;
        }
    }

    let escape_label = model.tools_escape_label();
    let current_root = model.files.root().to_path_buf();
    let Some(panel) = model.tools.panel.as_mut() else {
        return;
    };
    panel.area = area;
    panel.form_cancel = Rect::default();
    panel.form_submit = Rect::default();
    panel.scroll = 0;
    panel.scroll_limit = 0;
    let previous_height = panel.list_area.height;
    panel.list_area = Rect::default();

    let inner = dialog::draw_shell(frame, area, &panel.title, "", p);
    // Draw a single, non-duplicated footer on the bottom border with highlighted hotkeys.
    if area.width >= 6 && area.height >= 2 {
        let footer_y = area.bottom() - 1;
        let max_footer = area.width.saturating_sub(4) as usize;
        let dim = Style::default().fg(p.fg_dim).bg(p.bg);
        let key = Style::default()
            .fg(p.accent)
            .bg(p.bg)
            .add_modifier(Modifier::BOLD);
        let esc_text = format!(" {escape_label} ");
        let full: Vec<(&str, Style)> = vec![
            (" ↑/↓", key),
            (" Select · ", dim),
            ("Enter", key),
            (" Open · ", dim),
            ("O", key),
            (" Browse · ", dim),
            ("Esc", key),
            (esc_text.as_str(), dim),
        ];
        let medium: Vec<(&str, Style)> = vec![
            (" ", dim),
            ("Enter", key),
            (" Open · ", dim),
            ("O", key),
            (" Browse · ", dim),
            ("Esc", key),
            (esc_text.as_str(), dim),
        ];
        let compact: Vec<(&str, Style)> = vec![(" ", dim), ("Esc", key), (esc_text.as_str(), dim)];
        let span_width =
            |items: &[(&str, Style)]| -> usize { items.iter().map(|(s, _)| s.width()).sum() };
        let chosen = if span_width(&full) <= max_footer {
            Some(full)
        } else if span_width(&medium) <= max_footer {
            Some(medium)
        } else if span_width(&compact) <= max_footer {
            Some(compact)
        } else {
            None
        };
        if let Some(spans) = chosen {
            let w = span_width(&spans) as u16;
            paint_spans(frame, Rect::new(area.x + 2, footer_y, w, 1), &spans, dim);
        }
    }

    if inner.width < 4 || inner.height == 0 {
        return;
    }

    let pad = u16::from(inner.width >= 8);
    let body = Rect::new(
        inner.x + pad,
        inner.y,
        inner.width.saturating_sub(pad * 2),
        inner.height,
    );
    let bg_style = Style::default().fg(p.fg).bg(p.bg);
    let dim_style = Style::default().fg(p.fg_dim).bg(p.bg);
    let accent_style = Style::default().fg(p.accent).bg(p.bg);
    let accent_bold = accent_style.add_modifier(Modifier::BOLD);

    let workspace_count = panel
        .rows
        .iter()
        .filter(|row| matches!(row.value, tools::RowValue::Workspace(_)))
        .count();
    let query = panel.input.value();
    let empty_filter = !query.is_empty() && workspace_count == 0;

    // Row 0: Filter bar with accent prompt, muted placeholder, and right-aligned count.
    let filter_y = body.y;
    let count_badge = if body.width >= 28 {
        if workspace_count == 1 {
            "1 recent".to_owned()
        } else {
            format!("{workspace_count} recent")
        }
    } else {
        String::new()
    };
    let badge_reserve = if count_badge.is_empty() {
        0
    } else {
        count_badge.width() + 2
    };
    let input_width = (body.width as usize).saturating_sub(2 + badge_reserve);
    paint_text(
        frame,
        Rect::new(inner.x, filter_y, inner.width, 1),
        "",
        bg_style,
    );
    paint_text(frame, Rect::new(body.x, filter_y, 2, 1), "› ", accent_bold);
    if query.is_empty() {
        let placeholder = clip_head("Filter workspaces…", input_width);
        paint_text(
            frame,
            Rect::new(body.x + 2, filter_y, input_width as u16, 1),
            &placeholder,
            dim_style,
        );
        if input_width > 0 {
            frame.set_cursor_position((body.x + 2, filter_y));
        }
    } else {
        let cursor = panel.input.visual_cursor();
        let left = cursor.saturating_sub(input_width.saturating_sub(1));
        let mut cells = 0usize;
        let mut shown = 0usize;
        let mut text = String::new();
        for ch in query.chars() {
            let len = ch.width().unwrap_or(0);
            let end = cells + len;
            if end <= left {
                cells = end;
                continue;
            }
            if shown + len > input_width {
                break;
            }
            text.push(if ch.is_control() { ' ' } else { ch });
            shown += len;
            cells = end;
        }
        paint_text(
            frame,
            Rect::new(body.x + 2, filter_y, input_width as u16, 1),
            &text,
            bg_style,
        );
        if input_width > 0 {
            let cursor_col = cursor
                .saturating_sub(left)
                .min(input_width.saturating_sub(1));
            frame.set_cursor_position((body.x + 2 + cursor_col as u16, filter_y));
        }
    }
    if !count_badge.is_empty() {
        let badge_w = count_badge.width() as u16;
        paint_text(
            frame,
            Rect::new(body.right().saturating_sub(badge_w), filter_y, badge_w, 1),
            &count_badge,
            dim_style,
        );
    }

    if inner.height < 2 {
        return;
    }

    // Row 1: Subtle hairline separator between filter input and workspace list.
    let divider_y = inner.y + 1;
    let divider = "─".repeat(inner.width as usize);
    paint_text(
        frame,
        Rect::new(inner.x, divider_y, inner.width, 1),
        &divider,
        Style::default().fg(p.border).bg(p.bg),
    );

    let list_y = inner.y + 2;
    let remaining_h = inner.bottom().saturating_sub(list_y);
    if remaining_h == 0 {
        return;
    }

    // Reserve one row at the bottom for an empty-filter notice when needed.
    let list_cap = if empty_filter && remaining_h > 1 {
        remaining_h - 1
    } else {
        remaining_h
    };
    let visible = list_cap.min(panel.rows.len().min(u16::MAX as usize) as u16);
    panel.list_area = Rect::new(inner.x, list_y, inner.width, visible);
    if previous_height != visible {
        panel.show_selected();
    }
    panel.list_offset = panel
        .list_offset
        .min(panel.rows.len().saturating_sub(visible as usize));
    let offset = panel.list_offset;

    for (idx, row) in panel
        .rows
        .iter()
        .enumerate()
        .skip(offset)
        .take(visible as usize)
    {
        let row_y = list_y + (idx - offset) as u16;
        let selected = idx == panel.selected;
        let row_bg = if selected {
            Style::default()
                .fg(p.on_accent)
                .bg(p.selection)
                .add_modifier(Modifier::BOLD)
        } else {
            bg_style
        };
        paint_text(frame, Rect::new(inner.x, row_y, inner.width, 1), "", row_bg);

        let indicator = if selected { "› " } else { "  " };
        match &row.value {
            tools::RowValue::BrowseWorkspace => {
                let shortcut = "O";
                let show_shortcut = body.width >= 20;
                let right_reserve = if show_shortcut {
                    shortcut.width() + 2
                } else {
                    0
                };
                let label_budget = (body.width as usize).saturating_sub(4 + right_reserve);
                let label = clip_head("Open Folder…", label_budget);
                let plus_style = if selected { row_bg } else { accent_bold };
                let label_style = if selected { row_bg } else { bg_style };
                let spans = [
                    (indicator, row_bg),
                    ("+ ", plus_style),
                    (label.as_str(), label_style),
                ];
                paint_spans(
                    frame,
                    Rect::new(
                        body.x,
                        row_y,
                        body.width.saturating_sub(right_reserve as u16),
                        1,
                    ),
                    &spans,
                    row_bg,
                );
                if show_shortcut {
                    let key_style = if selected {
                        Style::default().fg(p.on_accent).bg(p.selection)
                    } else {
                        dim_style
                    };
                    paint_text(
                        frame,
                        Rect::new(body.right().saturating_sub(1), row_y, 1, 1),
                        shortcut,
                        key_style,
                    );
                }
            }
            tools::RowValue::Workspace(path) => {
                let is_current = path.as_path() == current_root.as_path();
                let name = path
                    .file_name()
                    .map(|n| safe_line(&n.to_string_lossy()))
                    .filter(|n| !n.is_empty())
                    .unwrap_or_else(|| safe_line(&path.to_string_lossy()));
                let parent = path
                    .parent()
                    .map(|parent| safe_line(&abbreviate_home(parent)))
                    .filter(|s| !s.is_empty());

                let badge = if is_current && body.width >= 26 {
                    "current"
                } else {
                    ""
                };
                let badge_reserve = if badge.is_empty() {
                    0
                } else {
                    badge.width() + 2
                };
                let left_width = (body.width as usize).saturating_sub(badge_reserve);
                let prefix_w = 4usize; // "› " + "● "
                let content_budget = left_width.saturating_sub(prefix_w);

                let dot = if is_current { "● " } else { "  " };
                let dot_style = if selected {
                    row_bg
                } else if is_current {
                    accent_style
                } else {
                    dim_style
                };
                let name_style = if selected {
                    row_bg
                } else if is_current {
                    bg_style.add_modifier(Modifier::BOLD)
                } else {
                    bg_style
                };
                let parent_style = if selected {
                    Style::default().fg(p.on_accent).bg(p.selection)
                } else {
                    dim_style
                };

                let shown_name = clip_head(&name, content_budget);
                let name_w = shown_name.width();
                let parent_budget = content_budget.saturating_sub(name_w + 2);
                let shown_parent = parent
                    .filter(|_| parent_budget >= 4)
                    .map(|par| clip_tail(&par, parent_budget));

                let mut spans: Vec<(&str, Style)> = vec![
                    (indicator, row_bg),
                    (dot, dot_style),
                    (shown_name.as_str(), name_style),
                ];
                if let Some(par) = shown_parent.as_deref() {
                    spans.push(("  ", parent_style));
                    spans.push((par, parent_style));
                }
                paint_spans(
                    frame,
                    Rect::new(body.x, row_y, left_width as u16, 1),
                    &spans,
                    row_bg,
                );
                if !badge.is_empty() {
                    let badge_w = badge.width() as u16;
                    let badge_style = if selected {
                        Style::default().fg(p.on_accent).bg(p.selection)
                    } else {
                        accent_style
                    };
                    paint_text(
                        frame,
                        Rect::new(body.right().saturating_sub(badge_w), row_y, badge_w, 1),
                        badge,
                        badge_style,
                    );
                }
            }
            _ => {
                let label = clip_head(
                    &safe_line(&row.label),
                    (body.width as usize).saturating_sub(2),
                );
                let spans = [(indicator, row_bg), (label.as_str(), row_bg)];
                paint_spans(
                    frame,
                    Rect::new(body.x, row_y, body.width, 1),
                    &spans,
                    row_bg,
                );
            }
        }
    }

    if empty_filter {
        let notice_y = list_y.saturating_add(visible);
        if notice_y < inner.bottom() {
            let notice = clip_head("    No matching recent workspaces", body.width as usize);
            paint_text(
                frame,
                Rect::new(body.x, notice_y, body.width, 1),
                &notice,
                dim_style,
            );
        }
    }
}

pub(super) fn draw_settings(frame: &mut Frame<'_>, area: Rect, model: &mut App, p: Palette) {
    let escape_label = model.tools_escape_label();
    let Some(panel) = model.tools.panel.as_mut() else {
        return;
    };
    let border_help = format!(" Up/Down Select · Enter/Space Toggle · Esc {escape_label} ");
    let inner = dialog::list_body(dialog::draw_shell(frame, area, "Settings", &border_help, p));
    panel.area = area;
    let previous_height = panel.list_area.height;
    panel.list_area = Rect::default();
    if inner.height < 3 || inner.width < 10 {
        return;
    }

    let header = " APPEARANCE & NAVIGATION ";
    frame.render_widget(
        Paragraph::new(header).style(Style::default().fg(p.accent).add_modifier(Modifier::BOLD)),
        Rect::new(inner.x, inner.y, inner.width, 1),
    );
    let rows_y = inner.y + 2;
    let visible = (inner.bottom().saturating_sub(rows_y)).min(panel.rows.len() as u16);
    panel.list_area = Rect::new(inner.x, rows_y, inner.width, visible);
    if previous_height != visible {
        panel.show_selected();
    }
    panel.list_offset = panel
        .list_offset
        .min(panel.rows.len().saturating_sub(visible as usize));
    let offset = panel.list_offset;
    for i in offset..(offset + visible as usize).min(panel.rows.len()) {
        let chosen = i == panel.selected;
        let style = if chosen {
            Style::default()
                .fg(p.on_accent)
                .bg(p.selection)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(p.fg).bg(p.bg)
        };
        let row_label = &panel.rows[i].label;
        let (label, raw_value) = row_label
            .rsplit_once(" [")
            .unwrap_or((row_label.as_str(), ""));
        let raw_value = raw_value.trim_end_matches(']');
        let value = match raw_value {
            "vscode-dark" => "[ VS Code Dark ]".to_owned(),
            "vscode-black" => "[ VS Code Black ]".to_owned(),
            "github-dark" => "[ GitHub Dark ]".to_owned(),
            "nord" => "[ Nord ]".to_owned(),
            "current" => "[ Current ]".to_owned(),
            "F4" => "[ Open F4 ]".to_owned(),
            "Open" => "[ Open ]".to_owned(),
            other => format!("[ {other} ]"),
        };
        let width = inner.width as usize;
        let content = format!(
            " {} {:width$} {}",
            if chosen { "›" } else { " " },
            label,
            value,
            width = width.saturating_sub(value.len() + 5).min(45)
        );
        frame.render_widget(
            Paragraph::new(content).style(style),
            Rect::new(inner.x, rows_y + (i - offset) as u16, inner.width, 1),
        );
    }
    let detail_y = rows_y.saturating_add(visible).saturating_add(1);
    if inner.bottom().saturating_sub(detail_y) > 0 {
        let desc = match panel.rows.get(panel.selected).map(|row| &row.value) {
            Some(tools::RowValue::Command(tools::Command::AddAgent)) => "Register an installed CLI. Forge checks its executable without running it. Set optional Leader instructions in the final step.",
            Some(tools::RowValue::AgentProfile(_)) => "Edit the name, launch command and Leader arguments. Clear the name to remove the profile. Existing sessions keep running.",
            Some(tools::RowValue::Command(tools::Command::TreeStickyScroll)) => "Pin expanded parent directories above the scrolled tree.\nApplies to Files, Git Changes/Staged and Commit History.",
            Some(tools::RowValue::Command(tools::Command::CompactFolders)) => "Join consecutive single-child folder paths into one row.\nApplies to Files, Git Changes/Staged and Commit History.",
            Some(tools::RowValue::Command(tools::Command::Hidden)) => "Show dotfiles in the Files tree.\n.git remains hidden; tracked changes in Git are unaffected.",
            Some(tools::RowValue::Command(tools::Command::CycleTheme)) => "Enter/Space cycles Current, VS Code Dark, VS Code Black, GitHub Dark and Nord.\nTheme changes apply immediately and persist across restarts.",
            Some(tools::RowValue::Command(tools::Command::ToggleCodeWrap)) => "Soft-wrap long source lines (default On). When Off, horizontal scrolling is enabled.\nAlt+Left/Right pans by eight columns; Alt+Home/End jumps to edges.",
            Some(tools::RowValue::Command(tools::Command::ToggleOverviewRuler)) => "Show a compact overview of Git changes, search hits and viewport position.",
            Some(tools::RowValue::Command(tools::Command::ToggleStagedGutter)) => "Show HEAD → Index staged changes in a secondary blue source gutter lane.\nCan overlap vivid unstaged markers; click the blue lane to peek.",
            Some(tools::RowValue::Command(tools::Command::ToggleUnstagedGutter)) => "Show Index → Working Tree changes in source line numbers.\nClick a changed number to inspect its unstaged hunk.",
            Some(tools::RowValue::Command(tools::Command::CycleAgentUiLanguage)) => model.config.ui_language.pick("Auto follows the system locale. Currently translates Agent-linked actions; other Forge UI remains English.", "Auto 跟随系统语言。当前仅翻译 Agent 联动操作，Forge 其他界面仍为英语。", "Auto はシステム言語に従います。現在は Agent 連携操作のみ翻訳します。", "Auto suit la langue du système. Seules les actions Agent sont traduites pour le moment."),
            Some(tools::RowValue::Command(tools::Command::CycleAgentReplyLanguage)) => model.config.ui_language.pick("Auto follows the interface preference. This changes the initial explanation prompt, not the Agent CLI interface.", "Auto 跟随界面语言。此设置影响解释提示词，不改变 Agent CLI 界面。", "Auto は表示言語に従います。Agent CLI 自体の表示は変更しません。", "Auto suit la langue de l’interface, sans modifier l’interface CLI de l’Agent."),
            Some(tools::RowValue::Command(tools::Command::SelectDefaultAgent)) => "Choose the agent used for contextual actions such as Explain this change. Separate from the default shell. The agent can read local code and may send it to its configured provider.",
            Some(tools::RowValue::Command(tools::Command::ConfigureProfiles)) => "Edit [terminal.profiles] in config.toml. Set agent = true for a custom agent; title/name, command, args, cwd and env configure its launch. Custom contextual agents can specify prompt_args with a single {prompt} token. Save to reload.",
            Some(tools::RowValue::Command(tools::Command::CycleTerminalPersistence)) => "Off: new sessions stop with Forge. Agents: keep Agent profiles only. All: keep every new shell and Agent running after Forge exits. Existing sessions are unchanged; closing a tab explicitly stops its process. Unix only.",
            Some(tools::RowValue::Command(tools::Command::CycleTerminalRestore)) => "Auto: reconnect live sessions or restore saved shells when entering Agent. Ask: choose saved tabs. Manual: open a new shell unless retained sessions need attention. No automatic replay of Agent commands.",
            Some(tools::RowValue::Command(tools::Command::ToggleTerminalHistory)) => "Save and restore recent terminal output locally. May include sensitive text. Turn Off to stop saving/restoring; live scrollback stays available.",
            Some(tools::RowValue::Command(tools::Command::HistoryFileView)) => "Tree groups files by directory. Flat lists files directly with their parent paths in CHANGES, STAGED and HISTORY.",
            Some(tools::RowValue::Command(tools::Command::ToggleConfirmSessionClose)) => "Ask before closing a live terminal session. Exited sessions close without confirmation.",
            Some(tools::RowValue::Command(tools::Command::CycleLiveSessionLimit)) => "Global live PTY limit across projects (8 / 16 / 32 / 64). Exited sessions do not count. Each project keeps at most eight live or saved sessions.",
            Some(tools::RowValue::Command(tools::Command::ToggleConfirmExit)) => "Ask before closing Forge with Ctrl+Q. Off exits immediately. Persistent sessions keep running; local sessions stop.",
            Some(tools::RowValue::Command(tools::Command::ToggleInlineBlame)) => "Show inline Git blame attribution in source previews.",
            _ => "Open the searchable F4 keyboard shortcuts view.\nExisting custom bindings remain unchanged.",
        };
        let detail = format!(" DESCRIPTION\n\n{desc}\n\nChanges save to ~/.forge/config.toml and survive a restart.\n{}",
            if panel.message.is_empty() { "" } else { &panel.message });
        frame.render_widget(
            Paragraph::new(detail).style(Style::default().fg(p.fg_dim)),
            Rect::new(
                inner.x,
                detail_y,
                inner.width,
                inner.bottom().saturating_sub(detail_y),
            ),
        );
    }
}

pub(super) fn wrap_detail(text: &str, width: usize) -> Vec<Line<'static>> {
    let mut out = Vec::new();
    for line in text.lines() {
        let mut cells = 0;
        let mut part = String::new();
        for ch in line.chars() {
            let ch = if ch == '\t' { ' ' } else { ch };
            let size = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
            if cells + size > width && !part.is_empty() {
                out.push(Line::from(std::mem::take(&mut part)));
                cells = 0;
            }
            part.push(ch);
            cells += size;
        }
        out.push(Line::from(part));
    }
    out
}

fn normalize_dropdown_shortcut(key: &str) -> String {
    key.replace("Ctrl-", "Ctrl+")
        .replace("Alt-", "Alt+")
        .replace("Shift-", "Shift+")
        .replace("Meta-", "Meta+")
}

fn split_dropdown_label(raw: &str) -> (String, Option<String>) {
    let clean: String = raw
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    if let Some((left, right)) = clean.rsplit_once("  ") {
        let key = normalize_dropdown_shortcut(right.trim());
        if !key.is_empty() {
            return (left.trim_end().to_string(), Some(key));
        }
    }
    (clean.trim_end().to_string(), None)
}

fn truncate_dropdown_text(text: &str, max_width: usize) -> String {
    use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};
    if text.width() <= max_width {
        return text.to_string();
    }
    if max_width == 0 {
        return String::new();
    }
    if max_width == 1 {
        return "…".to_string();
    }
    let mut out = String::new();
    let mut w = 0;
    for ch in text.chars() {
        let cw = ch.width().unwrap_or(0);
        if w + cw + 1 > max_width {
            break;
        }
        out.push(ch);
        w += cw;
    }
    out.push('…');
    out
}

fn draw_dropdown_menu(frame: &mut Frame<'_>, panel: &mut tools::Panel, p: Palette) {
    use unicode_width::UnicodeWidthStr;
    let screen = frame.area();
    if screen.width < 10 || screen.height < 4 {
        return;
    }
    let parsed: Vec<(String, Option<String>)> = panel
        .rows
        .iter()
        .map(|row| split_dropdown_label(&row.label))
        .collect();
    let max_key_w = parsed
        .iter()
        .filter_map(|(_, k)| k.as_ref().map(|s| s.width()))
        .max()
        .unwrap_or(0);
    let content_w = parsed
        .iter()
        .map(|(action, key)| {
            if key.is_some() {
                action.width() + 3 + max_key_w
            } else {
                action.width()
            }
        })
        .max()
        .unwrap_or(18);
    let width = ((content_w + 5).clamp(24, 76) as u16).min(screen.width);
    let max_rows = screen.height.saturating_sub(4).max(1) as usize;
    let visible_rows = panel.rows.len().clamp(1, max_rows) as u16;
    let height = visible_rows + 2;
    let anchor_x = panel.menu.map_or(0, |m| m.anchor_x());
    let x = anchor_x.min(screen.right().saturating_sub(width));
    let y = screen
        .y
        .saturating_add(1)
        .min(screen.bottom().saturating_sub(height));
    let rect = Rect::new(x, y, width, height);
    panel.area = rect;
    panel.form_cancel = Rect::default();
    panel.form_submit = Rect::default();
    frame.render_widget(Clear, rect);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(p.border))
        .style(Style::default().fg(p.fg).bg(p.surface));
    let inner = block.inner(rect);
    frame.render_widget(block, rect);
    let previous_height = panel.list_area.height;
    panel.list_area = inner;
    if previous_height != panel.list_area.height {
        panel.show_selected();
    }
    panel.list_offset = panel.list_offset.min(
        panel
            .rows
            .len()
            .saturating_sub(panel.list_area.height as usize),
    );
    if parsed.is_empty() {
        frame.render_widget(
            Paragraph::new(" No actions available")
                .style(Style::default().fg(p.fg_dim).bg(p.surface)),
            inner,
        );
        return;
    }
    let offset = panel.list_offset;
    let inner_w = inner.width as usize;
    let avail = inner_w.saturating_sub(3);
    for (i, (action, key)) in parsed
        .iter()
        .enumerate()
        .skip(offset)
        .take(inner.height as usize)
    {
        let selected = i == panel.selected;
        let base_style = if selected {
            Style::default()
                .fg(p.on_accent)
                .bg(p.selection)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(p.fg).bg(p.surface)
        };
        let key_style = if selected {
            Style::default().fg(p.on_accent).bg(p.selection)
        } else {
            Style::default().fg(p.fg_dim).bg(p.surface)
        };
        let prefix = if selected { "› " } else { "  " };
        let line = if let Some(key) = key.as_ref().filter(|k| avail > k.width() + 2) {
            let max_action_w = avail.saturating_sub(key.width() + 2);
            let action_disp = truncate_dropdown_text(action, max_action_w);
            let gap = avail.saturating_sub(action_disp.width() + key.width());
            Line::from(vec![
                Span::styled(prefix, base_style),
                Span::styled(action_disp, base_style),
                Span::styled(" ".repeat(gap), base_style),
                Span::styled(key.as_str(), key_style),
                Span::styled(" ", base_style),
            ])
        } else {
            let action_disp = truncate_dropdown_text(action, avail);
            Line::from(vec![
                Span::styled(prefix, base_style),
                Span::styled(action_disp, base_style),
            ])
        };
        let row_rect = Rect::new(inner.x, inner.y + (i - offset) as u16, inner.width, 1);
        frame.render_widget(Paragraph::new(line).style(base_style), row_rect);
    }
}

#[cfg(test)]
mod content_renderer_tests {
    use super::*;

    fn highlighted(line: Line<'static>, p: Palette) -> String {
        line.spans
            .iter()
            .filter(|span| span.style.bg == Some(p.warning))
            .map(|span| span.content.as_ref())
            .collect()
    }

    #[test]
    fn late_utf8_excerpt_uses_original_ranges_not_reinterpreted_labels() {
        let p = Palette::default();
        let text = "界界界 needle tail";
        let start = 1950usize;
        let hit = start + "界界界 ".len();
        let line = content_line_ranges(text, 22, std::slice::from_ref(&(hit..hit + 6)), start, p);
        assert_eq!(highlighted(line, p), "needle");
        let line = content_line_ranges("needle tail", 22, &[], start, p);
        assert_eq!(highlighted(line, p), "");
        // Zero-width results remain addressable but cannot color a character;
        // malformed offset metadata is safely ignored.
        assert_eq!(
            highlighted(content_line_ranges("中文", 8, &[1..2, 6..6], 0, p), p),
            ""
        );
        let combined = "e\u{301}";
        assert_eq!(
            highlighted(
                content_line_ranges("e\u{301}x", 1, std::slice::from_ref(&(1..3)), 0, p),
                p
            ),
            combined
        );
    }

    #[test]
    fn long_context_line_renders_a_bounded_window_around_late_unicode_hit() {
        let p = Palette::default();
        let mut full = "界".repeat(600_000);
        let start = full.len();
        full.push_str("needle针 tail");
        let range = start..start + "needle针".len();
        full.push_str(&"x".repeat(2 * 1024 * 1024 - full.len()));
        let t = std::time::Instant::now();
        for _ in 0..64 {
            let line = content_line_ranges(&full, 74, std::slice::from_ref(&range), 0, p);
            assert!(line.spans.len() <= 74);
            assert_eq!(highlighted(line, p), "needle针");
        }
        eprintln!(
            "64 full-line preview crops (2 MiB, late UTF-8 match): {:?}",
            t.elapsed()
        );
    }

    #[test]
    fn path_clipping_keeps_short_parent_and_filename_at_narrow_width() {
        let root = Path::new("/workspace");
        let a = search_path_tail(Path::new("/workspace/long-parent/api/a.rs"), root, 14);
        let b = search_path_tail(Path::new("/workspace/long-parent/lib/a.rs"), root, 14);
        assert!(a.ends_with("api/a.rs"));
        assert!(b.ends_with("lib/a.rs"));
        assert_ne!(a, b);
    }

    #[test]
    fn narrow_quick_open_keeps_the_basename_and_disambiguates_both_ends_of_its_folder() {
        use unicode_width_editor::UnicodeWidthStr;
        let a = quick_path_caption(
            "src/provider/shared/really-long-common-prefix/ui/index.rs",
            29,
        );
        let b = quick_path_caption(
            "tests/provider/shared/really-long-common-prefix/ui/index.rs",
            29,
        );
        assert!(a.starts_with("index.rs  src") && a.ends_with("/ui"));
        assert!(b.starts_with("index.rs  tests") && b.ends_with("/ui"));
        assert_ne!(a, b);
        assert!(a.width() <= 29 && b.width() <= 29);
        assert_eq!(quick_path_caption("src/ui/index.rs", 30), "src/ui/index.rs");
        let zh = quick_path_caption("资料/很长很长很长很长的目录/模型/说明文档.txt", 23);
        assert!(zh.starts_with("说明文档.txt") && zh.ends_with("模型") && zh.width() <= 23);
    }

    #[test]
    fn narrow_result_preserves_exact_match_and_one_row_mouse_geometry() {
        let p = Palette::default();
        let root = Path::new("/workspace");
        let path = root.join("some/deep/dir/a.rs");
        let mut panel = tools::Panel::new(tools::PanelKind::Content, "Search");
        panel.input = tui_input::Input::new("needle".into());
        let matcher = forge_fs::workspace::ContentMatcher::new("needle", false).unwrap();
        panel.matcher = Some(std::sync::Arc::new(matcher));
        let hit = forge_fs::workspace::SearchHit {
            path: path.clone(),
            line: 7,
            text: "界界 needle tail".into(),
            score: 0,
            content: true,
            text_start: 1200,
            first_column: 404,
            match_ranges: std::iter::once(1207..1213).collect(),
        };
        panel.rows.push(tools::ToolRow {
            label: String::new(),
            value: tools::RowValue::Content(std::sync::Arc::new(hit)),
        });
        let backend = ratatui::backend::TestBackend::new(74, 20);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal
            .draw(|f| draw_content_search(f, f.area(), &mut panel, root, None, None, false, p))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let screen: String = buffer.content().iter().map(|c| c.symbol()).collect();
        assert!(screen.contains("a.rs:7:404"));
        assert!(screen.contains("1 matching line"));
        assert!(screen.contains("needle"));
        assert!(panel.list_area.height > 0 && panel.list_offset == 0);
    }
}
