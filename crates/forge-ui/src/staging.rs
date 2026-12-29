//! VS Code–style Source Control sidebar (sectioned directory tree).
//!
//! Drawn into the left sidebar when `ActivityTab::Git` is active.
//! Changes are grouped by path segments with expandable folders, and a
//! collapsible HISTORY accordion (lane graph + per-commit file tree) follows
//! them.

use std::collections::{BTreeMap, HashMap, HashSet};

use forge_model::{ChangeEntry, CommitChange, DiffSide, GitStatus, GraphCommit, UpstreamStatus};
use forge_theme::Theme;
use ratatui::layout::{Constraint, Layout, Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, List, ListItem, Paragraph};
use ratatui::Frame;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::graph::{
    change_color, flatten_changes_with_compact, lane_color, ChangeRow, GraphCell, GraphLayout,
    LANE_WIDTH,
};
use crate::icons::{icon_mode, IconMode, Icons};
use crate::sticky;
use crate::style::{self, rgb};
use crate::tree::fit_compact_label;
use crate::ListViewport;

/// Which section a change belongs to (unstaged vs staged).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum StagingColumn {
    #[default]
    Unstaged,
    Staged,
}

impl StagingColumn {
    pub fn side(self) -> DiffSide {
        match self {
            StagingColumn::Unstaged => DiffSide::Unstaged,
            StagingColumn::Staged => DiffSide::Staged,
        }
    }

    pub fn toggle(self) -> Self {
        match self {
            StagingColumn::Unstaged => StagingColumn::Staged,
            StagingColumn::Staged => StagingColumn::Unstaged,
        }
    }
}

/// One row in the SCM sidebar list (section / folder / file / history).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScmRow {
    Section {
        title: &'static str,
        count: usize,
        column: StagingColumn,
    },
    /// Expandable directory grouping under CHANGES / STAGED.
    Folder {
        column: StagingColumn,
        /// Repo-relative dir path (`/` separators, no trailing slash).
        path: String,
        /// Last path segment (display name).
        name: String,
        depth: u16,
        expanded: bool,
        /// Number of change files under this folder (recursive).
        file_count: usize,
    },
    Change {
        column: StagingColumn,
        /// Index into the unstaged / staged slice.
        index: usize,
        depth: u16,
    },
    /// Collapsible HISTORY header holding the commit graph.
    HistorySection {
        count: usize,
        expanded: bool,
        loading: bool,
    },
    /// One commit row; `index` selects the commit.
    Commit { index: usize },
    /// Directory grouping inside one commit's changed files.
    CommitFolder {
        /// Index of the commit this folder belongs to.
        commit: usize,
        path: String,
        name: String,
        depth: u16,
        expanded: bool,
        file_count: usize,
    },
    /// One file changed by a commit; `index` selects its [`CommitChange`].
    CommitFile {
        commit: usize,
        index: usize,
        depth: u16,
    },
}

impl ScmRow {
    /// Section a staging row belongs to; `None` for history rows.
    pub fn column(&self) -> Option<StagingColumn> {
        match self {
            ScmRow::Section { column, .. }
            | ScmRow::Folder { column, .. }
            | ScmRow::Change { column, .. } => Some(*column),
            ScmRow::HistorySection { .. }
            | ScmRow::Commit { .. }
            | ScmRow::CommitFolder { .. }
            | ScmRow::CommitFile { .. } => None,
        }
    }

    pub fn is_change(&self) -> bool {
        matches!(self, ScmRow::Change { .. })
    }

    pub fn is_folder(&self) -> bool {
        matches!(self, ScmRow::Folder { .. })
    }

    pub fn is_commit(&self) -> bool {
        matches!(self, ScmRow::Commit { .. })
    }

    pub fn is_commit_file(&self) -> bool {
        matches!(self, ScmRow::CommitFile { .. })
    }

    pub fn depth(&self) -> u16 {
        match self {
            ScmRow::Section { .. } | ScmRow::HistorySection { .. } | ScmRow::Commit { .. } => 0,
            ScmRow::Folder { depth, .. }
            | ScmRow::Change { depth, .. }
            | ScmRow::CommitFolder { depth, .. }
            | ScmRow::CommitFile { depth, .. } => *depth,
        }
    }

    /// Index of the commit for history rows.
    pub fn commit(&self) -> Option<usize> {
        match self {
            ScmRow::Commit { index } => Some(*index),
            ScmRow::CommitFolder { commit, .. } | ScmRow::CommitFile { commit, .. } => {
                Some(*commit)
            }
            _ => None,
        }
    }
}

#[derive(Default)]
struct DirNode {
    dirs: BTreeMap<String, DirNode>,
    /// Indices into the ChangeEntry slice for files directly in this dir.
    files: Vec<usize>,
}

impl DirNode {
    fn file_count(&self) -> usize {
        self.files.len() + self.dirs.values().map(DirNode::file_count).sum::<usize>()
    }
}

fn insert_entry(root: &mut DirNode, path: &str, index: usize) {
    let parts: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    if parts.is_empty() {
        return;
    }
    if parts.len() == 1 {
        root.files.push(index);
        return;
    }
    let mut node = root;
    for seg in &parts[..parts.len() - 1] {
        node = node.dirs.entry((*seg).to_string()).or_default();
    }
    node.files.push(index);
}

fn build_dir_tree(entries: &[ChangeEntry]) -> DirNode {
    let mut root = DirNode::default();
    for (i, e) in entries.iter().enumerate() {
        insert_entry(&mut root, &e.path, i);
    }
    // Keep files in path order (entries are usually sorted; stabilize by index).
    root.files.sort_unstable();
    sort_files_recursive(&mut root);
    root
}

fn sort_files_recursive(node: &mut DirNode) {
    node.files.sort_unstable();
    for child in node.dirs.values_mut() {
        sort_files_recursive(child);
    }
}

fn flatten_dir(
    node: &DirNode,
    prefix: &str,
    depth: u16,
    column: StagingColumn,
    expanded: &HashSet<String>,
    out: &mut Vec<ScmRow>,
) {
    for (name, child) in &node.dirs {
        let path = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}/{name}")
        };
        let file_count = child.file_count();
        let is_exp = expanded.contains(&path);
        out.push(ScmRow::Folder {
            column,
            path: path.clone(),
            name: name.clone(),
            depth,
            expanded: is_exp,
            file_count,
        });
        if is_exp {
            flatten_dir(child, &path, depth.saturating_add(1), column, expanded, out);
        }
    }
    for &index in &node.files {
        out.push(ScmRow::Change {
            column,
            index,
            depth,
        });
    }
}

/// Merge visible unbranched directory chains in the Git tree.
/// The final row keeps the deepest real directory path, expansion state,
/// and unchanged change/commit identity. File counts prevent swallowing
/// directories with sibling changes. All descendants get adjusted depth.
pub fn compact_scm_rows(rows: &[ScmRow]) -> Vec<ScmRow> {
    let mut result = Vec::with_capacity(rows.len());
    let mut active: Vec<(u16, u16)> = Vec::new();
    let mut i = 0;
    while i < rows.len() {
        let depth = rows[i].depth();
        while active.last().is_some_and(|(bottom, _)| depth <= *bottom) {
            active.pop();
        }
        let removed = active.iter().map(|(_, n)| *n as u32).sum::<u32>() as u16;
        let mut last = i;
        let mut label = match &rows[i] {
            ScmRow::Folder { name, .. } | ScmRow::CommitFolder { name, .. } => Some(name.clone()),
            _ => None,
        };
        while let (Some(next), Some(label)) = (rows.get(last + 1), label.as_mut()) {
            let same_chain = match (&rows[last], next) {
                (
                    ScmRow::Folder {
                        column: a,
                        path,
                        expanded: true,
                        file_count: total,
                        depth,
                        ..
                    },
                    ScmRow::Folder {
                        column: b,
                        path: child,
                        file_count: count,
                        depth: next_depth,
                        name,
                        ..
                    },
                ) => {
                    let direct = child
                        .strip_prefix(path.as_str())
                        .is_some_and(|rest| rest.starts_with('/') && !rest[1..].contains('/'));
                    if a == b
                        && total == count
                        && *total > 0
                        && *next_depth == depth.saturating_add(1)
                        && direct
                    {
                        label.push_str(" / ");
                        label.push_str(name);
                        true
                    } else {
                        false
                    }
                }
                (
                    ScmRow::CommitFolder {
                        commit: a,
                        path,
                        expanded: true,
                        file_count: total,
                        depth,
                        ..
                    },
                    ScmRow::CommitFolder {
                        commit: b,
                        path: child,
                        file_count: count,
                        depth: next_depth,
                        name,
                        ..
                    },
                ) => {
                    let direct = child
                        .strip_prefix(path.as_str())
                        .is_some_and(|rest| rest.starts_with('/') && !rest[1..].contains('/'));
                    if a == b
                        && total == count
                        && *total > 0
                        && *next_depth == depth.saturating_add(1)
                        && direct
                    {
                        label.push_str(" / ");
                        label.push_str(name);
                        true
                    } else {
                        false
                    }
                }
                _ => false,
            };
            if !same_chain {
                break;
            }
            last += 1;
        }
        let mut visible = rows[last].clone();
        let visual_depth = depth.saturating_sub(removed);
        match &mut visible {
            ScmRow::Folder { depth, name, .. } | ScmRow::CommitFolder { depth, name, .. } => {
                *depth = visual_depth;
                if last > i {
                    *name = label.expect("compact folder label");
                }
            }
            ScmRow::Change { depth, .. } | ScmRow::CommitFile { depth, .. } => {
                *depth = visual_depth
            }
            _ => {}
        }
        if last > i {
            active.push((rows[last].depth(), rows[last].depth() - depth));
        }
        result.push(visible);
        i = last + 1;
    }
    result
}

/// Build the SCM list: CHANGES tree + STAGED tree + the HISTORY accordion.
pub fn build_scm_rows(
    unstaged: &[ChangeEntry],
    staged: &[ChangeEntry],
    expanded_unstaged: &HashSet<String>,
    expanded_staged: &HashSet<String>,
    history: &HistoryView<'_>,
) -> Vec<ScmRow> {
    build_scm_rows_with_compact(
        unstaged,
        staged,
        expanded_unstaged,
        expanded_staged,
        history,
        false,
    )
}

/// One row model shared by rendering, navigation and mouse hit testing.
pub fn build_scm_rows_with_compact(
    unstaged: &[ChangeEntry],
    staged: &[ChangeEntry],
    expanded_unstaged: &HashSet<String>,
    expanded_staged: &HashSet<String>,
    history: &HistoryView<'_>,
    compact: bool,
) -> Vec<ScmRow> {
    let mut rows = Vec::with_capacity(3 + unstaged.len() + staged.len() + history.commits.len());
    rows.push(ScmRow::Section {
        title: "CHANGES",
        count: unstaged.len(),
        column: StagingColumn::Unstaged,
    });
    if history.flat_files {
        push_flat_changes(&mut rows, unstaged, StagingColumn::Unstaged);
    } else {
        let u_tree = build_dir_tree(unstaged);
        flatten_dir(
            &u_tree,
            "",
            0,
            StagingColumn::Unstaged,
            expanded_unstaged,
            &mut rows,
        );
    }
    rows.push(ScmRow::Section {
        title: "STAGED",
        count: staged.len(),
        column: StagingColumn::Staged,
    });
    if history.flat_files {
        push_flat_changes(&mut rows, staged, StagingColumn::Staged);
    } else {
        let s_tree = build_dir_tree(staged);
        flatten_dir(
            &s_tree,
            "",
            0,
            StagingColumn::Staged,
            expanded_staged,
            &mut rows,
        );
    }
    if compact {
        rows = compact_scm_rows(&rows);
    }
    push_history_rows(&mut rows, history, compact);
    rows
}

fn push_flat_changes(rows: &mut Vec<ScmRow>, entries: &[ChangeEntry], column: StagingColumn) {
    let mut indices: Vec<_> = (0..entries.len()).collect();
    indices.sort_by(|&a, &b| entries[a].path.cmp(&entries[b].path));
    rows.extend(indices.into_iter().map(|index| ScmRow::Change {
        column,
        index,
        depth: 0,
    }));
}

/// Commit graph data for the HISTORY accordion.
#[derive(Debug)]
pub struct HistoryView<'a> {
    /// Whether the section itself is open.
    pub expanded: bool,
    /// Shared SCM file presentation mode; the commit graph remains unchanged.
    pub flat_files: bool,
    /// A commit-graph load is in flight.
    pub loading: bool,
    /// Commits in display order (children before parents).
    pub commits: &'a [GraphCommit],
    /// Lane glyphs, one row per commit.
    pub layout: &'a GraphLayout,
    /// Commits whose file list is open.
    pub expanded_commits: &'a HashSet<String>,
    /// Directories opened inside a commit, keyed by [`dir_key`].
    pub expanded_dirs: &'a HashSet<String>,
    /// Changed files per commit, loaded on first expansion.
    pub files: &'a HashMap<String, Vec<CommitChange>>,
    /// The current branch's fetch upstream is local tracking state, not live remote data.
    pub upstream: &'a UpstreamStatus,
    pub current_branch: &'a str,
    pub unpushed: &'a HashSet<String>,
    pub incoming: &'a HashSet<String>,
    pub ahead: usize,
    pub behind: usize,
    pub counts_truncated: bool,
}

/// Append the HISTORY section and, when open, each commit plus the file tree of
/// expanded commits.
fn push_history_rows(rows: &mut Vec<ScmRow>, history: &HistoryView<'_>, compact: bool) {
    rows.push(ScmRow::HistorySection {
        count: history.commits.len(),
        expanded: history.expanded,
        loading: history.loading,
    });
    if !history.expanded {
        return;
    }
    for (index, commit) in history.commits.iter().enumerate() {
        rows.push(ScmRow::Commit { index });
        if !history.expanded_commits.contains(&commit.id) {
            continue;
        }
        let Some(changes) = history.files.get(&commit.id) else {
            // Still loading; the commit row shows the hint itself.
            continue;
        };
        if history.flat_files {
            // Keep stable indices into the original change list. Sort only
            // this presentation, so file identity and historical Diff agree.
            let mut indices: Vec<_> = (0..changes.len()).collect();
            indices.sort_by(|&a, &b| changes[a].path.cmp(&changes[b].path));
            rows.extend(indices.into_iter().map(|file| ScmRow::CommitFile {
                commit: index,
                index: file,
                depth: 1,
            }));
            continue;
        }
        for row in
            flatten_changes_with_compact(&commit.id, changes, history.expanded_dirs, 1, compact)
        {
            rows.push(match row {
                ChangeRow::Folder {
                    path,
                    name,
                    depth,
                    expanded,
                    files,
                } => ScmRow::CommitFolder {
                    commit: index,
                    path,
                    name,
                    depth,
                    expanded,
                    file_count: files,
                },
                ChangeRow::File { index: file, depth } => ScmRow::CommitFile {
                    commit: index,
                    index: file,
                    depth,
                },
            });
        }
    }
}

/// Expand every ancestor directory of `rela_path` so the file row is visible.
pub fn expand_ancestors_for_path(expanded: &mut HashSet<String>, rela_path: &str) {
    let parts: Vec<&str> = rela_path.split('/').filter(|s| !s.is_empty()).collect();
    if parts.len() < 2 {
        return;
    }
    let mut acc = String::new();
    for seg in &parts[..parts.len() - 1] {
        if acc.is_empty() {
            acc.push_str(seg);
        } else {
            acc.push('/');
            acc.push_str(seg);
        }
        expanded.insert(acc.clone());
    }
}

/// Resolve a SCM row to a change entry, if any.
pub fn scm_entry<'a>(
    row: &ScmRow,
    unstaged: &'a [ChangeEntry],
    staged: &'a [ChangeEntry],
) -> Option<&'a ChangeEntry> {
    match row {
        ScmRow::Change {
            column: StagingColumn::Unstaged,
            index,
            ..
        } => unstaged.get(*index),
        ScmRow::Change {
            column: StagingColumn::Staged,
            index,
            ..
        } => staged.get(*index),
        _ => None,
    }
}

/// First selectable change row in a column, or the section header if empty.
pub fn scm_jump_to_column(rows: &[ScmRow], column: StagingColumn) -> usize {
    rows.iter()
        .position(|r| matches!(r, ScmRow::Change { column: c, .. } if *c == column))
        .or_else(|| {
            rows.iter()
                .position(|r| matches!(r, ScmRow::Section { column: c, .. } if *c == column))
        })
        .unwrap_or(0)
}

/// Index of the nearest ancestor folder/section at `depth - 1`.
pub fn find_scm_parent_row(rows: &[ScmRow], index: usize) -> Option<usize> {
    let row = rows.get(index)?;
    let depth = row.depth();
    if depth == 0 {
        // History rows climb back to the HISTORY header.
        if row.commit().is_some() {
            return (0..index)
                .rev()
                .find(|&i| matches!(&rows[i], ScmRow::HistorySection { .. }));
        }
        // Walk up to the section header for this column.
        let col = row.column()?;
        return (0..index)
            .rev()
            .find(|&i| matches!(&rows[i], ScmRow::Section { column: c, .. } if *c == col));
    }
    let target = depth - 1;
    if let Some(commit) = row.commit() {
        return (0..index).rev().find(|&i| {
            rows[i].commit() == Some(commit)
                && rows[i].depth() == target
                && !matches!(rows[i], ScmRow::CommitFile { .. })
        });
    }
    (0..index).rev().find(|&i| {
        matches!(&rows[i], ScmRow::Folder { depth: d, .. } if *d == target)
            || (target == 0 && matches!(&rows[i], ScmRow::Section { .. }))
    })
}

/// Immutable navigation projection. Compute parent links and the history
/// boundary once, together with the rows, instead of walking backwards
/// through potentially thousands of siblings on every sticky-scroll paint.
#[derive(Debug)]
pub struct ScmProjection {
    rows: Vec<ScmRow>,
    parents: Vec<Option<usize>>,
    history_split: usize,
}

impl ScmProjection {
    pub fn new(rows: Vec<ScmRow>) -> Self {
        let mut parents = Vec::with_capacity(rows.len());
        let mut sections = HashMap::new();
        let mut folders = HashMap::new();
        let mut commit_folders = HashMap::new();
        let mut history = None;
        let mut history_split = rows.len();
        for (index, row) in rows.iter().enumerate() {
            let depth = row.depth();
            let parent = if depth == 0 {
                if row.commit().is_some() {
                    history
                } else {
                    row.column()
                        .and_then(|column| sections.get(&column).copied())
                }
            } else if let Some(commit) = row.commit() {
                commit_folders.get(&(commit, depth - 1)).copied()
            } else {
                folders.get(&(depth - 1)).copied()
            };
            parents.push(parent);
            match row {
                ScmRow::Section { column, .. } => {
                    sections.insert(*column, index);
                    folders.insert(0, index);
                }
                ScmRow::Folder { depth, .. } => {
                    folders.insert(*depth, index);
                }
                ScmRow::HistorySection { .. } => {
                    history = Some(index);
                    history_split = history_split.min(index);
                }
                ScmRow::Commit { index: commit } => {
                    commit_folders.insert((*commit, 0), index);
                }
                ScmRow::CommitFolder { commit, depth, .. } => {
                    commit_folders.insert((*commit, *depth), index);
                }
                _ => {}
            }
        }
        Self {
            rows,
            parents,
            history_split,
        }
    }

    pub fn parent(&self, index: usize) -> Option<usize> {
        self.parents.get(index).copied().flatten()
    }

    /// The same parent as the old slice-local scan: a parent outside the
    /// pane (e.g. the separate HISTORY header) must not be pinned.
    pub fn parent_in_slice(&self, base: usize, index: usize) -> Option<usize> {
        self.parent(base.checked_add(index)?)?.checked_sub(base)
    }

    pub fn history_split(&self) -> usize {
        self.history_split
    }
}

impl std::ops::Deref for ScmProjection {
    type Target = [ScmRow];

    fn deref(&self) -> &Self::Target {
        &self.rows
    }
}

/// Hit regions for the SCM sidebar (occupies the left pane in Git mode).
#[derive(Debug, Clone, Copy, Default)]
pub struct StagingLayout {
    pub area: Rect,
    /// Scrollable list body (below the SOURCE CONTROL chip).
    pub inner: Rect,
    /// Always false for the sidebar path; kept for older call sites.
    pub collapsed: bool,
    // Legacy dual-column rects — empty in sidebar mode.
    pub unstaged: Rect,
    pub unstaged_inner: Rect,
    pub staged: Rect,
    pub staged_inner: Rect,
}

impl StagingLayout {
    pub fn contains(&self, column: u16, row: u16) -> bool {
        self.area.contains(Position { x: column, y: row })
    }

    /// Legacy dual-column hit test — unused in sidebar mode (always `None`).
    pub fn hit_column(&self, _column: u16, _row: u16) -> Option<StagingColumn> {
        None
    }
}

/// Borrowed SCM sidebar view model.
#[derive(Debug)]
pub struct StagingState<'a> {
    pub unstaged: &'a [ChangeEntry],
    pub staged: &'a [ChangeEntry],
    pub expanded_unstaged: &'a HashSet<String>,
    pub expanded_staged: &'a HashSet<String>,
    /// Commit graph accordion below the staging trees.
    pub history: &'a HistoryView<'a>,
    /// Index into the supplied rows; usize::MAX means another view owns selection.
    pub selected: usize,
    pub scroll: &'a mut usize,
    pub focused: bool,
    pub sticky_scroll: bool,
    pub compact_folders: bool,
    pub follow_selection: bool,
    pub sticky_headers: &'a mut Vec<usize>,
}

/// Draw the VS Code–style SCM sidebar into `area` (full left pane height).
pub fn draw_scm_sidebar(
    frame: &mut Frame<'_>,
    area: Rect,
    theme: &Theme,
    state: &mut StagingState<'_>,
) -> StagingLayout {
    let rows = build_scm_rows_with_compact(
        state.unstaged,
        state.staged,
        state.expanded_unstaged,
        state.expanded_staged,
        state.history,
        state.compact_folders,
    );
    draw_scm_sidebar_rows(frame, area, theme, state, &rows)
}

/// Draw the owner's already-computed projection; no tree reconstruction.
pub fn draw_scm_sidebar_rows(
    frame: &mut Frame<'_>,
    area: Rect,
    theme: &Theme,
    state: &mut StagingState<'_>,
    rows: &[ScmRow],
) -> StagingLayout {
    draw_scm_sidebar_indexed(frame, area, theme, state, rows, |i| {
        find_scm_parent_row(rows, i)
    })
}

/// Paint a borrowed row slice with the owner's precomputed parent links.
pub fn draw_scm_sidebar_indexed(
    frame: &mut Frame<'_>,
    area: Rect,
    theme: &Theme,
    state: &mut StagingState<'_>,
    rows: &[ScmRow],
    parent: impl Fn(usize) -> Option<usize> + Copy,
) -> StagingLayout {
    if area.width == 0 || area.height == 0 {
        return StagingLayout::default();
    }
    let body = area;
    let count = rows.len();
    let selected = if state.selected == usize::MAX {
        usize::MAX
    } else {
        state.selected.min(count.saturating_sub(1))
    };

    style::fill_panel(frame, body, theme);
    let viewport = ListViewport::calculate(
        count,
        selected,
        state.scroll,
        body.height as usize,
        state.sticky_scroll,
        state.follow_selection && selected != usize::MAX,
        parent,
    );
    *state.sticky_headers = viewport.pinned.clone();
    let focused = state.focused;
    let items: Vec<ListItem<'_>> = viewport
        .indices()
        .map(|index| {
            let scm = &rows[index];
            let is_sel = index == selected;
            let pinned = viewport.pinned.contains(&index);
            match scm {
                ScmRow::Section { title, count, .. } => {
                    section_item(theme, title, *count, is_sel, focused, pinned)
                }
                ScmRow::Folder {
                    name,
                    depth,
                    expanded,
                    file_count,
                    ..
                } => folder_item(
                    theme,
                    name,
                    scm_change_visual_depth(*depth, body.width),
                    *expanded,
                    *file_count,
                    is_sel,
                    focused,
                    body.width,
                    pinned,
                    true,
                ),
                ScmRow::Change {
                    column,
                    index: ei,
                    depth,
                } => {
                    let entry = match column {
                        StagingColumn::Unstaged => state.unstaged.get(*ei),
                        StagingColumn::Staged => state.staged.get(*ei),
                    };
                    match entry {
                        Some(e) => change_item(
                            theme,
                            e,
                            scm_change_visual_depth(*depth, body.width),
                            state.history.flat_files,
                            is_sel,
                            focused,
                            body.width,
                        ),
                        None => ListItem::new(Line::from("")),
                    }
                }
                ScmRow::HistorySection {
                    count,
                    expanded,
                    loading,
                } => history_section_item(
                    theme,
                    *count,
                    *expanded,
                    *loading,
                    state.history.flat_files,
                    state.history.upstream,
                    state.history.ahead,
                    state.history.behind,
                    state.history.counts_truncated,
                    body.width as usize,
                    is_sel,
                    focused,
                    pinned,
                ),
                ScmRow::Commit { index } => {
                    let Some(commit) = state.history.commits.get(*index) else {
                        return ListItem::new(Line::from(""));
                    };
                    let glyphs = state.history.layout.row(*index);
                    let expanded = state.history.expanded_commits.contains(&commit.id);
                    let pending = expanded && !state.history.files.contains_key(&commit.id);
                    commit_item(
                        theme,
                        commit,
                        glyphs,
                        pending,
                        commit_push_badge(commit, state.history),
                        state.history.upstream,
                        state.history.current_branch,
                        is_sel,
                        focused,
                        body.width,
                        pinned,
                    )
                }
                ScmRow::CommitFolder {
                    commit,
                    name,
                    depth,
                    expanded,
                    file_count,
                    ..
                } => {
                    let visual_depth = history_child_visual_depth(
                        *depth,
                        state.history.layout.row(*commit),
                        body.width,
                    );
                    folder_item(
                        theme,
                        name,
                        visual_depth,
                        *expanded,
                        *file_count,
                        is_sel,
                        focused,
                        body.width,
                        pinned,
                        false,
                    )
                }
                ScmRow::CommitFile {
                    commit,
                    index: fi,
                    depth,
                } => {
                    let change = state
                        .history
                        .commits
                        .get(*commit)
                        .and_then(|c| state.history.files.get(&c.id))
                        .and_then(|changes| changes.get(*fi));
                    match change {
                        Some(change) => {
                            let visual_depth = history_child_visual_depth(
                                *depth,
                                state.history.layout.row(*commit),
                                body.width,
                            );
                            commit_file_item(
                                theme,
                                change,
                                visual_depth,
                                state.history.flat_files,
                                is_sel,
                                focused,
                                body.width,
                            )
                        }
                        None => ListItem::new(Line::from("")),
                    }
                }
            }
        })
        .collect();

    let list = List::new(items).style(Style::default().bg(rgb(theme.panel_bg)));
    frame.render_widget(list, body);
    sticky::paint(frame, body, theme, &viewport.pinned, selected);

    StagingLayout {
        area,
        inner: body,
        collapsed: false,
        unstaged: Rect::default(),
        unstaged_inner: Rect::default(),
        staged: Rect::default(),
        staged_inner: Rect::default(),
    }
}

/// Alias — historical name; draws the sidebar SCM list.
pub fn draw_staging(
    frame: &mut Frame<'_>,
    area: Rect,
    theme: &Theme,
    state: &mut StagingState<'_>,
) -> StagingLayout {
    draw_scm_sidebar(frame, area, theme, state)
}

/// HISTORY header: chevron, count, and a loading hint.
#[allow(clippy::too_many_arguments)]
fn history_section_item(
    theme: &Theme,
    count: usize,
    expanded: bool,
    loading: bool,
    flat_files: bool,
    upstream: &UpstreamStatus,
    ahead: usize,
    behind: usize,
    counts_truncated: bool,
    width: usize,
    selected: bool,
    focused: bool,
    pinned: bool,
) -> ListItem<'static> {
    let bg = sticky_bg(theme, selected, focused, pinned);
    let title_fg = if selected && focused {
        theme.selection_fg
    } else if selected {
        theme.fg
    } else {
        theme.muted
    };
    let icon_fg = if selected && focused {
        theme.selection_fg
    } else if selected {
        theme.accent
    } else {
        theme.muted
    };
    let pad = Style::default().bg(rgb(bg));
    let chevron = if expanded {
        Icons::chevron_expanded()
    } else {
        Icons::chevron_collapsed()
    };
    let mut spans = vec![
        Span::styled(" ", pad),
        Span::styled(
            format!("{chevron} "),
            Style::default().fg(rgb(icon_fg)).bg(rgb(bg)),
        ),
        Span::styled(
            "HISTORY",
            Style::default()
                .fg(rgb(title_fg))
                .bg(rgb(bg))
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!(" ({count})"),
            Style::default().fg(rgb(theme.muted)).bg(rgb(bg)),
        ),
    ];
    if flat_files {
        spans.push(Span::styled(
            " Flat",
            Style::default().fg(rgb(theme.accent)).bg(rgb(bg)),
        ));
    }
    if loading {
        spans.push(Span::styled(
            " loading…",
            Style::default().fg(rgb(theme.muted)).bg(rgb(bg)),
        ));
    } else {
        let (status, fg) = match upstream {
            UpstreamStatus::Tracking(_) => (
                format!(
                    " ↑{ahead}{} ↓{behind}{}",
                    if counts_truncated && ahead >= 20_000 {
                        "+"
                    } else {
                        ""
                    },
                    if counts_truncated && behind >= 20_000 {
                        "+"
                    } else {
                        ""
                    }
                ),
                theme.accent,
            ),
            UpstreamStatus::NotConfigured => (" · no upstream".into(), theme.muted),
            UpstreamStatus::Unavailable => (" · upstream?".into(), theme.warning),
            UpstreamStatus::Detached => (String::new(), theme.muted),
        };
        let used: usize = spans
            .iter()
            .map(|span| unicode_width::UnicodeWidthStr::width(span.content.as_ref()))
            .sum();
        let status = if used + status.width() + 1 > width {
            match upstream {
                UpstreamStatus::NotConfigured => " · local".to_owned(),
                UpstreamStatus::Unavailable => " · ?".to_owned(),
                _ => status,
            }
        } else {
            status
        };
        if used + status.width() < width {
            spans.push(Span::styled(
                status,
                Style::default().fg(rgb(fg)).bg(rgb(bg)),
            ));
        }
    }
    spans.push(Span::styled(" ", pad));
    ListItem::new(Line::from(spans)).style(Style::default().bg(rgb(bg)))
}

/// Number of Git graph lanes actually drawn beside a commit. History children
/// must use the same visible width, not the full (possibly clipped) graph.
fn visible_commit_lanes(glyphs: &[GraphCell], row_width: u16) -> usize {
    let max_lanes = (row_width as usize).saturating_sub(22).max(LANE_WIDTH) / LANE_WIDTH;
    (glyphs.len() / LANE_WIDTH).min(max_lanes.max(1))
}

/// Commit subtrees are visually nested under the commit's hash, after the
/// graph gutter. Keep the semantic depth unchanged for navigation and sticky
/// ancestor lookup; this offset is for rendering only.
fn history_child_visual_depth(depth: u16, glyphs: &[GraphCell], row_width: u16) -> u16 {
    let extra = visible_commit_lanes(glyphs, row_width).saturating_sub(1);
    depth.saturating_add(extra.min(u16::MAX as usize) as u16)
}

/// Commit markers express differences relative to the checked-out branch's
/// upstream. A shared/"pushed" commit gets no check mark: refs convey its tips.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CommitPushBadge {
    Outgoing,
    Incoming,
}

fn commit_push_badge(commit: &GraphCommit, history: &HistoryView<'_>) -> Option<CommitPushBadge> {
    if history.unpushed.contains(&commit.id) {
        Some(CommitPushBadge::Outgoing)
    } else if history.incoming.contains(&commit.id) {
        Some(CommitPushBadge::Incoming)
    } else {
        None
    }
}

/// One commit row: lane glyphs, short hash, push indicator, ref badge, subject.
#[allow(clippy::too_many_arguments)]
fn commit_item(
    theme: &Theme,
    commit: &GraphCommit,
    glyphs: &[GraphCell],
    pending: bool,
    push: Option<CommitPushBadge>,
    upstream: &UpstreamStatus,
    current_branch: &str,
    selected: bool,
    focused: bool,
    row_width: u16,
    pinned: bool,
) -> ListItem<'static> {
    let bg = sticky_bg(theme, selected, focused, pinned);
    let pad = Style::default().bg(rgb(bg));
    let width = row_width as usize;
    let shown = visible_commit_lanes(glyphs, row_width);
    let mut spans = vec![Span::styled(" ", pad)];
    for cell in glyphs.iter().take(shown * LANE_WIDTH) {
        spans.push(Span::styled(
            cell.ch.to_string(),
            Style::default()
                .fg(rgb(lane_color(theme, cell.color)))
                .bg(rgb(bg)),
        ));
    }

    let hash_fg = if selected && focused {
        theme.selection_fg
    } else {
        theme.muted
    };
    spans.push(Span::styled(
        format!("{} ", commit.short),
        Style::default().fg(rgb(hash_fg)).bg(rgb(bg)),
    ));

    let mut used = 1 + shown * LANE_WIDTH + commit.short.width() + 1;
    if let Some(push) = push {
        // Preserve the commit subject in a narrow TUI; still show a single
        // status glyph when the complete label would crowd it out.
        let (long, short, fg) = match push {
            CommitPushBadge::Outgoing => ("↑ outgoing ", "↑ ", theme.warning),
            CommitPushBadge::Incoming => ("↓ incoming ", "↓ ", theme.accent),
        };
        let label = if width >= 50 && used + long.width() + 8 <= width {
            long
        } else {
            short
        };
        if used + label.width() + 4 <= width {
            spans.push(Span::styled(
                label,
                Style::default()
                    .fg(rgb(fg))
                    .bg(rgb(bg))
                    .add_modifier(Modifier::BOLD),
            ));
            used += label.width();
        }
    }
    // The current branch and its upstream tell the push/pull story.
    // A *different* local branch pointing to the upstream commit must not
    // hide origin/main or be mistakenly drawn as synchronized with main.
    let upstream_tip = match upstream {
        UpstreamStatus::Tracking(name) => commit.refs.iter().find(|reference| {
            reference.kind == forge_model::GraphRefKind::RemoteBranch && &reference.name == name
        }),
        _ => None,
    };
    let local_tip = commit.refs.iter().find(|reference| {
        reference.kind == forge_model::GraphRefKind::LocalBranch && reference.name == current_branch
    });
    let primary = local_tip.or(upstream_tip).or_else(|| {
        commit
            .refs
            .iter()
            .min_by_key(|reference| match reference.kind {
                forge_model::GraphRefKind::LocalBranch => 0,
                forge_model::GraphRefKind::Head => 1,
                forge_model::GraphRefKind::Tag => 2,
                forge_model::GraphRefKind::RemoteBranch => 3,
            })
    });
    let mut references = Vec::new();
    if let Some(reference) = primary {
        references.push(reference);
    }
    if let Some(reference) = upstream_tip {
        if !references
            .iter()
            .any(|old| old.name == reference.name && old.kind == reference.kind)
        {
            references.push(reference);
        }
    }
    // Show two branch tips when terminal width permits. In narrow terminals
    // a shared local/upstream tip gets a compact linked-reference glyph.
    let local_and_remote_here = local_tip.is_some() && upstream_tip.is_some();
    for (idx, reference) in references.iter().enumerate() {
        let label = if idx == 0 && local_and_remote_here && width < 60 {
            format!(" {}↔ ", reference.name)
        } else {
            format!(" {} ", reference.name)
        };
        if width >= 26 && used + label.width() + 4 < width {
            let (fg, badge_bg) = match reference.kind {
                forge_model::GraphRefKind::Head => (theme.badge_fg, theme.warning),
                forge_model::GraphRefKind::LocalBranch => (theme.branch_fg, theme.branch_bg),
                forge_model::GraphRefKind::RemoteBranch => (theme.fg, theme.pill_bg),
                forge_model::GraphRefKind::Tag => (theme.badge_fg, theme.git_conflicted),
            };
            spans.push(Span::styled(
                label.clone(),
                Style::default()
                    .fg(rgb(fg))
                    .bg(rgb(badge_bg))
                    .add_modifier(Modifier::BOLD),
            ));
            used += label.width();
        }
    }

    let hint = if pending { " loading…" } else { "" };
    let max_subject = width
        .saturating_sub(used)
        .saturating_sub(hint.width())
        .saturating_sub(1)
        .max(4);
    let subject = truncate_end(&commit.subject, max_subject);
    let subject_fg = if selected && focused {
        theme.selection_fg
    } else {
        theme.fg
    };
    let mut subject_style = Style::default().fg(rgb(subject_fg)).bg(rgb(bg));
    if selected
        || commit
            .refs
            .iter()
            .any(|r| matches!(r.kind, forge_model::GraphRefKind::Head))
    {
        subject_style = subject_style.add_modifier(Modifier::BOLD);
    }
    spans.push(Span::styled(subject.clone(), subject_style));
    used += subject.width();
    if !hint.is_empty() {
        spans.push(Span::styled(
            hint,
            Style::default().fg(rgb(theme.muted)).bg(rgb(bg)),
        ));
        used += hint.width();
    }
    spans.push(Span::styled(" ".repeat(width.saturating_sub(used)), pad));
    ListItem::new(Line::from(spans)).style(Style::default().bg(rgb(bg)))
}

/// One file changed by a commit (read-only history tree).
fn commit_file_item(
    theme: &Theme,
    change: &CommitChange,
    depth: u16,
    flat: bool,
    selected: bool,
    focused: bool,
    row_width: u16,
) -> ListItem<'static> {
    let color = change_color(theme, change.kind);
    let bg = row_bg(theme, selected, focused);
    let mut name_style = Style::default().fg(rgb(theme.fg)).bg(rgb(bg));
    if selected && focused {
        name_style = name_style
            .fg(rgb(theme.selection_fg))
            .add_modifier(Modifier::BOLD);
    }
    let gutter_fg = if selected && focused {
        theme.selection_fg
    } else {
        color
    };
    let icon_fg = if selected && focused {
        theme.selection_fg
    } else {
        theme.muted
    };
    let basename = change
        .path
        .rsplit('/')
        .next()
        .unwrap_or(change.path.as_str());
    let icon_tok = Icons::padded(Icons::file_for_name(basename));
    let indent = "  ".repeat(depth as usize);
    let chevron_pad = "  ";
    let left_inset = " ";
    let gutter_tok = format!("{} ", change.kind.badge());
    let prefix_cols = left_inset.width()
        + indent.width()
        + chevron_pad.width()
        + gutter_tok.width()
        + icon_tok.width();
    let max_name = (row_width as usize)
        .saturating_sub(prefix_cols)
        .saturating_sub(1)
        .max(4);
    let label = truncate_end(basename, max_name);
    // Prioritize basename and use remaining columns for the parent path.
    // Preserve the tail of the path, which is usually the useful distinction.
    let parent = change
        .path
        .rsplit_once('/')
        .map(|(dir, _)| dir)
        .unwrap_or("");
    let remaining = max_name.saturating_sub(label.width() + 2);
    let hint = if flat && !parent.is_empty() && remaining >= 2 {
        format!("  {}", truncate_left(parent, remaining))
    } else {
        String::new()
    };
    let used = prefix_cols + label.width() + hint.width();
    let pad_style = Style::default().bg(rgb(bg));
    let mut gutter_style = Style::default().fg(rgb(gutter_fg)).bg(rgb(bg));
    if !(selected && focused) {
        gutter_style = gutter_style.add_modifier(Modifier::BOLD);
    }
    ListItem::new(Line::from(vec![
        Span::styled(left_inset.to_string(), pad_style),
        Span::styled(indent, pad_style),
        Span::styled(chevron_pad.to_string(), pad_style),
        Span::styled(gutter_tok, gutter_style),
        Span::styled(icon_tok, Style::default().fg(rgb(icon_fg)).bg(rgb(bg))),
        Span::styled(label, name_style),
        Span::styled(
            hint,
            Style::default()
                .fg(rgb(if selected && focused {
                    theme.selection_fg
                } else {
                    theme.muted
                }))
                .bg(rgb(bg)),
        ),
        Span::styled(
            " ".repeat((row_width as usize).saturating_sub(used).max(1)),
            pad_style,
        ),
    ]))
    .style(Style::default().bg(rgb(bg)))
}

fn row_bg(theme: &Theme, selected: bool, focused: bool) -> forge_theme::Rgb {
    if selected {
        if focused {
            theme.selection_bg
        } else {
            theme.pill_bg
        }
    } else {
        theme.panel_bg
    }
}

// A subdued pinned background makes sticky ancestry legible without
// conflating it with the actual selected row or the diff status colors.
fn sticky_bg(theme: &Theme, selected: bool, focused: bool, pinned: bool) -> forge_theme::Rgb {
    if pinned && !selected {
        theme.pill_bg
    } else {
        row_bg(theme, selected, focused)
    }
}

fn section_item(
    theme: &Theme,
    title: &str,
    count: usize,
    selected: bool,
    focused: bool,
    pinned: bool,
) -> ListItem<'static> {
    let bg = sticky_bg(theme, selected, focused, pinned);
    let title_fg = if selected && focused {
        theme.selection_fg
    } else if selected {
        theme.fg
    } else {
        theme.muted
    };
    let count_fg = if selected && focused {
        theme.selection_fg
    } else {
        theme.muted
    };
    let icon_fg = if selected && focused {
        theme.selection_fg
    } else if selected {
        theme.accent
    } else {
        theme.muted
    };
    let pad = Style::default().bg(rgb(bg));
    let title_style = Style::default()
        .fg(rgb(title_fg))
        .bg(rgb(bg))
        .add_modifier(Modifier::BOLD);
    let icon_tok = Icons::padded(Icons::branch());
    let icon_style = Style::default().fg(rgb(icon_fg)).bg(rgb(bg));
    ListItem::new(Line::from(vec![
        Span::styled(" ", pad),
        Span::styled(icon_tok, icon_style),
        Span::styled(title.to_ascii_uppercase(), title_style),
        Span::styled(
            format!(" ({count})"),
            Style::default().fg(rgb(count_fg)).bg(rgb(bg)),
        ),
        Span::styled(" ", pad),
    ]))
    .style(Style::default().bg(rgb(bg)))
}

#[allow(clippy::too_many_arguments)]
/// Keep the change-tree indentation proportional to the available sidebar
/// width. Semantic depth remains intact in ScmRow for navigation and staging.
fn scm_change_visual_depth(depth: u16, row_width: u16) -> u16 {
    depth.min((row_width.saturating_sub(16) / 4).min(6))
}

/// Compact Git paths prioritize the deepest meaningful components.
fn fit_scm_folder_label(name: &str, max: usize) -> String {
    if name.width() <= max || !name.contains(" / ") {
        return fit_compact_label(name, max);
    }
    let mut parts = name.rsplit(" / ");
    let mut tail = parts.next().unwrap_or("").to_string();
    let prefix = "… / ";
    if prefix.width() + tail.width() > max {
        return truncate_left(&tail, max);
    }
    for part in parts {
        if prefix.width() + part.width() + 3 + tail.width() > max {
            break;
        }
        tail = format!("{part} / {tail}");
    }
    format!("{prefix}{tail}")
}

// Ten independent rendering inputs mirror the adjacent row renderers.
#[allow(clippy::too_many_arguments)]
fn folder_item(
    theme: &Theme,
    name: &str,
    depth: u16,
    expanded: bool,
    file_count: usize,
    selected: bool,
    focused: bool,
    row_width: u16,
    pinned: bool,
    prefer_tail: bool,
) -> ListItem<'static> {
    let bg = sticky_bg(theme, selected, focused, pinned);
    let indent = "  ".repeat(depth as usize);
    let chevron = if expanded {
        Icons::chevron_expanded()
    } else {
        Icons::chevron_collapsed()
    };
    let icon = Icons::folder(expanded);
    let icon_tok = Icons::padded(icon);
    let chevron_tok = format!("{chevron} ");

    let name_fg = if selected && focused {
        theme.selection_fg
    } else if selected {
        theme.accent
    } else {
        // Muted folder names — hierarchy without shouting.
        theme.muted
    };
    let icon_fg = if selected && focused {
        theme.selection_fg
    } else if selected {
        theme.accent
    } else {
        theme.muted
    };
    let count_fg = if selected && focused {
        theme.selection_fg
    } else {
        theme.muted
    };

    let mut name_style = Style::default().fg(rgb(name_fg)).bg(rgb(bg));
    if selected || matches!(icon_mode(), IconMode::Ascii) {
        name_style = name_style.add_modifier(Modifier::BOLD);
    }
    let icon_style = Style::default().fg(rgb(icon_fg)).bg(rgb(bg));
    let pad_style = Style::default().bg(rgb(bg));
    let count_style = Style::default().fg(rgb(count_fg)).bg(rgb(bg));

    let label = if matches!(icon_mode(), IconMode::Ascii) {
        format!("{name}/")
    } else {
        name.to_string()
    };
    let count_tok = format!(" ({file_count})");
    let left_inset = " ";
    let prefix_width = left_inset.width() + indent.width() + chevron_tok.width() + icon_tok.width();
    let max_label = (row_width as usize).saturating_sub(prefix_width + count_tok.width() + 1);
    let label = if prefer_tail {
        fit_scm_folder_label(&label, max_label)
    } else {
        fit_compact_label(&label, max_label)
    };
    let used = prefix_width + label.width() + count_tok.width();
    let pad_len = (row_width as usize).saturating_sub(used);

    ListItem::new(Line::from(vec![
        Span::styled(left_inset.to_string(), pad_style),
        Span::styled(indent, pad_style),
        Span::styled(chevron_tok, icon_style),
        Span::styled(icon_tok, icon_style),
        Span::styled(label, name_style),
        Span::styled(count_tok, count_style),
        Span::styled(" ".repeat(pad_len.max(1)), pad_style),
    ]))
    .style(Style::default().bg(rgb(bg)))
}

fn change_item(
    theme: &Theme,
    entry: &ChangeEntry,
    depth: u16,
    flat: bool,
    selected: bool,
    focused: bool,
    row_width: u16,
) -> ListItem<'static> {
    let color = match entry.status {
        GitStatus::Modified | GitStatus::Renamed => theme.git_modified,
        GitStatus::Added => theme.git_added,
        GitStatus::Deleted => theme.git_deleted,
        GitStatus::Untracked => theme.git_untracked,
        GitStatus::Conflicted => theme.git_conflicted,
        GitStatus::Ignored => theme.git_ignored,
        GitStatus::Clean => theme.fg,
    };
    let bg = row_bg(theme, selected, focused);
    let gutter = entry.status.gutter();
    let mut name_style = Style::default().fg(rgb(theme.fg)).bg(rgb(bg));
    if selected && focused {
        name_style = name_style
            .fg(rgb(theme.selection_fg))
            .add_modifier(Modifier::BOLD);
    } else if selected {
        name_style = name_style.fg(rgb(theme.fg));
    }
    // Stronger but calm status letters when unselected.
    let gutter_fg = if selected && focused {
        theme.selection_fg
    } else {
        color
    };
    let icon_fg = if selected && focused {
        theme.selection_fg
    } else {
        theme.muted
    };
    let basename = entry.path.rsplit('/').next().unwrap_or(entry.path.as_str());
    let icon = Icons::file_for_name(basename);
    let icon_tok = Icons::padded(icon);
    let indent = "  ".repeat(depth as usize);
    // Align with folder rows: spacer where chevron would be.
    let chevron_pad = "  ";
    let left_inset = " ";
    let gutter_tok = format!("{gutter} ");
    let prefix_cols = left_inset.width()
        + indent.width()
        + chevron_pad.width()
        + gutter_tok.width()
        + icon_tok.width();
    let max_name = (row_width as usize)
        .saturating_sub(prefix_cols)
        .saturating_sub(1)
        .max(4);
    let label = truncate_end(basename, max_name);
    let parent = entry
        .path
        .rsplit_once('/')
        .map(|(dir, _)| dir)
        .unwrap_or("");
    let remaining = max_name.saturating_sub(label.width() + 2);
    let hint = if flat && !parent.is_empty() && remaining >= 2 {
        format!("  {}", truncate_left(parent, remaining))
    } else {
        String::new()
    };
    let used = prefix_cols + label.width() + hint.width();
    let pad_len = (row_width as usize).saturating_sub(used);
    let pad_style = Style::default().bg(rgb(bg));
    let mut gutter_style = Style::default().fg(rgb(gutter_fg)).bg(rgb(bg));
    if !(selected && focused) {
        gutter_style = gutter_style.add_modifier(Modifier::BOLD);
    }
    let mut spans = vec![
        Span::styled(left_inset.to_string(), pad_style),
        Span::styled(indent, pad_style),
        Span::styled(chevron_pad.to_string(), pad_style),
        Span::styled(gutter_tok, gutter_style),
        Span::styled(icon_tok, Style::default().fg(rgb(icon_fg)).bg(rgb(bg))),
        Span::styled(label, name_style),
        Span::styled(
            hint,
            Style::default()
                .fg(rgb(if selected && focused {
                    theme.selection_fg
                } else {
                    theme.muted
                }))
                .bg(rgb(bg)),
        ),
    ];
    spans.push(Span::styled(" ".repeat(pad_len.max(1)), pad_style));
    ListItem::new(Line::from(spans)).style(Style::default().bg(rgb(bg)))
}

/// Truncate from the end with an ellipsis when too wide.
fn truncate_end(name: &str, max: usize) -> String {
    if name.width() <= max {
        return name.to_string();
    }
    if max == 0 {
        return String::new();
    }
    let mut remaining = max - 1;
    let mut label = String::new();
    for ch in name.chars() {
        let cells = ch.width().unwrap_or(0);
        if cells > remaining {
            break;
        }
        remaining -= cells;
        label.push(ch);
    }
    label.push('…');
    label
}

/// Prefer keeping the filename: `…/crates/foo.rs` when the path is too wide.
fn truncate_left(path: &str, max: usize) -> String {
    if path.width() <= max {
        return path.to_string();
    }
    if max == 0 {
        return String::new();
    }
    let mut remaining = max - 1;
    let mut start = path.len();
    for (index, ch) in path.char_indices().rev() {
        let cells = ch.width().unwrap_or(0);
        if cells > remaining {
            break;
        }
        remaining -= cells;
        start = index;
    }
    format!("…{}", &path[start..])
}

/// Map a click in the SCM list body to a flat row index.
pub fn staging_index_at(
    inner: Rect,
    scroll: usize,
    len: usize,
    column: u16,
    row: u16,
) -> Option<usize> {
    scm_index_at(inner, scroll, len, column, row)
}

/// Map a click in the SCM list body to a flat row index.
pub fn scm_index_at(
    inner: Rect,
    scroll: usize,
    len: usize,
    column: u16,
    row: u16,
) -> Option<usize> {
    if !inner.contains(Position { x: column, y: row }) {
        return None;
    }
    let offset = (row - inner.y) as usize;
    let index = scroll + offset;
    if index < len {
        Some(index)
    } else {
        None
    }
}

/// Legacy collapsed strip (unused — bottom strip removed). Kept for API.
pub fn draw_git_strip(
    frame: &mut Frame<'_>,
    area: Rect,
    theme: &Theme,
    unstaged: usize,
    staged: usize,
    in_repo: bool,
) -> StagingLayout {
    use crate::style::{chrome, chrome_hotkey, pill_spans};

    let dirty = unstaged + staged;
    let mut spans = vec![
        Span::styled(" ", chrome(theme)),
        Span::styled(
            " Source Control ",
            Style::default()
                .fg(rgb(theme.chrome_fg))
                .bg(rgb(theme.chrome_bg)),
        ),
    ];
    if !in_repo {
        spans.push(Span::styled(
            " - not a repository ",
            Style::default()
                .fg(rgb(theme.muted))
                .bg(rgb(theme.chrome_bg)),
        ));
    } else if dirty > 0 {
        spans.push(Span::styled(" ", chrome(theme)));
        spans.extend(pill_spans(
            &format!("U{unstaged}"),
            theme.badge_fg,
            theme.badge_bg,
        ));
        spans.push(Span::styled(" ", chrome(theme)));
        spans.extend(pill_spans(
            &format!("S{staged}"),
            theme.branch_fg,
            theme.branch_bg,
        ));
    } else {
        spans.push(Span::styled(
            " - clean ",
            Style::default()
                .fg(rgb(theme.git_added))
                .bg(rgb(theme.chrome_bg)),
        ));
    }
    spans.push(Span::styled("   ", chrome(theme)));
    spans.push(Span::styled("g", chrome_hotkey(theme)));
    spans.push(Span::styled(" SCM", chrome(theme)));
    frame.render_widget(Paragraph::new(Line::from(spans)).style(chrome(theme)), area);
    StagingLayout {
        area,
        collapsed: true,
        ..StagingLayout::default()
    }
}

/// Centered commit-message modal.
pub fn draw_commit_modal(frame: &mut Frame<'_>, theme: &Theme, input: &str) {
    let area = frame.area();
    // Keep the modal within the actual terminal width, even below 24 cells.
    let width = area.width.min(64);
    let height = 5u16.min(area.height);
    let x = area.x + (area.width.saturating_sub(width)) / 2;
    let y = area.y + (area.height.saturating_sub(height)) / 2;
    let rect = Rect {
        x,
        y,
        width,
        height,
    };

    frame.render_widget(Clear, rect);

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(
            Style::default()
                .fg(rgb(theme.border))
                .bg(rgb(theme.menu_bg)),
        )
        .style(
            Style::default()
                .bg(rgb(theme.menu_bg))
                .fg(rgb(theme.menu_fg)),
        )
        .title(Span::styled(
            " Commit ",
            Style::default()
                .fg(rgb(theme.selection_fg))
                .bg(rgb(theme.selection_bg))
                .add_modifier(Modifier::BOLD),
        ))
        .title_alignment(ratatui::layout::Alignment::Center);
    let inner = block.inner(rect);
    frame.render_widget(block, rect);

    let rows = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .split(inner);
    let prompt = Paragraph::new(Span::styled(
        " message | Enter confirm | Esc cancel",
        Style::default().fg(rgb(theme.muted)).bg(rgb(theme.menu_bg)),
    ));
    frame.render_widget(prompt, rows[0]);

    let caret = format!(" {input}|");
    let input_line = Paragraph::new(Span::styled(
        caret,
        Style::default()
            .fg(rgb(theme.fg))
            .bg(rgb(theme.panel_bg))
            .add_modifier(Modifier::BOLD),
    ))
    .style(Style::default().bg(rgb(theme.panel_bg)));
    frame.render_widget(input_line, rows[1]);
}

#[cfg(test)]
mod tests {
    #[test]
    fn commit_modal_handles_terminal_narrower_than_minimum_dialog_width() {
        use ratatui::{backend::TestBackend, Terminal};
        for (width, height) in [(10, 3), (20, 8), (5, 2)] {
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            let theme = forge_theme::Theme::modern_ide();
            terminal
                .draw(|frame| super::draw_commit_modal(frame, &theme, "tiny"))
                .unwrap();
        }
    }

    use super::*;
    use forge_model::{ChangeEntry, DiffSide, GitStatus};
    use std::collections::HashSet;

    #[test]
    fn history_commit_children_align_after_graph_lanes_in_normal_and_compact_trees() {
        use crate::graph::GraphRow;
        use forge_model::CommitChangeKind;
        use ratatui::backend::TestBackend;
        use ratatui::Terminal;

        let oid = "e07f816000000000000000000000000000000000";
        let glyphs = vec![
            GraphCell {
                ch: '│', color: 0
            };
            5 * LANE_WIDTH
        ];
        let mut history = History {
            open: true,
            commits: vec![commit(oid, "fix", &[])],
            layout: GraphLayout {
                rows: vec![GraphRow {
                    cells: glyphs.clone(),
                }],
                lane_count: 5,
            },
            ..History::default()
        };
        history.expanded_commits.insert(oid.into());
        history
            .expanded_dirs
            .insert(crate::graph::dir_key(oid, "agent"));
        history
            .expanded_dirs
            .insert(crate::graph::dir_key(oid, "agent/tests"));
        history.files.insert(
            oid.into(),
            vec![CommitChange {
                path: "agent/tests/sample.rs".into(),
                old_path: None,
                kind: CommitChangeKind::Modified,
            }],
        );

        fn column(cells: &[String], text: &str) -> usize {
            cells
                .windows(text.chars().count())
                .position(|cells| cells.iter().map(String::as_str).collect::<String>() == text)
                .unwrap_or_else(|| panic!("missing {text:?} in rendered row"))
        }

        let empty = HashSet::new();
        for width in [24_u16, 32, 52] {
            let hash_col = 1 + visible_commit_lanes(&glyphs, width) * LANE_WIDTH;
            assert_eq!(
                history_child_visual_depth(1, &glyphs, width),
                1 + visible_commit_lanes(&glyphs, width).saturating_sub(1) as u16
            );
            for compact in [false, true] {
                let view = history.view();
                let mut scroll = 0;
                let mut pinned = Vec::new();
                let mut state = StagingState {
                    unstaged: &[],
                    staged: &[],
                    expanded_unstaged: &empty,
                    expanded_staged: &empty,
                    history: &view,
                    selected: 3,
                    scroll: &mut scroll,
                    focused: true,
                    sticky_scroll: false,
                    compact_folders: compact,
                    follow_selection: false,
                    sticky_headers: &mut pinned,
                };
                let mut terminal = Terminal::new(TestBackend::new(width, 12)).unwrap();
                terminal
                    .draw(|frame| {
                        draw_scm_sidebar(frame, frame.area(), &Theme::modern_ide(), &mut state);
                    })
                    .unwrap();
                let buffer = terminal.backend().buffer();
                let row = |y: u16| {
                    (0..width)
                        .map(|x| buffer[(x, y)].symbol().to_owned())
                        .collect::<Vec<_>>()
                };
                let commit_col = column(&row(3), "e07f816");
                assert_eq!(commit_col, hash_col, "commit graph/label layout");
                let root_col = column(&row(4), "agent");
                assert!(
                    root_col > commit_col,
                    "commit subtree must be visually nested below hash (width={width}, compact={compact})"
                );
                if !compact {
                    let nested_col = column(&row(5), "tests");
                    let file_col = column(&row(6), "sample.rs");
                    assert!(nested_col > root_col && file_col > nested_col);
                } else {
                    let file_col = column(&row(5), "sample.rs");
                    assert!(file_col > root_col);
                }
                // Visual padding must never change the tree's semantic depth.
                let semantic_rows = if compact {
                    compact_scm_rows(&build_scm_rows(&[], &[], &empty, &empty, &history.view()))
                } else {
                    build_scm_rows(&[], &[], &empty, &empty, &history.view())
                };
                assert_eq!(find_scm_parent_row(&semantic_rows, 4), Some(3));
            }
        }
    }

    #[test]
    fn sticky_history_titles_stop_at_commit_boundary() {
        let rows = vec![
            ScmRow::HistorySection {
                count: 2,
                expanded: true,
                loading: false,
            },
            ScmRow::Commit { index: 0 },
            ScmRow::CommitFolder {
                commit: 0,
                path: "manager".into(),
                name: "manager".into(),
                depth: 1,
                expanded: true,
                file_count: 1,
            },
            ScmRow::CommitFolder {
                commit: 0,
                path: "manager/server".into(),
                name: "server".into(),
                depth: 2,
                expanded: true,
                file_count: 1,
            },
            ScmRow::CommitFile {
                commit: 0,
                index: 0,
                depth: 3,
            },
            ScmRow::Commit { index: 1 },
            ScmRow::CommitFile {
                commit: 1,
                index: 0,
                depth: 1,
            },
        ];
        let first = sticky::headers(4, 20, |i| find_scm_parent_row(&rows, i));
        assert_eq!(first, vec![0, 1, 2, 3]);
        let second = sticky::headers(6, 20, |i| find_scm_parent_row(&rows, i));
        assert_eq!(second, vec![0, 5]);
        assert_eq!(
            sticky::index_at(Rect::new(2, 3, 30, 10), 4, &first, rows.len(), 5, 4),
            Some(1)
        );
    }

    #[test]
    fn indexed_projection_matches_scan_for_all_rows_and_panes() {
        let changes = [
            "src/a.rs",
            "src/b.rs",
            "src/nested/c.rs",
            "root.rs",
            "other/d.rs",
        ]
        .map(|path| entry(path, DiffSide::Unstaged));
        let staged = ["src/z.rs", "staged.rs"].map(|path| entry(path, DiffSide::Staged));
        let expanded = HashSet::from(["src".into(), "src/nested".into(), "other".into()]);
        let history = History {
            open: true,
            commits: vec![commit("abc", "first", &[]), commit("def", "second", &[])],
            expanded_commits: HashSet::from(["abc".into(), "def".into()]),
            expanded_dirs: ["abc", "def"]
                .into_iter()
                .flat_map(|oid| {
                    ["src", "src/nested"]
                        .into_iter()
                        .map(move |dir| crate::graph::dir_key(oid, dir))
                })
                .collect(),
            files: ["abc", "def"]
                .into_iter()
                .map(|oid| {
                    (
                        oid.to_owned(),
                        [
                            "src/a.rs",
                            "src/nested/b.rs",
                            "src/nested/c.rs",
                            "README.md",
                        ]
                        .into_iter()
                        .map(|path| CommitChange {
                            path: path.into(),
                            old_path: None,
                            kind: forge_model::CommitChangeKind::Modified,
                        })
                        .collect(),
                    )
                })
                .collect(),
            ..Default::default()
        };
        for compact in [false, true] {
            let rows = build_scm_rows_with_compact(
                &changes,
                &staged,
                &expanded,
                &expanded,
                &history.view(),
                compact,
            );
            let projection = ScmProjection::new(rows.clone());
            assert_eq!(&*projection, rows.as_slice());
            let split = rows
                .iter()
                .position(|row| matches!(row, ScmRow::HistorySection { .. }))
                .unwrap();
            assert_eq!(projection.history_split(), split);
            for (base, end) in [
                (0, rows.len()),
                (0, split),
                (split, split + 1),
                (split + 1, rows.len()),
            ] {
                for i in 0..end - base {
                    assert_eq!(
                        projection.parent_in_slice(base, i),
                        find_scm_parent_row(&rows[base..end], i),
                        "{base} {i}"
                    );
                }
            }
        }
    }

    #[test]
    #[ignore = "manual release benchmark: sticky viewport navigation on wide Git trees"]
    fn benchmark_scm_projection() {
        use std::{hint::black_box, time::Instant};
        for n in [2_000usize, 10_000, 30_000] {
            let changes = (0..n)
                .map(|i| entry(&format!("src/file-{i:05}.rs"), DiffSide::Unstaged))
                .collect::<Vec<_>>();
            let expanded = HashSet::from(["src".into()]);
            let empty = HashSet::new();
            let history = History::default();
            let rows = build_scm_rows_with_compact(
                &changes,
                &[],
                &expanded,
                &empty,
                &history.view(),
                false,
            );
            let start = Instant::now();
            let projection = ScmProjection::new(rows.clone());
            let build = start.elapsed();
            let end = projection.history_split();
            let slice = &rows[..end];
            let anchors = (end - 100..end).collect::<Vec<_>>();
            let mut legacy = Vec::new();
            let mut indexed = Vec::new();
            for _ in 0..5 {
                let t = Instant::now();
                let a = anchors
                    .iter()
                    .map(|&i| {
                        let mut scroll = i;
                        let v = ListViewport::calculate(end, i, &mut scroll, 32, true, true, |j| {
                            find_scm_parent_row(slice, j)
                        });
                        let indices = v.indices().collect::<Vec<_>>();
                        (scroll, v.pinned, indices)
                    })
                    .collect::<Vec<_>>();
                legacy.push(t.elapsed());
                let t = Instant::now();
                let b = anchors
                    .iter()
                    .map(|&i| {
                        let mut scroll = i;
                        let v = ListViewport::calculate(end, i, &mut scroll, 32, true, true, |j| {
                            projection.parent_in_slice(0, j)
                        });
                        let indices = v.indices().collect::<Vec<_>>();
                        (scroll, v.pinned, indices)
                    })
                    .collect::<Vec<_>>();
                indexed.push(t.elapsed());
                assert_eq!(black_box(&a), black_box(&b));
            }
            legacy.sort();
            indexed.sort();
            println!(
                "rows={end} build_ms={:.3} legacy_ms={:.3} indexed_ms={:.3} speedup={:.2}x",
                build.as_secs_f64() * 1000.0,
                legacy[2].as_secs_f64() * 1000.0,
                indexed[2].as_secs_f64() * 1000.0,
                legacy[2].as_secs_f64() / indexed[2].as_secs_f64()
            );
        }
    }

    fn entry(path: &str, side: DiffSide) -> ChangeEntry {
        ChangeEntry {
            path: path.into(),
            status: GitStatus::Modified,
            side,
        }
    }

    /// Owns the borrowed pieces of [`HistoryView`] so tests can build one.
    #[derive(Default)]
    struct History {
        open: bool,
        flat_files: bool,
        commits: Vec<GraphCommit>,
        layout: GraphLayout,
        expanded_commits: HashSet<String>,
        expanded_dirs: HashSet<String>,
        files: HashMap<String, Vec<CommitChange>>,
        upstream: UpstreamStatus,
        unpushed: HashSet<String>,
        current_branch: String,
        incoming: HashSet<String>,
        ahead: usize,
        behind: usize,
        counts_truncated: bool,
    }

    impl History {
        fn view(&self) -> HistoryView<'_> {
            HistoryView {
                expanded: self.open,
                flat_files: self.flat_files,
                loading: false,
                commits: &self.commits,
                layout: &self.layout,
                expanded_commits: &self.expanded_commits,
                expanded_dirs: &self.expanded_dirs,
                files: &self.files,
                upstream: &self.upstream,
                current_branch: &self.current_branch,
                unpushed: &self.unpushed,
                incoming: &self.incoming,
                ahead: self.ahead,
                behind: self.behind,
                counts_truncated: self.counts_truncated,
            }
        }
    }

    fn commit(id: &str, subject: &str, parents: &[&str]) -> GraphCommit {
        GraphCommit {
            id: id.into(),
            short: id.chars().take(7).collect(),
            parents: parents.iter().map(|p| (*p).to_string()).collect(),
            refs: Vec::new(),
            author: "forge".into(),
            time: 0,
            subject: subject.into(),
        }
    }

    #[test]
    fn history_badges_are_directional_without_false_pushed_checks() {
        use ratatui::{buffer::Buffer, layout::Rect, widgets::Widget};
        let theme = Theme::modern_ide();
        let mut history = History::default();
        let mut local = commit("abcdef0123456789", "local feature", &["123456789abcdef0"]);
        local.refs.push(forge_model::GraphRef {
            name: "main".into(),
            kind: forge_model::GraphRefKind::LocalBranch,
        });
        let mut remote = commit("fedcba9876543210", "remote feature", &["123456789abcdef0"]);
        remote.refs.push(forge_model::GraphRef {
            name: "origin/main".into(),
            kind: forge_model::GraphRefKind::RemoteBranch,
        });
        let common = commit("123456789abcdef0", "common", &[]);
        history.commits = vec![local.clone(), remote.clone(), common.clone()];
        history.upstream = UpstreamStatus::Tracking("origin/main".into());
        history.unpushed.insert(local.id.clone());
        history.incoming.insert(remote.id.clone());
        history.ahead = 1;
        history.behind = 1;
        assert_eq!(
            commit_push_badge(&local, &history.view()),
            Some(CommitPushBadge::Outgoing)
        );
        assert_eq!(
            commit_push_badge(&remote, &history.view()),
            Some(CommitPushBadge::Incoming)
        );
        assert_eq!(commit_push_badge(&common, &history.view()), None);
        let render = |commit: &GraphCommit, badge: Option<CommitPushBadge>| {
            let item = commit_item(
                &theme,
                commit,
                &[],
                false,
                badge,
                &history.upstream,
                &history.current_branch,
                false,
                false,
                88,
                false,
            );
            let area = Rect::new(0, 0, 88, 1);
            let mut buf = Buffer::empty(area);
            List::new(vec![item]).render(area, &mut buf);
            buf.content()
                .iter()
                .map(|cell| cell.symbol())
                .collect::<String>()
        };
        assert!(render(&local, commit_push_badge(&local, &history.view())).contains("↑ outgoing"));
        assert!(render(&remote, commit_push_badge(&remote, &history.view())).contains("↓ incoming"));
        assert!(!render(&common, None).contains('✓'));
        history.unpushed.clear();
        history.incoming.clear();
        assert_eq!(commit_push_badge(&local, &history.view()), None);
        history.upstream = UpstreamStatus::NotConfigured;
        assert_eq!(commit_push_badge(&local, &history.view()), None);
        history.upstream = UpstreamStatus::Unavailable;
        assert_eq!(commit_push_badge(&local, &history.view()), None);
    }

    #[test]
    fn history_push_badge_keeps_subject_in_narrow_sidebar() {
        use ratatui::{buffer::Buffer, layout::Rect, widgets::Widget};
        let theme = Theme::modern_ide();
        let commit = commit("abcdef0123456789", "feature", &[]);
        let area = Rect::new(0, 0, 31, 1);
        let mut buffer = Buffer::empty(area);
        let item = commit_item(
            &theme,
            &commit,
            &[],
            false,
            Some(CommitPushBadge::Outgoing),
            &UpstreamStatus::Tracking("origin/main".into()),
            "main",
            false,
            false,
            area.width,
            false,
        );
        List::new(vec![item]).render(area, &mut buffer);
        let row = buffer
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect::<String>();
        assert!(row.contains('↑'), "{row}");
        assert!(row.contains("feature"), "{row}");
    }

    #[test]
    fn git_sticky_section_and_folder_have_continuous_full_width_background() {
        use crate::sticky;
        use forge_theme::Theme;
        use ratatui::{backend::TestBackend, Terminal};
        let theme = Theme::modern_ide();
        let changes = (0..30)
            .map(|i| entry(&format!("src/file_{i:02}.rs"), DiffSide::Unstaged))
            .collect::<Vec<_>>();
        let expanded = HashSet::from(["src".into()]);
        let empty = HashSet::new();
        let history = History::default();
        let history_view = history.view();
        let mut scroll = 9;
        let mut headers = Vec::new();
        let mut terminal = Terminal::new(TestBackend::new(38, 8)).unwrap();
        terminal
            .draw(|frame| {
                draw_scm_sidebar(
                    frame,
                    Rect::new(0, 0, 38, 8),
                    &theme,
                    &mut StagingState {
                        unstaged: &changes,
                        staged: &[],
                        expanded_unstaged: &expanded,
                        expanded_staged: &empty,
                        history: &history_view,
                        selected: 2,
                        scroll: &mut scroll,
                        focused: true,
                        sticky_scroll: true,
                        compact_folders: false,
                        follow_selection: false,
                        sticky_headers: &mut headers,
                    },
                );
            })
            .unwrap();
        assert_eq!(headers, vec![0, 1]);
        let buffer = terminal.backend().buffer();
        let pinned = sticky::background(&theme);
        let normal = crate::style::rgb(theme.panel_bg);
        for y in 0..2 {
            for x in 0..38 {
                assert_eq!(buffer[(x, y)].bg, pinned, "pinned Git cell ({x},{y})");
            }
            assert_eq!(buffer[(0, y)].symbol(), "▏");
        }
        assert_eq!(buffer[(37, 2)].bg, normal);

        // When disabled, even the same scrolled section has normal styling.
        let mut terminal = Terminal::new(TestBackend::new(38, 8)).unwrap();
        let mut off_scroll = 9;
        terminal
            .draw(|frame| {
                draw_scm_sidebar(
                    frame,
                    Rect::new(0, 0, 38, 8),
                    &theme,
                    &mut StagingState {
                        unstaged: &changes,
                        staged: &[],
                        expanded_unstaged: &expanded,
                        expanded_staged: &empty,
                        history: &history_view,
                        selected: 2,
                        scroll: &mut off_scroll,
                        focused: true,
                        sticky_scroll: false,
                        compact_folders: false,
                        follow_selection: false,
                        sticky_headers: &mut headers,
                    },
                );
            })
            .unwrap();
        assert!(headers.is_empty());
        assert_eq!(terminal.backend().buffer()[(37, 0)].bg, normal);
    }

    #[test]
    fn compact_changes_and_history_stop_at_branches_and_keep_file_identity() {
        let changes = vec![
            entry(
                "manager/server/src/main/java/com/nist/X.java",
                DiffSide::Unstaged,
            ),
            entry("manager/server/src/test/Test.java", DiffSide::Unstaged),
        ];
        let mut open = HashSet::new();
        for p in [
            "manager",
            "manager/server",
            "manager/server/src",
            "manager/server/src/main",
            "manager/server/src/main/java",
            "manager/server/src/main/java/com",
            "manager/server/src/main/java/com/nist",
            "manager/server/src/test",
        ] {
            open.insert(p.into());
        }
        let empty = HashSet::new();
        let history = History::default();
        let raw = build_scm_rows(&changes, &[], &open, &empty, &history.view());
        let compact = compact_scm_rows(&raw);
        assert!(compact.len() < raw.len());
        assert!(compact
            .iter()
            .any(|r| matches!(r, ScmRow::Folder { name, path, depth: 0, .. }
                if name == "manager / server / src" && path == "manager/server/src")));
        assert!(compact
            .iter()
            .any(|r| matches!(r, ScmRow::Folder { name, depth: 1, .. }
                if name == "main / java / com / nist")));
        assert!(compact
            .iter()
            .any(|r| matches!(r, ScmRow::Folder { name, depth: 1, .. } if name == "test")));
        for (i, row) in compact.iter().enumerate() {
            if let ScmRow::Change { index, .. } = row {
                assert_eq!(
                    scm_entry(row, &changes, &[]).unwrap().path,
                    changes[*index].path
                );
                assert!(find_scm_parent_row(&compact, i).is_some());
            }
        }

        let mut history = History {
            open: true,
            commits: vec![
                commit("abcde123", "one", &[]),
                commit("abcde124", "two", &[]),
            ],
            ..History::default()
        };
        history.layout = crate::graph::layout_graph(&history.commits);
        for commit in ["abcde123", "abcde124"] {
            history.expanded_commits.insert(commit.into());
            history.files.insert(
                commit.into(),
                vec![
                    CommitChange {
                        path: "crates/forge-git-cli/src/workbench/tests.rs".into(),
                        old_path: None,
                        kind: forge_model::CommitChangeKind::Modified,
                    },
                    CommitChange {
                        path: "crates/forge-git-cli/src/workbench.rs".into(),
                        old_path: None,
                        kind: forge_model::CommitChangeKind::Modified,
                    },
                ],
            );
            for path in [
                "crates",
                "crates/forge-git-cli",
                "crates/forge-git-cli/src",
                "crates/forge-git-cli/src/workbench",
            ] {
                history
                    .expanded_dirs
                    .insert(crate::graph::dir_key(commit, path));
            }
        }
        let raw = build_scm_rows(&[], &[], &empty, &empty, &history.view());
        let compact = compact_scm_rows(&raw);
        let dirs: Vec<_> = compact
            .iter()
            .filter_map(|r| match r {
                ScmRow::CommitFolder {
                    commit, path, name, ..
                } => Some((*commit, path.as_str(), name.as_str())),
                _ => None,
            })
            .collect();
        // The direct workbench.rs file makes src a branch; never merge the
        // workbench subdirectory into that parent even if its tests folder
        // contains only one changed file.
        assert_eq!(dirs.len(), 4);
        assert_eq!(dirs[0].2, "crates / forge-git-cli / src");
        assert_eq!(dirs[0].1, "crates/forge-git-cli/src");
        assert_eq!(dirs[1].2, "workbench");
        assert_eq!(dirs[1].1, "crates/forge-git-cli/src/workbench");
        assert_eq!(dirs[2].2, dirs[0].2);
        assert_ne!(dirs[0].0, dirs[2].0);
        assert!(compact.iter().any(|r| matches!(
            r,
            ScmRow::CommitFile {
                commit: 0,
                index: 1,
                depth: 2
            }
        )));
    }

    #[test]
    fn scm_rows_tree_groups_by_dir() {
        let u = vec![
            entry("agent/app/a.py", DiffSide::Unstaged),
            entry("agent/app/b.py", DiffSide::Unstaged),
            entry("README.md", DiffSide::Unstaged),
        ];
        let s = vec![entry("crates/x.rs", DiffSide::Staged)];
        let empty = HashSet::new();
        let history = History::default();
        let rows = build_scm_rows(&u, &s, &empty, &empty, &history.view());
        // CHANGES, agent/ (collapsed), README.md, STAGED, crates/ (collapsed)
        assert!(matches!(
            &rows[0],
            ScmRow::Section {
                title: "CHANGES",
                count: 3,
                ..
            }
        ));
        assert!(matches!(
            &rows[1],
            ScmRow::Folder {
                name,
                expanded: false,
                file_count: 2,
                ..
            } if name == "agent"
        ));
        assert!(matches!(
            &rows[2],
            ScmRow::Change {
                index: 2,
                depth: 0,
                ..
            }
        ));
        assert!(matches!(
            &rows[3],
            ScmRow::Section {
                title: "STAGED",
                count: 1,
                ..
            }
        ));
        assert!(matches!(
            &rows[4],
            ScmRow::Folder {
                name,
                file_count: 1,
                ..
            } if name == "crates"
        ));
        assert_eq!(
            scm_entry(&rows[2], &u, &s).map(|e| e.path.as_str()),
            Some("README.md")
        );
    }

    #[test]
    fn scm_rows_expands_nested() {
        let u = vec![
            entry("agent/app/a.py", DiffSide::Unstaged),
            entry("agent/app/api/b.py", DiffSide::Unstaged),
        ];
        let s: Vec<ChangeEntry> = vec![];
        let mut exp = HashSet::new();
        exp.insert("agent".into());
        exp.insert("agent/app".into());
        let empty = HashSet::new();
        let history = History::default();
        let rows = build_scm_rows(&u, &s, &exp, &empty, &history.view());
        let folders: Vec<_> = rows
            .iter()
            .filter_map(|r| match r {
                ScmRow::Folder {
                    path,
                    depth,
                    expanded,
                    ..
                } => Some((path.as_str(), *depth, *expanded)),
                _ => None,
            })
            .collect();
        assert_eq!(
            folders,
            vec![
                ("agent", 0, true),
                ("agent/app", 1, true),
                ("agent/app/api", 2, false),
            ]
        );
        // Files under agent/app visible; api collapsed so b.py hidden.
        let changes: Vec<_> = rows
            .iter()
            .filter_map(|r| scm_entry(r, &u, &s).map(|e| e.path.as_str()))
            .collect();
        assert_eq!(changes, vec!["agent/app/a.py"]);
    }

    #[test]
    fn expand_ancestors_inserts_parents() {
        let mut exp = HashSet::new();
        expand_ancestors_for_path(&mut exp, "a/b/c/d.py");
        assert!(exp.contains("a"));
        assert!(exp.contains("a/b"));
        assert!(exp.contains("a/b/c"));
        assert!(!exp.contains("a/b/c/d.py"));
    }

    #[test]
    fn scm_jump_and_parent() {
        let u = vec![
            entry("pkg/a.rs", DiffSide::Unstaged),
            entry("pkg/b.rs", DiffSide::Unstaged),
        ];
        let s = vec![entry("z.rs", DiffSide::Staged)];
        let mut exp = HashSet::new();
        exp.insert("pkg".into());
        let empty = HashSet::new();
        let history = History::default();
        let rows = build_scm_rows(&u, &s, &exp, &empty, &history.view());
        assert_eq!(scm_jump_to_column(&rows, StagingColumn::Staged), 5);
        // rows: CHANGES, pkg/, a, b, STAGED, z
        assert_eq!(find_scm_parent_row(&rows, 2), Some(1)); // a -> pkg
        assert_eq!(find_scm_parent_row(&rows, 1), Some(0)); // pkg -> CHANGES
    }

    #[test]
    fn deep_scm_change_indentation_reserves_filename_space() {
        let changes = vec![
            entry("manager/server/zenk-admin/src/test/java/com/nist/zenk/web/controller/system/IdentityController.java", DiffSide::Unstaged),
            entry("manager/server/zenk-admin/src/test/java/com/nist/zenk/web/controller/system/IdentityService.java", DiffSide::Unstaged),
        ];
        let mut expanded = HashSet::new();
        let mut parent = String::new();
        for part in changes[0].path.rsplit_once('/').unwrap().0.split('/') {
            if !parent.is_empty() {
                parent.push('/');
            }
            parent.push_str(part);
            expanded.insert(parent.clone());
        }
        let empty = HashSet::new();
        let history = History::default();
        for compact in [false, true] {
            let view = history.view();
            let rows =
                build_scm_rows_with_compact(&changes, &[], &expanded, &empty, &view, compact);
            let selected = rows
                .iter()
                .position(|row| matches!(row, ScmRow::Change { .. }))
                .unwrap();
            let depth = rows[selected].depth();
            if !compact {
                assert!(depth >= 12);
            }
            assert!(scm_change_visual_depth(depth, 44) <= 6);
            let mut scroll = 0;
            let mut pinned = Vec::new();
            let mut state = StagingState {
                unstaged: &changes,
                staged: &[],
                expanded_unstaged: &expanded,
                expanded_staged: &empty,
                history: &view,
                selected,
                scroll: &mut scroll,
                focused: true,
                sticky_scroll: false,
                compact_folders: compact,
                follow_selection: true,
                sticky_headers: &mut pinned,
            };
            let mut terminal =
                ratatui::Terminal::new(ratatui::backend::TestBackend::new(44, 24)).unwrap();
            terminal
                .draw(|frame| {
                    draw_scm_sidebar(frame, frame.area(), &Theme::modern_ide(), &mut state);
                })
                .unwrap();
            let buf = terminal.backend().buffer();
            let rendered = (0..24)
                .map(|y| (0..44).map(|x| buf[(x, y)].symbol()).collect::<String>())
                .collect::<Vec<_>>()
                .join("\n");
            assert!(rendered.contains("IdentityController"), "{rendered}");
            assert!(rendered.contains("IdentityService"), "{rendered}");
            assert!(find_scm_parent_row(&rows, selected).is_some());
            assert_eq!(
                scm_entry(&rows[selected], &changes, &[]).unwrap().path,
                changes[0].path
            );
        }
    }

    #[test]
    fn scm_compact_label_keeps_deepest_folders_and_respects_cell_width() {
        let name = "zenk-admin / src / test / java / com / nist / controller / system";
        let label = fit_scm_folder_label(name, 25);
        assert!(label.ends_with("controller / system"), "{label}");
        assert!(label.width() <= 25);
        for width in 0..15 {
            let label = fit_scm_folder_label("中文 / 路径 / 文件夹", width);
            assert!(label.width() <= width, "{label}");
            assert!(truncate_left("目录/文件夹", width).width() <= width);
        }
    }

    #[test]
    fn truncate_left_keeps_tail() {
        assert_eq!(
            super::truncate_left("crates/forge-app/src/lib.rs", 20),
            "…orge-app/src/lib.rs"
        );
        assert_eq!(super::truncate_left("short.rs", 20), "short.rs");
        assert_eq!(super::truncate_left("abcdefghij", 4), "…hij");
    }
    #[test]
    fn flat_scm_lists_every_change_on_its_own_side_without_expanding_folders() {
        let changes = vec![
            entry("z/deep/a.rs", DiffSide::Unstaged),
            entry("a/deep/a.rs", DiffSide::Unstaged),
        ];
        let staged = vec![
            entry("z/deep/a.rs", DiffSide::Staged),
            entry("nested/b.rs", DiffSide::Staged),
        ];
        let history = History {
            flat_files: true,
            ..History::default()
        };
        let empty = HashSet::new();
        let rows =
            build_scm_rows_with_compact(&changes, &staged, &empty, &empty, &history.view(), true);
        assert!(!rows.iter().any(|r| matches!(r, ScmRow::Folder { .. })));
        let files = rows.iter().enumerate().filter_map(|(i, r)| {
            if let ScmRow::Change { column, depth, .. } = r {
                assert_eq!(*depth, 0);
                assert!(matches!(rows[find_scm_parent_row(&rows, i).unwrap()], ScmRow::Section { column: c, .. } if c == *column));
                Some(scm_entry(r, &changes, &staged).unwrap().path.as_str())
            } else { None }
        }).collect::<Vec<_>>();
        assert_eq!(
            files,
            vec!["a/deep/a.rs", "z/deep/a.rs", "nested/b.rs", "z/deep/a.rs"]
        );
    }

    #[test]
    fn history_section_lists_commits_and_expands_files() {
        let mut history = History {
            open: true,
            commits: vec![
                commit("aaaaaaa1", "feat: newest", &["bbbbbbb2"]),
                commit("bbbbbbb2", "chore: base", &[]),
            ],
            ..History::default()
        };
        history.layout = crate::graph::layout_graph(&history.commits);
        let empty = HashSet::new();
        let rows = build_scm_rows(&[], &[], &empty, &empty, &history.view());
        // CHANGES, STAGED, HISTORY, commit a, commit b
        assert!(matches!(
            &rows[2],
            ScmRow::HistorySection {
                count: 2,
                expanded: true,
                ..
            }
        ));
        assert!(matches!(&rows[3], ScmRow::Commit { index: 0 }));
        assert!(matches!(&rows[4], ScmRow::Commit { index: 1 }));

        history.expanded_commits.insert("aaaaaaa1".into());
        history.files.insert(
            "aaaaaaa1".into(),
            vec![CommitChange {
                path: "src/app/main.rs".into(),
                old_path: None,
                kind: forge_model::CommitChangeKind::Modified,
            }],
        );
        let rows = build_scm_rows(&[], &[], &empty, &empty, &history.view());
        // HISTORY, commit a, src/, commit b
        assert!(matches!(
            &rows[4],
            ScmRow::CommitFolder { name, depth: 1, expanded: false, .. } if name == "src"
        ));
        assert!(matches!(&rows[5], ScmRow::Commit { index: 1 }));
        assert_eq!(find_scm_parent_row(&rows, 4), Some(3));

        history
            .expanded_dirs
            .insert(crate::graph::dir_key("aaaaaaa1", "src"));
        let rows = build_scm_rows(&[], &[], &empty, &empty, &history.view());
        assert!(matches!(&rows[5], ScmRow::CommitFolder { name, depth: 2, .. } if name == "app"));
        history
            .expanded_dirs
            .insert(crate::graph::dir_key("aaaaaaa1", "src/app"));
        let rows = build_scm_rows(&[], &[], &empty, &empty, &history.view());
        assert!(matches!(
            &rows[6],
            ScmRow::CommitFile {
                index: 0,
                depth: 3,
                ..
            }
        ));
        assert_eq!(find_scm_parent_row(&rows, 6), Some(5));
        assert_eq!(find_scm_parent_row(&rows, 5), Some(4));
        assert_eq!(find_scm_parent_row(&rows, 4), Some(3));
        assert_eq!(find_scm_parent_row(&rows, 3), Some(2));
    }

    #[test]
    fn collapsed_history_hides_commits() {
        let history = History {
            open: false,
            commits: vec![commit("aaaaaaa1", "one", &[])],
            ..History::default()
        };
        let empty = HashSet::new();
        let rows = build_scm_rows(&[], &[], &empty, &empty, &history.view());
        assert_eq!(rows.len(), 3);
        assert!(matches!(
            &rows[2],
            ScmRow::HistorySection {
                expanded: false,
                count: 1,
                ..
            }
        ));
    }
}
