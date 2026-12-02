//! Owns tab lifecycle; inactive PTYs stay alive but cannot receive focus.
use super::embedded_terminal::{EmbeddedTerminal, RestorableTab};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::atomic::Ordering,
};

/// Panel geometry belongs to the shared terminal panel, not to individual PTYs.
#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub(super) struct RestorableGroup {
    pub(super) tabs: Vec<RestorableTab>,
    #[serde(default)]
    pub(super) maximized: bool,
    #[serde(default)]
    pub(super) visible: bool,
}

#[derive(Default)]
pub(super) struct TerminalSessions {
    // The workbench may route input and render the active PTY; all tab
    // lifecycle operations and inactive-session mutation stay here.
    pub(super) active: Option<EmbeddedTerminal>,
    inactive: Vec<EmbeddedTerminal>,
    dormant: BTreeMap<PathBuf, RestorableGroup>,
}

impl TerminalSessions {
    pub(super) fn root_key(root: &Path) -> PathBuf {
        root.canonicalize().unwrap_or_else(|_| root.to_path_buf())
    }

    pub(super) fn has_loaded(&self, root: &Path) -> bool {
        self.dormant.contains_key(&Self::root_key(root))
    }

    pub(super) fn restore_descriptors(&mut self, root: &Path, mut group: RestorableGroup) {
        group.tabs.truncate(8);
        self.dormant.entry(Self::root_key(root)).or_insert(group);
    }

    pub(super) fn saved_tabs(&self, root: &Path) -> &[RestorableTab] {
        self.dormant
            .get(&Self::root_key(root))
            .map_or(&[], |group| group.tabs.as_slice())
    }

    pub(super) fn take_saved(&mut self, root: &Path, index: usize) -> Option<RestorableTab> {
        let tabs = &mut self.dormant.get_mut(&Self::root_key(root))?.tabs;
        (index < tabs.len()).then(|| tabs.remove(index))
    }

    pub(super) fn put_saved_back(&mut self, root: &Path, index: usize, tab: RestorableTab) {
        let tabs = &mut self.dormant.entry(Self::root_key(root)).or_default().tabs;
        tabs.insert(index.min(tabs.len()), tab);
    }

    pub(super) fn project_tab_count(&self, root: &Path) -> usize {
        let root = Self::root_key(root);
        self.dormant.get(&root).map_or(0, |group| group.tabs.len())
            + self
                .inactive
                .iter()
                .chain(self.active.iter())
                .filter(|t| {
                    t.workspace_origin() == Some(root.as_path()) && !t.ended.load(Ordering::Acquire)
                })
                .count()
    }

    pub(super) fn clear_saved_history(&mut self) {
        for group in self.dormant.values_mut() {
            for tab in &mut group.tabs {
                tab.history = None;
            }
        }
    }

    pub(super) fn clear_saved(&mut self, root: &Path) {
        self.dormant
            .entry(Self::root_key(root))
            .or_default()
            .tabs
            .clear();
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
                }
                if !term.ended.load(Ordering::Acquire) && group.tabs.len() < 8 {
                    group.tabs.push(term.recovery_descriptor(save_history));
                }
            }
        }
        groups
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

    pub(super) fn can_open(&self, limit: usize) -> bool {
        self.live_count() < limit.clamp(1, 64)
    }

    pub(super) fn install(&mut self, mut next: EmbeddedTerminal) {
        if let Some(root) = next.workspace_origin() {
            self.dormant.entry(root.to_path_buf()).or_default();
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
                self.inactive.remove(index);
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
