//! Explicit document commands; ordinary editor keystrokes stay in editor.rs.
use super::*;
use crate::workspace_tabs::TabAction;

impl App {
    fn open_editor_quick_open(&mut self) {
        // Keep the actual editor in place (including selection and cursor).
        // This picker gets explicit temporary input ownership; close_tools
        // restores the original editor without rebuilding or reloading it.
        self.open_tools(tools::PanelKind::Files);
        self.tools.editor_quick_open = true;
        if let Some(panel) = &mut self.tools.panel {
            panel.title = "Quick Open · file".into();
            panel.detail =
                "Name or path · words separated by spaces · ↑/↓ select · Enter open · Esc cancel"
                    .into();
        }
    }

    pub(super) fn dispatch_editor_command(&mut self, key: KeyEvent) -> bool {
        if !(self.editing.in_preview || self.standalone_editor) || self.editing.exit_confirmation()
        {
            return false;
        }
        let ctrl_shift = KeyModifiers::CONTROL | KeyModifiers::SHIFT;
        match (key.code, key.modifiers) {
            (KeyCode::Char('f' | 'F'), mods) if mods == ctrl_shift => {
                self.open_tools(tools::PanelKind::Content);
                self.tools.editor_quick_open = true;
                true
            }
            (KeyCode::Char('p' | 'P'), KeyModifiers::CONTROL) => {
                self.open_editor_quick_open();
                true
            }
            (KeyCode::Char('w' | 'W'), KeyModifiers::CONTROL) => {
                let Some(path) = self.active_editor_path().map(Path::to_owned) else {
                    return true;
                };
                if self.standalone_editor {
                    self.request_close_editor_path(&path);
                } else {
                    // A clean transient file uses exactly the same close
                    // transition as a pinned file; no dangling passive view.
                    self.pin_editor_document(&path);
                    if let Some(id) = self.workspace_tabs.for_path(&path).map(|tab| tab.id) {
                        self.handle_workspace_tab_action(TabAction::Close(id));
                    }
                }
                true
            }
            (KeyCode::Tab | KeyCode::PageDown, KeyModifiers::CONTROL) => {
                if self.editing.in_preview {
                    self.handle_workspace_tab_action(TabAction::Cycle(false));
                }
                true
            }
            (KeyCode::BackTab | KeyCode::PageUp, KeyModifiers::CONTROL) => {
                if self.editing.in_preview {
                    self.handle_workspace_tab_action(TabAction::Cycle(true));
                }
                true
            }
            (KeyCode::Tab | KeyCode::BackTab, mods) if mods == ctrl_shift => {
                if self.editing.in_preview {
                    self.handle_workspace_tab_action(TabAction::Cycle(true));
                }
                true
            }
            _ => false,
        }
    }
}
