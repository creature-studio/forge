//! Identity and bookmarks for workbench content tabs.
//! Preview jobs remain owned by the existing PreviewState; inactive tabs
//! retain only small navigation metadata, not copies of document buffers.
use super::*;

pub(super) type TabId = u64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TabAction {
    Pin,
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
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum TabContent {
    File(PathBuf),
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
        self.tabs.iter().find(|tab| tab.path() == path)
    }

    fn get(&self, id: TabId) -> Option<&WorkspaceTab> {
        self.tabs.iter().find(|tab| tab.id == id)
    }

    fn pin(&mut self, path: PathBuf, bookmark: Bookmark) -> TabId {
        if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.path() == path) {
            tab.bookmark = bookmark;
            return tab.id;
        }
        self.next_id += 1;
        let id = self.next_id;
        self.tabs.push(WorkspaceTab {
            id,
            content: TabContent::File(path),
            bookmark,
        });
        id
    }

    fn remember(&mut self, path: &Path, bookmark: Bookmark) {
        if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.path() == path) {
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
            .map(WorkspaceTab::path)
            != target
        {
            self.restore = None;
        }
    }

    pub(super) fn take_restore(&mut self, path: &Path) -> Option<Bookmark> {
        let tab = self.restore.and_then(|id| self.get(id))?;
        if tab.path() != path {
            return None;
        }
        let bookmark = tab.bookmark;
        self.restore = None;
        Some(bookmark)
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
        if let Some(pending) = &self.preview_state.pending_preview {
            return Some(&pending.path);
        }
        self.preview_state
            .preview
            .as_ref()
            .map(|p| p.path.as_path())
    }

    pub(super) fn can_pin_workspace_document(&self) -> bool {
        !self.preview_state.preview_loading
            && self.preview_state.document_kind() != EntryKind::Directory
            && self.workspace_document().is_some_and(|path| {
                path.starts_with(self.files.root()) && self.workspace_tabs.for_path(path).is_none()
            })
    }

    fn workspace_bookmark(&self) -> Bookmark {
        Bookmark {
            line: self.preview_source_line().max(1),
            row: self.preview_state.presentation.preview_scroll,
            column: self.preview_state.presentation.preview_scroll_x,
            markdown_code: self.preview_state.markdown_code,
        }
    }

    pub(super) fn remember_workspace_tab(&mut self) {
        if self.preview_state.preview_loading {
            return;
        }
        if let Some(path) = self
            .workspace_document()
            .filter(|path| self.workspace_tabs.for_path(path).is_some())
            .map(Path::to_owned)
        {
            let bookmark = self.workspace_bookmark();
            self.workspace_tabs.remember(&path, bookmark);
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
        let path = tab.path().to_owned();
        let line = tab.bookmark.line.max(1);
        if self.workspace_document() == Some(path.as_path()) && !self.preview_state.preview_loading
        {
            self.focus_workspace_input();
            self.session.focus = PaneFocus::Preview;
            return;
        }
        self.remember_workspace_tab();
        self.focus_workspace_input();
        self.reveal_file(path, line);
        if self.navigation.has_pending() {
            self.workspace_tabs.restore = Some(id);
        }
    }

    pub(super) fn handle_workspace_tab_action(&mut self, action: TabAction) {
        if self.in_git_sidebar() || self.write_busy() {
            return;
        }
        match action {
            TabAction::Pin => {
                if self.can_pin_workspace_document() {
                    let path = self.workspace_document().unwrap().to_owned();
                    let bookmark = self.workspace_bookmark();
                    self.workspace_tabs.pin(path, bookmark);
                }
            }
            TabAction::Activate(id) => self.activate_workspace_tab(id),
            TabAction::Close(id) => {
                let active = self
                    .workspace_document()
                    .and_then(|path| self.workspace_tabs.for_path(path))
                    .map(|tab| tab.id);
                if let Some(next) = self.workspace_tabs.close(id) {
                    if active == Some(id) {
                        self.activate_workspace_tab(next);
                    }
                }
                // Closing the final pinned tab returns to the ordinary
                // transient preview; it never closes an editor or a PTY.
            }
            TabAction::Cycle(backward) => {
                let active = self
                    .workspace_document()
                    .and_then(|path| self.workspace_tabs.for_path(path))
                    .map(|tab| tab.id);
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
