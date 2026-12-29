//! Keyboard, mouse, scrollbar and directory-navigation interactions.
//! Business state is still owned by App; moving these methods changes no behavior.
use super::*;
use crate::embedded_terminal::MouseRouting;
use crate::mouse_hit::{
    terminal_at, HeaderHit, HitGeometry, ListHitGeometry, PaneHit, RowHit, TerminalHit,
};
use crate::splitter::{Axis as SplitterAxis, Gesture as SplitterGesture};

fn orchestrator_profile_supported(
    profile: &embedded_terminal::shell::ShellProfile,
    config: &forge_config::TerminalConfig,
) -> bool {
    #[cfg(unix)]
    {
        crate::orchestrator_launch::Controller::detect(profile, config).is_some()
    }
    #[cfg(not(unix))]
    {
        let _ = (profile, config);
        false
    }
}

/// A UI action snapshot, not a new task or session. Re-run the existing
/// continuation only if its original Group and saved/live descriptor survive.
#[derive(Clone, Debug, PartialEq, Eq)]
enum GroupLaunchAction {
    Fresh {
        group: u64,
        name: String,
        index: usize,
    },
    Saved {
        index: usize,
        expected: Box<embedded_terminal::RestorableTab>,
    },
    Offline {
        hit: u64,
        expected: Box<embedded_terminal::RestorableTab>,
    },
    Relaunch {
        id: u64,
        restart: bool,
        expected: Box<embedded_terminal::RestorableTab>,
    },
}

#[derive(Clone, PartialEq, Eq)]
struct GroupLaunchKey {
    root: PathBuf,
    context: u64,
    profile: embedded_terminal::shell::ShellProfile,
    action: GroupLaunchAction,
}

pub(super) struct PendingGroupLaunch {
    key: GroupLaunchKey,
    result: std::sync::Arc<
        std::sync::Mutex<Option<anyhow::Result<embedded_terminal::shell::ShellProfile>>>,
    >,
}

pub(super) struct ReadyGroupLaunch {
    key: GroupLaunchKey,
    configured: embedded_terminal::shell::ShellProfile,
}

fn native_group_codex(profile: &embedded_terminal::shell::ShellProfile) -> bool {
    cfg!(unix)
        && profile.is_agent
        && embedded_terminal::shell::agent_name(&profile.command) == Some("Codex")
}

impl App {
    fn activity_action(&mut self, action: ActivityAction) {
        match action {
            ActivityAction::Files => {
                if !self.in_git_sidebar() && self.layout_state.sidebar_visible() {
                    self.set_sidebar_visible(false);
                } else {
                    if self.in_git_sidebar() {
                        self.leave_git_sidebar();
                    }
                    self.set_sidebar_visible(true);
                }
            }
            ActivityAction::Git => {
                if self.in_git_sidebar() && self.layout_state.sidebar_visible() {
                    self.set_sidebar_visible(false);
                } else {
                    if !self.in_git_sidebar() {
                        self.enter_git_sidebar();
                    }
                    self.set_sidebar_visible(true);
                }
            }
            ActivityAction::Search => self.open_tools(tools::PanelKind::Content),
            ActivityAction::Terminal => self.toggle_terminal_panel(),
            ActivityAction::Settings => self.open_tools(tools::PanelKind::Settings),
            ActivityAction::HistoryFileView => self.run_command(tools::Command::HistoryFileView),
            ActivityAction::Collapse => self.set_sidebar_visible(false),
        }
    }

    fn toggle_terminal_panel(&mut self) {
        if self.agent_desktop()
            && (self.active_group_chat().is_some()
                || self
                    .terminals
                    .active
                    .as_ref()
                    .is_some_and(|t| t.is_visible()))
        {
            self.switch_desktop(desktop::Desktop::Files);
            return;
        }
        self.enter_agent_desktop(true);
    }

    // Explicit entry into the Agent desktop; explicit new shell/profile actions
    // use switch_desktop directly to avoid launching an extra restored shell.
    pub(super) fn enter_agent_desktop(&mut self, create_if_empty: bool) {
        if self.navigation_modal_open() || self.navigation_busy() {
            return;
        }
        if !self.agent_desktop() {
            self.switch_desktop(desktop::Desktop::Agent);
        }
        if !self.agent_desktop() {
            return;
        }
        #[cfg(unix)]
        if self.config.terminal_restore == forge_config::TerminalRestoreMode::Auto {
            self.reattach_live_runtime_tabs();
        } else {
            // Discovery is independent of the policy for new launches.
            self.discover_live_runtime_tabs();
        }
        #[cfg(unix)]
        self.sync_created_runtime_tabs();
        if !self.agent_session_ids().is_empty() {
            self.select_agent_session();
        } else if !self.terminals.saved_tabs(self.files.root()).is_empty() {
            // A live session held by another frontend is not an invitation to
            // launch a replacement program, regardless of old shell restore mode.
            if self
                .terminals
                .saved_tabs(self.files.root())
                .iter()
                .any(|t| t.runtime_id.is_some())
            {
                // Retained sessions are visible in the Agent sidebar.
                // Do not reopen an intrusive modal each time the desktop is entered.
                self.desktop.saved_collapsed = false;
                let window = self.layout_state.geometry.window;
                if window.width < 80 || window.height < 20 {
                    // Narrow terminals do not have a sidebar.
                    self.open_saved_terminals_menu();
                }
                return;
            }
            match self.config.terminal_restore {
                forge_config::TerminalRestoreMode::Auto => self.restore_saved_shells(),
                forge_config::TerminalRestoreMode::Ask => self.open_saved_terminals_menu(),
                forge_config::TerminalRestoreMode::Manual if create_if_empty => {
                    self.open_terminal_tab()
                }
                forge_config::TerminalRestoreMode::Manual => {}
            }
        } else if create_if_empty {
            self.open_terminal_tab();
        }
    }

    pub(super) fn open_terminal_tab(&mut self) {
        self.open_default_terminal(None);
    }

    /// An explicit file action chooses only the new PTY's initial directory.
    /// It does not change the workspace root, selected file or preview.
    pub(super) fn open_terminal_here(&mut self, path: &Path) {
        let directory = if path.is_dir() {
            path
        } else if path.is_file() {
            let Some(parent) = path.parent() else { return };
            parent
        } else {
            self.session.status = "Terminal location no longer exists".into();
            return;
        };
        self.open_default_terminal(Some(directory));
    }

    fn open_default_terminal(&mut self, directory: Option<&Path>) {
        if !self.agent_desktop() {
            self.switch_desktop(desktop::Desktop::Agent);
            if !self.agent_desktop() {
                return;
            }
        }
        let local;
        let profiles = if let Some(profiles) = &self.shell_profiles {
            profiles
        } else {
            local = embedded_terminal::shell::local_profiles(&self.config.terminal);
            &local
        };
        match embedded_terminal::shell::resolve_default(&self.config.terminal, profiles) {
            Ok(mut profile) => {
                if let (Some(profile), Some(directory)) = (&mut profile, directory) {
                    // An explicit launch location wins over a profile's default cwd.
                    profile.cwd = Some(directory.to_path_buf());
                }
                self.open_terminal_at(profile.as_ref(), directory);
            }
            Err(error) => {
                self.session.status = error.to_string();
                if directory.is_none() {
                    self.open_shell_profiles(false);
                }
            }
        }
    }

    pub(super) fn open_shell_profiles(&mut self, set_default: bool) {
        self.open_profiles(set_default, false);
    }

    pub(super) fn open_agent_profiles(&mut self) {
        self.open_profiles(false, true);
    }

    pub(super) fn open_orchestrator_profiles(&mut self) {
        self.open_profiles(false, true);
        let root = terminal_sessions::TerminalSessions::root_key(self.files.root());
        let anchor = self.agent_hits.iter().find_map(|(area, action)| {
            (*action == desktop::AgentAction::NewOrchestrator).then_some((area.x, area.bottom()))
        });
        if let Some(menu) = &mut self.session.context_menu {
            menu.target = ContextTarget::OrchestratorProfiles { root };
            if let Some((x, y)) = anchor {
                menu.anchor_x = x;
                menu.anchor_y = y;
            }
        }
        self.filter_orchestrator_profiles();
    }

    fn filter_orchestrator_profiles(&mut self) {
        if let Some(menu) = &mut self.session.context_menu {
            let profiles = self.shell_profiles.as_ref();
            for item in &mut menu.items {
                if let ContextAction::ShellProfile(index) = item.action {
                    item.enabled = profiles
                        .and_then(|p| p.get(index))
                        .is_some_and(|p| orchestrator_profile_supported(p, &self.config.terminal));
                    if let Some(profile) = profiles.and_then(|p| p.get(index)) {
                        menu.labels.insert(
                            item.action,
                            if item.enabled {
                                format!("Orchestrator · {}", profile.name)
                            } else {
                                format!("{} · not supported yet", profile.name)
                            },
                        );
                    }
                }
            }
        }
    }

    pub(super) fn choose_orchestrator_profile(&mut self, root: PathBuf, index: usize) {
        if root != terminal_sessions::TerminalSessions::root_key(self.files.root()) {
            return;
        }
        let Some(mut profile) = self
            .shell_profiles
            .as_ref()
            .and_then(|p| p.get(index))
            .filter(|p| orchestrator_profile_supported(p, &self.config.terminal))
            .cloned()
        else {
            return;
        };
        if !embedded_terminal::EmbeddedTerminal::persistent_enabled(
            self.config.terminal_persistence,
            true,
        ) {
            self.session.status =
                "Orchestrator requires persistent Agent sessions (Settings)".into();
            return;
        }
        let name = (1..=self.config.max_live_sessions.max(64))
            .map(|n| {
                if n == 1 {
                    "Orchestrator".to_owned()
                } else {
                    format!("Orchestrator {n}")
                }
            })
            .find(|name| self.terminals.group_id(&root, name).is_none());
        let Some(name) = name else {
            return;
        };
        #[cfg(unix)]
        if let Err(error) =
            crate::orchestrator_launch::Controller::detect(&profile, &self.config.terminal)
                .expect("validated controller profile")
                .configure(&mut profile, &root)
                .and_then(|_| {
                    crate::session_ops::apply_model(
                        &mut profile,
                        &self.config.terminal.leader_models,
                        None,
                    )
                })
        {
            self.session.status = format!("Cannot configure Orchestrator: {error:#}");
            return;
        }
        // Runtime identity is independent from model context and privileges.
        profile
            .env
            .insert("FORGE_ROLE".into(), "orchestrator".into());
        profile.env.insert("FORGE_GROUP_NAME".into(), name.clone());
        if self.open_terminal_at(Some(&profile), None) {
            if let Some(id) = self.terminals.active.as_ref().map(|t| t.id) {
                self.rename_agent_session(id, &name);
                self.set_session_group(id, &name);
                self.session.status = match self
                    .config
                    .terminal
                    .profiles
                    .get(&profile.id)
                    .and_then(|p| p.leader_args.as_deref())
                {
                    Some([]) => format!(
                        "Created {name} · Ask the Agent to run forge skill show orchestrator"
                    ),
                    Some(_) => format!("Created {name} · supplied role via launch arguments"),
                    None => match profile.id.as_str() {
                        "agent:codex" | "agent:agy" => {
                            format!("Created {name} · role configured; no prompt sent")
                        }
                        _ => format!("Created {name}"),
                    },
                };
            }
        }
    }

    pub(super) fn open_group_agent_profiles(&mut self, id: u64) {
        let root = terminal_sessions::TerminalSessions::root_key(self.files.root());
        if self.terminals.group(&root, id).is_none() {
            return;
        }
        self.open_profiles(false, true);
        let anchor = self.agent_hits.iter().find_map(|(area, action)| {
            (*action == desktop::AgentAction::Group(id)).then_some((area.x, area.bottom()))
        });
        if let Some(menu) = &mut self.session.context_menu {
            if let Some((x, y)) = anchor {
                menu.anchor_x = x;
                menu.anchor_y = y;
            }
            menu.target = ContextTarget::GroupAgentProfiles { root, id };
        }
    }

    pub(super) fn choose_group_agent_profile(&mut self, root: PathBuf, id: u64, index: usize) {
        if !self.refresh_shared_groups() {
            return;
        }
        if root != terminal_sessions::TerminalSessions::root_key(self.files.root()) {
            return;
        }
        let Some((name, context_id)) = self
            .terminals
            .group(&root, id)
            .map(|g| (g.name.clone(), g.context_id()))
        else {
            return;
        };
        let Some(mut profile) = self
            .shell_profiles
            .as_ref()
            .and_then(|p| p.get(index))
            .filter(|p| p.is_agent)
            .cloned()
        else {
            return;
        };
        if self.defer_group_codex(
            &root,
            context_id,
            &profile,
            GroupLaunchAction::Fresh {
                group: id,
                name: name.clone(),
                index,
            },
        ) {
            return;
        }
        let (context_binding, native_rules) =
            match self.prepare_group_context_profile(&root, context_id, &mut profile) {
                Ok(link) => link,
                Err(error) => {
                    self.session.status = format!("Group context: {error:#}");
                    return;
                }
            };
        if self.open_terminal_with_options(Some(&profile), None, None, Some(&name), None) {
            if let Some(term) = self.terminals.active.as_mut() {
                if native_rules {
                    if let Err(error) =
                        Self::record_native_group_rules(&root, context_id, term.persistent_id())
                    {
                        self.session.status = format!("Agent launched but not joined: cannot record native Group rules: {error:#}");
                        return;
                    }
                }
                term.context_binding = context_binding;
                // The Group placement was selected by immutable ID above;
                // the shared transaction rejects a concurrent deletion or
                // replacement. Do not re-resolve the name to a new Group.
                let term_id = term.id;
                if !self.terminals.set_group(&root, term_id, Some(name.clone()))
                    || !self.save_workspace_state()
                {
                    self.session.status =
                        "Agent launched; Group changed before binding, refresh and retry".into();
                }
            }
        } else {
            self.session.status =
                format!("Cannot launch {}: {}", profile.name, self.session.status);
        }
    }

    /// Off-thread native Codex preflight. Other native providers keep their
    /// existing behavior; a failed Codex probe never falls back to typing
    /// Group rules into a freshly launched composer.
    fn defer_group_codex(
        &mut self,
        root: &Path,
        context: u64,
        profile: &embedded_terminal::shell::ShellProfile,
        action: GroupLaunchAction,
    ) -> bool {
        let key = GroupLaunchKey {
            root: root.to_path_buf(),
            context,
            profile: profile.clone(),
            action,
        };
        if let Some(ready) = &self.group_launch_ready {
            if ready.key == key {
                return false;
            }
            self.session.status =
                "Group launch changed while checking Codex; retry Add Agent".into();
            return true;
        }
        if !native_group_codex(profile) {
            return false;
        }
        if self.group_launch_pending.is_some() {
            self.session.status = "Already checking Codex Group launch; please wait".into();
            return true;
        }
        let path = match crate::group_context::ensure_file(root, context) {
            Ok(path) => path,
            Err(error) => {
                self.session.status = format!("Cannot prepare Group context: {error:#}");
                return true;
            }
        };
        let result = std::sync::Arc::new(std::sync::Mutex::new(None));
        let worker_result = result.clone();
        let worker_key = key.clone();
        let notify = self.terminal_notify.clone();
        let spawned = std::thread::Builder::new()
            .name("forge-group-launch".into())
            .spawn(move || {
                let mut configured = worker_key.profile;
                let outcome = (|| {
                    crate::group_context_launch::configure(
                        &mut configured,
                        &worker_key.root,
                        worker_key.context,
                        &path,
                    )?;
                    Ok(configured)
                })();
                if let Ok(mut slot) = worker_result.lock() {
                    *slot = Some(outcome);
                }
                notify.notify_one();
            });
        if let Err(error) = spawned {
            self.session.status =
                format!("Cannot check Codex configuration: {error}; no Agent launched. Retry.");
            return true;
        }
        self.group_launch_pending = Some(PendingGroupLaunch { key, result });
        self.session.status =
            "Checking Codex Group configuration (no Agent or model turn launched)…".into();
        true
    }

    pub(super) fn group_launch_is_ready(&self) -> bool {
        self.group_launch_pending
            .as_ref()
            .is_some_and(|p| p.result.lock().is_ok_and(|slot| slot.is_some()))
    }

    pub(super) fn poll_group_launch(&mut self) {
        let result = self
            .group_launch_pending
            .as_ref()
            .and_then(|p| p.result.lock().ok()?.take());
        let Some(result) = result else {
            return;
        };
        let Some(pending) = self.group_launch_pending.take() else {
            return;
        };
        let key = pending.key;
        let configured = match result {
            Ok(profile) => profile,
            Err(error) => {
                let detail = format!("No Group Agent launched: {error:#}. Retry after resolving the issue, or open a regular Agent separately.");
                self.session.status = detail.clone();
                self.notify(forge_ui::ToastLevel::Warning, "Codex Group launch", detail);
                return;
            }
        };
        if self.session.should_quit
            || key.root != terminal_sessions::TerminalSessions::root_key(self.files.root())
        {
            self.session.status = "Group launch canceled: workspace changed or closing".into();
            return;
        }
        if self.modal_open() {
            self.session.status = "Group launch canceled: another dialog is open; retry".into();
            return;
        }
        let unchanged = match &key.action {
            GroupLaunchAction::Fresh { group, name, .. } => self
                .terminals
                .group(&key.root, *group)
                .is_some_and(|g| g.name == *name && g.context_id() == key.context),
            GroupLaunchAction::Saved { index, expected } => {
                self.terminals.saved_tabs(&key.root).get(*index) == Some(expected.as_ref())
            }
            GroupLaunchAction::Offline { hit, expected } => self
                .terminals
                .saved_tabs(&key.root)
                .iter()
                .any(|tab| tab.offline_hit() == Some(*hit) && tab == expected.as_ref()),
            GroupLaunchAction::Relaunch { id, expected, .. } => {
                self.terminals.get(*id).is_some_and(|tab| {
                    tab.workspace_origin() == Some(key.root.as_path())
                        && tab.recovery_descriptor(false) == **expected
                })
            }
        };
        if !unchanged {
            self.session.status =
                "Group launch canceled: original Group or session changed; retry".into();
            return;
        }
        let root = key.root.clone();
        let action = key.action.clone();
        self.group_launch_ready = Some(ReadyGroupLaunch { key, configured });
        match action {
            GroupLaunchAction::Fresh { group, index, .. } => {
                self.choose_group_agent_profile(root, group, index)
            }
            GroupLaunchAction::Saved { index, .. } => {
                self.apply_saved_terminal_action(root, ContextAction::RestoreTerminal(index))
            }
            GroupLaunchAction::Offline { hit, .. } => self.restart_offline_group_agent(hit),
            GroupLaunchAction::Relaunch { id, restart, .. } => {
                self.relaunch_agent_session(id, restart)
            }
        }
        // One shot even when the existing continuation rejected a name,
        // capacity or identity. Do not reuse a configuration check on retry.
        self.group_launch_ready = None;
    }

    fn defer_restored_group_codex(
        &mut self,
        root: &Path,
        tab: &embedded_terminal::RestorableTab,
        action: GroupLaunchAction,
    ) -> bool {
        let Some(context) = tab.context_binding.id() else {
            return false;
        };
        if tab.runtime_id.is_some() {
            return false;
        }
        match self.resolve_terminal_descriptor_profile(tab) {
            Ok(Some(profile)) => self.defer_group_codex(root, context, &profile, action),
            Ok(None) => false,
            Err(error) => {
                self.session.status = format!("Cannot resolve Group Agent: {error:#}");
                true
            }
        }
    }

    /// Prepare a fresh grouped launch without modifying the saved profile.
    fn prepare_group_context_profile(
        &mut self,
        root: &Path,
        id: u64,
        profile: &mut embedded_terminal::shell::ShellProfile,
    ) -> anyhow::Result<(crate::group_context::Binding, bool)> {
        use crate::group_context::Binding;
        if !profile.is_agent {
            return Ok((Binding::Unbound, false));
        }
        let path = crate::group_context::ensure_file(root, id)?;
        let native_rules = if native_group_codex(profile) {
            let ready = self
                .group_launch_ready
                .take()
                .filter(|ready| {
                    ready.key.root == root
                        && ready.key.context == id
                        && ready.key.profile == *profile
                })
                .ok_or_else(|| {
                    anyhow::anyhow!("Codex Group configuration not verified; retry explicit launch")
                })?;
            *profile = ready.configured;
            true
        } else {
            match crate::group_context_launch::configure(profile, root, id, &path) {
                Ok(()) => true,
                Err(error) => {
                    self.notify(
                        forge_ui::ToastLevel::Warning,
                        "Shared context not auto-injected",
                        error.to_string(),
                    );
                    false
                }
            }
        };
        // The binding is independent of provider-native discovery.
        if let Some(path) = path.to_str() {
            profile.env.insert("FORGE_CONTEXT_FILE".into(), path.into());
        }
        Ok((Binding::Bound(id), native_rules))
    }

    // Called before the new binding is saved. A native carrier already supplies
    // the rules, so the runtime must not inject a second startup turn.
    fn record_native_group_rules(
        root: &Path,
        group: u64,
        runtime: Option<&str>,
    ) -> anyhow::Result<()> {
        // A local, nonpersistent terminal does not participate in the runtime
        // wake pump. A persistent launch must durably record its native rules
        // before its binding is published.
        let Some(id) = runtime else {
            return Ok(());
        };
        let space = crate::group_space::Space::open(root, group)?;
        let mut state = space.load_wake(id)?;
        state.rules_version = crate::group_context::GROUP_RULES_VERSION;
        space.store_wake(id, &state)?;
        Ok(())
    }

    fn open_profiles(&mut self, set_default: bool, agent_only: bool) {
        if !set_default && !self.agent_desktop() {
            self.switch_desktop(desktop::Desktop::Agent);
            if !self.agent_desktop() {
                return;
            }
        }
        use std::sync::{Arc, Mutex};
        if self.shell_profiles.is_none() && self.shell_discovery.is_none() {
            let result = Arc::new(Mutex::new(None));
            self.shell_discovery = Some(result.clone());
            let config = self.config.terminal.clone();
            let notify = self.terminal_notify.clone();
            std::thread::spawn(move || {
                let profiles = embedded_terminal::shell::discover(&config);
                if let Ok(mut slot) = result.lock() {
                    *slot = Some(profiles);
                }
                notify.notify_one();
            });
        }
        self.render_shell_profiles_menu(set_default, agent_only, None);
    }

    fn render_shell_profiles_menu(
        &mut self,
        set_default: bool,
        agent_only: bool,
        previous_anchor: Option<(u16, u16)>,
    ) {
        use forge_ui::ContextMenuItem;
        let mut items = Vec::new();
        let mut labels = std::collections::HashMap::new();
        if let Some(profiles) = &self.shell_profiles {
            let default =
                embedded_terminal::shell::resolve_default(&self.config.terminal, profiles)
                    .ok()
                    .flatten()
                    .map(|p| p.id);
            for (i, profile) in profiles.iter().enumerate() {
                if agent_only && !profile.is_agent {
                    continue;
                }
                let action = ContextAction::ShellProfile(i);
                items.push(ContextMenuItem {
                    action,
                    enabled: true,
                });
                labels.insert(
                    action,
                    format!(
                        "{}{}",
                        if profile.is_agent {
                            format!("Agent · {}", profile.name)
                        } else {
                            profile.name.clone()
                        },
                        if default.as_ref() == Some(&profile.id) {
                            " ✓"
                        } else {
                            ""
                        }
                    ),
                );
            }
        } else {
            items.push(ContextMenuItem {
                action: ContextAction::ShellLoading,
                enabled: false,
            });
            if agent_only {
                labels.insert(ContextAction::ShellLoading, "Discovering agents…".into());
            }
        }
        if agent_only && self.shell_profiles.is_some() && items.is_empty() {
            items.push(ContextMenuItem {
                action: ContextAction::ShellLoading,
                enabled: false,
            });
            labels.insert(
                ContextAction::ShellLoading,
                "No agent profiles found".into(),
            );
        }
        if !set_default && !agent_only {
            if !self.terminals.saved_tabs(self.files.root()).is_empty() {
                items.push(ContextMenuItem {
                    action: ContextAction::ShowSavedTerminals,
                    enabled: true,
                });
            }
            items.push(ContextMenuItem {
                action: ContextAction::ShellDefaultMenu,
                enabled: true,
            });
            items.push(ContextMenuItem {
                action: ContextAction::AgentDefaultMenu,
                enabled: true,
            });
        }
        if agent_only {
            items.push(ContextMenuItem {
                action: ContextAction::AddAgent,
                enabled: true,
            });
        }
        items.push(ContextMenuItem {
            action: ContextAction::ShellConfigure,
            enabled: true,
        });
        let bar = self.terminal_tab_bar;
        let x = self
            .terminal_tab_hits
            .iter()
            .find_map(|(area, action)| (*action == TerminalTabAction::Profiles).then_some(area.x))
            .unwrap_or_else(|| bar.right().saturating_sub(25));
        let y = bar.bottom();
        // The launch surface owns its own anchor, including when discovery
        // completes asynchronously. The terminal dropdown stays independent.
        let (x, y) = if agent_only {
            self.agent_hits
                .iter()
                .find_map(|(area, action)| {
                    (*action == desktop::AgentAction::NewAgent).then_some((area.x, area.bottom()))
                })
                .or(previous_anchor)
                .unwrap_or_else(|| {
                    let window = self.layout_state.geometry.window;
                    (window.x.saturating_add(1), window.y.saturating_add(3))
                })
        } else {
            previous_anchor.unwrap_or((x, y))
        };
        let target = if agent_only {
            ContextTarget::AgentProfiles
        } else {
            ContextTarget::TerminalProfiles { set_default }
        };
        self.session.context_menu = ContextMenu::new(items, x, y, target);
        if let Some(menu) = &mut self.session.context_menu {
            menu.labels = labels;
        }
    }

    pub(super) fn poll_shell_discovery(&mut self) {
        let result = self
            .shell_discovery
            .as_ref()
            .and_then(|r| r.lock().ok()?.take());
        if let Some(profiles) = result {
            self.shell_discovery = None;
            self.shell_profiles = Some(profiles);
            let pending = self.session.context_menu.as_ref().and_then(|menu| {
                let (set_default, agent_only) = match &menu.target {
                    ContextTarget::TerminalProfiles { set_default } => (*set_default, false),
                    ContextTarget::AgentProfiles
                    | ContextTarget::GroupAgentProfiles { .. }
                    | ContextTarget::OrchestratorProfiles { .. } => (false, true),
                    _ => return None,
                };
                Some((
                    set_default,
                    agent_only,
                    (menu.anchor_x, menu.anchor_y),
                    menu.target.clone(),
                ))
            });
            if let Some((set_default, agent_only, anchor, target)) = pending {
                self.render_shell_profiles_menu(set_default, agent_only, Some(anchor));
                let orchestrator = matches!(target, ContextTarget::OrchestratorProfiles { .. });
                if orchestrator || matches!(target, ContextTarget::GroupAgentProfiles { .. }) {
                    if let Some(menu) = &mut self.session.context_menu {
                        menu.target = target;
                        menu.anchor_x = anchor.0;
                        menu.anchor_y = anchor.1;
                    }
                }
                if orchestrator {
                    self.filter_orchestrator_profiles();
                }
            }
        }
    }

    pub(super) fn choose_shell_profile(&mut self, index: usize, set_default: bool) {
        let Some(profile) = self
            .shell_profiles
            .as_ref()
            .and_then(|p| p.get(index))
            .cloned()
        else {
            return;
        };
        if set_default {
            let old = self
                .config
                .terminal
                .default_profile
                .replace(profile.id.clone());
            if let Err(error) = self.config.save() {
                self.config.terminal.default_profile = old;
                self.session.status = format!("Cannot save shell profile: {error}");
                return;
            }
            self.session.status = format!("Default terminal: {}", profile.name);
        } else if !self.open_terminal_at(Some(&profile), None) {
            self.session.status =
                format!("Cannot launch {}: {}", profile.name, self.session.status);
        }
    }

    pub(super) fn open_default_agent_menu(&mut self) {
        self.open_default_agent_menu_for(None);
    }

    fn open_default_agent_menu_for(&mut self, explanation: Option<(PathBuf, String)>) {
        use forge_ui::ContextMenuItem;
        let language = self.config.ui_language;
        let profiles = embedded_terminal::shell::local_profiles(&self.config.terminal);
        let mut items = Vec::new();
        let mut labels = std::collections::HashMap::new();
        let mut profile_ids = Vec::new();
        for profile in profiles.iter().filter(|p| p.is_agent) {
            let action = ContextAction::ShellProfile(profile_ids.len());
            profile_ids.push(profile.id.clone());
            let supported =
                embedded_terminal::shell::prompt_template(&self.config.terminal, profile).is_some();
            items.push(ContextMenuItem {
                action,
                enabled: supported,
            });
            let selected = self.config.terminal.default_agent_profile.as_ref() == Some(&profile.id);
            labels.insert(
                action,
                format!(
                    "{}{}{}",
                    if explanation.is_some() && supported {
                        format!(
                            "{} · {}",
                            profile.name,
                            language.pick(
                                "Set & explain",
                                "设为默认并解释",
                                "既定に設定して解説",
                                "Choisir et expliquer"
                            )
                        )
                    } else {
                        profile.name.clone()
                    },
                    if selected { " ✓" } else { "" },
                    if supported {
                        ""
                    } else {
                        " (configure prompt_args)"
                    }
                ),
            );
        }
        items.push(ContextMenuItem {
            action: ContextAction::ClearDefaultAgent,
            enabled: self.config.terminal.default_agent_profile.is_some(),
        });
        labels.insert(
            ContextAction::ClearDefaultAgent,
            language
                .pick(
                    "No default agent",
                    "不设置默认 Agent",
                    "既定 Agent なし",
                    "Aucun Agent par défaut",
                )
                .into(),
        );
        let window = self.layout_state.geometry.window;
        self.session.context_menu = ContextMenu::new(
            items,
            window.x + window.width / 3,
            window.y + window.height / 3,
            ContextTarget::DefaultAgent {
                profile_ids,
                explanation,
            },
        );
        if let Some(menu) = &mut self.session.context_menu {
            menu.labels = labels;
        }
    }

    pub(super) fn choose_default_agent(&mut self, id: Option<String>) -> bool {
        if let Some(id) = &id {
            let profiles = embedded_terminal::shell::local_profiles(&self.config.terminal);
            if !profiles.iter().any(|p| {
                &p.id == id
                    && embedded_terminal::shell::prompt_template(&self.config.terminal, p).is_some()
            }) {
                self.session.status = "Agent profile unavailable or missing prompt_args".into();
                return false;
            }
        }
        let mut next = self.config.clone();
        next.terminal.default_agent_profile = id.clone();
        match next.save() {
            Ok(()) => {
                self.config = next;
                self.session.status = match id {
                    Some(id) => format!("Default agent: {id} · saved"),
                    None => "Default agent cleared".into(),
                };
                true
            }
            Err(error) => {
                self.session.status = format!("Cannot save default agent: {error}");
                false
            }
        }
    }

    pub(super) fn launch_diff_explanation(&mut self) {
        let prompt = match self.diff_explanation_prompt() {
            Ok(value) => value,
            Err(error) => {
                self.session.status = error.into();
                return;
            }
        };
        let Some(id) = self.config.terminal.default_agent_profile.as_ref() else {
            self.open_default_agent_menu_for(Some(prompt));
            self.session.status = self
                .config
                .ui_language
                .pick(
                    "Choose an Agent to explain this change",
                    "选择 Agent 解释此改动",
                    "変更を解説する Agent を選択",
                    "Choisir un Agent pour expliquer",
                )
                .into();
            return;
        };
        let profiles = embedded_terminal::shell::local_profiles(&self.config.terminal);
        let Some(profile) = profiles.iter().find(|p| &p.id == id).and_then(|p| {
            embedded_terminal::shell::with_initial_prompt(&self.config.terminal, p, &prompt.1)
        }) else {
            self.open_default_agent_menu_for(Some(prompt));
            self.session.status = self
                .config
                .ui_language
                .pick(
                    "Default Agent unavailable; choose another",
                    "默认 Agent 不可用，请重新选择",
                    "既定 Agent が利用できません",
                    "Agent par défaut indisponible",
                )
                .into();
            return;
        };
        if self.modal_open() || self.write_busy() {
            self.session.status =
                "Finish current dialog or write before explaining a change".into();
            return;
        }
        let mut profile = profile;
        profile.cwd = Some(prompt.0.clone());
        // Open first; a failed launch must leave the user in the current Diff.
        // Session installation can reconcile terminal input; preserve the
        // Files desktop's actual return focus before handing it off.
        let previous_focus = self.session.focus;
        let previous_find = self.preview_state.find.input_active;
        if self.open_terminal_at(Some(&profile), Some(&prompt.0)) {
            self.session.focus = previous_focus;
            self.preview_state.find.input_active = previous_find;
            let id = self.terminals.active.as_ref().map(|t| t.id);
            self.change_desktop(desktop::Desktop::Agent);
            if let Some(id) = id {
                self.activate_terminal_tab(id);
            }
            self.session.status = format!(
                "{} · {}",
                self.config.ui_language.pick(
                    "Explain change",
                    "解释改动",
                    "変更を解説",
                    "Expliquer"
                ),
                profile.name
            );
        }
    }

    pub(super) fn configure_shell_profiles(&mut self) {
        let Some(path) = forge_config::Config::path() else {
            self.session.status = "Configuration path is unavailable".into();
            return;
        };
        if !path.exists() {
            if let Err(error) = self.config.save() {
                self.session.status = format!("Cannot create config: {error}");
                return;
            }
        }
        self.shell_profiles = None;
        self.shell_discovery = None;
        self.open_terminal_config_editor(path);
    }

    /// Only called on an explicit Terminal open. Failure leaves the
    /// corresponding descriptor dormant; do not loop or silently substitute.
    #[cfg(unix)]
    fn discover_live_runtime_tabs(&mut self) {
        let root = terminal_sessions::TerminalSessions::root_key(self.files.root());
        match embedded_terminal::EmbeddedTerminal::persistent_sessions() {
            Ok(sessions) => {
                self.terminals.set_runtime_listing(Some(&sessions));
                self.terminals.merge_runtime_descriptors(&root, sessions);
            }
            Err(error) => {
                self.terminals.set_runtime_listing(None);
                self.session.status = format!("Cannot discover runtime: {error}");
            }
        }
    }

    #[cfg(unix)]
    pub(super) fn sync_created_runtime_tabs(&mut self) {
        match embedded_terminal::EmbeddedTerminal::persistent_sessions() {
            Ok(sessions) => self.sync_created_runtime_snapshot(sessions),
            Err(_) => self.terminals.set_runtime_listing(None),
        }
    }

    /// Attach newly created child sessions without stealing terminal focus.
    #[cfg(unix)]
    pub(super) fn sync_created_runtime_snapshot(
        &mut self,
        sessions: Vec<forge_runtime::SessionInfo>,
    ) {
        if !self.agent_desktop() {
            return;
        }
        let root = terminal_sessions::TerminalSessions::root_key(self.files.root());
        self.terminals.set_runtime_listing(Some(&sessions));
        self.terminals
            .merge_runtime_descriptors(&root, sessions.clone());
        let children: Vec<_> = sessions
            .into_iter()
            .filter(|s| {
                s.workspace.as_deref() == Some(root.as_path())
                    && !self.terminals.runtime_was_closed(&s.id)
                    && s.exit_code.is_none()
                    && !s.finishing()
                    && matches!(
                        s.coordination,
                        Some(forge_runtime::Coordination::Child { .. })
                    )
            })
            .collect();
        if children.is_empty() {
            return;
        }
        let previous = self.terminals.active.as_ref().map(|t| t.id);
        let mut attached = false;
        for info in children {
            if self.terminals.manually_detached(&root, &info.id) {
                continue;
            }
            let Some(index) = self
                .terminals
                .saved_tabs(&root)
                .iter()
                .position(|t| t.runtime_id.as_deref() == Some(info.id.as_str()))
            else {
                continue;
            };
            let group = info
                .coordination
                .as_ref()
                .and_then(|c| self.terminals.coordination_group(&root, c));
            match embedded_terminal::EmbeddedTerminal::attach_persistent(
                info,
                self.terminal_notify.clone(),
            ) {
                Ok(mut term) => {
                    let tab = self
                        .terminals
                        .take_saved(&root, index)
                        .expect("child runtime descriptor");
                    term.sidebar_rank = tab.sidebar_rank;
                    term.sidebar_group = tab.sidebar_group.or(group);
                    term.context_binding = tab.context_binding;
                    term.restore_saved_names(
                        tab.session_alias.as_deref(),
                        tab.agent_name.as_deref(),
                    );
                    self.terminals.install(term);
                    attached = true;
                }
                Err(error) => self.session.status = format!("Cannot attach created Agent: {error}"),
            }
        }
        if attached {
            if let Some(id) = previous {
                self.terminals.activate(id);
            }
            self.reconcile_terminal_focus();
            self.save_workspace_state();
        }
    }

    #[cfg(unix)]
    fn reattach_live_runtime_tabs(&mut self) {
        let root = terminal_sessions::TerminalSessions::root_key(self.files.root());
        let sessions = match embedded_terminal::EmbeddedTerminal::persistent_sessions() {
            Ok(sessions) => sessions,
            Err(error) => {
                self.terminals.set_runtime_listing(None);
                self.session.status = format!("Cannot discover runtime: {error}");
                return;
            }
        };
        self.terminals.set_runtime_listing(Some(&sessions));
        self.terminals
            .merge_runtime_descriptors(&root, sessions.clone());
        let preferred = self.terminals.preferred_rank(&root);
        let mut attached = 0;
        let mut index = 0;
        let count = self.terminals.saved_tabs(&root).len();
        for _ in 0..count {
            let Some(tab) = self.terminals.saved_tabs(&root).get(index) else {
                break;
            };
            let Some(id) = tab.runtime_id.as_ref() else {
                index += 1;
                continue;
            };
            if self.terminals.manually_detached(&root, id) {
                index += 1;
                continue;
            }
            let Some(info) = sessions.iter().find(|info| {
                &info.id == id
                    && info.workspace.as_deref() == Some(root.as_path())
                    && info.exit_code.is_none()
                    && !info.finishing()
            }) else {
                index += 1;
                continue;
            };
            match embedded_terminal::EmbeddedTerminal::attach_persistent(
                info.clone(),
                self.terminal_notify.clone(),
            ) {
                Ok(mut term) => {
                    let tab = self
                        .terminals
                        .take_saved(&root, index)
                        .expect("saved runtime descriptor");
                    term.sidebar_rank = tab.sidebar_rank;
                    term.sidebar_group = tab.sidebar_group;
                    term.context_binding = tab.context_binding;
                    term.restore_saved_names(
                        tab.session_alias.as_deref(),
                        tab.agent_name.as_deref(),
                    );
                    self.terminals.install(term);
                    attached += 1;
                }
                Err(error) => {
                    self.session.status = format!("Cannot reattach {id}: {error}");
                    index += 1;
                }
            }
        }
        if attached > 0 {
            self.terminals.activate_preferred(&root, preferred);
            self.reconcile_terminal_focus();
            self.desktop.agent_reveal_selection = true;
        }
    }
    fn restore_saved_shells(&mut self) {
        let root = self.files.root().to_path_buf();
        let count = self.terminals.saved_tabs(&root).len();
        let mut index = 0;
        let preferred = self.terminals.preferred_rank(&root);
        let mut restored = 0;
        for _ in 0..count {
            let Some(tab) = self.terminals.take_saved(&root, index) else {
                break;
            };
            match self.restore_terminal_descriptor(&tab, false) {
                Ok(()) => restored += 1,
                Err(_) => {
                    self.terminals.put_saved_back(&root, index, tab);
                    index += 1;
                }
            }
        }
        if restored > 0 {
            self.terminals.activate_preferred(&root, preferred);
            self.reconcile_terminal_focus();
        }
        if restored != count {
            self.session.status =
                format!("Restored {restored}/{count} shells; remaining tabs need attention");
            self.open_saved_terminals_menu();
        } else {
            self.session.status = format!("Restored {restored} terminal shells");
        }
    }

    pub(super) fn open_saved_terminals_menu(&mut self) {
        let root = self.files.root().to_path_buf();
        let mut items = Vec::new();
        let mut labels = std::collections::HashMap::new();
        let key = terminal_sessions::TerminalSessions::root_key(&root);
        for (index, tab) in self.terminals.saved_tabs(&root).iter().enumerate() {
            if matches!(
                self.terminals.dormant_kind(&key, tab),
                terminal_sessions::DormantKind::Stale | terminal_sessions::DormantKind::Offline
            ) {
                continue;
            }
            let action = ContextAction::RestoreTerminal(index);
            items.push(forge_ui::ContextMenuItem {
                action,
                enabled: true,
            });
            labels.insert(action, tab.menu_label());
        }
        items.push(forge_ui::ContextMenuItem {
            action: ContextAction::NewTerminalWithoutRestore,
            enabled: self.terminals.can_open(self.config.max_live_sessions),
        });
        items.push(forge_ui::ContextMenuItem {
            action: ContextAction::DiscardSavedTerminals,
            enabled: self
                .terminals
                .saved_tabs(&root)
                .iter()
                .any(|tab| tab.runtime_id.is_none()),
        });
        let bar = self.terminal_tab_bar;
        let x = if bar.width == 0 { 4 } else { bar.x };
        let y = if bar.height == 0 { 4 } else { bar.bottom() };
        self.session.context_menu =
            ContextMenu::new(items, x, y, ContextTarget::SavedTerminals { root });
        if let Some(menu) = &mut self.session.context_menu {
            menu.labels = labels;
        }
    }

    pub(super) fn apply_saved_terminal_action(&mut self, root: PathBuf, action: ContextAction) {
        if root != self.files.root() {
            self.session.status = "Workspace changed; reopen saved terminals".into();
            return;
        }
        match action {
            ContextAction::NewTerminalWithoutRestore => self.open_terminal_tab(),
            ContextAction::DiscardSavedTerminals => {
                self.terminals.clear_saved(&root);
                self.save_workspace_state();
                self.session.status =
                    "Saved launch records forgotten; runtime sessions retained".into();
            }
            ContextAction::CloseRetainedTerminal(index) => {
                if let Some(tab) = self
                    .terminals
                    .saved_tabs(&root)
                    .get(index)
                    .cloned()
                    .filter(|tab| tab.runtime_id.is_some())
                {
                    let title: String = tab
                        .session_alias
                        .as_deref()
                        .unwrap_or(&tab.label)
                        .chars()
                        .filter(|c| !c.is_control())
                        .take(70)
                        .collect();
                    self.confirm(
                        tools::Operation::CloseRetainedSession { root, expected: Box::new(tab) },
                        format!("Close {title}? A running process and its terminal jobs will be stopped."),
                        None,
                    );
                }
            }
            ContextAction::ForgetSavedTerminal(index) => {
                if let Some(tab) = self.terminals.saved_tabs(&root).get(index).cloned() {
                    let title = tab.label.clone();
                    self.confirm(tools::Operation::ForgetSavedSession{root,index,expected:Box::new(tab)},format!("Forget {title}? This removes a saved launch record only. Retained Runtime sessions must be opened and closed explicitly."),None);
                }
            }
            ContextAction::RestoreTerminal(index) => {
                if let Some(tab) = self.terminals.saved_tabs(&root).get(index).cloned() {
                    if self.defer_restored_group_codex(
                        &root,
                        &tab,
                        GroupLaunchAction::Saved {
                            index,
                            expected: Box::new(tab.clone()),
                        },
                    ) {
                        return;
                    }
                }
                let Some(tab) = self.terminals.take_saved(&root, index) else {
                    return;
                };
                match self.restore_terminal_descriptor(&tab, true) {
                    Ok(()) => {
                        if let Some(id) = tab.runtime_id.as_deref() {
                            self.terminals.mark_reattached(&root, id);
                        }
                        self.desktop.agent_reveal_selection = true;
                        self.save_workspace_state();
                    }
                    Err(error) => {
                        self.terminals.put_saved_back(&root, index, tab);
                        self.desktop.saved_collapsed = false;
                        self.session.status = format!("Cannot restore terminal: {error}");
                    }
                }
            }
            _ => {}
        }
    }

    pub(super) fn forget_saved_terminal(
        &mut self,
        root: PathBuf,
        index: usize,
        expected: &embedded_terminal::RestorableTab,
    ) {
        if root != self.files.root()
            || self.terminals.saved_tabs(&root).get(index) != Some(expected)
        {
            self.session.status = "Cannot forget saved record: workspace or record changed".into();
            return;
        }
        if let Some(id) = expected.runtime_id.as_deref() {
            #[cfg(unix)]
            match embedded_terminal::EmbeddedTerminal::persistent_sessions() {
                Ok(sessions) if sessions.iter().any(|session| session.id == id) => {
                    self.session.status="Cannot forget saved record: retained Runtime session still exists; open and close it explicitly".into();
                    return;
                }
                Ok(_) => {}
                Err(error) => {
                    self.session.status = format!("Cannot forget saved record: {error}");
                    return;
                }
            }
            #[cfg(not(unix))]
            {
                let _ = id;
                self.session.status =
                    "Cannot forget saved record: Runtime unavailable on this platform".into();
                return;
            }
        }
        self.terminals.take_saved(&root, index);
        if let Some(id) = expected.runtime_id.as_deref() {
            self.terminals.mark_reattached(&root, id);
        }
        self.save_workspace_state();
        self.session.status = "Saved record forgotten".into();
    }

    pub(super) fn close_retained_terminal(
        &mut self,
        root: PathBuf,
        expected: &embedded_terminal::RestorableTab,
    ) {
        #[cfg(not(unix))]
        {
            let _ = (root, expected);
            self.session.status = "Cannot close session: runtime unavailable".into();
        }
        #[cfg(unix)]
        {
            use terminal_sessions::TerminalSessions;
            let root = TerminalSessions::root_key(&root);
            let Some(id) = expected.runtime_id.as_deref() else {
                return;
            };
            let index = self
                .terminals
                .saved_tabs(&root)
                .iter()
                .position(|tab| tab == expected);
            let Some(index) =
                index.filter(|_| root == TerminalSessions::root_key(self.files.root()))
            else {
                self.session.status = "Session changed; reopen its menu to close it".into();
                return;
            };
            let close = || -> anyhow::Result<()> {
                let sessions = embedded_terminal::EmbeddedTerminal::persistent_sessions()?;
                anyhow::ensure!(
                    sessions.iter().any(|session| session.id == id
                        && session.workspace.as_deref() == Some(root.as_path())),
                    "runtime no longer lists this session in this workspace"
                );
                embedded_terminal::EmbeddedTerminal::terminate_retained(id)
            };
            if let Err(error) = close() {
                self.session.status = format!("Cannot close session: {error}");
                self.sync_created_runtime_tabs();
                return;
            }
            self.terminals.note_runtime_closed(id);
            self.terminals.take_saved(&root, index);
            self.terminals.mark_reattached(&root, id);
            self.save_workspace_state();
            self.session.status = "Closed retained session".into();
        }
    }

    #[cfg(unix)]
    fn offline_agent_error(&mut self, detail: String) {
        self.session.status = detail.clone();
        self.notify(forge_ui::ToastLevel::Warning, "Offline Agent", detail);
    }

    pub(super) fn restart_offline_group_agent(&mut self, hit: u64) {
        #[cfg(not(unix))]
        {
            let _ = hit;
        }
        #[cfg(unix)]
        {
            let root = terminal_sessions::TerminalSessions::root_key(self.files.root());
            let mut matched = self
                .terminals
                .saved_tabs(&root)
                .iter()
                .enumerate()
                .filter(|(_, tab)| tab.offline_hit() == Some(hit));
            let Some((index, old)) = matched.next() else {
                return;
            };
            if matched.next().is_some() {
                return;
            }
            let old = old.clone();
            let mut replacement = old.clone();
            replacement.runtime_id = None;
            replacement.history = None;
            if self.defer_restored_group_codex(
                &root,
                &replacement,
                GroupLaunchAction::Offline {
                    hit,
                    expected: Box::new(old.clone()),
                },
            ) {
                return;
            }
            let old_id = old.runtime_id.as_deref().expect("offline runtime identity");
            // Serialize against normal CLI and UI Agent naming operations.
            let _name_lock = match forge_config::user_directory()
                .ok_or_else(|| anyhow::anyhow!("Forge home unavailable"))
                .and_then(|home| forge_runtime::agent_name::NameLock::acquire(&home))
            {
                Ok(lock) => lock,
                Err(error) => {
                    self.offline_agent_error(format!("Cannot start offline Agent: {error}"));
                    return;
                }
            };
            // A cached listing is presentation evidence only. Before launch,
            // confirm the old identity is absent in a fresh complete list.
            let runtime = match embedded_terminal::EmbeddedTerminal::persistent_sessions() {
                Ok(runtime) => runtime,
                Err(error) => {
                    self.offline_agent_error(format!("Cannot verify offline Agent: {error}"));
                    return;
                }
            };
            self.terminals.set_runtime_listing(Some(&runtime));
            if runtime.iter().any(|session| session.id == old_id) {
                self.offline_agent_error(
                    "Original Agent is still retained; reconnect instead".into(),
                );
                return;
            }
            if !embedded_terminal::EmbeddedTerminal::persistent_enabled(
                self.config.terminal_persistence,
                true,
            ) {
                self.offline_agent_error(
                    "Enable persistent Agent sessions to start this offline member".into(),
                );
                return;
            }
            let group = old.sidebar_group.as_deref();
            let name = old.display_name();
            let conflict = self.terminals.saved_tabs(&root).iter().enumerate().any(|(i, tab)|
                i != index && tab.sidebar_group.as_deref() == group &&
                tab.display_name().eq_ignore_ascii_case(name))
                || self.terminals.agent_ids(&root).into_iter().any(|id| self.terminals.get(id).is_some_and(|term|
                    term.sidebar_group.as_deref() == group && term.effective_agent_name().is_some_and(|n| n.eq_ignore_ascii_case(name))))
                || self.terminals.unattached_runtime_names(&root, group, &runtime).iter().any(|n| n.eq_ignore_ascii_case(name))
                // A launch may succeed on the daemon but fail while attaching.
                // A same-name unbound/unknown process is not proof of identity;
                // refuse another launch rather than guess or duplicate it.
                || runtime.iter().any(|session|
                    session.workspace.as_deref() == Some(root.as_path())
                    && session.is_agent && session.exit_code.is_none()
                    && session.agent_name.as_deref().is_some_and(|a|
                        a.eq_ignore_ascii_case(name) ||
                        old.agent_name.as_deref().is_some_and(|b| a.eq_ignore_ascii_case(b)))
                    && !self.terminals.saved_tabs(&root).iter().any(|tab|
                        tab.runtime_id.as_deref() == Some(session.id.as_str()) &&
                        tab.context_binding.id().is_some() && tab.sidebar_group.as_deref() != group)
                    && !self.terminals.agent_ids(&root).into_iter().any(|id|
                        self.terminals.get(id).is_some_and(|term|
                            term.persistent_id() == Some(session.id.as_str()) &&
                            term.context_binding.id().is_some() && term.sidebar_group.as_deref() != group)));
            if conflict {
                self.offline_agent_error(
                    "Cannot start offline Agent: name is already in use".into(),
                );
                return;
            }
            // Keep the old descriptor until a successful, distinct persistent
            // process exists. Never reuse the old message delivery identity.
            if let Err(error) = self.restore_terminal_descriptor(&replacement, true) {
                self.offline_agent_error(format!("Cannot start offline Agent: {error}"));
                return;
            }
            let new_id = self
                .terminals
                .active
                .as_ref()
                .filter(|term| {
                    term.is_agent()
                        && term.context_binding == old.context_binding
                        && term.sidebar_rank == old.sidebar_rank
                        && term.sidebar_group == old.sidebar_group
                        && term.effective_agent_name() == Some(old.display_name())
                        && !term.disconnected()
                        && !term.ended.load(std::sync::atomic::Ordering::Acquire)
                })
                .and_then(|term| term.persistent_id())
                .filter(|id| *id != old_id)
                .map(str::to_owned);
            let Some(new_id) = new_id else {
                self.offline_agent_error(
                    "New Agent identity unverified; offline record retained".into(),
                );
                return;
            };
            match embedded_terminal::EmbeddedTerminal::persistent_sessions() {
                Ok(sessions)
                    if sessions.iter().any(|session| {
                        session.id == new_id
                            && session.workspace.as_deref() == Some(root.as_path())
                            && session.profile_id == old.profile_id
                            && session.is_agent
                            && session.pid.is_some()
                            && session.exit_code.is_none()
                            && session.eof != Some(true)
                    }) => {}
                _ => {
                    self.offline_agent_error(
                        "New Agent is not confirmed running; offline record retained".into(),
                    );
                    return;
                }
            }
            if let Err(error) = self.persist_offline_replacement(&root, old_id, &new_id) {
                self.offline_agent_error(format!(
                    "Agent started, but offline replacement was not saved: {error}"
                ));
                self.session.persistence_error = Some(self.session.status.clone());
                return;
            }
            if let Some(index) = self
                .terminals
                .saved_tabs(&root)
                .iter()
                .position(|tab| tab == &old)
            {
                self.terminals.take_saved(&root, index);
                self.terminals.mark_reattached(&root, old_id);
            }
            self.desktop.agent_reveal_selection = true;
            self.session.status = "Started Agent (new native conversation)".into();
        }
    }

    pub(super) fn reconnect_agent_session(&mut self, id: u64) {
        let root = terminal_sessions::TerminalSessions::root_key(self.files.root());
        let Some(runtime_id) = self
            .terminals
            .get(id)
            .filter(|t| t.disconnected())
            .and_then(|t| t.persistent_id())
            .map(str::to_owned)
        else {
            return;
        };
        // Drop the stale frontend attachment, retain its metadata and never
        // create a substitute process. If its lease is still releasing,
        // the saved entry remains available for an explicit later retry.
        if self.terminals.detach_by_id(&root, id) {
            self.tab_interaction.forget(tab_group::TabKey::Terminal(id));
            self.select_agent_session();
            self.reconcile_terminal_focus();
            self.desktop.saved_collapsed = false;
            self.save_workspace_state();
            if let Some(index) = self
                .terminals
                .saved_tabs(&root)
                .iter()
                .position(|t| t.runtime_id.as_deref() == Some(runtime_id.as_str()))
            {
                self.apply_saved_terminal_action(root, ContextAction::RestoreTerminal(index));
            }
        }
    }

    pub(super) fn relaunch_agent_session(&mut self, id: u64, restart: bool) {
        let root = terminal_sessions::TerminalSessions::root_key(self.files.root());
        let Some(old) = self
            .terminals
            .get(id)
            .filter(|t| t.workspace_origin() == Some(root.as_path()))
        else {
            return;
        };
        let expected = old.recovery_descriptor(false);
        let mut tab = expected.clone();
        tab.sidebar_rank = None;
        tab.runtime_id = None;
        if !restart {
            tab.session_alias = None;
            tab.agent_name = None;
        }
        if self.defer_restored_group_codex(
            &root,
            &tab,
            GroupLaunchAction::Relaunch {
                id,
                restart,
                expected: Box::new(expected),
            },
        ) {
            return;
        }
        if let Err(error) = self.restore_terminal_descriptor(&tab, true) {
            self.session.status = format!("Cannot launch replacement: {error}");
            return;
        }
        let new_id = self
            .terminals
            .active
            .as_ref()
            .map(|t| t.id)
            .expect("successful terminal launch");
        if let Some(name) = tab.sidebar_group.as_deref() {
            self.terminals.expand_group(&root, name);
        }
        self.desktop.agent_reveal_selection = true;
        self.save_workspace_state();
        if restart {
            self.session.status = "Replacement created; original retained".into();
            self.confirm(tools::Operation::FinishRestart{original:id,replacement:new_id},
                "Replacement process created, but Agent readiness is not verified. Enter ends the original. Esc keeps both sessions so you can inspect the replacement first.".into(),None);
        } else {
            self.session.status = "Session duplicated (new process)".into();
        }
    }

    pub(super) fn finish_agent_restart(&mut self, original: u64, replacement: u64) {
        use std::sync::atomic::Ordering;
        let root = terminal_sessions::TerminalSessions::root_key(self.files.root());
        let Some(old) = self
            .terminals
            .get(original)
            .filter(|t| t.workspace_origin() == Some(root.as_path()))
        else {
            return;
        };
        let rank = old.sidebar_rank;
        if original == replacement
            || !self.terminals.get(replacement).is_some_and(|t| {
                t.workspace_origin() == Some(root.as_path())
                    && !t.ended.load(Ordering::Acquire)
                    && !t.disconnected()
            })
        {
            self.session.status =
                "Cannot launch replacement: replacement is no longer available; original retained"
                    .into();
            return;
        }
        self.close_terminal_tab_now(original);
        if self.terminals.get(original).is_some() {
            self.session.status =
                "Cannot terminate runtime session: replacement launched, original retained".into();
            return;
        }
        if let Some(new) = self.terminals.get_mut(replacement) {
            new.sidebar_rank = rank;
        }
        self.activate_terminal_tab(replacement);
        self.save_workspace_state();
        self.session.status = "Session restarted (new process)".into();
    }

    fn restore_terminal_descriptor(
        &mut self,
        tab: &embedded_terminal::RestorableTab,
        explicit: bool,
    ) -> anyhow::Result<()> {
        if let Some(id) = &tab.runtime_id {
            #[cfg(unix)]
            {
                let root = terminal_sessions::TerminalSessions::root_key(self.files.root());
                let info = embedded_terminal::EmbeddedTerminal::persistent_sessions()?
                    .into_iter()
                    .find(|s| &s.id == id && s.workspace.as_deref() == Some(root.as_path()))
                    .ok_or_else(|| {
                        anyhow::anyhow!(
                            "Live runtime session is unavailable; no command was restarted"
                        )
                    })?;
                let mut next = embedded_terminal::EmbeddedTerminal::attach_persistent(
                    info,
                    self.terminal_notify.clone(),
                )?;
                next.sidebar_rank = tab.sidebar_rank;
                next.sidebar_group = tab.sidebar_group.clone();
                next.context_binding = tab.context_binding;
                next.restore_saved_names(tab.session_alias.as_deref(), tab.agent_name.as_deref());
                self.terminals.install(next);
                self.reconcile_terminal_focus();
                self.session.status = if self
                    .terminals
                    .active
                    .as_ref()
                    .is_some_and(|t| t.ended.load(std::sync::atomic::Ordering::Acquire))
                {
                    "Opened retained terminal archive"
                } else {
                    "Reattached original terminal"
                }
                .into();
                return Ok(());
            }
            #[cfg(not(unix))]
            {
                let _ = id;
                anyhow::bail!("persistent terminal runtime is unavailable on this platform");
            }
        }
        let directory = tab.directory();
        anyhow::ensure!(
            directory.is_absolute() && directory.is_dir(),
            "Saved directory is unavailable"
        );
        let mut profile = self.resolve_terminal_descriptor_profile(tab)?;
        anyhow::ensure!(
            explicit || profile.as_ref().is_none_or(|p| !p.is_agent),
            "Agent profiles require explicit launch"
        );
        let root = terminal_sessions::TerminalSessions::root_key(self.files.root());
        let mut context_binding = crate::group_context::Binding::Unbound;
        let mut native_rules = false;
        if let (Some(id), Some(profile)) = (tab.context_binding.id(), profile.as_mut()) {
            (context_binding, native_rules) =
                self.prepare_group_context_profile(&root, id, profile)?;
        }
        let explicit_name = tab
            .agent_name
            .as_ref()
            .filter(|n| !n.trim().is_empty())
            .map(|n| (n.clone(), false));
        anyhow::ensure!(
            self.open_terminal_with_options(
                profile.as_ref(),
                Some(directory),
                if self.config.terminal_history {
                    tab.history.as_ref()
                } else {
                    None
                },
                tab.sidebar_group.as_deref(),
                explicit_name,
            ),
            "{}",
            self.session.status
        );
        if let Some(term) = &mut self.terminals.active {
            if native_rules {
                if let Some(group) = context_binding.id() {
                    Self::record_native_group_rules(&root, group, term.persistent_id())
                        .map_err(|error| anyhow::anyhow!("New Agent retained but not joined: cannot record native Group rules: {error:#}"))?;
                }
            }
            if tab.sidebar_rank.is_some() {
                term.sidebar_rank = tab.sidebar_rank;
            }
            term.sidebar_group = tab.sidebar_group.clone();
            term.context_binding = context_binding;
            term.set_session_alias(tab.session_alias.as_deref().unwrap_or(""));
            if term.is_agent() {
                if let Some(alias) = term.session_alias.clone() {
                    let _ = term.rename_persistent(Some(alias), true);
                }
            }
        }
        self.session.status = "Restored terminal (new shell session)".into();
        Ok(())
    }

    fn resolve_terminal_descriptor_profile(
        &self,
        tab: &embedded_terminal::RestorableTab,
    ) -> anyhow::Result<Option<embedded_terminal::shell::ShellProfile>> {
        let directory = tab.directory();
        // A persisted record never provides executable, arguments, or env.
        // Resolve the exact profile against current user configuration.
        Ok(if let Some(id) = &tab.profile_id {
            let mut config = self.config.terminal.clone();
            config.default_profile = Some(id.clone());
            let profiles = self
                .shell_profiles
                .clone()
                .unwrap_or_else(|| embedded_terminal::shell::local_profiles(&config));
            let mut profile = embedded_terminal::shell::resolve_default(&config, &profiles)?
                .ok_or_else(|| anyhow::anyhow!("Saved profile is unavailable"))?;
            anyhow::ensure!(&profile.id == id, "Saved profile is unavailable");
            anyhow::ensure!(
                tab.context_binding.id().is_none() || profile.is_agent,
                "Saved Group Agent profile is unavailable"
            );
            profile.cwd = Some(directory.to_path_buf());
            Some(profile)
        } else {
            None
        })
    }

    fn open_terminal_at(
        &mut self,
        profile: Option<&embedded_terminal::shell::ShellProfile>,
        directory: Option<&Path>,
    ) -> bool {
        self.open_terminal_with_history(profile, directory, None)
    }

    fn open_terminal_with_history(
        &mut self,
        profile: Option<&embedded_terminal::shell::ShellProfile>,
        directory: Option<&Path>,
        history: Option<&embedded_terminal::HistorySnapshot>,
    ) -> bool {
        self.open_terminal_with_options(profile, directory, history, None, None)
    }

    fn open_terminal_with_options(
        &mut self,
        profile: Option<&embedded_terminal::shell::ShellProfile>,
        directory: Option<&Path>,
        history: Option<&embedded_terminal::HistorySnapshot>,
        target_group: Option<&str>,
        explicit_agent_name: Option<(String, bool)>,
    ) -> bool {
        // A reattachment does not create a process. For new launches use
        // authoritative retained processes plus locally owned native PTYs.
        let root = terminal_sessions::TerminalSessions::root_key(self.files.root());
        // Choose and register the name as one step against the runtime's
        // current names, so a concurrent CLI create cannot take the same one.
        let _name_lock = if profile.is_some_and(|p| p.is_agent)
            && explicit_agent_name.is_none()
            && !cfg!(test)
            && embedded_terminal::EmbeddedTerminal::persistent_enabled(
                self.config.terminal_persistence,
                true,
            ) {
            match forge_config::user_directory()
                .ok_or_else(|| anyhow::anyhow!("Forge home unavailable"))
                .and_then(|home| forge_runtime::agent_name::NameLock::acquire(&home))
            {
                Ok(lock) => Some(lock),
                Err(error) => {
                    self.session.status = format!("Cannot name new Agent: {error}");
                    return false;
                }
            }
        } else {
            None
        };
        #[cfg(unix)]
        let (live_count, runtime_sessions) =
            match embedded_terminal::EmbeddedTerminal::persistent_sessions() {
                Ok(runtime) => (self.terminals.live_process_count(&runtime), runtime),
                Err(error) => {
                    self.session.status = format!("Cannot discover runtime capacity: {error}");
                    return false;
                }
            };
        #[cfg(not(unix))]
        let live_count = self.terminals.live_count();
        if live_count >= self.config.max_live_sessions.clamp(1, 64) {
            self.session.status = format!(
                "Global live session limit: {} (Settings)",
                self.config.max_live_sessions.clamp(1, 64)
            );
            return false;
        }
        let is_agent = profile.is_some_and(|p| p.is_agent);
        let (agent_name, agent_name_custom) = if is_agent {
            if let Some((name, custom)) = explicit_agent_name {
                (Some(name), custom)
            } else {
                #[cfg(unix)]
                let extra_used: Vec<String> = if target_group.is_none() {
                    runtime_sessions
                        .iter()
                        .filter(|s| {
                            s.is_agent
                                && s.workspace.as_deref() == Some(root.as_path())
                                && s.exit_code.is_none()
                        })
                        .filter_map(|s| s.display_name().map(str::to_owned))
                        .collect()
                } else {
                    self.terminals
                        .unattached_runtime_names(&root, target_group, &runtime_sessions)
                };
                #[cfg(not(unix))]
                let extra_used: Vec<String> = Vec::new();
                (
                    Some(
                        self.terminals
                            .allocate_agent_name(&root, target_group, &extra_used),
                    ),
                    false,
                )
            }
        } else {
            (None, false)
        };
        let cwd = directory.unwrap_or_else(|| self.files.root());
        let notify = self.terminal_notify.clone();
        let next = if embedded_terminal::EmbeddedTerminal::persistent_enabled(
            self.config.terminal_persistence,
            is_agent,
        ) {
            embedded_terminal::EmbeddedTerminal::start_persistent(
                cwd,
                80,
                12,
                notify,
                profile,
                &root,
                agent_name.clone(),
                agent_name_custom,
            )
        } else {
            match (profile, history) {
                (_, Some(history)) => embedded_terminal::EmbeddedTerminal::start_with_history(
                    cwd,
                    80,
                    12,
                    notify,
                    profile,
                    Some(history),
                ),
                (Some(profile), None) => embedded_terminal::EmbeddedTerminal::start_with_profile(
                    cwd,
                    80,
                    12,
                    notify,
                    Some(profile),
                ),
                (None, None) => embedded_terminal::EmbeddedTerminal::start(cwd, 80, 12, notify),
            }
        };
        match next {
            Ok(mut next) => {
                if is_agent && next.agent_name.is_none() {
                    next.set_agent_name(agent_name);
                }
                next.assign_workspace(root);
                // An explicit user launch selects the new session. Registry
                // attach paths do not use this explicit transition.
                self.close_group_chat();
                self.terminals.install(next);
                self.desktop.agent_reveal_selection = true;
                self.reconcile_terminal_focus();
                self.session.status = "New terminal tab".into();
                true
            }
            Err(error) => {
                self.session.status = format!("Terminal: {error}");
                false
            }
        }
    }

    fn activate_terminal_number(&mut self, position: usize) {
        if self.agent_desktop() {
            if let Some(id) = self.agent_session_ids().get(position).copied() {
                self.activate_terminal_tab(id);
            }
            return;
        }
        self.terminals.activate_number(position);
        self.reconcile_terminal_focus();
    }

    fn switch_terminal_tab(&mut self, backwards: bool) {
        if self.agent_desktop() {
            if let Some(tab_group::TabKey::Terminal(id)) =
                self.terminal_tab_group().adjacent(backwards)
            {
                self.activate_terminal_tab(id);
            }
            return;
        }
        self.terminals.switch(backwards);
        self.reconcile_terminal_focus();
    }

    pub(super) fn activate_terminal_tab(&mut self, id: u64) {
        if !self.agent_session_ids().contains(&id) {
            return;
        }
        if !self.agent_desktop() {
            self.switch_desktop(desktop::Desktop::Agent);
            if !self.agent_desktop() {
                return;
            }
        }
        self.close_group_chat();
        self.terminals.activate(id);
        self.desktop.agent_reveal_selection = true;
        self.reconcile_terminal_focus();
    }

    pub(super) fn close_terminal_tab_by_id(&mut self, id: u64) {
        let Some(term) = self.terminals.get(id) else {
            return;
        };
        if self.config.confirm_session_close
            && !term.ended.load(std::sync::atomic::Ordering::Acquire)
        {
            let detail = if term.persistent_id().is_some() {
                format!(
                    "Terminate session {}? This stops the background process, not just the tab.",
                    term.display_title()
                )
            } else {
                format!(
                    "Close session {}? Running commands or agents may be interrupted.",
                    term.display_title()
                )
            };
            self.cancel_pointer_capture();
            self.confirm(tools::Operation::CloseSession(id), detail, None);
            return;
        }
        self.close_terminal_tab_now(id);
    }

    pub(super) fn close_terminal_tab_now(&mut self, id: u64) {
        if let Some(term) = self.terminals.get(id) {
            #[cfg(unix)]
            let runtime_id = term.persistent_id().map(str::to_owned);
            if let Err(error) = term.terminate_persistent() {
                self.session.status = format!("Cannot terminate runtime session: {error}");
                return;
            }
            #[cfg(unix)]
            if let Some(runtime_id) = runtime_id {
                self.terminals.note_runtime_closed(&runtime_id);
            }
        }
        let was_detached = self.detached_terminal_id() == Some(id);
        let main = self.main_terminal_id();
        if self.terminals.close_by_id(id) {
            self.tab_interaction.forget(tab_group::TabKey::Terminal(id));
            if self.agent_desktop() {
                if !self
                    .terminals
                    .active
                    .as_ref()
                    .is_some_and(|t| self.agent_session_ids().contains(&t.id))
                {
                    self.select_agent_session();
                }
            } else {
                self.after_split_terminal_close(id, was_detached, main);
            }
            self.reconcile_terminal_focus();
            self.save_workspace_state();
            self.session.status = "Terminal tab closed".into();
        }
    }

    fn open_terminal_help(&mut self) {
        self.terminal_help_return = self
            .terminals
            .active
            .as_ref()
            .is_some_and(|term| term.is_visible() && term.is_focused());
        if let Some(term) = &mut self.terminals.active {
            term.set_focused(false);
        }
        self.session.help_open = true;
        self.session.help_reference = false;
        self.session.help_scroll = 0;
    }

    fn toggle_terminal_mouse_routing(&mut self) {
        if let Some(term) = &mut self.terminals.active {
            self.session.status = match term.toggle_mouse_routing() {
                MouseRouting::SelectText => {
                    "Terminal mouse: select text (Ctrl+drag for native drag)".into()
                }
                MouseRouting::Native => {
                    "Terminal mouse: native TUI drag (Shift+drag selects text)".into()
                }
            };
        }
    }

    fn handle_terminal_tab_action(&mut self, action: TerminalTabAction) {
        match action {
            TerminalTabAction::Activate(id) => self.activate_terminal_tab(id),
            TerminalTabAction::Close(id) => self.close_terminal_tab_by_id(id),
            TerminalTabAction::SessionMenu(id) => {
                let anchor = self
                    .terminal_tab_hits
                    .iter()
                    .find(|(_, a)| *a == action)
                    .map(|(r, _)| (r.x, r.bottom()))
                    .unwrap_or((1, 2));
                self.open_agent_context(desktop::AgentAction::Select(id), anchor.0, anchor.1);
            }
            TerminalTabAction::New => self.open_terminal_tab(),
            TerminalTabAction::Profiles => self.open_shell_profiles(false),
            TerminalTabAction::Previous => self.switch_terminal_tab(true),
            TerminalTabAction::Next => self.switch_terminal_tab(false),
            TerminalTabAction::Maximize => {
                if let Some(term) = &mut self.terminals.active {
                    term.maximized = !term.maximized;
                }
            }
            TerminalTabAction::TogglePosition => {
                self.clear_detached_terminal();
                let position = self.layout_state.toggle_terminal_position();
                self.session.status = match position {
                    layout_state::TerminalPosition::Bottom => "Terminal dock: bottom".into(),
                    layout_state::TerminalPosition::Main => "Terminal in workspace tabs".into(),
                    layout_state::TerminalPosition::Custom => "Custom layout".into(),
                    layout_state::TerminalPosition::Right => {
                        "Terminal dock: right (bottom on narrow screens)".into()
                    }
                };
            }
            TerminalTabAction::ToggleMouseRouting => self.toggle_terminal_mouse_routing(),
            TerminalTabAction::Search => {
                if let Some(term) = &mut self.terminals.active {
                    term.open_search();
                }
                self.focus_terminal_input();
            }
            TerminalTabAction::Help => self.open_terminal_help(),
            TerminalTabAction::Hide => {
                if let Some(term) = &mut self.terminals.active {
                    term.set_visible(false);
                }
            }
        }
    }

    fn copy_terminal_text(&mut self, text: &str) {
        if text.is_empty() {
            self.session.status = "No terminal selection".into();
            return;
        }
        if text.len() > 256 * 1024 {
            self.session.status = "Terminal selection exceeds 256 KiB".into();
            self.show_terminal_copy_notice("Selection too large", true);
            return;
        }
        #[cfg(not(test))]
        {
            match host_clipboard::copy_text(text) {
                host_clipboard::CopyOutcome::Native => {
                    self.show_terminal_copy_notice("Copied to clipboard", false);
                    self.session.status =
                        format!("Copied {} terminal characters", text.chars().count());
                }
                host_clipboard::CopyOutcome::Osc52 => {
                    self.show_terminal_copy_notice("Copy sent to clipboard", false);
                    self.session.status = format!(
                        "Terminal copied via OSC 52 ({} chars)",
                        text.chars().count()
                    );
                }
                host_clipboard::CopyOutcome::Unavailable => {
                    self.show_terminal_copy_notice("Clipboard unavailable", true);
                    self.session.status = "Terminal clipboard unavailable".into();
                }
            }
        }
        #[cfg(test)]
        {
            self.session.status = format!("Terminal selected {} characters", text.chars().count());
            self.show_terminal_copy_notice("Copied to clipboard", false);
        }
    }

    fn close_terminal_tab(&mut self) {
        if let Some(id) = self.terminals.active.as_ref().map(|term| term.id) {
            self.close_terminal_tab_by_id(id);
        }
    }

    fn handle_context_menu_key(&mut self, key: KeyEvent) {
        // Context menu captures navigation / confirm / dismiss.
        if self.session.context_menu.is_some() {
            match key.code {
                KeyCode::Esc => {
                    self.dismiss_menu();
                    self.session.status = self.hint_bar();
                }
                KeyCode::Char('?') => {
                    self.dismiss_menu();
                    self.session.help_open = true;
                    self.session.help_reference = false;
                    self.session.help_scroll = 0;
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    if let Some(menu) = self.session.context_menu.as_mut() {
                        menu.move_sel(-1);
                    }
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    if let Some(menu) = self.session.context_menu.as_mut() {
                        menu.move_sel(1);
                    }
                }
                KeyCode::Enter => {
                    let action = self
                        .session
                        .context_menu
                        .as_ref()
                        .and_then(|m| m.current_action());
                    if let Some(action) = action {
                        self.apply_context_action(action);
                    }
                }
                KeyCode::Char('q') => {
                    self.dismiss_menu();
                }
                KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    // Ctrl-C must never terminate Forge, including in a context menu.
                    self.dismiss_menu();
                    self.session.status = self.hint_bar();
                }
                _ => {}
            }
        }
    }

    pub(super) fn handle_key(&mut self, key: KeyEvent) {
        if !self.standalone_editor && key.modifiers == (KeyModifiers::ALT | KeyModifiers::SHIFT) {
            let target = match key.code {
                KeyCode::Left | KeyCode::Char('1' | '!') => Some(desktop::Desktop::Files),
                KeyCode::Right | KeyCode::Char('2' | '@') => Some(desktop::Desktop::Agent),
                _ => None,
            };
            if let Some(target) = target {
                if target == desktop::Desktop::Agent {
                    self.enter_agent_desktop(false);
                } else {
                    self.switch_desktop(target);
                }
                return;
            }
        }
        // Keyboard input cancels unfinished pointer activation. In particular,
        // Esc followed by mouse movement/release must not finish a stale
        // Files/Git Activity Bar click.
        self.session.activity_pressed = None;
        if self.editing.in_preview
            && self.modal_owner() == Some(input_router::KeyOwner::Editor)
            && !self.editing.exit_confirmation()
            && matches!(key.code, KeyCode::F(1) | KeyCode::F(2))
            && key.modifiers.is_empty()
        {
            if key.code == KeyCode::F(1) {
                self.session.focus = PaneFocus::List;
                self.set_sidebar_visible(true);
            } else {
                self.enter_git_sidebar();
                self.set_sidebar_visible(true);
            }
            return;
        }
        // These explicit host shortcuts are also available when a document
        // has the caret. They do not feed control sequences into the text.
        if self.editing.in_preview
            && self.modal_owner() == Some(input_router::KeyOwner::Editor)
            && !self.editing.exit_confirmation()
            && !self.keys.explicit_editor_binding(key)
        {
            let ctrl_shift = KeyModifiers::CONTROL | KeyModifiers::SHIFT;
            match (key.code, key.modifiers) {
                (KeyCode::F(8), KeyModifiers::NONE)
                | (KeyCode::Char('`'), KeyModifiers::CONTROL) => {
                    self.toggle_terminal_panel();
                    return;
                }
                (KeyCode::F(8), KeyModifiers::SHIFT) => {
                    self.open_terminal_tab();
                    return;
                }
                (KeyCode::Char('n' | 'N'), mods) if mods == ctrl_shift => {
                    self.open_terminal_tab();
                    return;
                }
                (KeyCode::F(9), KeyModifiers::NONE) => {
                    self.session.focus = PaneFocus::List;
                    self.open_tools(tools::PanelKind::Settings);
                    return;
                }
                // Editor commands are dispatched after editor key remapping.
                // A terminal or text-search prompt never receives these.
                _ => {}
            }
        }
        let owner = self.key_owner(key);
        // A host chord in both desktops, including a focused PTY. Editors
        // and existing dialogs retain their own dirty-close/cancel policy.
        if key.modifiers == KeyModifiers::CONTROL
            && matches!(key.code, KeyCode::Char('q' | 'Q'))
            && !self.standalone_editor
            && !self.navigation_modal_open()
        {
            self.request_exit();
            return;
        }
        if key.code == KeyCode::F(9) && key.modifiers.is_empty() && self.modal_owner().is_none() {
            self.open_tools(tools::PanelKind::Settings);
            return;
        }
        if self.pointer_capture().is_some()
            && (self.modal_open()
                || (owner != input_router::KeyOwner::Terminal
                    && matches!(key.code, KeyCode::Esc | KeyCode::F(1) | KeyCode::F(2)))
                || matches!(key.code, KeyCode::F(8) | KeyCode::F(11) | KeyCode::F(12)))
        {
            self.cancel_pointer_capture();
        }
        // Resolve the keyboard owner before PTY shortcuts or workspace commands.
        match owner {
            input_router::KeyOwner::Commit => return, // Component-local editor.
            input_router::KeyOwner::Shortcuts => {
                self.keys.handle(key);
                return;
            }
            input_router::KeyOwner::Help => {
                self.handle_help_key(key);
                return;
            }
            input_router::KeyOwner::Blame => {
                self.handle_blame_key(key);
                return;
            }
            input_router::KeyOwner::Editor => {
                self.handle_editor_key(key);
                return;
            }
            input_router::KeyOwner::Tools => {
                self.handle_tools_key(key);
                return;
            }
            input_router::KeyOwner::Menu => {
                self.handle_context_menu_key(key);
                return;
            }
            input_router::KeyOwner::Find => {
                if key.code == KeyCode::F(4) && key.modifiers.is_empty() {
                    self.keys.open = true;
                } else {
                    self.handle_file_find_key(key);
                }
                return;
            }
            input_router::KeyOwner::GroupChat => {
                self.group_chat_key_input(key);
                return;
            }
            input_router::KeyOwner::Terminal | input_router::KeyOwner::Workspace => {}
        }
        // Terminal search is a host overlay inside the existing Terminal owner.
        // Modal owners have already returned, so it cannot steal dialog input.
        if owner == input_router::KeyOwner::Terminal {
            if let Some(term) = &mut self.terminals.active {
                if key
                    .modifiers
                    .contains(KeyModifiers::CONTROL | KeyModifiers::SHIFT)
                    && matches!(key.code, KeyCode::Char('f' | 'F'))
                {
                    term.open_search();
                    return;
                }
                if term.search_open() {
                    if key
                        .modifiers
                        .contains(KeyModifiers::CONTROL | KeyModifiers::SHIFT)
                        && matches!(key.code, KeyCode::Char('v' | 'V'))
                    {
                        if let host_clipboard::ReadOutcome::Text(text) = host_clipboard::read_text()
                        {
                            let _ = term.paste(&text);
                        }
                    } else {
                        term.search_key(key);
                    }
                    return;
                }
            }
        }
        if !self.agent_desktop()
            && owner == input_router::KeyOwner::Workspace
            && key.modifiers == KeyModifiers::CONTROL
            && matches!(key.code, KeyCode::Char('n' | 'N'))
        {
            self.new_untitled_editor();
            return;
        }
        if !self.agent_desktop()
            && owner == input_router::KeyOwner::Workspace
            && self.inline_action_key(key)
        {
            return;
        }
        // Passive Find leaves workspace navigation available.
        if !self.agent_desktop()
            && self.preview_state.find.open
            && matches!(key.code, KeyCode::F(1) | KeyCode::F(2))
        {
            self.close_file_find();
        }
        // Alt+1..8 selects the *visible tab number* from anywhere in the
        // workspace while Terminal is shown. Do not steal modal/editor keys.
        if self
            .terminals
            .active
            .as_ref()
            .is_some_and(|term| term.is_visible())
            && !self.keys.open
            && !self.session.help_open
            && self.tools.panel.is_none()
            && !self.editing.active()
            && key.modifiers == KeyModifiers::ALT
        {
            if let KeyCode::Char(d @ '1'..='8') = key.code {
                self.activate_terminal_number(d as usize - '1' as usize);
                return;
            }
        }
        // The VS Code palette chord is an explicit host shortcut when the
        // PTY is focused too. Honor user bindings instead of stealing a chord
        // which was rebound to another action.
        if !self.agent_desktop()
            && key
                .modifiers
                .contains(KeyModifiers::CONTROL | KeyModifiers::SHIFT)
            && matches!(key.code, KeyCode::Char('p' | 'P'))
            && self.keys.remap(key, false).is_some_and(|mapped| {
                mapped.code == KeyCode::Char('k') && mapped.modifiers == KeyModifiers::CONTROL
            })
        {
            self.open_tools(tools::PanelKind::Commands);
            return;
        }
        // F4 in Terminal opens the in-app help with a dedicated Terminal guide.
        if key.code == KeyCode::F(4)
            && key.modifiers.is_empty()
            && self
                .terminals
                .active
                .as_ref()
                .is_some_and(|term| term.is_visible() && term.is_focused())
        {
            self.open_terminal_help();
            return;
        }
        if key.code == KeyCode::F(4) && key.modifiers.is_empty() {
            self.keys.open = true;
            return;
        }
        // Function-key alternatives work even in host terminals that swallow
        // Ctrl+Shift combinations or report them as plain Ctrl.
        if key.code == KeyCode::F(8)
            && key.modifiers == (KeyModifiers::CONTROL | KeyModifiers::SHIFT)
        {
            self.open_shell_profiles(false);
            return;
        }
        if key.code == KeyCode::F(8) && key.modifiers == KeyModifiers::SHIFT {
            self.open_terminal_tab();
            return;
        }
        if key.code == KeyCode::F(12)
            && matches!(key.modifiers, KeyModifiers::NONE | KeyModifiers::SHIFT)
            && self
                .terminals
                .active
                .as_ref()
                .is_some_and(|t| t.is_visible())
        {
            self.switch_terminal_tab(key.modifiers.contains(KeyModifiers::SHIFT));
            return;
        }
        // Host shortcuts are intercepted before the child PTY receives keys.
        let both = key
            .modifiers
            .contains(KeyModifiers::CONTROL | KeyModifiers::SHIFT);
        let close_with_w = matches!(key.code, KeyCode::Char('W' | 'w'))
            && key.modifiers == (KeyModifiers::CONTROL | KeyModifiers::SHIFT);
        if (close_with_w || (key.code == KeyCode::F(8) && key.modifiers == KeyModifiers::CONTROL))
            && self.agent_desktop()
            && self
                .terminals
                .active
                .as_ref()
                .is_some_and(|t| self.agent_session_ids().contains(&t.id))
        {
            if key.kind == crossterm::event::KeyEventKind::Press {
                self.close_terminal_tab();
            }
            return;
        }
        if both {
            match key.code {
                KeyCode::Char('N' | 'n') => {
                    self.open_terminal_tab();
                    return;
                }
                KeyCode::Char('M' | 'm')
                    if self
                        .terminals
                        .active
                        .as_ref()
                        .is_some_and(|t| t.is_visible() && t.is_focused()) =>
                {
                    self.toggle_terminal_mouse_routing();
                    return;
                }
                KeyCode::Left if self.agent_desktop() && self.terminals.active.is_some() => {
                    self.switch_terminal_tab(true);
                    return;
                }
                KeyCode::Right if self.agent_desktop() && self.terminals.active.is_some() => {
                    self.switch_terminal_tab(false);
                    return;
                }
                KeyCode::Char('C' | 'c')
                    if self.agent_desktop() && self.terminals.active.is_some() =>
                {
                    let selected = self
                        .terminals
                        .active
                        .as_ref()
                        .and_then(|t| t.selected_text());
                    if let Some(selected) = selected.filter(|s| !s.is_empty()) {
                        self.copy_terminal_text(&selected);
                    } else {
                        self.session.status = "Select terminal text with the mouse first".into();
                    }
                    return;
                }
                KeyCode::Char('V' | 'v')
                    if self
                        .terminals
                        .active
                        .as_ref()
                        .is_some_and(|t| t.is_visible()) =>
                {
                    match host_clipboard::read_text() {
                        host_clipboard::ReadOutcome::Text(text) => {
                            if let Some(term) = &mut self.terminals.active {
                                if let Err(error) = term.paste(&text) {
                                    self.session.status = format!("Paste failed: {error}");
                                }
                            }
                        }
                        host_clipboard::ReadOutcome::Empty => {
                            self.session.status = "Clipboard is empty".into();
                        }
                        host_clipboard::ReadOutcome::Unavailable => {
                            self.session.status =
                                "Host clipboard unavailable · use terminal Paste (Shift+Insert / right-click)"
                                    .into();
                        }
                    }
                    return;
                }
                _ => {}
            }
        }
        if let Some(term) = &mut self.terminals.active {
            if term.is_visible()
                && term.is_focused()
                && !term.on_alternate_screen()
                && key.modifiers.contains(KeyModifiers::SHIFT)
            {
                match key.code {
                    KeyCode::PageUp => {
                        term.scroll(-10);
                        return;
                    }
                    KeyCode::PageDown => {
                        term.scroll(10);
                        return;
                    }
                    KeyCode::Home if key.modifiers.contains(KeyModifiers::CONTROL) => {
                        term.scroll(isize::MIN);
                        return;
                    }
                    KeyCode::End if key.modifiers.contains(KeyModifiers::CONTROL) => {
                        term.scroll_to_bottom();
                        return;
                    }
                    _ => {}
                }
            }
        }
        // F11 toggles terminal maximize while preserving the PTY and its
        // shell session. Ctrl+Shift+Enter is supported when distinguishable.
        if (key.code == KeyCode::F(11) && key.modifiers.is_empty())
            || (key.code == KeyCode::Enter
                && key.modifiers == KeyModifiers::CONTROL | KeyModifiers::SHIFT)
        {
            if self.agent_desktop() {
                return;
            }
            if self.detached_terminal_id().is_some() {
                self.session.status = "Merge independent terminal group before maximizing".into();
                return;
            }
            if let Some(term) = &mut self.terminals.active {
                if term.is_visible() {
                    term.maximized = !term.maximized;
                    self.focus_terminal_input();
                    return;
                }
            }
        }
        // F8 is dependable across terminal emulators; Ctrl+` is a convenience
        // where the host reports it separately from Ctrl+Space.
        if (key.code == KeyCode::F(8) && key.modifiers.is_empty())
            || (key.code == KeyCode::Char('`') && key.modifiers == KeyModifiers::CONTROL)
        {
            self.toggle_terminal_panel();
            return;
        }
        if self.agent_desktop() {
            if let Some(term) = &mut self.terminals.active {
                if term.is_visible() && term.is_focused() {
                    // Ctrl+Shift+Tab returns focus to Forge without hiding PTY.
                    if key.code == KeyCode::BackTab && key.modifiers.contains(KeyModifiers::CONTROL)
                    {
                        term.set_focused(false);
                    } else if let Err(error) = term.send(key) {
                        self.session.status = format!("Terminal input failed: {error}");
                        term.set_focused(false);
                    }
                    return;
                }
            }
        }
        if self.agent_desktop() {
            // The desktop has no file or Git selection to act on.
            return;
        }
        if self.scm.pending_write.is_none() {
            self.session.write_status = None;
        }
        // Shift-F10 / Context Menu key opens the same contextual actions as
        // a right click. This is deliberately unavailable in editors, modal
        // inputs and help; those modes handled keys above.
        if self.session.context_menu.is_none()
            && (key.code == KeyCode::Menu
                || (key.code == KeyCode::F(10) && key.modifiers.contains(KeyModifiers::SHIFT)))
        {
            let x = self.layout_state.geometry.list_inner.x.saturating_add(3);
            let y = self.layout_state.geometry.list_inner.y.saturating_add(1);
            if self.session.focus == PaneFocus::Preview {
                let x = self.layout_state.geometry.preview_inner.x.saturating_add(3);
                let y = self.layout_state.geometry.preview_inner.y.saturating_add(1);
                self.open_diff_context_menu(x, y);
            } else if self.in_git_sidebar() {
                match self.selected_scm_row() {
                    Some(ScmRow::Change { column, index, .. }) => {
                        self.open_staging_context_menu(column, index, x, y);
                    }
                    Some(ScmRow::Folder { .. }) => {
                        self.open_staging_folder_menu(self.scm.scm_selected, x, y);
                    }
                    Some(ScmRow::Section { .. }) => {
                        self.open_staging_section_menu(self.scm.scm_selected, x, y);
                    }
                    _ => {}
                }
            } else if self.files.visible.get(self.files.selected).is_some() {
                self.open_file_context_menu(self.files.selected, x, y);
            }
            return;
        }
        // Physical file shortcuts belong only to the Files tree, never to
        // the editor, preview selection, Git or an embedded child terminal.
        if self.sidebar_focused() && !self.in_git_sidebar() {
            match (key.code, key.modifiers) {
                (KeyCode::Char('c' | 'C'), KeyModifiers::CONTROL) => {
                    self.capture_file_clipboard(true);
                    return;
                }
                (KeyCode::Char('x' | 'X'), KeyModifiers::CONTROL) => {
                    self.capture_file_clipboard(false);
                    return;
                }
                (KeyCode::Char('v' | 'V'), KeyModifiers::CONTROL) => {
                    self.paste_files(None);
                    return;
                }
                (KeyCode::Char('a' | 'A'), KeyModifiers::CONTROL) => {
                    self.run_command(tools::Command::MarkAll);
                    return;
                }
                (KeyCode::Delete, KeyModifiers::NONE) => {
                    self.trash_selected_files();
                    return;
                }
                (KeyCode::Delete, KeyModifiers::SHIFT) => {
                    self.permanently_delete_selected_files();
                    return;
                }
                (KeyCode::Up | KeyCode::Down, KeyModifiers::SHIFT) => {
                    let old = self.files.selected;
                    self.move_sel(if key.code == KeyCode::Up { -1 } else { 1 });
                    self.mark_file_range(old, self.files.selected, false);
                    return;
                }
                (KeyCode::Esc, KeyModifiers::NONE) => {
                    self.tools.file_selection_anchor = None;
                }
                (KeyCode::Up | KeyCode::Down, KeyModifiers::NONE) => {
                    self.tools.file_selection_anchor = None;
                }
                _ => {}
            }
        }
        let Some(key) = self.keys.remap(key, false) else {
            return;
        };
        // A commit-detail link has explicit keyboard focus. Tab enters the
        // link list only while this preview is shown; normal previews keep
        // Tab's workspace-pane switching behavior.
        if self.session.focus == PaneFocus::Preview {
            let links = crate::view::commit_detail::file_link_count(self);
            if links > 0 {
                match key.code {
                    KeyCode::Tab if key.modifiers.is_empty() => {
                        self.preview_state.commit_link_focus = Some(
                            self.preview_state
                                .commit_link_focus
                                .map_or(0, |index| (index + 1) % links),
                        );
                        return;
                    }
                    KeyCode::BackTab
                        if key.modifiers.is_empty() || key.modifiers == KeyModifiers::SHIFT =>
                    {
                        match self.preview_state.commit_link_focus {
                            Some(0) | None => {
                                self.preview_state.commit_link_focus = None;
                                self.session.focus = PaneFocus::List;
                            }
                            Some(index) => self.preview_state.commit_link_focus = Some(index - 1),
                        }
                        return;
                    }
                    KeyCode::Enter if self.preview_state.commit_link_focus.is_some() => {
                        let index = self.preview_state.commit_link_focus.take().unwrap();
                        self.jump_commit_detail_file(index);
                        return;
                    }
                    _ => {}
                }
            } else {
                self.preview_state.commit_link_focus = None;
            }
            // Shift+arrows select exact rendered preview characters, including
            // Unicode and wrapped rows. A single physical Shift+Right selects
            // the first character; Ctrl+C reuses mouse selection's copy.
            if key.modifiers == KeyModifiers::SHIFT
                && matches!(
                    key.code,
                    KeyCode::Left
                        | KeyCode::Right
                        | KeyCode::Up
                        | KeyCode::Down
                        | KeyCode::Home
                        | KeyCode::End
                )
            {
                let scroll = self.preview_state.presentation.preview_scroll;
                if let Some(row) = self
                    .preview_state
                    .presentation
                    .selection
                    .keyboard_extend(key.code, scroll)
                {
                    let height = self.layout_state.geometry.preview_inner.height.max(1) as usize;
                    if row < scroll {
                        self.preview_state.presentation.preview_scroll = row;
                    } else if row >= scroll + height {
                        self.preview_state.presentation.preview_scroll =
                            row.saturating_sub(height - 1);
                        self.maybe_request_preview_page();
                    }
                }
                return;
            }
        }
        if !input_router::workspace_modifier_allowed(key) {
            return;
        }
        match key.code {
            KeyCode::Up | KeyCode::Down
                if key.modifiers == KeyModifiers::ALT
                    && self.session.focus == PaneFocus::Preview =>
            {
                self.jump_overview_marker(key.code == KeyCode::Down);
            }
            KeyCode::F(1) => {
                if self.in_git_sidebar() {
                    self.leave_git_sidebar();
                }
                self.set_sidebar_visible(true);
            }
            KeyCode::F(2) => {
                if !self.in_git_sidebar() {
                    self.enter_git_sidebar();
                }
                self.set_sidebar_visible(true);
            }
            KeyCode::Char('b' | 'B') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.set_sidebar_visible(!self.layout_state.sidebar_visible());
            }
            KeyCode::Left
                if key
                    .modifiers
                    .contains(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                self.layout_state.adjust_sidebar(-2);
            }
            KeyCode::Right
                if key
                    .modifiers
                    .contains(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                self.layout_state.adjust_sidebar(2);
            }
            KeyCode::F(3) => {
                if self.markdown_available() {
                    self.open_preview_editor();
                }
            }
            KeyCode::F(6) => self.open_blame_popup(),
            KeyCode::F(7) if self.session.focus == PaneFocus::Preview => {
                if !self.close_inline_peek() {
                    self.toggle_inline_peek();
                }
            }
            KeyCode::Char('p') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.open_tools(tools::PanelKind::Files)
            }
            KeyCode::Char('f' | 'F') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                if key.modifiers.contains(KeyModifiers::SHIFT) {
                    self.open_tools(tools::PanelKind::Content);
                } else if self.session.focus == PaneFocus::Preview
                    && matches!(self.preview_state.preview_mode, PreviewMode::Diff)
                {
                    self.open_diff_find();
                } else if !self.in_git_sidebar()
                    && matches!(self.preview_state.preview_mode, PreviewMode::File)
                    && self
                        .preview_state
                        .preview
                        .as_ref()
                        .is_some_and(|p| matches!(p.content, PreviewContent::Text { .. }))
                {
                    self.open_file_find();
                } else {
                    self.open_tools(tools::PanelKind::Content);
                }
            }
            KeyCode::Char('k') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.open_tools(tools::PanelKind::Commands)
            }
            KeyCode::Char('v') if self.sidebar_focused() => self.toggle_mark(),
            KeyCode::Char('V') if self.sidebar_focused() => {
                self.run_command(tools::Command::MarkAll)
            }
            KeyCode::Char('e') => {
                if self.session.focus == PaneFocus::Preview
                    && matches!(self.preview_state.preview_mode, PreviewMode::File)
                    && self.preview_state.preview.as_ref().is_some_and(|preview| {
                        matches!(preview.content, PreviewContent::Text { .. })
                    })
                {
                    self.open_preview_editor();
                } else if let Some(path) = self.editor_target() {
                    self.open_text_editor(path, self.preview_source_line());
                }
            }
            KeyCode::Char('E') => self.run_command(tools::Command::Editor),
            KeyCode::Char('o') if key.modifiers.contains(KeyModifiers::ALT) => {
                self.open_tools(tools::PanelKind::Workspaces)
            }
            KeyCode::Char('o') => self.open_selected_worktree_file(),
            KeyCode::F(9) => self.open_tools(tools::PanelKind::Settings),
            KeyCode::Char('H') => self.run_command(tools::Command::FileHistory),
            KeyCode::Char('L') => self.run_command(tools::Command::History),
            KeyCode::Char('G') => self.show_history(),
            KeyCode::Char('I') => self.run_command(tools::Command::Lines),
            KeyCode::Char('F') => self.run_command(tools::Command::Filters),
            KeyCode::Char('B') => self.run_command(tools::Command::Branches),
            KeyCode::Char('Z') => self.run_command(tools::Command::Stashes),
            KeyCode::Char('S') => self.run_command(tools::Command::Sync),
            KeyCode::Char('W') => self.run_command(tools::Command::Worktrees),
            KeyCode::Char('x') => self.run_command(tools::Command::Discard),
            KeyCode::Delete => self.run_command(tools::Command::Delete),
            KeyCode::F(5) => {
                self.session.help_open = true;
                self.session.help_reference = false;
                self.session.help_scroll = 0;
            }
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                if self.session.focus == PaneFocus::Preview
                    && self.preview_state.presentation.selection.active()
                {
                    self.copy_preview_selection();
                } else {
                    self.session.status = "Use Ctrl+Q to quit · Ctrl-C does not exit Forge".into();
                }
            }
            KeyCode::Esc => self.handle_workspace_escape(),
            KeyCode::Char('c') => self.open_commit(),
            KeyCode::Char('s') if self.in_git_sidebar() => {
                if self.session.focus == PaneFocus::Preview {
                    self.request_hunk_write(true);
                } else {
                    self.batch_stage(true);
                }
            }
            KeyCode::Char('u') if self.in_git_sidebar() => {
                if self.session.focus == PaneFocus::Preview {
                    self.request_hunk_write(false);
                } else {
                    self.batch_stage(false);
                }
            }
            KeyCode::Char('n')
                if self.session.focus == PaneFocus::Preview
                    && matches!(self.preview_state.preview_mode, PreviewMode::Diff)
                    && !self.preview_state.preview_loading =>
            {
                self.move_hunk(1);
            }
            KeyCode::Char('N')
                if self.session.focus == PaneFocus::Preview
                    && matches!(self.preview_state.preview_mode, PreviewMode::Diff)
                    && !self.preview_state.preview_loading =>
            {
                self.move_hunk(-1);
            }
            KeyCode::Char('p') if self.git_sync_shortcut_enabled() => self.request_pull(),
            KeyCode::Char('P') if self.git_sync_shortcut_enabled() => self.request_push(),
            KeyCode::Char('d') if self.in_git_sidebar() && self.sidebar_focused() => {
                self.request_diff_for_scm_selection();
                self.session.focus = PaneFocus::Preview;
            }
            KeyCode::Char('d') => {
                self.diff_selected_file();
            }
            KeyCode::Char('j') | KeyCode::Down => match self.session.focus {
                PaneFocus::Preview => self.scroll_preview(1),
                PaneFocus::List | PaneFocus::Staging if self.in_git_sidebar() => {
                    self.session.focus = PaneFocus::List;
                    self.move_scm(1);
                }
                _ => {
                    self.session.focus = PaneFocus::List;
                    self.move_sel(1);
                }
            },
            KeyCode::Char('k') | KeyCode::Up => match self.session.focus {
                PaneFocus::Preview => self.scroll_preview(-1),
                PaneFocus::List | PaneFocus::Staging if self.in_git_sidebar() => {
                    self.session.focus = PaneFocus::List;
                    self.move_scm(-1);
                }
                _ => {
                    self.session.focus = PaneFocus::List;
                    self.move_sel(-1);
                }
            },
            KeyCode::Char(' ') => {
                if matches!(self.session.focus, PaneFocus::List | PaneFocus::Staging)
                    && self.in_git_sidebar()
                {
                    self.toggle_scm_expand_at(self.scm.scm_selected);
                } else if matches!(self.session.focus, PaneFocus::List) && !self.in_git_sidebar() {
                    self.toggle_expand_at(self.files.selected);
                }
            }
            KeyCode::Enter | KeyCode::Char('l') | KeyCode::Right if self.sidebar_focused() => {
                if self.in_git_sidebar() {
                    self.scm_open_or_expand();
                } else {
                    self.open_selected();
                }
            }
            KeyCode::Left | KeyCode::Right | KeyCode::Home | KeyCode::End
                if key.modifiers.contains(KeyModifiers::ALT)
                    && self.session.focus == PaneFocus::Preview
                    && !self.config.wrap_code
                    && matches!(
                        self.preview_state.preview_mode,
                        PreviewMode::File | PreviewMode::Diff
                    ) =>
            {
                let max_x = self
                    .preview_state
                    .max_horizontal_offset(self.layout_state.geometry.preview_inner.width);
                let previous_x = self.preview_state.presentation.preview_scroll_x;
                let offset = &mut self.preview_state.presentation.preview_scroll_x;
                *offset = match key.code {
                    KeyCode::Left => offset.saturating_sub(8),
                    KeyCode::Right => offset.saturating_add(8).min(max_x),
                    KeyCode::Home => 0,
                    KeyCode::End => max_x,
                    _ => *offset,
                };
                if previous_x != *offset {
                    // Old visual selection coordinates refer to a different horizontal window.
                    self.preview_state.presentation.selection.clear();
                }
            }
            KeyCode::Char('h') | KeyCode::Backspace | KeyCode::Left => {
                if matches!(self.session.focus, PaneFocus::Preview) {
                    // A collapsed sidebar must be made visible before it can
                    // receive keyboard focus.
                    self.set_sidebar_visible(true);
                } else if self.in_git_sidebar() {
                    self.scm_tree_back();
                } else {
                    self.tree_back();
                }
            }
            KeyCode::Char('r' | 'R') if key.modifiers == KeyModifiers::CONTROL => {
                self.request_list();
                self.request_status();
                if self.in_git_sidebar() && self.history.expanded() {
                    self.request_history();
                }
            }
            KeyCode::Tab | KeyCode::BackTab => {
                self.preview_state.commit_link_focus = None;
                // A collapsed Sidebar must not receive invisible keyboard focus.
                if self.layout_state.sidebar_visible() {
                    self.session.focus = match self.session.focus {
                        PaneFocus::List | PaneFocus::Staging => PaneFocus::Preview,
                        PaneFocus::Preview => PaneFocus::List,
                    };
                } else {
                    self.session.focus = PaneFocus::Preview;
                }
            }
            KeyCode::Home => {
                if self.session.focus == PaneFocus::Preview {
                    self.preview_state.presentation.preview_scroll = 0;
                } else {
                    self.session.focus = PaneFocus::List;
                    if self.in_git_sidebar() {
                        self.scm.select_by_user(0);
                        self.request_diff_for_scm_selection();
                    } else {
                        self.navigation.cancel_reveal();
                        self.files.follow_selection = true;
                        self.files.selected = 0;
                        self.request_preview_for_selection();
                    }
                }
            }
            KeyCode::End => {
                if self.session.focus == PaneFocus::Preview {
                    self.preview_state.presentation.preview_scroll = self
                        .preview_total_lines()
                        .saturating_sub(self.layout_state.geometry.preview_inner.height as usize);
                    self.maybe_request_preview_page();
                } else {
                    self.session.focus = PaneFocus::List;
                    if self.in_git_sidebar() {
                        self.scm
                            .select_by_user(self.scm_rows().len().saturating_sub(1));
                        self.request_diff_for_scm_selection();
                        self.maybe_page_history();
                    } else {
                        self.navigation.cancel_reveal();
                        self.files.follow_selection = true;
                        self.files.selected = self.files.visible.len().saturating_sub(1);
                        self.request_preview_for_selection();
                    }
                }
            }
            KeyCode::PageDown | KeyCode::PageUp => {
                let sign = if key.code == KeyCode::PageDown { 1 } else { -1 };
                match self.session.focus {
                    PaneFocus::Preview => {
                        let page = self
                            .layout_state
                            .geometry
                            .preview_inner
                            .height
                            .saturating_sub(2)
                            .max(1) as isize;
                        self.scroll_preview(sign * page);
                    }
                    PaneFocus::List | PaneFocus::Staging if self.in_git_sidebar() => {
                        let geometry = &self.layout_state.geometry;
                        let area = if self.scm.scm_selected
                            >= Self::git_history_start(&self.scm_rows())
                            && geometry.git_history_body.height > 0
                        {
                            geometry.git_history_body
                        } else {
                            geometry.list_inner
                        };
                        let page = area.height.saturating_sub(2).max(1) as isize;
                        self.move_scm(sign * page);
                    }
                    _ => {
                        let page = self
                            .layout_state
                            .geometry
                            .list_inner
                            .height
                            .saturating_sub(2)
                            .max(1) as isize;
                        self.move_sel(sign * page);
                    }
                }
            }
            _ => {}
        }
    }

    fn handle_help_mouse(&mut self, mouse: MouseEvent) {
        let point = ratatui::layout::Position::new(mouse.column, mouse.row);
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                let inside = self.session.help_area.contains(point);
                if self.session.help_close_rect.contains(point) || !inside {
                    self.handle_help_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
                } else if self.session.help_overview_rect.contains(point) {
                    self.session.help_reference = false;
                    self.session.help_scroll = 0;
                } else if self.session.help_reference_rect.contains(point) {
                    self.session.help_reference = true;
                    self.session.help_scroll = 0;
                }
            }
            MouseEventKind::ScrollDown => self.scroll_help(3),
            MouseEventKind::ScrollUp => self.scroll_help(-3),
            _ => {}
        }
    }

    pub(super) fn pointer_capture(&self) -> Option<input_router::PointerCapture> {
        input_router::PointerCapture::resolve(
            self.layout_state.splitter.captured(),
            self.terminals
                .active
                .as_ref()
                .is_some_and(|t| t.is_visible() && t.captures_left_drag()),
            self.scrollbar_drag.is_some(),
            self.preview_state.presentation.selection.is_dragging(),
            self.session.activity_pressed.is_some(),
        )
    }

    pub(super) fn cancel_pointer_capture(&mut self) {
        self.layout_state.splitter.cancel();
        self.scrollbar_drag = None;
        self.preview_state.presentation.selection.end_drag();
        self.session.activity_pressed = None;
        if let Some(term) = &mut self.terminals.active {
            if term.captures_left_drag() {
                term.cancel_pointer_capture();
            }
        }
    }

    fn captured_preview_mouse(&mut self, mouse: MouseEvent) {
        let release = matches!(mouse.kind, MouseEventKind::Up(MouseButton::Left));
        self.preview_state.presentation.selection.move_to(
            self.layout_state.geometry.preview_inner,
            self.preview_state.presentation.preview_scroll,
            mouse.column,
            mouse.row,
            release,
        );
        if !release
            && self
                .preview_state
                .presentation
                .selection
                .scroll_edge(self.layout_state.geometry.preview_inner)
                .is_some()
        {
            self.selection_scroll_notify.notify_one();
        }
        if release && self.preview_state.presentation.selection.active() {
            self.session.status = "Preview selection ready · Ctrl-C Copy · Esc Clear".into();
        }
    }

    fn preview_selection_scroll_edge(&self) -> Option<(u16, u16, isize)> {
        if self.modal_open() || self.agent_desktop() {
            return None;
        }
        let area = self.layout_state.geometry.preview_inner;
        let edge = self
            .preview_state
            .presentation
            .selection
            .scroll_edge(area)?;
        let scroll = self.preview_state.presentation.preview_scroll;
        let max_scroll = self
            .preview_total_lines()
            .saturating_sub(area.height as usize);
        match edge.2 {
            -1 if scroll > 0 => Some(edge),
            1 if scroll < max_scroll => Some(edge),
            _ => None,
        }
    }

    pub(super) fn selection_autoscroll_active(&self) -> bool {
        self.editor_selection_autoscroll_active()
            || self.preview_selection_scroll_edge().is_some()
            || (!self.modal_open()
                && self
                    .terminals
                    .active
                    .as_ref()
                    .is_some_and(|term| term.selection_autoscroll_active()))
    }

    pub(super) fn tick_selection_autoscroll(&mut self) {
        if self.editor_selection_autoscroll_active() {
            self.tick_editor_selection_autoscroll();
        } else if let Some((x, y, direction)) = self.preview_selection_scroll_edge() {
            self.scroll_preview(direction);
            self.preview_state.presentation.selection.move_to(
                self.layout_state.geometry.preview_inner,
                self.preview_state.presentation.preview_scroll,
                x,
                y,
                false,
            );
        } else if !self.modal_open() {
            if let Some(term) = &mut self.terminals.active {
                term.tick_selection_autoscroll();
            }
        }
    }

    /// Deliver continuation events before fresh hit testing. A drag/release
    /// is never routed by the pane under the current pointer.
    fn route_captured_mouse(&mut self, mouse: MouseEvent, modal: bool) -> bool {
        use input_router::PointerCapture::*;
        let Some(owner) = self.pointer_capture() else {
            return false;
        };
        if modal || matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
            self.cancel_pointer_capture();
            return false;
        }
        let continuation = matches!(
            mouse.kind,
            MouseEventKind::Drag(MouseButton::Left) | MouseEventKind::Up(MouseButton::Left)
        );
        match owner {
            Splitter => false, // Existing splitter handler owns its gesture.
            Terminal => {
                if continuation
                    || matches!(
                        mouse.kind,
                        MouseEventKind::ScrollUp | MouseEventKind::ScrollDown
                    ) && self
                        .terminals
                        .active
                        .as_ref()
                        .is_some_and(|t| t.captures_host_selection())
                {
                    if let Some(term) = &mut self.terminals.active {
                        let result = term.mouse(mouse);
                        if term.selection_autoscroll_active() {
                            self.selection_scroll_notify.notify_one();
                        }
                        match result {
                            Ok(Some(text)) if !text.is_empty() => self.copy_terminal_text(&text),
                            Err(error) => self.session.status = format!("Terminal mouse: {error}"),
                            _ => {}
                        }
                    }
                    true
                } else {
                    false
                }
            }
            Scrollbar if continuation => self.handle_scrollbar_mouse(mouse),
            PreviewSelection if continuation => {
                self.captured_preview_mouse(mouse);
                true
            }
            _ => false, // Activity release/drag handled by its click policy.
        }
    }

    fn handle_splitter_mouse(&mut self, mouse: MouseEvent, modal: bool) -> bool {
        let sidebar_visible = self.layout_state.sidebar_visible() || self.agent_desktop();
        let splitter_gesture = self.layout_state.splitter.mouse(
            mouse,
            &self.layout_state.geometry,
            sidebar_visible,
            modal,
        );
        match splitter_gesture {
            SplitterGesture::Started => {
                self.session.activity_pressed = None;
                true
            }
            SplitterGesture::Moved(SplitterAxis::GitHistory, row)
            | SplitterGesture::Released(SplitterAxis::GitHistory, row) => {
                let area = self.layout_state.geometry.list;
                let available = area.height.saturating_sub(2).max(1);
                self.scm.changes_percent = ((u32::from(row.saturating_sub(area.y)) * 100
                    / u32::from(available))
                .clamp(10, 90)) as u16;
                true
            }
            SplitterGesture::Moved(SplitterAxis::Horizontal, row)
            | SplitterGesture::Released(SplitterAxis::Horizontal, row) => {
                self.layout_state.resize_terminal_at(row);
                true
            }
            SplitterGesture::Moved(SplitterAxis::TerminalVertical, column)
            | SplitterGesture::Released(SplitterAxis::TerminalVertical, column) => {
                self.layout_state.resize_terminal_width_at(column);
                true
            }
            SplitterGesture::Moved(SplitterAxis::Vertical, column)
            | SplitterGesture::Released(SplitterAxis::Vertical, column) => {
                if self.agent_desktop() {
                    self.layout_state.resize_agent_sidebar_at(column);
                    if matches!(splitter_gesture, SplitterGesture::Released(..)) {
                        self.save_workspace_state();
                    }
                } else {
                    self.layout_state.resize_sidebar_at(column);
                }
                true
            }
            SplitterGesture::None => false,
        }
    }

    pub(super) fn handle_mouse(&mut self, mouse: MouseEvent) {
        // Confirmation owns the entire surface, including its backdrop.
        // Do this before hover, drag continuation or PTY hit testing.
        if self.modal_owner() == Some(input_router::KeyOwner::Tools)
            && self
                .tools
                .panel
                .as_ref()
                .is_some_and(|p| matches!(p.kind, tools::PanelKind::Confirm(_)))
        {
            self.cancel_pointer_capture();
            self.cancel_tab_drag();
            self.handle_tools_mouse(mouse);
            return;
        }
        let point = ratatui::layout::Position::new(mouse.column, mouse.row);
        self.scrollbar_pointer = Some(point);
        if mouse.kind == MouseEventKind::Down(MouseButton::Left)
            && self.notifications_visible()
            && self.pointer_capture().is_none()
        {
            if let Some(action) = self.session.toasts.action_at(point) {
                match action {
                    forge_ui::ToastAction::Dismiss(id) => self.session.toasts.dismiss(id),
                    forge_ui::ToastAction::Copy(text) => {
                        self.session.status = match host_clipboard::copy_text(&text) {
                            host_clipboard::CopyOutcome::Native => "Notification copied".into(),
                            host_clipboard::CopyOutcome::Osc52 => {
                                "Notification copied via terminal (OSC 52)".into()
                            }
                            host_clipboard::CopyOutcome::Unavailable => {
                                "Clipboard unavailable".into()
                            }
                        };
                    }
                    forge_ui::ToastAction::Background => {}
                }
                return;
            }
        }
        // Inline editors are not modal surfaces for status-bar actions.
        if self.layout_state.geometry.git_sync_status.contains(point)
            && (self.modal_owner().is_none()
                || (self.editing.in_preview
                    && self.modal_owner() == Some(input_router::KeyOwner::Editor)
                    && !self.editing.exit_confirmation()))
        {
            match mouse.kind {
                MouseEventKind::Down(MouseButton::Left) => {
                    self.request_remote_sync();
                    return;
                }
                MouseEventKind::Down(MouseButton::Right) => {
                    self.open_remote_sync_menu(mouse.column, mouse.row);
                    return;
                }
                _ => {}
            }
        }
        // An inline editor owns typing, not the entire window. Release its
        // focus for navigation clicks, while retaining drag/release ownership.
        if self.editing.in_preview && !self.navigation_modal_open() {
            let nav_hit = self.layout_state.geometry.list.contains(point)
                || self
                    .workspace_tab_hits
                    .action_at(mouse.column, mouse.row)
                    .is_some()
                || self
                    .desktop_hits
                    .action_at(mouse.column, mouse.row)
                    .is_some()
                || self.menu_hits.action_at(mouse.column, mouse.row).is_some()
                || self
                    .activity_hits
                    .action_at(mouse.column, mouse.row)
                    .is_some();
            if nav_hit
                && matches!(
                    mouse.kind,
                    MouseEventKind::Down(_) | MouseEventKind::ScrollUp | MouseEventKind::ScrollDown
                )
            {
                self.session.focus = PaneFocus::List;
            } else if self.layout_state.geometry.preview.contains(point)
                && self.modal_owner().is_none()
                && matches!(
                    mouse.kind,
                    MouseEventKind::Down(MouseButton::Left)
                        | MouseEventKind::ScrollUp
                        | MouseEventKind::ScrollDown
                        | MouseEventKind::ScrollLeft
                        | MouseEventKind::ScrollRight
                )
            {
                if mouse.kind == MouseEventKind::Down(MouseButton::Left) {
                    self.session.focus = PaneFocus::Preview;
                }
                self.handle_editor_mouse(mouse);
                return;
            }
        }
        // A captured divider must win over sidebar rows and PTY mouse input,
        // including a release outside the splitter itself.
        if self.layout_state.splitter.captured() {
            if self.modal_open() || matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
                self.cancel_pointer_capture();
            } else if self.handle_splitter_mouse(mouse, false) {
                return;
            }
        }
        if matches!(mouse.kind, MouseEventKind::Moved) {
            if let Some(pressed) = self.session.activity_pressed {
                if self.activity_hits.action_at(mouse.column, mouse.row) != Some(pressed) {
                    self.session.activity_pressed = None;
                }
            }
            // A pointer move is presentation-only. Never let Hover events
            // reach the generic click/drag/selection router: after repeated
            // Esc the cursor moving must not silently switch pane or Activity.
            self.desktop_hits.hover_at(mouse.column, mouse.row);
            self.menu_hits.hover_at(mouse.column, mouse.row);
            self.agent_hits.hover_at(mouse.column, mouse.row);
            self.workspace_tab_hits.hover_at(mouse.column, mouse.row);
            self.terminal_tab_hits.hover_at(mouse.column, mouse.row);
            self.activity_hits.hover_at(mouse.column, mouse.row);
            self.commit_file_links.hover_at(mouse.column, mouse.row);
            if let Some(menu) = self.session.context_menu.as_mut() {
                menu.hover_at(mouse.column, mouse.row);
            }
            if self
                .tools
                .panel
                .as_ref()
                .is_some_and(|panel| panel.is_menu_dropdown())
            {
                self.handle_tools_mouse(mouse);
                return;
            }
            // Preserve xterm mouse-tracking for an embedded PTY, but it owns
            // its own focus; motion alone cannot focus it or the workspace.
            let modal = self.modal_open();
            let sidebar_visible = self.layout_state.sidebar_visible() || self.agent_desktop();
            self.layout_state.splitter.hover(
                &self.layout_state.geometry,
                sidebar_visible,
                point,
                modal,
            );
            if !modal {
                if let Some(term) = &mut self.terminals.active {
                    if term.is_visible() && term.area.contains(point) {
                        match term.mouse(mouse) {
                            Ok(Some(text)) if !text.is_empty() => self.copy_terminal_text(&text),
                            Err(error) => self.session.status = format!("Terminal mouse: {error}"),
                            _ => {}
                        }
                    }
                }
            }
            return;
        }
        let modal = self.modal_open();
        // Keep preview drag/release ownership even over menu and tab strips.
        if self.preview_state.presentation.selection.is_dragging()
            && matches!(
                mouse.kind,
                MouseEventKind::Drag(MouseButton::Left) | MouseEventKind::Up(MouseButton::Left)
            )
        {
            if modal {
                self.preview_state.presentation.selection.end_drag();
            } else {
                self.captured_preview_mouse(mouse);
                return;
            }
        }
        if self.agent_desktop() && self.continue_tab_drag(mouse, modal) {
            return;
        }
        if !modal {
            if let Some(menu) = self.menu_hits.action_at(mouse.column, mouse.row) {
                if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
                    self.cancel_pointer_capture();
                    self.open_command_menu(menu);
                }
                return;
            }
            if self.agent_desktop() {
                if self.group_chat_mouse(mouse) {
                    return;
                }
                if self.desktop.agent_list_area.contains(point) {
                    match mouse.kind {
                        MouseEventKind::ScrollUp => {
                            self.scroll_agent_list(-3);
                            return;
                        }
                        MouseEventKind::ScrollDown => {
                            self.scroll_agent_list(3);
                            return;
                        }
                        _ => {}
                    }
                }
                if let Some(action) = self.agent_hits.action_at(mouse.column, mouse.row) {
                    if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
                        if let desktop::AgentAction::Group(id) = action {
                            self.begin_agent_group_drag(id, mouse);
                            return;
                        }
                        self.handle_agent_action(action);
                        if let desktop::AgentAction::Select(id) = action {
                            self.begin_tab_drag(tab_group::TabKey::Terminal(id), mouse);
                        }
                    } else if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Right)) {
                        let action = match action {
                            desktop::AgentAction::ToggleGroup(id) => {
                                desktop::AgentAction::Group(id)
                            }
                            other => other,
                        };
                        self.open_agent_context(action, mouse.column, mouse.row);
                    } else if let (
                        MouseEventKind::Down(MouseButton::Middle),
                        desktop::AgentAction::Select(id),
                    ) = (mouse.kind, action)
                    {
                        self.close_terminal_tab_by_id(id);
                    }
                    return;
                }
            }
            if let Some(target) = self.desktop_hits.action_at(mouse.column, mouse.row) {
                if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
                    if target == desktop::Desktop::Agent {
                        self.enter_agent_desktop(false);
                    } else {
                        self.switch_desktop(target);
                    }
                }
                return;
            }
        }
        if self.continue_tab_drag(mouse, modal) {
            return;
        }
        if !modal && self.inline_selection_continuation(mouse) {
            return;
        }
        if self.route_captured_mouse(mouse, modal) {
            return;
        }
        if self.modal_owner() == Some(input_router::KeyOwner::Help) {
            self.terminal_tab_hits.clear_hover();
            self.handle_help_mouse(mouse);
            return;
        }
        // Input ownership must follow the clicked pane, not visibility of
        // the embedded terminal. Popups always take priority over the PTY.
        // Both dividers share one pointer-capturing splitter component.
        // It owns a gesture until release (including outside the hit region)
        // and prevents accidental file clicks or PTY mouse injection.
        if self.handle_splitter_mouse(mouse, modal) {
            return;
        }
        // Activity Bar is a click target, never an on-press navigation target.
        // A stray press reported during mouse movement must not switch Files/Git.
        // Only release on the same control commits an action; dragging cancels.
        if !modal {
            match mouse.kind {
                MouseEventKind::Down(MouseButton::Left) => {
                    self.session.activity_pressed =
                        self.activity_hits.action_at(mouse.column, mouse.row);
                    if self.session.activity_pressed.is_some() {
                        return;
                    }
                }
                MouseEventKind::Up(MouseButton::Left) => {
                    if let Some(pressed) = self.session.activity_pressed.take() {
                        if self.activity_hits.action_at(mouse.column, mouse.row) == Some(pressed) {
                            if pressed != ActivityAction::Terminal {
                                self.focus_workspace_input();
                            }
                            self.activity_action(pressed);
                        }
                        return;
                    }
                }
                MouseEventKind::Drag(MouseButton::Left)
                | MouseEventKind::ScrollUp
                | MouseEventKind::ScrollDown
                    if self.session.activity_pressed.take().is_some() =>
                {
                    return;
                }
                _ => {}
            }
        } else {
            self.session.activity_pressed = None;
        }
        if !modal {
            if let Some(action) = self.workspace_tab_hits.action_at(mouse.column, mouse.row) {
                if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
                    match action {
                        workspace_tabs::TabAction::Activate(id) => {
                            self.begin_tab_drag(tab_group::TabKey::Document(id), mouse)
                        }
                        workspace_tabs::TabAction::ActivateTerminal(id) => {
                            self.begin_tab_drag(tab_group::TabKey::Terminal(id), mouse)
                        }
                        _ => {}
                    }
                    self.handle_workspace_tab_action(action);
                } else if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Middle)) {
                    let close = match action {
                        workspace_tabs::TabAction::Activate(id) => {
                            Some(workspace_tabs::TabAction::Close(id))
                        }
                        workspace_tabs::TabAction::ActivateTerminal(id) => {
                            Some(workspace_tabs::TabAction::CloseTerminal(id))
                        }
                        _ => None,
                    };
                    if let Some(close) = close {
                        self.handle_workspace_tab_action(close);
                    }
                }
                return;
            }
        }
        if !modal
            && self.detached_terminal_id().is_some()
            && matches!(mouse.kind, MouseEventKind::Down(_))
        {
            if let Some(id) = self.tab_interaction.terminal_at(point) {
                if self
                    .terminals
                    .active
                    .as_ref()
                    .is_none_or(|term| term.id != id || !term.is_visible() || !term.is_focused())
                {
                    self.activate_terminal_tab(id);
                }
            }
        }
        let terminal_hit = terminal_at(
            point,
            self.terminals
                .active
                .as_ref()
                .filter(|term| term.is_visible())
                .map(|term| term.area),
            self.terminal_tab_bar,
        );
        if !modal && matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
            if terminal_hit == TerminalHit::Outside
                && HitGeometry::new(&self.layout_state.geometry).workspace(point)
            {
                if self.preview_state.find.open
                    && self.layout_state.geometry.file_find_rect.contains(point)
                {
                    self.release_terminal_input();
                } else {
                    self.focus_workspace_input();
                }
            } else if terminal_hit == TerminalHit::Body {
                self.focus_terminal_input();
            }
        }
        // Route terminal mouse events to the child when it enabled tracking.
        // Otherwise scroll/drag select in the host and copy on release.
        // Shift always overrides child tracking for host text selection.
        if !modal && terminal_hit == TerminalHit::Body {
            // Ctrl+right-click is an explicit host action, not the child's
            // normal click or Ctrl+drag protocol. The menu makes the path
            // base explicit, especially for historical relative output.
            if mouse.kind == MouseEventKind::Down(MouseButton::Right)
                && mouse.modifiers == KeyModifiers::CONTROL
            {
                if let Some((path, line, _column)) = self
                    .terminals
                    .active
                    .as_ref()
                    .and_then(|term| term.location_at(mouse.column, mouse.row))
                {
                    self.open_terminal_location_menu(path, line, mouse.column, mouse.row);
                    return;
                }
                // No host target: preserve the existing native mouse route.
            }
            if let Some(term) = &mut self.terminals.active {
                match term.mouse(mouse) {
                    Ok(Some(text)) if !text.is_empty() => self.copy_terminal_text(&text),
                    Err(error) => self.session.status = format!("Terminal mouse: {error}"),
                    _ => {}
                }
                return;
            }
        }
        // The tab strip is part of Forge, not of the nested terminal's PTY.
        // Hit boxes are produced by the same frame renderer that paints them.
        if !modal && terminal_hit == TerminalHit::Tabs {
            let action = self.terminal_tab_hits.action_at(mouse.column, mouse.row);
            match mouse.kind {
                MouseEventKind::Down(MouseButton::Left) => {
                    if let Some(action) = action {
                        if let TerminalTabAction::Activate(id) = action {
                            self.begin_tab_drag(tab_group::TabKey::Terminal(id), mouse);
                        }
                        self.handle_terminal_tab_action(action);
                    }
                }
                MouseEventKind::Down(MouseButton::Middle) => {
                    if let Some(TerminalTabAction::Activate(id) | TerminalTabAction::Close(id)) =
                        action
                    {
                        self.close_terminal_tab_by_id(id);
                    }
                }
                MouseEventKind::ScrollUp => self.switch_terminal_tab(true),
                MouseEventKind::ScrollDown => self.switch_terminal_tab(false),
                _ => {}
            }
            return;
        }
        match self.modal_owner() {
            Some(input_router::KeyOwner::Commit | input_router::KeyOwner::Shortcuts) => return,
            Some(input_router::KeyOwner::Help) => {
                self.handle_help_mouse(mouse);
                return;
            }
            Some(input_router::KeyOwner::Blame) => {
                match mouse.kind {
                    MouseEventKind::ScrollDown => self.scroll_blame(3),
                    MouseEventKind::ScrollUp => self.scroll_blame(-3),
                    _ => {}
                }
                return;
            }
            Some(input_router::KeyOwner::Editor) => {
                self.handle_editor_mouse(mouse);
                return;
            }
            Some(input_router::KeyOwner::Tools) => {
                self.handle_tools_mouse(mouse);
                return;
            }
            _ => {}
        }
        if self.agent_desktop() && !self.modal_open() {
            return;
        }
        let col = mouse.column;
        let row = mouse.row;

        // Context menu: consume clicks while open.
        if let Some(menu) = self.session.context_menu.clone() {
            match mouse.kind {
                MouseEventKind::Down(MouseButton::Left)
                | MouseEventKind::Down(MouseButton::Right) => {
                    if menu.contains(col, row) {
                        if let Some((idx, action)) = self
                            .session
                            .context_menu
                            .as_ref()
                            .and_then(|m| m.action_at_row(col, row))
                        {
                            if let Some(m) = self.session.context_menu.as_mut() {
                                m.selected = idx;
                            }
                            let enabled = self
                                .session
                                .context_menu
                                .as_ref()
                                .and_then(|m| m.items.get(idx))
                                .map(|i| i.enabled)
                                .unwrap_or(false);
                            if enabled {
                                self.apply_context_action(action);
                            }
                        }
                    } else {
                        self.dismiss_menu();
                        // Fall through so a left click still selects underneath.
                        if matches!(
                            mouse.kind,
                            MouseEventKind::Down(MouseButton::Left | MouseButton::Right)
                        ) {
                            self.handle_mouse_content(mouse);
                        }
                    }
                }
                MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                    // Ignore wheel over menu / dismiss on wheel outside.
                    if !menu.contains(col, row) {
                        self.dismiss_menu();
                    }
                }
                _ => {}
            }
            return;
        }

        if self.preview_state.find.open {
            use crate::find_bar::Hit;
            if self.layout_state.geometry.file_find_rect.contains(point) {
                if mouse.kind == MouseEventKind::Down(MouseButton::Left) {
                    match self.preview_state.find.bar.hit(point) {
                        Some(Hit::Field { cell, .. }) => {
                            self.focus_find_input();
                            let find = &mut self.preview_state.find;
                            let at = crate::editor::byte_at_cell(&find.query, cell);
                            find.move_to(at, mouse.modifiers.contains(KeyModifiers::SHIFT));
                        }
                        Some(Hit::Action(action)) => self.apply_preview_find_action(action),
                        _ => {} // border, count, blank space, or a stale frame
                    }
                }
                return; // the overlay is opaque to clicks/scroll, not just paint
            }
            if mouse.kind == MouseEventKind::Down(MouseButton::Left) {
                self.blur_find_input();
            }
        }
        if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left))
            && !self.inline_popup_contains(mouse.column, mouse.row)
            && self
                .layout_state
                .geometry
                .preview_inner
                .contains(ratatui::layout::Position::new(mouse.column, mouse.row))
        {
            if let Some(path) = self.blame_path() {
                let scroll = self.preview_state.presentation.preview_scroll;
                let row = scroll
                    + mouse
                        .row
                        .saturating_sub(self.layout_state.geometry.preview_inner.y)
                        as usize;
                self.blame.cursor = Some((path, row, scroll));
            }
        }
        self.handle_mouse_content(mouse);
    }

    pub(super) fn handle_mouse_content(&mut self, mouse: MouseEvent) {
        let col = mouse.column;
        let row = mouse.row;
        if mouse.kind == MouseEventKind::Down(MouseButton::Right)
            && self
                .layout_state
                .geometry
                .git_sync_status
                .contains((col, row).into())
        {
            self.open_remote_sync_menu(col, row);
            return;
        }
        if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
            let point = ratatui::layout::Position::new(col, row);
            if let Some(file) = self.commit_file_links.action_at(col, row) {
                self.jump_commit_detail_file(file);
                return;
            }
            if let Some(hit) = HitGeometry::new(&self.layout_state.geometry).header(point) {
                match hit {
                    HeaderHit::Branches => self.run_command(tools::Command::Branches),
                    HeaderHit::Sync => self.request_remote_sync(),
                    HeaderHit::OpenFile => self.open_selected_worktree_file(),
                    HeaderHit::EditFile => self.open_preview_editor(),
                    HeaderHit::ExplainDiff => {
                        self.session.focus = PaneFocus::Preview;
                        self.launch_diff_explanation();
                    }
                    HeaderHit::ExplainHunk => {
                        if let Some(index) = self
                            .preview_state
                            .diff_hunk_at(self.layout_state.geometry.preview_inner, point)
                        {
                            self.preview_state.hunk_index = Some(index);
                            self.session.focus = PaneFocus::Preview;
                            self.launch_diff_explanation();
                        }
                    }
                    HeaderHit::MarkdownPreview => {
                        self.set_markdown_code(false);
                        self.session.focus = PaneFocus::Preview;
                    }
                    HeaderHit::MarkdownCode => self.open_preview_editor(),
                }
                return;
            }
        }
        if self.handle_scrollbar_mouse(mouse) {
            return;
        }
        let point = ratatui::layout::Position::new(col, row);
        let hit = HitGeometry::new(&self.layout_state.geometry).pane(point);
        let over_list = hit == PaneHit::List;
        let over_preview = hit == PaneHit::Preview;
        let git = self.in_git_sidebar();
        // The terminal is in mouse-capture mode, so native OS text selection
        // cannot work. Preview selection owns left drag events instead.
        let region = self.layout_state.geometry.preview_inner;
        if matches!(
            mouse.kind,
            MouseEventKind::Drag(MouseButton::Left) | MouseEventKind::Up(MouseButton::Left)
        ) && self.preview_state.presentation.selection.is_dragging()
        {
            self.captured_preview_mouse(mouse);
            return;
        }
        if self.config.show_overview_ruler
            && matches!(
                mouse.kind,
                MouseEventKind::Down(MouseButton::Left) | MouseEventKind::Drag(MouseButton::Left)
            )
        {
            if let Some((offset, height)) =
                HitGeometry::new(&self.layout_state.geometry).overview(point)
            {
                if let Some(target) = self.overview_click_target(offset, height) {
                    self.session.focus = PaneFocus::Preview;
                    self.preview_state.navigation.pending_overview_line = Some(target);
                    self.advance_overview_jump();
                }
                return;
            }
        }
        if self.inline_mouse(mouse) {
            return;
        }

        match mouse.kind {
            MouseEventKind::Down(MouseButton::Right) => {
                if over_preview && matches!(self.preview_state.preview_mode, PreviewMode::Diff) {
                    if mouse.modifiers == KeyModifiers::CONTROL {
                        self.open_live_diff_line(point);
                    } else {
                        self.preview_state.hunk_index = self
                            .preview_state
                            .diff_hunk_at(self.layout_state.geometry.preview_inner, point);
                        self.open_diff_context_menu(col, row);
                    }
                } else if over_list && git {
                    let rows = self.scm_rows();
                    if let Some(RowHit {
                        index: flat,
                        pinned: _,
                    }) = self.git_row_hit(point, &rows)
                    {
                        if let Some(ScmRow::Change { column, index, .. }) = rows.get(flat) {
                            self.open_staging_context_menu(*column, *index, col, row);
                        } else if let Some(ScmRow::Folder { .. }) = rows.get(flat) {
                            self.open_staging_folder_menu(flat, col, row);
                        } else if let Some(ScmRow::Section { .. }) = rows.get(flat) {
                            self.open_staging_section_menu(flat, col, row);
                        } else if matches!(
                            rows.get(flat),
                            Some(
                                ScmRow::HistorySection { .. }
                                    | ScmRow::Commit { .. }
                                    | ScmRow::CommitFolder { .. }
                                    | ScmRow::CommitFile { .. }
                            )
                        ) {
                            self.open_history_view_menu(col, row);
                        }
                    }
                } else if over_list {
                    if let Some(RowHit { index, pinned: _ }) = (ListHitGeometry {
                        area: self.layout_state.geometry.list_inner,
                        scroll: self.files.scroll,
                        sticky: &self.files.sticky_headers,
                        len: self.files.visible.len(),
                    })
                    .row(point)
                    {
                        self.open_file_context_menu(index, col, row);
                    } else {
                        self.open_file_root_menu(col, row);
                    }
                }
            }
            MouseEventKind::Down(MouseButton::Left) => {
                if over_list && git {
                    self.session.focus = PaneFocus::List;
                    let rows = self.scm_rows();
                    if let Some(RowHit {
                        index: flat,
                        pinned,
                    }) = self.git_row_hit(point, &rows)
                    {
                        let same = flat == self.scm.scm_selected;
                        self.scm.select_by_user(flat);
                        if pinned {
                            // Clicking a sticky title navigates to its real
                            // location; it must not collapse the subtree.
                            let split = Self::git_history_start(&rows);
                            if flat > split {
                                self.scm.history_scroll = flat - split - 1;
                            } else {
                                self.scm.scroll_scm = flat;
                            }
                            return;
                        }
                        match self.selected_scm_row() {
                            Some(ScmRow::Change { .. } | ScmRow::CommitFile { .. }) => {
                                let now = Instant::now();
                                let double = self.scm.last_scm_click.is_some_and(|(when, i)| {
                                    i == flat && now.duration_since(when) <= DOUBLE_CLICK
                                });
                                self.scm.last_scm_click =
                                    if double { None } else { Some((now, flat)) };
                                if double {
                                    if self.selected_scm_entry().is_some_and(|entry| {
                                        entry.status == forge_git::GitStatus::Conflicted
                                    }) {
                                        self.scm_open_or_expand();
                                    } else {
                                        self.open_selected_worktree_file();
                                    }
                                } else {
                                    self.request_diff_for_scm_selection();
                                }
                            }
                            Some(ScmRow::Folder { .. }) => {
                                // Like the Files tree, one click on a folder
                                // toggles it immediately. Previously a click
                                // on any other selected row only moved the
                                // highlight and required a second click.
                                self.toggle_scm_expand_at(flat);
                            }
                            Some(ScmRow::Commit { .. }) => {
                                self.request_diff_for_scm_selection();
                                if same {
                                    self.toggle_history_row(flat);
                                }
                            }
                            Some(ScmRow::CommitFolder { .. }) => {
                                // History directory nodes share the Git
                                // single-click expansion behavior.
                                self.toggle_history_row(flat);
                            }
                            Some(ScmRow::HistorySection { .. }) => {
                                if same {
                                    self.toggle_history_row(flat);
                                }
                            }
                            _ => {
                                self.preview_state.preview_mode = PreviewMode::Diff;
                                self.clear_diff_view();
                                self.preview_state.preview_loading = false;
                                self.services.jobs.cancel_key("git:diff");
                                self.preview_state.pending_diff = None;
                                self.session.status = "No changes selected".into();
                            }
                        }
                    }
                } else if over_list {
                    self.session.focus = PaneFocus::List;
                    self.navigation.cancel_reveal();
                    // Stay in Files when clicking the file tree.
                    if !matches!(self.session.activity, ActivityTab::Files) {
                        self.session.activity = ActivityTab::Files;
                        self.preview_state.preview_mode = PreviewMode::File;
                    }
                    if let Some(RowHit { index, pinned }) = (ListHitGeometry {
                        area: self.layout_state.geometry.list_inner,
                        scroll: self.files.scroll,
                        sticky: &self.files.sticky_headers,
                        len: self.files.visible.len(),
                    })
                    .row(point)
                    {
                        if mouse
                            .modifiers
                            .intersects(KeyModifiers::CONTROL | KeyModifiers::SHIFT)
                        {
                            let old = self.files.selected;
                            self.files.selected = index;
                            self.files.follow_selection = true;
                            self.files.last_list_click = None;
                            if mouse.modifiers.contains(KeyModifiers::SHIFT) {
                                self.mark_file_range(
                                    old,
                                    index,
                                    mouse.modifiers.contains(KeyModifiers::CONTROL),
                                );
                            } else {
                                if self.tools.marks.files.is_empty() && old != index {
                                    if let Some(previous) = self.files.visible.get(old) {
                                        self.tools.marks.files.insert(previous.entry.path.clone());
                                    }
                                }
                                self.tools.file_selection_anchor = self.current_path();
                                self.toggle_mark();
                            }
                            self.request_preview_for_selection();
                            return;
                        }
                        self.tools.file_selection_anchor =
                            self.files.visible.get(index).map(|r| r.entry.path.clone());
                        if pinned {
                            self.files.follow_selection = true;
                            self.files.selected = index;
                            self.files.scroll = index;
                            // Directory previews are intentionally unchanged.
                            return;
                        }
                        self.files.follow_selection = true;
                        let now = Instant::now();
                        let is_double = self
                            .files
                            .last_list_click
                            .map(|(t, i)| i == index && now.duration_since(t) <= DOUBLE_CLICK)
                            .unwrap_or(false);
                        self.files.last_list_click = Some((now, index));

                        let is_dir = self
                            .files
                            .visible
                            .get(index)
                            .is_some_and(|r| matches!(r.entry.kind, EntryKind::Directory));

                        // An untitled tab or a different pinned document may
                        // be shown while the same sidebar row remains selected.
                        let row_not_displayed = !is_dir
                            && self.files.visible.get(index).is_some_and(|r| {
                                self.workspace_document() != Some(r.entry.path.as_path())
                            });
                        if index != self.files.selected || row_not_displayed {
                            self.files.selected = index;
                            self.request_preview_for_selection();
                        }

                        if is_double {
                            if !is_dir {
                                self.pin_selected_file_tab();
                            }
                            self.files.last_list_click = None;
                        } else if is_dir {
                            self.toggle_expand_at(index);
                        }
                    }
                } else if over_preview {
                    self.session.focus = PaneFocus::Preview;
                    self.preview_state.presentation.selection.begin(
                        region,
                        self.preview_state.presentation.preview_scroll,
                        col,
                        row,
                    );
                }
            }
            // The wheel scrolls the hovered pane without taking keyboard focus.
            MouseEventKind::ScrollUp => {
                if over_list || (!over_preview && self.sidebar_focused()) {
                    if self.in_git_sidebar() {
                        self.wheel_scroll_git_at(-3, point);
                    } else {
                        self.wheel_scroll_files(-3);
                    }
                } else if over_preview || matches!(self.session.focus, PaneFocus::Preview) {
                    self.scroll_preview(-3);
                }
            }
            MouseEventKind::ScrollDown => {
                if over_list || (!over_preview && self.sidebar_focused()) {
                    if self.in_git_sidebar() {
                        self.wheel_scroll_git_at(3, point);
                    } else {
                        self.wheel_scroll_files(3);
                    }
                } else if over_preview || matches!(self.session.focus, PaneFocus::Preview) {
                    self.scroll_preview(3);
                }
            }
            _ => {}
        }
    }

    pub(super) fn wheel_scroll_files(&mut self, delta: isize) {
        if self.files.visible.is_empty() {
            return;
        }
        self.files.follow_selection = false;
        self.files.scroll = self
            .files
            .scroll
            .saturating_add_signed(delta)
            .min(self.files.visible.len() - 1);
    }

    fn git_history_start(rows: &[ScmRow]) -> usize {
        rows.iter()
            .position(|r| matches!(r, ScmRow::HistorySection { .. }))
            .unwrap_or(rows.len())
    }

    fn git_row_hit(&self, point: ratatui::layout::Position, rows: &[ScmRow]) -> Option<RowHit> {
        let geometry = &self.layout_state.geometry;
        let split = Self::git_history_start(rows);
        // Keep legacy synthetic geometry (unit tests and pre-render callers).
        if geometry.git_history_header.height == 0 {
            return ListHitGeometry {
                area: geometry.list_inner,
                scroll: self.scm.scroll_scm,
                sticky: &self.scm.sticky_headers,
                len: rows.len(),
            }
            .row(point);
        }
        if geometry.git_history_header.contains(point) {
            return Some(RowHit {
                index: split,
                pinned: false,
            });
        }
        if geometry.git_history_body.contains(point) {
            return ListHitGeometry {
                area: geometry.git_history_body,
                scroll: self.scm.history_scroll,
                sticky: &self.scm.history_sticky,
                len: rows.len().saturating_sub(split + 1),
            }
            .row(point)
            .map(|hit| RowHit {
                index: hit.index + split + 1,
                pinned: hit.pinned,
            });
        }
        ListHitGeometry {
            area: geometry.list_inner,
            scroll: self.scm.scroll_scm,
            sticky: &self.scm.sticky_headers,
            len: split,
        }
        .row(point)
    }

    fn wheel_scroll_git_at(&mut self, delta: isize, point: ratatui::layout::Position) {
        let rows = self.scm_rows();
        let split = Self::git_history_start(&rows);
        let geometry = &self.layout_state.geometry;
        let history = geometry.git_history_body.contains(point)
            || geometry.git_history_header.contains(point)
            || (!geometry.list.contains(point) && self.scm.scm_selected >= split);
        self.scm.follow_selection = false;
        if history {
            self.scm.history_scroll = self
                .scm
                .history_scroll
                .saturating_add_signed(delta)
                .min(rows.len().saturating_sub(split + 2));
        } else {
            self.scm.scroll_scm = self
                .scm
                .scroll_scm
                .saturating_add_signed(delta)
                .min(split.saturating_sub(1));
        }
    }

    pub(super) fn diff_selected_file(&mut self) {
        let Some(repo) = self.repo_root() else {
            self.session.status = "not a git repository".into();
            return;
        };
        let Some(entry) = self.selected_entry() else {
            return;
        };
        if matches!(entry.kind, EntryKind::Directory) {
            self.session.status = "select a file to diff".into();
            return;
        }
        let Ok(rel) = entry.path.strip_prefix(&repo) else {
            self.session.status = "file outside repository".into();
            return;
        };
        let rela = forge_model::path_to_rela(rel);
        let side = if let Some(snap) = self.scm.status() {
            if snap.unstaged.iter().any(|c| c.path == rela) {
                DiffSide::Unstaged
            } else if snap.staged.iter().any(|c| c.path == rela) {
                DiffSide::Staged
            } else {
                self.session.status = "This file has no Git changes".into();
                return;
            }
        } else {
            DiffSide::Unstaged
        };
        // A diff opened from Files is a preview submode, not an Activity
        // switch. Keep the selected file, tree expansion and scroll intact.
        // Esc closes this submode first, then returns focus to Files.
        self.close_file_find();
        self.request_diff(rela, side);
        self.session.focus = PaneFocus::Preview;
    }

    pub(super) fn copy_preview_selection(&mut self) {
        let Some(text) = self.preview_state.presentation.selection.selected_text() else {
            self.session.status =
                "Select preview text with Shift+Arrows or mouse drag first".into();
            return;
        };
        if text.is_empty() {
            self.session.status = "Select preview text first".into();
            return;
        }
        if text.len() > 256 * 1024 {
            self.session.status = "Selection exceeds 256 KiB; select a smaller region".into();
            return;
        }
        #[cfg(not(test))]
        {
            self.session.status = match host_clipboard::copy_text(&text) {
                host_clipboard::CopyOutcome::Native => {
                    format!("Copied {} characters to clipboard", text.chars().count())
                }
                host_clipboard::CopyOutcome::Osc52 => format!(
                    "Sent {} characters via terminal clipboard (OSC 52)",
                    text.chars().count()
                ),
                host_clipboard::CopyOutcome::Unavailable => {
                    "Clipboard unavailable in this terminal".into()
                }
            };
        }
        #[cfg(test)]
        {
            self.session.status = format!("Selected {} characters for copy", text.chars().count());
        }
    }

    pub(super) fn scrollbar(&self, target: ScrollbarTarget) -> Option<VerticalScrollbar> {
        match target {
            ScrollbarTarget::Preview => Some(VerticalScrollbar::new(
                self.layout_state.geometry.preview_scrollbar,
                self.preview_state.presentation.preview_scroll,
                self.preview_total_lines(),
            )),
            ScrollbarTarget::Sidebar => {
                let (first, total) = if self.in_git_sidebar() {
                    (
                        self.scm.scroll_scm,
                        Self::git_history_start(&self.scm_rows()),
                    )
                } else {
                    (self.files.scroll, self.files.visible.len())
                };
                Some(VerticalScrollbar::new(
                    self.layout_state.geometry.sidebar_scrollbar,
                    first,
                    total,
                ))
            }
            ScrollbarTarget::GitHistory => {
                let rows = self.scm_rows();
                Some(VerticalScrollbar::new(
                    self.layout_state.geometry.git_history_scrollbar,
                    self.scm.history_scroll,
                    rows.len()
                        .saturating_sub(Self::git_history_start(&rows) + 1),
                ))
            }
            ScrollbarTarget::PreviewHorizontal => None,
        }
    }

    pub(super) fn horizontal_scrollbar(&self) -> HorizontalScrollbar {
        let area = self.layout_state.geometry.preview_horizontal_scrollbar;
        HorizontalScrollbar::new(
            area,
            self.preview_state.presentation.preview_scroll_x,
            (area.width as usize).saturating_add(self.layout_state.geometry.preview_horizontal_max),
        )
    }

    pub(super) fn seek_scrollbar(
        &mut self,
        target: ScrollbarTarget,
        column: u16,
        row: u16,
        drag: ScrollbarDrag,
    ) {
        let scroll = match target {
            ScrollbarTarget::PreviewHorizontal => {
                self.horizontal_scrollbar().scroll_at(column, drag)
            }
            _ => self
                .scrollbar(target)
                .and_then(|bar| bar.scroll_at(row, drag)),
        };
        let Some(scroll) = scroll else { return };
        match target {
            ScrollbarTarget::PreviewHorizontal => {
                self.preview_state.presentation.preview_scroll_x = scroll;
                self.session.focus = PaneFocus::Preview;
            }
            ScrollbarTarget::Preview => {
                let old = self.preview_state.presentation.preview_scroll;
                self.preview_state.presentation.preview_scroll = scroll;
                self.session.focus = PaneFocus::Preview;
                if scroll > old {
                    self.maybe_request_preview_page();
                }
            }
            ScrollbarTarget::GitHistory => {
                self.scm.follow_selection = false;
                self.scm.history_scroll = scroll;
            }
            ScrollbarTarget::Sidebar => {
                self.session.focus = PaneFocus::List;
                if self.in_git_sidebar() {
                    self.scm.follow_selection = false;
                    self.scm.scroll_scm = scroll;
                } else {
                    self.files.follow_selection = false;
                    self.files.scroll = scroll;
                }
            }
        }
    }

    /// Capture drag across the whole TUI window, not just the original
    /// one-cell lane. Pointer movements outside the terminal window itself
    /// cannot be delivered by the terminal emulator.
    pub(super) fn handle_scrollbar_mouse(&mut self, mouse: MouseEvent) -> bool {
        if let Some((target, drag)) = self.scrollbar_drag {
            match mouse.kind {
                MouseEventKind::Drag(MouseButton::Left) => {
                    self.seek_scrollbar(target, mouse.column, mouse.row, drag);
                    return true;
                }
                MouseEventKind::Up(MouseButton::Left) => {
                    self.seek_scrollbar(target, mouse.column, mouse.row, drag);
                    self.scrollbar_drag = None;
                    return true;
                }
                MouseEventKind::Down(MouseButton::Left) => {
                    // Some terminals lose the Up event when the pointer exits
                    // their window. A new click begins a fresh interaction.
                    self.scrollbar_drag = None;
                }
                _ => {}
            }
        }
        if !matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
            return false;
        }
        // Reject non-scrollbar clicks using geometry before computing any
        // domain-dependent row counts or preview lengths.
        let point = ratatui::layout::Position::new(mouse.column, mouse.row);
        let candidates = HitGeometry::new(&self.layout_state.geometry).scrollbar_candidates(point);
        for target in candidates {
            let drag = match target {
                ScrollbarTarget::PreviewHorizontal => self
                    .horizontal_scrollbar()
                    .begin_drag(mouse.column, mouse.row),
                _ => self
                    .scrollbar(target)
                    .and_then(|bar| bar.begin_drag(mouse.column, mouse.row)),
            };
            if let Some(drag) = drag {
                self.scrollbar_drag = Some((target, drag));
                self.seek_scrollbar(target, mouse.column, mouse.row, drag);
                return true;
            }
        }
        false
    }

    pub(super) fn scroll_preview(&mut self, delta: isize) {
        let total = self.preview_total_lines();
        let viewport = self.layout_state.geometry.preview_inner.height as usize;
        let max_scroll = total.saturating_sub(viewport);
        let next = (self.preview_state.presentation.preview_scroll as isize)
            .saturating_add(delta)
            .clamp(0, max_scroll as isize) as usize;
        self.preview_state.presentation.preview_scroll = next;
        if delta > 0 {
            self.maybe_request_preview_page();
        }
    }

    pub(super) fn move_sel(&mut self, delta: isize) {
        self.navigation.cancel_reveal();
        if self.files.move_selection(delta) {
            self.request_preview_for_selection();
        }
    }

    pub(super) fn move_scm(&mut self, delta: isize) {
        let current = self.scm.scm_selected;
        let next = current
            .saturating_add_signed(delta)
            .min(self.scm_rows().len().saturating_sub(1));
        self.scm.select_by_user(next);
        if next != current {
            self.request_diff_for_scm_selection();
            self.maybe_page_history();
        }
    }

    /// Continue a compact-folder expansion through cached single-child
    /// directories. Missing listings are requested by request_missing_expanded
    /// and resumed on arrival; one click is enough even on a cold tree.
    pub(super) fn advance_compact_folder_expansion(&mut self) -> Option<PathBuf> {
        self.files.advance_compact_folder_expansion()
    }

    pub(super) fn toggle_expand_at(&mut self, index: usize) {
        self.files.follow_selection = true;
        let Some(row) = self.files.visible.get(index) else {
            return;
        };
        if !matches!(row.entry.kind, EntryKind::Directory) {
            return;
        }
        let path = row.entry.path.clone();
        let was_expanded = self.files.expanded.contains(&path);
        // A later listing must not continue an expansion the user canceled.
        self.files.cancel_compact_expansion();
        let target = if was_expanded {
            self.files.expanded.remove(&path);
            // Collapsing a compact row also clears any hidden descendants,
            // so the next expansion starts from a predictable state.
            self.files
                .expanded
                .retain(|entry| !entry.starts_with(&path));
            path.clone()
        } else {
            self.files.expanded.insert(path.clone());
            if !self.files.has_listing(&path) {
                self.request_dir(path.clone());
            }
            if self.config.compact_folders {
                self.files.begin_compact_expansion(path.clone());
                self.advance_compact_folder_expansion()
                    .unwrap_or(path.clone())
            } else {
                path.clone()
            }
        };
        self.rebuild_visible();
        self.request_missing_expanded();
        if let Some(i) = self
            .files
            .visible
            .iter()
            .position(|r| r.entry.path == target)
        {
            self.files.selected = i;
        }
        self.session.status = self.hint_bar();
        if matches!(self.preview_state.preview_mode, PreviewMode::File) {
            self.request_preview_for_selection();
        }
    }

    pub(super) fn open_selected(&mut self) {
        self.navigation.cancel_reveal();
        let Some(row) = self.files.visible.get(self.files.selected) else {
            return;
        };
        if matches!(row.entry.kind, EntryKind::Directory) {
            self.toggle_expand_at(self.files.selected);
            return;
        }
        self.session.status = format!("previewing {}", row.entry.name);
        self.request_preview_for_selection();
    }

    /// Left / h / Backspace: collapse an expanded directory or select its
    /// parent within the current workspace. The workspace root never changes
    /// as a side effect of tree navigation.
    pub(super) fn tree_back(&mut self) {
        self.navigation.cancel_reveal();
        self.files.follow_selection = true;
        let Some(row) = self.files.visible.get(self.files.selected).cloned() else {
            return;
        };
        if matches!(row.entry.kind, EntryKind::Directory) && row.expanded {
            self.toggle_expand_at(self.files.selected);
            return;
        }
        if row.depth > 0 {
            if let Some(parent_idx) = find_parent_row(&self.files.visible, self.files.selected) {
                self.files.selected = parent_idx;
                self.request_preview_for_selection();
            }
        }
        // depth == 0: no-op. Parent directory is outside the workspace.
    }
}

#[cfg(test)]
mod keyboard_navigation_tests {
    use super::*;
    use ratatui::layout::Rect;

    fn esc() -> KeyEvent {
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)
    }

    fn nested_files_tree() -> (tempfile::TempDir, App) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let folder = root.join("folder");
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("inside.txt"), "inside").unwrap();
        std::fs::write(root.join("top.txt"), "top").unwrap();
        let mut app = create_workspace_at(ColorMode::Ansi16, root.clone());
        app.files.pending_lists.clear();
        app.scm.pending_status = None;
        app.files.install_listing(
            root.clone(),
            vec![
                Entry {
                    id: forge_model::PathId(1),
                    name: "folder".into(),
                    path: folder.clone(),
                    kind: EntryKind::Directory,
                },
                Entry {
                    id: forge_model::PathId(2),
                    name: "top.txt".into(),
                    path: root.join("top.txt"),
                    kind: EntryKind::File,
                },
            ],
        );
        app.files.install_listing(
            folder.clone(),
            vec![Entry {
                id: forge_model::PathId(3),
                name: "inside.txt".into(),
                path: folder.clone().join("inside.txt"),
                kind: EntryKind::File,
            }],
        );
        app.files.expanded.insert(folder);
        app.rebuild_visible();
        (dir, app)
    }

    #[tokio::test]
    async fn left_h_and_backspace_stop_at_workspace_root() {
        let (dir, mut app) = nested_files_tree();
        let root = dir.path().to_path_buf();
        let file = root.join("top.txt");
        app.files.selected = app
            .files
            .visible
            .iter()
            .position(|row| row.entry.path == file)
            .unwrap();
        let original = app.files.selected;
        let original_rows = app.files.visible.clone();
        for code in [KeyCode::Left, KeyCode::Char('h'), KeyCode::Backspace] {
            for _ in 0..3 {
                app.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
                assert_eq!(app.files.root(), root, "{code:?} changed workspace root");
                assert_eq!(
                    app.files.selected, original,
                    "{code:?} moved top-level selection"
                );
                assert_eq!(
                    app.files.visible, original_rows,
                    "{code:?} rebuilt the file tree"
                );
            }
        }
    }

    #[tokio::test]
    async fn left_collapses_folder_and_selects_parent_without_rerooting() {
        let (dir, mut app) = nested_files_tree();
        let root = dir.path().to_path_buf();
        let folder = root.join("folder");
        let inner = folder.join("inside.txt");
        app.files.selected = app
            .files
            .visible
            .iter()
            .position(|row| row.entry.path == inner)
            .unwrap();
        app.handle_key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
        assert_eq!(app.files.visible[app.files.selected].entry.path, folder);
        assert!(app.files.expanded.contains(&folder));

        app.handle_key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
        assert!(!app.files.expanded.contains(&folder));
        assert_eq!(app.files.visible[app.files.selected].entry.path, folder);
        assert_eq!(app.files.root(), root);

        app.handle_key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
        assert_eq!(app.files.root(), root);
        assert_eq!(app.files.visible[app.files.selected].entry.path, folder);
    }

    #[tokio::test]
    async fn left_on_empty_tree_and_hidden_sidebar_never_changes_root() {
        let (dir, mut app) = nested_files_tree();
        let root = dir.path().to_path_buf();
        app.files.visible.clear();
        app.handle_key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
        assert_eq!(app.files.root(), root);
        assert!(app.files.visible.is_empty());

        app.session.focus = PaneFocus::Preview;
        app.layout_state.set_sidebar_visible(false);
        app.handle_key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
        assert_eq!(app.files.root(), root);
        assert!(app.layout_state.sidebar_visible());
        assert_eq!(app.session.focus, PaneFocus::List);
    }

    #[tokio::test]
    async fn files_diff_never_switches_activity_and_escape_unwinds_one_layer() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let git = |args: &[&str]| {
            let result = std::process::Command::new("git")
                .current_dir(root)
                .args(args)
                .output()
                .unwrap();
            assert!(
                result.status.success(),
                "git failed: {}",
                String::from_utf8_lossy(&result.stderr)
            );
        };
        git(&["init", "-q"]);
        git(&["config", "user.name", "Forge Test"]);
        git(&["config", "user.email", "esc@example.test"]);
        let path = root.join("one.txt");
        std::fs::write(
            &path,
            "original
",
        )
        .unwrap();
        git(&["add", "one.txt"]);
        git(&["commit", "-qm", "base"]);
        std::fs::write(
            &path,
            "original
changed
",
        )
        .unwrap();

        let mut app = create_workspace_at(ColorMode::Ansi16, root.to_path_buf());
        app.files.pending_lists.clear();
        app.scm.pending_status = None;
        app.files.install_listing(
            root.to_path_buf(),
            vec![Entry {
                id: forge_model::PathId(41),
                name: "one.txt".into(),
                path: path.clone(),
                kind: EntryKind::File,
            }],
        );
        app.rebuild_visible();
        app.scm
            .set_status(Some(app.services.git.status(root).unwrap()));

        app.handle_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE));
        assert_eq!(app.session.activity, ActivityTab::Files);
        assert_eq!(app.session.focus, PaneFocus::Preview);
        assert!(matches!(app.preview_state.preview_mode, PreviewMode::Diff));
        assert_eq!(app.files.selected, 0);

        tokio::time::timeout(Duration::from_secs(5), async {
            while app.preview_state.pending_diff.is_some() {
                app.poll_pending_diff();
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert!(
            app.preview_state.file_diff.is_some(),
            "Files diff should actually load"
        );

        app.handle_key(esc());
        assert_eq!(app.session.activity, ActivityTab::Files);
        assert_eq!(app.session.focus, PaneFocus::Preview);
        assert!(matches!(app.preview_state.preview_mode, PreviewMode::File));
        assert_eq!(app.files.root(), root);
        app.handle_key(esc());
        assert_eq!(
            app.session.focus,
            PaneFocus::Preview,
            "Esc must not change pane focus after dismissing Diff"
        );
        assert_eq!(app.session.activity, ActivityTab::Files);
        app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        assert_eq!(app.session.focus, PaneFocus::List);
        assert_eq!(app.files.visible[app.files.selected].entry.path, path);
    }

    #[tokio::test]
    async fn esc_closes_files_diff_before_returning_to_file_list() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = create_workspace_at(ColorMode::Ansi16, dir.path().to_path_buf());
        app.session.activity = ActivityTab::Files;
        app.session.focus = PaneFocus::Preview;
        app.layout_state.set_sidebar_visible(false);
        app.preview_state.preview_mode = PreviewMode::Diff;
        assert_eq!(
            app.workspace_escape(),
            input_router::WorkspaceEscape::CloseFileDiff
        );

        app.handle_key(esc());
        assert!(matches!(app.preview_state.preview_mode, PreviewMode::File));
        assert_eq!(app.session.focus, PaneFocus::Preview);
        assert!(
            !app.layout_state.sidebar_visible(),
            "first Esc only closes the diff"
        );

        app.handle_key(esc());
        assert_eq!(app.session.focus, PaneFocus::Preview);
        assert!(
            !app.layout_state.sidebar_visible(),
            "Esc must not expand the hidden sidebar"
        );

        // Ctrl+B explicitly restores and focuses the hidden sidebar.
        app.handle_key(KeyEvent::new(KeyCode::Char('b'), KeyModifiers::CONTROL));
        assert!(app.layout_state.sidebar_visible());
        assert_eq!(app.session.focus, PaneFocus::List);
        app.preview_state.preview_mode = PreviewMode::Diff;
        app.handle_key(esc());
        assert!(
            matches!(app.preview_state.preview_mode, PreviewMode::Diff),
            "Esc from the list must not change an unfocused preview"
        );
    }

    #[tokio::test]
    async fn esc_scopes_selection_to_active_list_and_preview_returns_first() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = create_workspace_at(ColorMode::Ansi16, dir.path().to_path_buf());
        let path = dir.path().join("selected.txt");
        app.tools.marks.files.insert(path.clone());
        app.tools.marks.git.insert(tools::GitMark {
            path: path.clone(),
            side: DiffSide::Unstaged,
        });
        // Esc in Files must not clear Git marks.
        app.handle_key(esc());
        assert!(app.tools.marks.files.is_empty());
        assert_eq!(app.tools.marks.git.len(), 1);

        // Background marks must not hijack the Git preview. Esc is not
        // pane navigation; Tab must explicitly focus the Git list first.
        app.session.activity = ActivityTab::Git;
        app.session.focus = PaneFocus::Preview;
        app.layout_state.set_sidebar_visible(true);
        app.handle_key(esc());
        assert_eq!(app.session.focus, PaneFocus::Preview);
        assert_eq!(app.tools.marks.git.len(), 1);
        app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        assert_eq!(app.session.focus, PaneFocus::List);
        app.handle_key(esc());
        assert!(app.tools.marks.git.is_empty());
        assert_eq!(app.session.activity, ActivityTab::Git);

        app.session.activity = ActivityTab::Files;
        app.session.focus = PaneFocus::List;
        app.tools.marks.git.insert(tools::GitMark {
            path,
            side: DiffSide::Staged,
        });
        assert_eq!(app.workspace_escape(), input_router::WorkspaceEscape::None);
        app.handle_key(esc());
        assert_eq!(app.tools.marks.git.len(), 1);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn open_terminal_here_uses_explicit_directory_without_navigating_files() {
        use std::time::{Duration, Instant};
        let dir = tempfile::tempdir().unwrap();
        let child = dir.path().join("nested directory");
        std::fs::create_dir(&child).unwrap();
        let file = child.join("source.rs");
        std::fs::write(&file, "fn main() {}").unwrap();
        let mut app = create_workspace_at(ColorMode::Ansi16, dir.path().to_path_buf());
        app.config.terminal = forge_config::TerminalConfig::default();
        // Use an isolated non-login shell so host startup files cannot inject
        // their own terminal metadata or change the launch directory.
        app.config.terminal.default_profile = Some("fixture-shell".into());
        app.shell_profiles = Some(vec![embedded_terminal::shell::ShellProfile {
            id: "fixture-shell".into(),
            name: "Fixture shell".into(),
            is_agent: false,
            command: std::path::PathBuf::from("/bin/bash"),
            args: vec!["--noprofile".into(), "--norc".into(), "-i".into()],
            env: Default::default(),
            cwd: None,
        }]);
        let root = app.files.root().to_path_buf();
        let selection = app.files.selected;
        app.open_terminal_here(&file);
        assert_eq!(app.files.root(), root);
        assert_eq!(app.files.selected, selection);
        assert!(app.preview_state.preview.is_none());
        let term = app.terminals.active.as_mut().expect("new PTY");
        // Report the actual shell cwd via the same OSC 7 metadata used by
        // real terminals, not a title which a prompt may immediately replace.
        term.paste(
            r#"cwd=${PWD//%/%25}; cwd=${cwd// /%20}; cwd=${cwd//\?/%3F}; cwd=${cwd//#/%23}; printf '\033]7;file://localhost%s\007' "$cwd""#,
        )
        .unwrap();
        term.send(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
            .unwrap();
        let expected = child.canonicalize().unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let reported = term.reported_cwd().and_then(|p| p.canonicalize().ok());
            if reported.as_ref() == Some(&expected) {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "PTY cwd report: {:?}; expected {:?}",
                reported,
                expected
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        // An OSC 7 from a cwd outside the workspace updates only PTY facts.
        term.paste(r"cd /; printf '\033]7;file:///\007'; sleep 1")
            .unwrap();
        term.send(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while term.reported_cwd().as_deref() != Some(Path::new("/")) {
            assert!(Instant::now() < deadline, "missing OSC 7 cwd report");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let first_id = term.id;
        assert_eq!(app.files.root(), root);
        assert_eq!(app.files.selected, selection);
        assert!(app.preview_state.preview.is_none());
        app.open_terminal_here(&root);
        assert_ne!(app.terminals.active.as_ref().unwrap().id, first_id);
        assert_eq!(app.terminals.inactive().len(), 1);
        assert_eq!(app.files.root(), root);
        assert_eq!(app.files.selected, selection);
        assert!(app.preview_state.preview.is_none());
        let id = app.terminals.active.as_ref().unwrap().id;
        app.open_terminal_here(&root.join("missing"));
        assert_eq!(app.terminals.active.as_ref().unwrap().id, id);
    }

    #[tokio::test]
    async fn files_find_is_preserved_and_cannot_steal_agent_escape() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = create_workspace_at(ColorMode::Ansi16, dir.path().to_path_buf());
        app.preview_state.find.open = true;
        app.focus_find_input();
        app.switch_desktop(desktop::Desktop::Agent);
        app.open_terminal_tab();
        assert_eq!(app.key_owner(esc()), input_router::KeyOwner::Terminal);
        app.handle_key(esc());
        assert!(app.preview_state.find.open);
        app.switch_desktop(desktop::Desktop::Files);
        assert_eq!(app.key_owner(esc()), input_router::KeyOwner::Find);
        app.handle_key(esc());
        assert!(!app.preview_state.find.open);
    }

    #[tokio::test]
    async fn preview_and_scrollbar_capture_ignore_hidden_terminal_and_cancel_on_switch() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = create_workspace_at(ColorMode::Ansi16, dir.path().to_path_buf());
        app.layout_state
            .set_terminal_position(crate::layout_state::TerminalPosition::Bottom);
        app.handle_key(KeyEvent::new(KeyCode::F(8), KeyModifiers::NONE));
        app.switch_desktop(desktop::Desktop::Files);
        let preview = Rect::new(30, 2, 60, 15);
        let terminal = Rect::new(30, 20, 60, 10);
        app.terminals.active.as_mut().unwrap().area = terminal;
        app.layout_state.geometry.preview = preview;
        app.layout_state.geometry.preview_inner = preview;
        app.layout_state.geometry.preview_scrollbar = Rect::new(90, 2, 1, 15);
        let path = dir.path().join("long.txt");
        app.preview_state.preview = Some(Preview {
            path,
            content: PreviewContent::Text {
                lines: (0..200).map(|i| format!("line {i}")).collect(),
                truncated: false,
                bytes_read: 1000,
            },
        });
        let event = |kind, column, row| MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::NONE,
        };
        let down = MouseEventKind::Down(MouseButton::Left);
        let drag = MouseEventKind::Drag(MouseButton::Left);
        let up = MouseEventKind::Up(MouseButton::Left);
        app.handle_mouse(event(down, 36, 5));
        assert_eq!(
            app.pointer_capture(),
            Some(input_router::PointerCapture::PreviewSelection)
        );
        app.handle_mouse(event(drag, 65, 25));
        app.handle_mouse(event(up, 65, 25));
        assert!(!app.preview_state.presentation.selection.is_dragging());
        assert!(!app.terminals.active.as_ref().unwrap().captures_left_drag());
        app.handle_mouse(event(down, 90, 5));
        assert_eq!(
            app.pointer_capture(),
            Some(input_router::PointerCapture::Scrollbar)
        );
        app.handle_mouse(event(drag, 60, 28));
        app.handle_mouse(event(up, 60, 28));
        assert!(app.scrollbar_drag.is_none());
        assert!(!app.terminals.active.as_ref().unwrap().captures_left_drag());
        assert!(app.preview_state.presentation.preview_scroll > 0);
        // A new press supersedes a lost release and transfers focus exactly once.
        app.handle_mouse(event(down, 36, 5));
        assert!(app.preview_state.presentation.selection.is_dragging());
        app.switch_desktop(desktop::Desktop::Agent);
        assert!(!app.preview_state.presentation.selection.is_dragging());
        assert_eq!(app.typing_owner(), input_router::KeyOwner::Terminal);
        app.handle_mouse(event(up, 36, 25));
        assert!(app.pointer_capture().is_none());
    }

    #[tokio::test]
    async fn agent_sidebar_splitter_captures_and_preserves_files_width() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = create_workspace_at(ColorMode::Ansi16, dir.path().to_path_buf());
        app.change_desktop(desktop::Desktop::Agent);
        app.layout_state.set_sidebar_visible(false);
        app.layout_state.geometry.window = Rect::new(0, 0, 120, 40);
        app.layout_state.geometry.sidebar_divider = Rect::new(24, 1, 1, 38);
        let send = |app: &mut App, kind, column, row| {
            app.handle_mouse(MouseEvent {
                kind,
                column,
                row,
                modifiers: KeyModifiers::NONE,
            });
        };
        send(&mut app, MouseEventKind::Moved, 24, 5);
        assert!(app
            .layout_state
            .splitter
            .highlighted(SplitterAxis::Vertical));
        send(&mut app, MouseEventKind::Down(MouseButton::Left), 24, 5);
        assert_eq!(
            app.pointer_capture(),
            Some(input_router::PointerCapture::Splitter)
        );
        send(&mut app, MouseEventKind::Drag(MouseButton::Left), 49, 5);
        assert_eq!(app.layout_state.agent_sidebar_width(120), 50);
        send(&mut app, MouseEventKind::Up(MouseButton::Left), 59, 0);
        assert_eq!(app.layout_state.agent_sidebar_width(120), 60);
        assert!(app.pointer_capture().is_none());
        assert_eq!(app.layout_state.sidebar_width(), 30);
        assert!(!app.layout_state.sidebar_visible());
        let snapshot = app.layout_state.snapshot();
        let mut restored = layout_state::LayoutState::default();
        restored.restore(snapshot);
        assert_eq!(restored.agent_sidebar_width(80), 40);
        assert_eq!(restored.agent_sidebar_width(120), 60);
        assert_eq!(restored.sidebar_width(), 30);
    }

    #[tokio::test]
    async fn git_history_splitter_and_wheel_own_only_their_panel() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = create_workspace_at(ColorMode::Ansi16, dir.path().to_path_buf());
        let mut snapshot = StatusSnapshot::new(dir.path().to_owned());
        for i in 0..60 {
            snapshot.push_change(
                format!("file-{i}.rs"),
                forge_model::GitStatus::Modified,
                DiffSide::Unstaged,
            );
        }
        snapshot.finish();
        app.scm.set_status(Some(snapshot));
        app.session.activity = ActivityTab::Git;
        app.history.set_expanded(true);
        app.history.seed(
            (0..30)
                .map(|i| forge_git::GraphCommit {
                    id: format!("{i:040x}"),
                    short: format!("{i:07x}"),
                    parents: Vec::new(),
                    refs: Vec::new(),
                    author: "test".into(),
                    time: 1_700_000_000,
                    subject: format!("commit-{i}"),
                })
                .collect(),
        );
        app.layout_state.geometry.list = Rect::new(5, 2, 30, 22);
        app.layout_state.geometry.list_inner = Rect::new(5, 2, 30, 12);
        app.layout_state.geometry.git_history_divider = Rect::new(5, 14, 30, 1);
        app.layout_state.geometry.git_history_header = Rect::new(5, 15, 30, 1);
        app.layout_state.geometry.git_history_body = Rect::new(5, 16, 30, 8);
        let send = |app: &mut App, kind, column, row| {
            app.handle_mouse(MouseEvent {
                kind,
                column,
                row,
                modifiers: KeyModifiers::NONE,
            })
        };
        let rows = app.scm_rows();
        let split = App::git_history_start(&rows);
        assert_eq!(
            app.git_row_hit(ratatui::layout::Position::new(8, 15), &rows)
                .unwrap()
                .index,
            split
        );
        send(&mut app, MouseEventKind::ScrollDown, 10, 5);
        assert_eq!(app.scm.scroll_scm, 3);
        assert_eq!(app.scm.history_scroll, 0);
        send(&mut app, MouseEventKind::ScrollDown, 10, 19);
        assert_eq!(app.scm.scroll_scm, 3);
        assert_eq!(app.scm.history_scroll, 3);
        assert_eq!(
            app.git_row_hit(ratatui::layout::Position::new(8, 16), &rows)
                .unwrap()
                .index,
            split + 4
        );
        send(&mut app, MouseEventKind::Down(MouseButton::Left), 10, 14);
        assert!(app.layout_state.splitter.dragging(SplitterAxis::GitHistory));
        send(&mut app, MouseEventKind::Drag(MouseButton::Left), 70, 10);
        assert_eq!(app.scm.changes_percent, 40);
        send(&mut app, MouseEventKind::Up(MouseButton::Left), 70, 18);
        assert_eq!(app.scm.changes_percent, 80);
        assert!(!app.layout_state.splitter.captured());
        assert_eq!(app.layout_state.sidebar_width(), 30);
        assert_eq!(app.scm.scroll_scm, 3);
        assert_eq!(app.scm.history_scroll, 3);
    }

    #[tokio::test]
    async fn right_terminal_splitter_captures_independently_of_sidebar() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = create_workspace_at(ColorMode::Ansi16, dir.path().to_path_buf());
        app.layout_state
            .set_terminal_position(crate::layout_state::TerminalPosition::Bottom);
        app.handle_key(KeyEvent::new(KeyCode::F(8), KeyModifiers::NONE));
        app.layout_state.toggle_terminal_position();
        app.layout_state.geometry.window = Rect::new(0, 0, 160, 43);
        app.layout_state.geometry.activity = Rect::new(0, 1, 5, 39);
        app.layout_state.geometry.sidebar_divider = Rect::new(35, 1, 1, 39);
        app.layout_state.geometry.terminal_divider = Rect::new(95, 1, 1, 39);
        let id = app.terminals.active.as_ref().unwrap().id;
        let send = |app: &mut App, kind, column, row| {
            app.handle_mouse(MouseEvent {
                kind,
                column,
                row,
                modifiers: KeyModifiers::NONE,
            });
        };
        send(&mut app, MouseEventKind::Down(MouseButton::Left), 95, 10);
        assert!(app
            .layout_state
            .splitter
            .dragging(SplitterAxis::TerminalVertical));
        send(&mut app, MouseEventKind::Drag(MouseButton::Left), 35, 10);
        assert_eq!(
            app.layout_state
                .plan(160, 43, PaneFocus::List, true, false, 5)
                .terminal_width,
            95
        );
        send(&mut app, MouseEventKind::Up(MouseButton::Left), 119, 10);
        assert_eq!(
            app.layout_state
                .plan(160, 43, PaneFocus::List, true, false, 5)
                .terminal_width,
            40
        );
        assert_eq!(app.layout_state.sidebar_width(), 30);
        assert_eq!(app.layout_state.terminal_height(), None);
        assert!(!app
            .layout_state
            .splitter
            .dragging(SplitterAxis::TerminalVertical));
        assert_eq!(app.terminals.active.as_ref().unwrap().id, id);
        assert!(!app.terminals.active.as_ref().unwrap().captures_left_drag());
    }

    #[tokio::test]
    async fn terminal_splitter_resizes_without_leaking_mouse_to_other_panes() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = create_workspace_at(ColorMode::Ansi16, dir.path().to_path_buf());
        app.handle_key(KeyEvent::new(KeyCode::F(8), KeyModifiers::NONE));
        app.layout_state.geometry.window = Rect::new(0, 0, 120, 43);
        app.layout_state.geometry.footer = Rect::new(0, 40, 120, 3);
        app.layout_state.geometry.terminal_divider = Rect::new(0, 21, 120, 1);
        app.layout_state.geometry.preview = Rect::new(35, 1, 85, 20);
        let down = MouseEventKind::Down(MouseButton::Left);
        let drag = MouseEventKind::Drag(MouseButton::Left);
        let up = MouseEventKind::Up(MouseButton::Left);
        let send = |app: &mut App, kind, column, row| {
            app.handle_mouse(MouseEvent {
                kind,
                column,
                row,
                modifiers: KeyModifiers::NONE,
            });
        };
        assert_eq!(terminal_panel_height(43, None), 14);
        send(&mut app, down, 55, 21);
        assert!(app.layout_state.splitter.dragging(SplitterAxis::Horizontal));
        assert!(
            app.layout_state.terminal_height().is_none(),
            "press only captures the grip"
        );
        send(&mut app, drag, 2, 14); // over sidebar, still owns splitter
        assert_eq!(app.layout_state.terminal_height(), Some(25));
        send(&mut app, drag, 100, 0); // protect minimum workspace height
        assert_eq!(app.layout_state.terminal_height(), Some(34));
        send(&mut app, up, 55, 150); // release far outside and clamp
        assert_eq!(app.layout_state.terminal_height(), Some(5));
        assert!(!app.layout_state.splitter.dragging(SplitterAxis::Horizontal));
        assert!(!app.session.should_quit);
        assert!(!app.terminals.active.as_ref().unwrap().captures_left_drag());
        // A stray release after capture ends cannot resize the panel.
        send(&mut app, up, 35, 3);
        assert_eq!(app.layout_state.terminal_height(), Some(5));
        // Hover is visual-only, never activates the child or changes focus.
        app.layout_state.geometry.terminal_divider = Rect::new(0, 21, 120, 1);
        send(&mut app, MouseEventKind::Moved, 50, 21);
        assert!(app
            .layout_state
            .splitter
            .highlighted(SplitterAxis::Horizontal));
        send(&mut app, MouseEventKind::Moved, 50, 20);
        assert!(!app
            .layout_state
            .splitter
            .highlighted(SplitterAxis::Horizontal));
        // The preference survives closing and re-opening Terminal and clamps
        // safely when the outer terminal is resized smaller.
        assert_eq!(
            terminal_panel_height(15, app.layout_state.terminal_height()),
            5
        );
        assert_eq!(terminal_panel_height(30, Some(50)), 21);
        assert_eq!(
            terminal_panel_height(13, app.layout_state.terminal_height()),
            0
        );
    }

    #[tokio::test]
    async fn activity_bar_requires_press_and_release_on_same_icon() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = create_workspace_at(ColorMode::Ansi16, dir.path().to_path_buf());
        let files = Rect::new(1, 2, 3, 1);
        let git = Rect::new(1, 4, 3, 1);
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(5, 6)).unwrap();
        terminal
            .draw(|frame| {
                for (rect, action) in [(files, ActivityAction::Files), (git, ActivityAction::Git)] {
                    app.activity_hits.draw_text(
                        frame,
                        rect,
                        action,
                        " · ",
                        Default::default(),
                        Default::default(),
                    );
                }
            })
            .unwrap();
        let event = |kind, column, row| MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::NONE,
        };
        let down = MouseEventKind::Down(MouseButton::Left);
        let up = MouseEventKind::Up(MouseButton::Left);

        for _ in 0..10 {
            app.handle_key(esc());
        }
        // Esc cancels an unfinished press even when its delayed MouseUp
        // arrives over the same Git icon.
        app.handle_mouse(event(down, git.x + 1, git.y));
        assert!(app.session.activity_pressed.is_some());
        app.handle_key(esc());
        assert!(app.session.activity_pressed.is_none());
        app.handle_mouse(event(up, git.x + 1, git.y));
        assert!(!app.in_git_sidebar());

        // A press (or stray synthetic press) is not a click.
        app.handle_mouse(event(down, git.x + 1, git.y));
        assert!(!app.in_git_sidebar());
        app.handle_mouse(event(MouseEventKind::Moved, 15, 10));
        app.handle_mouse(event(up, 15, 10));
        assert!(!app.in_git_sidebar(), "release outside cancels click");

        // Dragging through the Git icon does not activate it.
        app.handle_mouse(event(down, files.x + 1, files.y));
        app.handle_mouse(event(
            MouseEventKind::Drag(MouseButton::Left),
            git.x + 1,
            git.y,
        ));
        app.handle_mouse(event(up, git.x + 1, git.y));
        assert!(!app.in_git_sidebar());

        // A complete deliberate click still activates Git.
        app.handle_mouse(event(down, git.x + 1, git.y));
        assert!(!app.in_git_sidebar(), "press alone cannot select Git");
        app.handle_mouse(event(up, git.x + 1, git.y));
        assert!(app.in_git_sidebar(), "matching release selects Git");
        // And Files has the same behavior.
        app.handle_mouse(event(down, files.x + 1, files.y));
        assert!(app.in_git_sidebar());
        app.handle_mouse(event(up, files.x + 1, files.y));
        assert!(!app.in_git_sidebar());
    }

    #[tokio::test]
    async fn repeated_escape_then_pointer_motion_never_changes_git_preview_focus() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = create_workspace_at(ColorMode::Ansi16, dir.path().to_path_buf());
        app.session.activity = ActivityTab::Git;
        app.session.focus = PaneFocus::Preview;
        app.layout_state.set_sidebar_visible(true);
        app.layout_state.geometry.activity = Rect::new(0, 1, 5, 26);
        app.layout_state.geometry.list = Rect::new(5, 1, 25, 26);
        app.layout_state.geometry.list_inner = Rect::new(6, 3, 23, 23);
        app.layout_state.geometry.preview = Rect::new(31, 1, 69, 26);
        app.layout_state.geometry.preview_inner = Rect::new(33, 3, 65, 23);
        app.preview_state.preview_mode = PreviewMode::Diff;
        // Simulate the precise sequence: multiple Esc, then moving the
        // pointer over the Git tree, divider, preview and activity bar.
        for _ in 0..12 {
            app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        }
        for (column, row) in [
            (15, 6),
            (15, 20),
            (30, 12),
            (65, 8),
            (2, 4),
            (40, 23),
            (98, 26),
            (6, 3),
            (9, 9),
        ] {
            app.handle_mouse(MouseEvent {
                kind: MouseEventKind::Moved,
                column,
                row,
                modifiers: KeyModifiers::NONE,
            });
            assert_eq!(
                app.session.activity,
                ActivityTab::Git,
                "Hover at ({column}, {row}) switched Activity"
            );
            assert_eq!(
                app.session.focus,
                PaneFocus::Preview,
                "Hover at ({column}, {row}) took keyboard focus"
            );
            assert!(
                app.layout_state.sidebar_visible(),
                "Hover at ({column}, {row}) changed sidebar"
            );
            assert!(matches!(app.preview_state.preview_mode, PreviewMode::Diff));
        }
        // An actual click remains the deliberate way to change focus.
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 15,
            row: 8,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(app.session.focus, PaneFocus::List);
    }

    #[tokio::test]
    async fn preview_drag_autoscroll_extends_selection_without_mouse_motion() {
        use ratatui::{backend::TestBackend, widgets::Paragraph, Terminal};
        let dir = tempfile::tempdir().unwrap();
        let mut app = create_workspace_at(ColorMode::Ansi16, dir.path().to_path_buf());
        app.switch_desktop(desktop::Desktop::Files);
        app.session.focus = PaneFocus::Preview;
        let area = Rect::new(4, 2, 20, 5);
        app.layout_state.geometry.preview = area;
        app.layout_state.geometry.preview_inner = area;
        let lines: Vec<_> = (0..30).map(|i| format!("line {i:02}")).collect();
        app.preview_state.preview = Some(Preview {
            path: dir.path().join("long.sql"),
            content: PreviewContent::Text {
                lines: lines.clone(),
                truncated: false,
                bytes_read: 240,
            },
        });
        let mut terminal = Terminal::new(TestBackend::new(30, 10)).unwrap();
        let mut draw = |app: &mut App| {
            let scroll = app.preview_state.presentation.preview_scroll;
            terminal
                .draw(|frame| {
                    frame.render_widget(Paragraph::new(lines[scroll..scroll + 5].join("\n")), area);
                    app.preview_state.presentation.selection.observe(
                        frame,
                        area,
                        scroll,
                        &forge_theme::Theme::modern_ide(),
                        "long.sql",
                        false,
                    );
                })
                .unwrap();
        };
        let event = |kind, x, y| MouseEvent {
            kind,
            column: x,
            row: y,
            modifiers: KeyModifiers::NONE,
        };
        let down = MouseEventKind::Down(MouseButton::Left);
        let drag = MouseEventKind::Drag(MouseButton::Left);
        let up = MouseEventKind::Up(MouseButton::Left);
        draw(&mut app);
        app.preview_state
            .presentation
            .selection
            .begin(area, 0, area.x, area.y + 1);
        app.captured_preview_mouse(event(drag, area.right() - 1, area.bottom() - 1));
        assert!(app.selection_autoscroll_active());
        for _ in 0..8 {
            app.tick_selection_autoscroll();
            draw(&mut app);
        }
        assert_eq!(app.preview_state.presentation.preview_scroll, 8);
        assert_eq!(
            app.preview_state
                .presentation
                .selection
                .selected_text()
                .unwrap(),
            lines[1..=12].join("\n")
        );
        // Moving back inside the viewport pauses the timer; release preserves selection.
        app.captured_preview_mouse(event(drag, area.x + 6, area.y + 2));
        assert!(!app.selection_autoscroll_active());
        app.tick_selection_autoscroll();
        assert_eq!(app.preview_state.presentation.preview_scroll, 8);
        app.captured_preview_mouse(event(up, area.x + 6, area.y + 2));
        assert!(!app.preview_state.presentation.selection.is_dragging());
        // Reverse selection can scroll to the first line and stops at the limit.
        app.preview_state
            .presentation
            .selection
            .begin(area, 8, area.right() - 1, area.y + 3);
        app.captured_preview_mouse(event(drag, area.x, area.y));
        for _ in 0..12 {
            app.tick_selection_autoscroll();
            draw(&mut app);
        }
        assert_eq!(app.preview_state.presentation.preview_scroll, 0);
        assert!(!app.selection_autoscroll_active());
        assert_eq!(
            app.preview_state
                .presentation
                .selection
                .selected_text()
                .unwrap(),
            lines[..=11].join("\n")
        );
        // Release over another pane must still end the preview gesture.
        app.handle_mouse(event(up, 0, 0));
        assert!(!app.preview_state.presentation.selection.is_dragging());
        let _ = down;
    }

    #[tokio::test]
    async fn keyboard_preview_selection_copies_real_rendered_cells_without_mouse() {
        use ratatui::{backend::TestBackend, widgets::Paragraph, Terminal};
        let dir = tempfile::tempdir().unwrap();
        let mut app = create_workspace_at(ColorMode::Ansi16, dir.path().to_path_buf());
        app.session.focus = PaneFocus::Preview;
        let area = Rect::new(0, 0, 16, 3);
        app.layout_state.geometry.preview_inner = area;
        let mut terminal = Terminal::new(TestBackend::new(20, 5)).unwrap();
        terminal
            .draw(|frame| {
                frame.render_widget(Paragraph::new("A中B"), area);
                app.preview_state.presentation.selection.observe(
                    frame,
                    area,
                    0,
                    &forge_theme::Theme::modern_ide(),
                    "test:keyboard",
                    false,
                );
            })
            .unwrap();
        let key = |code, modifiers| KeyEvent::new(code, modifiers);
        app.handle_key(key(KeyCode::Right, KeyModifiers::SHIFT));
        app.handle_key(key(KeyCode::Right, KeyModifiers::SHIFT));
        assert_eq!(
            app.preview_state
                .presentation
                .selection
                .selected_text()
                .as_deref(),
            Some("A中")
        );
        app.handle_key(key(KeyCode::Char('c'), KeyModifiers::CONTROL));
        assert!(
            app.session.status.contains("Selected 2 characters"),
            "Ctrl+C must copy the keyboard-created selection: {}",
            app.session.status
        );
        app.handle_key(esc());
        assert!(!app.preview_state.presentation.selection.active());
        assert_eq!(app.workspace_escape(), input_router::WorkspaceEscape::None);
    }

    #[tokio::test]
    async fn damaged_terminal_escape_bytes_cannot_dispatch_navigation_or_git_writes() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = create_workspace_at(ColorMode::Ansi16, dir.path().to_path_buf());
        // ESC[...CSI and ESC O ... SS3 can leak these bytes as standalone
        // characters after a broken escape prefix. They must not navigate
        // across activities or execute high-impact Git actions.
        const FRAGMENTS: &str = "[]?<;~0123456789ABCFHIOPQSZMGNLWEDVRsup:";
        for activity in [ActivityTab::Files, ActivityTab::Git] {
            app.session.activity = activity;
            app.session.focus = PaneFocus::List;
            for ch in FRAGMENTS.chars() {
                app.handle_key(esc());
                app.handle_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
                assert_eq!(
                    app.session.activity, activity,
                    "raw terminal fragment {ch:?} switched Activity"
                );
                assert!(
                    app.tools.panel.is_none(),
                    "raw terminal fragment {ch:?} opened a tool"
                );
                assert!(
                    !app.session.help_open,
                    "raw terminal fragment {ch:?} opened Help"
                );
                assert!(
                    app.scm.pending_write.is_none(),
                    "raw terminal fragment {ch:?} started a Git write"
                );
                assert!(
                    !app.session.commit_open,
                    "raw terminal fragment {ch:?} opened Commit"
                );
                assert!(!app.session.should_quit);
            }
        }

        // Physical, deliberate chords still work with the same canonical
        // workspace actions. No plain-letter compatibility aliases remain.
        app.session.activity = ActivityTab::Files;
        app.handle_key(KeyEvent::new(KeyCode::F(5), KeyModifiers::NONE));
        assert!(app.session.help_open);
        app.handle_key(esc());
        assert!(!app.session.help_open);
        app.handle_key(KeyEvent::new(KeyCode::F(2), KeyModifiers::NONE));
        assert_eq!(app.session.activity, ActivityTab::Git);
        app.handle_key(KeyEvent::new(KeyCode::F(1), KeyModifiers::NONE));
        assert_eq!(app.session.activity, ActivityTab::Files);
        app.handle_key(KeyEvent::new(KeyCode::Char('k'), KeyModifiers::CONTROL));
        assert!(app
            .tools
            .panel
            .as_ref()
            .is_some_and(|p| matches!(p.kind, tools::PanelKind::Commands)));
    }

    #[tokio::test]
    async fn escape_followed_by_brackets_and_mouse_motion_cannot_open_git_from_files() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = create_workspace_at(ColorMode::Ansi16, dir.path().to_path_buf());
        app.layout_state.geometry.list = Rect::new(5, 2, 27, 28);
        app.layout_state.geometry.preview = Rect::new(33, 2, 60, 28);
        app.session.focus = PaneFocus::List;

        // Reproduce both observed incidents: Esc followed ~8 ms later by
        // what crossterm classified as a Git-column character. The pointer
        // motion that follows should never make Files become Git.
        for bracket in ['[', ']'] {
            app.handle_key(esc());
            app.handle_key(KeyEvent::new(KeyCode::Char(bracket), KeyModifiers::NONE));
            for (col, row) in [(18, 6), (18, 14), (18, 24)] {
                app.handle_mouse(MouseEvent {
                    kind: MouseEventKind::Moved,
                    column: col,
                    row,
                    modifiers: KeyModifiers::NONE,
                });
                assert_eq!(
                    app.session.activity,
                    ActivityTab::Files,
                    "Esc followed by '{bracket}' and pointer move entered Git"
                );
                assert_eq!(app.session.focus, PaneFocus::List);
            }
        }
        // Intentional Git navigation stays available through F2, and once
        // in Git the bracket shortcuts still select the respective columns.
        app.handle_key(KeyEvent::new(KeyCode::F(2), KeyModifiers::NONE));
        assert_eq!(app.session.activity, ActivityTab::Git);
        for bracket in ['[', ']'] {
            app.handle_key(KeyEvent::new(KeyCode::Char(bracket), KeyModifiers::NONE));
            assert_eq!(app.session.activity, ActivityTab::Git);
            assert_eq!(app.session.focus, PaneFocus::List);
        }
    }

    #[tokio::test]
    async fn repeated_escape_then_pointer_motion_never_switches_files_to_git() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = create_workspace_at(ColorMode::Ansi16, dir.path().to_path_buf());
        app.layout_state.geometry.list = Rect::new(5, 2, 25, 27);
        app.layout_state.geometry.preview = Rect::new(31, 2, 70, 27);
        app.layout_state.geometry.preview_inner = Rect::new(33, 3, 65, 24);
        app.session.focus = PaneFocus::Preview;
        for _ in 0..12 {
            app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        }
        for (column, row) in [(3, 4), (15, 5), (40, 6), (90, 25)] {
            app.handle_mouse(MouseEvent {
                kind: MouseEventKind::Moved,
                column,
                row,
                modifiers: KeyModifiers::NONE,
            });
            assert_eq!(app.session.activity, ActivityTab::Files);
            assert_eq!(app.session.focus, PaneFocus::Preview);
        }
    }

    #[tokio::test]
    async fn esc_from_git_root_does_not_switch_activity_or_reselect_files() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = create_workspace_at(ColorMode::Ansi16, dir.path().to_owned());
        app.session.activity = ActivityTab::Git;
        app.session.focus = PaneFocus::List;
        app.layout_state.set_sidebar_visible(true);
        app.handle_key(esc());
        assert!(app.in_git_sidebar());
        assert_eq!(app.session.focus, PaneFocus::List);

        app.session.focus = PaneFocus::Preview;
        app.handle_key(esc());
        assert!(app.in_git_sidebar());
        assert_eq!(
            app.session.focus,
            PaneFocus::Preview,
            "Esc from Git Diff must not jump to the Git list"
        );
        app.handle_key(esc());
        assert_eq!(app.session.focus, PaneFocus::Preview);
        assert!(
            app.in_git_sidebar(),
            "root Esc must not silently switch to Files"
        );
        app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        assert_eq!(
            app.session.focus,
            PaneFocus::List,
            "Tab is the explicit way to focus Git list"
        );
    }

    #[tokio::test]
    async fn modal_keeps_terminal_host_chords_from_stealing_the_keyboard() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = create_workspace_at(ColorMode::Ansi16, dir.path().to_owned());
        app.handle_key(KeyEvent::new(KeyCode::F(8), KeyModifiers::NONE));
        let term = app
            .terminals
            .active
            .as_ref()
            .expect("terminal should open")
            .id;
        assert!(app.terminals.active.as_ref().unwrap().is_focused());
        app.open_tools(tools::PanelKind::Settings);

        app.handle_key(KeyEvent::new(
            KeyCode::Char('W'),
            KeyModifiers::CONTROL | KeyModifiers::SHIFT,
        ));
        assert_eq!(app.terminals.active.as_ref().unwrap().id, term);
        app.handle_key(KeyEvent::new(KeyCode::F(8), KeyModifiers::NONE));
        assert!(
            app.terminals.active.as_ref().unwrap().is_visible(),
            "dialog owns F8"
        );
        assert!(
            app.tools.panel.is_some(),
            "host chords must not dismiss the dialog"
        );

        app.handle_key(esc());
        assert!(app.tools.panel.is_none());
        app.handle_key(KeyEvent::new(KeyCode::F(8), KeyModifiers::NONE));
        assert!(
            !app.terminals.active.as_ref().unwrap().is_visible(),
            "host shortcut works after modal closes"
        );
    }

    #[tokio::test]
    async fn command_palette_alias_is_scoped_to_files_desktop() {
        let root = tempfile::tempdir().unwrap();
        let mut app = create_workspace_at(ColorMode::Ansi16, root.path().to_path_buf());
        app.handle_key(KeyEvent::new(KeyCode::F(8), KeyModifiers::NONE));
        let id = app.terminals.active.as_ref().unwrap().id;
        assert!(app.terminals.active.as_ref().unwrap().is_focused());
        for letter in ['p', 'P'] {
            let key = KeyEvent::new(
                KeyCode::Char(letter),
                KeyModifiers::CONTROL | KeyModifiers::SHIFT,
            );
            app.handle_key(key);
            assert!(app.tools.panel.is_none());
            app.switch_desktop(desktop::Desktop::Files);
            app.handle_key(key);
            assert!(matches!(
                app.tools.panel.as_ref().map(|p| &p.kind),
                Some(tools::PanelKind::Commands)
            ));
            app.handle_key(esc());
            assert!(app.tools.panel.is_none());
            assert!(!app.terminals.active.as_ref().unwrap().is_visible());
            app.switch_desktop(desktop::Desktop::Agent);
            assert_eq!(app.terminals.active.as_ref().unwrap().id, id);
            assert!(app.terminals.active.as_ref().unwrap().is_focused());
        }
    }

    #[tokio::test]
    async fn ctrl_q_confirms_exit_in_both_desktops_and_preserves_sessions_on_cancel() {
        let root = tempfile::tempdir().unwrap();
        let mut app = create_workspace_at(ColorMode::Ansi16, root.path().to_path_buf());
        app.workspace_storage = None;
        app.config.confirm_exit = true;
        let quit = KeyEvent::new(KeyCode::Char('q'), KeyModifiers::CONTROL);
        app.handle_key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE));
        assert!(!app.session.should_quit);
        for agent in [false, true] {
            if agent {
                app.open_terminal_tab();
                app.switch_desktop(desktop::Desktop::Agent);
                assert!(app.terminals.active.as_ref().unwrap().is_focused());
            }
            let id = app.terminals.active.as_ref().map(|t| t.id);
            app.handle_key(quit);
            assert!(!app.session.should_quit);
            assert!(matches!(
                app.tools.panel.as_ref().map(|p| &p.kind),
                Some(tools::PanelKind::Confirm(tools::Operation::Quit))
            ));
            app.handle_key(esc());
            assert!(app.tools.panel.is_none());
            assert!(!app.session.should_quit);
            assert_eq!(app.terminals.active.as_ref().map(|t| t.id), id);
        }
        app.handle_key(quit);
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(app.session.should_quit);
    }

    #[tokio::test]
    async fn live_session_close_requires_confirmation_and_settings_is_global() {
        let root = tempfile::tempdir().unwrap();
        let mut app = create_workspace_at(ColorMode::Ansi16, root.path().to_path_buf());
        app.config.confirm_session_close = true;
        app.open_terminal_tab();
        let id = app.terminals.active.as_ref().unwrap().id;
        app.handle_key(KeyEvent::new(KeyCode::F(9), KeyModifiers::NONE));
        assert!(app.agent_desktop());
        assert!(matches!(
            app.tools.panel.as_ref().map(|p| &p.kind),
            Some(tools::PanelKind::Settings)
        ));
        app.handle_key(esc());
        let close = KeyEvent::new(
            KeyCode::Char('W'),
            KeyModifiers::CONTROL | KeyModifiers::SHIFT,
        );
        app.handle_key(close);
        assert!(
            matches!(app.tools.panel.as_ref().map(|p| &p.kind), Some(tools::PanelKind::Confirm(tools::Operation::CloseSession(target))) if *target == id)
        );
        app.handle_key(esc());
        assert_eq!(app.terminals.active.as_ref().unwrap().id, id);
        app.handle_key(KeyEvent::new(KeyCode::F(8), KeyModifiers::CONTROL));
        assert!(matches!(
            app.tools.panel.as_ref().map(|p| &p.kind),
            Some(tools::PanelKind::Confirm(tools::Operation::CloseSession(target))) if *target == id
        ));
        app.handle_key(esc());
        app.handle_key(KeyEvent::new(KeyCode::Char('w'), KeyModifiers::ALT));
        assert!(app.tools.panel.is_none());
        assert_eq!(app.terminals.active.as_ref().unwrap().id, id);
        app.handle_key(KeyEvent::new(
            KeyCode::Char('W'),
            KeyModifiers::ALT | KeyModifiers::SHIFT,
        ));
        assert!(app.tools.panel.is_none());
        app.handle_key(KeyEvent::new(KeyCode::Char('„'), KeyModifiers::NONE));
        assert!(app.tools.panel.is_none());
        app.handle_key(KeyEvent::new(KeyCode::Char('w'), KeyModifiers::CONTROL));
        assert!(app.tools.panel.is_none());
        app.handle_key(close);
        assert!(matches!(
            app.tools.panel.as_ref().map(|p| &p.kind),
            Some(tools::PanelKind::Confirm(tools::Operation::CloseSession(target))) if *target == id
        ));
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(app.terminals.get(id).is_none());
    }

    #[tokio::test]
    async fn ctrl_q_exits_directly_when_confirmation_is_disabled() {
        let root = tempfile::tempdir().unwrap();
        let mut app = create_workspace_at(ColorMode::Ansi16, root.path().to_path_buf());
        app.config.confirm_exit = false;
        app.handle_key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::CONTROL));
        assert!(app.session.should_quit);
        assert!(app.tools.panel.is_none());
    }

    #[tokio::test]
    async fn ctrl_modified_letters_cannot_quit_or_discard_workspace() {
        let root = tempfile::tempdir().unwrap();
        let mut app = create_workspace_at(ColorMode::Ansi16, root.path().to_path_buf());
        let initial = app.session.activity;
        for ch in ['x', 'd', 's', 'w'] {
            app.handle_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::CONTROL));
            assert!(!app.session.should_quit, "Ctrl+{ch} must not exit");
            assert!(
                app.tools.panel.is_none(),
                "Ctrl+{ch} must not open a prompt"
            );
            assert!(!app.session.commit_open, "Ctrl+{ch} must not open Commit");
            assert_eq!(app.session.activity, initial);
        }
    }

    #[tokio::test]
    async fn f4_shortcuts_overlay_restores_file_find_after_esc() {
        let root = tempfile::tempdir().unwrap();
        let mut app = create_workspace_at(ColorMode::Ansi16, root.path().to_path_buf());
        app.preview_state.find.open = true;
        app.preview_state.find.input_active = true;
        app.handle_key(KeyEvent::new(KeyCode::F(4), KeyModifiers::NONE));
        assert!(app.keys.open);
        assert!(app.preview_state.find.open);
        app.handle_key(esc());
        assert!(!app.keys.open);
        assert!(app.preview_state.find.open);
        assert!(app.preview_state.find.input_active);
        app.handle_key(esc());
        assert!(!app.preview_state.find.open);
    }

    #[tokio::test]
    async fn git_parent_navigation_never_switches_to_files() {
        let root = tempfile::tempdir().unwrap();
        let mut app = create_workspace_at(ColorMode::Ansi16, root.path().to_path_buf());
        app.session.activity = ActivityTab::Git;
        app.session.focus = PaneFocus::List;
        app.handle_key(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE));
        assert!(app.in_git_sidebar());
        app.handle_key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
        assert!(app.in_git_sidebar());
        app.handle_key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE));
        assert!(app.in_git_sidebar());
    }

    #[tokio::test]
    async fn find_and_agent_desktops_have_one_typing_owner() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = create_workspace_at(ColorMode::Ansi16, dir.path().to_owned());
        app.open_terminal_tab();
        let id = app.terminals.active.as_ref().unwrap().id;
        app.switch_desktop(desktop::Desktop::Files);
        app.preview_state.find.open = true;
        app.focus_find_input();
        assert_eq!(app.typing_owner(), input_router::KeyOwner::Find);
        assert!(app.handle_paste("needle"));
        app.switch_desktop(desktop::Desktop::Agent);
        assert_eq!(app.typing_owner(), input_router::KeyOwner::Terminal);
        assert!(app.handle_paste("terminal-only"));
        assert_eq!(app.preview_state.find.query, "needle");
        app.switch_desktop(desktop::Desktop::Files);
        assert_eq!(app.typing_owner(), input_router::KeyOwner::Find);
        assert!(!app.terminals.active.as_ref().unwrap().is_focused());
        assert!(app.handle_paste("-again"));
        assert_eq!(app.preview_state.find.query, "needle-again");
        assert_eq!(app.terminals.active.as_ref().unwrap().id, id);
    }

    #[tokio::test]
    async fn modal_mouse_cannot_focus_find_behind_it() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = create_workspace_at(ColorMode::Ansi16, dir.path().to_owned());
        app.preview_state.find.open = true;
        app.preview_state.find.input_active = false;
        app.layout_state.geometry.file_find_rect = Rect::new(40, 2, 35, 4);
        app.session.commit_open = true;
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 45,
            row: 3,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(app.typing_owner(), input_router::KeyOwner::Commit);
        assert!(!app.preview_state.find.input_active);
        assert!(!app.handle_paste("ignored by workspace"));
        assert!(app.preview_state.find.query.is_empty());
    }

    #[tokio::test]
    async fn files_escape_never_reaches_hidden_terminal() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = create_workspace_at(ColorMode::Ansi16, dir.path().to_owned());
        app.open_terminal_tab();
        let id = app.terminals.active.as_ref().unwrap().id;
        app.switch_desktop(desktop::Desktop::Files);
        app.preview_state.find.open = true;
        app.focus_find_input();
        app.handle_key(esc());
        assert!(!app.preview_state.find.open);
        assert!(!app.terminals.active.as_ref().unwrap().is_visible());
        assert_eq!(app.terminals.active.as_ref().unwrap().id, id);
    }
}
