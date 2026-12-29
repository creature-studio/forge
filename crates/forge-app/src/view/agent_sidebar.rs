//! Agent list projection and pointer feedback; PTYs remain owned by TerminalSessions.
use super::*;

/// Quiet intermediate surface for pointer feedback; retain the theme's
/// actual selection color for the active session.
pub(super) fn agent_hover_surface(p: Palette) -> Color {
    let rgb = |color| match color {
        Color::Rgb(r, g, b) => Some((r, g, b)),
        Color::DarkGray => Some((128, 128, 128)),
        Color::Black => Some((0, 0, 0)),
        Color::Gray => Some((192, 192, 192)),
        _ => None,
    };
    match (rgb(p.bg), rgb(p.selection)) {
        (Some((r, g, b)), Some((sr, sg, sb))) => {
            let blend = |a: u8, b: u8| ((u16::from(a) * 3 + u16::from(b)) / 4) as u8;
            Color::Rgb(blend(r, sr), blend(g, sg), blend(b, sb))
        }
        _ => p.bg,
    }
}

pub(super) fn draw_agent_sidebar(frame: &mut Frame<'_>, area: Rect, model: &mut App, p: Palette) {
    use crate::agent_awareness::Status;
    use desktop::AgentAction;
    if area.width < 2 || area.height == 0 {
        return;
    }
    let outer = Rect::new(area.x, area.y, area.width - 1, area.height);
    let divider = Rect::new(outer.right(), area.y, 1, area.height);
    // Keep a consistent inset at normal widths, without stealing space from
    // the compact sidebar. The splitter itself stays at the pane edge.
    let inset = u16::from(outer.width >= 24);
    let body = Rect::new(
        outer.x + inset,
        outer.y,
        outer.width.saturating_sub(inset * 2),
        outer.height,
    );
    frame
        .buffer_mut()
        .set_style(outer, Style::default().bg(p.bg));
    model.layout_state.geometry.sidebar_divider = divider;
    Splitter::draw(
        frame,
        divider,
        SplitterAxis::Vertical,
        model
            .layout_state
            .splitter
            .highlighted(SplitterAxis::Vertical),
        p.border,
        p.accent,
    );
    use unicode_width::UnicodeWidthStr;
    let normal = Style::default().fg(p.fg_dim).bg(p.bg);
    let heading_bg = super::mix_surface(p.bg, p.surface, 28);
    let hover_bg = agent_hover_surface(p);
    let hover = Style::default().fg(p.fg).bg(hover_bg);
    // Action surfaces must stand apart from the sidebar even in the black
    // theme, whose panel surface is almost identical to its background.
    let secondary = normal.fg(p.fg).bg(super::mix_surface(p.bg, p.fg, 22));
    let primary = normal
        .fg(p.fg)
        .bg(super::mix_surface(p.bg, p.accent, 36))
        .add_modifier(Modifier::BOLD);
    let button_hover = normal.fg(p.fg).bg(super::mix_surface(p.bg, p.accent, 48));
    let count = model.agent_session_ids().len();
    let row = |y: u16| Rect::new(body.x, body.y + y, body.width, 1);
    let mut y = 0u16;
    let header = if body.width >= 22 {
        format!(" AGENT SESSIONS {count}")
    } else {
        " AGENT SESSIONS".into()
    };
    let find_width = if body.width >= 20 { 5 } else { 0 };
    let header_area = Rect::new(body.x, body.y, body.width.saturating_sub(find_width), 1);
    frame.buffer_mut().set_style(row(0), normal.bg(heading_bg));
    frame.render_widget(
        Paragraph::new(fit_label(&header, header_area.width as usize, false))
            .style(normal.bg(heading_bg).fg(p.fg).add_modifier(Modifier::BOLD)),
        header_area,
    );
    if find_width > 0 {
        model.agent_hits.draw_text(
            frame,
            Rect::new(body.right() - find_width, body.y, find_width, 1),
            AgentAction::Goto,
            " Find",
            secondary,
            button_hover,
        );
    }
    y += 1;
    // One column geometry for both rows. An odd spare cell stays at the
    // edge rather than producing unequal buttons or a shifting divider.
    if body.width >= 20 {
        let column = (body.width.saturating_sub(3)) / 2;
        let left = body.x + 1;
        let right = left + column + 1;
        let orchestrator = if column >= 15 {
            "+ Orchestrator"
        } else {
            "+ Orch."
        };
        for (index, pair) in [
            [
                (AgentAction::NewAgent, "+ Agent", primary),
                (AgentAction::NewShell, "+ Shell", secondary),
            ],
            [
                (AgentAction::NewOrchestrator, orchestrator, secondary),
                (AgentAction::NewGroup, "+ Group", secondary),
            ],
        ]
        .into_iter()
        .enumerate()
        {
            if index > 0 && body.height >= 20 {
                y += 1;
            }
            if y >= body.height {
                break;
            }
            for (x, (action, label, idle)) in [left, right].into_iter().zip(pair) {
                let r = Rect::new(x, body.y + y, column, 1);
                let label = format!(
                    " {label:<width$}",
                    width = column.saturating_sub(1) as usize
                );
                model
                    .agent_hits
                    .draw_text(frame, r, action, &label, idle, button_hover);
            }
            y += 1;
        }
    } else {
        for (action, label) in [
            (AgentAction::NewAgent, " + Agent"),
            (AgentAction::NewShell, " + Shell"),
            (AgentAction::NewOrchestrator, " + Orchestrator"),
            (AgentAction::NewGroup, " + Group"),
        ] {
            if y >= body.height.saturating_sub(3) {
                break;
            }
            model.agent_hits.draw_text(
                frame,
                row(y),
                action,
                &fit_label(label, body.width as usize, false),
                if action == AgentAction::NewAgent {
                    primary
                } else {
                    secondary
                },
                button_hover,
            );
            y += 1;
        }
    }
    if y < body.height.saturating_sub(5) {
        let r = Rect::new(body.x + 1, body.y + y, body.width.saturating_sub(2), 1);
        frame.render_widget(
            Paragraph::new("─".repeat(r.width as usize)).style(normal.fg(p.border)),
            r,
        );
        y += 1;
    }
    let active_chat = model.active_group_chat();
    let active = active_chat
        .is_none()
        .then(|| model.terminals.active.as_ref().map(|t| t.id))
        .flatten();
    model.acknowledge_agent_badges();
    // Flat presentation rows with group headers. Keep the viewport bounded
    // and make all sessions reachable even when the sidebar is short.
    let mut rows: Vec<(AgentAction, String, bool, bool, bool, Status)> = Vec::new();
    // Metadata belongs to the primary row, not to the title string. Keeping
    // it separate preserves Unicode clipping and a stable menu hit region.
    let mut right_labels = std::collections::HashMap::<(bool, u64), String>::new();
    let main_width = body
        .width
        .saturating_sub(if body.width >= 15 { 3 } else { 0 }) as usize;
    use terminal_sessions::{DormantKind, SidebarBlock};
    let root = terminal_sessions::TerminalSessions::root_key(model.files.root());
    fn push_dormant_rows(
        rows: &mut Vec<(AgentAction, String, bool, bool, bool, Status)>,
        index: usize,
        tab: &embedded_terminal::RestorableTab,
        kind: DormantKind,
        grouped: bool,
    ) {
        let title: String = tab
            .display_name()
            .chars()
            .filter(|c| !c.is_control())
            .collect();
        let label = match kind {
            DormantKind::Background => "Running in background",
            DormantKind::Finishing => "Finishing",
            DormantKind::Unverified => "Status unknown",
            DormantKind::Archive => "Read-only output",
            DormantKind::Launch => "Launch again · new process",
            DormantKind::Stale => return,
            DormantKind::Offline => "Offline · Start new",
        };
        let indent = if grouped { "   " } else { " " };
        let action = if kind == DormantKind::Offline {
            AgentAction::Offline(tab.offline_hit().expect("offline Agent identity"))
        } else {
            AgentAction::Saved(index)
        };
        rows.push((
            action,
            format!("{indent}{title}"),
            false,
            false,
            false,
            Status::Unknown,
        ));
        rows.push((
            action,
            format!("{indent}{label}"),
            false,
            false,
            true,
            Status::Unknown,
        ));
    }
    let saved = model.terminals.saved_tabs(&root);
    let kinds: Vec<_> = saved
        .iter()
        .map(|tab| model.terminals.dormant_kind(&root, tab))
        .collect();
    let in_place = |i: usize| {
        matches!(
            kinds.get(i),
            Some(
                DormantKind::Background
                    | DormantKind::Finishing
                    | DormantKind::Unverified
                    | DormantKind::Offline
            )
        )
    };
    let entry_for = |block| match block {
        SidebarBlock::Session(id) => Some(AgentAction::Select(id)),
        SidebarBlock::Saved(i) if in_place(i) => Some(AgentAction::Saved(i)),
        _ => None,
    };
    let mut entries = Vec::new();
    for block in model.terminals.sidebar_blocks(&root) {
        match block {
            SidebarBlock::Group(id) => {
                entries.push(AgentAction::Group(id));
                if model
                    .terminals
                    .group(&root, id)
                    .is_some_and(|g| !g.collapsed)
                {
                    entries.extend(
                        model
                            .terminals
                            .member_blocks(&root, id)
                            .into_iter()
                            .filter_map(entry_for),
                    );
                }
            }
            block => entries.extend(entry_for(block)),
        }
    }
    for entry in entries {
        if let AgentAction::Group(id) = entry {
            let Some(group) = model.terminals.group(&root, id) else {
                continue;
            };
            let members = model.terminals.group_members(&root, id);
            let total = model
                .terminals
                .member_blocks(&root, id)
                .into_iter()
                .filter_map(entry_for)
                .count();
            let mut counts = [0usize; 4];
            let mut pending = 0;
            for member in &members {
                if let Some(t) = model.terminals.get(*member) {
                    if let Some(owner) = t.persistent_id() {
                        pending += model
                            .desktop
                            .reports
                            .iter()
                            .filter(|r| r.controller == owner)
                            .count();
                    }
                    if t.disconnected() {
                        counts[0] += 1;
                        continue;
                    }
                    match t.agent_status() {
                        Status::Blocked => counts[0] += 1,
                        Status::Done => counts[1] += 1,
                        Status::Working => counts[2] += 1,
                        Status::Failed => counts[3] += 1,
                        _ => {}
                    }
                }
            }
            let (summary, status) = if pending > 0 && group.collapsed {
                (format!(" !{pending}"), Status::Blocked)
            } else if counts[0] > 0 {
                (format!(" !{}", counts[0]), Status::Blocked)
            } else if counts[3] > 0 {
                (format!(" ×{}", counts[3]), Status::Failed)
            } else if counts[1] > 0 {
                (format!(" ✓{}", counts[1]), Status::Done)
            } else if counts[2] > 0 {
                (format!(" ▶{}", counts[2]), Status::Working)
            } else {
                (String::new(), Status::Unknown)
            };
            let marker = if total == 0 {
                "▹"
            } else if group.collapsed {
                "▸"
            } else {
                "▾"
            };
            // Spacers participate in viewport accounting but have no hit target.
            if total > 0 && body.height >= 20 && !rows.is_empty() {
                rows.push((entry, String::new(), false, false, false, Status::Unknown));
            }
            let title = format!(" {marker} {}", group.name);
            let label = if total == 0 {
                title
            } else if body.width >= 24 {
                right_labels.insert((true, id), format!("{total}{summary}"));
                title
            } else {
                format!("{title} ({total}){summary}")
            };
            rows.push((entry, label, total == 0, false, false, status));
            continue;
        }
        if let AgentAction::Saved(i) = entry {
            let tab = &saved[i];
            push_dormant_rows(&mut rows, i, tab, kinds[i], tab.sidebar_group.is_some());
            continue;
        }
        let AgentAction::Select(id) = entry else {
            continue;
        };
        let Some(term) = model.terminals.get(id) else {
            continue;
        };
        let (ended, unread, status, disconnected) = App::agent_session_badge(term);
        let notice = term.persistent_id().and_then(|session| {
            sidebar_notice(&model.desktop.reports, session, |id| {
                model
                    .terminals
                    .inactive()
                    .iter()
                    .chain(model.terminals.active.iter())
                    .find(|t| t.persistent_id() == Some(id))
                    .and_then(|t| t.effective_agent_name().map(str::to_owned))
            })
        });
        let report = notice.as_ref().map(|n| n.text.clone());
        let title = model
            .desktop
            .agent_titles
            .get(&id)
            .cloned()
            .unwrap_or_else(|| term.display_title());
        let grouped = term.sidebar_group.is_some();
        let marker = if disconnected || notice.as_ref().is_some_and(|n| n.urgent) {
            "!"
        } else if ended {
            "×"
        } else {
            match status {
                Status::Working => "▶",
                Status::Blocked => "!",
                Status::Done => "✓",
                Status::Failed => "×",
                _ if unread || notice.as_ref().is_some_and(|n| n.attention) => "*",
                _ => "•",
            }
        };
        // The group already carries its name. For a controller whose
        // default alias repeats it, show role + native client instead.
        let repeats_group =
            term.is_controller && term.sidebar_group.as_deref() == Some(title.as_str());
        let display = if repeats_group {
            format!("Lead · {}", term.name)
        } else {
            title
        };
        let indent = if grouped { "  " } else { "" };
        let main_label = format!("{indent} {marker} {display}");
        let state = status.label();
        let title_space = main_width.saturating_sub(state.width() + 2);
        let status_on_main = !disconnected
            && (term.is_agent() || term.is_controller)
            && ((body.width >= 24 && main_label.width() <= title_space)
                || (body.width >= 29 && title_space >= 16));
        if status_on_main {
            right_labels.insert((false, id), state.to_owned());
        }
        rows.push((
            AgentAction::Select(id),
            main_label,
            ended,
            unread,
            false,
            status,
        ));
        let dynamic_title = term.is_agent().then(|| term.dynamic_task_title()).flatten();
        let identity_base = if display == term.name {
            if term.is_agent() {
                "Agent".to_owned()
            } else {
                "Shell".to_owned()
            }
        } else if let Some(task_title) = dynamic_title.as_deref() {
            format!("{} · {task_title}", term.name)
        } else {
            term.name.clone()
        };
        let identity = if disconnected {
            "Disconnected · Reconnect".to_owned()
        } else if status_on_main {
            if repeats_group || display == term.name {
                dynamic_title.unwrap_or_default()
            } else if term.is_controller {
                format!("Lead · {identity_base}")
            } else {
                identity_base
            }
        } else if repeats_group {
            if let Some(task_title) = dynamic_title {
                format!("{task_title} · {}", status.label())
            } else {
                status.label().to_owned()
            }
        } else if term.is_controller {
            format!("Lead · {identity_base} · {}", status.label())
        } else if term.is_agent() && display == term.name {
            if let Some(task_title) = dynamic_title {
                format!("{task_title} · {}", status.label())
            } else {
                status.label().to_owned()
            }
        } else if term.is_agent() {
            format!("{identity_base} · {}", status.label())
        } else {
            identity_base
        };
        let identity = report.unwrap_or(identity);
        // A native context binding is independent of visual grouping. Tell
        // the user when moving an existing Agent did not change its audience.
        let shown_context = term
            .sidebar_group
            .as_deref()
            .and_then(|name| model.terminals.group_id(&root, name))
            .and_then(|id| model.terminals.group(&root, id))
            .map(|g| g.context_id());
        let identity = if let Some(bound) = term
            .context_binding
            .id()
            .filter(|id| Some(*id) != shown_context)
        {
            format!("Shared context #{bound} · {identity}")
        } else {
            identity
        };
        // The second row is useful for actual agents and titled sessions, not
        // for every ordinary shell. Keep simple shells compact.
        if !identity.is_empty()
            && (disconnected || term.is_agent() || term.is_controller || display != term.name)
        {
            rows.push((
                AgentAction::Select(id),
                format!("{indent}   {identity}"),
                ended,
                unread,
                true,
                status,
            ));
        }
    }
    let recent: Vec<_> = kinds
        .iter()
        .enumerate()
        .filter(|(_, kind)| matches!(kind, DormantKind::Archive))
        .collect();
    if !recent.is_empty() {
        let marker = if model.desktop.saved_collapsed {
            "▸"
        } else {
            "▾"
        };
        rows.push((
            AgentAction::SavedHeader,
            format!(" {marker} Recent ({})", recent.len()),
            false,
            false,
            false,
            Status::Unknown,
        ));
        if !model.desktop.saved_collapsed {
            for (i, kind) in recent {
                push_dormant_rows(&mut rows, i, &saved[i], *kind, true);
            }
        }
    }
    let limit = body.height.saturating_sub(3);
    let capacity = usize::from(limit.saturating_sub(y));
    let max_offset = rows.len().saturating_sub(capacity);
    model.desktop.agent_list_max_offset = max_offset;
    model.desktop.agent_list_offset = model.desktop.agent_list_offset.min(max_offset);
    if model.desktop.agent_reveal_selection && capacity > 0 {
        if let Some(index) = rows.iter().position(|(action, _, _, _, _, _)| {
            matches!(action, AgentAction::Select(id) if Some(*id) == active)
                || matches!(action, AgentAction::Group(id) if Some(*id) == active_chat)
        }) {
            let offset = model.desktop.agent_list_offset;
            let end = index
                + rows[index..]
                    .iter()
                    .take(capacity)
                    .take_while(|r| r.0 == rows[index].0)
                    .count();
            model.desktop.agent_list_offset = if index < offset {
                index
            } else if end > offset + capacity {
                end - capacity
            } else {
                offset
            };
        }
        model.desktop.agent_reveal_selection = false;
    }
    model.desktop.agent_list_area =
        Rect::new(outer.x, body.y + y, outer.width, limit.saturating_sub(y));
    let offset = model.desktop.agent_list_offset;
    let visible_rows = rows.iter().skip(offset).take(capacity);
    let hovered_session = visible_rows
        .clone()
        .enumerate()
        .find_map(|(i, item)| match item.0 {
            AgentAction::Select(id) if model.agent_hits.is_hovered(row(y + i as u16)) => Some(id),
            _ => None,
        });
    let dragged = model.tab_interaction.dragged_terminal();
    let dragged_group = model.tab_interaction.dragged_group();
    let pointer = model.scrollbar_pointer;
    let modal = model.modal_open();
    for (action, label, ended, unread, detail, status) in visible_rows {
        if label.is_empty() {
            y += 1;
            continue;
        }
        if matches!(
            action,
            AgentAction::SavedHeader | AgentAction::Saved(_) | AgentAction::Offline(_)
        ) {
            let r = row(y);
            let style = if matches!(action, AgentAction::SavedHeader) {
                normal.add_modifier(Modifier::BOLD)
            } else if *detail {
                normal
            } else {
                normal.fg(p.fg)
            };
            let hovered = if !modal { style.bg(hover_bg) } else { style };
            model.agent_hits.draw_text(
                frame,
                r,
                *action,
                &fit_label(label, r.width as usize, false),
                style,
                hovered,
            );
            y += 1;
            continue;
        }
        let group = matches!(action, AgentAction::Group(_));
        let grouped_session = matches!(action, AgentAction::Select(id)
            if model.terminals.get(*id).is_some_and(|t| t.sidebar_group.is_some()));
        let selected = matches!(action, AgentAction::Select(id) if Some(*id)==active)
            || matches!(action, AgentAction::Group(id) if Some(*id) == active_chat)
            || matches!(action,AgentAction::Group(id) if model.terminals.group(&root,*id).is_some_and(|g|g.collapsed) && active.and_then(|a|model.terminals.session_group_id(&root,a))==Some(*id));
        let full = row(y);
        let session_hovered = !modal
            && (matches!(action,AgentAction::Select(id) if Some(*id)==hovered_session)
                || (group && model.agent_hits.is_hovered(full)));
        let dropping = !modal
            && (dragged.is_some() || dragged_group.is_some())
            && pointer.is_some_and(|point| full.contains(point))
            && match action {
                AgentAction::Select(id) => Some(*id) != dragged,
                AgentAction::Group(id) => Some(*id) != dragged_group,
                _ => false,
            };
        let mut style = normal.fg(if *detail || *ended { p.fg_dim } else { p.fg });
        if selected {
            style = style
                .bg(p.selection)
                .fg(if *detail { p.fg_dim } else { p.fg });
        }
        if group && !selected {
            style = style.bg(heading_bg);
        }
        if (group && !ended) || (selected && !detail) {
            style = style.add_modifier(Modifier::BOLD);
        }
        if session_hovered && !selected {
            style = style.bg(hover_bg);
        }
        if dropping {
            style = style
                .bg(p.selection)
                .fg(p.accent)
                .add_modifier(Modifier::UNDERLINED);
        }
        // Status color belongs to the small marker, not to the entire title.
        let status_color = match status {
            Status::Blocked => p.warning,
            Status::Failed => p.error,
            Status::Working => p.success,
            Status::Done => p.accent,
            _ if *ended => p.fg_dim,
            _ if *unread => p.accent,
            _ => p.fg_dim,
        };
        let menu = !*detail && body.width >= 15 && (selected || session_hovered);
        let close_button = menu && body.width >= 32 && matches!(action, AgentAction::Select(_));
        // Reserve stable space so hovering does not shift/truncate the title.
        // Primary session rows reserve both actions; group rows reserve only the menu.
        let reserved = if !*detail && body.width >= 15 {
            if body.width >= 32 && matches!(action, AgentAction::Select(_)) {
                6
            } else {
                3
            }
        } else {
            0
        };
        let label_area = Rect::new(full.x, full.y, full.width.saturating_sub(reserved), 1);
        let status_label = status.label();
        let primary_right = if !*detail {
            match action {
                AgentAction::Select(id) => right_labels.get(&(false, *id)).map(String::as_str),
                AgentAction::Group(id) => right_labels.get(&(true, *id)).map(String::as_str),
                _ => None,
            }
        } else {
            None
        };
        let fallback_status = *detail
            && !group
            && body.width >= 24
            && (label.trim() == status_label || label.ends_with(&format!(" · {status_label}")));
        let right_status = primary_right.or(fallback_status.then_some(status_label));
        let label = if let Some(state) = right_status {
            let prefix = if primary_right.is_some() {
                label.as_str()
            } else {
                label
                    .strip_suffix(state)
                    .unwrap_or(label)
                    .trim_end_matches(" · ")
            };
            let available = (label_area.width as usize).saturating_sub(state.width() + 2);
            let mut line = fit_label(prefix.trim_end(), available, false);
            let gap = (label_area.width as usize).saturating_sub(line.width() + state.width() + 1);
            line.push_str(&" ".repeat(gap));
            line.push_str(state);
            line.push(' ');
            line
        } else {
            fit_label(label, label_area.width as usize, false)
        };
        if let AgentAction::Group(id) = action {
            // Register the disclosure hit before the title hit. The title
            // still owns clicks, context menu and drag gestures elsewhere.
            if label_area.width >= 2 {
                let disclosure = Rect::new(full.x, full.y, 2, 1);
                model.agent_hits.draw_text(
                    frame,
                    disclosure,
                    AgentAction::ToggleGroup(*id),
                    "",
                    style,
                    style,
                );
            }
        }
        model.agent_hits.draw_text(
            frame,
            if menu { label_area } else { full },
            *action,
            &label,
            style,
            style,
        );
        if label_area.width > 0 {
            let buffer = frame.buffer_mut();
            // Use the reserved cell's background so the rail spans the full
            // line height, even when the terminal font leaves interline gaps.
            if selected {
                buffer[(full.x, full.y)]
                    .set_symbol(" ")
                    .set_bg(super::mix_surface(p.selection, p.accent, 70));
            }
            if let Some(state) = right_status {
                let end = label_area.right().saturating_sub(1);
                for x in end.saturating_sub(state.width() as u16)..end {
                    let color = match status {
                        Status::Working | Status::Done => p.success,
                        Status::Blocked => p.warning,
                        Status::Failed => p.error,
                        _ => p.fg_dim,
                    };
                    buffer[(x, full.y)].set_fg(color);
                }
            }
            // The grouped title and its optional metadata already reserve
            // this indentation cell. Paint the guide without moving text
            // or adding another interactive target.
            if grouped_session && label_area.width >= 4 {
                buffer[(full.x + 1, full.y)]
                    .set_symbol("│")
                    .set_fg(p.border);
            }
            if !*detail && !group {
                let marker = if label.starts_with("   ") { 3 } else { 1 };
                if marker < label_area.width {
                    buffer[(full.x + marker, full.y)].set_fg(status_color);
                }
            }
        }
        if menu {
            let id = match action {
                AgentAction::Group(id) | AgentAction::Select(id) => *id,
                _ => unreachable!(),
            };
            let menu_x = full
                .right()
                .saturating_sub(if close_button { 6 } else { 3 });
            let r = Rect::new(menu_x, full.y, 3, 1);
            let menu_style = style.fg(p.fg_dim).remove_modifier(Modifier::UNDERLINED);
            model.agent_hits.draw_text(
                frame,
                r,
                AgentAction::Menu(id, group),
                " ⋯ ",
                menu_style,
                menu_style
                    .fg(p.accent)
                    .bg(p.selection)
                    .add_modifier(Modifier::BOLD),
            );
        }
        if close_button {
            let AgentAction::Select(id) = action else {
                unreachable!();
            };
            let r = Rect::new(full.right().saturating_sub(3), full.y, 3, 1);
            // Keep the close affordance in the row's visual family. Only
            // the actual button hover uses the destructive action color.
            let row_bg = style.bg.unwrap_or(p.bg);
            let close_button_style = style
                .fg(p.fg)
                .bg(row_bg)
                .remove_modifier(Modifier::UNDERLINED | Modifier::BOLD);
            let close_button_hover = close_button_style
                .fg(p.error)
                .bg(super::mix_surface(row_bg, p.error, 18))
                .add_modifier(Modifier::BOLD);
            model.agent_hits.draw_text(
                frame,
                r,
                AgentAction::Close(*id),
                " × ",
                close_button_style,
                close_button_hover,
            );
        }
        y += 1;
    }
    if max_offset > 0 && body.height >= 4 {
        let end = (offset + capacity).min(rows.len());
        frame.render_widget(
            Paragraph::new(format!(" {}-{} / {}  ↕", offset + 1, end, rows.len())).style(normal),
            row(body.height - 3),
        );
    }
    if body.height >= 4 {
        let status = model
            .scm
            .status()
            .as_ref()
            .map(|s| (s.unstaged.len(), s.staged.len()));
        let label = status.map_or_else(
            || " Review changes >".into(),
            |(u, s)| format!(" Review changes ({u}/{s}) >"),
        );
        model.agent_hits.draw_text(
            frame,
            row(body.height - 2),
            AgentAction::Review,
            &fit_label(&label, body.width as usize, true),
            normal.fg(p.accent),
            hover,
        );
    }
}

struct SidebarNotice {
    text: String,
    /// Urgent notices (e.g. orchestrator task reports) override status markers with `!`.
    urgent: bool,
    /// Non-urgent incoming group notices show `*` when the session is not actively working.
    attention: bool,
}

fn sidebar_notice(
    reports: &[crate::ReportNotice],
    session: &str,
    resolve_name: impl Fn(&str) -> Option<String>,
) -> Option<SidebarNotice> {
    let incoming: Vec<&crate::ReportNotice> =
        reports.iter().filter(|r| r.controller == session).collect();
    if !incoming.is_empty() {
        let urgent = incoming
            .iter()
            .any(|r| r.kind == crate::NoticeKind::TaskReport);
        let text = if incoming.len() == 1 {
            let r = incoming[0];
            let peer = r.worker_name.clone().or_else(|| resolve_name(&r.worker));
            match (r.kind, peer) {
                (crate::NoticeKind::GroupAsk | crate::NoticeKind::GroupReply, Some(peer)) => {
                    format!("Pending {} · {peer}", r.task)
                }
                (crate::NoticeKind::GroupAsk | crate::NoticeKind::GroupReply, None) => {
                    format!("Pending {}", r.task)
                }
                (crate::NoticeKind::TaskReport, Some(peer)) => format!("1 pending · {peer}"),
                (crate::NoticeKind::TaskReport, None) => "1 pending".to_owned(),
            }
        } else {
            format!("{} pending", incoming.len())
        };
        return Some(SidebarNotice {
            text,
            urgent,
            attention: !urgent,
        });
    }

    let outgoing: Vec<&crate::ReportNotice> =
        reports.iter().filter(|r| r.worker == session).collect();
    if outgoing.is_empty() {
        return None;
    }
    if let Some(r) = outgoing
        .iter()
        .find(|r| r.kind == crate::NoticeKind::TaskReport)
    {
        return Some(SidebarNotice {
            text: format!("{} · {}", r.label, r.task),
            urgent: true,
            attention: false,
        });
    }
    let waiting: Vec<&crate::ReportNotice> = outgoing
        .iter()
        .copied()
        .filter(|r| r.kind == crate::NoticeKind::GroupAsk)
        .collect();
    if !waiting.is_empty() {
        let mut names: Vec<String> = Vec::new();
        for r in &waiting {
            let name = resolve_name(&r.controller)
                .or_else(|| r.controller_name.clone())
                .unwrap_or_else(|| r.task.clone());
            if !names.iter().any(|existing| existing == &name) {
                names.push(name);
            }
        }
        let text = match names.as_slice() {
            [only] => format!("Waiting for {only}"),
            [first, rest @ ..] => format!("Waiting for {first} +{}", rest.len()),
            [] => format!("{} · {}", waiting[0].label, waiting[0].task),
        };
        return Some(SidebarNotice {
            text,
            urgent: false,
            attention: false,
        });
    }
    let first = outgoing[0];
    Some(SidebarNotice {
        text: format!("{} · {}", first.label, first.task),
        urgent: false,
        attention: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{NoticeKind, ReportNotice};

    #[test]
    fn group_ask_shows_waiting_for_target_without_urgent_alert() {
        let reports = vec![ReportNotice {
            kind: NoticeKind::GroupAsk,
            controller: "atlas-id".into(),
            controller_name: Some("atlas".into()),
            worker: "nova-id".into(),
            worker_name: Some("nova".into()),
            task: "#18".into(),
            label: "Unreplied",
        }];
        let sender = sidebar_notice(&reports, "nova-id", |id| {
            (id == "atlas-id").then(|| "Atlas".into())
        })
        .unwrap();
        assert_eq!(sender.text, "Waiting for Atlas");
        assert!(!sender.urgent);
        assert!(!sender.attention);

        let receiver = sidebar_notice(&reports, "atlas-id", |_| None).unwrap();
        assert_eq!(receiver.text, "Pending #18 · nova");
        assert!(!receiver.urgent);
        assert!(receiver.attention);
    }

    #[test]
    fn group_ask_aggregates_multiple_targets_and_preserves_task_report_urgency() {
        let multi = vec![
            ReportNotice {
                kind: NoticeKind::GroupAsk,
                controller: "atlas-id".into(),
                controller_name: Some("Atlas".into()),
                worker: "nova-id".into(),
                worker_name: Some("Nova".into()),
                task: "#18".into(),
                label: "Unreplied",
            },
            ReportNotice {
                kind: NoticeKind::GroupAsk,
                controller: "orion-id".into(),
                controller_name: Some("Orion".into()),
                worker: "nova-id".into(),
                worker_name: Some("Nova".into()),
                task: "#18".into(),
                label: "Unreplied",
            },
        ];
        let sender = sidebar_notice(&multi, "nova-id", |_| None).unwrap();
        assert_eq!(sender.text, "Waiting for Atlas +1");
        assert!(!sender.urgent);

        let task = vec![ReportNotice {
            kind: NoticeKind::TaskReport,
            controller: "lead-id".into(),
            controller_name: None,
            worker: "worker-id".into(),
            worker_name: Some("Worker".into()),
            task: "task-7".into(),
            label: "Failed",
        }];
        let worker = sidebar_notice(&task, "worker-id", |_| None).unwrap();
        assert_eq!(worker.text, "Failed · task-7");
        assert!(worker.urgent);
        let lead = sidebar_notice(&task, "lead-id", |_| None).unwrap();
        assert_eq!(lead.text, "1 pending · Worker");
        assert!(lead.urgent);
    }
}
