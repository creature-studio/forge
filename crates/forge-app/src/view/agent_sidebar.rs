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
    let body = Rect::new(area.x, area.y, area.width - 1, area.height);
    let divider = Rect::new(body.right(), area.y, 1, area.height);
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
    let normal = Style::default().fg(p.fg_dim).bg(p.bg);
    let hover_bg = agent_hover_surface(p);
    let hover = Style::default().fg(p.fg).bg(hover_bg);
    let count = model.agent_session_ids().len();
    let row = |y: u16| Rect::new(body.x, body.y + y, body.width, 1);
    let mut y = 0u16;
    let header = if body.width >= 24 {
        format!(" AGENT SESSIONS {count}")
    } else {
        " AGENT SESSIONS".into()
    };
    let find_width = if body.width >= 20 { 5 } else { 0 };
    let header_area = Rect::new(body.x, body.y, body.width.saturating_sub(find_width), 1);
    frame.render_widget(
        Paragraph::new(fit_label(&header, header_area.width as usize, false))
            .style(normal.fg(p.fg).add_modifier(Modifier::BOLD)),
        header_area,
    );
    if find_width > 0 {
        model.agent_hits.draw_text(
            frame,
            Rect::new(body.right() - find_width, body.y, find_width, 1),
            AgentAction::Goto,
            " Find",
            normal,
            hover,
        );
    }
    y += 1;
    // Two equally weighted launch controls, not two command-like links.
    // The minimum production sidebar is 20 cells excluding the splitter.
    if y < body.height {
        if body.width >= 20 {
            let left = body.width.saturating_sub(3) / 2;
            let right = body.width.saturating_sub(3) - left;
            let button = Style::default().fg(p.fg).bg(hover_bg);
            let button_hover = Style::default()
                .fg(p.fg)
                .bg(p.selection)
                .add_modifier(Modifier::BOLD);
            for (x, w, action, label) in [
                (body.x + 1, left, AgentAction::NewAgent, "+ Agent"),
                (body.x + 2 + left, right, AgentAction::NewShell, "+ Shell"),
            ] {
                let w = w.min(body.right().saturating_sub(x));
                let r = Rect::new(x, body.y + y, w, 1);
                let label = format!("{:^width$}", label, width = w as usize);
                model
                    .agent_hits
                    .draw_text(frame, r, action, &label, button, button_hover);
                if w >= 7 {
                    let x = r.x + (w - 7) / 2;
                    frame.buffer_mut()[(x, r.y)].set_fg(p.accent);
                }
            }
            y += 1;
        } else {
            for (action, label) in [
                (AgentAction::NewAgent, " + Agent"),
                (AgentAction::NewShell, " + Shell"),
            ] {
                if y >= body.height {
                    break;
                }
                model
                    .agent_hits
                    .draw_text(frame, row(y), action, label, normal.fg(p.fg), hover);
                y += 1;
            }
        }
    }
    if body.height >= 12 {
        if y < body.height {
            model.agent_hits.draw_text(
                frame,
                row(y),
                AgentAction::NewGroup,
                " + Group",
                normal,
                hover,
            );
        }
        y += 1;
        if y < body.height {
            // Inset section rule leaves a little breathing room.
            let r = Rect::new(body.x + 1, body.y + y, body.width.saturating_sub(2), 1);
            frame.render_widget(
                Paragraph::new("─".repeat(r.width as usize)).style(normal.fg(p.border)),
                r,
            );
            y += 1;
        }
    }
    let active = model.terminals.active.as_ref().map(|t| t.id);
    model.acknowledge_agent_badges();
    // Flat presentation rows with group headers. Keep the viewport bounded
    // and make all sessions reachable even when the sidebar is short.
    let mut rows: Vec<(AgentAction, String, bool, bool, bool, Status)> = Vec::new();
    use terminal_sessions::SidebarBlock;
    let root = terminal_sessions::TerminalSessions::root_key(model.files.root());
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
                            .group_members(&root, id)
                            .into_iter()
                            .map(AgentAction::Select),
                    );
                }
            }
            SidebarBlock::Session(id) => entries.push(AgentAction::Select(id)),
            SidebarBlock::Saved(_) => {}
        }
    }
    for entry in entries {
        if let AgentAction::Group(id) = entry {
            let Some(group) = model.terminals.group(&root, id) else {
                continue;
            };
            let members = model.terminals.group_members(&root, id);
            let mut counts = [0usize; 4];
            for member in &members {
                if let Some(t) = model.terminals.get(*member) {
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
            let (summary, status) = if counts[0] > 0 {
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
            let marker = if members.is_empty() {
                "▹"
            } else if group.collapsed {
                "▸"
            } else {
                "▾"
            };
            rows.push((
                entry,
                format!(" {marker} {} ({}){summary}", group.name, members.len()),
                false,
                false,
                false,
                status,
            ));
            continue;
        }
        let AgentAction::Select(id) = entry else {
            continue;
        };
        let Some(term) = model.terminals.get(id) else {
            continue;
        };
        let (ended, unread, status, disconnected) = App::agent_session_badge(term);
        let title = model
            .desktop
            .agent_titles
            .get(&id)
            .cloned()
            .unwrap_or_else(|| term.display_title());
        let grouped = term.sidebar_group.is_some();
        let marker = if disconnected {
            "!"
        } else if ended {
            "×"
        } else {
            match status {
                Status::Working => "▶",
                Status::Blocked => "!",
                Status::Done => "✓",
                Status::Failed => "×",
                _ if unread => "*",
                _ => "•",
            }
        };
        let display = title.as_str();
        let indent = if grouped { "  " } else { "" };
        rows.push((
            AgentAction::Select(id),
            format!("{indent} {marker} {display}"),
            ended,
            unread,
            false,
            status,
        ));
        let identity = if display == term.name {
            if term.is_agent() {
                "Agent"
            } else {
                "Shell"
            }
        } else {
            &term.name
        };
        let identity = if disconnected {
            "Disconnected · Reconnect".to_owned()
        } else if term.is_agent() {
            format!("{identity} · {}", status.label())
        } else {
            identity.to_owned()
        };
        // The second row is useful for actual agents and titled sessions, not
        // for every ordinary shell. Keep simple shells compact.
        if disconnected || term.is_agent() || display != term.name {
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
    // Saved records share the scrollable viewport, without altering the
    // order of attached sessions or user groups. A runtime ID is a reconnect
    // candidate, not proof the daemon process is currently alive.
    let saved = model.terminals.saved_tabs(model.files.root());
    if !saved.is_empty() {
        rows.push((
            AgentAction::SavedHeader,
            format!(
                " {} SAVED ({})",
                if model.desktop.saved_collapsed {
                    "▸"
                } else {
                    "▾"
                },
                saved.len()
            ),
            false,
            false,
            false,
            Status::Unknown,
        ));
        if !model.desktop.saved_collapsed {
            for (index, tab) in saved.iter().enumerate() {
                let title = tab.session_alias.as_deref().unwrap_or(&tab.label);
                let title: String = title.chars().filter(|c| !c.is_control()).collect();
                let action = if tab.runtime_id.is_some() {
                    "Reattach"
                } else {
                    "Relaunch"
                };
                rows.push((
                    AgentAction::Saved(index),
                    format!("   {title}"),
                    false,
                    false,
                    false,
                    Status::Unknown,
                ));
                rows.push((
                    AgentAction::Saved(index),
                    format!(
                        "   {action}{}",
                        tab.sidebar_group
                            .as_ref()
                            .map(|g| format!(" · {g}"))
                            .unwrap_or_default()
                    ),
                    false,
                    false,
                    true,
                    Status::Unknown,
                ));
            }
        }
    }
    let limit = body.height.saturating_sub(3);
    let capacity = usize::from(limit.saturating_sub(y));
    let max_offset = rows.len().saturating_sub(capacity);
    model.desktop.agent_list_max_offset = max_offset;
    model.desktop.agent_list_offset = model.desktop.agent_list_offset.min(max_offset);
    if model.desktop.agent_reveal_selection && capacity > 0 {
        if let Some(index) = rows.iter().position(
            |(action, _, _, _, _, _)| matches!(action, AgentAction::Select(id) if Some(*id) == active),
        ) {
            let offset = model.desktop.agent_list_offset;
            let end = if capacity >= 2 && rows.get(index + 1).is_some_and(|r| r.0 == rows[index].0) { index+2 } else {index+1};
            model.desktop.agent_list_offset = if index < offset {index} else if end > offset+capacity {end-capacity} else {offset};
        }
        model.desktop.agent_reveal_selection = false;
    }
    model.desktop.agent_list_area =
        Rect::new(body.x, body.y + y, body.width, limit.saturating_sub(y));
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
        if matches!(action, AgentAction::SavedHeader | AgentAction::Saved(_)) {
            let r = row(y);
            let style = if matches!(action, AgentAction::SavedHeader) {
                normal.add_modifier(Modifier::BOLD)
            } else if *detail {
                normal.fg(p.accent)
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
        let selected = matches!(action, AgentAction::Select(id) if Some(*id)==active)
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
        if group || (selected && !detail) {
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
        let menu = !*detail && body.width >= 15 && (group || selected || session_hovered);
        // Reserve stable space so hovering does not shift/truncate the title.
        let reserved = if !*detail && body.width >= 15 { 3 } else { 0 };
        let label_area = Rect::new(full.x, full.y, full.width.saturating_sub(reserved), 1);
        let label = fit_label(label, label_area.width as usize, false);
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
            // The first cell is a stable selection rail, independent of hover.
            if selected {
                buffer[(full.x, full.y)].set_symbol("▎").set_fg(p.accent);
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
            let r = Rect::new(full.right() - 3, full.y, 3, 1);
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
