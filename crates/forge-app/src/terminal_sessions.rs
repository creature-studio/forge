//! Owns tab lifecycle; inactive PTYs stay alive but cannot receive focus.
use super::embedded_terminal::{EmbeddedTerminal, RestorableTab};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::atomic::Ordering,
};

/// A group is a persistent workspace entity, not a representative PTY.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) struct SessionGroup {
    pub id: u64,
    pub name: String,
    pub rank: u64,
    pub collapsed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared_context: Option<u64>,
}
impl SessionGroup {
    pub(super) fn context_id(&self) -> u64 {
        self.shared_context.unwrap_or(self.id)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SidebarBlock {
    Group(u64),
    Session(u64),
    Saved(usize),
}

/// Panel geometry belongs to the shared terminal panel, not to individual PTYs.
#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub(super) struct RestorableGroup {
    pub(super) tabs: Vec<RestorableTab>,
    #[serde(default)]
    pub(super) maximized: bool,
    #[serde(default)]
    pub(super) visible: bool,
    #[serde(default)]
    pub(super) collapsed_groups: std::collections::BTreeSet<String>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub(super) manually_detached: std::collections::BTreeSet<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) named_groups: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) selected_rank: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) groups: Vec<SessionGroup>,
    #[serde(default)]
    pub(super) next_group_id: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DormantKind {
    Background,
    Finishing,
    Unverified,
    Archive,
    Launch,
    Stale,
    Offline,
}

#[derive(Default)]
pub(super) struct TerminalSessions {
    // The workbench may route input and render the active PTY; all tab
    // lifecycle operations and inactive-session mutation stay here.
    pub(super) active: Option<EmbeddedTerminal>,
    inactive: Vec<EmbeddedTerminal>,
    dormant: BTreeMap<PathBuf, RestorableGroup>,
    #[cfg(unix)]
    recently_closed_runtime: std::collections::VecDeque<String>,
    // Only successful, complete runtime listings may mark a record stale.
    runtime_listing: Option<BTreeMap<String, (PathBuf, DormantKind)>>,
}

impl TerminalSessions {
    pub(super) fn root_key(root: &Path) -> PathBuf {
        root.canonicalize().unwrap_or_else(|_| root.to_path_buf())
    }

    pub(super) fn has_loaded(&self, root: &Path) -> bool {
        self.dormant.contains_key(&Self::root_key(root))
    }

    pub(super) fn restore_descriptors(&mut self, root: &Path, mut group: RestorableGroup) {
        // Legacy snapshots used the first member's placement. Migrate once;
        // new snapshots retain independent group positions, including empty groups.
        if group.groups.is_empty() && group.next_group_id == 0 {
            group.selected_rank = group.selected_rank.and_then(|rank| {
                group
                    .tabs
                    .iter()
                    .position(|tab| tab.sidebar_rank == Some(rank))
                    .map(|i| i as u64)
            });
            for (i, tab) in group.tabs.iter_mut().enumerate() {
                tab.sidebar_rank = Some(i as u64);
            }
        }
        let mut names: Vec<_> = group
            .tabs
            .iter()
            .filter_map(|tab| tab.sidebar_group.clone())
            .collect();
        names.extend(group.named_groups.iter().cloned());
        let mut tail = group
            .tabs
            .iter()
            .filter_map(|t| t.sidebar_rank)
            .chain(group.groups.iter().map(|g| g.rank))
            .max()
            .map_or(0, |r| r.saturating_add(1));
        group.next_group_id = group.next_group_id.max(
            group
                .groups
                .iter()
                .map(|g| g.id)
                .max()
                .unwrap_or(0)
                .saturating_add(1),
        );
        for name in names {
            if group.groups.iter().any(|g| g.name == name) {
                continue;
            }
            let rank = group
                .tabs
                .iter()
                .filter(|t| t.sidebar_group.as_deref() == Some(&name))
                .filter_map(|t| t.sidebar_rank)
                .min()
                .unwrap_or_else(|| {
                    let rank = tail;
                    tail = tail.saturating_add(1);
                    rank
                });
            let id = group.next_group_id;
            group.next_group_id = group.next_group_id.saturating_add(1);
            group.groups.push(SessionGroup {
                id,
                name: name.clone(),
                rank,
                collapsed: group.collapsed_groups.contains(&name),
                shared_context: None,
            });
        }
        self.dormant.entry(Self::root_key(root)).or_insert(group);
    }

    /// Reconcile shared metadata without touching the local live PTY handles.
    pub(super) fn apply_shared_groups(&mut self, root: &Path, mut group: RestorableGroup) {
        let root = Self::root_key(root);
        let mut attached = std::collections::BTreeSet::new();
        for term in self.inactive.iter_mut().chain(self.active.iter_mut()) {
            if term.workspace_origin() != Some(root.as_path()) {
                continue;
            }
            let Some(id) = term.persistent_id().map(str::to_owned) else {
                // Non-persistent live terminals have no runtime identity;
                // match their local descriptor by exact rank and launch
                // metadata. Do not also retain a dormant copy on every save.
                let old = term.recovery_descriptor(false);
                let matches = |tab: &RestorableTab| {
                    tab.runtime_id.is_none()
                        && tab.profile_id == old.profile_id
                        && tab.initial_cwd == old.initial_cwd
                        && tab.agent_name == old.agent_name
                        && tab.label == old.label
                };
                let candidate = group
                    .tabs
                    .iter()
                    .position(|tab| matches(tab) && tab.sidebar_rank == old.sidebar_rank)
                    .or_else(|| {
                        let matches: Vec<_> = group
                            .tabs
                            .iter()
                            .enumerate()
                            .filter(|(_, tab)| matches(tab))
                            .map(|(i, _)| i)
                            .collect();
                        (matches.len() == 1).then(|| matches[0])
                    });
                if let Some(index) = candidate {
                    let tab = group.tabs.remove(index);
                    term.sidebar_group = tab.sidebar_group;
                    term.context_binding = tab.context_binding;
                }
                continue;
            };
            attached.insert(id.clone());
            if let Some(tab) = group
                .tabs
                .iter()
                .find(|t| t.runtime_id.as_deref() == Some(id.as_str()))
            {
                term.sidebar_group = tab.sidebar_group.clone();
                term.context_binding = tab.context_binding;
            } else {
                // A failed/conflicting new join retains its original PTY but
                // must not pretend it belongs to a Group.
                term.sidebar_group = None;
                term.context_binding = crate::group_context::Binding::Unbound;
            }
        }
        group.tabs.retain(|t| {
            t.runtime_id
                .as_ref()
                .is_none_or(|id| !attached.contains(id))
        });
        self.dormant.insert(root, group);
    }

    pub(super) fn preferred_rank(&self, root: &Path) -> Option<u64> {
        self.dormant
            .get(&Self::root_key(root))
            .and_then(|g| g.selected_rank)
    }

    fn remember_active(&mut self) {
        if let Some((root, rank)) = self
            .active
            .as_ref()
            .and_then(|t| Some((t.workspace_origin()?.to_path_buf(), t.sidebar_rank?)))
        {
            self.dormant.entry(root).or_default().selected_rank = Some(rank);
        }
    }

    pub(super) fn activate_preferred(&mut self, root: &Path, rank: Option<u64>) {
        if let Some(rank) = rank {
            if let Some(id) = self
                .ordered_ids(root)
                .into_iter()
                .find(|id| self.get(*id).and_then(|t| t.sidebar_rank) == Some(rank))
            {
                self.activate(id);
            }
        }
    }

    pub(super) fn saved_tabs(&self, root: &Path) -> &[RestorableTab] {
        self.dormant
            .get(&Self::root_key(root))
            .map_or(&[], |group| group.tabs.as_slice())
    }

    /// Collect recognizable names already in use by Agents in the same workspace & group.
    pub(super) fn used_agent_names(
        &self,
        root: &Path,
        group: Option<&str>,
        exclude_id: Option<u64>,
    ) -> Vec<String> {
        let root = Self::root_key(root);
        let mut names = Vec::new();
        for term in self.inactive.iter().chain(self.active.iter()) {
            if Some(term.id) == exclude_id
                || term.workspace_origin() != Some(root.as_path())
                || !term.is_agent()
                || term.sidebar_group.as_deref() != group
            {
                continue;
            }
            if let Some(name) = term.effective_agent_name() {
                names.push(name.to_owned());
            }
        }
        for tab in self.saved_tabs(&root) {
            if tab.sidebar_group.as_deref() != group {
                continue;
            }
            let is_agent = tab
                .profile_id
                .as_deref()
                .is_some_and(|p| p.starts_with("agent:"))
                || tab.agent_name.is_some();
            if !is_agent {
                continue;
            }
            if let Some(alias) = tab
                .session_alias
                .as_deref()
                .filter(|s| !s.trim().is_empty())
            {
                names.push(alias.to_owned());
            } else if let Some(name) = tab.agent_name.as_deref().filter(|s| !s.trim().is_empty()) {
                names.push(name.to_owned());
            }
        }
        names
    }

    /// Adopt names the runtime changed behind the sidebar's back (for example
    /// `forge session rename`). Returns true when any open tab changed.
    #[cfg(unix)]
    pub(super) fn sync_runtime_names(&mut self, sessions: &[forge_runtime::SessionInfo]) -> bool {
        let mut changed = false;
        for term in self.inactive.iter_mut().chain(self.active.iter_mut()) {
            if !term.is_agent() {
                continue;
            }
            let Some(info) = term
                .persistent_id()
                .and_then(|id| sessions.iter().find(|s| s.id == id))
            else {
                continue;
            };
            changed |= term.adopt_runtime_name(info.agent_name.as_deref(), info.agent_name_custom);
        }
        changed
    }

    /// Names of live runtime Agents this frontend has not attached yet (for
    /// example a Worker just created by the CLI) that belong to `group`.
    #[cfg(unix)]
    pub(super) fn unattached_runtime_names(
        &self,
        root: &Path,
        group: Option<&str>,
        sessions: &[forge_runtime::SessionInfo],
    ) -> Vec<String> {
        let root = Self::root_key(root);
        let known: std::collections::BTreeSet<&str> = self
            .inactive
            .iter()
            .chain(self.active.iter())
            .filter_map(|t| t.persistent_id())
            .chain(
                self.saved_tabs(&root)
                    .iter()
                    .filter_map(|t| t.runtime_id.as_deref()),
            )
            .collect();
        sessions
            .iter()
            .filter(|s| {
                s.is_agent
                    && s.exit_code.is_none()
                    && s.workspace.as_deref() == Some(root.as_path())
                    && !known.contains(s.id.as_str())
                    && s.coordination
                        .as_ref()
                        .and_then(|c| self.coordination_group(&root, c))
                        .as_deref()
                        == group
            })
            .filter_map(|s| s.display_name().map(str::to_owned))
            .collect()
    }

    pub(super) fn allocate_agent_name(
        &self,
        root: &Path,
        group: Option<&str>,
        extra_used: &[String],
    ) -> String {
        let mut used = self.used_agent_names(root, group, None);
        used.extend(extra_used.iter().cloned());
        forge_runtime::agent_name::allocate(used.iter().map(String::as_str))
    }

    #[cfg(unix)]
    pub(super) fn coordination_group(
        &self,
        root: &Path,
        coordination: &forge_runtime::Coordination,
    ) -> Option<String> {
        use forge_runtime::Coordination;
        match coordination {
            Coordination::Controller { group } => Some(group.clone()),
            Coordination::Child {
                controller, group, ..
            } => self
                .inactive
                .iter()
                .chain(self.active.iter())
                .find(|t| {
                    t.workspace_origin() == Some(root)
                        && t.persistent_id() == Some(controller.as_str())
                })
                .and_then(|t| t.sidebar_group.clone())
                .or_else(|| {
                    self.saved_tabs(root)
                        .iter()
                        .find(|t| t.runtime_id.as_deref() == Some(controller.as_str()))
                        .and_then(|t| t.sidebar_group.clone())
                })
                .or_else(|| Some(group.clone())),
        }
    }

    // A daemon subscription can deliver a pre-close snapshot after a
    // synchronous terminate reply. Runtime IDs include their generation and
    // are not reused. Keep a bounded history for the few queued snapshots.
    #[cfg(unix)]
    pub(super) fn note_runtime_closed(&mut self, id: &str) {
        const RECENT_CAP: usize = 512;
        if !self.runtime_was_closed(id) {
            if self.recently_closed_runtime.len() >= RECENT_CAP {
                self.recently_closed_runtime.pop_front();
            }
            self.recently_closed_runtime.push_back(id.to_owned());
        }
    }

    #[cfg(unix)]
    pub(super) fn runtime_was_closed(&self, id: &str) -> bool {
        self.recently_closed_runtime
            .iter()
            .any(|closed| closed == id)
    }

    /// The daemon registry is authoritative for live PTYs. Recover a session
    /// created just before a frontend crash even if terminals.json was never saved.
    #[cfg(unix)]
    pub(super) fn merge_runtime_descriptors(
        &mut self,
        root: &Path,
        mut sessions: Vec<forge_runtime::SessionInfo>,
    ) {
        let root = Self::root_key(root);
        let mut known: std::collections::BTreeSet<String> = self
            .inactive
            .iter()
            .chain(self.active.iter())
            .filter_map(|t| t.persistent_id().map(str::to_owned))
            .collect();
        known.extend(
            self.saved_tabs(&root)
                .iter()
                .filter_map(|t| t.runtime_id.clone()),
        );
        sessions.sort_by_key(|s| {
            s.id.rsplit('-')
                .next()
                .and_then(|n| n.parse::<u64>().ok())
                .unwrap_or(u64::MAX)
        });
        for session in sessions {
            if session.workspace.as_deref() != Some(root.as_path())
                || self.runtime_was_closed(&session.id)
                || !known.insert(session.id.clone())
            {
                continue;
            }
            let rank = self.next_rank(&root);
            let group = session
                .coordination
                .as_ref()
                .and_then(|c| self.coordination_group(&root, c));
            if let Some(name) = &group {
                self.insert_group(&root, name, rank);
            }
            self.dormant
                .entry(root.clone())
                .or_default()
                .tabs
                .push(RestorableTab {
                    context_binding: crate::group_context::Binding::Unbound,
                    runtime_id: Some(session.id),
                    profile_id: session.profile_id,
                    sidebar_rank: Some(rank),
                    sidebar_group: group,
                    session_alias: None,
                    agent_name: session.agent_name,
                    label: session.name.unwrap_or_else(|| "Shell".into()),
                    initial_cwd: session.cwd,
                    reported_cwd: None,
                    process_cwd: None,
                    history: None,
                });
        }
    }
    pub(super) fn remove_group_saved(&mut self, root: &Path, name: &str, runtime: Option<&str>) {
        if let Some(group) = self.dormant.get_mut(&Self::root_key(root)) {
            group.tabs.retain(|tab| {
                let remove = tab.sidebar_group.as_deref() == Some(name)
                    && runtime.is_none_or(|id| tab.runtime_id.as_deref() == Some(id));
                if remove {
                    if let Some(id) = &tab.runtime_id {
                        group.manually_detached.remove(id);
                    }
                }
                !remove
            });
        }
    }

    #[cfg(unix)]
    pub(super) fn set_runtime_listing(&mut self, sessions: Option<&[forge_runtime::SessionInfo]>) {
        self.runtime_listing = sessions.map(|sessions| {
            sessions
                .iter()
                .filter_map(|s| {
                    let kind = if s.archived() {
                        DormantKind::Archive
                    } else if s.finishing() {
                        DormantKind::Finishing
                    } else {
                        DormantKind::Background
                    };
                    Some((s.id.clone(), (s.workspace.clone()?, kind)))
                })
                .collect()
        });
    }

    pub(super) fn dormant_kind(&self, root: &Path, tab: &RestorableTab) -> DormantKind {
        let Some(id) = &tab.runtime_id else {
            return if tab.directory().is_dir() {
                DormantKind::Launch
            } else {
                DormantKind::Stale
            };
        };
        let Some(listing) = &self.runtime_listing else {
            return DormantKind::Unverified;
        };
        match listing.get(id) {
            Some((workspace, kind)) if workspace == root => *kind,
            None if tab.offline_group_agent() => DormantKind::Offline,
            _ => DormantKind::Stale,
        }
    }

    pub(super) fn take_saved(&mut self, root: &Path, index: usize) -> Option<RestorableTab> {
        let tabs = &mut self.dormant.get_mut(&Self::root_key(root))?.tabs;
        (index < tabs.len()).then(|| tabs.remove(index))
    }

    pub(super) fn put_saved_back(&mut self, root: &Path, index: usize, tab: RestorableTab) {
        let root = Self::root_key(root);
        if let Some(name) = &tab.sidebar_group {
            let rank = tab.sidebar_rank.unwrap_or_else(|| self.next_rank(&root));
            self.insert_group(&root, name, rank);
        }
        let tabs = &mut self.dormant.entry(root).or_default().tabs;
        tabs.insert(index.min(tabs.len()), tab);
    }

    #[cfg(unix)]
    pub(super) fn manually_detached(&self, root: &Path, id: &str) -> bool {
        self.dormant
            .get(&Self::root_key(root))
            .is_some_and(|group| group.manually_detached.contains(id))
    }

    pub(super) fn mark_reattached(&mut self, root: &Path, id: &str) {
        if let Some(group) = self.dormant.get_mut(&Self::root_key(root)) {
            group.manually_detached.remove(id);
        }
    }

    /// Only persistent sessions can be detached without terminating the child.
    pub(super) fn detach_by_id(&mut self, root: &Path, id: u64) -> bool {
        let root = Self::root_key(root);
        let Some(term) = self.get(id).filter(|term| {
            term.workspace_origin() == Some(root.as_path())
                && !term.ended.load(Ordering::Acquire)
                && term.persistent_id().is_some()
        }) else {
            return false;
        };
        let tab = term.recovery_descriptor(false);
        let runtime_id = tab.runtime_id.clone().unwrap();
        if !self.close_by_id(id) {
            return false;
        }
        if let Some(listing) = &mut self.runtime_listing {
            listing
                .entry(runtime_id.clone())
                .or_insert_with(|| (root.clone(), DormantKind::Background));
        }
        let group = self.dormant.entry(root).or_default();
        group.manually_detached.insert(runtime_id.clone());
        if !group
            .tabs
            .iter()
            .any(|t| t.runtime_id.as_deref() == Some(runtime_id.as_str()))
        {
            group.tabs.push(tab);
            group
                .tabs
                .sort_by_key(|t| t.sidebar_rank.unwrap_or(u64::MAX));
        }
        true
    }

    pub(super) fn clear_saved_history(&mut self) {
        for group in self.dormant.values_mut() {
            for tab in &mut group.tabs {
                tab.history = None;
            }
        }
    }

    pub(super) fn clear_saved(&mut self, root: &Path) {
        let group = self.dormant.entry(Self::root_key(root)).or_default();
        // Keep runtime references: forgetting metadata is not terminating a PTY.
        group.tabs.retain(|tab| tab.runtime_id.is_some());
    }

    /// All visited project groups, including a prior project whose live PTY
    /// was closed while another project was displayed.
    pub(super) fn snapshot_groups(&self, save_history: bool) -> BTreeMap<PathBuf, RestorableGroup> {
        let mut groups = self.dormant.clone();
        // Dormant or inactive project groups are not displayed. The active
        // live panel alone supplies the current visibility.
        for group in groups.values_mut() {
            group.visible = false;
        }

        if !save_history {
            for group in groups.values_mut() {
                for tab in &mut group.tabs {
                    tab.history = None;
                }
            }
        }

        let mut live: Vec<_> = self.inactive.iter().chain(self.active.iter()).collect();
        live.sort_by_key(|t| t.id);
        for term in live {
            if let Some(root) = term.workspace_origin() {
                let group = groups.entry(root.to_path_buf()).or_default();
                // Every live tab shares the current panel presentation. Save
                // the active panel's mode even when it is currently hidden.
                group.maximized = self
                    .active
                    .as_ref()
                    .map_or(term.maximized, |active| active.maximized);
                if self
                    .active
                    .as_ref()
                    .is_some_and(|active| active.id == term.id)
                {
                    group.visible = term.is_visible() && !term.ended.load(Ordering::Acquire);
                    group.selected_rank = term.sidebar_rank;
                }
                if !term.ended.load(Ordering::Acquire) || term.persistent_id().is_some() {
                    group.tabs.push(term.recovery_descriptor(save_history));
                }
            }
        }
        for group in groups.values_mut() {
            let ranks: BTreeMap<_, _> = group
                .groups
                .iter()
                .map(|g| (g.name.clone(), g.rank))
                .collect();
            group.tabs.sort_by_key(|t| {
                let rank = t.sidebar_rank.unwrap_or(u64::MAX);
                (
                    t.sidebar_group
                        .as_ref()
                        .and_then(|name| ranks.get(name))
                        .copied()
                        .unwrap_or(rank),
                    rank,
                )
            });
            // Compatibility projection for old readers; new readers use group records.
            group.named_groups = group.groups.iter().map(|g| g.name.clone()).collect();
            group.collapsed_groups = group
                .groups
                .iter()
                .filter(|g| g.collapsed)
                .map(|g| g.name.clone())
                .collect();
        }
        groups
    }

    pub(super) fn ordered_ids(&self, root: &Path) -> Vec<u64> {
        let mut terms: Vec<_> = self
            .inactive
            .iter()
            .chain(self.active.iter())
            .filter(|t| t.workspace_origin() == Some(root))
            .collect();
        terms.sort_by_key(|t| (t.sidebar_rank.unwrap_or(u64::MAX), t.id));
        terms.into_iter().map(|t| t.id).collect()
    }

    fn next_rank(&self, root: &Path) -> u64 {
        self.inactive
            .iter()
            .chain(self.active.iter())
            .filter(|t| t.workspace_origin() == Some(root))
            .filter_map(|t| t.sidebar_rank)
            .chain(self.saved_tabs(root).iter().filter_map(|t| t.sidebar_rank))
            .chain(
                self.dormant
                    .get(root)
                    .into_iter()
                    .flat_map(|g| g.groups.iter().map(|g| g.rank)),
            )
            .max()
            .map_or(0, |rank| rank.saturating_add(1))
    }

    pub(super) fn group(&self, root: &Path, id: u64) -> Option<&SessionGroup> {
        self.dormant.get(root)?.groups.iter().find(|g| g.id == id)
    }
    pub(super) fn group_id(&self, root: &Path, name: &str) -> Option<u64> {
        self.dormant
            .get(root)?
            .groups
            .iter()
            .find(|g| g.name == name)
            .map(|g| g.id)
    }
    pub(super) fn session_group_id(&self, root: &Path, id: u64) -> Option<u64> {
        self.group_id(root, self.get(id)?.sidebar_group.as_deref()?)
    }
    fn group_mut(&mut self, root: &Path, id: u64) -> Option<&mut SessionGroup> {
        self.dormant
            .get_mut(root)?
            .groups
            .iter_mut()
            .find(|g| g.id == id)
    }
    pub(super) fn set_group_context(&mut self, root: &Path, id: u64, context: u64) -> bool {
        let Some(group) = self.group_mut(root, id) else {
            return false;
        };
        group.shared_context = (id != context).then_some(context);
        true
    }
    fn insert_group(&mut self, root: &Path, name: &str, rank: u64) -> u64 {
        if let Some(id) = self.group_id(root, name) {
            return id;
        }
        let group = self.dormant.entry(root.to_path_buf()).or_default();
        let id = group.next_group_id.max(1);
        group.next_group_id = id.saturating_add(1);
        group.groups.push(SessionGroup {
            id,
            name: name.into(),
            rank,
            collapsed: false,
            shared_context: None,
        });
        id
    }
    #[cfg(test)]
    pub(super) fn collapsed(&self, root: &Path, name: &str) -> bool {
        self.group_id(root, name)
            .and_then(|id| self.group(root, id))
            .is_some_and(|g| g.collapsed)
    }
    pub(super) fn toggle_group(&mut self, root: &Path, id: u64) {
        if let Some(group) = self.group_mut(root, id) {
            group.collapsed = !group.collapsed;
        }
    }
    pub(super) fn group_names(&self, root: &Path) -> Vec<String> {
        self.sidebar_blocks(root)
            .into_iter()
            .filter_map(|b| match b {
                SidebarBlock::Group(id) => self.group(root, id).map(|g| g.name.clone()),
                _ => None,
            })
            .collect()
    }
    pub(super) fn create_group(&mut self, root: &Path, name: &str) -> bool {
        if name.is_empty() || self.group_id(root, name).is_some() {
            return false;
        }
        self.insert_group(root, name, self.next_rank(root));
        true
    }
    #[cfg(test)]
    pub(super) fn empty_group_names(&self, root: &Path) -> Vec<String> {
        self.group_names(root)
            .into_iter()
            .filter(|name| {
                self.group_id(root, name)
                    .is_some_and(|id| self.group_members(root, id).is_empty())
            })
            .collect()
    }
    pub(super) fn group_members(&self, root: &Path, id: u64) -> Vec<u64> {
        let Some(group) = self.group(root, id) else {
            return vec![];
        };
        self.ordered_ids(root)
            .into_iter()
            .filter(|id| {
                self.get(*id).and_then(|t| t.sidebar_group.as_deref()) == Some(group.name.as_str())
            })
            .collect()
    }
    pub(super) fn prunable_members(&self, root: &Path, id: u64) -> Vec<u64> {
        self.group_members(root, id)
            .into_iter()
            .filter(|id| {
                self.get(*id).is_some_and(|term| {
                    !term.is_controller && term.ended.load(std::sync::atomic::Ordering::Acquire)
                })
            })
            .collect()
    }

    pub(super) fn set_group(&mut self, root: &Path, id: u64, name: Option<String>) -> bool {
        let Some(term) = self.get(id).filter(|t| t.workspace_origin() == Some(root)) else {
            return false;
        };
        let old = term.sidebar_group.clone();
        if old == name {
            return true;
        }
        if let Some(name) = &name {
            let rank = if old.is_none() {
                term.sidebar_rank.unwrap_or_else(|| self.next_rank(root))
            } else {
                self.next_rank(root)
            };
            self.insert_group(root, name, rank);
        } else if old.is_some() {
            let rank = self.next_rank(root);
            self.get_mut(id).unwrap().sidebar_rank = Some(rank);
        }
        let context = name
            .as_deref()
            .and_then(|name| self.group_id(root, name))
            .and_then(|id| self.group(root, id))
            .map(|g| g.context_id());
        let term = self.get_mut(id).unwrap();
        // Joining an unbound Agent establishes its existing persistent
        // Context identity once. A visual rearrangement is not a rebind.
        if term.is_agent() && term.context_binding.id().is_none() {
            if let Some(context) = context {
                term.context_binding = crate::group_context::Binding::Bound(context);
            }
        }
        term.sidebar_group = name;
        true
    }
    pub(super) fn expand_group(&mut self, root: &Path, name: &str) {
        if let Some(id) = self.group_id(root, name) {
            if let Some(g) = self.group_mut(root, id) {
                g.collapsed = false;
            }
        }
    }
    fn block_rank(&self, root: &Path, b: SidebarBlock) -> u64 {
        match b {
            SidebarBlock::Group(id) => self.group(root, id).map(|g| g.rank),
            SidebarBlock::Session(id) => self.get(id).and_then(|t| t.sidebar_rank),
            SidebarBlock::Saved(i) => self.saved_tabs(root).get(i).and_then(|t| t.sidebar_rank),
        }
        .unwrap_or(u64::MAX)
    }
    /// One authoritative top-level placement, including dormant standalone records.
    pub(super) fn sidebar_blocks(&self, root: &Path) -> Vec<SidebarBlock> {
        let mut blocks: Vec<_> = self
            .dormant
            .get(root)
            .into_iter()
            .flat_map(|g| g.groups.iter().map(|g| SidebarBlock::Group(g.id)))
            .collect();
        blocks.extend(
            self.ordered_ids(root)
                .into_iter()
                .filter(|id| self.session_group_id(root, *id).is_none())
                .map(SidebarBlock::Session),
        );
        blocks.extend(
            self.saved_tabs(root)
                .iter()
                .enumerate()
                .filter(|(_, t)| {
                    t.sidebar_group
                        .as_deref()
                        .and_then(|name| self.group_id(root, name))
                        .is_none()
                })
                .map(|(i, _)| SidebarBlock::Saved(i)),
        );
        blocks.sort_by_key(|b| self.block_rank(root, *b));
        blocks
    }
    pub(super) fn agent_ids(&self, root: &Path) -> Vec<u64> {
        self.sidebar_blocks(root)
            .into_iter()
            .flat_map(|b| match b {
                SidebarBlock::Group(id) => self.group_members(root, id),
                SidebarBlock::Session(id) => vec![id],
                SidebarBlock::Saved(_) => vec![],
            })
            .collect()
    }
    pub(super) fn member_blocks(&self, root: &Path, id: u64) -> Vec<SidebarBlock> {
        let Some(g) = self.group(root, id) else {
            return vec![];
        };
        let mut members: Vec<_> = self
            .group_members(root, id)
            .into_iter()
            .map(SidebarBlock::Session)
            .collect();
        members.extend(
            self.saved_tabs(root)
                .iter()
                .enumerate()
                .filter(|(_, t)| t.sidebar_group.as_deref() == Some(g.name.as_str()))
                .map(|(i, _)| SidebarBlock::Saved(i)),
        );
        members.sort_by_key(|b| self.block_rank(root, *b));
        members
    }
    fn assign_rank(&mut self, root: &Path, b: SidebarBlock, rank: u64) {
        match b {
            SidebarBlock::Group(id) => self.group_mut(root, id).unwrap().rank = rank,
            SidebarBlock::Session(id) => self.get_mut(id).unwrap().sidebar_rank = Some(rank),
            SidebarBlock::Saved(i) => {
                self.dormant.get_mut(root).unwrap().tabs[i].sidebar_rank = Some(rank)
            }
        }
    }
    /// Reflow only on explicit placement edits; group identity/position does
    /// not depend on the life or visibility of its first member.
    fn reflow(&mut self, root: &Path, blocks: Vec<SidebarBlock>) {
        let selected = self.preferred_rank(root);
        let mut selected_new = None;
        let mut rank = 0;
        for b in blocks {
            let members = match b {
                SidebarBlock::Group(id) => {
                    self.assign_rank(root, b, rank);
                    self.member_blocks(root, id)
                }
                _ => vec![b],
            };
            if members.is_empty() {
                rank += 1;
                continue;
            }
            for member in members {
                if selected == Some(self.block_rank(root, member)) {
                    selected_new = Some(rank);
                }
                self.assign_rank(root, member, rank);
                rank += 1;
            }
        }
        if let Some(g) = self.dormant.get_mut(root) {
            g.selected_rank = selected_new;
        }
    }
    pub(super) fn dissolve_group(&mut self, root: &Path, name: &str) -> bool {
        let Some(id) = self.group_id(root, name) else {
            return false;
        };
        let members = self.member_blocks(root, id);
        let mut blocks = self.sidebar_blocks(root);
        let pos = blocks
            .iter()
            .position(|b| *b == SidebarBlock::Group(id))
            .unwrap();
        blocks.splice(pos..=pos, members);
        for term in self.inactive.iter_mut().chain(self.active.iter_mut()) {
            if term.workspace_origin() == Some(root) && term.sidebar_group.as_deref() == Some(name)
            {
                term.sidebar_group = None;
            }
        }
        if let Some(group) = self.dormant.get_mut(root) {
            for tab in &mut group.tabs {
                if tab.sidebar_group.as_deref() == Some(name) {
                    tab.sidebar_group = None;
                }
            }
            group.groups.retain(|g| g.id != id);
        }
        self.reflow(root, blocks);
        true
    }
    fn visible_blocks(&self, root: &Path) -> Vec<SidebarBlock> {
        self.sidebar_blocks(root)
            .into_iter()
            .filter(|b| !matches!(b, SidebarBlock::Saved(_)))
            .collect()
    }
    pub(super) fn can_move_group(&self, root: &Path, id: u64, down: bool) -> bool {
        let blocks = self.visible_blocks(root);
        blocks
            .iter()
            .position(|b| *b == SidebarBlock::Group(id))
            .is_some_and(|i| if down { i + 1 < blocks.len() } else { i > 0 })
    }
    pub(super) fn move_group(&mut self, root: &Path, id: u64, down: bool) -> bool {
        let visible = self.visible_blocks(root);
        let Some(i) = visible.iter().position(|b| *b == SidebarBlock::Group(id)) else {
            return false;
        };
        let Some(j) = (if down {
            i.checked_add(1).filter(|j| *j < visible.len())
        } else {
            i.checked_sub(1)
        }) else {
            return false;
        };
        self.move_group_to(root, id, visible[j])
    }
    pub(super) fn move_group_to(&mut self, root: &Path, from: u64, to: SidebarBlock) -> bool {
        let mut blocks = self.sidebar_blocks(root);
        let from = SidebarBlock::Group(from);
        let Some(i) = blocks.iter().position(|b| *b == from) else {
            return false;
        };
        let Some(j) = blocks.iter().position(|b| *b == to) else {
            return false;
        };
        if i == j {
            return false;
        }
        blocks.remove(i);
        blocks.insert(j, from);
        self.reflow(root, blocks);
        true
    }
    pub(super) fn rename_group(&mut self, root: &Path, old: &str, new: &str) -> bool {
        let Some(id) = self.group_id(root, old) else {
            return false;
        };
        if old == new {
            return true;
        }
        if self.group_id(root, new).is_some() {
            return false;
        }
        for term in self.inactive.iter_mut().chain(self.active.iter_mut()) {
            if term.workspace_origin() == Some(root) && term.sidebar_group.as_deref() == Some(old) {
                term.sidebar_group = Some(new.into());
            }
        }
        if let Some(g) = self.dormant.get_mut(root) {
            for tab in &mut g.tabs {
                if tab.sidebar_group.as_deref() == Some(old) {
                    tab.sidebar_group = Some(new.into());
                }
            }
        }
        self.group_mut(root, id).unwrap().name = new.into();
        true
    }
    pub(super) fn move_session(
        &mut self,
        root: &Path,
        from: u64,
        to: u64,
        into_group: bool,
    ) -> bool {
        if from == to {
            return false;
        }
        let ids = self.ordered_ids(root);
        let Some(old) = ids.iter().position(|id| *id == from) else {
            return false;
        };
        let Some(new) = ids.iter().position(|id| *id == to) else {
            return false;
        };
        let group = self.get(to).and_then(|t| t.sidebar_group.clone());
        let mut blocks = self.sidebar_blocks(root);
        let source = self
            .session_group_id(root, from)
            .map(SidebarBlock::Group)
            .unwrap_or(SidebarBlock::Session(from));
        let target = self
            .session_group_id(root, to)
            .map(SidebarBlock::Group)
            .unwrap_or(SidebarBlock::Session(to));
        if !self.set_group(root, from, group.clone()) {
            return false;
        }
        if let Some(name) = group {
            // Reorder only the target group's children; unrelated groups stay fixed.
            let gid = self.group_id(root, &name).unwrap();
            let mut members = self.member_blocks(root, gid);
            let from = SidebarBlock::Session(from);
            let to = SidebarBlock::Session(to);
            members.retain(|b| *b != from);
            let at = members.iter().position(|b| *b == to).unwrap();
            members.insert(at + usize::from(old < new || into_group), from);
            let mut ranks: Vec<_> = members.iter().map(|b| self.block_rank(root, *b)).collect();
            ranks.sort_unstable();
            for (b, rank) in members.into_iter().zip(ranks) {
                self.assign_rank(root, b, rank);
            }
        } else {
            let from = SidebarBlock::Session(from);
            let before = blocks.iter().position(|b| *b == source).unwrap();
            let dest = blocks.iter().position(|b| *b == target).unwrap();
            blocks.retain(|b| *b != from);
            let at = blocks.iter().position(|b| *b == target).unwrap();
            blocks.insert(at + usize::from(before < dest), from);
            self.reflow(root, blocks);
        }
        true
    }

    pub(super) fn inactive(&self) -> &[EmbeddedTerminal] {
        &self.inactive
    }

    pub(super) fn get(&self, id: u64) -> Option<&EmbeddedTerminal> {
        self.active
            .as_ref()
            .filter(|term| term.id == id)
            .or_else(|| self.inactive.iter().find(|term| term.id == id))
    }

    pub(super) fn get_mut(&mut self, id: u64) -> Option<&mut EmbeddedTerminal> {
        if self.active.as_ref().is_some_and(|term| term.id == id) {
            self.active.as_mut()
        } else {
            self.inactive.iter_mut().find(|term| term.id == id)
        }
    }

    pub(super) fn live_count(&self) -> usize {
        self.inactive
            .iter()
            .chain(self.active.iter())
            .filter(|t| !t.ended.load(Ordering::Acquire))
            .count()
    }

    #[cfg(unix)]
    pub(super) fn live_process_count(&self, runtime: &[forge_runtime::SessionInfo]) -> usize {
        let local = self
            .inactive
            .iter()
            .chain(self.active.iter())
            .filter(|t| t.persistent_id().is_none() && !t.ended.load(Ordering::Acquire))
            .count();
        local + runtime.iter().filter(|s| !s.archived()).count()
    }

    pub(super) fn can_open(&self, limit: usize) -> bool {
        self.live_count() < limit.clamp(1, 64)
    }

    pub(super) fn install(&mut self, mut next: EmbeddedTerminal) {
        self.remember_active();
        if let Some(root) = next.workspace_origin().map(Path::to_path_buf) {
            if next.sidebar_rank.is_none() {
                next.sidebar_rank = Some(self.next_rank(&root));
            }
            if let Some(name) = &next.sidebar_group {
                self.insert_group(&root, name, next.sidebar_rank.unwrap());
            }
            self.dormant.entry(root).or_default();
        }
        next.maximized = self.active.as_ref().map_or_else(
            || {
                next.workspace_origin()
                    .and_then(|root| self.dormant.get(root))
                    .is_some_and(|group| group.maximized)
            },
            |active| active.maximized,
        );
        if let Some(mut previous) = self.active.take() {
            previous.set_visible(false);
            self.inactive.push(previous);
        }
        // Keep exited scrollback inspectable, with a bounded in-memory archive.
        while self
            .inactive
            .iter()
            .filter(|t| t.ended.load(Ordering::Acquire))
            .count()
            > 16
        {
            if let Some((index, _)) = self
                .inactive
                .iter()
                .enumerate()
                .filter(|(_, t)| t.ended.load(Ordering::Acquire))
                .min_by_key(|(_, t)| t.id)
            {
                let term = self.inactive.remove(index);
                if let Some((root, id)) = term.workspace_origin().zip(term.persistent_id()) {
                    let group = self.dormant.entry(root.to_path_buf()).or_default();
                    if !group
                        .tabs
                        .iter()
                        .any(|tab| tab.runtime_id.as_deref() == Some(id))
                    {
                        group.tabs.push(term.recovery_descriptor(false));
                    }
                }
            } else {
                break;
            }
        }
        next.activate();
        self.active = Some(next);
    }

    pub(super) fn activate_number(&mut self, position: usize) {
        let mut ids: Vec<_> = self
            .inactive
            .iter()
            .chain(self.active.iter())
            .map(|t| t.id)
            .collect();
        ids.sort_unstable();
        if let Some(id) = ids.get(position).copied() {
            self.activate(id);
        }
    }

    pub(super) fn switch(&mut self, backwards: bool) {
        if self.inactive.is_empty() || self.active.is_none() {
            return;
        }
        let index = if backwards {
            self.inactive.len() - 1
        } else {
            0
        };
        self.activate(self.inactive[index].id);
    }

    pub(super) fn activate(&mut self, id: u64) {
        self.remember_active();
        if let Some(term) = self.active.as_mut().filter(|t| t.id == id) {
            term.activate();
            return;
        }
        let Some(index) = self.inactive.iter().position(|term| term.id == id) else {
            return;
        };
        let Some(mut previous) = self.active.take() else {
            return;
        };
        let mut next = self.inactive.remove(index);
        next.activate();
        // Maximization belongs to the displayed panel, not a background PTY.
        next.maximized = previous.maximized;
        previous.set_visible(false);
        self.inactive.push(previous);
        self.active = Some(next);
    }

    pub(super) fn close_active(&mut self) -> bool {
        let Some(previous) = self.active.take() else {
            return false;
        };
        let maximized = previous.maximized;
        if let Some(root) = previous.workspace_origin() {
            self.dormant
                .entry(root.to_path_buf())
                .or_default()
                .maximized = maximized;
        }
        drop(previous);
        if let Some(mut next) = self.inactive.pop() {
            next.maximized = maximized;
            next.activate();
            self.active = Some(next);
        }
        true
    }

    pub(super) fn close_by_id(&mut self, id: u64) -> bool {
        if self.active.as_ref().is_some_and(|t| t.id == id) {
            return self.close_active();
        }
        if let Some(index) = self.inactive.iter().position(|t| t.id == id) {
            self.inactive.remove(index);
            return true;
        }
        false
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn closed_runtime_snapshot_cannot_resurrect_a_removed_group() {
        let dir = tempfile::tempdir().unwrap();
        let root = TerminalSessions::root_key(dir.path());
        let mut state = TerminalSessions::default();
        state.note_runtime_closed("generation-3");
        let info = |id: &str| forge_runtime::SessionInfo {
            id: id.into(),
            workspace: Some(root.clone()),
            profile_id: None,
            name: None,
            agent_name: None,
            agent_name_custom: false,
            is_agent: true,
            coordination: Some(forge_runtime::Coordination::Child {
                parent: "parent".into(),
                controller: "parent".into(),
                group: "Review".into(),
            }),
            pid: Some(12),
            cwd: root.clone(),
            rows: 24,
            cols: 80,
            exit_code: None,
            eof: Some(false),
            archive_bytes: None,
            checkpoint_bytes: None,
        };
        state.merge_runtime_descriptors(&root, vec![info("generation-3")]);
        assert!(state.group_id(&root, "Review").is_none());
        assert!(state.saved_tabs(&root).is_empty());
        state.merge_runtime_descriptors(&root, vec![info("generation-4")]);
        assert_eq!(state.saved_tabs(&root).len(), 1);
    }

    #[test]
    fn ended_background_session_does_not_consume_live_budget() {
        let dir = tempfile::tempdir().unwrap();
        let notify = Arc::new(tokio::sync::Notify::new());
        let mut sessions = TerminalSessions::default();
        sessions.install(EmbeddedTerminal::start(dir.path(), 80, 12, notify.clone()).unwrap());
        let first = sessions.active.as_ref().unwrap().id;
        assert!(!sessions.can_open(1));
        sessions
            .active
            .as_ref()
            .unwrap()
            .ended
            .store(true, Ordering::Release);
        assert!(sessions.can_open(1));
        sessions.install(EmbeddedTerminal::start(dir.path(), 80, 12, notify).unwrap());
        assert_eq!(sessions.live_count(), 1);
        assert!(sessions.get(first).is_some());
        assert!(!sessions.can_open(1));
    }

    #[tokio::test]
    async fn tabs_keep_panel_maximization_and_background_sessions_unfocused() {
        let dir = tempfile::tempdir().unwrap();
        let notify = Arc::new(tokio::sync::Notify::new());
        let mut sessions = TerminalSessions::default();
        sessions.install(EmbeddedTerminal::start(dir.path(), 80, 12, notify.clone()).unwrap());
        let first_id = sessions.active.as_ref().unwrap().id;
        sessions.active.as_mut().unwrap().maximized = true;
        sessions.install(EmbeddedTerminal::start(dir.path(), 80, 12, notify).unwrap());
        let second_id = sessions.active.as_ref().unwrap().id;
        assert!(sessions.active.as_ref().unwrap().maximized);
        assert!(!sessions.inactive()[0].is_focused());
        assert!(!sessions.inactive()[0].is_visible());
        sessions.active.as_mut().unwrap().maximized = false;
        sessions.activate(first_id);
        assert_eq!(sessions.active.as_ref().unwrap().id, first_id);
        assert!(!sessions.active.as_ref().unwrap().maximized);
        sessions.active.as_mut().unwrap().maximized = true;
        assert!(sessions.close_active());
        assert_eq!(sessions.active.as_ref().unwrap().id, second_id);
        assert!(sessions.active.as_ref().unwrap().maximized);
        assert!(sessions.active.as_ref().unwrap().is_focused());
        assert!(sessions.inactive().is_empty());
    }
}
