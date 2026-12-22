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
            use terminal_sessions::{DormantKind, TerminalSessions};
            let kind = self
                .terminals
                .dormant_kind(&TerminalSessions::root_key(&root), tab);
            if kind == DormantKind::Stale {
                return;
            }
            let items = [
                ContextAction::RestoreTerminal(index),
                if tab.runtime_id.is_some() {
                    ContextAction::CloseRetainedTerminal(index)
                } else {
                    ContextAction::ForgetSavedTerminal(index)
                },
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
                    match kind {
                        DormantKind::Background => "Reattach",
                        DormantKind::Finishing => "View final output",
                        DormantKind::Unverified => "Try to reconnect",
                        DormantKind::Archive => "View read-only output",
                        DormantKind::Launch => "Launch again (new process)",
                        DormantKind::Stale => unreachable!(),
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
                ContextAction::EditGroupContext,
                ContextAction::BindGroupContext,
                ContextAction::ToggleSessionGroup,
                ContextAction::MoveGroupUp,
                ContextAction::MoveGroupDown,
                ContextAction::PruneExitedSessions,
                ContextAction::DissolveSessionGroup,
                ContextAction::CloseSessionGroup,
            ]
            .into_iter()
            .map(|action| ContextMenuItem {
                action,
                enabled: match action {
                    ContextAction::PruneExitedSessions => {
                        !self.terminals.prunable_members(&root, id).is_empty()
                    }
                    ContextAction::MoveGroupUp => self.terminals.can_move_group(&root, id, false),
                    ContextAction::MoveGroupDown => self.terminals.can_move_group(&root, id, true),
                    ContextAction::ToggleSessionGroup => self
                        .terminals
                        .member_blocks(&root, id)
                        .into_iter()
                        .any(|block| {
                            use terminal_sessions::{DormantKind, SidebarBlock};
                            match block {
                                SidebarBlock::Session(_) => true,
                                SidebarBlock::Saved(i) => {
                                    self.terminals.saved_tabs(&root).get(i).is_some_and(|tab| {
                                        matches!(
                                            self.terminals.dormant_kind(&root, tab),
                                            DormantKind::Background
                                                | DormantKind::Finishing
                                                | DormantKind::Unverified
                                        )
                                    })
                                }
                                SidebarBlock::Group(_) => false,
                            }
                        }),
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
        let (id, mut actions, group) = match action {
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
        if term.is_agent() {
            actions.push(ContextAction::AgentLearningToggle);
            actions.push(ContextAction::AgentLearningFeedback);
            if term.learning_profile().is_some() {
                actions.push(ContextAction::AgentTraining);
            }
        }
        let items = actions
            .into_iter()
            .map(|action| ContextMenuItem {
                action,
                enabled: match action {
                    ContextAction::AgentLearningFeedback => term.has_learning_sample(),
                    ContextAction::ReconnectSession => term.disconnected(),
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
        if let Some(menu) = &mut self.session.context_menu {
            menu.labels.insert(
                ContextAction::AgentLearningToggle,
                if crate::agent_shadow::learning::enabled() {
                    "Pause local learning".into()
                } else {
                    "Enable local learning".into()
                },
            );
        }
    }

    fn open_agent_learning_feedback(&mut self, id: u64) {
        use forge_ui::{ContextAction, ContextMenu, ContextMenuItem, ContextTarget};
        let root = terminal_sessions::TerminalSessions::root_key(self.files.root());
        let available = self.terminals.get(id).is_some_and(|term| {
            term.workspace_origin() == Some(root.as_path())
                && term.is_agent()
                && term.has_learning_sample()
        });
        if !available {
            self.session.status =
                "No recent learning sample; enable local learning and wait for a screen update"
                    .into();
            return;
        }
        let items = (0..5)
            .map(|index| ContextMenuItem {
                action: ContextAction::AgentLearningLabel(index),
                enabled: true,
            })
            .collect();
        let window = self.layout_state.geometry.window;
        let Some(mut menu) = ContextMenu::new(
            items,
            window.x + window.width / 3,
            window.y + window.height / 3,
            ContextTarget::AgentSession { id, group: false },
        ) else {
            return;
        };
        for index in 0..5 {
            let action = ContextAction::AgentLearningLabel(index);
            menu.labels.insert(action, action.label().into());
        }
        self.session.context_menu = Some(menu);
    }

    pub(crate) fn apply_agent_context(
        &mut self,
        id: u64,
        group: bool,
        action: forge_ui::ContextAction,
    ) {
        use forge_ui::ContextAction;
        let root = terminal_sessions::TerminalSessions::root_key(self.files.root());
        if !group {
            let is_agent = self.terminals.get(id).is_some_and(|term| {
                term.workspace_origin() == Some(root.as_path()) && term.is_agent()
            });
            if is_agent {
                match action {
                    ContextAction::AgentTraining
                    | ContextAction::TrainingRefresh
                    | ContextAction::TrainingReminders
                    | ContextAction::TrainCandidate => {
                        self.training_action(id, action);
                        return;
                    }
                    ContextAction::AgentLearningToggle => {
                        let enabled = !crate::agent_shadow::learning::enabled();
                        match crate::agent_shadow::learning::set_enabled(enabled) {
                            Ok(()) => {
                                self.session.status = if enabled {
                                    "Local learning enabled; primary Agent status is unchanged"
                                        .into()
                                } else {
                                    "Local learning paused".into()
                                };
                            }
                            Err(error) => {
                                self.session.status =
                                    format!("Could not change local learning: {error}");
                            }
                        }
                        return;
                    }
                    ContextAction::AgentLearningFeedback => {
                        self.open_agent_learning_feedback(id);
                        return;
                    }
                    ContextAction::AgentLearningLabel(index) => {
                        let Some(label) = crate::agent_shadow::learning::Label::from_index(index)
                        else {
                            return;
                        };
                        let saved = self
                            .terminals
                            .get(id)
                            .is_some_and(|term| term.record_learning_feedback(label));
                        self.session.status = if saved {
                            format!(
                                "Saved learning correction: {}",
                                ContextAction::AgentLearningLabel(index).label()
                            )
                        } else {
                            "Could not save correction; no recent sample or sidecar queue unavailable".into()
                        };
                        return;
                    }
                    _ => {}
                }
            }
        }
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
        if let Some(id) = self.terminals.group_id(&root, name) {
            if let Err(error) = crate::group_context::ensure_file(&root, id) {
                self.session.status = format!("Group context: {error:#}");
            }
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
        let Some((name, context_id)) = self.terminals.group(&root, id).map(|g| (g.name.clone(), g.context_id())) else {
            return;
        };
        match action {
            ContextAction::NewAgentInGroup => self.open_group_agent_profiles(id),
            ContextAction::BindGroupContext => self.prompt(
                tools::PromptAction::BindGroupContext { root, id },
                "Use shared context for new Agents",
                String::new(),
                "Enter another group's exact name, or leave empty for this group's own context. Existing sessions keep their binding.",
            ),
            ContextAction::EditGroupContext => match crate::group_context::ensure_file(&root, context_id) {
                Ok(path) => self.open_text_editor(path, 1),
                Err(error) => self.session.status = format!("Group context: {error:#}"),
            },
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
            ContextAction::PruneExitedSessions => {
                let mut closed = 0;
                for member in self.terminals.prunable_members(&root, id) {
                    self.close_terminal_tab_now(member);
                    if self.terminals.get(member).is_some() {
                        self.session.status = format!("Pruned {closed} · {}", self.session.status);
                        return;
                    }
                    closed += 1;
                }
                self.session.status = format!("Pruned {closed} exited sessions from {name}");
            }
            ContextAction::CloseSessionGroup => self.confirm_close_agent_group(root, id),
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

    fn confirm_close_agent_group(&mut self, root: PathBuf, id: u64) {
        match self.plan_group_close(&root, id) {
            Ok(plan) => {
                let count = plan.members.len() + plan.detached.len();
                let detail = if count == 0 {
                    format!("Remove group {} and its saved entries?", plan.name)
                } else {
                    format!(
                        "Close group {} and all {} sessions, including detached sessions? Running agents and commands will stop.",
                        plan.name, count
                    )
                };
                self.cancel_pointer_capture();
                self.confirm(
                    tools::Operation::CloseSessionGroup(Box::new(plan)),
                    detail,
                    None,
                );
            }
            Err(error) => self.session.status = format!("Cannot close group: {error}"),
        }
    }

    fn plan_group_close(&self, root: &Path, id: u64) -> anyhow::Result<GroupClosePlan> {
        anyhow::ensure!(
            root == terminal_sessions::TerminalSessions::root_key(self.files.root()),
            "workspace changed"
        );
        let name = self
            .terminals
            .group(root, id)
            .ok_or_else(|| anyhow::anyhow!("group no longer exists"))?
            .name
            .clone();
        let mut members = self.terminals.group_members(root, id);
        // Stop the coordinator before workers so it cannot enqueue more work.
        members.sort_unstable_by_key(|id| {
            (
                !self
                    .terminals
                    .get(*id)
                    .is_some_and(|term| term.is_controller),
                *id,
            )
        });
        let saved_tabs = self.terminals.saved_tabs(root);
        let mut saved: Vec<_> = saved_tabs
            .iter()
            .filter(|tab| tab.sidebar_group.as_deref() == Some(name.as_str()))
            .map(|tab| (tab.runtime_id.clone(), tab.sidebar_rank))
            .collect();
        saved.sort_unstable();
        #[cfg(unix)]
        let detached = {
            let attached: std::collections::BTreeSet<_> = self
                .terminals
                .ordered_ids(root)
                .into_iter()
                .filter_map(|id| self.terminals.get(id)?.persistent_id())
                .collect();
            let saved_groups: std::collections::BTreeMap<_, _> = saved_tabs
                .iter()
                .filter_map(|tab| Some((tab.runtime_id.as_deref()?, tab.sidebar_group.as_deref())))
                .collect();
            let mut matching: Vec<_> = embedded_terminal::EmbeddedTerminal::persistent_sessions()?
                .into_iter()
                .filter(|info| {
                    info.workspace.as_deref() == Some(root)
                        && !attached.contains(info.id.as_str())
                        && match saved_groups.get(info.id.as_str()) {
                            Some(group) => *group == Some(name.as_str()),
                            None => {
                                info.coordination
                                    .as_ref()
                                    .and_then(|c| self.terminals.coordination_group(root, c))
                                    .as_deref()
                                    == Some(name.as_str())
                            }
                        }
                })
                .collect();
            matching.sort_unstable_by(|a, b| {
                let is_controller = |info: &forge_runtime::SessionInfo| {
                    matches!(
                        info.coordination,
                        Some(forge_runtime::Coordination::Controller { .. })
                    )
                };
                (!is_controller(a), &a.id).cmp(&(!is_controller(b), &b.id))
            });
            matching.into_iter().map(|info| info.id).collect()
        };
        #[cfg(not(unix))]
        let detached = Vec::new();
        Ok(GroupClosePlan {
            root: root.to_path_buf(),
            id,
            name,
            members,
            saved,
            detached,
        })
    }

    pub(crate) fn apply_confirmed_group_close(&mut self, plan: GroupClosePlan) {
        match self.plan_group_close(&plan.root, plan.id) {
            Ok(current) if current == plan => (),
            Ok(_) => {
                self.session.status =
                    "Cannot close group: membership changed; confirm again".into();
                return;
            }
            Err(error) => {
                self.session.status = format!("Cannot close group: {error}");
                return;
            }
        }
        let mut closed = 0;
        for id in plan.members {
            self.close_terminal_tab_now(id);
            if self.terminals.get(id).is_some() {
                let reason = std::mem::take(&mut self.session.status);
                self.session.status = format!("Cannot close group: stopped {closed}; {reason}");
                return;
            }
            closed += 1;
        }
        #[cfg(unix)]
        for id in &plan.detached {
            if let Err(error) = embedded_terminal::EmbeddedTerminal::terminate_retained(id) {
                self.session.status = format!(
                    "Cannot close group: stopped {closed}; retained session not closed: {error}"
                );
                return;
            }
            self.terminals.note_runtime_closed(id);
            self.terminals
                .remove_group_saved(&plan.root, &plan.name, Some(id));
            self.save_workspace_state();
            closed += 1;
        }
        match self.plan_group_close(&plan.root, plan.id) {
            Ok(remaining) if remaining.members.is_empty() && remaining.detached.is_empty() => (),
            Ok(_) => {
                self.session.status = format!(
                    "Cannot close group: stopped {closed}; new members remain, confirm again"
                );
                return;
            }
            Err(error) => {
                self.session.status = format!("Cannot close group: stopped {closed}; {error}");
                return;
            }
        }
        self.terminals
            .remove_group_saved(&plan.root, &plan.name, None);
        self.terminals.dissolve_group(&plan.root, &plan.name);
        self.desktop.agent_reveal_selection = true;
        self.save_workspace_state();
        self.session.status = format!("Closed group {} · {closed} sessions", plan.name);
    }

    pub(crate) fn bind_group_context(&mut self, root: &Path, id: u64, value: &str) -> bool {
        if root != terminal_sessions::TerminalSessions::root_key(self.files.root()) || self.terminals.group(root,id).is_none() {
            return false;
        }
        let context_id = if value.trim().is_empty() { id } else {
            let Some(other) = self.terminals.group_id(root,value.trim()).and_then(|other| self.terminals.group(root,other)) else {
                return false;
            };
            other.context_id()
        };
        if let Err(error) = crate::group_context::ensure_file(root,context_id) {
            self.session.status = format!("Shared context: {error:#}");
            return false;
        }
        if !self.terminals.set_group_context(root,id,context_id) { return false; }
        self.save_workspace_state();
        self.session.status = format!("Shared context {context_id} selected for new Agents");
        true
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
