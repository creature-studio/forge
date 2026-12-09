//! Dedicated folder dialog. All hit regions describe explicit picker actions.
use super::*;
use crate::tools::{Panel, PickerAction, RowValue};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

fn text(frame: &mut Frame<'_>, area: Rect, value: impl Into<String>, style: Style) {
    let area = area.intersection(frame.area());
    if area.width > 0 && area.height > 0 {
        // This is a one-line control, not a paragraph. Paint only its
        // allocated cells; narrow breadcrumb segments must never wrap.
        let buffer = frame.buffer_mut();
        buffer.set_style(area, style);
        buffer.set_stringn(area.x, area.y, value.into(), area.width as usize, style);
    }
}

fn action(
    frame: &mut Frame<'_>,
    panel: &mut Panel,
    area: Rect,
    label: &str,
    style: Style,
    command: PickerAction,
) {
    if area.width < UnicodeWidthStr::width(label) as u16 || area.height == 0 {
        return;
    }
    text(frame, area, label, style);
    panel.picker_hits.push((area, command));
}

fn safe(s: &str) -> String {
    s.chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect()
}

fn tail(s: &str, width: usize) -> String {
    if s.width() <= width {
        return s.to_owned();
    }
    if width == 0 {
        return String::new();
    }
    let mut used = 1;
    let suffix: String = s
        .chars()
        .rev()
        .take_while(|ch| {
            used += ch.width().unwrap_or(0);
            used <= width
        })
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    format!("…{suffix}")
}

pub(super) fn draw_path_picker(frame: &mut Frame<'_>, area: Rect, model: &mut App, p: Palette) {
    let workspace = model.files.root().to_path_buf();
    let recent = model.config.recent_workspaces.clone();
    let pointer = model.scrollbar_pointer;
    let Some(panel) = &mut model.tools.panel else {
        return;
    };
    let tools::PanelKind::PathPicker(picker) = &panel.kind else {
        return;
    };
    let dir = picker.directory().to_path_buf();
    let hidden = picker.shows_hidden();
    let target = App::picker_target(panel).unwrap_or_else(|| dir.clone());
    panel.area = area;
    panel.picker_hits.clear();
    panel.list_area = Rect::default();
    panel.form_cancel = Rect::default();
    panel.form_submit = Rect::default();
    let inner = dialog::draw_shell(frame, area, "Open Folder", "", p);
    if inner.width < 5 || inner.height < 3 {
        return;
    }
    let pad = u16::from(inner.width >= 12);
    let body = Rect::new(
        inner.x + pad,
        inner.y,
        inner.width.saturating_sub(pad * 2),
        inner.height,
    );
    let normal = Style::default().fg(p.fg).bg(p.bg);
    let muted = Style::default().fg(p.fg_dim).bg(p.bg);
    let accent = Style::default().fg(p.accent).bg(p.bg);
    let primary = Style::default()
        .fg(p.on_accent)
        .bg(p.selection)
        .add_modifier(Modifier::BOLD);
    let confirm_style = Style::default()
        .fg(p.bg)
        .bg(p.accent)
        .add_modifier(Modifier::BOLD);
    let line = |y| Rect::new(body.x, y, body.width, 1);
    let mut y = body.y;

    // Persistent navigation bar. Path is both a readable location and an edit target.
    let up_label = " ↑ Up ";
    let edit_label = " Edit path ";
    let hidden_label = if hidden {
        " Hidden: on "
    } else {
        " Hidden: off "
    };
    let up_width = up_label.width() as u16;
    let edit_width = edit_label.width() as u16;
    let hidden_width = hidden_label.width() as u16;
    let mut x = body.x;
    if let Some(parent) = dir.parent() {
        action(
            frame,
            panel,
            Rect::new(x, y, up_width.min(body.width), 1),
            up_label,
            accent,
            PickerAction::Browse(parent.to_path_buf()),
        );
    } else {
        text(
            frame,
            Rect::new(x, y, up_width.min(body.width), 1),
            up_label,
            muted,
        );
    }
    x += up_width.min(body.width);
    if body.right().saturating_sub(x) >= edit_width {
        action(
            frame,
            panel,
            Rect::new(x, y, edit_width, 1),
            edit_label,
            accent,
            PickerAction::EditPath,
        );
        x += edit_width;
    }
    if body.right().saturating_sub(x) >= hidden_width {
        action(
            frame,
            panel,
            Rect::new(body.right() - hidden_width, y, hidden_width, 1),
            hidden_label,
            if hidden { accent } else { muted },
            PickerAction::ToggleHidden,
        );
    }
    y += 1;
    if y < body.bottom() {
        let path = safe(&dir.to_string_lossy());
        let path_style = Style::default().fg(p.fg).bg(p.selection);
        let link_style = Style::default().fg(p.accent).bg(p.selection);
        text(frame, line(y), "", path_style);
        let prefix = " Path ";
        let start_x = body.x + (prefix.width() as u16).min(body.width);
        text(
            frame,
            Rect::new(body.x, y, start_x - body.x, 1),
            prefix,
            path_style,
        );
        let space = body.right().saturating_sub(start_x);
        // Build breadcrumbs once, with explicit separators and measured cells.
        // Fall back to a clipped editable location when the whole trail cannot fit.
        let crumbs: Vec<_> = dir
            .ancestors()
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .map(|path| {
                (
                    safe(
                        &path
                            .file_name()
                            .unwrap_or(path.as_os_str())
                            .to_string_lossy(),
                    ),
                    path.to_path_buf(),
                )
            })
            .collect();
        let sep = " › ";
        let total = crumbs.iter().map(|(name, _)| name.width()).sum::<usize>()
            + crumbs.len().saturating_sub(1) * sep.width();
        if total <= space as usize {
            let mut x = start_x;
            for (i, (name, path)) in crumbs.iter().enumerate() {
                if i > 0 {
                    text(
                        frame,
                        Rect::new(x, y, sep.width() as u16, 1),
                        sep,
                        path_style,
                    );
                    x += sep.width() as u16;
                }
                let width = name.width() as u16;
                action(
                    frame,
                    panel,
                    Rect::new(x, y, width, 1),
                    name,
                    if path == &dir {
                        path_style.add_modifier(Modifier::BOLD)
                    } else {
                        link_style
                    },
                    PickerAction::Browse(path.clone()),
                );
                x += width;
            }
        } else {
            let shown = tail(&path, space as usize);
            action(
                frame,
                panel,
                Rect::new(start_x, y, space, 1),
                &shown,
                path_style,
                PickerAction::EditPath,
            );
        }
        y += 1;
    }
    if y < body.bottom() {
        let value = panel.input.value();
        let cursor = panel.input.visual_cursor();
        let prefix = " Filter: ";
        let filter_style = Style::default().fg(p.fg).bg(p.selection);
        let available = body.width.saturating_sub(prefix.width() as u16) as usize;
        let left = cursor.saturating_sub(available.saturating_sub(1));
        let mut cells = 0;
        let visible: String = value
            .chars()
            .skip_while(|ch| {
                let w = ch.width().unwrap_or(0);
                if cells + w <= left {
                    cells += w;
                    true
                } else {
                    false
                }
            })
            .map(|ch| if ch.is_control() { ' ' } else { ch })
            .collect();
        let field = if value.is_empty() {
            "Type a folder name…".to_owned()
        } else {
            visible
        };
        text(
            frame,
            line(y),
            format!("{prefix}{field}"),
            if value.is_empty() {
                filter_style.fg(p.fg_dim)
            } else {
                filter_style
            },
        );
        if available > 0 && !panel.picker_selected {
            frame.set_cursor_position((
                body.x
                    + prefix.width() as u16
                    + cursor.saturating_sub(cells).min(available - 1) as u16,
                y,
            ));
        }
        y += 1;
    }
    let bottom = body.bottom();
    // Fixed action bar; empty or long lists never move the confirmation.
    let footer_y = bottom.saturating_sub(1);
    let target_y = footer_y.saturating_sub(1);
    if target_y >= y {
        let name = safe(&target.to_string_lossy());
        text(
            frame,
            line(target_y),
            format!(
                "{}{}",
                if panel.picker_selected {
                    "Selected: "
                } else {
                    "Current:  "
                },
                tail(&name, body.width.saturating_sub(10) as usize)
            ),
            normal,
        );
    }
    if footer_y >= y {
        let open = " Open Folder ";
        let cancel = " Cancel ";
        let open_w = open.width() as u16;
        let cancel_w = cancel.width() as u16;
        if body.width >= open_w {
            action(
                frame,
                panel,
                Rect::new(body.right() - open_w, footer_y, open_w, 1),
                open,
                confirm_style,
                PickerAction::Open,
            );
            if body.width > open_w + cancel_w {
                action(
                    frame,
                    panel,
                    Rect::new(body.right() - open_w - cancel_w - 1, footer_y, cancel_w, 1),
                    cancel,
                    muted,
                    PickerAction::Cancel,
                );
            }
            if body.width > open_w + cancel_w + 25 {
                text(
                    frame,
                    Rect::new(body.x, footer_y, body.width - open_w - cancel_w - 2, 1),
                    "Enter browse · Ctrl+Enter open",
                    muted,
                );
            }
        }
    }

    let list_bottom = target_y.max(y);
    let height = list_bottom.saturating_sub(y);
    if height < 1 {
        return;
    }
    let wide = body.width >= 52;
    let sidebar_w = if wide { 18u16.min(body.width / 3) } else { 0 };
    let content_x = body.x + if wide { sidebar_w + 2 } else { 0 };
    let content_w = body.right().saturating_sub(content_x);
    let header = Rect::new(content_x, y, content_w, 1);
    let count = panel.rows.len();
    let heading = format!("FOLDERS  ·  {count}");
    text(frame, header, heading, muted.add_modifier(Modifier::BOLD));
    if wide {
        text(
            frame,
            Rect::new(body.x, y, sidebar_w, 1),
            "PLACES",
            muted.add_modifier(Modifier::BOLD),
        );
        let mut places: Vec<(String, PathBuf)> = Vec::new();
        if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
            places.push(("Home".into(), PathBuf::from(home)));
        }
        places.push(("Workspace".into(), workspace));
        if let Some(root) = dir.ancestors().last() {
            places.push(("Root".into(), root.to_path_buf()));
        }
        for path in recent
            .into_iter()
            .filter(|path| !places.iter().any(|(_, p)| p == path))
            .take(4)
            .collect::<Vec<_>>()
        {
            let label = path
                .file_name()
                .unwrap_or(path.as_os_str())
                .to_string_lossy()
                .into_owned();
            places.push((label, path));
        }
        for (i, (label, path)) in places
            .into_iter()
            .take(height.saturating_sub(1) as usize)
            .enumerate()
        {
            let r = Rect::new(body.x, y + 1 + i as u16, sidebar_w, 1);
            let name = tail(&safe(&label), sidebar_w.saturating_sub(2) as usize);
            let label = format!("  {name}");
            let style = if path == dir {
                accent.add_modifier(Modifier::BOLD)
            } else {
                normal
            };
            action(frame, panel, r, &label, style, PickerAction::Browse(path));
        }
        for i in 0..height {
            text(
                frame,
                Rect::new(body.x + sidebar_w, y + i, 1, 1),
                "│",
                Style::default().fg(p.border),
            );
        }
    } else if height >= 2 {
        // On small terminals replace the sidebar with a compact shortcut line.
        let mut x = body.x;
        for (label, path) in [
            (
                " Home ",
                std::env::var_os("HOME")
                    .or_else(|| std::env::var_os("USERPROFILE"))
                    .map(PathBuf::from),
            ),
            (" Root ", dir.ancestors().last().map(PathBuf::from)),
            (" Workspace ", Some(workspace)),
        ] {
            let w = label.width() as u16;
            if let Some(path) = path {
                if body.right().saturating_sub(x) >= w {
                    action(
                        frame,
                        panel,
                        Rect::new(x, y, w, 1),
                        label,
                        accent,
                        PickerAction::Browse(path),
                    );
                    x += w;
                }
            }
        }
    }
    let list_y = y + 1;
    let list_height = height.saturating_sub(1);
    let scroll = count > list_height as usize;
    let list_w = content_w.saturating_sub(u16::from(scroll));
    panel.list_area = Rect::new(content_x, list_y, list_w, list_height);
    panel.list_offset = panel
        .list_offset
        .min(count.saturating_sub(list_height as usize));
    if count == 0 && list_height > 0 {
        text(
            frame,
            Rect::new(content_x, list_y, list_w, 1),
            if panel.message.is_empty() {
                "No subfolders".into()
            } else {
                panel.message.clone()
            },
            muted,
        );
    }
    for (i, row) in panel
        .rows
        .iter()
        .enumerate()
        .skip(panel.list_offset)
        .take(list_height as usize)
    {
        let active = panel.picker_selected && i == panel.selected;
        let style = if active { primary } else { normal };
        let icon = if matches!(row.value, RowValue::BrowsePath(_)) {
            forge_ui::Icons::folder_closed()
        } else {
            " "
        };
        let label = format!(
            " {} {} {}",
            if active { "›" } else { " " },
            icon,
            safe(&row.label)
        );
        let r = Rect::new(
            content_x,
            list_y + (i - panel.list_offset) as u16,
            list_w,
            1,
        );
        let hovered = pointer.is_some_and(|point| r.contains(point));
        let style = if hovered && !active {
            normal.bg(p.selection)
        } else {
            style
        };
        text(frame, r, label, style);
        if matches!(row.value, RowValue::BrowsePath(_)) && r.width >= 6 {
            text(
                frame,
                Rect::new(r.right() - 2, r.y, 1, 1),
                "›",
                style.fg(if active { p.on_accent } else { p.fg_dim }),
            );
        }
    }
    if scroll && list_height > 0 {
        let thumb = ((list_height as usize * list_height as usize) / count).max(1);
        let travel = list_height as usize - thumb;
        let start = panel.list_offset * travel / count.saturating_sub(list_height as usize).max(1);
        for i in 0..list_height as usize {
            text(
                frame,
                Rect::new(content_x + list_w, list_y + i as u16, 1, 1),
                if (start..start + thumb).contains(&i) {
                    "┃"
                } else {
                    "│"
                },
                muted,
            );
        }
    }
    if let Some(point) = pointer {
        if let Some((hit, command)) = panel
            .picker_hits
            .iter()
            .find(|(hit, _)| hit.contains(point))
        {
            if !matches!(command, PickerAction::Open) {
                frame.buffer_mut().set_style(
                    *hit,
                    Style::default()
                        .bg(p.selection)
                        .add_modifier(Modifier::UNDERLINED),
                );
            }
        }
    }
}
