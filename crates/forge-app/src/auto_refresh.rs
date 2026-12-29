//! Filter noisy filesystem watcher notifications before scheduling a refresh.
use std::path::Path;

use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use tokio::sync::mpsc;

/// Notification callbacks run on filesystem watcher threads, so delivery must
/// never block. On overflow we invalidate the snapshot instead of silently
/// dropping changes or accumulating an unbounded queue.
#[derive(Clone)]
pub(super) struct WatchMailbox {
    sender: mpsc::Sender<notify::Event>,
    overflow: Arc<AtomicBool>,
}

impl WatchMailbox {
    pub(super) fn new(capacity: usize) -> (Self, mpsc::Receiver<notify::Event>) {
        let (sender, receiver) = mpsc::channel(capacity);
        (
            Self {
                sender,
                overflow: Arc::new(AtomicBool::new(false)),
            },
            receiver,
        )
    }

    pub(super) fn offer(&self, event: notify::Event) {
        if let Err(mpsc::error::TrySendError::Full(_)) = self.sender.try_send(event) {
            self.mark_overflow();
        }
    }

    pub(super) fn mark_overflow(&self) {
        self.overflow.store(true, Ordering::Release);
    }

    pub(super) fn take_overflow(&self) -> bool {
        self.overflow.swap(false, Ordering::AcqRel)
    }
}

/// A linked worktree stores .git as a pointer file, not a directory.
/// Resolve both its private HEAD/index and shared refs, without watching the
/// object store recursively or assuming Git metadata is inside the workspace.
#[derive(Clone, Debug)]
pub(super) struct GitWatchPaths {
    dot_git: PathBuf,
    git_dir: PathBuf,
    common_dir: PathBuf,
}

impl GitWatchPaths {
    pub fn resolve(repo: &Path) -> Option<Self> {
        let dot_git = repo.join(".git");
        let git_dir = if dot_git.is_dir() {
            dot_git.canonicalize().ok()?
        } else {
            let text = std::fs::read_to_string(&dot_git).ok()?;
            let target = text.trim().strip_prefix("gitdir:")?.trim();
            if target.is_empty() {
                return None;
            }
            let target = Path::new(target);
            (if target.is_absolute() {
                target.to_path_buf()
            } else {
                repo.join(target)
            })
            .canonicalize()
            .ok()?
        };
        let common_dir = match std::fs::read_to_string(git_dir.join("commondir")) {
            Ok(relative) => {
                let relative = Path::new(relative.trim());
                (if relative.is_absolute() {
                    relative.to_path_buf()
                } else {
                    git_dir.join(relative)
                })
                .canonicalize()
                .ok()?
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => git_dir.clone(),
            Err(_) => return None,
        };
        Some(Self {
            dot_git,
            git_dir,
            common_dir,
        })
    }

    pub fn watch_directories(&self) -> impl Iterator<Item = PathBuf> {
        [
            self.git_dir.clone(),
            self.common_dir.clone(),
            self.common_dir.join("refs"),
        ]
        .into_iter()
        .filter(|path| path.is_dir())
    }

    pub fn recursive_refs_root(&self, path: &Path) -> bool {
        path == self.common_dir.join("refs")
    }

    pub fn matches_event(&self, event: &notify::Event) -> bool {
        if matches!(event.kind, notify::EventKind::Access(_)) {
            return false;
        }
        event.paths.iter().any(|path| {
            path == &self.dot_git
                || path == &self.git_dir.join("HEAD")
                || path == &self.git_dir.join("index")
                || path == &self.git_dir.join("config.worktree")
                || path == &self.common_dir.join("packed-refs")
                || path == &self.common_dir.join("config")
                || path.starts_with(self.common_dir.join("refs"))
                || path.starts_with(self.git_dir.join("refs"))
        })
    }
}

/// Keep Git index replacements out of the worktree path set. A rename can
/// report both index.lock and index, including in a linked worktree.
pub(super) fn watcher_change(
    root: &Path,
    git: Option<&GitWatchPaths>,
    document: Option<&Path>,
    events: &[notify::Event],
    overflowed: bool,
) -> Option<super::workspace_changes::WorkspaceChange> {
    let mut index_changed = false;
    let mut git_metadata_changed = false;
    let mut changed_paths = Vec::new();
    for event in events {
        if let Some(git) = git.filter(|git| git.matches_event(event)) {
            if event.paths.iter().all(|path| {
                path == &git.git_dir.join("index") || path == &git.git_dir.join("index.lock")
            }) {
                index_changed = true;
                continue;
            }
            git_metadata_changed = true;
        }
        if relevant(event, root) {
            changed_paths.extend(event.paths.iter().cloned());
        }
    }
    if let Some(path) = document.filter(|path| events.iter().any(|e| touches_document(e, path))) {
        changed_paths.push(path.to_owned());
    }
    if !overflowed && !index_changed && !git_metadata_changed && changed_paths.is_empty() {
        return None;
    }
    Some(super::workspace_changes::WorkspaceChange::External {
        git_metadata_changed,
        changed_paths,
        overflowed,
    })
}

fn relevant(event: &notify::Event, root: &Path) -> bool {
    use notify::EventKind;
    if matches!(event.kind, EventKind::Access(_)) {
        return false;
    }
    event.paths.iter().any(|path| {
        if !path.starts_with(root) {
            return false;
        }
        // Git objects and transient lockfiles are internal implementation
        // details; HEAD, refs, and index are intentionally still watched.
        let relative = path.strip_prefix(root).unwrap_or(path);
        let mut components = relative.components();
        if components.next().is_some_and(|c| c.as_os_str() == ".git")
            && matches!(
                components.next().as_ref().map(|c| c.as_os_str()),
                Some(name) if name == "objects" || name == "logs"
            )
        {
            return false;
        }
        path.file_name() != Some(std::ffi::OsStr::new("index.lock"))
    })
}

/// An open document has its own watch identity, even when its file-tree
/// ancestors are collapsed or hidden by a filter.
pub(super) fn touches_document(event: &notify::Event, document: &Path) -> bool {
    !matches!(event.kind, notify::EventKind::Access(_))
        && event.paths.iter().any(|path| document.starts_with(path))
}

impl super::App {
    pub(super) fn watched_document(&self, git_root: &Path) -> Option<PathBuf> {
        use super::{DiffSource, PreviewMode};
        match self.preview_state.preview_mode {
            PreviewMode::File => self
                .preview_state
                .pending_preview
                .as_ref()
                .map(|p| p.path.clone())
                .or_else(|| self.preview_state.preview.as_ref().map(|p| p.path.clone())),
            PreviewMode::Diff => {
                if let Some(pending) = &self.preview_state.pending_diff {
                    return matches!(pending.source, DiffSource::Working(_))
                        .then(|| git_root.join(&pending.path));
                }
                matches!(self.preview_state.diff_source, DiffSource::Working(_))
                    .then(|| {
                        self.preview_state
                            .file_diff
                            .as_ref()
                            .map(|diff| git_root.join(&diff.path))
                    })
                    .flatten()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn open_document_watch_is_path_scoped_not_tree_scoped() {
        let document = Path::new("/repo/collapsed/a.rs");
        assert!(touches_document(&event("/repo/collapsed/a.rs"), document));
        assert!(touches_document(&event("/repo/collapsed"), document));
        assert!(!touches_document(&event("/repo/collapsed/b.rs"), document));
        assert!(!touches_document(&event("/repo/other"), document));
    }

    #[test]
    fn bounded_mailbox_signals_overflow_and_recovers() {
        let (queue, mut receiver) = super::WatchMailbox::new(1);
        let event = || notify::Event::new(notify::EventKind::Any);
        queue.offer(event());
        queue.offer(event());
        assert!(queue.take_overflow());
        assert!(!queue.take_overflow());
        assert!(receiver.try_recv().is_ok());
        queue.offer(event());
        assert!(receiver.try_recv().is_ok());
        assert!(!queue.take_overflow());
        queue.mark_overflow(); // watcher errors also trigger reconciliation
        assert!(queue.take_overflow());
    }

    use super::*;
    use notify::{event::ModifyKind, Event, EventKind};
    fn event(path: &str) -> Event {
        Event::new(EventKind::Modify(ModifyKind::Any)).add_path(path.into())
    }
    #[test]
    fn resolves_linked_worktree_private_head_and_common_refs_without_objects() {
        let owner = tempfile::tempdir().unwrap();
        let main = owner.path().join("main");
        let linked = owner.path().join("linked");
        std::fs::create_dir(&main).unwrap();
        let git = |cwd: &Path, args: &[&str]| {
            let output = std::process::Command::new("git")
                .args(args)
                .current_dir(cwd)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "git {:?}: {}",
                args,
                String::from_utf8_lossy(&output.stderr)
            );
        };
        git(&main, &["init", "-qb", "main"]);
        git(&main, &["config", "user.name", "Forge Watch Test"]);
        git(&main, &["config", "user.email", "watch@example.invalid"]);
        std::fs::write(main.join("README.md"), "test\n").unwrap();
        git(&main, &["add", "."]);
        git(&main, &["commit", "-qm", "baseline"]);
        git(
            &main,
            &["worktree", "add", "-qb", "linked", linked.to_str().unwrap()],
        );
        assert!(linked.join(".git").is_file());
        let paths = GitWatchPaths::resolve(&linked).unwrap();
        assert!(
            paths.git_dir.ends_with("worktrees/linked"),
            "{:?}",
            paths.git_dir
        );
        assert!(
            paths.common_dir.ends_with("main/.git"),
            "{:?}",
            paths.common_dir
        );
        assert!(paths.watch_directories().any(|p| p == paths.git_dir));
        assert!(paths.watch_directories().any(|p| p == paths.common_dir));
        assert!(paths.recursive_refs_root(&paths.common_dir.join("refs")));
        assert!(paths.matches_event(&event(paths.git_dir.join("HEAD").to_str().unwrap())));
        assert!(paths.matches_event(&event(
            paths.common_dir.join("refs/heads/linked").to_str().unwrap()
        )));
        assert!(paths.matches_event(&event(
            paths.common_dir.join("packed-refs").to_str().unwrap()
        )));
        assert!(!paths.matches_event(&event(
            paths.common_dir.join("objects/ab/xyz").to_str().unwrap()
        )));
        assert!(!paths.matches_event(&event(paths.git_dir.join("logs/HEAD").to_str().unwrap())));
        assert!(!paths.matches_event(&event(paths.git_dir.join("index.lock").to_str().unwrap())));
        let main_paths = GitWatchPaths::resolve(&main).unwrap();
        assert_eq!(main_paths.git_dir, main_paths.common_dir);

        use super::super::workspace_changes::WorkspaceChange;
        let index = event(paths.git_dir.join("index").to_str().unwrap());
        let file = linked.join("README.md");
        let edit = event(file.to_str().unwrap());
        let batch = |events: &[Event], overflow| {
            let Some(WorkspaceChange::External {
                git_metadata_changed,
                changed_paths,
                overflowed,
            }) = watcher_change(&linked, Some(&paths), None, events, overflow)
            else {
                panic!("expected a workspace change");
            };
            (git_metadata_changed, changed_paths, overflowed)
        };
        assert_eq!(
            batch(std::slice::from_ref(&index), false),
            (false, vec![], false)
        );
        assert_eq!(batch(&[index, edit], false), (false, vec![file], false));
        assert_eq!(batch(&[], true), (false, vec![], true));
        let head = event(paths.git_dir.join("HEAD").to_str().unwrap());
        assert!(batch(&[head], false).0);
    }

    #[test]
    fn ignores_git_object_churn_but_not_refs_or_external_edit() {
        let root = Path::new("/example/repo");
        assert!(!relevant(&event("/example/repo/.git/objects/ab/123"), root));
        assert!(!relevant(&event("/example/repo/.git/logs/HEAD"), root));
        assert!(!relevant(&event("/example/repo/.git/index.lock"), root));
        assert!(!relevant(&event("/elsewhere/file.txt"), root));
        assert!(relevant(&event("/example/repo/.git/index"), root));
        assert!(relevant(&event("/example/repo/.git/HEAD"), root));
        assert!(relevant(&event("/example/repo/src/main.rs"), root));
    }
}

#[cfg(test)]
mod selection_tests {
    use super::super::*;

    async fn flush_lists(app: &mut App) {
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                app.poll_pending_list();
                if app.files.pending_lists.is_empty() {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("directory loads should finish");
    }

    #[tokio::test]
    async fn a_second_status_request_waits_for_the_running_job() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = create_workspace_at(ColorMode::Ansi16, dir.path().to_owned());
        app.files.pending_lists.clear();
        app.scm.pending_status = None;
        app.scm.take_deferred_status_refresh();

        app.request_status();
        let first = app
            .scm
            .pending_status
            .as_ref()
            .expect("first status job")
            .handle
            .id;
        app.request_status();
        assert!(
            app.scm.status_refresh_deferred(),
            "overlapping request must be deferred"
        );
        assert_eq!(
            app.scm.pending_status.as_ref().unwrap().handle.id,
            first,
            "deferred request must not replace the running job"
        );

        // Finish the first job; the deferred run must start exactly once.
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                app.poll_pending_status();
                if app
                    .scm
                    .pending_status
                    .as_ref()
                    .is_some_and(|pending| pending.handle.id != first)
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("deferred status job should start");

        assert!(!app.scm.status_refresh_deferred());
        tokio::time::timeout(Duration::from_secs(5), async {
            while app.scm.pending_status.is_some() {
                app.poll_pending_status();
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("deferred status job should finish");
    }

    #[tokio::test]
    async fn ctrl_r_refreshes_workspace_but_unmodified_r_does_not() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = create_workspace_at(ColorMode::Ansi16, dir.path().to_owned());
        tokio::time::timeout(Duration::from_secs(5), async {
            while app.scm.pending_status.is_some() {
                app.poll_pending_status();
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("initial status");
        app.handle_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE));
        assert!(app.scm.pending_status.is_none(), "plain r must not refresh");
        app.handle_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL));
        assert!(
            app.scm.pending_status.is_some(),
            "Ctrl+R must refresh status"
        );
    }

    #[tokio::test]
    async fn entering_git_sidebar_reconciles_external_edits_without_watch_events() {
        let dir = tempfile::tempdir().unwrap();
        let tracked = dir.path().join("tracked.txt");
        let git = |args: &[&str]| {
            assert!(
                std::process::Command::new("git")
                    .current_dir(dir.path())
                    .args(args)
                    .status()
                    .unwrap()
                    .success(),
                "git {args:?} failed"
            );
        };
        git(&["init", "-q"]);
        git(&["config", "user.name", "Forge Test"]);
        git(&["config", "user.email", "forge@example.invalid"]);
        std::fs::write(&tracked, "original\n").unwrap();
        git(&["add", "tracked.txt"]);
        git(&["commit", "-qm", "baseline"]);

        let mut app = create_workspace_at(ColorMode::Ansi16, dir.path().to_owned());
        tokio::time::timeout(Duration::from_secs(5), async {
            while app.scm.pending_status.is_some() {
                app.poll_pending_status();
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("initial status");
        assert!(app.scm.status().as_ref().unwrap().unstaged.is_empty());

        // No watcher callback is delivered in this test.
        std::fs::write(&tracked, "changed elsewhere\n").unwrap();
        app.enter_git_sidebar();
        assert!(
            app.scm.pending_status.is_some(),
            "entering Git should request status"
        );
        tokio::time::timeout(Duration::from_secs(5), async {
            while app.scm.pending_status.is_some() {
                app.poll_pending_status();
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("status on Git entry");
        assert_eq!(app.scm.status().as_ref().unwrap().unstaged.len(), 1);

        app.set_sidebar_visible(false);
        std::fs::write(&tracked, "original\n").unwrap();
        app.set_sidebar_visible(true);
        assert!(
            app.scm.pending_status.is_none(),
            "layout must not schedule a Git read"
        );
        assert!(!app.periodic_git_status_due(Instant::now()));
        app.set_sidebar_visible(false);
        app.tick_git_status_at(Instant::now() + Duration::from_secs(16));
        assert!(
            app.scm.pending_status.is_some(),
            "freshness reconciles while hidden"
        );
        tokio::time::timeout(Duration::from_secs(5), async {
            while app.scm.pending_status.is_some() {
                app.poll_pending_status();
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("independent periodic reconciliation");
        assert!(app.scm.status().as_ref().unwrap().unstaged.is_empty());
    }

    async fn flush_preview(app: &mut App) {
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                app.poll_pending_preview();
                if app.preview_state.pending_preview.is_none() {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("file preview should finish");
    }

    #[tokio::test]
    async fn empty_or_changed_file_projection_cannot_reset_open_document() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("reading.rs");
        let other = dir.path().join("other.txt");
        let content = |prefix: &str| {
            (0..1500)
                .map(|i| format!("{prefix} line {i}\n"))
                .collect::<String>()
        };
        std::fs::write(&file, content("old")).unwrap();
        std::fs::write(&other, "other document").unwrap();
        let mut app = create_workspace_at(ColorMode::Ansi16, dir.path().to_owned());
        flush_lists(&mut app).await;
        app.files.selected = app
            .files
            .visible
            .iter()
            .position(|row| row.entry.path == file)
            .unwrap();
        app.request_preview_for_selection();
        app.workspace_filter.extension = "no-such-extension".into();
        app.rebuild_visible_preserving_selection();
        assert!(app.files.visible.is_empty());
        flush_preview(&mut app).await;
        assert_eq!(app.preview_state.preview.as_ref().unwrap().path, file);
        app.preview_state.presentation.preview_scroll = 25;
        std::fs::write(&file, content("new")).unwrap();
        app.request_list();
        assert_eq!(app.preview_state.presentation.preview_scroll, 25);
        flush_lists(&mut app).await;
        flush_preview(&mut app).await;
        assert!(app.files.visible.is_empty());
        assert_eq!(app.preview_state.preview.as_ref().unwrap().path, file);
        assert_eq!(app.preview_state.presentation.preview_scroll, 25);
        assert!(
            matches!(&app.preview_state.preview.as_ref().unwrap().content,
            PreviewContent::Text { lines, .. } if lines[25].starts_with("new"))
        );
        app.workspace_filter.extension = "txt".into();
        app.rebuild_visible_preserving_selection();
        assert_eq!(app.selected_entry().unwrap().path, other);
        app.request_list();
        flush_lists(&mut app).await;
        flush_preview(&mut app).await;
        assert_eq!(app.preview_state.preview.as_ref().unwrap().path, file);
        app.layout_state.geometry.preview_inner.height = 25;
        app.scroll_preview(isize::MAX - 1);
        assert!(app.preview_state.page_pending());
        tokio::time::timeout(Duration::from_secs(5), async {
            while app.preview_state.page_pending() {
                app.poll_pending_page();
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        assert!(
            matches!(&app.preview_state.preview.as_ref().unwrap().content,
            PreviewContent::Text { lines, .. } if lines.len() > 400)
        );
        assert_eq!(app.preview_state.preview.as_ref().unwrap().path, file);
        app.request_preview_for_selection();
        flush_preview(&mut app).await;
        assert_eq!(app.preview_state.preview.as_ref().unwrap().path, other);
    }

    #[tokio::test]
    async fn rapid_file_switch_and_refresh_keep_latest_preview() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("first.rs");
        let b = dir.path().join("second.rs");
        std::fs::write(&a, "FIRST_CONTENT\n").unwrap();
        std::fs::write(&b, "SECOND_CONTENT\n").unwrap();

        let mut app = create_workspace_at(ColorMode::Ansi16, dir.path().to_owned());
        flush_lists(&mut app).await;
        let select = |app: &mut App, path: &Path| {
            app.files.selected = app
                .files
                .visible
                .iter()
                .position(|row| row.entry.path == path)
                .unwrap();
            app.request_preview_for_selection();
        };
        // Multiple requests overlap in real usage; latest selected file wins.
        select(&mut app, &a);
        select(&mut app, &b);
        select(&mut app, &a);
        select(&mut app, &b);
        flush_preview(&mut app).await;
        let preview = app.preview_state.preview.as_ref().unwrap();
        assert_eq!(preview.path, b);
        assert!(matches!(&preview.content,
            PreviewContent::Text { lines, .. } if lines.iter().any(|s| s.contains("SECOND_CONTENT"))));

        // An in-flight reload of B must not replace C after selection changes.
        std::fs::write(&b, "SECOND_CHANGED\n").unwrap();
        app.refresh_preview_if_affected(std::slice::from_ref(&b));
        select(&mut app, &a);
        flush_preview(&mut app).await;
        let preview = app.preview_state.preview.as_ref().unwrap();
        assert_eq!(preview.path, a);
        assert!(matches!(&preview.content,
            PreviewContent::Text { lines, .. } if lines.iter().any(|s| s.contains("FIRST_CONTENT"))));
    }

    #[tokio::test]
    async fn unrelated_filesystem_refresh_keeps_file_preview_and_scroll() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("reading.rs");
        std::fs::write(
            &file,
            (0..300).map(|i| format!("line {i}\n")).collect::<String>(),
        )
        .unwrap();
        let mut app = create_workspace_at(ColorMode::Ansi16, dir.path().to_owned());
        flush_lists(&mut app).await;
        app.files.selected = app
            .files
            .visible
            .iter()
            .position(|row| row.entry.path == file)
            .unwrap();
        app.request_preview_for_selection();
        flush_preview(&mut app).await;
        app.preview_state.presentation.preview_scroll = 125;
        assert!(app.preview_total_lines() >= 250);
        let before = app.preview_state.preview.clone();

        // An unrelated file write and a Git-index refresh can rebuild the
        // whole visible tree without closing the current reader.
        std::fs::write(dir.path().join("unrelated.txt"), "new\n").unwrap();
        app.refresh_external_changes(false);
        flush_lists(&mut app).await;
        assert_eq!(app.selected_entry().unwrap().path, file);
        assert_eq!(app.preview_state.presentation.preview_scroll, 125);
        assert!(app.preview_state.pending_preview.is_none());
        assert_eq!(app.preview_state.preview, before);

        // Genuine selection changes still open at line one.
        let other = dir.path().join("unrelated.txt");
        app.files.selected = app
            .files
            .visible
            .iter()
            .position(|row| row.entry.path == other)
            .unwrap();
        app.request_preview_for_selection();
        assert_eq!(app.preview_state.presentation.preview_scroll, 0);
    }

    #[tokio::test]
    async fn selected_file_external_edit_updates_content_without_scroll_jump() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("src");
        std::fs::create_dir(&folder).unwrap();
        let file = folder.join("long.rs");
        let old_content = (0..280)
            .map(|i| format!("old line {i}\n"))
            .collect::<String>();
        let new_content = (0..280)
            .map(|i| format!("new line {i}\n"))
            .collect::<String>();
        std::fs::write(&file, old_content).unwrap();
        let mut app = create_workspace_at(ColorMode::Ansi16, dir.path().to_owned());
        flush_lists(&mut app).await;
        app.files.expanded.insert(folder.clone());
        app.request_missing_expanded();
        flush_lists(&mut app).await;
        app.files.selected = app
            .files
            .visible
            .iter()
            .position(|row| row.entry.path == file)
            .unwrap();
        app.request_preview_for_selection();
        flush_preview(&mut app).await;
        assert!(app.preview_total_lines() >= 250);
        app.preview_state.presentation.preview_scroll = 88;

        std::fs::write(&file, new_content).unwrap();
        app.refresh_external_changes(false);
        app.refresh_preview_if_affected(std::slice::from_ref(&file));
        assert!(
            !app.preview_state.preview_loading,
            "keep the previous preview on screen while reloading"
        );
        assert_eq!(app.preview_state.presentation.preview_scroll, 88);
        flush_lists(&mut app).await;
        flush_preview(&mut app).await;
        assert_eq!(app.selected_entry().unwrap().path, file);
        assert_eq!(app.preview_state.presentation.preview_scroll, 88);
        match &app.preview_state.preview.as_ref().unwrap().content {
            PreviewContent::Text { lines, .. } => assert!(lines[0].contains("new line 0")),
            other => panic!("expected updated text preview, got {other:?}"),
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn external_refresh_does_not_take_terminal_input_or_change_document() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("source.rs");
        let other = dir.path().join("unrelated.txt");
        std::fs::write(&file, "original").unwrap();
        let mut app = create_workspace_at(ColorMode::Ansi16, dir.path().to_owned());
        app.config.terminal = forge_config::TerminalConfig::default();
        app.shell_profiles = None;
        flush_lists(&mut app).await;
        app.files.selected = app
            .files
            .visible
            .iter()
            .position(|row| row.entry.path == file)
            .unwrap();
        app.request_preview_for_selection();
        flush_preview(&mut app).await;
        app.open_terminal_here(dir.path());
        let terminal_id = app.terminals.active.as_ref().unwrap().id;
        let root = app.files.root().to_path_buf();
        let pane_focus = app.session.focus;
        assert_eq!(app.typing_owner(), input_router::KeyOwner::Terminal);

        std::fs::write(&other, "external addition").unwrap();
        app.on_workspace_change(crate::workspace_changes::WorkspaceChange::External {
            git_metadata_changed: false,
            changed_paths: vec![other.clone()],
            overflowed: false,
        });
        flush_lists(&mut app).await;
        assert!(app.files.visible.iter().any(|row| row.entry.path == other));
        assert_eq!(app.files.root(), root);
        assert_eq!(app.selected_entry().unwrap().path, file);
        assert_eq!(app.preview_state.preview.as_ref().unwrap().path, file);
        assert_eq!(app.session.focus, pane_focus);
        assert_eq!(app.terminals.active.as_ref().unwrap().id, terminal_id);
        assert_eq!(app.typing_owner(), input_router::KeyOwner::Terminal);
    }

    #[tokio::test]
    async fn irrelevant_watcher_paths_do_not_re_request_preview() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("source.rs");
        std::fs::write(&file, "original\n").unwrap();
        let mut app = create_workspace_at(ColorMode::Ansi16, dir.path().to_owned());
        flush_lists(&mut app).await;
        app.files.selected = app
            .files
            .visible
            .iter()
            .position(|row| row.entry.path == file)
            .unwrap();
        app.request_preview_for_selection();
        flush_preview(&mut app).await;
        app.preview_state.presentation.preview_scroll = 1;
        app.refresh_preview_if_affected(&[
            dir.path().join(".git/index"),
            dir.path().join("other.rs"),
        ]);
        assert!(app.preview_state.pending_preview.is_none());
        assert_eq!(app.preview_state.presentation.preview_scroll, 1);
    }

    #[tokio::test]
    async fn failed_preview_page_stops_jump_without_retrying_or_losing_content() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("missing.txt");
        let mut app = create_workspace_at(ColorMode::Ansi16, dir.path().to_owned());
        app.preview_state.preview = Some(Preview {
            path: path.clone(),
            content: PreviewContent::Text {
                lines: vec!["first".into()],
                truncated: true,
                bytes_read: 6,
            },
        });
        app.preview_state.navigation.pending_overview_line = Some(2);
        app.preview_state.find.open = true;
        app.preview_state.find.path = path.clone();
        app.preview_state.find.jump_target = Some(2);
        app.advance_overview_jump();
        assert!(app.preview_state.page_pending());
        tokio::time::timeout(Duration::from_secs(3), async {
            while !app.session.status.starts_with("preview page error:") {
                app.poll_pending_page();
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        assert!(!app.preview_state.page_pending());
        assert_eq!(app.preview_state.navigation.pending_overview_line, None);
        assert_eq!(app.preview_state.find.jump_target, None);
        std::fs::write(&path, "first\nsecond\n").unwrap();
        app.maybe_request_preview_page();
        tokio::time::timeout(Duration::from_secs(3), async {
            while app.preview_state.page_pending() {
                app.poll_pending_page();
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        assert!(matches!(
            &app.preview_state.preview.as_ref().unwrap().content,
            PreviewContent::Text { lines, .. } if lines == &["first", "second"]
        ));
    }

    #[tokio::test]
    async fn scrolling_fetches_every_page_in_a_thousand_line_source() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("very-long.rs");
        std::fs::write(
            &file,
            (0..2400)
                .map(|i| format!("let row_{i} = {i};\n"))
                .collect::<String>(),
        )
        .unwrap();
        let mut app = create_workspace_at(ColorMode::Ansi16, dir.path().to_owned());
        flush_lists(&mut app).await;
        app.files.selected = app
            .files
            .visible
            .iter()
            .position(|row| row.entry.path == file)
            .unwrap();
        app.request_preview_for_selection();
        flush_preview(&mut app).await;
        app.layout_state.geometry.preview_inner.height = 25;
        let mut iterations = 0;
        loop {
            let more = matches!(
                app.preview_state.preview.as_ref().unwrap().content,
                PreviewContent::Text {
                    truncated: true,
                    ..
                }
            );
            if !more {
                break;
            }
            app.scroll_preview(isize::MAX - 1);
            assert!(
                app.preview_state.page_pending(),
                "scrolling to the loaded bottom must fetch next page"
            );
            tokio::time::timeout(Duration::from_secs(5), async {
                while app.preview_state.page_pending() {
                    app.poll_pending_page();
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .unwrap();
            iterations += 1;
            assert!(iterations < 15);
        }
        let PreviewContent::Text {
            lines, truncated, ..
        } = &app.preview_state.preview.as_ref().unwrap().content
        else {
            panic!("source preview not text");
        };
        assert_eq!(lines.len(), 2400);
        assert_eq!(lines[2399], "let row_2399 = 2399;");
        assert!(!truncated);
        assert!(app.preview_state.presentation.preview_scroll > 0);
    }

    #[tokio::test]
    async fn folder_selection_keeps_previous_file_pageable() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("subdir");
        std::fs::create_dir(&folder).unwrap();
        let source = dir.path().join("source.rs");
        std::fs::write(
            &source,
            (0..1000)
                .map(|i| format!("source {i}\n"))
                .collect::<String>(),
        )
        .unwrap();
        let mut app = create_workspace_at(ColorMode::Ansi16, dir.path().to_owned());
        flush_lists(&mut app).await;
        app.files.selected = app
            .files
            .visible
            .iter()
            .position(|row| row.entry.path == source)
            .unwrap();
        app.request_preview_for_selection();
        flush_preview(&mut app).await;
        let first = match &app.preview_state.preview.as_ref().unwrap().content {
            PreviewContent::Text { lines, .. } => lines.len(),
            _ => unreachable!(),
        };
        app.files.selected = app
            .files
            .visible
            .iter()
            .position(|row| row.entry.path == folder)
            .unwrap();
        app.request_preview_for_selection(); // Directory deliberately leaves previous preview intact.
        app.layout_state.geometry.preview_inner.height = 25;
        app.scroll_preview(isize::MAX - 1);
        assert!(app.preview_state.page_pending());
        tokio::time::timeout(Duration::from_secs(5), async {
            while app.preview_state.page_pending() {
                app.poll_pending_page();
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(app.preview_state.preview.as_ref().unwrap().path, source);
        assert!(
            matches!(&app.preview_state.preview.as_ref().unwrap().content,
            PreviewContent::Text { lines, .. } if lines.len() > first)
        );
    }

    #[tokio::test]
    async fn in_flight_page_cannot_append_into_a_different_selected_file() {
        let dir = tempfile::tempdir().unwrap();
        let long = dir.path().join("long.rs");
        let other = dir.path().join("other.rs");
        std::fs::write(
            &long,
            (0..2000).map(|i| format!("line {i}\n")).collect::<String>(),
        )
        .unwrap();
        std::fs::write(&other, "selected other\n").unwrap();
        let mut app = create_workspace_at(ColorMode::Ansi16, dir.path().to_owned());
        flush_lists(&mut app).await;
        app.files.selected = app
            .files
            .visible
            .iter()
            .position(|row| row.entry.path == long)
            .unwrap();
        app.request_preview_for_selection();
        flush_preview(&mut app).await;
        app.layout_state.geometry.preview_inner.height = 18;
        app.scroll_preview(isize::MAX - 1);
        assert!(app.preview_state.page_pending());
        app.files.selected = app
            .files
            .visible
            .iter()
            .position(|row| row.entry.path == other)
            .unwrap();
        app.request_preview_for_selection();
        assert!(!app.preview_state.page_pending());
        flush_preview(&mut app).await;
        assert_eq!(app.preview_state.preview.as_ref().unwrap().path, other);
        assert!(matches!(
            &app.preview_state.preview.as_ref().unwrap().content,
            PreviewContent::Text { lines, .. } if lines == &vec!["selected other".to_owned()]
        ));
    }

    #[tokio::test]
    async fn auto_and_manual_refresh_preserve_scrolled_tree_through_partial_results() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("folder");
        std::fs::create_dir(&folder).unwrap();
        for n in 0..100 {
            std::fs::write(dir.path().join(format!("file-{n:03}.rs")), format!("{n}\n")).unwrap();
        }
        for n in 0..25 {
            std::fs::write(folder.join(format!("nested-{n:03}.rs")), format!("{n}\n")).unwrap();
        }
        let target = dir.path().join("file-075.rs");
        let mut app = create_workspace_at(ColorMode::Ansi16, dir.path().to_owned());
        flush_lists(&mut app).await;
        app.files.expanded.insert(folder.clone());
        app.request_missing_expanded();
        flush_lists(&mut app).await;
        app.files.selected = app
            .files
            .visible
            .iter()
            .position(|row| row.entry.path == target)
            .unwrap();
        app.layout_state.geometry.list_inner.height = 14;
        app.files.scroll = app.files.selected - 5;
        let original_scroll = app.files.scroll;
        let original_count = app.files.visible.len();

        for manual in [false, true] {
            if manual {
                app.request_list();
            } else {
                app.refresh_external_changes(false);
            }
            assert_eq!(
                app.files.visible.len(),
                original_count,
                "a refresh must keep the old tree on screen while its jobs run"
            );
            assert_eq!(app.files.scroll, original_scroll);
            assert_eq!(app.selected_entry().unwrap().path, target);
            // A tree render between incoming async directory results must not
            // clamp its scroll into the (temporarily partial) root listing.
            let mut rendered_during_refresh = false;
            for _ in 0..70 {
                if app.poll_pending_list() {
                    rendered_during_refresh = true;
                    assert_eq!(app.files.visible.len(), original_count);
                    assert_eq!(app.selected_entry().unwrap().path, target);
                    assert_eq!(app.files.scroll, original_scroll);
                }
                if app.files.pending_lists.is_empty() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            assert!(rendered_during_refresh);
            flush_lists(&mut app).await;
            assert_eq!(app.selected_entry().unwrap().path, target);
            assert_eq!(app.files.scroll, original_scroll);
            assert!(app.files.refresh_anchor_path().is_none());
        }
    }

    #[tokio::test]
    async fn changed_long_file_refresh_keeps_deep_preview_viewport() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("large.rs");
        std::fs::write(
            &file,
            (0..2800)
                .map(|i| format!("old line {i:04} sample\n"))
                .collect::<String>(),
        )
        .unwrap();
        let mut app = create_workspace_at(ColorMode::Ansi16, dir.path().to_owned());
        flush_lists(&mut app).await;
        app.files.selected = app
            .files
            .visible
            .iter()
            .position(|row| row.entry.path == file)
            .unwrap();
        app.request_preview_for_selection();
        flush_preview(&mut app).await;
        // Emulate the reader having loaded several pages as the user scrolls.
        let loaded = app.services.fs.preview_through_line(
            &app.services.jobs,
            file.clone(),
            EntryKind::File,
            2000,
        );
        let preview = tokio::time::timeout(Duration::from_secs(5), async {
            let mut loaded = loaded;
            loop {
                if let Some(result) = loaded.try_join() {
                    break result.unwrap().unwrap();
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        assert!(matches!(&preview.content,
            PreviewContent::Text { lines, .. } if lines.len() >= 2000));
        app.preview_state.preview = Some(preview);
        app.preview_state.presentation.preview_scroll = 1580;
        app.layout_state.geometry.preview_inner.height = 25;

        std::fs::write(
            &file,
            (0..2800)
                .map(|i| format!("new line {i:04} sample\n"))
                .collect::<String>(),
        )
        .unwrap();
        app.refresh_external_changes(false);
        app.refresh_preview_if_affected(std::slice::from_ref(&file));
        assert!(
            !app.preview_state.preview_loading,
            "refresh should continue displaying the old scrolled content"
        );
        assert_eq!(app.preview_state.presentation.preview_scroll, 1580);
        assert!(
            matches!(&app.preview_state.preview.as_ref().unwrap().content,
            PreviewContent::Text { lines, .. } if lines[1580].starts_with("old"))
        );
        flush_preview(&mut app).await;
        flush_lists(&mut app).await;
        assert_eq!(app.preview_state.presentation.preview_scroll, 1580);
        assert_eq!(app.selected_entry().unwrap().path, file);
        assert!(
            matches!(&app.preview_state.preview.as_ref().unwrap().content,
            PreviewContent::Text { lines, .. }
                if lines.len() > 1605 && lines[1580].starts_with("new"))
        );
        // Manual refresh must also retain the same viewport.
        app.request_list();
        assert_eq!(app.preview_state.presentation.preview_scroll, 1580);
        flush_lists(&mut app).await;
        flush_preview(&mut app).await;
        assert_eq!(app.preview_state.presentation.preview_scroll, 1580);
    }

    #[tokio::test]
    async fn refresh_keeps_nested_file_selected_after_root_and_children_reload() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("src");
        std::fs::create_dir(&folder).unwrap();
        let target = folder.join("deep.txt");
        std::fs::write(&target, "before").unwrap();
        let mut app = create_workspace_at(ColorMode::Ansi16, dir.path().to_owned());
        flush_lists(&mut app).await;
        app.files.expanded.insert(folder);
        app.request_missing_expanded();
        flush_lists(&mut app).await;
        app.files.selected = app
            .files
            .visible
            .iter()
            .position(|row| row.entry.path == target)
            .unwrap();

        // Both explicit refresh and watcher-driven refresh must retain identity
        // through the temporary state where only the root has been loaded.
        app.request_list();
        flush_lists(&mut app).await;
        assert_eq!(app.selected_entry().unwrap().path, target);

        std::fs::write(&target, "after").unwrap();
        app.refresh_external_changes(false);
        flush_lists(&mut app).await;
        assert_eq!(app.selected_entry().unwrap().path, target);
    }
}
