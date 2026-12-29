//! Identity and bookmarks for workbench content tabs.
//! Tab identity and bookmarks are separate from document content. Live
//! editor buffers remain owned by EditingState, including inactive drafts.
use super::*;

pub(super) type TabId = u64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TabAction {
    Pin,
    FocusPreview,
    ActivateTerminal(u64),
    CloseTerminal(u64),
    NewTerminal,
    Activate(TabId),
    Close(TabId),
    Cycle(bool),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Bookmark {
    line: usize,
    row: usize,
    column: usize,
    markdown_code: bool,
    hunk: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum TabContent {
    File(PathBuf),
    WorkingDiff {
        repo: PathBuf,
        path: String,
        side: DiffSide,
    },
}

#[derive(Debug, Clone)]
pub(super) struct WorkspaceTab {
    pub(super) id: TabId,
    pub(super) content: TabContent,
    bookmark: Bookmark,
}

impl WorkspaceTab {
    pub(super) fn path(&self) -> &Path {
        match &self.content {
            TabContent::File(path) => path,
            TabContent::WorkingDiff { path, .. } => Path::new(path),
        }
    }
}

#[derive(Default)]
pub(super) struct WorkspaceTabs {
    tabs: Vec<WorkspaceTab>,
    next_id: TabId,
    restore: Option<TabId>,
}

impl WorkspaceTabs {
    pub(super) fn tabs(&self) -> &[WorkspaceTab] {
        &self.tabs
    }

    pub(super) fn for_path(&self, path: &Path) -> Option<&WorkspaceTab> {
        self.tabs
            .iter()
            .find(|tab| matches!(&tab.content, TabContent::File(p) if p == path))
    }

    fn for_diff(&self, repo: &Path, path: &str, side: DiffSide) -> Option<&WorkspaceTab> {
        self.tabs.iter().find(|tab| matches!(&tab.content, TabContent::WorkingDiff { repo: r, path: p, side: s } if r == repo && p == path && *s == side))
    }

    fn get(&self, id: TabId) -> Option<&WorkspaceTab> {
        self.tabs.iter().find(|tab| tab.id == id)
    }

    fn pin(&mut self, path: PathBuf, bookmark: Bookmark) -> TabId {
        self.pin_content(TabContent::File(path), bookmark)
    }

    fn pin_content(&mut self, content: TabContent, bookmark: Bookmark) -> TabId {
        if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.content == content) {
            tab.bookmark = bookmark;
            return tab.id;
        }
        self.next_id += 1;
        let id = self.next_id;
        self.tabs.push(WorkspaceTab {
            id,
            content,
            bookmark,
        });
        id
    }

    fn remember(&mut self, id: TabId, bookmark: Bookmark) {
        if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == id) {
            tab.bookmark = bookmark;
        }
    }

    fn close(&mut self, id: TabId) -> Option<TabId> {
        let i = self.tabs.iter().position(|tab| tab.id == id)?;
        self.tabs.remove(i);
        if self.restore == Some(id) {
            self.restore = None;
        }
        self.tabs
            .get(i.min(self.tabs.len().saturating_sub(1)))
            .map(|tab| tab.id)
    }

    fn cycle(&self, active: Option<TabId>, backward: bool) -> Option<TabId> {
        let len = self.tabs.len();
        if len == 0 {
            return None;
        }
        let i = self.tabs.iter().position(|tab| Some(tab.id) == active);
        let next = match i {
            Some(i) if backward => (i + len - 1) % len,
            Some(i) => (i + 1) % len,
            None if backward => len - 1,
            None => 0,
        };
        Some(self.tabs[next].id)
    }

    pub(super) fn cancel_unrelated_restore(&mut self, target: Option<&Path>) {
        if self
            .restore
            .and_then(|id| self.get(id))
            .and_then(|tab| match &tab.content {
                TabContent::File(path) => Some(path.as_path()),
                _ => None,
            })
            != target
            || target.is_none()
        {
            self.restore = None;
        }
    }

    pub(super) fn take_restore(&mut self, path: &Path) -> Option<Bookmark> {
        let tab = self.restore.and_then(|id| self.get(id))?;
        if !matches!(&tab.content, TabContent::File(p) if p == path) {
            return None;
        }
        let bookmark = tab.bookmark;
        self.restore = None;
        Some(bookmark)
    }

    pub(super) fn cancel_unrelated_diff_restore(
        &mut self,
        repo: Option<&Path>,
        path: &str,
        side: DiffSide,
    ) {
        if !self.restore.and_then(|id| self.get(id)).is_some_and(|tab| {
            matches!(&tab.content, TabContent::WorkingDiff { repo: r, path: p, side: s }
                if Some(r.as_path()) == repo && p == path && *s == side)
        }) {
            self.restore = None;
        }
    }

    pub(super) fn take_diff_restore(
        &mut self,
        diff: &FileDiff,
        source: &DiffSource,
    ) -> Option<(usize, usize, Option<usize>)> {
        let tab = self.restore.and_then(|id| self.get(id))?;
        if !matches!(&tab.content, TabContent::WorkingDiff { repo, path, side }
            if *repo == diff.repo_root && *path == diff.path && *side == diff.side && *source == DiffSource::Working(*side))
        {
            return None;
        }
        let bookmark = tab.bookmark;
        self.restore = None;
        Some((bookmark.row, bookmark.column, bookmark.hunk))
    }

    pub(super) fn reset(&mut self) {
        self.tabs.clear();
        self.restore = None;
        // Never reuse a tab ID across workspace switches.
    }
}

impl App {
    /// Current tab identity follows the owned preview job, not the sidebar row.
    pub(super) fn workspace_document(&self) -> Option<&Path> {
        if self.in_git_sidebar() || !matches!(self.preview_state.preview_mode, PreviewMode::File) {
            return None;
        }
        if self.editing.in_preview {
            if let Some(path) = self.active_editor_path() {
                return Some(path);
            }
        }
        if let Some(pending) = &self.preview_state.pending_preview {
            return Some(&pending.path);
        }
        self.preview_state
            .preview
            .as_ref()
            .map(|p| p.path.as_path())
    }

    fn workspace_diff(&self) -> Option<(&Path, &str, DiffSide)> {
        if !self.in_git_sidebar() || !matches!(self.preview_state.preview_mode, PreviewMode::Diff) {
            return None;
        }
        let DiffSource::Working(side) = self.preview_state.diff_source else {
            return None;
        };
        let diff = self.preview_state.file_diff.as_ref()?;
        (diff.side == side).then_some((diff.repo_root.as_path(), diff.path.as_str(), side))
    }

    pub(super) fn active_workspace_tab(&self) -> Option<TabId> {
        if let Some((repo, path, side)) = self.workspace_diff() {
            return self.workspace_tabs.for_diff(repo, path, side).map(|t| t.id);
        }
        if self.preview_state.preview_loading && self.in_git_sidebar() {
            if let Some(pending) = &self.preview_state.pending_diff {
                if let DiffSource::Working(side) = pending.source {
                    return self
                        .repo_root()
                        .as_deref()
                        .and_then(|repo| self.workspace_tabs.for_diff(repo, &pending.path, side))
                        .map(|t| t.id);
                }
            }
        }
        self.workspace_document()
            .and_then(|path| self.workspace_tabs.for_path(path))
            .map(|t| t.id)
    }

    /// The unpinned document occupies a visible transient tab. It is
    /// replaced by the next ordinary file/diff selection.
    pub(super) fn transient_workspace_label(&self) -> Option<String> {
        if self.active_workspace_tab().is_some() {
            return None;
        }
        let filename = |path: &Path| {
            path.file_name()
                .unwrap_or(path.as_os_str())
                .to_string_lossy()
                .into_owned()
        };
        if let Some(path) = self.workspace_document() {
            return Some(filename(path));
        }
        if let Some((_, path, side)) = self.workspace_diff() {
            return Some(format!(
                "{} · {}",
                if side == DiffSide::Staged { "S" } else { "U" },
                filename(Path::new(path))
            ));
        }
        None
    }

    pub(super) fn can_pin_workspace_document(&self) -> bool {
        if self.preview_state.preview_loading || self.active_workspace_tab().is_some() {
            return false;
        }
        if self.workspace_diff().is_some() {
            return self
                .preview_state
                .file_diff
                .as_ref()
                .is_some_and(|diff| self.diff_matches_selection(diff));
        }
        self.preview_state.document_kind() != EntryKind::Directory
            && self
                .workspace_document()
                .is_some_and(|path| path.starts_with(self.files.root()))
    }

    /// Editing fixes the transient document's identity without duplicating
    /// its text or resetting the existing bookmark.
    pub(super) fn pin_editor_document(&mut self, path: &Path) {
        if self.workspace_tabs.for_path(path).is_none() {
            let bookmark = self.workspace_bookmark();
            self.workspace_tabs.pin(path.to_owned(), bookmark);
        }
    }

    pub(super) fn forget_editor_tab(&mut self, path: &Path) {
        if let Some(id) = self.workspace_tabs.for_path(path).map(|tab| tab.id) {
            self.tab_interaction.forget(tab_group::TabKey::Document(id));
            self.workspace_tabs.close(id);
        }
    }

    pub(super) fn rename_editor_tab(&mut self, old: &Path, new: &Path) {
        let Some(id) = self.workspace_tabs.for_path(old).map(|tab| tab.id) else {
            self.pin_editor_document(new);
            return;
        };
        // A Save As must keep the originating tab ID. The caller must
        // already have excluded another live buffer at the destination.
        if let Some(duplicate) = self.workspace_tabs.for_path(new).map(|tab| tab.id) {
            if duplicate != id {
                self.tab_interaction
                    .forget(tab_group::TabKey::Document(duplicate));
                self.workspace_tabs.close(duplicate);
            }
        }
        if let Some(tab) = self.workspace_tabs.tabs.iter_mut().find(|tab| tab.id == id) {
            tab.content = TabContent::File(new.to_owned());
        }
    }

    /// Pin the exact selected file even if its asynchronous preview is
    /// still loading. Never capture the previous document's bookmark.
    pub(super) fn pin_selected_file_tab(&mut self) {
        if self.navigation_busy() {
            return;
        }
        let Some(entry) = self
            .files
            .visible
            .get(self.files.selected)
            .map(|row| &row.entry)
        else {
            return;
        };
        if entry.kind == EntryKind::Directory || !entry.path.starts_with(self.files.root()) {
            return;
        }
        let path = entry.path.clone();
        let current = self.workspace_document() == Some(path.as_path());
        let bookmark = if current && !self.preview_state.preview_loading {
            self.workspace_bookmark()
        } else {
            Bookmark {
                line: 1,
                ..Bookmark::default()
            }
        };
        self.workspace_tabs.pin(path, bookmark);
        if !current {
            self.open_selected();
        }
    }

    fn workspace_bookmark(&self) -> Bookmark {
        Bookmark {
            line: self.preview_source_line().max(1),
            row: self.preview_state.presentation.preview_scroll,
            column: self.preview_state.presentation.preview_scroll_x,
            markdown_code: self.preview_state.markdown_code,
            hunk: self.preview_state.hunk_index,
        }
    }

    pub(super) fn remember_workspace_tab(&mut self) {
        if self.preview_state.preview_loading {
            return;
        }
        if let Some(id) = self.active_workspace_tab() {
            let bookmark = self.workspace_bookmark();
            self.workspace_tabs.remember(id, bookmark);
        }
    }

    pub(super) fn apply_workspace_bookmark(&mut self, bookmark: Bookmark) {
        let markdown = self.markdown_available();
        self.preview_state.markdown_code = bookmark.markdown_code;
        if markdown && !bookmark.markdown_code {
            self.preview_state.navigation.pending_source_line = None;
            self.preview_state.presentation.preview_scroll = bookmark.row;
        } else {
            self.preview_state
                .reveal_source_line(bookmark.line.max(1), markdown);
        }
        self.preview_state.presentation.preview_scroll_x = bookmark.column;
    }

    fn activate_workspace_tab(&mut self, id: TabId) {
        let Some(tab) = self.workspace_tabs.get(id) else {
            return;
        };
        let content = tab.content.clone();
        let bookmark = tab.bookmark;
        if self.active_workspace_tab() == Some(id)
            && !self.preview_state.preview_loading
            && (matches!(content, TabContent::File(_))
                || self
                    .preview_state
                    .file_diff
                    .as_ref()
                    .is_some_and(|d| self.diff_matches_selection(d)))
        {
            self.focus_workspace_input();
            self.session.focus = PaneFocus::Preview;
            self.maybe_open_direct_editor();
            return;
        }
        self.remember_workspace_tab();
        self.focus_workspace_input();
        match content {
            TabContent::File(path) => {
                if self.in_git_sidebar() {
                    self.leave_git_sidebar();
                }
                // A deleted or untitled document can still have a live
                // in-memory draft. It must not depend on a successful disk reveal.
                if !path.is_file() && self.restore_parked_inline(&path) {
                    return;
                }
                self.reveal_file(path.clone(), bookmark.line.max(1));
                if self.navigation.has_pending() {
                    self.workspace_tabs.restore = Some(id);
                } else if self.workspace_document() == Some(path.as_path())
                    && !self.preview_state.preview_loading
                {
                    self.apply_workspace_bookmark(bookmark);
                    self.maybe_open_direct_editor();
                }
            }
            TabContent::WorkingDiff { repo, path, side } => {
                // Until all write commands are independent of SCM selection,
                // bind the existing Git row to the exact repository/path/side.
                // A disappeared change must never select another file or side.
                if self.repo_root().as_deref() != Some(repo.as_path()) {
                    self.session.status = "Diff tab belongs to another repository".into();
                    return;
                }
                let (u, s) = self.scm_slices();
                let entries = if side == DiffSide::Unstaged { u } else { s };
                if !entries.iter().any(|e| e.path == path && e.side == side) {
                    self.session.status =
                        format!("Diff tab no longer has {} changes: {path}", side.label());
                    return;
                }
                let column = if side == DiffSide::Unstaged {
                    StagingColumn::Unstaged
                } else {
                    StagingColumn::Staged
                };
                if !self.in_git_sidebar() {
                    self.enter_git_sidebar();
                }
                expand_ancestors_for_path(self.scm.expanded_mut(column), &path);
                let rows = self.scm_rows();
                let (u, s) = self.scm_slices();
                let Some(index) = rows.iter().position(|row| {
                    scm_entry(row, u, s).is_some_and(|e| e.path == path && e.side == side)
                }) else {
                    self.session.status = "Cannot locate exact Git change for tab".into();
                    return;
                };
                self.scm.scm_selected = index;
                self.scm.follow_selection = true;
                self.navigation.cancel_diff_resume();
                self.request_diff(path, side);
                if self.preview_state.pending_diff.is_some() {
                    self.workspace_tabs.restore = Some(id);
                }
                self.session.focus = PaneFocus::Preview;
            }
        }
    }

    fn activate_group_key(&mut self, key: tab_group::TabKey) {
        use tab_group::TabKey;
        match key {
            TabKey::Document(id) => self.activate_workspace_tab(id),
            TabKey::Terminal(id) => self.activate_terminal_tab(id),
            TabKey::Transient => {
                self.focus_workspace_input();
                self.session.focus = PaneFocus::Preview;
            }
        }
    }

    pub(super) fn handle_workspace_tab_action(&mut self, action: TabAction) {
        if self.navigation_busy() || self.editing.exit_confirmation() {
            return;
        }
        match action {
            TabAction::Pin => {
                if self.can_pin_workspace_document() {
                    let bookmark = self.workspace_bookmark();
                    if let Some((repo, path, side)) = self.workspace_diff() {
                        let content = TabContent::WorkingDiff {
                            repo: repo.to_owned(),
                            path: path.to_owned(),
                            side,
                        };
                        self.workspace_tabs.pin_content(content, bookmark);
                    } else if let Some(path) = self.workspace_document().map(Path::to_owned) {
                        self.workspace_tabs.pin(path, bookmark);
                    }
                }
            }
            TabAction::FocusPreview => {
                self.focus_workspace_input();
                self.session.focus = PaneFocus::Preview;
            }
            TabAction::ActivateTerminal(id) => {
                self.activate_group_key(tab_group::TabKey::Terminal(id))
            }
            TabAction::CloseTerminal(id) => {
                let was_visible = self
                    .terminals
                    .active
                    .as_ref()
                    .is_some_and(|t| t.is_visible());
                self.close_terminal_tab_by_id(id);
                if self.terminals_in_main_group()
                    && self.detached_terminal_id().is_none()
                    && !was_visible
                {
                    if let Some(term) = &mut self.terminals.active {
                        term.set_visible(false);
                    }
                }
            }
            TabAction::NewTerminal => self.open_terminal_tab(),
            TabAction::Activate(id) => self.activate_group_key(tab_group::TabKey::Document(id)),
            TabAction::Close(id) => {
                let active = if self.terminals_in_main_group() {
                    match self.main_tab_group().active {
                        Some(tab_group::TabKey::Document(id)) => Some(id),
                        _ => None,
                    }
                } else {
                    self.active_workspace_tab()
                };
                let Some(content) = self.workspace_tabs.get(id).map(|tab| tab.content.clone())
                else {
                    return;
                };
                if let TabContent::File(path) = &content {
                    if !self.request_close_editor_path(path) {
                        return;
                    }
                }
                self.tab_interaction.forget(tab_group::TabKey::Document(id));
                let next = self.workspace_tabs.close(id);
                if active == Some(id) {
                    if matches!(content, TabContent::File(_)) {
                        self.request_file_preview(None);
                    }
                    if let Some(next) = next {
                        self.activate_workspace_tab(next);
                    }
                }
            }
            TabAction::Cycle(backward) => {
                if self.terminals_in_main_group() {
                    if let Some(key) = self.main_tab_group().adjacent(backward) {
                        self.activate_group_key(key);
                    }
                    return;
                }
                let active = self.active_workspace_tab();
                if let Some(id) = self.workspace_tabs.cycle(active, backward) {
                    self.activate_workspace_tab(id);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn only_accepted_reveals_supersede_a_tab_bookmark() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = create_workspace_at(ColorMode::Ansi16, dir.path().to_owned());
        let path = dir.path().join("current.txt");
        std::fs::write(&path, "first\nsecond").unwrap();
        let id = app.workspace_tabs.pin(path.clone(), Bookmark::default());
        app.workspace_tabs.restore = Some(id);

        app.reveal_file(dir.path().with_extension("outside"), 1);
        assert_eq!(app.workspace_tabs.restore, Some(id));
        app.reveal_file(path, 2);
        assert_eq!(app.workspace_tabs.restore, None);
    }

    #[test]
    fn stable_identity_duplicate_paths_and_neighbor_close() {
        let mut tabs = WorkspaceTabs::default();
        let a = tabs.pin(
            PathBuf::from("/a/main.rs"),
            Bookmark {
                line: 12,
                ..Default::default()
            },
        );
        let b = tabs.pin(PathBuf::from("/b/main.rs"), Bookmark::default());
        let c = tabs.pin(PathBuf::from("/c/mod.rs"), Bookmark::default());
        assert_ne!(a, b);
        assert_eq!(
            tabs.pin(
                PathBuf::from("/a/main.rs"),
                Bookmark {
                    line: 20,
                    ..Default::default()
                }
            ),
            a
        );
        assert_eq!(tabs.tabs().len(), 3);
        assert_eq!(tabs.cycle(Some(a), true), Some(c));
        assert_eq!(tabs.close(b), Some(c));
        assert_eq!(tabs.close(c), Some(a));
        tabs.restore = Some(a);
        assert!(tabs.take_restore(Path::new("/b/main.rs")).is_none());
        assert_eq!(tabs.take_restore(Path::new("/a/main.rs")).unwrap().line, 20);
        tabs.reset();
        assert!(tabs.tabs().is_empty());
        assert_ne!(
            tabs.pin(PathBuf::from("/a/main.rs"), Bookmark::default()),
            a
        );
    }
}
