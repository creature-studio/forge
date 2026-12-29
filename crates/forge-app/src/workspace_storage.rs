//! Persistence consumes owner snapshots. Owners do not depend on storage.
//! Only explicit lifecycle boundaries load/save. No PTY bytes or commands.
use super::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::{
    collections::{HashMap, HashSet},
    fs::{File, OpenOptions},
};

mod shared_groups;
use shared_groups::{SharedGroups, Stamp};

const VERSION: u32 = 1;
const MAX_BYTES: u64 = 1024 * 1024;
const MAX_TERMINAL_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
struct Snapshot {
    version: u32,
    root: PathBuf,
    layout: layout_state::LayoutSnapshot,
    files: files_state::FileNavigation,
    #[serde(default)]
    git: GitSidebarSnapshot,
}

#[derive(Serialize, Deserialize)]
struct GitSidebarSnapshot {
    changes_percent: u16,
    history_expanded: bool,
}

impl Default for GitSidebarSnapshot {
    fn default() -> Self {
        Self {
            changes_percent: 60,
            history_expanded: history::HistoryState::default().expanded(),
        }
    }
}

#[derive(Serialize, Deserialize)]
struct TerminalSnapshot {
    version: u32,
    root: PathBuf,
    #[serde(flatten)]
    group: terminal_sessions::RestorableGroup,
}

pub(super) struct Store {
    directory: PathBuf,
    // Hold the nonblocking OS lock for every visited project until exit.
    // A denied session cannot later overwrite a newer snapshot.
    leases: HashMap<PathBuf, Option<File>>,
    protected_files: HashSet<PathBuf>,
    shared_baselines: std::sync::Mutex<HashMap<PathBuf, (SharedGroups, Stamp)>>,
    written: std::sync::Mutex<HashMap<PathBuf, [u8; 32]>>,
}

impl Drop for Store {
    fn drop(&mut self) {
        // A concurrent PTY spawn can briefly inherit the open file
        // description before exec closes it. Explicitly release our lock.
        for file in self.leases.values().flatten() {
            let _ = file.unlock();
        }
    }
}

impl Store {
    pub(super) fn user() -> Option<Self> {
        Some(Self::new(
            forge_config::user_directory()?.join("workspaces"),
        ))
    }

    fn new(directory: PathBuf) -> Self {
        Self {
            directory,
            leases: HashMap::new(),
            protected_files: HashSet::new(),
            shared_baselines: Default::default(),
            written: Default::default(),
        }
    }

    pub(super) fn claim(&mut self, root: &Path) -> Result<()> {
        let (identity, path) = self.identity(root)?;
        if let Some(lease) = self.leases.get(&identity) {
            anyhow::ensure!(
                lease.is_some(),
                "Workspace state is read-only in this instance"
            );
            return Ok(());
        }
        let result = (|| -> Result<File> {
            let parent = path.parent().expect("workspace parent");
            std::fs::create_dir_all(parent)?;
            let file = OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(parent.join("writer.lock"))?;
            file.try_lock()
                .map_err(|e| anyhow::anyhow!("Workspace state lock unavailable: {e}"))?;
            Ok(file)
        })();
        match result {
            Ok(file) => {
                self.leases.insert(identity, Some(file));
                Ok(())
            }
            Err(error) => {
                self.leases.insert(identity, None);
                Err(error)
            }
        }
    }

    fn require_writer(&self, root: &Path) -> Result<()> {
        anyhow::ensure!(
            self.leases.get(root).is_some_and(Option::is_some),
            "Workspace state is read-only in this instance"
        );
        Ok(())
    }

    /// Preserve records that could not be decoded or are from a newer
    /// schema. Layout and terminal records remain independently writable.
    fn protect(&mut self, root: &Path, filename: &str) {
        if let Ok((_, path)) = self.identity(root) {
            self.protected_files.insert(path.with_file_name(filename));
        }
    }

    fn require_valid_record(&self, path: &Path) -> Result<()> {
        anyhow::ensure!(
            !self.protected_files.contains(path),
            "Unrecognized state preserved at {}",
            path.display()
        );
        Ok(())
    }

    fn identity(&self, root: &Path) -> Result<(PathBuf, PathBuf)> {
        let root = root.canonicalize()?;
        let key = format!("{:x}", Sha256::digest(root.as_os_str().as_encoded_bytes()));
        Ok((root, self.directory.join(key).join("workspace.json")))
    }

    fn load(&self, root: &Path) -> Result<Option<Snapshot>> {
        let (identity, path) = self.identity(root)?;
        let Some(state): Option<Snapshot> = read_json(&path, MAX_BYTES)? else {
            return Ok(None);
        };
        anyhow::ensure!(
            state.version == VERSION && state.root == identity,
            "workspace state identity/version mismatch"
        );
        Ok(Some(state))
    }

    fn save(
        &self,
        root: &Path,
        layout: layout_state::LayoutSnapshot,
        files: files_state::FileNavigation,
        git: GitSidebarSnapshot,
    ) -> Result<()> {
        let (root, path) = self.identity(root)?;
        self.require_writer(&root)?;
        self.require_valid_record(&path)?;
        self.write_changed(
            &path,
            &Snapshot {
                version: VERSION,
                root,
                layout,
                files,
                git,
            },
            MAX_BYTES,
        )
    }

    fn write_changed(&self, path: &Path, value: &impl Serialize, max_bytes: u64) -> Result<()> {
        let bytes = serde_json::to_vec(value)?;
        anyhow::ensure!(bytes.len() as u64 <= max_bytes, "workspace state too large");
        let digest: [u8; 32] = Sha256::digest(&bytes).into();
        if self.written.lock().unwrap().get(path) == Some(&digest) && path.is_file() {
            return Ok(());
        }
        write_bytes(path, &bytes)?;
        self.written
            .lock()
            .unwrap()
            .insert(path.to_path_buf(), digest);
        Ok(())
    }

    pub(super) fn terminal_snapshot_path(&self, root: &Path) -> Result<PathBuf> {
        Ok(self.identity(root)?.1.with_file_name("groups.json"))
    }

    fn load_legacy_tabs(&self, root: &Path) -> Result<terminal_sessions::RestorableGroup> {
        let (identity, path) = self.identity(root)?;
        let Some(state): Option<TerminalSnapshot> =
            read_json(&path.with_file_name("terminals.json"), MAX_TERMINAL_BYTES)?
        else {
            return Ok(terminal_sessions::RestorableGroup::default());
        };
        anyhow::ensure!(
            state.version == VERSION && state.root == identity,
            "terminal state identity/version mismatch"
        );
        Ok(state.group)
    }

    pub(super) fn load_tabs(&self, root: &Path) -> Result<terminal_sessions::RestorableGroup> {
        let shared = self.load_shared_groups(root)?;
        // Once shared authority exists, an absent/broken old window record
        // must not hide its groups or bindings. The App separately protects
        // malformed presentation files from replacement.
        let mut local = self.load_legacy_tabs(root).unwrap_or_default();
        // Legacy presentations used sparse first-member ranks. Normalize
        // selected/index ranks before the independent registry adds modern
        // Group records, otherwise restore_descriptors cannot detect them.
        if local.groups.is_empty() && local.next_group_id == 0 {
            local.selected_rank = local.selected_rank.and_then(|rank| {
                local
                    .tabs
                    .iter()
                    .position(|tab| tab.sidebar_rank == Some(rank))
                    .map(|i| i as u64)
            });
            for (i, tab) in local.tabs.iter_mut().enumerate() {
                tab.sidebar_rank = Some(i as u64);
            }
        }
        Ok(shared.overlay(local))
    }

    /// Group authority, independent of any window snapshot being readable.
    pub(super) fn load_group_tabs(
        &self,
        root: &Path,
    ) -> Result<terminal_sessions::RestorableGroup> {
        self.read_group_tabs(root)
    }

    fn save_tabs(&self, root: &Path, group: terminal_sessions::RestorableGroup) -> Result<()> {
        let (root, path) = self.identity(root)?;
        self.require_writer(&root)?;
        let path = path.with_file_name("terminals.json");
        self.require_valid_record(&path)?;
        self.write_changed(
            &path,
            &TerminalSnapshot {
                version: VERSION,
                root,
                group,
            },
            MAX_TERMINAL_BYTES,
        )
    }
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path, max_bytes: u64) -> Result<Option<T>> {
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let mut bytes = Vec::new();
    file.take(max_bytes + 1).read_to_end(&mut bytes)?;
    anyhow::ensure!(bytes.len() as u64 <= max_bytes, "workspace state too large");
    Ok(Some(serde_json::from_slice(&bytes)?))
}

fn write_bytes(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path.parent().expect("workspace file parent");
    std::fs::create_dir_all(parent)?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    temp.persist(path)?;
    Ok(())
}

impl App {
    /// Atomically replace one offline launch record on disk. Do not mutate
    /// the in-memory old descriptor until this exact workspace save succeeds.
    pub(super) fn persist_offline_replacement(
        &mut self,
        root: &Path,
        old_id: &str,
        new_id: &str,
    ) -> anyhow::Result<()> {
        let store = self
            .workspace_storage
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("Workspace persistence unavailable"))?;
        let mut groups = self.terminals.snapshot_groups(self.config.terminal_history);
        let mut group = groups
            .remove(root)
            .ok_or_else(|| anyhow::anyhow!("Workspace terminal snapshot unavailable"))?;
        anyhow::ensure!(
            group
                .tabs
                .iter()
                .filter(|t| t.runtime_id.as_deref() == Some(old_id))
                .count()
                == 1
                && group
                    .tabs
                    .iter()
                    .filter(|t| t.runtime_id.as_deref() == Some(new_id))
                    .count()
                    == 1,
            "Offline replacement snapshot identity mismatch"
        );
        group
            .tabs
            .retain(|tab| tab.runtime_id.as_deref() != Some(old_id));
        group.manually_detached.remove(old_id);
        // Offline launch replacement also changes a window recovery record;
        // preserve the existing writer/commit guard and leave in-memory
        // descriptors untouched until the caller confirms the replacement.
        store.claim(root)?;
        let shared = store.save_shared_groups(root, &group)?;
        store.save_tabs(root, shared.overlay(group))
    }

    pub(super) fn save_workspace_state(&mut self) -> bool {
        let Some(store) = &mut self.workspace_storage else {
            // Pure UI unit fixtures explicitly disable persistence and test
            // only their in-memory projection. Actual Store fixtures and
            // PTY integration tests exercise the transaction path; shipping
            // builds never report Group edits successful without a Store.
            #[cfg(test)]
            return true;
            #[cfg(not(test))]
            {
                self.session.status = "Group persistence unavailable".into();
                return false;
            }
        };
        let mut errors = Vec::new();
        if let Err(error) = store.claim(self.files.root()).and_then(|()| {
            store.save(
                self.files.root(),
                self.layout_state.snapshot(),
                self.files.navigation_snapshot(),
                GitSidebarSnapshot {
                    changes_percent: self.scm.changes_percent,
                    history_expanded: self.history.expanded(),
                },
            )
        }) {
            errors.push(format!(
                "Window layout save: {error} (Group state is shared)"
            ));
        }
        // Independently persist all visited PTY groups, never move a live
        // terminal to the currently visible project's identity.
        let active_root = terminal_sessions::TerminalSessions::root_key(self.files.root());
        let groups = self.terminals.snapshot_groups(self.config.terminal_history);
        let mut group_ok = true;
        for (root, group) in groups {
            // Group state is independent of the lifetime window writer lease.
            // Compare against this window's last observed authority, merge only
            // changed identities, and repaint the authoritative result.
            let shared = match store.save_shared_groups(&root, &group) {
                Ok(shared) => shared,
                Err(error) => {
                    if root == active_root {
                        group_ok = false;
                    }
                    let status = format!("Group state not saved: {error}; refresh and retry");
                    self.session.status = status.clone();
                    errors.push(status);
                    if let Ok(current) = store.load_shared_groups(&root) {
                        self.terminals
                            .apply_shared_groups(&root, current.overlay(group));
                    }
                    continue;
                }
            };
            let merged = shared.overlay(group);
            self.terminals.apply_shared_groups(&root, merged.clone());
            if let Err(error) = store
                .claim(&root)
                .and_then(|()| store.save_tabs(&root, merged))
            {
                errors.push(format!(
                    "Window terminal layout {}: {error} (Group state is shared)",
                    root.display()
                ));
            }
        }
        self.session.persistence_error = (!errors.is_empty()).then(|| errors.join("; "));
        group_ok
    }

    pub(super) fn shared_placement_exists(
        &self,
        root: &Path,
        id: u64,
        context: u64,
    ) -> Result<bool> {
        #[cfg(test)]
        if self.workspace_storage.is_none() {
            return Ok(self
                .terminals
                .group(root, id)
                .is_some_and(|g| g.context_id() == context));
        }
        let store = self
            .workspace_storage
            .as_ref()
            .context("Group persistence unavailable")?;
        store.shared_placement_exists(root, id, context)
    }

    pub(super) fn shared_groups_changed(&self) -> bool {
        self.workspace_storage
            .as_ref()
            .is_some_and(|store| store.shared_groups_changed(self.files.root()))
    }

    /// Pull authoritative peer-window edits without replacing a local PTY,
    /// active selection, or input draft. Called before Group mutations and on
    /// the existing cheap Group metadata tick.
    pub(super) fn refresh_shared_groups(&mut self) -> bool {
        let root = terminal_sessions::TerminalSessions::root_key(self.files.root());
        let Some(store) = &self.workspace_storage else {
            #[cfg(test)]
            return true;
            #[cfg(not(test))]
            {
                self.session.status = "Group persistence unavailable".into();
                return false;
            }
        };
        if !store.shared_groups_changed(&root) {
            return true;
        }
        match store.load_shared_groups(&root) {
            Ok(shared) => {
                let snapshot = self
                    .terminals
                    .snapshot_groups(self.config.terminal_history)
                    .remove(&root)
                    .unwrap_or_default();
                self.terminals
                    .apply_shared_groups(&root, shared.overlay(snapshot));
                true
            }
            Err(error) => {
                self.session.status = format!("Group state unavailable: {error}");
                false
            }
        }
    }

    pub(super) fn restore_workspace_state(&mut self) {
        let Some(store) = &mut self.workspace_storage else {
            return;
        };
        let root = self.files.root().to_path_buf();
        if let Err(error) = store.claim(&root) {
            let message = format!("Workspace persistence read-only: {error}");
            self.session.status = message.clone();
            self.session.write_status = Some(message);
        }
        if store.load_legacy_tabs(&root).is_err() {
            store.protect(&root, "terminals.json");
        }
        let loaded = if self.terminals.has_loaded(&root) {
            None
        } else {
            Some(store.load_tabs(&root))
        };
        let layout = store.load(&root);
        if layout.is_err() {
            store.protect(&root, "workspace.json");
        }
        if loaded.as_ref().is_some_and(Result::is_err) {
            store.protect(&root, "terminals.json");
        }
        match layout {
            Ok(Some(snapshot)) => {
                self.layout_state.restore(snapshot.layout);
                self.scm.changes_percent = snapshot.git.changes_percent.clamp(10, 90);
                self.history.set_expanded(snapshot.git.history_expanded);
                if self.in_git_sidebar() && self.history.expanded() {
                    self.request_history();
                }
                let navigation = FilesState::validate_navigation(&root, snapshot.files);
                self.files
                    .restore_workspace(root.clone(), Some(&navigation));
                // Restore selection/expansion, not an old preview or PTY.
                self.initialize_workspace_listing();
            }
            Ok(None) => self
                .layout_state
                .restore(layout_state::LayoutState::default().snapshot()),
            Err(error) => {
                self.session.status = format!("Workspace restore: {error}; original preserved");
            }
        }
        match loaded {
            Some(Ok(mut group)) => {
                if !self.config.terminal_history {
                    for tab in &mut group.tabs {
                        tab.history = None;
                    }
                }
                self.terminals.restore_descriptors(self.files.root(), group);
            }
            Some(Err(error)) => {
                self.session.status =
                    format!("Terminal state restore: {error}; original preserved");
            }
            None => {}
        }
        #[cfg(unix)]
        {
            match embedded_terminal::EmbeddedTerminal::persistent_sessions() {
                Ok(sessions) => self.terminals.merge_runtime_descriptors(&root, sessions),
                Err(error) => {
                    self.session.status = format!("Cannot discover live runtime sessions: {error}")
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn finish_lists(app: &mut App) {
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                app.poll_pending_list();
                app.poll_pending_preview();
                if app.files.pending_lists.is_empty() {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
    }

    #[test]
    fn concurrent_workspace_writer_cannot_overwrite_after_first_exits() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        std::fs::create_dir(&root).unwrap();
        let other_root = dir.path().join("other");
        std::fs::create_dir(&other_root).unwrap();
        let mut first = Store::new(dir.path().join("state"));
        let mut second = Store::new(dir.path().join("state"));
        first.claim(&root).unwrap();
        assert!(second.claim(&root).is_err());
        second.claim(&other_root).unwrap();
        first
            .save_tabs(&root, terminal_sessions::RestorableGroup::default())
            .unwrap();
        assert!(second
            .save_tabs(&root, terminal_sessions::RestorableGroup::default())
            .is_err());
        drop(first);
        assert!(second.claim(&root).is_err());
        let mut third = Store::new(dir.path().join("state"));
        third.claim(&root).unwrap();
        third
            .save_tabs(&root, terminal_sessions::RestorableGroup::default())
            .unwrap();
    }

    #[tokio::test]
    async fn unreadable_state_files_remain_unchanged_on_exit() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("project");
        std::fs::create_dir(&root).unwrap();
        let mut app = create_workspace_at(ColorMode::Ansi16, root.clone());
        let store = Store::new(temp.path().join("state"));
        let (_, path) = store.identity(&root).unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let future = serde_json::json!({
            "version": 999, "root": root.canonicalize().unwrap(),
            "layout": app.layout_state.snapshot(),
            "files": app.files.navigation_snapshot(),
        });
        let original = serde_json::to_vec(&future).unwrap();
        std::fs::write(&path, &original).unwrap();
        let terminals = path.with_file_name("terminals.json");
        std::fs::write(&terminals, b"{broken terminal history").unwrap();
        app.workspace_storage = Some(store);
        app.restore_workspace_state();
        // Opening a new shell must not replace an unreadable saved record.
        app.open_terminal_here(&root);
        app.save_workspace_state();
        assert_eq!(std::fs::read(&path).unwrap(), original);
        assert_eq!(
            std::fs::read(&terminals).unwrap(),
            b"{broken terminal history"
        );
        drop(app);

        // A bad layout record does not block saving a valid terminal record.
        std::fs::remove_file(&terminals).unwrap();
        let mut app = create_workspace_at(ColorMode::Ansi16, root.clone());
        app.workspace_storage = Some(Store::new(temp.path().join("state")));
        app.restore_workspace_state();
        app.save_workspace_state();
        assert_eq!(std::fs::read(&path).unwrap(), original);
        assert!(app
            .workspace_storage
            .as_ref()
            .unwrap()
            .load_tabs(&root)
            .is_ok());
    }

    #[tokio::test]
    async fn independent_workspace_restart_restores_layout_and_file_identity() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("data");
        let a = temp.path().join("a");
        let b = temp.path().join("b");
        std::fs::create_dir_all(a.join("nested")).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        let file = a.join("nested/source.rs");
        std::fs::write(&file, "fn main() {}").unwrap();
        std::fs::write(b.join("other.txt"), "other").unwrap();
        let mut app = create_workspace_at(ColorMode::Ansi16, a.clone());
        app.workspace_storage = Some(Store::new(dir.clone()));
        app.reveal_file(file.clone(), 1);
        finish_lists(&mut app).await;
        assert_eq!(app.files.selected_entry().unwrap().path, file);
        app.layout_state.geometry.window.width = 120;
        app.layout_state.adjust_sidebar(12);
        app.layout_state.set_sidebar_visible(false);
        app.layout_state
            .set_terminal_position(layout_state::TerminalPosition::Custom);
        app.layout_state
            .edit_custom(layout_state::LayoutHeaderAction::Rotate);
        app.layout_state
            .edit_custom(layout_state::LayoutHeaderAction::Swap);
        app.layout_state.geometry.window.height = 40;
        app.layout_state.geometry.header = ratatui::layout::Rect::new(0, 0, 120, 1);
        app.layout_state.geometry.footer = ratatui::layout::Rect::new(0, 37, 120, 3);
        app.layout_state.resize_terminal_at(13);
        let custom = app.layout_state.custom();
        app.scm.changes_percent = 73;
        app.history.set_expanded(false);
        app.save_workspace_state();
        drop(app);

        let mut other = create_workspace_at(ColorMode::Ansi16, b.clone());
        other.workspace_storage = Some(Store::new(dir.clone()));
        other.restore_workspace_state();
        assert_eq!(other.layout_state.sidebar_width(), 30);
        assert_eq!(other.scm.changes_percent, 60);
        assert!(other.history.expanded());
        assert!(other.layout_state.sidebar_visible());
        assert_eq!(
            other.layout_state.terminal_position(),
            layout_state::TerminalPosition::Main
        );
        assert_eq!(
            other.layout_state.custom(),
            layout_state::CustomLayout::default()
        );
        other.save_workspace_state();
        drop(other);

        let mut restored = create_workspace_at(ColorMode::Ansi16, a.clone());
        restored.workspace_storage = Some(Store::new(dir.clone()));
        restored.restore_workspace_state();
        finish_lists(&mut restored).await;
        assert_eq!(restored.layout_state.sidebar_width(), 42);
        assert_eq!(restored.scm.changes_percent, 73);
        assert!(!restored.history.expanded());
        assert!(!restored.layout_state.sidebar_visible());
        assert_eq!(
            restored.layout_state.terminal_position(),
            layout_state::TerminalPosition::Custom
        );
        assert_eq!(restored.layout_state.custom(), custom);
        let plan = restored
            .layout_state
            .plan(120, 40, PaneFocus::Preview, true, false, 5);
        assert_eq!(plan.split.unwrap().terminal_size, 12);
        assert_eq!(restored.files.selected_entry().unwrap().path, file);
        assert!(restored.terminals.active.is_none());

        // Corruption must not break app startup or affect another project.
        let (_, state) = restored
            .workspace_storage
            .as_ref()
            .unwrap()
            .identity(&a)
            .unwrap();
        std::fs::write(&state, "broken json").unwrap();
        assert!(restored
            .workspace_storage
            .as_ref()
            .unwrap()
            .load(&a)
            .is_err());
        assert!(restored
            .workspace_storage
            .as_ref()
            .unwrap()
            .load(&b)
            .unwrap()
            .is_some());
    }

    #[cfg(unix)]
    #[test]
    fn agent_unchanged_snapshot_skips_disk_replacement() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("repo");
        std::fs::create_dir(&root).unwrap();
        let mut store = Store::new(temp.path().join("state"));
        store.claim(&root).unwrap();
        let group = terminal_sessions::RestorableGroup::default();
        store.save_tabs(&root, group.clone()).unwrap();
        let (_, file) = store.identity(&root).unwrap();
        let file = file.with_file_name("terminals.json");
        let before = std::fs::metadata(&file).unwrap().modified().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(30));
        store.save_tabs(&root, group.clone()).unwrap();
        assert_eq!(
            std::fs::metadata(&file).unwrap().modified().unwrap(),
            before
        );
        std::fs::remove_file(&file).unwrap();
        store.save_tabs(&root, group).unwrap();
        assert!(file.is_file());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn group_context_binding_survives_move_and_can_be_shared() {
        use crate::group_context::Binding;
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("repo");
        std::fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let executable = temp.path().join("agy");
        std::fs::write(&executable, "#!/bin/sh\nexec /bin/sh -i\n").unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut app = create_workspace_at(ColorMode::Ansi16, root.clone());
        app.workspace_storage = Some(Store::new(temp.path().join("state")));
        app.config.terminal = forge_config::TerminalConfig::default();
        app.config.terminal_persistence = forge_config::TerminalPersistence::Off;
        app.config.max_live_sessions = 16;
        app.switch_desktop(desktop::Desktop::Agent);
        assert!(app.create_agent_group("One"));
        assert!(app.create_agent_group("Two"));
        let one = app.terminals.group_id(&root, "One").unwrap();
        let two = app.terminals.group_id(&root, "Two").unwrap();
        let one_file = crate::group_context::ensure_file(&root, one).unwrap();
        let two_file = crate::group_context::ensure_file(&root, two).unwrap();
        std::fs::write(&one_file, "first").unwrap();
        std::fs::write(&two_file, "second").unwrap();
        app.shell_profiles = Some(vec![embedded_terminal::shell::ShellProfile {
            id: "fixture:agy".into(),
            name: "AGY fixture".into(),
            is_agent: true,
            command: executable,
            args: vec![],
            env: Default::default(),
            cwd: None,
        }]);
        app.choose_group_agent_profile(root.clone(), one, 0);
        let id = app.terminals.active.as_ref().unwrap().id;
        assert_eq!(
            app.terminals.active.as_ref().unwrap().context_binding,
            Binding::Bound(one)
        );
        let rule =
            std::fs::read_to_string(root.join(format!(".forge/contexts/{one}/agy/AGENTS.md")))
                .unwrap();
        assert!(rule.contains(one_file.to_str().unwrap()));
        assert!(app.set_session_group(id, "Two"));
        assert_eq!(
            app.terminals.get(id).unwrap().context_binding,
            Binding::Bound(one)
        );
        assert!(app.set_session_group(id, ""));
        assert_eq!(
            app.terminals.get(id).unwrap().context_binding,
            Binding::Bound(one)
        );
        assert!(app.bind_group_context(&root, two, "One"));
        app.choose_group_agent_profile(root.clone(), two, 0);
        let other = app.terminals.active.as_ref().unwrap().id;
        assert_eq!(
            app.terminals.active.as_ref().unwrap().context_binding,
            Binding::Bound(one)
        );
        assert!(app.bind_group_context(&root, two, ""));
        assert_eq!(
            app.terminals.get(other).unwrap().context_binding,
            Binding::Bound(one)
        );
        let saved = app
            .workspace_storage
            .as_ref()
            .unwrap()
            .load_tabs(&root)
            .unwrap();
        assert_eq!(
            saved
                .tabs
                .iter()
                .filter(|t| t.context_binding == Binding::Bound(one))
                .count(),
            2
        );
        assert!(!root.join(".forge/sessions").exists());
        app.close_terminal_tab_now(id);
        app.close_terminal_tab_now(other);
        assert_eq!(std::fs::read_to_string(&one_file).unwrap(), "first");
        assert_eq!(std::fs::read_to_string(&two_file).unwrap(), "second");
        assert!(
            app.session.persistence_error.is_none(),
            "{:?}",
            app.session.persistence_error
        );
    }

    #[test]
    fn agent_snapshot_round_trips_more_than_eight_sessions_and_selected_rank() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("repo");
        std::fs::create_dir(&root).unwrap();
        // Group metadata helpers consume the same canonical root as the UI.
        let root = terminal_sessions::TerminalSessions::root_key(&root);
        let mut store = Store::new(temp.path().join("state"));
        store.claim(&root).unwrap();
        let tabs = (0..12)
            .map(|i| embedded_terminal::RestorableTab {
                context_binding: crate::group_context::Binding::Unbound,
                runtime_id: None,
                profile_id: None,
                sidebar_rank: Some(i * 2),
                sidebar_group: None,
                session_alias: None,
                agent_name: None,
                label: format!("shell-{i}"),
                initial_cwd: root.clone(),
                reported_cwd: None,
                process_cwd: None,
                history: None,
            })
            .collect();
        let group = terminal_sessions::RestorableGroup {
            tabs,
            selected_rank: Some(18),
            named_groups: vec!["Empty".into()],
            ..Default::default()
        };
        store.save_tabs(&root, group).unwrap();
        let loaded = store.load_tabs(&root).unwrap();
        assert_eq!(loaded.tabs.len(), 12);
        let mut sessions = terminal_sessions::TerminalSessions::default();
        sessions.restore_descriptors(&root, loaded);
        assert_eq!(sessions.preferred_rank(&root), Some(9));
        assert_eq!(sessions.empty_group_names(&root), ["Empty"]);
    }

    const CWD_PROBE_TEST: &str = "workspace_storage::tests::terminal_cwd_probe_child";

    /// Only the explicit child test-harness invocation writes a fixture
    /// marker; a normal workspace test run does not launch another process.
    #[test]
    fn terminal_cwd_probe_child() {
        let exact = std::env::args_os().any(|arg| arg == "--exact")
            && std::env::args_os().any(|arg| arg == CWD_PROBE_TEST);
        if !exact {
            return;
        }
        let Some(root) = std::env::var_os("FORGE_TEST_CWD_PROBE_ROOT") else {
            eprintln!("child cwd probe environment missing");
            return;
        };
        let root = PathBuf::from(root)
            .canonicalize()
            .expect("probe fixture root");
        assert_eq!(
            root.parent(),
            Some(std::env::temp_dir().canonicalize().unwrap().as_path())
        );
        assert!(root
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with("forge-cwd-probe-")));
        let phase = std::env::var("FORGE_TEST_CWD_PROBE_PHASE").expect("probe phase");
        assert!(matches!(
            phase.as_str(),
            "initial-cwd.txt" | "restored-cwd.txt"
        ));
        let actual = std::env::current_dir().expect("child working directory");
        // Publish the proof before writing anything to the PTY console.
        let mut marker = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(root.join(phase))
            .expect("create child cwd probe");
        marker
            .write_all(actual.to_string_lossy().as_bytes())
            .expect("write child cwd probe");
        drop(marker);
        // Keep the native PTY alive across the parent fixture assertions.
        std::thread::sleep(std::time::Duration::from_secs(30));
    }

    #[tokio::test]
    async fn terminal_metadata_restore_is_explicit_and_preserves_project_identity() {
        // A real native PTY runs a helper from this test executable. This
        // proves the OS child CWD without provider shell startup or quoting.
        fn configure_shell(app: &mut App, probe: &Path) {
            app.config.terminal = forge_config::TerminalConfig::default();
            app.config.terminal.default_profile = Some("fixture-cwd".into());
            app.config.terminal_persistence = forge_config::TerminalPersistence::Off;
            app.shell_profiles = Some(vec![embedded_terminal::shell::ShellProfile {
                id: "fixture-cwd".into(),
                name: "Fixture shell".into(),
                is_agent: false,
                command: std::env::current_exe().unwrap(),
                args: ["--exact", CWD_PROBE_TEST, "--nocapture", "--quiet"]
                    .into_iter()
                    .map(str::to_owned)
                    .collect(),
                env: [
                    (
                        "FORGE_TEST_CWD_PROBE_ROOT".into(),
                        probe.parent().unwrap().to_string_lossy().into_owned(),
                    ),
                    (
                        "FORGE_TEST_CWD_PROBE_PHASE".into(),
                        probe.file_name().unwrap().to_string_lossy().into_owned(),
                    ),
                ]
                .into_iter()
                .collect(),
                cwd: None,
                #[cfg(windows)]
                wsl: false,
            }]);
        }
        async fn wait_for_cwd(
            probe: &Path,
            expected: &Path,
            term: &embedded_terminal::EmbeddedTerminal,
        ) {
            let result = tokio::time::timeout(std::time::Duration::from_secs(8), async {
                loop {
                    if std::fs::read_to_string(probe)
                        .ok()
                        .and_then(|value| Path::new(value.trim()).canonicalize().ok())
                        .as_deref()
                        == Some(expected)
                    {
                        return true;
                    }
                    if term.ended.load(std::sync::atomic::Ordering::Acquire) {
                        return false;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                }
            })
            .await;
            if !matches!(result, Ok(true)) {
                let output: String = term
                    .recovery_descriptor(true)
                    .history
                    .and_then(|history| history.import_text())
                    .unwrap_or_default()
                    .chars()
                    .take(1600)
                    .collect();
                panic!(
                    "PTY cwd phase {:?}: {:?}; expected {:?}; child exited={}; startup output={:?}",
                    probe.file_name(),
                    std::fs::read_to_string(probe),
                    expected,
                    term.ended.load(std::sync::atomic::Ordering::Acquire),
                    output,
                );
            }
        }
        let temp = tempfile::Builder::new()
            .prefix("forge-cwd-probe-")
            .tempdir()
            .unwrap();
        let a = temp.path().join("a");
        let b = temp.path().join("b");
        let child = a.join("nested directory");
        std::fs::create_dir_all(&child).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        let directory = temp.path().join("state");
        let expected_child = child.canonicalize().unwrap();
        let expected_a = a.canonicalize().unwrap();
        let initial_probe = temp.path().join("initial-cwd.txt");
        let restored_probe = temp.path().join("restored-cwd.txt");
        let mut app = create_workspace_at(ColorMode::Ansi16, a.clone());
        configure_shell(&mut app, &initial_probe);
        app.workspace_storage = Some(Store::new(directory.clone()));
        app.restore_workspace_state();
        app.open_terminal_here(&child);
        assert!(app.terminals.active.is_some(), "{}", app.session.status);
        wait_for_cwd(
            &initial_probe,
            &expected_child,
            app.terminals.active.as_ref().unwrap(),
        )
        .await;
        let id = app.terminals.active.as_ref().unwrap().id;
        assert!(app.rename_agent_session(id, "Nested work"));
        app.save_workspace_state();
        let tabs = app
            .workspace_storage
            .as_ref()
            .unwrap()
            .load_tabs(&a)
            .unwrap()
            .tabs;
        assert_eq!(tabs.len(), 1);
        assert_eq!(tabs[0].directory().canonicalize().unwrap(), expected_child);
        assert_eq!(tabs[0].session_alias.as_deref(), Some("Nested work"));
        drop(app);
        let mut app = create_workspace_at(ColorMode::Ansi16, b.clone());
        configure_shell(&mut app, &restored_probe);
        app.workspace_storage = Some(Store::new(directory.clone()));
        app.restore_workspace_state();
        assert!(app.terminals.saved_tabs(&b).is_empty());
        assert!(app.terminals.active.is_none());
        app.switch_workspace(a.clone());
        app.config.terminal_restore = forge_config::TerminalRestoreMode::Ask;
        assert_eq!(app.terminals.saved_tabs(&a).len(), 1);
        assert!(
            app.terminals.active.is_none(),
            "restoration must not launch a process"
        );
        app.handle_key(KeyEvent::new(KeyCode::F(8), KeyModifiers::NONE));
        assert!(app.session.context_menu.is_some());
        assert!(app.terminals.active.is_none());
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(app.terminals.active.is_none());
        assert_eq!(app.terminals.saved_tabs(&a).len(), 1);
        app.handle_key(KeyEvent::new(KeyCode::F(8), KeyModifiers::NONE));
        assert!(
            !restored_probe.exists(),
            "restoration must not launch before confirmation"
        );
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(app.terminals.saved_tabs(&a).is_empty());
        let term = app.terminals.active.as_mut().expect("explicitly restored");
        assert_eq!(term.workspace_origin(), Some(expected_a.as_path()));
        assert_eq!(term.display_title(), "Nested work");
        assert!(term.set_session_alias(""));
        wait_for_cwd(&restored_probe, &expected_child, term).await;
        app.switch_workspace(b.clone());
        app.save_workspace_state();
        let store = app.workspace_storage.as_ref().unwrap();
        assert_eq!(store.load_tabs(&a).unwrap().tabs.len(), 1);
        assert!(store.load_tabs(&b).unwrap().tabs.is_empty());
        let id = app.terminals.active.as_ref().unwrap().id;
        app.terminals.close_by_id(id);
        app.save_workspace_state();
        assert!(app
            .workspace_storage
            .as_ref()
            .unwrap()
            .load_tabs(&a)
            .unwrap()
            .tabs
            .is_empty());
    }

    #[tokio::test]
    async fn offline_replacement_save_is_exact_and_keeps_old_memory_on_failure() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("repo");
        std::fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let mut app = create_workspace_at(ColorMode::Ansi16, root.clone());
        let tab = |id: &str, rank: u64| embedded_terminal::RestorableTab {
            context_binding: crate::group_context::Binding::Bound(1),
            runtime_id: Some(id.into()),
            profile_id: Some("agent:codex".into()),
            sidebar_rank: Some(rank),
            sidebar_group: Some("Team".into()),
            session_alias: None,
            agent_name: Some(format!("Agent{rank}")),
            label: "Codex".into(),
            initial_cwd: root.clone(),
            reported_cwd: None,
            process_cwd: None,
            history: None,
        };
        let old = tab("old", 1);
        let other = tab("other", 2);
        let new = tab("new", 1);
        let mut store = Store::new(temp.path().join("state"));
        store.claim(&root).unwrap();
        store
            .save_tabs(
                &root,
                terminal_sessions::RestorableGroup {
                    tabs: vec![old.clone(), other.clone()],
                    ..Default::default()
                },
            )
            .unwrap();
        app.workspace_storage = Some(store);
        app.terminals.put_saved_back(&root, 0, old.clone());
        app.terminals.put_saved_back(&root, 1, other.clone());
        // Before a unique new ID exists, reject and preserve both slots.
        assert!(app
            .persist_offline_replacement(&root, "old", "new")
            .is_err());
        assert_eq!(app.terminals.saved_tabs(&root).len(), 2);
        app.terminals.put_saved_back(&root, 2, new.clone());
        // Simulate an actual competing workspace writer veto.
        let mut read_only = Store::new(temp.path().join("state"));
        assert!(read_only.claim(&root).is_err());
        let writer = app.workspace_storage.replace(read_only).unwrap();
        assert!(app
            .persist_offline_replacement(&root, "old", "new")
            .is_err());
        assert!(app.terminals.saved_tabs(&root).contains(&old));
        assert!(writer
            .load_tabs(&root)
            .unwrap()
            .tabs
            .iter()
            .any(|t| t.runtime_id.as_deref() == Some("old")));
        app.workspace_storage = Some(writer);
        app.persist_offline_replacement(&root, "old", "new")
            .unwrap();
        let saved = app
            .workspace_storage
            .as_ref()
            .unwrap()
            .load_tabs(&root)
            .unwrap();
        assert_eq!(saved.tabs.len(), 2);
        assert!(saved
            .tabs
            .iter()
            .any(|t| t.runtime_id.as_deref() == Some("new")));
        assert!(saved
            .tabs
            .iter()
            .any(|t| t.runtime_id.as_deref() == Some("other")));
        assert!(
            app.terminals.saved_tabs(&root).contains(&old),
            "commit helper must not remove in-memory record"
        );
    }

    #[tokio::test]
    async fn unavailable_saved_profile_or_directory_does_not_launch() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("repo");
        std::fs::create_dir(&root).unwrap();
        let mut app = create_workspace_at(ColorMode::Ansi16, root.clone());
        let missing_profile = embedded_terminal::RestorableTab {
            context_binding: crate::group_context::Binding::Unbound,
            runtime_id: None,
            profile_id: Some("forge-missing-profile".into()),
            sidebar_rank: None,
            sidebar_group: None,
            session_alias: None,
            agent_name: None,
            label: "missing profile".into(),
            initial_cwd: root.clone(),
            reported_cwd: None,
            process_cwd: None,
            history: None,
        };
        let missing_dir = embedded_terminal::RestorableTab {
            context_binding: crate::group_context::Binding::Unbound,
            runtime_id: None,
            profile_id: None,
            sidebar_rank: None,
            sidebar_group: None,
            session_alias: None,
            agent_name: None,
            label: "missing cwd".into(),
            initial_cwd: root.join("missing"),
            reported_cwd: None,
            process_cwd: None,
            history: None,
        };
        app.terminals.restore_descriptors(
            &root,
            terminal_sessions::RestorableGroup {
                tabs: vec![missing_profile, missing_dir],
                ..Default::default()
            },
        );
        for i in [0, 1] {
            app.apply_saved_terminal_action(root.clone(), ContextAction::RestoreTerminal(i));
            assert!(app.terminals.active.is_none());
            assert_eq!(app.terminals.saved_tabs(&root).len(), 2);
            assert!(app.session.status.contains("Cannot restore"));
        }
    }

    #[tokio::test]
    async fn deleted_paths_and_outside_paths_are_not_restored() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("project");
        let child = root.join("nested");
        std::fs::create_dir_all(&child).unwrap();
        let file = child.join("source.rs");
        std::fs::write(&file, "source").unwrap();
        let mut app = create_workspace_at(ColorMode::Ansi16, root.clone());
        app.reveal_file(file, 1);
        finish_lists(&mut app).await;
        let snapshot = app.files.navigation_snapshot();
        std::fs::remove_dir_all(&child).unwrap();
        let snapshot = FilesState::validate_navigation(&root, snapshot);
        app.files.restore_workspace(root.clone(), Some(&snapshot));
        app.initialize_workspace_listing();
        finish_lists(&mut app).await;
        assert!(app.files.refresh_anchor_path().is_none());
        assert!(app.files.selected_entry().is_none());
    }
}
