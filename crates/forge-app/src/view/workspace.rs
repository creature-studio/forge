//! Workspace headers, labels, tabs and contextual footer.
use super::*;

pub(super) fn draw_workspace_header(
    frame: &mut Frame<'_>,
    area: Rect,
    model: &mut App,
    p: Palette,
) {
    model.layout_header_hits.clear();
    // Keep the existing one-row header. Dedicated layout controls never
    // obscure the workspace path/counts and do not change PTY geometry.
    let dock_width = if area.width >= 78 { 27 } else { 0 };
    let title_area = Rect::new(
        area.x,
        area.y,
        area.width.saturating_sub(dock_width),
        area.height,
    );
    let rows = Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).split(title_area);
    // The footer owns the branch and upstream divergence. Use the header
    // for complementary workspace counts instead of duplicating or cropping
    // a raw "## branch...origin" line.
    let branch = if area.width >= 70 {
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
    let right_width = branch
        .width()
        .min(title_area.width.saturating_sub(4) as usize / 2);
    let path_width = (title_area.width as usize)
        .saturating_sub(14 + right_width + if right_width > 0 { 2 } else { 0 });
    draw_balanced_line(
        frame,
        rows[0],
        Line::from(vec![
            Span::styled(
                "forge",
                Style::default().fg(p.fg).add_modifier(Modifier::BOLD),
            ),
            Span::styled("  /  ", Style::default().fg(p.fg_dim)),
            Span::styled(
                fit_label(&model.files.root().display().to_string(), path_width, true),
                Style::default().fg(p.fg_dim),
            ),
        ]),
        branch,
        p,
    );
    if dock_width > 0 && area.height > 0 {
        use layout_state::TerminalPosition;
        let x = area.right() - dock_width;
        frame.render_widget(
            Paragraph::new(" Terminal: ").style(Style::default().fg(p.fg_dim)),
            Rect::new(x, area.y, 11, 1),
        );
        for (offset, width, position, label) in [
            (11, 8, TerminalPosition::Bottom, " Bottom "),
            (
                19,
                8,
                TerminalPosition::Right,
                if area.width < 110 {
                    " Right* "
                } else {
                    " Right  "
                },
            ),
        ] {
            let normal = if model.layout_state.terminal_position() == position {
                Style::default()
                    .fg(p.on_accent)
                    .bg(p.selection)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(p.accent).bg(p.bg)
            };
            model.layout_header_hits.draw_text(
                frame,
                Rect::new(x + offset, area.y, width, 1),
                position,
                label,
                normal,
                Style::default().fg(p.on_accent).bg(p.accent),
            );
        }
    }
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

/// Render only pinned tabs. The existing Preview remains the transient tab;
/// selecting a file does not create an unbounded list of tabs.
pub(super) fn draw_workspace_tab_strip(
    frame: &mut Frame<'_>,
    area: Rect,
    model: &mut App,
    p: Palette,
) -> Rect {
    use crate::workspace_tabs::TabAction;
    use unicode_width::UnicodeWidthStr;
    let transient = model.transient_workspace_label();
    if (model.workspace_tabs.tabs().is_empty() && (transient.is_none() || area.height < 6))
        || area.width < 12
        || area.height < 4
    {
        return area;
    }
    let active = model.active_workspace_tab();
    let mut name_counts = HashMap::new();
    for tab in model.workspace_tabs.tabs() {
        *name_counts.entry(tab.path().file_name()).or_insert(0usize) += 1;
    }
    let tabs: Vec<_> = model
        .workspace_tabs
        .tabs()
        .iter()
        .map(|tab| {
            let path = tab.path();
            let name = path
                .file_name()
                .unwrap_or(path.as_os_str())
                .to_string_lossy();
            let duplicate = name_counts.get(&path.file_name()).copied().unwrap_or(0) > 1;
            let label = if duplicate {
                path.strip_prefix(model.files.root())
                    .unwrap_or(path)
                    .display()
                    .to_string()
            } else {
                name.into_owned()
            };
            let label = match &tab.content {
                workspace_tabs::TabContent::File(_) => label,
                workspace_tabs::TabContent::WorkingDiff { side, .. } => format!(
                    "{} · {label}",
                    if *side == DiffSide::Staged { "S" } else { "U" }
                ),
            };
            (tab.id, label)
        })
        .collect();
    let controls = if tabs.len() > 1 { 6 } else { 0 };
    // Always reserve space for the active transient document, without
    // adding it to the pinned registry or hiding it behind overflow.
    let transient_width = transient
        .as_ref()
        .map(|label| {
            let maximum = if tabs.is_empty() {
                area.width
            } else {
                area.width.saturating_sub(controls) / 2
            };
            (label.width().min(22) as u16 + 4).min(maximum)
        })
        .unwrap_or(0);
    let available = area.width.saturating_sub(controls + transient_width);
    let tab_width = |label: &str| (label.width() as u16 + 4).min(24).min(available);
    let active_index = tabs
        .iter()
        .position(|(id, _)| Some(*id) == active)
        .unwrap_or(0);
    let mut start = 0;
    let mut used: u32 = tabs
        .iter()
        .take(active_index + 1)
        .map(|(_, label)| u32::from(tab_width(label)))
        .sum();
    while start < active_index && used > u32::from(available) {
        used -= u32::from(tab_width(&tabs[start].1));
        start += 1;
    }
    let normal = Style::default().fg(p.fg_dim).bg(p.bg);
    let hover = Style::default().fg(p.on_accent).bg(p.selection);
    let active_style = Style::default()
        .fg(p.fg)
        .bg(p.selection)
        .add_modifier(Modifier::BOLD);
    let mut x = area.x;
    let limit = area.x + available;
    for (id, label) in tabs.iter().skip(start) {
        let width = tab_width(label);
        if width < 4 || x.saturating_add(width) > limit {
            break;
        }
        let style = if active == Some(*id) {
            active_style
        } else {
            normal
        };
        let body = Rect::new(x, area.y, width - 2, 1);
        let text = format!(" {}", fit_label(label, usize::from(width - 3), true));
        model.workspace_tab_hits.draw_text(
            frame,
            body,
            TabAction::Activate(*id),
            &text,
            style,
            hover,
        );
        model.workspace_tab_hits.draw_text(
            frame,
            Rect::new(body.right(), area.y, 2, 1),
            TabAction::Close(*id),
            "× ",
            style,
            hover,
        );
        x += width;
    }
    if let Some(label) = transient {
        let rect = Rect::new(x, area.y, transient_width, 1);
        let text = format!(
            " {} ",
            fit_label(&label, usize::from(transient_width.saturating_sub(2)), true)
        );
        model.workspace_tab_hits.draw_text(
            frame,
            rect,
            TabAction::FocusPreview,
            &text,
            active_style.add_modifier(Modifier::ITALIC),
            hover,
        );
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
                Rect::new(area.right() - 6 + i as u16 * 3, area.y, 3, 1),
                action,
                label,
                normal,
                hover,
            );
        }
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
    let open_file_chip = if area.width >= 34
        && matches!(model.preview_state.preview_mode, PreviewMode::Diff)
        && model.preview_state.file_diff.as_ref().is_some_and(|diff| {
            diff.repo_root.join(&diff.path).is_file() && model.diff_matches_selection(diff)
        }) {
        14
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
    let body = draw_pane_heading(
        frame,
        Rect::new(
            area.x,
            area.y,
            area.width
                .saturating_sub(tabs_width + open_file_chip + pin_width),
            area.height,
        ),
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
    );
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
            area.right() - tabs_width - open_file_chip - pin_width,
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
                area.right() - tabs_width,
                area.y,
                tabs_width,
                area.height.min(1),
            ),
            model,
            p,
        );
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
            if compact { "Code" } else { " Code " },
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
    let suffix = " ↻ ";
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
        Style::default().fg(p.accent),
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
