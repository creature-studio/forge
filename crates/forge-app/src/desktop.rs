//! A desktop changes presentation, not project or process ownership.
use super::*;
mod agent_actions;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Desktop {
    #[default]
    Files,
    Agent,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AgentAction {
    Select(u64),
    Group(u64),
    Menu(u64, bool),
    Close(u64),
    NewAgent,
    NewOrchestrator,
    NewShell,
    NewGroup,
    Goto,
    SavedHeader,
    Saved(usize),
    Review,
}

/// Scope shown in the confirmation. Never automatically close arrivals after it.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct GroupClosePlan {
    root: PathBuf,
    id: u64,
    name: String,
    members: Vec<u64>,
    saved: Vec<(Option<String>, Option<u64>)>,
    detached: Vec<String>,
}

#[derive(Clone, Copy)]
pub(super) struct FilesPresentation {
    focus: PaneFocus,
    find_active: bool,
}

#[derive(Default)]
pub(super) struct DesktopState {
    active: Desktop,
    project_key: Option<PathBuf>,
    pub(super) files: Option<FilesPresentation>,
    agent_selection: HashMap<PathBuf, u64>,
    pub(super) agent_list_area: ratatui::layout::Rect,
    pub(super) agent_list_offset: usize,
    pub(super) agent_list_max_offset: usize,
    pub(super) agent_reveal_selection: bool,
    pub(super) saved_collapsed: bool,
    agent_badges: HashMap<u64, (bool, bool, crate::agent_awareness::Status, bool)>,
    pub(super) agent_titles: HashMap<u64, String>,
    pub(super) reports: Vec<ReportNotice>,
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
        self.terminals.agent_ids(root)
    }

    pub(super) fn agent_session_badge(
        term: &embedded_terminal::EmbeddedTerminal,
    ) -> (bool, bool, crate::agent_awareness::Status, bool) {
        use std::sync::atomic::Ordering;
        let ended = term.ended.load(Ordering::Acquire);
        let unread = !ended
            && !term.is_visible()
            && term.revision.load(Ordering::Acquire) != term.drawn_revision;
        (ended, unread, term.agent_status(), term.disconnected())
    }

    pub(super) fn agent_badges_changed(&self) -> bool {
        if !self.agent_desktop() {
            return false;
        }
        let Some(root) = self.desktop.project_key.as_deref() else {
            return false;
        };
        self.terminals
            .inactive()
            .iter()
            .chain(self.terminals.active.iter())
            .filter(|t| t.workspace_origin() == Some(root))
            .any(|t| {
                self.desktop.agent_badges.get(&t.id).copied() != Some(Self::agent_session_badge(t))
                    || t.neural_hint_stale()
                    || self.desktop.agent_titles.get(&t.id) != Some(&t.display_title())
                    || t.tab_title_changed()
            })
    }

    pub(super) fn acknowledge_agent_badges(&mut self) {
        if !self.agent_desktop() {
            return;
        }
        let ids = self.agent_session_ids();
        // Capture the exact titles the sidebar will paint. Header rendering
        // or descriptor persistence may acknowledge the terminal's shared
        // dirty bit before the next sidebar frame, so that bit alone cannot
        // tell us whether the sidebar has displayed the latest title.
        self.desktop.agent_titles = ids
            .iter()
            .filter_map(|id| Some((*id, self.terminals.get(*id)?.draw_tab_title())))
            .collect();
        self.desktop.agent_badges = ids
            .into_iter()
            .filter_map(|id| {
                let term = self.terminals.get(id)?;
                Some((id, Self::agent_session_badge(term)))
            })
            .collect();
    }

    pub(super) fn scroll_agent_list(&mut self, delta: isize) {
        self.desktop.agent_reveal_selection = false;
        self.desktop.agent_list_offset = self
            .desktop
            .agent_list_offset
            .saturating_add_signed(delta)
            .min(self.desktop.agent_list_max_offset);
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
        if let Some(id) = current
            .or_else(|| {
                self.desktop
                    .agent_selection
                    .get(&root)
                    .copied()
                    .filter(|id| ids.contains(id))
            })
            .or_else(|| ids.first().copied())
        {
            self.terminals.activate(id);
            if let Some(term) = &mut self.terminals.active {
                term.maximized = false;
            }
            self.focus_terminal_input();
            self.desktop.agent_reveal_selection = true;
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
            AgentAction::Close(id) => self.close_terminal_tab_by_id(id),
            AgentAction::Group(id) => {
                let root = terminal_sessions::TerminalSessions::root_key(self.files.root());
                if self.terminals.group_members(&root, id).is_empty() {
                    let anchor = self
                        .agent_hits
                        .iter()
                        .find(|(_, a)| *a == action)
                        .map(|(r, _)| (r.x, r.y))
                        .unwrap_or((1, 3));
                    self.open_agent_context(action, anchor.0, anchor.1);
                } else {
                    self.terminals.toggle_group(&root, id);
                    self.desktop.agent_reveal_selection = false;
                    self.save_workspace_state();
                }
            }
            AgentAction::Menu(id, group) => {
                let anchor = self
                    .agent_hits
                    .iter()
                    .find(|(_, action)| *action == AgentAction::Menu(id, group))
                    .copied();
                if let Some((rect, _)) = anchor {
                    self.open_agent_context(
                        if group {
                            AgentAction::Group(id)
                        } else {
                            AgentAction::Select(id)
                        },
                        rect.x,
                        rect.y,
                    );
                }
            }
            AgentAction::NewAgent => self.open_agent_profiles(),
            AgentAction::NewOrchestrator => self.open_orchestrator_profiles(),
            AgentAction::NewShell => self.open_terminal_tab(),
            AgentAction::NewGroup => self.prompt(
                tools::PromptAction::CreateSessionGroup,
                "New group",
                String::new(),
                "Create an empty group; move sessions or launch an Agent into it.",
            ),
            AgentAction::Goto => self.open_tools(tools::PanelKind::Sessions),
            AgentAction::SavedHeader => {
                self.desktop.saved_collapsed = !self.desktop.saved_collapsed
            }
            AgentAction::Saved(index) => {
                let root = self.files.root().to_path_buf();
                self.apply_saved_terminal_action(
                    root,
                    forge_ui::ContextAction::RestoreTerminal(index),
                );
            }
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
        if self.navigation_modal_open() || self.navigation_busy() {
            self.session.status = "Finish current dialog or write before switching desktop".into();
            return;
        }
        self.change_desktop(desktop);
    }

    pub(super) fn change_desktop(&mut self, desktop: Desktop) {
        if self.active_desktop() == desktop {
            return;
        }
        if self.editing.in_preview {
            self.remember_workspace_tab();
            self.park_inline_editor();
        }
        self.cancel_pointer_capture();
        self.cancel_tab_drag();
        let window = self.layout_state.geometry.window;
        self.layout_state.geometry = PaneLayout {
            window,
            ..Default::default()
        };
        self.terminal_tab_bar = ratatui::layout::Rect::default();
        self.terminal_tab_hits.clear();
        self.workspace_tab_hits.clear();
        self.desktop_hits.clear();
        self.menu_hits.clear();
        self.agent_hits.clear();
        self.desktop.agent_list_area = ratatui::layout::Rect::default();
        self.desktop.agent_list_offset = 0;
        self.desktop.agent_list_max_offset = 0;
        self.desktop.agent_reveal_selection = true;
        self.desktop.agent_badges.clear();
        self.desktop.agent_titles.clear();
        self.activity_hits.clear();
        self.tab_interaction.clear_rendered();
        if desktop == Desktop::Agent {
            self.desktop.files = Some(FilesPresentation {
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
                self.session.focus = saved.focus;
                self.preview_state.find.input_active =
                    saved.find_active && self.preview_state.find.open;
            }
            // Files never owns a terminal view or keyboard focus. The session
            // remains alive and selected for the next Agent desktop visit.
            if let Some(term) = &mut self.terminals.active {
                term.set_visible(false);
                term.maximized = false;
            }
            self.clear_detached_terminal();
            self.maybe_open_direct_editor();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn explicit_agent_entry_respects_restore_mode_without_replaying_agents() {
        let dir = tempfile::tempdir().unwrap();
        for ask in [false, true] {
            let mut app = create_workspace_at(ColorMode::Ansi16, dir.path().to_path_buf());
            app.workspace_storage = None;
            let mut group = terminal_sessions::RestorableGroup::default();
            group.tabs.push(embedded_terminal::RestorableTab {
                context_binding: crate::group_context::Binding::Unbound,
                runtime_id: None,
                profile_id: None,
                sidebar_rank: None,
                sidebar_group: None,
                session_alias: None,
                label: "saved shell".into(),
                initial_cwd: dir.path().to_path_buf(),
                reported_cwd: None,
                process_cwd: None,
                history: None,
            });
            app.terminals.restore_descriptors(dir.path(), group);
            app.config.terminal_restore = if ask {
                forge_config::TerminalRestoreMode::Ask
            } else {
                forge_config::TerminalRestoreMode::Auto
            };
            app.handle_key(KeyEvent::new(
                KeyCode::Char('2'),
                KeyModifiers::ALT | KeyModifiers::SHIFT,
            ));
            assert!(app.agent_desktop());
            if ask {
                assert!(app.session.context_menu.is_some());
                assert!(app.terminals.active.is_none());
                assert_eq!(app.terminals.saved_tabs(dir.path()).len(), 1);
            } else {
                let id = app.terminals.active.as_ref().unwrap().id;
                assert!(app.terminals.saved_tabs(dir.path()).is_empty());
                app.switch_desktop(Desktop::Files);
                app.handle_key(KeyEvent::new(KeyCode::F(8), KeyModifiers::NONE));
                assert_eq!(app.terminals.active.as_ref().unwrap().id, id);
            }
        }
    }

    #[tokio::test]
    async fn background_badges_are_project_scoped_and_coalesced() {
        use std::sync::atomic::Ordering;
        let first = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let mut app = create_workspace_at(ColorMode::Ansi16, first.path().to_path_buf());
        app.workspace_storage = None;
        app.open_terminal_tab();
        let id = app.terminals.active.as_ref().unwrap().id;
        app.open_terminal_tab();
        let background = app.terminals.get(id).unwrap();
        background.revision.fetch_add(1, Ordering::Release);
        assert!(App::agent_session_badge(background).1);
        assert!(app.agent_badges_changed());
        app.acknowledge_agent_badges();
        background_title_ack(&app);
        assert!(!app.agent_badges_changed());
        app.terminals
            .get(id)
            .unwrap()
            .ended
            .store(true, Ordering::Release);
        assert!(app.agent_badges_changed());
        app.switch_workspace(other.path().to_path_buf());
        app.switch_desktop(Desktop::Agent);
        assert!(!app.agent_badges_changed());
    }

    #[tokio::test]
    async fn agent_sidebar_detects_title_change_even_after_header_acknowledgement() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = create_workspace_at(ColorMode::Ansi16, dir.path().to_path_buf());
        app.workspace_storage = None;
        app.open_terminal_tab();
        let id = app.terminals.active.as_ref().unwrap().id;
        app.acknowledge_agent_badges();
        let before = app.desktop.agent_titles.get(&id).cloned().unwrap();
        let term = app.terminals.get_mut(id).unwrap();
        term.set_session_alias("Changed title");
        assert_ne!(before, term.draw_tab_title());
        assert!(!term.tab_title_changed());
        assert!(app.agent_badges_changed());
        app.acknowledge_agent_badges();
        assert_eq!(
            app.desktop.agent_titles.get(&id).map(String::as_str),
            Some("Changed title")
        );
    }

    fn background_title_ack(app: &App) {
        for id in app.agent_session_ids() {
            if let Some(term) = app.terminals.get(id) {
                term.draw_tab_title();
            }
        }
    }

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
