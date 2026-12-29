//! Workbench coordination for changes to the shared filesystem and Git state.
//! Producers report completed operations; this module owns refresh policy.
use super::*;

pub(super) enum WorkspaceChange {
    FileSaved,
    IndexWrite,
    Commit,
    WorktreeWrite,
    ToolWrite,
    External {
        git_metadata_changed: bool,
        changed_paths: Vec<PathBuf>,
        overflowed: bool,
    },
}

/// Coalesce notifications while a local write is in flight. A completion
/// event is not a substitute for an unrelated external filesystem change.
#[derive(Default)]
pub(super) struct WorkspaceChanges {
    deferred: Option<ExternalChanges>,
}

#[derive(Default)]
struct ExternalChanges {
    git_metadata_changed: bool,
    changed_paths: HashSet<PathBuf>,
    overflowed: bool,
}

impl ExternalChanges {
    fn merge(&mut self, git_metadata_changed: bool, changed_paths: Vec<PathBuf>, overflowed: bool) {
        self.git_metadata_changed |= git_metadata_changed;
        self.overflowed |= overflowed;
        if !self.overflowed {
            self.changed_paths.extend(changed_paths);
            self.overflowed = self.changed_paths.len() > 512;
        }
        if self.overflowed {
            self.changed_paths.clear();
        }
    }
}

impl WorkspaceChanges {
    pub(super) fn clear(&mut self) {
        self.deferred = None;
    }
}

/// Only the presentation facts that affect refresh policy; no App, services,
/// mutable domain state or I/O is available to the decision function.
#[derive(Clone, Copy, Default)]
struct RefreshContext {
    git_sidebar: bool,
    history_expanded: bool,
    has_diff: bool,
}

#[derive(Debug, PartialEq, Eq)]
enum RefreshAction {
    InvalidateSearch,
    Status,
    History,
    List,
    SelectedDiff,
    ExistingDiff,
    RefreshTree,
}

fn refresh_actions(change: WorkspaceChange, context: RefreshContext) -> Vec<RefreshAction> {
    use RefreshAction::*;
    match change {
        WorkspaceChange::FileSaved => vec![
            InvalidateSearch,
            Status,
            if context.git_sidebar {
                SelectedDiff
            } else {
                RefreshTree
            },
        ],
        WorkspaceChange::IndexWrite => {
            let mut actions = vec![Status];
            if context.has_diff {
                actions.push(ExistingDiff);
            }
            actions
        }
        WorkspaceChange::Commit | WorkspaceChange::WorktreeWrite => {
            let mut actions = vec![Status];
            if context.git_sidebar && context.history_expanded {
                actions.push(History);
            }
            let keep_diff = matches!(change, WorkspaceChange::Commit) && context.has_diff;
            actions.push(if keep_diff { ExistingDiff } else { List });
            actions
        }
        WorkspaceChange::ToolWrite => vec![List, Status],
        WorkspaceChange::External { .. } => {
            unreachable!("external changes are coalesced before planning")
        }
    }
}

impl WorkspaceChanges {
    fn defer(&mut self, git_metadata_changed: bool, changed_paths: Vec<PathBuf>, overflowed: bool) {
        self.deferred
            .get_or_insert_with(ExternalChanges::default)
            .merge(git_metadata_changed, changed_paths, overflowed);
    }

    fn take_ready(&mut self, write_pending: bool) -> Option<ExternalChanges> {
        if write_pending {
            None
        } else {
            self.deferred.take()
        }
    }
}

impl App {
    fn take_ready_external_changes(&mut self) -> Option<ExternalChanges> {
        let write_pending = self.editing.saving()
            || self.scm.pending_write.is_some()
            || self.tools.pending_task.is_some();
        self.workspace_changes.take_ready(write_pending)
    }

    pub(super) fn flush_workspace_changes(&mut self) {
        if let Some(changes) = self.take_ready_external_changes() {
            self.apply_external_changes(changes);
        }
    }

    fn apply_external_changes(&mut self, changes: ExternalChanges) {
        // An index-only batch has no worktree paths or history changes.
        // Status reconciliation invalidates filtered searches if scope changed.
        let history_changed = changes.git_metadata_changed || changes.overflowed;
        if !history_changed && changes.changed_paths.is_empty() {
            self.reset_inline_diff();
            self.request_status();
            return;
        }
        self.refresh_external_changes(history_changed);
        let affected = |path: &Path| changes.overflowed || changes.changed_paths.contains(path);
        self.editing
            .refresh_if_affected(&self.services.jobs, self.files.root(), affected);
        self.refresh_matching_preview(affected);
    }

    pub(super) fn on_workspace_change(&mut self, change: WorkspaceChange) {
        if let WorkspaceChange::External {
            git_metadata_changed,
            changed_paths,
            overflowed,
        } = change
        {
            self.workspace_changes
                .defer(git_metadata_changed, changed_paths, overflowed);
            self.flush_workspace_changes();
            return;
        }
        let context = RefreshContext {
            git_sidebar: self.in_git_sidebar(),
            history_expanded: self.history.expanded(),
            has_diff: self.preview_state.file_diff.is_some(),
        };
        // Every ready watcher batch requests status after the write. Let it
        // cover both causes without suppressing a rerun for an older scan.
        let external = self.take_ready_external_changes();
        for action in refresh_actions(change, context) {
            match action {
                RefreshAction::InvalidateSearch => self.invalidate_search_cache(),
                RefreshAction::Status if external.is_some() => {}
                RefreshAction::Status => self.request_status(),
                RefreshAction::History => self.request_history(),
                RefreshAction::List => self.request_list(),
                RefreshAction::SelectedDiff => self.request_diff_for_scm_selection(),
                RefreshAction::ExistingDiff => {
                    if let Some(diff) = &self.preview_state.file_diff {
                        self.request_diff(diff.path.clone(), diff.side);
                    }
                }
                RefreshAction::RefreshTree => self.refresh_tree_in_place(),
            }
        }
        if let Some(changes) = external {
            self.apply_external_changes(changes);
        }
    }

    /// Refresh the directory cache and Git snapshot without dropping focus,
    /// expansion, or a loaded diff/preview. Editing drafts are never touched.
    ///
    /// `git_metadata_changed` is true when the watcher saw HEAD, packed-refs
    /// or `refs/` move; only then can the commit graph differ from what the
    /// sidebar already holds. Worktree writes (saves, builds, external edits)
    /// refresh status and the listing but leave history alone.
    pub(super) fn refresh_external_changes(&mut self, git_metadata_changed: bool) {
        self.invalidate_search_cache();
        self.reset_inline_diff();
        self.record_refresh_anchor();
        self.refresh_tree_in_place();
        self.request_status();
        if git_metadata_changed && self.history.expanded() {
            self.request_history();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_policy_is_independent_of_history_and_existing_diff() {
        use RefreshAction::*;
        for git_sidebar in [false, true] {
            for history_expanded in [false, true] {
                for has_diff in [false, true] {
                    let context = RefreshContext {
                        git_sidebar,
                        history_expanded,
                        has_diff,
                    };
                    let expected = vec![
                        InvalidateSearch,
                        Status,
                        if git_sidebar {
                            SelectedDiff
                        } else {
                            RefreshTree
                        },
                    ];
                    assert_eq!(
                        refresh_actions(WorkspaceChange::FileSaved, context),
                        expected
                    );
                }
            }
        }
    }

    #[test]
    fn git_and_tool_refresh_policy_uses_only_relevant_inputs() {
        use RefreshAction::*;
        for git_sidebar in [false, true] {
            for history_expanded in [false, true] {
                for has_diff in [false, true] {
                    let context = RefreshContext {
                        git_sidebar,
                        history_expanded,
                        has_diff,
                    };
                    assert_eq!(
                        refresh_actions(WorkspaceChange::ToolWrite, context),
                        vec![List, Status]
                    );
                    let mut index_actions = vec![Status];
                    if has_diff {
                        index_actions.push(ExistingDiff);
                    }
                    assert_eq!(
                        refresh_actions(WorkspaceChange::IndexWrite, context),
                        index_actions
                    );
                    for (change, preserve_diff) in [
                        (WorkspaceChange::Commit, true),
                        (WorkspaceChange::WorktreeWrite, false),
                    ] {
                        let mut expected = vec![Status];
                        if git_sidebar && history_expanded {
                            expected.push(History);
                        }
                        expected.push(if preserve_diff && has_diff {
                            ExistingDiff
                        } else {
                            List
                        });
                        assert_eq!(refresh_actions(change, context), expected);
                    }
                }
            }
        }
    }

    #[test]
    fn deferred_changes_remain_owned_until_writes_complete() {
        let mut changes = WorkspaceChanges::default();
        changes.defer(false, vec![PathBuf::from("a")], false);
        assert!(changes.take_ready(true).is_none());
        changes.defer(true, vec![PathBuf::from("b")], false);
        let ready = changes.take_ready(false).unwrap();
        assert!(ready.git_metadata_changed);
        assert_eq!(ready.changed_paths.len(), 2);
        assert!(changes.take_ready(false).is_none());
    }

    #[test]
    fn external_notifications_merge_paths_and_metadata_without_unbounded_growth() {
        let mut changes = ExternalChanges::default();
        let path = PathBuf::from("a");
        changes.merge(false, vec![path.clone()], false);
        changes.merge(true, vec![path, PathBuf::from("b")], false);
        assert_eq!(changes.changed_paths.len(), 2);
        assert!(changes.git_metadata_changed);
        changes.merge(
            false,
            (0..513).map(|n| PathBuf::from(n.to_string())).collect(),
            false,
        );
        assert!(changes.overflowed);
        assert!(changes.changed_paths.is_empty());
    }

    #[tokio::test]
    async fn save_and_deferred_watcher_batch_share_one_status_scan() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = create_workspace_at(ColorMode::Ansi16, dir.path().to_owned());
        app.scm.pending_status = None;
        app.workspace_changes
            .defer(false, vec![dir.path().join("other.txt")], false);

        app.on_workspace_change(WorkspaceChange::FileSaved);
        app.flush_workspace_changes();
        assert!(app.workspace_changes.deferred.is_none());
        assert!(app.scm.pending_status.is_some());
        assert!(!app.scm.status_refresh_deferred());

        // A later index change may have missed the scan and still needs a rerun.
        app.on_workspace_change(WorkspaceChange::External {
            git_metadata_changed: false,
            changed_paths: vec![],
            overflowed: false,
        });
        assert!(app.scm.status_refresh_deferred());
    }

    #[tokio::test]
    async fn index_write_with_queued_notification_still_refreshes_after_older_scan() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = create_workspace_at(ColorMode::Ansi16, dir.path().to_owned());
        assert!(app.scm.pending_status.is_some());
        assert!(!app.scm.status_refresh_deferred());
        app.workspace_changes.defer(false, vec![], false);
        app.on_workspace_change(WorkspaceChange::IndexWrite);
        app.flush_workspace_changes();
        assert!(app.workspace_changes.deferred.is_none());
        assert!(app.scm.status_refresh_deferred());
    }

    #[tokio::test]
    async fn unrelated_external_change_is_not_lost_during_local_write() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = create_workspace_at(ColorMode::Ansi16, dir.path().to_owned());
        let busy = app.services.jobs.spawn(JobPriority::Normal, None, async {
            std::future::pending::<Result<String>>().await
        });
        app.tools.pending_task = Some(tools::PendingToolTask {
            handle: busy,
            after: None,
            git_plan: false,
        });
        let path = dir.path().join("outside-write.txt");
        std::fs::write(&path, "external").unwrap();
        app.on_workspace_change(WorkspaceChange::External {
            git_metadata_changed: true,
            changed_paths: vec![path.clone()],
            overflowed: false,
        });
        let deferred = app
            .workspace_changes
            .deferred
            .as_ref()
            .expect("must queue external change");
        assert!(deferred.changed_paths.contains(&path));
        assert!(deferred.git_metadata_changed);
        let job = app.tools.pending_task.take().unwrap();
        app.services.jobs.cancel(job.handle.id);
        app.flush_workspace_changes();
        assert!(app.workspace_changes.deferred.is_none());
        assert!(!app.files.pending_lists.is_empty());
    }
}
