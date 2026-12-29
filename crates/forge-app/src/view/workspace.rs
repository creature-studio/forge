//! Workspace headers, labels, tabs and contextual footer.
use super::*;

pub(super) fn draw_workspace_header(
    frame: &mut Frame<'_>,
    area: Rect,
    model: &mut App,
    p: Palette,
) {
    model.desktop_hits.clear();
    let desktop_width = if area.width >= 32 { 14 } else { 0 };
    if desktop_width > 0 {
        for (offset, width, desktop, label) in [
            (0, 7, desktop::Desktop::Files, " Files "),
            (7, 7, desktop::Desktop::Agent, " Agent "),
        ] {
            let style = if model.active_desktop() == desktop {
                Style::default()
                    .fg(p.fg)
                    .bg(p.selection)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(p.fg_dim).bg(p.bg)
            };
            model.desktop_hits.draw_text(
                frame,
                Rect::new(area.right() - desktop_width + offset, area.y, width, 1),
                desktop,
                label,
                style,
                Style::default().fg(p.on_accent).bg(p.accent),
            );
        }
    }
    let area = Rect::new(
        area.x,
        area.y,
        area.width.saturating_sub(desktop_width),
        area.height,
    );
    model.menu_hits.clear();
    use tools::CommandMenu;
    let menus: &[(CommandMenu, &str, u16)] = if area.width >= 70 {
        &[
            (CommandMenu::File, " File ", 6),
            (CommandMenu::Edit, " Edit ", 6),
            (CommandMenu::View, " View ", 6),
            (CommandMenu::Go, " Go ", 4),
            (CommandMenu::Help, " Help ", 6),
        ]
    } else if area.width >= 22 {
        &[(CommandMenu::All, " Menu ", 6)]
    } else {
        &[]
    };
    let active_dropdown = model
        .tools
        .panel
        .as_ref()
        .filter(|panel| panel.is_menu_dropdown())
        .and_then(|panel| panel.menu);
    let mut x = area.x;
    for &(menu, label, width) in menus {
        let base_style = if active_dropdown == Some(menu) {
            Style::default()
                .fg(p.on_accent)
                .bg(p.selection)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(p.fg_dim).bg(p.bg)
        };
        model.menu_hits.draw_text(
            frame,
            Rect::new(x, area.y, width, 1),
            menu,
            label,
            base_style,
            Style::default().fg(p.on_accent).bg(p.accent),
        );
        x += width;
    }
    let title_area = Rect::new(x, area.y, area.right().saturating_sub(x), area.height);
    let rows = Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).split(title_area);
    // The footer owns the branch and upstream divergence. Use the header
    // for complementary workspace counts instead of duplicating or cropping
    // a raw "## branch...origin" line.
    let branch = if !model.agent_desktop() && area.width >= 70 {
        if let Some(status) = model.scm.status() {
            Line::from(vec![
                Span::styled(
                    format!("{} changed", status.unstaged.len()),
                    Style::default().fg(p.warning),
                ),
                Span::styled(
                    format!("  {} staged", status.staged.len()),
                    Style::default().fg(p.success),
                ),
            ])
        } else {
            Line::default()
        }
    } else {
        Line::default()
    };
    let branch = if branch.width() <= title_area.width.saturating_sub(4) as usize / 2 {
        branch
    } else {
        Line::default()
    };
    let right_width = branch.width();
    use unicode_width::UnicodeWidthStr;
    let left_width = (title_area.width as usize)
        .saturating_sub(4 + right_width + if right_width > 0 { 2 } else { 0 });
    let root = model.files.root();
    let name = root
        .file_name()
        .map(|n| n.to_string_lossy())
        .unwrap_or_else(|| root.to_string_lossy());
    let name = fit_label(&name, left_width, false);
    let path_width = left_width.saturating_sub(name.width() + 4);
    let mut title = vec![Span::styled(
        name,
        Style::default().fg(p.fg).add_modifier(Modifier::BOLD),
    )];
    if path_width > 4 {
        title.push(Span::styled("  /  ", Style::default().fg(p.fg_dim)));
        title.push(Span::styled(
            fit_label(
                &root.display().to_string(),
                path_width.saturating_sub(1),
                true,
            ),
            Style::default().fg(p.fg_dim),
        ));
    }
    draw_balanced_line(frame, rows[0], Line::from(title), branch, p);
}

pub(super) fn draw_pane_heading(
    frame: &mut Frame<'_>,
    area: Rect,
    p: Palette,
    title: &str,
    detail: &str,
    focused: bool,
) -> Rect {
    let rows = Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).split(area);
    let title_style = Style::default().fg(if focused { p.fg } else { p.fg_dim });
    let detail_width = (area.width as usize).saturating_sub(title.len() + 7);
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(
                if focused { " › " } else { "   " },
                Style::default().fg(p.accent),
            ),
            Span::styled(
                title.to_owned(),
                if focused {
                    title_style.add_modifier(Modifier::BOLD)
                } else {
                    title_style
                },
            ),
            Span::styled(
                format!("  {}", fit_label(detail, detail_width, true)),
                Style::default().fg(p.fg_dim),
            ),
        ])),
        rows[0],
    );
    let body = rows[1];
    // A single blank row gives headings space on a normal-sized terminal.
    let gap = u16::from(area.height >= 6);
    Rect::new(
        body.x,
        body.y + gap,
        body.width,
        body.height.saturating_sub(gap),
    )
}

/// Render the document group, or the unified document + PTY group.
pub(super) fn draw_workspace_tab_strip(
    frame: &mut Frame<'_>,
    area: Rect,
    model: &mut App,
    p: Palette,
) -> Rect {
    use crate::{tab_group::TabKey, workspace_tabs::TabAction};
    use unicode_width::UnicodeWidthStr;
    let group = model.main_tab_group();
    let unified = model.terminals_in_main_group();
    if area.width < 12
        || area.height < 4
        || (group.items.is_empty() && !unified)
        || (!unified && model.workspace_tabs.tabs().is_empty() && area.height < 6)
    {
        return area;
    }
    let controls = if group.items.len() > 1 { 6 } else { 0 };
    let new_width = if unified { 3 } else { 0 };
    let available = area.width.saturating_sub(controls + new_width);
    let tab_width = |item: &crate::tab_group::TabItem| {
        let chrome = if item.key == TabKey::Transient { 2 } else { 4 };
        (item.label.width().min(22) as u16 + chrome)
            .min(26)
            .min(available)
    };
    let current_index = group
        .items
        .iter()
        .position(|item| Some(item.key) == group.active)
        .unwrap_or(0);
    let mut used: u32 = group
        .items
        .iter()
        .take(current_index + 1)
        .map(|item| u32::from(tab_width(item)))
        .sum();
    let mut start = 0;
    while start < current_index && used > u32::from(available) {
        used -= u32::from(tab_width(&group.items[start]));
        start += 1;
    }
    let strip_bg = super::mix_surface(p.bg, p.surface, 44);
    frame.buffer_mut().set_style(
        Rect::new(area.x, area.y, area.width, 1),
        Style::default().bg(strip_bg),
    );
    let normal = Style::default().fg(p.fg_dim).bg(strip_bg);
    let hover = Style::default().fg(p.on_accent).bg(p.selection);
    let active_style = Style::default()
        .fg(p.accent)
        .bg(p.bg)
        .add_modifier(Modifier::BOLD);
    let mut x = area.x;
    let limit = area.x + available;
    for item in group.items.iter().skip(start) {
        let width = tab_width(item);
        if width < 4 || x.saturating_add(width) > limit {
            break;
        }
        let style = if Some(item.key) == group.active {
            active_style
        } else {
            normal
        };
        let (activate, close) = match item.key {
            TabKey::Document(id) => (TabAction::Activate(id), Some(TabAction::Close(id))),
            TabKey::Terminal(id) => (
                TabAction::ActivateTerminal(id),
                Some(TabAction::CloseTerminal(id)),
            ),
            TabKey::Transient => (TabAction::FocusPreview, None),
        };
        let body_width = width - if close.is_some() { 2 } else { 0 };
        let body = Rect::new(x, area.y, body_width, 1);
        let text = format!(
            " {}",
            fit_label(&item.label, usize::from(body_width.saturating_sub(1)), true)
        );
        let style = if model.tab_interaction.dragging(item.key) {
            hover
        } else {
            style
        };
        let style = if item.key == TabKey::Transient {
            style.add_modifier(Modifier::ITALIC)
        } else {
            style
        };
        model
            .workspace_tab_hits
            .draw_text(frame, body, activate, &text, style, hover);
        if let Some(action) = close {
            model.workspace_tab_hits.draw_text(
                frame,
                Rect::new(body.right(), area.y, 2, 1),
                action,
                "× ",
                style,
                hover,
            );
        }
        x += width;
    }
    if controls > 0 {
        for (i, (label, action)) in [
            (" ‹ ", TabAction::Cycle(true)),
            (" › ", TabAction::Cycle(false)),
        ]
        .into_iter()
        .enumerate()
        {
            model.workspace_tab_hits.draw_text(
                frame,
                Rect::new(
                    area.right() - controls - new_width + i as u16 * 3,
                    area.y,
                    3,
                    1,
                ),
                action,
                label,
                normal,
                hover,
            );
        }
    }
    if unified {
        model.workspace_tab_hits.draw_text(
            frame,
            Rect::new(area.right() - new_width, area.y, new_width, 1),
            TabAction::NewTerminal,
            " + ",
            Style::default().fg(p.accent).bg(p.bg),
            hover,
        );
    }
    Rect::new(area.x, area.y + 1, area.width, area.height - 1)
}

pub(super) fn draw_preview_heading(
    frame: &mut Frame<'_>,
    area: Rect,
    model: &mut App,
    p: Palette,
) -> Rect {
    model.layout_state.geometry.markdown_preview_tab = Rect::default();
    model.layout_state.geometry.markdown_code_tab = Rect::default();
    model.layout_state.geometry.open_file_tab = Rect::default();
    model.layout_state.geometry.edit_file_tab = Rect::default();
    model.layout_state.geometry.explain_diff_tab = Rect::default();
    model.layout_state.geometry.explain_hunk_tab = Rect::default();
    let open_file_chip = if area.width >= 34
        && matches!(model.preview_state.preview_mode, PreviewMode::Diff)
        && model.preview_state.file_diff.as_ref().is_some_and(|diff| {
            diff.repo_root.join(&diff.path).is_file() && model.diff_matches_selection(diff)
        }) {
        14
    } else {
        0
    };
    let edit_width = if area.width >= 50
        && !model.markdown_available()
        && matches!(model.preview_state.preview_mode, PreviewMode::File)
        && !model.preview_state.preview_loading
        && model
            .preview_state
            .preview
            .as_ref()
            .is_some_and(|preview| matches!(preview.content, PreviewContent::Text { .. }))
    {
        8
    } else {
        0
    };
    let tabs_width = if model.markdown_available() && area.width >= 24 {
        area.width.saturating_sub(12).min(24)
    } else {
        0
    };
    let pin_width = if area.width >= 20 && model.can_pin_workspace_document() {
        if tabs_width > 0 && area.width < 43 {
            3
        } else {
            7
        }
    } else {
        0
    };
    let (mut detail, _) = preview_content(model);
    if model.inline_diff_hint() {
        detail = format!("F7 Peek · {detail}");
    }
    let language = model.config.ui_language;
    let explain_label = language.pick("✦ Explain", "✦ 解释改动", "✦ 変更を解説", "✦ Expliquer");
    let explain_full_width = unicode_width::UnicodeWidthStr::width(explain_label) as u16 + 2;
    let remaining = area
        .width
        .saturating_sub(tabs_width + open_file_chip + pin_width + edit_width);
    let explain_width = if model.diff_explanation_prompt().is_ok() && area.height > 0 {
        if remaining >= explain_full_width + 12 {
            explain_full_width
        } else if remaining >= 8 {
            3
        } else {
            0
        }
    } else {
        0
    };
    let explain_rect = Rect::new(
        area.right()
            .saturating_sub(tabs_width + open_file_chip + pin_width + explain_width + edit_width),
        area.y,
        explain_width,
        1,
    );
    let explain_hover = explain_width > 0
        && model
            .scrollbar_pointer
            .is_some_and(|point| explain_rect.contains(point));
    if explain_hover && explain_width == 3 {
        detail = language
            .pick(
                "Explain change with Agent",
                "让 Agent 解释改动",
                "Agent で変更を解説",
                "Expliquer avec Agent",
            )
            .into();
    }
    let heading = Rect::new(
        area.x,
        area.y,
        area.width
            .saturating_sub(tabs_width + open_file_chip + pin_width + explain_width + edit_width),
        area.height,
    );
    let body = if matches!(model.preview_state.preview_mode, PreviewMode::File)
        && !detail.is_empty()
        && model.preview_state.preview.is_some()
        && !model.preview_state.preview_loading
    {
        let focused = model.session.focus == PaneFocus::Preview;
        let width = heading.width.saturating_sub(3) as usize;
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(
                    if focused { " › " } else { "   " },
                    Style::default().fg(p.accent),
                ),
                Span::styled(
                    fit_label(&detail, width, true),
                    Style::default().fg(p.fg_dim),
                ),
            ])),
            Rect::new(heading.x, heading.y, heading.width, heading.height.min(1)),
        );
        let gap = u16::from(heading.height >= 6);
        Rect::new(
            heading.x,
            heading.y.saturating_add(1 + gap),
            heading.width,
            heading.height.saturating_sub(1 + gap),
        )
    } else {
        draw_pane_heading(
            frame,
            heading,
            p,
            if model.session.activity == ActivityTab::Git
                && matches!(model.selected_scm_row(), Some(ScmRow::Commit { .. }))
            {
                "Commit"
            } else if matches!(model.preview_state.preview_mode, PreviewMode::Diff) {
                "Diff"
            } else {
                "Preview"
            },
            &detail,
            model.session.focus == PaneFocus::Preview,
        )
    };
    if explain_width > 0 {
        draw_explain_chip(
            frame,
            explain_rect,
            if explain_width == 3 {
                " ✦ "
            } else {
                explain_label
            },
            explain_hover,
            p,
        );
        model.layout_state.geometry.explain_diff_tab = explain_rect;
    }
    if open_file_chip > 0 {
        let rect = Rect::new(area.right() - open_file_chip, area.y, open_file_chip, 1);
        let hovered = model.activity_hits.is_hovered(rect);
        frame.render_widget(
            Paragraph::new(" [Open file] ").style(
                Style::default()
                    .fg(if hovered { p.on_accent } else { p.accent })
                    .bg(if hovered { p.accent } else { p.bg })
                    .add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
            ),
            rect,
        );
        model.layout_state.geometry.open_file_tab = rect;
    }
    if pin_width > 0 {
        let rect = Rect::new(
            area.right() - tabs_width - open_file_chip - pin_width - edit_width,
            area.y,
            pin_width,
            1,
        );
        model.workspace_tab_hits.draw_text(
            frame,
            rect,
            workspace_tabs::TabAction::Pin,
            if pin_width == 3 { " + " } else { " [Pin] " },
            Style::default().fg(p.accent),
            Style::default().fg(p.on_accent).bg(p.accent),
        );
    }
    if tabs_width > 0 {
        draw_markdown_tabs(
            frame,
            Rect::new(
                area.right() - tabs_width - edit_width,
                area.y,
                tabs_width,
                area.height.min(1),
            ),
            model,
            p,
        );
    }
    if edit_width > 0 {
        let rect = Rect::new(
            area.right() - edit_width,
            area.y,
            edit_width,
            area.height.min(1),
        );
        let hovered = model
            .scrollbar_pointer
            .is_some_and(|point| rect.contains(point));
        frame.render_widget(
            Paragraph::new(" [Edit] ").style(
                Style::default()
                    .fg(if hovered { p.on_accent } else { p.accent })
                    .bg(if hovered { p.accent } else { p.bg })
                    .add_modifier(Modifier::BOLD),
            ),
            rect,
        );
        model.layout_state.geometry.edit_file_tab = rect;
    }
    // For a single transient tab, reuse the old blank heading row so
    // opening a file does not shift source geometry or shrink the preview.
    let reuse_gap = model.workspace_tabs.tabs().is_empty()
        && area.height >= 6
        && model
            .workspace_tab_hits
            .iter()
            .any(|(_, action)| *action == workspace_tabs::TabAction::FocusPreview);
    Rect::new(
        body.x,
        body.y - u16::from(reuse_gap),
        area.width,
        body.height + u16::from(reuse_gap),
    )
}

fn draw_explain_chip(frame: &mut Frame<'_>, rect: Rect, label: &str, hovered: bool, p: Palette) {
    frame.render_widget(
        Paragraph::new(label)
            .alignment(ratatui::layout::Alignment::Center)
            .style(
                Style::default()
                    .fg(if hovered { p.on_accent } else { p.accent })
                    .bg(if hovered { p.accent } else { p.bg })
                    .add_modifier(Modifier::BOLD),
            ),
        rect,
    );
}

pub(super) fn draw_hunk_explain(frame: &mut Frame<'_>, area: Rect, model: &mut App, p: Palette) {
    model.layout_state.geometry.explain_hunk_tab = Rect::default();
    if area.width < 40
        || model.modal_open()
        || model.preview_state.find.open
        || model.pointer_capture().is_some()
    {
        return;
    }
    let Some(point) = model.scrollbar_pointer else {
        return;
    };
    let Some(diff) = model.preview_state.file_diff.as_ref() else {
        return;
    };
    if !model.diff_matches_selection(diff) {
        return;
    }
    let Some(y) = model.preview_state.hovered_hunk_header(area, point) else {
        return;
    };
    let label =
        model
            .config
            .ui_language
            .pick("✦ Explain", "✦ 解释改动", "✦ 変更を解説", "✦ Expliquer");
    let width = unicode_width::UnicodeWidthStr::width(label) as u16 + 2;
    let rect = Rect::new(area.right() - width, y, width, 1);
    draw_explain_chip(frame, rect, label, rect.contains(point), p);
    model.layout_state.geometry.explain_hunk_tab = rect;
}

pub(super) fn draw_markdown_tabs(frame: &mut Frame<'_>, area: Rect, model: &mut App, p: Palette) {
    let compact = area.width < 19;
    let preview_width = area.width.min(if compact { 8 } else { 11 });
    let preview = Rect::new(area.x, area.y, preview_width, area.height.min(1));
    let code = Rect::new(
        preview.right(),
        area.y,
        area.width.saturating_sub(preview_width).min(8),
        area.height.min(1),
    );
    for (rect, label, active) in [
        (
            preview,
            if compact { "Preview" } else { " Preview " },
            !model.preview_state.markdown_code,
        ),
        (
            code,
            if compact { "Edit" } else { " Edit " },
            model.preview_state.markdown_code,
        ),
    ] {
        let style = if active {
            Style::default()
                .fg(p.on_accent)
                .bg(p.selection)
                .add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
        } else {
            Style::default().fg(p.fg_dim).bg(p.bg)
        };
        frame.render_widget(Paragraph::new(label).style(style), rect);
    }
    if area.width >= 24 {
        frame.render_widget(
            Paragraph::new("F3").style(Style::default().fg(p.fg_dim)),
            Rect::new(code.right() + 1, area.y, 2, area.height.min(1)),
        );
    }
    model.layout_state.geometry.markdown_preview_tab = preview;
    model.layout_state.geometry.markdown_code_tab = code;
}

/// A compact branch/tracking chip. Counts come only from the Git status
/// response for the *current* branch. No upstream = no invented ↓0 ↑0.
pub(super) fn git_status_chip(
    model: &App,
    p: Palette,
    max_width: usize,
) -> Option<(Line<'static>, usize)> {
    use super::git_sync_badge::GitSyncBadge;
    use unicode_width::UnicodeWidthStr;
    let badge = GitSyncBadge::parse(&model.scm.branch, &model.tools.sync)?;
    if model.scm.status().is_none() || max_width < 10 {
        return None;
    }

    let prefix = " ⎇ ";
    let busy = model.scm.pending_write.as_ref().is_some_and(|p| {
        matches!(
            p.op,
            WriteOp::Sync | WriteOp::Pull | WriteOp::Push | WriteOp::Fetch
        )
    });
    let suffix = if busy { " … " } else { " ↻ " };
    let counter = badge
        .upstream
        .map(|(behind, ahead)| format!(" ↓{behind} ↑{ahead}"));
    let missing = badge
        .upstream_missing
        .then_some(" upstream gone".to_owned());
    let candidate = counter.or(missing).unwrap_or_default();
    let available = max_width.saturating_sub(prefix.width() + suffix.width() + 1);
    let extra = if candidate.width() + 3 <= available {
        candidate
    } else {
        String::new()
    };
    let branch_width = available.saturating_sub(extra.width());
    if branch_width == 0 {
        return None;
    }
    let branch = fit_label(&badge.branch, branch_width, false);
    let mut spans = vec![
        Span::styled(prefix.to_string(), Style::default().fg(p.accent)),
        Span::styled(
            branch,
            Style::default().fg(p.fg).add_modifier(Modifier::BOLD),
        ),
    ];
    if !extra.is_empty() {
        if let Some((behind, ahead)) = badge.upstream {
            spans.push(Span::styled(
                format!(" ↓{behind}"),
                Style::default().fg(p.fg_dim),
            ));
            spans.push(Span::styled(
                format!(" ↑{ahead}"),
                Style::default().fg(p.fg_dim),
            ));
        } else {
            spans.push(Span::styled(extra, Style::default().fg(p.warning)));
        }
    }
    spans.push(Span::styled(
        suffix.to_string(),
        Style::default().fg(if busy { p.warning } else { p.accent }),
    ));
    let line = Line::from(spans);
    let width = line.width();
    if width > max_width {
        return None;
    }
    Some((line, width))
}

/// The bottom row is a context-sensitive key guide, not a static key legend.
#[cfg(test)]
pub(super) fn file_find_has_focus(model: &App) -> bool {
    matches!(
        model.key_owner(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE)),
        input_router::KeyOwner::Find
    )
}

/// Keep the navigation and exit keys visible even in a narrow terminal.
/// The remaining space is filled with the file-find mode toggles. This
/// intentionally leaves out the usual global F4 / ? footer hints while
/// the find input owns keyboard focus.
pub(super) fn file_find_footer_shortcuts(_model: &App, width: usize) -> Vec<interaction::Shortcut> {
    let navigation = [
        interaction::Shortcut {
            key: "Enter",
            label: "Next",
        },
        interaction::Shortcut {
            key: "Shift+Enter",
            label: "Prev",
        },
    ];
    let toggles = [
        interaction::Shortcut {
            key: "Alt+C",
            label: "Case",
        },
        interaction::Shortcut {
            key: "Alt+W",
            label: "Word",
        },
        interaction::Shortcut {
            key: "Alt+R",
            label: "Regex",
        },
    ];
    let close = interaction::Shortcut {
        key: "Esc",
        label: "Close",
    };
    let cost = |s: &interaction::Shortcut| s.key.len() + s.label.len() + 5;
    let mut remaining = width.saturating_sub(1); // leading space in footer renderer
    let mut result = Vec::new();
    let close_cost = cost(&close);
    for hint in navigation.into_iter().chain(toggles) {
        let size = cost(&hint);
        if size + close_cost <= remaining {
            remaining -= size;
            result.push(hint);
        }
    }
    if close_cost <= remaining {
        result.push(close);
    }
    result
}
