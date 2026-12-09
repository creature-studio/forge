//! Path picker integration. Workspace switching remains an App operation.
use super::*;
use forge_ui::path_picker::{PathPicker, PathPickerMode};

impl App {
    pub(super) fn open_workspace_picker(&mut self) {
        let picker = PathPicker::new(self.files.root().to_path_buf(), PathPickerMode::Directory);
        self.open_history_child(PanelKind::PathPicker(picker));
    }

    pub(super) fn navigate_path_picker(&mut self, path: PathBuf) {
        if let Some(panel) = &mut self.tools.panel {
            if let PanelKind::PathPicker(picker) = &mut panel.kind {
                picker.set_directory(path);
                panel.picker_entries = None;
                panel.picker_selected = false;
                panel.picker_hits.clear();
                panel.input = tui_input::Input::default();
                panel.rows.clear();
                panel.selected = 0;
                panel.list_offset = 0;
                panel.last_click = None;
                self.cancel_tool_read();
                self.refresh_path_picker();
            }
        }
    }

    pub(super) fn refresh_path_picker(&mut self) {
        let Some(panel) = &mut self.tools.panel else {
            return;
        };
        let PanelKind::PathPicker(picker) = &panel.kind else {
            return;
        };
        panel.detail = format!(
            "Type to filter · Alt+Up parent · Ctrl+L path · Ctrl+H hidden [{}]",
            if picker.shows_hidden() { "on" } else { "off" }
        );
        let mut rows = Vec::new();
        let query = panel.input.value();
        if let Some(entries) = &panel.picker_entries {
            rows.extend(
                entries
                    .iter()
                    .filter(|entry| picker.matches(entry, query))
                    .map(|entry| ToolRow {
                        label: format!(
                            "{}{}",
                            entry.path.file_name().unwrap_or_default().to_string_lossy(),
                            if entry.directory { "/" } else { "" }
                        ),
                        value: if entry.directory {
                            RowValue::BrowsePath(entry.path.clone())
                        } else {
                            RowValue::SelectPath(entry.path.clone())
                        },
                    }),
            );
            panel.message = if rows.is_empty() {
                if query.is_empty() {
                    "No subfolders".into()
                } else {
                    "No matching folders".into()
                }
            } else {
                String::new()
            };
        } else if self.tools.pending_picker.is_none() {
            panel.message = "Loading folders…".into();
            let picker = picker.clone();
            self.tools.pending_picker = Some(self.services.jobs.spawn(
                JobPriority::High,
                Some("tools:path-picker".into()),
                async move { Ok(tokio::task::spawn_blocking(move || picker.read()).await??) },
            ));
        }
        panel.rows = rows;
        panel.selected = 0;
        panel.picker_selected = !query.is_empty() && !panel.rows.is_empty();
        panel.list_offset = 0;
        panel.last_click = None;
        panel.show_selected();
    }

    pub(super) fn poll_path_picker(&mut self) {
        let Some((_, result)) =
            pending_request::take_ready(&mut self.tools.pending_picker, JobHandle::try_join)
        else {
            return;
        };
        let Some(panel) = &mut self.tools.panel else {
            return;
        };
        if !matches!(panel.kind, PanelKind::PathPicker(_)) {
            return;
        }
        match result {
            Ok(Ok(entries)) => {
                panel.picker_entries = Some(entries);
                self.refresh_path_picker();
            }
            Ok(Err(error)) => panel.message = format!("Cannot list folder: {error}"),
            Err(error) => panel.message = format!("Folder job failed: {error}"),
        }
    }

    pub(super) fn select_workspace_path(&mut self, path: PathBuf) {
        if self.write_busy() {
            if let Some(panel) = &mut self.tools.panel {
                panel.message = "Wait for the current write to finish".into();
            }
            return;
        }
        match path.canonicalize() {
            Ok(path) if path.is_dir() => {
                self.close_tools();
                self.switch_workspace(path);
            }
            _ => {
                if let Some(panel) = &mut self.tools.panel {
                    panel.message = "Cannot open directory".into();
                }
            }
        }
    }

    pub(crate) fn picker_target(panel: &Panel) -> Option<PathBuf> {
        let PanelKind::PathPicker(picker) = &panel.kind else {
            return None;
        };
        if panel.picker_selected {
            if let Some(RowValue::BrowsePath(path) | RowValue::SelectPath(path)) =
                panel.rows.get(panel.selected).map(|row| &row.value)
            {
                return Some(path.clone());
            }
        }
        Some(picker.directory().to_path_buf())
    }

    fn perform_picker_action(&mut self, action: PickerAction) {
        match action {
            PickerAction::Browse(path) => self.navigate_path_picker(path),
            PickerAction::Open => {
                if let Some(path) = self.tools.panel.as_ref().and_then(Self::picker_target) {
                    self.select_workspace_path(path);
                }
            }
            PickerAction::Cancel => self.back_tools(),
            PickerAction::EditPath => {
                let Some(PanelKind::PathPicker(picker)) =
                    self.tools.panel.as_ref().map(|p| &p.kind)
                else {
                    return;
                };
                let dir = picker.directory().to_string_lossy().into_owned();
                self.prompt(
                    PromptAction::OpenWorkspace,
                    "Open workspace directory",
                    dir,
                    "Absolute path, ~/path, or relative to current workspace · Enter open",
                );
            }
            PickerAction::ToggleHidden => {
                if let Some(PanelKind::PathPicker(picker)) =
                    self.tools.panel.as_mut().map(|p| &mut p.kind)
                {
                    picker.toggle_hidden();
                    self.refresh_path_picker();
                }
            }
        }
    }

    pub(super) fn handle_path_picker_mouse(&mut self, mouse: MouseEvent) -> bool {
        let Some(panel) = &mut self.tools.panel else {
            return false;
        };
        if !matches!(panel.kind, PanelKind::PathPicker(_)) {
            return false;
        }
        let point = ratatui::layout::Position::new(mouse.column, mouse.row);
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                if let Some(action) = panel
                    .picker_hits
                    .iter()
                    .find(|(area, _)| area.contains(point))
                    .map(|(_, action)| action.clone())
                {
                    self.perform_picker_action(action);
                } else if panel.list_area.contains(point) {
                    let index = (mouse.row - panel.list_area.y) as usize + panel.list_offset;
                    if let Some(row) = panel.rows.get(index) {
                        let now = std::time::Instant::now();
                        let double = panel.last_click.is_some_and(|(old, when)| {
                            old == index && now.duration_since(when) <= Duration::from_millis(450)
                        });
                        let value = row.value.clone();
                        let kind = panel.kind.clone();
                        panel.select_row(index);
                        panel.picker_selected = true;
                        panel.last_click = Some((index, now));
                        if double {
                            self.activate_tool_row(kind, value);
                        }
                    } else {
                        panel.picker_selected = false;
                    }
                }
            }
            MouseEventKind::ScrollDown | MouseEventKind::ScrollUp
                if panel.list_area.contains(point) =>
            {
                panel.scroll_rows(if matches!(mouse.kind, MouseEventKind::ScrollDown) {
                    3
                } else {
                    -3
                });
            }
            _ => {}
        }
        true
    }

    pub(super) fn handle_path_picker_key(&mut self, key: KeyEvent) -> bool {
        let Some(panel) = &mut self.tools.panel else {
            return false;
        };
        let PanelKind::PathPicker(picker) = &panel.kind else {
            return false;
        };
        let dir = picker.directory().to_path_buf();
        let empty = panel.input.value().is_empty();
        let selected = panel.rows.get(panel.selected).map(|r| r.value.clone());
        match (key.code, key.modifiers) {
            (KeyCode::Enter, KeyModifiers::CONTROL | KeyModifiers::SHIFT) => {
                self.perform_picker_action(PickerAction::Open)
            }
            (KeyCode::Enter, KeyModifiers::NONE) => {
                if panel.picker_selected {
                    if let Some(value) = selected {
                        let kind = PanelKind::PathPicker(picker.clone());
                        self.activate_tool_row(kind, value);
                    }
                } else if empty && self.tools.pending_picker.is_none() {
                    self.perform_picker_action(PickerAction::Open);
                }
            }
            (
                KeyCode::Up | KeyCode::Down | KeyCode::PageUp | KeyCode::PageDown,
                KeyModifiers::NONE,
            ) => {
                if !panel.rows.is_empty() {
                    let delta = match key.code {
                        KeyCode::Up => -1,
                        KeyCode::PageUp => -(panel.page_size() as isize),
                        KeyCode::PageDown => panel.page_size() as isize,
                        _ => 1,
                    };
                    let next = if !panel.picker_selected {
                        if delta < 0 {
                            panel.rows.len() - 1
                        } else {
                            0
                        }
                    } else {
                        panel.selected.saturating_add_signed(delta)
                    };
                    panel.select_row(next);
                    panel.picker_selected = true;
                }
            }
            (KeyCode::Tab, KeyModifiers::NONE) => {
                panel.picker_selected = !panel.picker_selected && !panel.rows.is_empty();
            }
            (KeyCode::Char('l' | 'L'), KeyModifiers::CONTROL) => {
                self.perform_picker_action(PickerAction::EditPath)
            }
            (KeyCode::Char('h' | 'H'), KeyModifiers::CONTROL) => {
                self.perform_picker_action(PickerAction::ToggleHidden)
            }
            (KeyCode::Right, KeyModifiers::ALT) | (KeyCode::Right, KeyModifiers::NONE)
                if empty || key.modifiers == KeyModifiers::ALT =>
            {
                if let Some(RowValue::BrowsePath(path)) = selected {
                    self.navigate_path_picker(path);
                }
            }
            (KeyCode::Up | KeyCode::Left, KeyModifiers::ALT)
            | (KeyCode::Left | KeyCode::Backspace, KeyModifiers::NONE)
                if empty || key.modifiers == KeyModifiers::ALT =>
            {
                if let Some(parent) = dir.parent() {
                    self.navigate_path_picker(parent.to_path_buf());
                }
            }
            (KeyCode::Char('r' | 'R'), KeyModifiers::CONTROL) => self.navigate_path_picker(dir),
            _ => return false,
        }
        true
    }
}
