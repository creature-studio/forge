//! Agent session and group commands. The desktop only owns presentation.
use super::*;
impl App {
    pub(crate) fn open_agent_context(&mut self, action: AgentAction, column: u16, row: u16) {
        use forge_ui::{ContextAction, ContextMenu, ContextMenuItem, ContextTarget};
        if let AgentAction::Saved(index) = action {
            let root = self.files.root().to_path_buf();
            let Some(tab) = self.terminals.saved_tabs(&root).get(index) else {
                return;
            };
            let items = [
                ContextAction::RestoreTerminal(index),
                ContextAction::ForgetSavedTerminal(index),
            ]
            .into_iter()
            .map(|action| ContextMenuItem {
                action,
                enabled: true,
            })
            .collect();
            self.session.context_menu =
                ContextMenu::new(items, column, row, ContextTarget::SavedTerminals { root });
            if let Some(menu) = &mut self.session.context_menu {
                menu.labels.insert(
                    ContextAction::RestoreTerminal(index),
                    if tab.runtime_id.is_some() {
                        "Open retained session"
                    } else {
                        "Relaunch session"
                    }
                    .into(),
                );
            }
            return;
        }
        if let AgentAction::Group(id) | AgentAction::Menu(id, true) = action {
            let root = terminal_sessions::TerminalSessions::root_key(self.files.root());
            let Some(group) = self.terminals.group(&root, id) else {
                return;
            };
            let items = [
                ContextAction::NewAgentInGroup,
                ContextAction::NewShellInGroup,
                ContextAction::RenameSessionGroup,
                ContextAction::ToggleSessionGroup,
                ContextAction::MoveGroupUp,
                ContextAction::MoveGroupDown,
                ContextAction::DissolveSessionGroup,
            ]
            .into_iter()
            .map(|action| ContextMenuItem {
                action,
                enabled: match action {
                    ContextAction::MoveGroupUp => self.terminals.can_move_group(&root, id, false),
                    ContextAction::MoveGroupDown => self.terminals.can_move_group(&root, id, true),
                    ContextAction::ToggleSessionGroup => {
                        !self.terminals.group_members(&root, id).is_empty()
                    }
                    _ => true,
                },
            })
            .collect();
            let collapsed = group.collapsed;
            self.session.context_menu = ContextMenu::new(
                items,
                column,
                row,
                ContextTarget::NamedAgentGroup { root, id },
            );
            if let Some(menu) = &mut self.session.context_menu {
                menu.labels.insert(
                    ContextAction::ToggleSessionGroup,
                    if collapsed {
                        "Expand group"
                    } else {
                        "Collapse group"
                    }
                    .into(),
                );
            }
            return;
        }
        let (id, actions, group) = match action {
            AgentAction::Select(id) | AgentAction::Menu(id, false) => (
                id,
                vec![
                    ContextAction::RenameSession,
                    ContextAction::ResetSessionTitle,
                    ContextAction::SessionGroup,
                    ContextAction::UngroupSession,
                    ContextAction::SessionDetails,
                    ContextAction::DuplicateSession,
                    ContextAction::RestartSession,
                    ContextAction::ReconnectSession,
                    ContextAction::DetachSession,
                    ContextAction::CloseSession,
                ],
                false,
            ),
            _ => return,
        };
        let root = terminal_sessions::TerminalSessions::root_key(self.files.root());
        let Some(term) = self
            .terminals
            .get(id)
            .filter(|term| term.workspace_origin() == Some(root.as_path()))
        else {
            return;
        };
        let items = actions
            .into_iter()
            .map(|action| ContextMenuItem {
                action,
                enabled: match action {
                    ContextAction::ReconnectSession => term.disconnected(),
                    ContextAction::DetachSession => {
                        term.persistent_id().is_some()
                            && !term.ended.load(std::sync::atomic::Ordering::Acquire)
                    }
                    ContextAction::UngroupSession => term.sidebar_group.is_some(),
                    ContextAction::ResetSessionTitle => term.session_alias.is_some(),
                    ContextAction::NewAgentInGroup
                    | ContextAction::NewShellInGroup
                    | ContextAction::DuplicateSession => {
                        self.terminals.can_open(self.config.max_live_sessions)
                    }
                    _ => true,
                },
            })
            .collect();
        self.session.context_menu = ContextMenu::new(
            items,
            column,
            row,
            ContextTarget::AgentSession { id, group },
        );
    }

    pub(crate) fn apply_agent_context(
        &mut self,
        id: u64,
        group: bool,
        action: forge_ui::ContextAction,
    ) {
        use forge_ui::ContextAction;
        let root = terminal_sessions::TerminalSessions::root_key(self.files.root());
        let Some(term) = self
            .terminals
            .get(id)
            .filter(|t| t.workspace_origin() == Some(root.as_path()))
        else {
            return;
        };
        match (group, action) {
            (false, ContextAction::RenameSession) => self.prompt(
                tools::PromptAction::RenameSession(id),
                "Rename session",
                term.session_alias
                    .clone()
                    .unwrap_or_else(|| term.display_title()),
                "Enter a custom title; empty restores the automatic Agent title.",
            ),
            (false, ContextAction::ResetSessionTitle) => {
                self.rename_agent_session(id, "");
            }
            (false, ContextAction::CloseSession) => self.close_terminal_tab_by_id(id),
            (false, ContextAction::DuplicateSession) => self.relaunch_agent_session(id, false),
            (false, ContextAction::SessionDetails) => self.open_session_details(id),
            (false, ContextAction::RestartSession) => {
                let title = term.display_title();
                self.confirm(tools::Operation::RestartSession(id),format!("Restart {title}? First create a fresh process. Running work and conversation context will not be transferred. The original remains until you confirm replacement."),None);
            }
            (false, ContextAction::ReconnectSession) => self.reconnect_agent_session(id),
            (false, ContextAction::DetachSession) => {
                if self.terminals.detach_by_id(&root, id) {
                    self.tab_interaction.forget(tab_group::TabKey::Terminal(id));
                    self.select_agent_session();
                    self.reconcile_terminal_focus();
                    self.desktop.saved_collapsed = false;
                    self.desktop.agent_reveal_selection = true;
                    self.save_workspace_state();
                    self.session.status = "Session detached; background process retained".into();
                } else {
                    self.session.status =
                        "Cannot detach: session is not a live persistent PTY".into();
                }
            }
            (false, ContextAction::SessionGroup) => self.open_session_group_picker(id),
            (false, ContextAction::NewSessionGroup) => self.prompt(
                tools::PromptAction::SessionGroup(id),
                "New group",
                String::new(),
                "Enter a group name to create or join it.",
            ),
            (false, ContextAction::UngroupSession) => {
                self.set_session_group(id, "");
            }
            _ => {}
        }
    }

    fn open_session_details(&mut self, id: u64) {
        use forge_ui::{ContextAction, ContextMenu, ContextMenuItem, ContextTarget};
        let Some(term) = self.terminals.get(id) else {
            return;
        };
        let tab = term.recovery_descriptor(false);
        let (source, since, last) = term.agent_status_details();
        let duration = |d: Option<std::time::Duration>| {
            d.map(|d| {
                let s = d.as_secs();
                if s >= 60 {
                    format!("{}m {}s", s / 60, s % 60)
                } else {
                    format!("{s}s")
                }
            })
            .unwrap_or_else(|| "Unknown".into())
        };
        let status = if term.is_agent() {
            term.agent_status().label()
        } else {
            "Shell"
        };
        let lines = [
            format!("Title: {}", term.display_title()),
            format!(
                "Profile: {}",
                tab.profile_id.as_deref().unwrap_or("Default shell")
            ),
            format!("Directory: {}", tab.directory().display()),
            format!("Group: {}", tab.sidebar_group.as_deref().unwrap_or("None")),
            format!(
                "Backend: {}",
                if tab.runtime_id.is_some() {
                    "Persistent PTY"
                } else {
                    "Local PTY"
                }
            ),
            format!(
                "Connection: {}",
                if term.disconnected() {
                    "Disconnected"
                } else if tab.runtime_id.is_some() {
                    "Attached"
                } else {
                    "Local"
                }
            ),
            format!("Status: {status}"),
            format!("Source: {source}"),
            format!("Observed status for: {}", duration(since)),
            format!("Last sampled: {}", duration(last)),
        ];
        let mut labels = HashMap::new();
        let items = lines
            .into_iter()
            .enumerate()
            .map(|(i, line)| {
                let action = ContextAction::SessionInfoLine(i);
                labels.insert(action, line.chars().filter(|c| !c.is_control()).collect());
                ContextMenuItem {
                    action,
                    enabled: false,
                }
            })
            .collect();
        let window = self.layout_state.geometry.window;
        self.session.context_menu = ContextMenu::new(
            items,
            window.x + window.width / 4,
            window.y + 2,
            ContextTarget::SessionInfo,
        );
        if let Some(menu) = &mut self.session.context_menu {
            menu.labels = labels;
        }
    }

    fn open_session_group_picker(&mut self, id: u64) {
        use forge_ui::{ContextAction, ContextMenu, ContextMenuItem, ContextTarget};
        let root = terminal_sessions::TerminalSessions::root_key(self.files.root());
        let Some(term) = self
            .terminals
            .get(id)
            .filter(|term| term.workspace_origin() == Some(root.as_path()))
        else {
            return;
        };
        let current = term.sidebar_group.clone();
        let groups: Vec<_> = self
            .terminals
            .group_names(&root)
            .into_iter()
            .filter_map(|name| self.terminals.group_id(&root, &name))
            .collect();
        if groups.is_empty() {
            self.apply_agent_context(id, false, ContextAction::NewSessionGroup);
            return;
        }
        let mut items = vec![ContextMenuItem {
            action: ContextAction::NewSessionGroup,
            enabled: true,
        }];
        let mut labels = HashMap::new();
        for (i, gid) in groups.iter().enumerate() {
            let name = &self.terminals.group(&root, *gid).unwrap().name;
            let action = ContextAction::GroupDestination(i);
            let selected = current.as_ref() == Some(name);
            items.push(ContextMenuItem {
                action,
                enabled: !selected,
            });
            labels.insert(
                action,
                format!("{}{}", name, if selected { " ✓" } else { "" }),
            );
        }
        items.push(ContextMenuItem {
            action: ContextAction::UngroupSession,
            enabled: current.is_some(),
        });
        let anchor = self
            .agent_hits
            .iter()
            .find(|(_, a)| *a == AgentAction::Select(id))
            .map(|(r, _)| r);
        let window = self.layout_state.geometry.window;
        let (x, y) = anchor.map_or(
            (window.x + window.width / 3, window.y + window.height / 3),
            |r| (r.x + r.width / 2, r.y),
        );
        self.session.context_menu =
            ContextMenu::new(items, x, y, ContextTarget::AgentGroupPicker { id, groups });
        if let Some(menu) = &mut self.session.context_menu {
            menu.labels = labels;
        }
    }

    pub(crate) fn rename_agent_session(&mut self, id: u64, value: &str) -> bool {
        let root = terminal_sessions::TerminalSessions::root_key(self.files.root());
        let Some(term) = self
            .terminals
            .get_mut(id)
            .filter(|t| t.workspace_origin() == Some(root.as_path()))
        else {
            return false;
        };
        if !term.set_session_alias(value) {
            return false;
        }
        self.save_workspace_state();
        true
    }

    pub(crate) fn set_session_group(&mut self, id: u64, value: &str) -> bool {
        let root = terminal_sessions::TerminalSessions::root_key(self.files.root());
        let value = value.trim();
        if value.chars().count() > 80 || value.chars().any(char::is_control) {
            return false;
        }
        if !self
            .terminals
            .set_group(&root, id, (!value.is_empty()).then(|| value.to_owned()))
        {
            return false;
        }
        if !value.is_empty() {
            self.terminals.expand_group(&root, value);
        }
        self.desktop.agent_reveal_selection = true;
        self.save_workspace_state();
        true
    }

    pub(crate) fn create_agent_group(&mut self, value: &str) -> bool {
        let name = value.trim();
        if name.is_empty() || name.chars().count() > 80 || name.chars().any(char::is_control) {
            return false;
        }
        let root = terminal_sessions::TerminalSessions::root_key(self.files.root());
        if !self.terminals.create_group(&root, name) {
            return false;
        }
        self.save_workspace_state();
        true
    }

    pub(crate) fn apply_named_group_context(
        &mut self,
        root: PathBuf,
        id: u64,
        action: forge_ui::ContextAction,
    ) {
        use forge_ui::ContextAction;
        if root != terminal_sessions::TerminalSessions::root_key(self.files.root()) {
            return;
        }
        let Some(name) = self.terminals.group(&root, id).map(|g| g.name.clone()) else {
            return;
        };
        match action {
            ContextAction::NewAgentInGroup => self.open_group_agent_profiles(id),
            ContextAction::NewShellInGroup => {
                let before = self.terminals.active.as_ref().map(|t| t.id);
                self.open_terminal_tab();
                if let Some(new) = self
                    .terminals
                    .active
                    .as_ref()
                    .map(|t| t.id)
                    .filter(|id| Some(*id) != before)
                {
                    self.set_session_group(new, &name);
                }
            }
            ContextAction::RenameSessionGroup => self.prompt(
                tools::PromptAction::RenameSessionGroup { root, id },
                "Rename group",
                name,
                "Enter a unique group name.",
            ),
            ContextAction::DissolveSessionGroup => {
                if self.terminals.dissolve_group(&root, &name) {
                    self.desktop.agent_reveal_selection = true;
                    self.save_workspace_state();
                    self.session.status = format!("Ungrouped {name} · sessions remain running");
                }
            }
            ContextAction::ToggleSessionGroup => {
                self.terminals.toggle_group(&root, id);
                self.desktop.agent_reveal_selection = false;
                self.save_workspace_state();
            }
            ContextAction::MoveGroupUp | ContextAction::MoveGroupDown => {
                if self
                    .terminals
                    .move_group(&root, id, action == ContextAction::MoveGroupDown)
                {
                    self.desktop.agent_reveal_selection = false;
                    self.save_workspace_state();
                }
            }
            _ => {}
        }
    }

    pub(crate) fn rename_group_by_id(&mut self, root: &Path, id: u64, value: &str) -> bool {
        if root != terminal_sessions::TerminalSessions::root_key(self.files.root()) {
            return false;
        }
        let Some(name) = self.terminals.group(root, id).map(|g| g.name.clone()) else {
            return false;
        };
        self.rename_session_group(&name, value)
    }

    pub(crate) fn rename_session_group(&mut self, old: &str, value: &str) -> bool {
        let value = value.trim();
        if value.is_empty() || value.chars().count() > 80 || value.chars().any(char::is_control) {
            return false;
        }
        let root = terminal_sessions::TerminalSessions::root_key(self.files.root());
        if !self.terminals.rename_group(&root, old, value) {
            return false;
        }
        self.save_workspace_state();
        true
    }
}
