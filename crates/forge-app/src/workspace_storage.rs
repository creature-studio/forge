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

const VERSION: u32 = 1;
const MAX_BYTES: u64 = 1024 * 1024;
const MAX_TERMINAL_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
struct Snapshot {
    version: u32,
    root: PathBuf,
    layout: layout_state::LayoutSnapshot,
    files: files_state::FileNavigation,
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
        }
    }

    fn claim(&mut self, root: &Path) -> Result<()> {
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
    ) -> Result<()> {
        let (root, path) = self.identity(root)?;
        self.require_writer(&root)?;
        self.require_valid_record(&path)?;
        write_json(
            &path,
            &Snapshot {
                version: VERSION,
                root,
                layout,
                files,
            },
            MAX_BYTES,
        )
    }

    fn load_tabs(&self, root: &Path) -> Result<terminal_sessions::RestorableGroup> {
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
        anyhow::ensure!(state.group.tabs.len() <= 8, "too many saved terminal tabs");
        Ok(state.group)
    }

    fn save_tabs(&self, root: &Path, group: terminal_sessions::RestorableGroup) -> Result<()> {
        let (root, path) = self.identity(root)?;
        self.require_writer(&root)?;
        let path = path.with_file_name("terminals.json");
        self.require_valid_record(&path)?;
        write_json(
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

fn write_json(path: &Path, value: &impl Serialize, max_bytes: u64) -> Result<()> {
    let bytes = serde_json::to_vec(value)?;
    anyhow::ensure!(bytes.len() as u64 <= max_bytes, "workspace state too large");
    let parent = path.parent().expect("workspace file parent");
    std::fs::create_dir_all(parent)?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    temp.write_all(&bytes)?;
    temp.as_file().sync_all()?;
    temp.persist(path)?;
    Ok(())
}

impl App {
    pub(super) fn save_workspace_state(&mut self) {
        let Some(store) = &mut self.workspace_storage else {
            return;
        };
        if let Err(error) = store.claim(self.files.root()).and_then(|()| {
            store.save(
                self.files.root(),
                self.layout_state.snapshot(),
                self.files.navigation_snapshot(),
            )
        }) {
            self.session.status = format!("Workspace save: {error}");
        }
        // Independently persist all visited PTY groups, never move a live
        // terminal to the currently visible project's identity.
        let mut groups = self.terminals.snapshot_groups(self.config.terminal_history);
        if let Some(saved) = self.desktop.files {
            for group in groups.values_mut() {
                group.visible = false;
            }
            if let Some(term) = saved.terminal.and_then(|id| self.terminals.get(id)) {
                if let Some(root) = term.workspace_origin() {
                    if let Some(group) = groups.get_mut(root) {
                        group.visible =
                            saved.visible && !term.ended.load(std::sync::atomic::Ordering::Acquire);
                        group.maximized = saved.maximized;
                    }
                }
            }
        }
        for (root, group) in groups {
            if let Err(error) = store
                .claim(&root)
                .and_then(|()| store.save_tabs(&root, group))
            {
                self.session.status = format!("Terminal state save: {error}");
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
        app.save_workspace_state();
        drop(app);

        let mut other = create_workspace_at(ColorMode::Ansi16, b.clone());
        other.workspace_storage = Some(Store::new(dir.clone()));
        other.restore_workspace_state();
        assert_eq!(other.layout_state.sidebar_width(), 30);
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
    #[tokio::test]
    async fn terminal_metadata_restore_is_explicit_and_preserves_project_identity() {
        let temp = tempfile::tempdir().unwrap();
        let a = temp.path().join("a");
        let b = temp.path().join("b");
        let child = a.join("nested directory");
        std::fs::create_dir_all(&child).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        let directory = temp.path().join("state");
        let mut app = create_workspace_at(ColorMode::Ansi16, a.clone());
        app.config.terminal = forge_config::TerminalConfig::default();
        app.workspace_storage = Some(Store::new(directory.clone()));
        app.restore_workspace_state();
        app.open_terminal_here(&child);
        assert!(app.terminals.active.is_some());
        app.save_workspace_state();
        let tabs = app
            .workspace_storage
            .as_ref()
            .unwrap()
            .load_tabs(&a)
            .unwrap()
            .tabs;
        assert_eq!(tabs.len(), 1);
        assert_eq!(tabs[0].directory(), child);
        drop(app);
        let mut app = create_workspace_at(ColorMode::Ansi16, b.clone());
        app.config.terminal = forge_config::TerminalConfig::default();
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
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(app.terminals.saved_tabs(&a).is_empty());
        let term = app.terminals.active.as_mut().expect("explicitly restored");
        assert_eq!(term.workspace_origin(), Some(a.as_path()));
        term.paste(r#"printf '\033]2;%s\007' "$PWD""#).unwrap();
        term.send(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
            .unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(8), async {
            loop {
                if term.display_title() == child.to_string_lossy() {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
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
    async fn unavailable_saved_profile_or_directory_does_not_launch() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("repo");
        std::fs::create_dir(&root).unwrap();
        let mut app = create_workspace_at(ColorMode::Ansi16, root.clone());
        let missing_profile = embedded_terminal::RestorableTab {
            profile_id: Some("forge-missing-profile".into()),
            label: "missing profile".into(),
            initial_cwd: root.clone(),
            reported_cwd: None,
            process_cwd: None,
            history: None,
        };
        let missing_dir = embedded_terminal::RestorableTab {
            profile_id: None,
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
