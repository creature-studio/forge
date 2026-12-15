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
    panel.area = area;
    panel.form_cancel = Rect::default();
    panel.form_submit = Rect::default();
    let border_help = if matches!(panel.kind, tools::PanelKind::Content) {
        format!(" Esc {escape_label} · ↑/↓ Results · Ctrl+PgUp/PgDn Context ")
    } else if panel.rows.is_empty() {
        format!(" Esc {escape_label} ")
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
        let text: String = value
            .chars()
            .skip_while(|ch| {
                let width = unicode_width::UnicodeWidthChar::width(*ch).unwrap_or(0);
                if skipped + width <= start {
                    skipped += width;
                    true
                } else {
                    false
                }
            })
            .collect();
        frame.render_widget(Paragraph::new(format!("> {text}")), rows[0]);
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
    } else {
        panel.message.clone()
    };
    frame.render_widget(
        Paragraph::new(message).style(Style::default().fg(p.warning)),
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
        let label: String = row
            .label
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect();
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

/// Crop by display cells around the first match, preserving UTF-8 byte offsets.
pub(super) fn content_line(
    text: &str,
    width: usize,
    matcher: Option<&forge_fs::workspace::ContentMatcher>,
    p: Palette,
) -> Line<'static> {
    let ranges = matcher.map(|m| m.ranges(text)).unwrap_or_default();
    let hit = ranges.first().map_or(0, |r| r.start);
    let before = unicode_width::UnicodeWidthStr::width(&text[..hit]);
    let skip = before.saturating_sub(width / 3);
    let mut cells = 0;
    let mut used = 0;
    let mut spans = Vec::new();
    if skip > 0 && width > 0 {
        spans.push(Span::raw("…"));
        used += 1;
    }
    for (byte, ch) in text.char_indices() {
        let ch = if ch.is_control() { ' ' } else { ch };
        let size = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
        cells += size;
        if cells <= skip {
            continue;
        }
        if used + size > width {
            break;
        }
        used += size;
        let style = if ranges.iter().any(|r| r.contains(&byte)) {
            Style::default()
                .fg(p.bg)
                .bg(p.warning)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default()
        };
        spans.push(Span::styled(ch.to_string(), style));
    }
    Line::from(spans)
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
    let panes = if area.width >= 95 {
        Layout::horizontal([Constraint::Percentage(42), Constraint::Percentage(58)]).split(area)
    } else {
        Layout::vertical([Constraint::Percentage(45), Constraint::Percentage(55)]).split(area)
    };
    let matcher =
        if updating || panel.message.starts_with("Failed:") || panel.input.value().is_empty() {
            None
        } else {
            forge_fs::workspace::ContentMatcher::new(panel.input.value(), panel.regex).ok()
        };
    let list_block = Block::default().borders(Borders::ALL).title(format!(
        " {} results{} ",
        panel.rows.len(),
        if updating { " · Updating" } else { "" }
    ));
    let list = list_block.inner(panes[0]);
    frame.render_widget(list_block, panes[0]);
    panel.list_area = list;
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
        let boundary = index == 0
            || match (&panel.rows[index - 1].value, &row.value) {
                (tools::RowValue::File(a, _), tools::RowValue::File(b, _)) => a != b,
                _ => true,
            };
        let style = if index == panel.selected {
            Style::default()
                .fg(p.on_accent)
                .bg(p.selection)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(p.fg)
        };
        let mut line = content_line(
            &row.label,
            list.width.saturating_sub(2) as usize,
            matcher.as_ref(),
            p,
        );
        line.spans.insert(
            0,
            Span::raw(if index == panel.selected {
                "› "
            } else if boundary {
                "◆ "
            } else {
                "│ "
            }),
        );
        frame.render_widget(
            Paragraph::new(line).style(style),
            Rect::new(list.x, list.y + (index - offset) as u16, list.width, 1),
        );
    }
    let selected = panel.rows.get(panel.selected).and_then(|r| match &r.value {
        tools::RowValue::File(path, line) => Some((path, *line, &r.label)),
        _ => None,
    });
    let title = selected
        .map(|(path, line, _)| {
            let count = panel
                .rows
                .iter()
                .filter(|r| matches!(&r.value, tools::RowValue::File(p, _) if p == path))
                .count();
            let column = context
                .filter(|_| context_path == Some(path.as_path()))
                .and_then(|c| c.as_ref().ok())
                .and_then(|c| c.lines.get(line.saturating_sub(1)))
                .and_then(|text| {
                    matcher.as_ref().and_then(|m| {
                        m.ranges(text)
                            .first()
                            .map(|r| text[..r.start].chars().count() + 1)
                    })
                })
                .map(|column| format!(":{column}"))
                .unwrap_or_default();
            format!(
                " {}:{line}{column} · {count} matches ",
                path.strip_prefix(root).unwrap_or(path).display()
            )
        })
        .unwrap_or_else(|| " Context ".into());
    let block = Block::default().borders(Borders::ALL).title(title);
    let preview = block.inner(panes[1]);
    frame.render_widget(block, panes[1]);
    let Some((path, selected_line, fallback)) = selected else {
        frame.render_widget(Paragraph::new("Type to search · Alt-R regex\nSelect a result to preview surrounding code\nEnter opens the exact line"), preview);
        return;
    };
    let context = if context_path == Some(path.as_path()) {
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
                let mut line = content_line(
                    text,
                    preview.width.saturating_sub(9) as usize,
                    matcher.as_ref(),
                    p,
                );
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
            frame.render_widget(
                Paragraph::new(format!("{message}\n{fallback}"))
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
