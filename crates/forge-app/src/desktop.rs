//! A desktop changes presentation, not project or process ownership.
use super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Desktop {
    #[default]
    Files,
    Agent,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AgentAction {
    Select(u64),
    NewAgent,
    NewShell,
    Review,
}

#[derive(Clone, Copy)]
pub(super) struct FilesPresentation {
    pub(super) terminal: Option<u64>,
    pub(super) visible: bool,
    pub(super) focused: bool,
    pub(super) maximized: bool,
    focus: PaneFocus,
    find_active: bool,
}

#[derive(Default)]
pub(super) struct DesktopState {
    active: Desktop,
    project_key: Option<PathBuf>,
    pub(super) files: Option<FilesPresentation>,
    agent_selection: HashMap<PathBuf, u64>,
}

impl App {
    pub(super) fn active_desktop(&self) -> Desktop {
        self.desktop.active
    }

    pub(super) fn agent_desktop(&self) -> bool {
        self.active_desktop() == Desktop::Agent
    }

    pub(super) fn agent_session_ids(&self) -> Vec<u64> {
        let fallback;
        let root = if let Some(key) = &self.desktop.project_key {
            key.as_path()
        } else {
            fallback = terminal_sessions::TerminalSessions::root_key(self.files.root());
            fallback.as_path()
        };
        let mut ids: Vec<_> = self
            .terminals
            .inactive()
            .iter()
            .chain(self.terminals.active.iter())
            .filter(|t| t.workspace_origin() == Some(root))
            .map(|t| t.id)
            .collect();
        ids.sort_unstable();
        ids
    }

    pub(super) fn select_agent_session(&mut self) {
        let root = terminal_sessions::TerminalSessions::root_key(self.files.root());
        let ids = self.agent_session_ids();
        let current = self
            .terminals
            .active
            .as_ref()
            .map(|t| t.id)
            .filter(|id| ids.contains(id));
        if let Some(id) = self
            .desktop
            .agent_selection
            .get(&root)
            .copied()
            .filter(|id| ids.contains(id))
            .or(current)
            .or_else(|| ids.first().copied())
        {
            self.terminals.activate(id);
            if let Some(term) = &mut self.terminals.active {
                term.maximized = false;
            }
            self.focus_terminal_input();
        } else if let Some(term) = &mut self.terminals.active {
            term.set_visible(false);
        }
    }

    pub(super) fn handle_agent_action(&mut self, action: AgentAction) {
        if !self.agent_desktop() || self.modal_open() {
            return;
        }
        match action {
            AgentAction::Select(id) => self.activate_terminal_tab(id),
            AgentAction::NewAgent => self.open_shell_profiles(false),
            AgentAction::NewShell => self.open_terminal_tab(),
            AgentAction::Review => {
                if self.write_busy() {
                    return;
                }
                self.switch_desktop(Desktop::Files);
                self.focus_workspace_input();
                self.set_sidebar_visible(true);
                self.enter_git_sidebar();
            }
        }
    }

    pub(super) fn switch_desktop(&mut self, desktop: Desktop) {
        if self.active_desktop() == desktop {
            return;
        }
        if self.modal_open() || self.write_busy() {
            self.session.status = "Finish current dialog or write before switching desktop".into();
            return;
        }
        self.change_desktop(desktop);
    }

    pub(super) fn change_desktop(&mut self, desktop: Desktop) {
        if self.active_desktop() == desktop {
            return;
        }
        self.cancel_pointer_capture();
        self.cancel_tab_drag();
        self.layout_state.geometry = PaneLayout::default();
        self.terminal_tab_bar = ratatui::layout::Rect::default();
        self.terminal_tab_hits.clear();
        self.workspace_tab_hits.clear();
        self.layout_header_hits.clear();
        self.desktop_hits.clear();
        self.agent_hits.clear();
        self.activity_hits.clear();
        self.tab_interaction.clear_rendered();
        if desktop == Desktop::Agent {
            let term = self.terminals.active.as_ref();
            self.desktop.files = Some(FilesPresentation {
                terminal: term.map(|t| t.id),
                visible: term.is_some_and(|t| t.is_visible()),
                focused: term.is_some_and(|t| t.is_focused()),
                maximized: term.is_some_and(|t| t.maximized),
                focus: self.session.focus,
                find_active: self.preview_state.find.input_active,
            });
            self.desktop.project_key = Some(terminal_sessions::TerminalSessions::root_key(
                self.files.root(),
            ));
            self.desktop.active = Desktop::Agent;
            self.preview_state.find.input_active = false;
            self.select_agent_session();
        } else {
            let root = terminal_sessions::TerminalSessions::root_key(self.files.root());
            if let Some(id) = self
                .terminals
                .active
                .as_ref()
                .map(|t| t.id)
                .filter(|id| self.agent_session_ids().contains(id))
            {
                self.desktop.agent_selection.insert(root, id);
            }
            self.desktop.active = Desktop::Files;
            self.desktop.project_key = None;
            if let Some(saved) = self.desktop.files.take() {
                let restored = saved
                    .terminal
                    .filter(|id| self.terminals.get(*id).is_some());
                if let Some(id) = restored {
                    self.terminals.activate(id);
                }
                if let Some(term) = &mut self.terminals.active {
                    term.set_visible(restored.is_some() && saved.visible);
                    term.set_focused(restored.is_some() && saved.focused);
                    term.maximized = restored.is_some() && saved.maximized;
                }
                self.session.focus = saved.focus;
                self.preview_state.find.input_active =
                    saved.find_active && self.preview_state.find.open;
            }
            self.reconcile_desktop_split();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn desktops_preserve_project_identity_and_filter_foreign_sessions() {
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        let mut app = create_workspace_at(ColorMode::Ansi16, first.path().to_path_buf());
        app.workspace_storage = None;
        app.open_terminal_tab();
        let first_id = app.terminals.active.as_ref().unwrap().id;
        let root = app.files.root().to_path_buf();
        app.layout_state
            .set_terminal_position(layout_state::TerminalPosition::Right);
        app.switch_desktop(Desktop::Agent);
        assert_eq!(app.files.root(), root);
        assert_eq!(app.agent_session_ids(), vec![first_id]);
        app.switch_desktop(Desktop::Files);
        assert_eq!(
            app.layout_state.terminal_position(),
            layout_state::TerminalPosition::Right
        );
        assert_eq!(app.terminals.active.as_ref().unwrap().id, first_id);
        app.switch_workspace(second.path().to_path_buf());
        app.switch_desktop(Desktop::Agent);
        assert!(app.agent_session_ids().is_empty());
        assert!(app.terminal_tab_group().items.is_empty());
        assert!(app.terminals.get(first_id).is_some());
        app.open_terminal_tab();
        let second_id = app.terminals.active.as_ref().unwrap().id;
        assert_ne!(first_id, second_id);
        assert_eq!(app.agent_session_ids(), vec![second_id]);
        app.activate_terminal_tab(first_id);
        assert_eq!(app.terminals.active.as_ref().unwrap().id, second_id);
        app.switch_workspace(root.clone());
        assert_eq!(app.active_desktop(), Desktop::Files);
        assert_eq!(app.files.root(), root);
        app.switch_desktop(Desktop::Agent);
        assert_eq!(app.agent_session_ids(), vec![first_id]);
        assert_eq!(app.terminals.active.as_ref().unwrap().id, first_id);
        assert!(app.terminals.get(second_id).is_some());
    }
}
