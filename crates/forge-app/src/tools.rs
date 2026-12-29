//! Searchable workspace commands and focused dialogs. All I/O runs in jobs.
use super::navigation::DiffResume;
use super::workspace_filter::FileFilter;
use super::*;
use forge_fs::workspace::{ConflictPolicy, FileIndex, FileOperation, SearchOptions};
use forge_git::{GitAction, GitItem, GitQuery};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use tui_input::backend::crossterm::EventHandler;

mod actions;
mod agent_profiles;
mod controls;
mod path_picker;
mod search_input;
#[cfg(test)]
mod tests;

/// One explicitly selected Git row: absolute path (file or folder) plus side.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct GitMark {
    pub path: PathBuf,
    pub side: DiffSide,
}

/// Selection state for both pages. Git marks carry a side so CHANGES and
/// STAGED rows of the same file are independent; file marks stay path-only.
#[derive(Default, Clone)]
pub(super) struct Marks {
    pub files: HashSet<PathBuf>,
    pub git: HashSet<GitMark>,
}

impl Marks {
    pub fn is_empty(&self) -> bool {
        self.files.is_empty() && self.git.is_empty()
    }

    pub fn len(&self) -> usize {
        self.files.len() + self.git.len()
    }

    pub fn clear(&mut self) {
        self.files.clear();
        self.git.clear();
    }

    pub fn contains_file(&self, path: &Path) -> bool {
        self.files.contains(path)
    }

    pub fn toggle_file(&mut self, path: PathBuf) -> bool {
        if self.files.remove(&path) {
            false
        } else {
            self.files.insert(path);
            true
        }
    }

    pub fn extend_files(&mut self, paths: impl IntoIterator<Item = PathBuf>) {
        self.files.extend(paths);
    }

    pub fn toggle_git(&mut self, path: PathBuf, side: DiffSide) -> bool {
        let mark = GitMark { path, side };
        if self.git.remove(&mark) {
            false
        } else {
            self.git.insert(mark);
            true
        }
    }

    pub fn contains_git(&self, path: &Path, side: DiffSide) -> bool {
        self.git.contains(&GitMark {
            path: path.to_owned(),
            side,
        })
    }

    pub fn git_paths(&self, side: DiffSide) -> Vec<PathBuf> {
        self.git
            .iter()
            .filter(|mark| mark.side == side)
            .map(|mark| mark.path.clone())
            .collect()
    }
}

/// Per-workspace content-search draft and regex mode. Filename pickers open
/// empty so a new target is never appended to an old query.
#[derive(Default, Clone)]
struct SearchSession {
    content: String,
    regex: bool,
    match_case: bool,
    whole_word: bool,
}

pub(super) struct PendingToolTask {
    pub(super) handle: JobHandle<Result<String>>,
    pub(super) after: Option<PanelKind>,
    pub(super) git_plan: bool,
}

#[derive(Default)]
pub(super) struct ToolsState {
    pub context_path: Option<PathBuf>,
    pub content_context: Option<std::result::Result<forge_fs::workspace::ContentContext, String>>,
    pending_context: Option<JobHandle<Result<forge_fs::workspace::ContentContext>>>,
    context_cancel: Option<Arc<AtomicBool>>,
    pub panel: Option<Panel>,
    // A search opened from a document owns input above the live editor;
    // dismissing it must not move the editor's caret or change its focus.
    search_overlays: Arc<HashMap<PathBuf, String>>,
    pub(super) editor_quick_open: bool,
    history_parents: Vec<Panel>,
    search_sessions: HashMap<PathBuf, SearchSession>,
    pub pending_read: Option<JobHandle<Result<ReadReply>>>,
    pending_picker: Option<JobHandle<Result<Vec<forge_ui::path_picker::PathEntry>>>>,
    pub pending_task: Option<PendingToolTask>,
    pending_discard_path: Option<PathBuf>,
    pub pending_sync: Option<JobHandle<Result<String>>>,
    cancel: Option<Arc<AtomicBool>>,
    file_index: Option<Arc<FileIndex>>,
    pending_index: Option<JobHandle<Result<Arc<FileIndex>>>>,
    index_key: Option<(PathBuf, SearchOptions)>,
    index_cancel: Option<Arc<AtomicBool>>,
    search_generation: u64,
    search_hits: Option<Mutex<std::sync::mpsc::Receiver<(u64, forge_fs::workspace::SearchHit)>>>,
    streamed: bool,
    after: Option<PanelKind>,
    pub marks: Marks,
    pub file_clipboard: Option<FileClipboard>,
    paste_in_progress: bool,
    pub file_selection_anchor: Option<PathBuf>,
    pub editor: Option<EditorRequest>,
    pub sync: String,
    pub last_fetch: String,
    pub remote_result: String,
    pub pinned: Option<GitItem>,
}

impl ToolsState {
    fn cancel_tool_read(&mut self, jobs: &JobScheduler) {
        self.search_generation = self.search_generation.wrapping_add(1);
        self.search_hits = None;
        if let Some(flag) = self.cancel.take() {
            flag.store(true, Ordering::Relaxed);
        }
        jobs.cancel_key("tools:read");
        self.pending_read = None;
        jobs.cancel_key("tools:path-picker");
        self.pending_picker = None;
    }

    fn cancel_file_index(&mut self, jobs: &JobScheduler) {
        if let Some(flag) = self.index_cancel.take() {
            flag.store(true, Ordering::Relaxed);
        }
        jobs.cancel_key("tools:index");
        self.pending_index = None;
        self.index_key = None;
    }

    fn clear_search_context(&mut self, jobs: &JobScheduler) {
        if let Some(cancel) = self.context_cancel.take() {
            cancel.store(true, Ordering::Relaxed);
        }
        jobs.cancel_key("tools:context");
        self.pending_context = None;
        self.context_path = None;
        self.content_context = None;
    }

    fn invalidate_index(&mut self, jobs: &JobScheduler) {
        self.clear_search_context(jobs);
        self.cancel_file_index(jobs);
        self.file_index = None;
    }
}

#[derive(Clone)]
pub(super) struct FileClipboard {
    root: PathBuf,
    paths: Vec<PathBuf>,
    copy: bool,
}

#[derive(Clone)]
pub(super) struct EditorRequest {
    pub path: PathBuf,
    pub line: usize,
}

pub(super) struct EditorResume {
    request: EditorRequest,
    root: PathBuf,
    path: Option<PathBuf>,
    expanded: HashSet<PathBuf>,
    unstaged: HashSet<String>,
    staged: HashSet<String>,
    scm_selected: usize,
    activity: ActivityTab,
    focus: PaneFocus,
    scroll: usize,
    filter: FileFilter,
    marks: Marks,
    list_scroll: usize,
    scm_scroll: usize,
    git_selection: Option<(String, DiffSide)>,
    hunk: Option<usize>,
}

impl EditorResume {
    pub fn capture(app: &mut App) -> Option<Self> {
        let request = app.tools.editor.take()?;
        let opened_path = request.path.clone();
        Some(Self {
            request,
            root: app.files.root().to_path_buf(),
            path: Some(opened_path),
            expanded: app.files.expanded.clone(),
            unstaged: app.scm.expanded(StagingColumn::Unstaged).clone(),
            staged: app.scm.expanded(StagingColumn::Staged).clone(),
            scm_selected: app.scm.scm_selected,
            activity: app.session.activity,
            focus: app.session.focus,
            scroll: app.preview_source_line().saturating_sub(1),
            filter: app.workspace_filter.clone(),
            marks: app.tools.marks.clone(),
            list_scroll: app.files.scroll,
            scm_scroll: app.scm.scroll_scm,
            git_selection: app.selected_scm_entry().map(|e| (e.path.clone(), e.side)),
            hunk: app.preview_state.hunk_index,
        })
    }
    pub async fn edit(self, mode: ColorMode) -> App {
        let result = run_editor(&self.request).await;
        self.restore(mode, result)
    }
    fn restore(self, mode: ColorMode, result: Result<()>) -> App {
        let mut app = create_workspace_at(mode, self.root);
        app.files.expanded = self.expanded;
        *app.scm.expanded_mut(StagingColumn::Unstaged) = self.unstaged;
        *app.scm.expanded_mut(StagingColumn::Staged) = self.staged;
        app.scm.scm_selected = self.scm_selected;
        app.session.activity = self.activity;
        app.session.focus = self.focus;
        app.workspace_filter = self.filter;
        app.tools.marks = self.marks;
        app.files.scroll = self.list_scroll;
        app.scm.scroll_scm = self.scm_scroll;
        if self.activity == ActivityTab::Git {
            if let Some((path, side)) = self.git_selection {
                app.navigation.request_diff_resume(DiffResume {
                    path,
                    side,
                    scroll: self.scroll,
                    focus: self.focus,
                    hunk: self.hunk,
                });
            }
        } else if let Some(path) = self.path {
            app.navigation.request(path, self.scroll + 1, self.focus);
        }
        app.request_missing_expanded();
        if let Err(e) = result {
            app.session.write_status = Some(format!("Editor failed: {e}"));
        }
        app
    }
}

pub(super) async fn run_editor(request: &EditorRequest) -> Result<()> {
    let editor = std::env::var("EDITOR")
        .or_else(|_| std::env::var("VISUAL"))
        .unwrap_or_else(|_| "vi".into());
    let words = shell_words::split(&editor).context("Invalid $EDITOR quoting")?;
    let (program, args) = words.split_first().context("$EDITOR is empty")?;
    let mut command = tokio::process::Command::new(program);
    command.args(args);
    let name = Path::new(program)
        .file_name()
        .unwrap_or_default()
        .to_string_lossy();
    if matches!(name.as_ref(), "vi" | "vim" | "nvim" | "nano" | "emacs") {
        command.arg(format!("+{}", request.line));
    }
    command.arg(&request.path);
    command
        .stdin(std::process::Stdio::inherit())
        .stdout(std::process::Stdio::inherit())
        .stderr(std::process::Stdio::inherit());
    let status = command.status().await?;
    if !status.success() {
        anyhow::bail!("{program} exited with {status}");
    }
    Ok(())
}

#[derive(Clone)]
pub(super) enum PanelKind {
    Commands,
    Files,
    Content,
    Filters,
    Settings,
    Workspaces,
    Sessions,
    PathPicker(forge_ui::path_picker::PathPicker),
    Git(GitQuery),
    Lines(FileDiff),
    Prompt(PromptAction),
    Confirm(Operation),
    Text,
}

#[derive(Clone)]
pub(super) enum PromptAction {
    HistoryFilter(Box<forge_git::HistorySearch>),
    AgentId,
    AgentName(String),
    AgentLaunch(String, String),
    AgentLeader(String, Box<forge_config::ShellProfileConfig>),
    DeleteAgent(String),
    NewFile,
    NewDirectory,
    Rename(PathBuf),
    Copy(Vec<PathBuf>),
    Move(Vec<PathBuf>),
    PasteConflict {
        paths: Vec<PathBuf>,
        destination: PathBuf,
        copy: bool,
    },
    Extension,
    Exclusions,
    Branch,
    RenameBranch(String),
    Stash,
    StashUnstaged,
    Amend,
    Worktree,
    OpenWorkspace,
    RenameSession(u64),
    PasteImageFile(u64),
    SessionGroup(u64),
    RenameSessionGroup {
        root: PathBuf,
        id: u64,
    },
    BindGroupContext {
        root: PathBuf,
        id: u64,
    },
    CreateSessionGroup,
}

#[derive(Clone)]
pub(super) enum Operation {
    Quit,
    CloseSession(u64),
    CloseSessionGroup(Box<desktop::GroupClosePlan>),
    RestartSession(u64),
    FinishRestart {
        original: u64,
        replacement: u64,
    },
    CloseRetainedSession {
        root: PathBuf,
        expected: Box<embedded_terminal::RestorableTab>,
    },
    ForgetSavedSession {
        root: PathBuf,
        index: usize,
        expected: Box<embedded_terminal::RestorableTab>,
    },
    Files(FileOperation),
    Git(GitAction),
    Stage {
        paths: Vec<PathBuf>,
        stage: bool,
    },
    Line {
        diff: FileDiff,
        index: usize,
    },
    DiscardHunk {
        diff: FileDiff,
        hunk: DiffHunk,
    },
    DiscardSelection {
        diff: FileDiff,
        hunk: DiffHunk,
        indices: Vec<usize>,
    },
}

#[derive(Clone)]
pub(super) enum RowValue {
    AgentProfile(String),
    Command(Command),
    File(PathBuf, usize),
    Content(Arc<forge_fs::workspace::SearchHit>),
    Git(GitItem),
    Workspace(PathBuf),
    Session(u64),
    SavedSession(PathBuf, usize),
    BrowseWorkspace,
    BrowsePath(PathBuf),
    SelectPath(PathBuf),
    Line(usize),
}
impl RowValue {
    pub(super) fn file_target(&self) -> Option<(&Path, usize)> {
        match self {
            Self::File(path, line) => Some((path.as_path(), *line)),
            Self::Content(hit) => Some((hit.path.as_path(), hit.line)),
            _ => None,
        }
    }
}
#[derive(Clone)]
pub(super) struct ToolRow {
    pub label: String,
    pub value: RowValue,
}
pub(super) struct ReadReply {
    generation: Option<u64>,
    history_has_older: bool,
    rows: Vec<ToolRow>,
    detail: String,
}

fn search_row(root: &Path, hit: forge_fs::workspace::SearchHit) -> ToolRow {
    ToolRow {
        // Filename matches have no content hit or meaningful line number.
        // Line one is kept only for the reveal target.
        label: if !hit.content {
            hit.path
                .strip_prefix(root)
                .unwrap_or(&hit.path)
                .display()
                .to_string()
        } else {
            format!(
                "{}:{}  {}",
                hit.path.strip_prefix(root).unwrap_or(&hit.path).display(),
                hit.line,
                if hit.text.is_empty() {
                    "(empty line)"
                } else {
                    &hit.text
                }
            )
        },
        value: if hit.content {
            RowValue::Content(Arc::new(hit))
        } else {
            RowValue::File(hit.path, hit.line)
        },
    }
}

/// Menu categories are projections of the command registry, not a second
/// set of implementations. The same confirmation and validation paths apply.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CommandMenu {
    File,
    Edit,
    View,
    Go,
    Help,
    All,
}

impl CommandMenu {
    pub(super) fn title(self) -> &'static str {
        match self {
            Self::File => "File",
            Self::Edit => "Edit",
            Self::View => "View",
            Self::Go => "Go",
            Self::Help => "Help",
            Self::All => "Commands",
        }
    }
    pub(crate) fn is_dropdown(self) -> bool {
        !matches!(self, Self::All)
    }
    pub(crate) fn anchor_x(self) -> u16 {
        match self {
            Self::File | Self::All => 0,
            Self::Edit => 6,
            Self::View => 12,
            Self::Go => 18,
            Self::Help => 22,
        }
    }
    pub(crate) fn adjacent(self, delta: isize) -> Self {
        const ORDER: [CommandMenu; 5] = [
            CommandMenu::File,
            CommandMenu::Edit,
            CommandMenu::View,
            CommandMenu::Go,
            CommandMenu::Help,
        ];
        let idx = ORDER.iter().position(|&m| m == self).unwrap_or(0) as isize;
        let next = (idx + delta).rem_euclid(ORDER.len() as isize) as usize;
        ORDER[next]
    }
    fn contains(self, command: Command) -> bool {
        use Command::*;
        match self {
            Self::File => matches!(
                command,
                Workspaces
                    | NewFile
                    | NewDirectory
                    | OpenFile
                    | Editor
                    | Rename
                    | Copy
                    | Move
                    | Delete
            ),
            Self::Edit => matches!(
                command,
                EditorSave
                    | EditorUndo
                    | EditorRedo
                    | EditorFind
                    | EditorReplace
                    | EditorGotoLine
                    | EditorClose
                    | EditText
                    | Mark
                    | MarkAll
                    | ClearMarks
                    | FindContent
                    | Lines
            ),
            Self::View => matches!(
                command,
                Filters
                    | All
                    | Modified
                    | Untracked
                    | Extension
                    | Hidden
                    | Exclusions
                    | TreeStickyScroll
                    | CompactFolders
                    | HistoryFileView
                    | Settings
                    | CycleTheme
                    | ToggleCodeWrap
                    | ToggleOverviewRuler
                    | ToggleInlineBlame
                    | ToggleStagedGutter
                    | ToggleUnstagedGutter
            ),
            Self::Go => matches!(
                command,
                FindFile
                    | FindContent
                    | FileHistory
                    | History
                    | Graph
                    | Branches
                    | RemoteBranches
                    | GitOperations
                    | Reflog
                    | UndoCommit
                    | ChangeSummary
                    | Stashes
                    | Conflicts
                    | Workspaces
                    | Sessions
                    | PasteImageFile
                    | Worktrees
                    | Sync
            ),
            Self::Help => matches!(command, ShortcutSettings | Settings),
            Self::All => true,
        }
    }
}

#[derive(Clone, Debug)]
pub(super) enum PickerAction {
    Browse(PathBuf),
    EditPath,
    ToggleHidden,
    Open,
    Cancel,
}

pub(super) struct Panel {
    pub(super) menu: Option<CommandMenu>,
    history_has_older: bool,
    pub kind: PanelKind,
    pub title: String,
    pub input: tui_input::Input,
    pub rows: Vec<ToolRow>,
    picker_entries: Option<Vec<forge_ui::path_picker::PathEntry>>,
    pub picker_selected: bool,
    pub picker_hits: Vec<(ratatui::layout::Rect, PickerAction)>,
    pub selected: usize,
    // A streamed search initially selects the first arriving hit, which may
    // later sort anywhere. Only preserve it across sorting if the user moved.
    pub search_selection_touched: bool,
    /// Detail pane scroll. List scrolling is independent of detail scrolling.
    pub scroll: usize,
    pub scroll_limit: usize,
    pub list_offset: usize,
    pub last_click: Option<(usize, std::time::Instant)>,
    pub detail: String,
    pub message: String,
    pub regex: bool,
    pub match_case: bool,
    pub whole_word: bool,
    pub matcher: Option<Arc<forge_fs::workspace::ContentMatcher>>,
    // Replaced on every input generation; an obsolete worker cannot publish
    // its matcher into the new query. Compilation is off the input/UI thread.
    pending_matcher: Option<Arc<std::sync::OnceLock<Arc<forge_fs::workspace::ContentMatcher>>>>,
    query_anchor: Option<usize>, // codepoints, like tui-input's cursor
    pub area: ratatui::layout::Rect,
    pub list_area: ratatui::layout::Rect,
    /// Form button hit regions are updated only by the shared renderer.
    pub form_cancel: ratatui::layout::Rect,
    pub form_submit: ratatui::layout::Rect,
}

#[derive(Clone, Copy)]
pub(super) enum Command {
    FindFile,
    FindContent,
    NewFile,
    NewDirectory,
    Rename,
    Copy,
    Move,
    Delete,
    Mark,
    MarkAll,
    ClearMarks,
    Stage,
    Unstage,
    Lines,
    FileHistory,
    History,
    Graph,
    Editor,
    EditText,
    OpenFile,
    Filters,
    All,
    Modified,
    Untracked,
    Extension,
    Hidden,
    Exclusions,
    TreeStickyScroll,
    CompactFolders,
    HistoryFileView,
    Settings,
    CycleTheme,
    ToggleStagedGutter,
    ToggleUnstagedGutter,
    ToggleCodeWrap,
    ToggleOverviewRuler,
    ToggleInlineBlame,
    CycleTerminalRestore,
    CycleTerminalPersistence,
    ConfigureProfiles,
    AddAgent,
    SelectDefaultAgent,
    CycleAgentUiLanguage,
    CycleAgentReplyLanguage,
    ToggleTerminalHistory,
    ToggleConfirmExit,
    ToggleConfirmSessionClose,
    CycleLiveSessionLimit,
    ShortcutSettings,
    Discard,
    Branches,
    RemoteBranches,
    GitOperations,
    Reflog,
    UndoCommit,
    ChangeSummary,
    Stashes,
    Conflicts,
    Amend,
    Sync,
    Fetch,
    Worktrees,
    Workspaces,
    Sessions,
    PasteImageFile,
    AbortMerge,
    AbortCherryPick,
    AbortRevert,
    ContinueCherryPick,
    ContinueRevert,
    EditorSave,
    EditorUndo,
    EditorRedo,
    EditorFind,
    EditorReplace,
    EditorGotoLine,
    EditorClose,
}

const COMMANDS: &[(Command, &str)] = &[
    (
        Command::EditorSave,
        "Save                                     Ctrl+S",
    ),
    (
        Command::EditorUndo,
        "Undo                                     Ctrl+Z",
    ),
    (
        Command::EditorRedo,
        "Redo                                     Ctrl+Y",
    ),
    (
        Command::EditorFind,
        "Find in file                             Ctrl+F",
    ),
    (
        Command::EditorReplace,
        "Find and replace                         Ctrl+H",
    ),
    (
        Command::EditorGotoLine,
        "Go to line…                              Ctrl+G",
    ),
    (
        Command::EditorClose,
        "Close editor                             Ctrl+W",
    ),
    (
        Command::EditText,
        "Edit text in Forge                       Ctrl+E",
    ),
    (
        Command::FindFile,
        "Find file by fuzzy name                  Ctrl+P",
    ),
    (
        Command::FindContent,
        "Search file contents / regex             Ctrl+Shift+F",
    ),
    (
        Command::OpenFile,
        "Open changed file in Files                 o",
    ),
    (Command::NewFile, "New file…"),
    (Command::NewDirectory, "New directory…"),
    (Command::Rename, "Rename selected file or directory…"),
    (Command::Copy, "Copy selected items to directory…"),
    (Command::Move, "Move selected items to directory…"),
    (Command::Delete, "Permanently delete selected items…"),
    (Command::Mark, "Toggle selection                         v"),
    (
        Command::MarkAll,
        "Select all visible items                 V",
    ),
    (Command::ClearMarks, "Clear selection"),
    (Command::Stage, "Stage selected files / folders"),
    (Command::Unstage, "Unstage selected files / folders"),
    (Command::Lines, "Stage / Unstage individual diff lines    I"),
    (
        Command::FileHistory,
        "File history and compare versions        H",
    ),
    (
        Command::History,
        "Commit history / interactive rebase      L",
    ),
    (Command::Graph, "Commit history in the Git sidebar        G"),
    (
        Command::Editor,
        "Open selected file in $EDITOR            E",
    ),
    (
        Command::Filters,
        "File filters                             F",
    ),
    (Command::All, "Filter: all files"),
    (
        Command::Modified,
        "Filter: modified / added / deleted files",
    ),
    (Command::Untracked, "Filter: untracked files"),
    (Command::Extension, "Filter: extension…"),
    (Command::Hidden, "Filter: toggle hidden files"),
    (Command::Exclusions, "Filter: excluded directory names…"),
    (Command::ToggleInlineBlame, "View: toggle inline Git blame"),
    (Command::TreeStickyScroll, "View: toggle Tree Sticky Scroll"),
    (Command::CompactFolders, "View: toggle Compact Folders"),
    (Command::HistoryFileView, "View: toggle Git Tree / Flat"),
    (
        Command::Settings,
        "Settings · Appearance / Navigation / Keyboard",
    ),
    (
        Command::ShortcutSettings,
        "Settings: keyboard shortcuts (F4)",
    ),
    (
        Command::Discard,
        "Discard unstaged file changes / current hunk…   x",
    ),
    (
        Command::Branches,
        "Branches: compare / merge / rebase / switch / create   B",
    ),
    (
        Command::RemoteBranches,
        "Remote branches: search / track / set upstream",
    ),
    (
        Command::GitOperations,
        "Git operations: status / continue / skip / abort",
    ),
    (
        Command::Reflog,
        "Git Reflog: recovery branch / soft or mixed reset",
    ),
    (
        Command::UndoCommit,
        "Undo last commit: review parent and reset…",
    ),
    (
        Command::ChangeSummary,
        "Git change summary: selected file / folder or repository",
    ),
    (
        Command::Stashes,
        "Stashes: save / view / apply / drop       Z",
    ),
    (
        Command::Conflicts,
        "Conflicts: three-way review / edit / resolve",
    ),
    (Command::Amend, "Amend latest commit…"),
    (Command::Sync, "Remote status / fetch / pull / push      S"),
    (Command::Fetch, "Fetch all remotes"),
    (
        Command::Workspaces,
        "Switch workspace: recent directories / open folder  Alt-O",
    ),
    (
        Command::Worktrees,
        "Worktrees: list / create / switch / remove    W",
    ),
    (Command::Sessions, "Go to Agent session · all workspaces"),
    (Command::PasteImageFile, "Paste image file into session…"),
    (Command::AbortMerge, "Abort merge…"),
    (Command::AbortCherryPick, "Abort cherry-pick…"),
    (Command::AbortRevert, "Abort revert…"),
    (Command::ContinueCherryPick, "Continue cherry-pick"),
    (Command::ContinueRevert, "Continue revert"),
];

impl Panel {
    fn replace_rows(&mut self, rows: Vec<ToolRow>) {
        let selected = self.rows.get(self.selected).and_then(|row| {
            row.value
                .file_target()
                .map(|(path, line)| (path.to_owned(), line))
        });
        self.rows = rows;
        self.last_click = None; // reordering invalidates a prior row-position click
        self.selected = selected
            .and_then(|(path, line)| {
                self.rows
                    .iter()
                    .position(|row| row.value.file_target() == Some((path.as_path(), line)))
            })
            .unwrap_or(self.selected)
            .min(self.rows.len().saturating_sub(1));
        self.list_offset = self.list_offset.min(self.rows.len().saturating_sub(1));
        self.show_selected();
    }

    /// One navigation contract for all command/search/Git lists: the selected
    /// row and viewport position are separate from the detail scroll.
    fn page_size(&self) -> usize {
        (self.list_area.height as usize).max(1)
    }

    pub(super) fn show_selected(&mut self) {
        let page = self.page_size();
        if self.selected < self.list_offset {
            self.list_offset = self.selected;
        } else if self.selected >= self.list_offset.saturating_add(page) {
            self.list_offset = self.selected.saturating_add(1).saturating_sub(page);
        }
        self.list_offset = self.list_offset.min(self.rows.len().saturating_sub(page));
    }

    fn select_row(&mut self, next: usize) {
        self.last_click = None;
        self.selected = next.min(self.rows.len().saturating_sub(1));
        self.show_selected();
        self.scroll = 0;
    }

    fn scroll_rows(&mut self, delta: isize) {
        self.last_click = None;
        let max = self.rows.len().saturating_sub(self.page_size());
        self.list_offset = self.list_offset.saturating_add_signed(delta).min(max);
    }

    pub(super) fn new(kind: PanelKind, title: &str) -> Self {
        Self {
            kind,
            history_has_older: false,
            menu: None,
            title: title.into(),
            input: tui_input::Input::default(),
            rows: Vec::new(),
            picker_entries: None,
            picker_selected: false,
            picker_hits: Vec::new(),
            selected: 0,
            search_selection_touched: false,
            scroll: 0,
            scroll_limit: 0,
            list_offset: 0,
            last_click: None,
            detail: String::new(),
            message: String::new(),
            regex: false,
            match_case: false,
            whole_word: false,
            matcher: None,
            pending_matcher: None,
            query_anchor: None,
            area: Default::default(),
            list_area: Default::default(),
            form_cancel: Default::default(),
            form_submit: Default::default(),
        }
    }
    pub(crate) fn is_menu_dropdown(&self) -> bool {
        matches!(self.kind, PanelKind::Commands) && self.menu.is_some_and(CommandMenu::is_dropdown)
    }

    pub fn is_input(&self) -> bool {
        if self.is_menu_dropdown() {
            return false;
        }
        matches!(
            self.kind,
            PanelKind::Commands
                | PanelKind::Files
                | PanelKind::Content
                | PanelKind::Workspaces
                | PanelKind::Sessions
                | PanelKind::Git(GitQuery::RemoteBranches)
                | PanelKind::PathPicker(_)
                | PanelKind::Prompt(_)
        )
    }
}

impl App {
    pub(super) fn new_item_in(&mut self, parent: &Path, directory: bool) {
        let prefix = parent.strip_prefix(self.files.root()).unwrap_or(parent);
        let prefix = if prefix.as_os_str().is_empty() {
            String::new()
        } else {
            format!("{}/", prefix.display())
        };
        self.prompt(
            if directory {
                PromptAction::NewDirectory
            } else {
                PromptAction::NewFile
            },
            if directory { "New folder" } else { "New file" },
            prefix,
            "Path relative to workspace · existing items are never overwritten",
        );
    }

    pub(super) fn confirm_delete_paths(&mut self, paths: Vec<PathBuf>) {
        let detail = format!(
            "Permanently delete {} items and their contents?\n{}",
            paths.len(),
            paths
                .iter()
                .map(|p| p.display().to_string())
                .collect::<Vec<_>>()
                .join("\n")
        );
        self.confirm(Operation::Files(FileOperation::Delete(paths)), detail, None);
    }

    pub(super) fn open_file_root_menu(&mut self, col: u16, row: u16) {
        self.session.context_menu = ContextMenu::new(
            vec![
                forge_ui::ContextMenuItem {
                    action: ContextAction::OpenTerminalHere,
                    enabled: true,
                },
                forge_ui::ContextMenuItem {
                    action: ContextAction::NewFile,
                    enabled: true,
                },
                forge_ui::ContextMenuItem {
                    action: ContextAction::NewDirectory,
                    enabled: true,
                },
                forge_ui::ContextMenuItem {
                    action: ContextAction::PasteFiles,
                    enabled: self.file_paste_available(),
                },
            ],
            col,
            row,
            ContextTarget::FileRoot {
                path: self.files.root().to_path_buf(),
            },
        );
    }

    pub(super) fn current_path(&self) -> Option<PathBuf> {
        if self.in_git_sidebar() {
            match self.selected_scm_row()? {
                ScmRow::Folder { path, .. } => Some(self.repo_root()?.join(path)),
                ScmRow::Change { .. } => {
                    Some(self.repo_root()?.join(&self.selected_scm_entry()?.path))
                }
                ScmRow::CommitFile { commit, index, .. } => {
                    let oid = self.history.commits().get(commit)?.id.clone();
                    let path = self.history.files().get(&oid)?.get(index)?.path.clone();
                    Some(self.repo_root()?.join(path))
                }
                _ => None,
            }
        } else {
            self.selected_entry().map(|e| e.path.clone())
        }
    }

    /// Editing from the preview targets the file displayed on the right,
    /// even when a directory is temporarily selected in the left tree.
    pub(super) fn editor_target(&self) -> Option<PathBuf> {
        if self.session.focus == PaneFocus::Preview
            && matches!(self.preview_state.preview_mode, PreviewMode::File)
        {
            if let Some(preview) = &self.preview_state.preview {
                if preview.path.is_file() {
                    return Some(preview.path.clone());
                }
            }
        }
        self.current_path()
    }

    fn operation_paths(&self) -> Vec<PathBuf> {
        if self.tools.marks.files.is_empty() {
            self.current_path().into_iter().collect()
        } else {
            let files: Vec<_> = self.tools.marks.files.iter().cloned().collect();
            forge_fs::workspace::unique_roots(&files)
        }
    }

    pub(super) fn capture_file_clipboard(&mut self, copy: bool) {
        if self.write_busy() {
            return;
        }
        let paths = self.operation_paths();
        if paths.is_empty() {
            return;
        }
        self.session.status = format!(
            "{} items {} · choose destination and Ctrl+V",
            paths.len(),
            if copy { "copied" } else { "cut" }
        );
        self.tools.file_clipboard = Some(FileClipboard {
            root: self.files.root().to_path_buf(),
            paths,
            copy,
        });
    }

    pub(super) fn file_paste_available(&self) -> bool {
        self.tools
            .file_clipboard
            .as_ref()
            .is_some_and(|c| c.root == self.files.root() && !c.paths.is_empty())
    }

    pub(super) fn file_clipboard_hint(&self) -> Option<String> {
        self.tools
            .file_clipboard
            .as_ref()
            .filter(|c| c.root == self.files.root())
            .map(|c| {
                format!(
                    "{} {} · Ctrl+V Paste",
                    c.paths.len(),
                    if c.copy { "copied" } else { "cut" }
                )
            })
    }

    pub(super) fn paste_files(&mut self, destination: Option<PathBuf>) {
        let Some(clipboard) = self.tools.file_clipboard.clone() else {
            self.session.status = "File clipboard is empty".into();
            return;
        };
        if self.write_busy() {
            return;
        }
        if clipboard.root != self.files.root() {
            self.session.status = "File clipboard belongs to another workspace".into();
            return;
        }
        let destination = destination.unwrap_or_else(|| {
            self.current_path()
                .map(|p| {
                    if p.is_dir() {
                        p.clone()
                    } else {
                        p.parent().unwrap_or(self.files.root()).to_owned()
                    }
                })
                .unwrap_or_else(|| self.files.root().to_path_buf())
        });
        let conflicts = clipboard
            .paths
            .iter()
            .filter_map(|path| {
                let target = destination.join(path.file_name()?);
                (std::fs::symlink_metadata(&target).is_ok() && (clipboard.copy || *path != target))
                    .then_some(target.display().to_string())
            })
            .collect::<Vec<_>>();
        let mut names = HashSet::new();
        let duplicates = clipboard.paths.iter().any(|p| !names.insert(p.file_name()));
        if !conflicts.is_empty() || duplicates {
            self.prompt(
                PromptAction::PasteConflict {
                    paths: clipboard.paths,
                    destination,
                    copy: clipboard.copy,
                },
                "Paste conflicts",
                "skip".into(),
                "Type skip / keep / replace (regular files only), Enter apply, Esc cancel",
            );
            if let Some(panel) = &mut self.tools.panel {
                panel.detail = format!("Conflicting targets:\n{}\nPolicy applies to all conflicts. Replace asks for confirmation.",
                    conflicts.join("\n"));
            }
        } else {
            self.start_tool_operation(
                Operation::Files(FileOperation::Paste {
                    paths: clipboard.paths,
                    destination,
                    copy: clipboard.copy,
                    conflict: ConflictPolicy::Reject,
                }),
                None,
            );
        }
    }

    pub(super) fn mark_file_range(&mut self, from: usize, to: usize, extend: bool) {
        let Some(previous) = self.files.visible.get(from) else {
            return;
        };
        let anchor = self
            .tools
            .file_selection_anchor
            .get_or_insert_with(|| previous.entry.path.clone());
        let start = self
            .files
            .visible
            .iter()
            .position(|r| r.entry.path == *anchor)
            .unwrap_or(from);
        if !extend {
            self.tools.marks.files.clear();
        }
        let paths = self
            .files
            .visible
            .iter()
            .skip(start.min(to))
            .take(start.abs_diff(to) + 1)
            .map(|r| r.entry.path.clone())
            .collect::<Vec<_>>();
        self.tools.marks.extend_files(paths);
        self.session.status = format!("{} selected", self.tools.marks.files.len());
    }

    pub(super) fn trash_selected_files(&mut self) {
        let paths = self.operation_paths();
        if paths.is_empty() {
            return;
        }
        self.confirm_trash_paths(paths);
    }

    pub(super) fn confirm_trash_paths(&mut self, paths: Vec<PathBuf>) {
        self.confirm(
            Operation::Files(FileOperation::Trash(paths.clone())),
            format!(
                "Move {} items to the system trash?\n{}",
                paths.len(),
                paths
                    .iter()
                    .map(|p| p.display().to_string())
                    .collect::<Vec<_>>()
                    .join("\n")
            ),
            None,
        );
    }

    pub(super) fn permanently_delete_selected_files(&mut self) {
        let paths = self.operation_paths();
        if !paths.is_empty() {
            self.confirm_delete_paths(paths);
        }
    }

    pub(super) fn toggle_mark(&mut self) {
        if self.in_git_sidebar() {
            let Some(row) = self.selected_scm_row() else {
                self.session.status = "Select a file or folder in Git first".into();
                return;
            };
            let Some(repo) = self.repo_root() else {
                self.session.status = "Not a Git repository".into();
                return;
            };
            let (path, side) = match row {
                ScmRow::Change { .. } => {
                    let Some(entry) = self.selected_scm_entry() else {
                        return;
                    };
                    (repo.join(&entry.path), entry.side)
                }
                ScmRow::Folder { path, column, .. } => (repo.join(path), column.side()),
                ScmRow::Section { .. } => {
                    self.session.status =
                        "Select a file or folder; group headings are navigation only".into();
                    return;
                }
                ScmRow::HistorySection { .. }
                | ScmRow::Commit { .. }
                | ScmRow::CommitFolder { .. }
                | ScmRow::CommitFile { .. } => {
                    self.session.status =
                        "History is read-only; open the file in the working tree to stage it"
                            .into();
                    return;
                }
            };
            self.tools.marks.toggle_git(path, side);
            self.session.status = format!(
                "{} selected · {} · s Stage / u Unstage only this side · Esc clear",
                self.tools.marks.len(),
                side.label()
            );
            return;
        }
        if let Some(path) = self.current_path() {
            self.tools.marks.toggle_file(path);
            self.session.status = format!(
                "{} selected · : Copy / Move / Delete · Esc clear",
                self.tools.marks.len()
            );
        }
    }

    fn mark_all(&mut self) {
        if self.in_git_sidebar() {
            let Some(repo) = self.repo_root() else {
                self.session.status = "Cannot mark Git changes: repository root unavailable".into();
                return;
            };
            let changes: Vec<(PathBuf, DiffSide)> = {
                let (u, s) = self.scm_slices();
                self.scm_rows()
                    .iter()
                    .filter_map(|row| {
                        scm_entry(row, u, s).map(|entry| (repo.join(&entry.path), entry.side))
                    })
                    .collect()
            };
            for (path, side) in changes {
                self.tools.marks.git.insert(GitMark { path, side });
            }
        } else {
            let paths = self
                .files
                .visible
                .iter()
                .map(|r| r.entry.path.clone())
                .collect::<Vec<_>>();
            self.tools.marks.extend_files(paths);
        }
        self.session.status = format!(
            "{} selected · {}",
            self.tools.marks.len(),
            if self.in_git_sidebar() {
                "s Stage selected sides · u Unstage selected sides"
            } else {
                ": batch operations"
            }
        );
    }

    fn cancel_tool_read(&mut self) {
        self.tools.cancel_tool_read(&self.services.jobs);
    }

    fn cancel_file_index(&mut self) {
        self.tools.cancel_file_index(&self.services.jobs);
    }

    pub(super) fn invalidate_search_cache(&mut self) {
        self.tools.invalidate_index(&self.services.jobs);
        if self
            .tools
            .panel
            .as_ref()
            .is_some_and(|p| matches!(p.kind, PanelKind::Files | PanelKind::Content))
        {
            self.reload_tools();
        }
    }

    fn remember_search_panel(&mut self) {
        let Some(panel) = self.tools.panel.as_ref() else {
            return;
        };
        if !matches!(panel.kind, PanelKind::Content) {
            return;
        }
        let session = self
            .tools
            .search_sessions
            .entry(self.files.root().to_path_buf())
            .or_default();
        if matches!(panel.kind, PanelKind::Content) {
            session.content = panel.input.value().to_owned();
            session.regex = panel.regex;
            session.match_case = panel.match_case;
            session.whole_word = panel.whole_word;
        }
    }

    pub(super) fn close_tools(&mut self) {
        self.remember_search_panel();
        self.clear_search_context();
        self.cancel_tool_read();
        self.cancel_file_index();
        self.tools.panel = None;
        self.tools.search_overlays = Arc::default();
        self.tools.editor_quick_open = false;
        self.tools.history_parents.clear();
    }

    fn open_history_child(&mut self, kind: PanelKind) {
        let parent = self.tools.panel.take();
        let mut parents = std::mem::take(&mut self.tools.history_parents);
        if let Some(parent) = parent {
            parents.push(parent);
        }
        self.open_tools(kind);
        self.tools.history_parents = parents;
    }

    pub(super) fn tools_has_parent(&self) -> bool {
        !self.tools.history_parents.is_empty()
    }
    /// Single source for the Escape action advertised by panel borders
    /// and the workspace footer. The actual behavior is back_tools().
    pub(super) fn tools_escape_label(&self) -> &'static str {
        match self.tools.panel.as_ref().map(|p| &p.kind) {
            Some(PanelKind::Prompt(_) | PanelKind::Confirm(_)) => "Cancel",
            Some(_) if self.tools_has_parent() => "Back",
            _ => "Close",
        }
    }

    fn back_tools(&mut self) {
        self.cancel_tool_read();
        if let Some(parent) = self.tools.history_parents.pop() {
            // The parent's read is cancelled when a child opens. If someone
            // opens a prompt while the list still says Loading, resume the
            // read on return instead of restoring a permanently empty panel.
            let retry = (parent.message == "Loading…" && parent.rows.is_empty())
                || (matches!(parent.kind, PanelKind::PathPicker(_))
                    && parent.picker_entries.is_none());
            self.tools.panel = Some(parent);
            if retry {
                self.reload_tools();
            }
        } else {
            self.close_tools();
        }
    }

    pub(super) fn open_command_menu(&mut self, menu: CommandMenu) {
        if self.navigation_modal_open() || self.navigation_busy() {
            return;
        }
        self.open_tools(PanelKind::Commands);
        if let Some(panel) = &mut self.tools.panel {
            panel.menu = Some(menu);
            panel.title = menu.title().into();
        }
        self.reload_tools();
    }

    pub(super) fn open_tools(&mut self, kind: PanelKind) {
        self.tools.editor_quick_open = false;
        self.cancel_pointer_capture();
        self.cancel_tab_drag();
        self.remember_search_panel();
        self.cancel_tool_read();
        self.cancel_file_index();
        self.tools.history_parents.clear();
        self.session.context_menu = None;
        let title = match &kind {
            PanelKind::Commands => "Commands",
            PanelKind::Files => "Find file · name or path",
            PanelKind::Content => "Search contents",
            PanelKind::Filters => "File filters",
            PanelKind::Settings => "Settings",
            PanelKind::Workspaces => "Workspaces",
            PanelKind::Sessions => "Go to session",
            PanelKind::PathPicker(_) => "Open Folder",
            PanelKind::Git(q) => match q {
                GitQuery::SearchHistory(_) => "Filtered history · / edit filter",
                GitQuery::History(Some(_)) | GitQuery::HistoryPage { path: Some(_), .. } => {
                    "File history"
                }
                GitQuery::History(None) | GitQuery::HistoryPage { path: None, .. } => {
                    "Commit history"
                }
                GitQuery::Commit(_) => "Commit details · Enter file diff",
                GitQuery::Branches => "Branches",
                GitQuery::RemoteBranches => "Remote branches · Filter",
                GitQuery::Integration(_) => "Branch comparison · Enter review action",
                GitQuery::InteractiveRebase(_) => "Interactive rebase · J/K move · Enter review",
                GitQuery::Operations => "Git operations · C conflicts",
                GitQuery::Reflog => "HEAD reflog · Enter review recovery",
                GitQuery::Recover(_) => "Recover commit",
                GitQuery::UndoCommit => "Undo last commit · First parent",
                GitQuery::Summary(_) => "Change summary",
                GitQuery::Stashes => "Stashes",
                GitQuery::StashDiff(_) => "Stash diff · Esc Stashes · PgUp/PgDn Scroll",
                GitQuery::Conflicts => "Conflicts",
                GitQuery::ConflictReview(_) => "Three-way review · Enter edit working file",
                GitQuery::Worktrees => "Worktrees",
                GitQuery::Sync => "Remote synchronization",
                GitQuery::PublishRemotes(_) => "Publish Branch · Choose remote",
                _ => "Git diff",
            },
            PanelKind::Lines(_) => "Diff lines · s Stage line · u Unstage line",
            PanelKind::Prompt(_) => "Input",
            PanelKind::Confirm(_) => "Confirm operation",
            PanelKind::Text => "Details",
        };
        let mut panel = Panel::new(kind, title);
        if let Some(previous) = self.tools.search_sessions.get(self.files.root()) {
            if matches!(panel.kind, PanelKind::Content) {
                panel.input = tui_input::Input::new(previous.content.clone());
                panel.regex = previous.regex;
                panel.match_case = previous.match_case;
                panel.whole_word = previous.whole_word;
            }
        }
        if matches!(panel.kind, PanelKind::Content) {
            panel.update_search_title();
            panel.detail = "Alt+C Match Case · Alt+W Whole Word · Alt+R Regex · Enter jump · max 2,000 matching lines / 2 MiB per file".into();
            self.tools.search_overlays =
                Arc::new(self.editing.workspace_search_overlays(self.files.root()));
        } else {
            self.tools.search_overlays = Arc::default();
        }
        if matches!(panel.kind, PanelKind::Files) {
            panel.detail = "Type a filename or path · separate fragments with spaces · Enter open · empty: open files first · best 2,000 files".into();
        }
        self.tools.panel = Some(panel);
        self.reload_tools();
    }

    fn reload_tools(&mut self) {
        if self
            .tools
            .panel
            .as_ref()
            .is_some_and(|p| matches!(p.kind, PanelKind::PathPicker(_)))
        {
            self.refresh_path_picker();
            return;
        }
        let has_git_repo = self.repo_root().is_some();
        let Some(panel) = &mut self.tools.panel else {
            return;
        };
        if matches!(panel.kind, PanelKind::Settings) {
            panel.rows.clear();
            panel.last_click = None;
        } else if !matches!(panel.kind, PanelKind::Files | PanelKind::Content) {
            panel.rows.clear();
            panel.selected = 0;
            panel.list_offset = 0;
            panel.last_click = None;
            panel.scroll = 0;
        } else {
            // Never allow Enter to activate a hit from a previous query.
            // Search results belong to a single generation; clear the old
            // list immediately while the debounced request is in flight.
            panel.rows.clear();
            panel.selected = 0;
            panel.list_offset = 0;
            panel.last_click = None;
            panel.scroll = 0;
            panel.search_selection_touched = false;
        }
        let kind = panel.kind.clone();
        let query = panel.input.value().to_owned();
        let regex = panel.regex;
        let (match_case, whole_word) = (panel.match_case, panel.whole_word);
        if matches!(kind, PanelKind::Sessions) {
            let query = query.to_lowercase();
            let mut sessions: Vec<_> = self
                .terminals
                .inactive()
                .iter()
                .chain(self.terminals.active.iter())
                .filter_map(|term| {
                    let root = term.workspace_origin()?;
                    let project = root
                        .file_name()
                        .unwrap_or(root.as_os_str())
                        .to_string_lossy();
                    let title = term.display_title();
                    let status = if term.disconnected() {
                        "Disconnected"
                    } else if term.ended.load(Ordering::Acquire) {
                        crate::agent_awareness::Status::Exited.label()
                    } else if term.is_agent() {
                        term.agent_status().label()
                    } else {
                        "Shell"
                    };
                    let group = term.sidebar_group.as_deref().unwrap_or("");
                    let reported = term.reported_title().unwrap_or_default();
                    let attention = if term.is_agent()
                        && matches!(
                            term.agent_status(),
                            crate::agent_awareness::Status::Blocked
                                | crate::agent_awareness::Status::Failed
                                | crate::agent_awareness::Status::Done
                        ) {
                        "attention"
                    } else {
                        ""
                    };
                    let searchable = format!(
                        "{title} {reported} {} {status} {group} {attention} {}",
                        term.name,
                        root.display()
                    )
                    .to_lowercase();
                    if !query
                        .split_whitespace()
                        .all(|word| searchable.contains(word))
                    {
                        return None;
                    }
                    let dynamic_title =
                        term.is_agent().then(|| term.dynamic_task_title()).flatten();
                    let label = match dynamic_title {
                        Some(task_title) => {
                            format!(
                                "[{status}] {title} · {} · {task_title} · {project}",
                                term.name
                            )
                        }
                        None => format!("[{status}] {title} · {} · {project}", term.name),
                    };
                    Some((
                        root.to_path_buf(),
                        term.sidebar_rank.unwrap_or(u64::MAX),
                        term.id,
                        ToolRow {
                            label,
                            value: RowValue::Session(term.id),
                        },
                    ))
                })
                .collect();
            // Stable ordering, independent of status changes and active tab.
            sessions.sort_by(|a, b| (&a.0, a.1, a.2).cmp(&(&b.0, b.1, b.2)));
            panel.rows = sessions.into_iter().map(|(_, _, _, row)| row).collect();
            let root = self.files.root();
            for (index, tab) in self.terminals.saved_tabs(root).iter().enumerate() {
                let action = if tab.runtime_id.is_some() {
                    "Reattach"
                } else {
                    "Relaunch"
                };
                let title = tab.display_name();
                let searchable = format!(
                    "saved {action} {title} {} {} {} {} {}",
                    tab.agent_name.as_deref().unwrap_or(""),
                    tab.label,
                    tab.profile_id.as_deref().unwrap_or(""),
                    tab.sidebar_group.as_deref().unwrap_or(""),
                    root.display()
                )
                .to_lowercase();
                if query
                    .split_whitespace()
                    .all(|word| searchable.contains(word))
                {
                    panel.rows.push(ToolRow {
                        label: format!("[Saved · {action}] {title}"),
                        value: RowValue::SavedSession(root.to_path_buf(), index),
                    });
                }
            }
            panel.message = if panel.rows.is_empty() {
                "No matching sessions".into()
            } else {
                String::new()
            };
            panel.detail = "Search title, profile, group or status (including saved) · Enter open · Esc cancel".into();
            return;
        }
        if matches!(kind, PanelKind::Workspaces) {
            let mut recent = vec![self.files.root().to_path_buf()];
            recent.extend(self.config.recent_workspaces.iter().cloned());
            let query = query.to_ascii_lowercase();
            let mut seen = HashSet::new();
            panel.rows = recent
                .into_iter()
                .filter(|path| seen.insert(path.clone()))
                .filter(|path| path.to_string_lossy().to_ascii_lowercase().contains(&query))
                .map(|path| ToolRow {
                    label: format!(
                        "{}  {}",
                        if path == self.files.root() {
                            "●"
                        } else {
                            " "
                        },
                        path.display()
                    ),
                    value: RowValue::Workspace(path),
                })
                .collect();
            panel.rows.insert(
                0,
                ToolRow {
                    label: "+  Open Folder…".into(),
                    value: RowValue::BrowseWorkspace,
                },
            );
            // A typed recent-workspace query should still open its first match.
            if !query.is_empty() && panel.rows.len() > 1 {
                panel.select_row(1);
            }
            panel.message.clear();
            panel.detail = "Enter open/switch · O browse folders · type to filter".into();
            return;
        }
        if matches!(kind, PanelKind::Settings) {
            panel.rows = vec![
                ToolRow {
                    label: format!(
                        "Tree Sticky Scroll [{}]",
                        if self.config.tree_sticky_scroll {
                            "On"
                        } else {
                            "Off"
                        }
                    ),
                    value: RowValue::Command(Command::TreeStickyScroll),
                },
                ToolRow {
                    label: format!(
                        "Compact Folders [{}]",
                        if self.config.compact_folders {
                            "On"
                        } else {
                            "Off"
                        }
                    ),
                    value: RowValue::Command(Command::CompactFolders),
                },
                ToolRow {
                    label: format!(
                        "Show hidden files [{}]",
                        if self.config.show_hidden_files {
                            "On"
                        } else {
                            "Off"
                        }
                    ),
                    value: RowValue::Command(Command::Hidden),
                },
                ToolRow {
                    label: format!(
                        "Color theme [{}]",
                        self.config.theme.as_deref().unwrap_or("current")
                    ),
                    value: RowValue::Command(Command::CycleTheme),
                },
                ToolRow {
                    label: format!(
                        "Code auto wrap [{}]",
                        if self.config.wrap_code { "On" } else { "Off" }
                    ),
                    value: RowValue::Command(Command::ToggleCodeWrap),
                },
                ToolRow {
                    label: format!(
                        "Focus Overview [{}]",
                        if self.config.show_overview_ruler {
                            "On"
                        } else {
                            "Off"
                        }
                    ),
                    value: RowValue::Command(Command::ToggleOverviewRuler),
                },
                ToolRow {
                    label: format!(
                        "Inline Git blame [{}]",
                        if self.config.git.blame.show_inline {
                            "On"
                        } else {
                            "Off"
                        }
                    ),
                    value: RowValue::Command(Command::ToggleInlineBlame),
                },
                ToolRow {
                    label: format!(
                        "Git Gutter: staged [{}]",
                        if self.config.git.show_staged_gutter {
                            "On"
                        } else {
                            "Off"
                        }
                    ),
                    value: RowValue::Command(Command::ToggleStagedGutter),
                },
                ToolRow {
                    label: format!(
                        "Git Gutter: unstaged [{}]",
                        if self.config.git.show_unstaged_gutter {
                            "On"
                        } else {
                            "Off"
                        }
                    ),
                    value: RowValue::Command(Command::ToggleUnstagedGutter),
                },
                ToolRow {
                    label: format!(
                        "{} [{}]",
                        self.config.ui_language.pick(
                            "Agent UI language",
                            "Agent 界面语言",
                            "Agent 表示言語",
                            "Langue de l’interface Agent"
                        ),
                        self.config.ui_language.label()
                    ),
                    value: RowValue::Command(Command::CycleAgentUiLanguage),
                },
                ToolRow {
                    label: format!(
                        "{} [{}]",
                        self.config.ui_language.pick(
                            "Agent reply language",
                            "Agent 回答语言",
                            "Agent の回答言語",
                            "Langue des réponses Agent"
                        ),
                        self.config.terminal.agent_response_language.label()
                    ),
                    value: RowValue::Command(Command::CycleAgentReplyLanguage),
                },
                ToolRow {
                    label: format!(
                        "{} [{}]",
                        self.config.ui_language.pick(
                            "Default Agent",
                            "默认 Agent",
                            "既定 Agent",
                            "Agent par défaut"
                        ),
                        self.config
                            .terminal
                            .default_agent_profile
                            .as_deref()
                            .unwrap_or("Not set")
                    ),
                    value: RowValue::Command(Command::SelectDefaultAgent),
                },
                ToolRow {
                    label: "Configure Agent / Shell profiles… [Open]".into(),
                    value: RowValue::Command(Command::ConfigureProfiles),
                },
                ToolRow {
                    label: format!(
                        "Keep sessions in background [{}]",
                        if cfg!(unix) {
                            self.config.terminal_persistence.label()
                        } else {
                            "Unavailable"
                        }
                    ),
                    value: RowValue::Command(Command::CycleTerminalPersistence),
                },
                ToolRow {
                    label: format!(
                        "Terminal restore [{}]",
                        self.config.terminal_restore.label()
                    ),
                    value: RowValue::Command(Command::CycleTerminalRestore),
                },
                ToolRow {
                    label: format!(
                        "Terminal history [{}]",
                        if self.config.terminal_history {
                            "On"
                        } else {
                            "Off"
                        }
                    ),
                    value: RowValue::Command(Command::ToggleTerminalHistory),
                },
                ToolRow {
                    label: format!(
                        "Confirm exit [{}]",
                        if self.config.confirm_exit {
                            "On"
                        } else {
                            "Off"
                        }
                    ),
                    value: RowValue::Command(Command::ToggleConfirmExit),
                },
                ToolRow {
                    label: format!(
                        "Confirm session close [{}]",
                        if self.config.confirm_session_close {
                            "On"
                        } else {
                            "Off"
                        }
                    ),
                    value: RowValue::Command(Command::ToggleConfirmSessionClose),
                },
                ToolRow {
                    label: format!(
                        "Live session limit [{}]",
                        self.config.max_live_sessions.clamp(1, 64)
                    ),
                    value: RowValue::Command(Command::CycleLiveSessionLimit),
                },
                ToolRow {
                    label: "Keyboard shortcuts [F4]".into(),
                    value: RowValue::Command(Command::ShortcutSettings),
                },
                ToolRow {
                    label: format!(
                        "Git file view [{}]",
                        if self.config.history_flat_files {
                            "Flat"
                        } else {
                            "Tree"
                        }
                    ),
                    value: RowValue::Command(Command::HistoryFileView),
                },
            ];
            panel.rows.push(ToolRow {
                label: "Add custom Agent… [Open]".into(),
                value: RowValue::Command(Command::AddAgent),
            });
            for (id, profile) in &self.config.terminal.profiles {
                if profile.agent == Some(true) {
                    panel.rows.push(ToolRow {
                        label: format!(
                            "Edit Agent · {} [{}]",
                            profile.name.as_deref().unwrap_or(id),
                            id
                        ),
                        value: RowValue::AgentProfile(id.clone()),
                    });
                }
            }
            panel.detail = "DISPLAY & NAVIGATION\nFocus Overview shows Git changes, search matches and viewport position; click to jump.\nTree Sticky Scroll pins parent folders while scrolling.\nCompact Folders joins loaded unbranched directory chains.\nShow hidden files displays dotfiles in Files.\n\nTERMINAL RESTORE\nAuto: restore saved shells when explicitly entering Agent. Ask: choose saved tabs. Manual: new shell; restore via profile menu. Never replay commands.\n\nKEYBOARD\nF4 opens searchable keyboard shortcuts.\n\nSettings save to ~/.forge/config.toml (or FORGE_HOME). Enter or Space to toggle; Esc closes.".into();
            return;
        }
        if matches!(kind, PanelKind::Commands | PanelKind::Filters) {
            panel.rows = COMMANDS
                .iter()
                // Commands that require a Git repository must not appear as
                // executable actions in an unrelated plain directory.
                .filter(|(c, _)| {
                    has_git_repo
                        || !matches!(
                            c,
                            Command::Stage
                                | Command::Unstage
                                | Command::Lines
                                | Command::FileHistory
                                | Command::History
                                | Command::Graph
                                | Command::Branches
                                | Command::RemoteBranches
                                | Command::GitOperations
                                | Command::Reflog
                                | Command::UndoCommit
                                | Command::ChangeSummary
                                | Command::Stashes
                                | Command::Conflicts
                                | Command::Amend
                                | Command::Sync
                                | Command::Fetch
                                | Command::Worktrees
                                | Command::Discard
                                | Command::AbortMerge
                                | Command::AbortCherryPick
                                | Command::AbortRevert
                                | Command::ContinueCherryPick
                                | Command::ContinueRevert
                        )
                })
                .filter(|(c, _)| {
                    self.session.activity == ActivityTab::Git
                        || !matches!(c, Command::Stage | Command::Unstage | Command::Lines)
                })
                .filter(|(c, _)| {
                    !matches!(kind, PanelKind::Filters)
                        || matches!(
                            c,
                            Command::All
                                | Command::Modified
                                | Command::Untracked
                                | Command::Extension
                                | Command::Hidden
                                | Command::Exclusions
                        )
                })
                .filter(|(command, _)| {
                    let is_editor_cmd = matches!(
                        command,
                        Command::EditorSave
                            | Command::EditorUndo
                            | Command::EditorRedo
                            | Command::EditorFind
                            | Command::EditorReplace
                            | Command::EditorGotoLine
                            | Command::EditorClose
                    );
                    if is_editor_cmd {
                        return self.editing.active();
                    }
                    if self.editing.active()
                        && panel.menu == Some(CommandMenu::Edit)
                        && matches!(
                            command,
                            Command::EditText
                                | Command::Mark
                                | Command::MarkAll
                                | Command::ClearMarks
                        )
                    {
                        return false;
                    }
                    true
                })
                .filter(|(command, _)| panel.menu.is_none_or(|menu| menu.contains(*command)))
                .filter(|(_, label)| label.to_lowercase().contains(&query.to_lowercase()))
                .map(|(c, label)| ToolRow {
                    label: if matches!(c, Command::TreeStickyScroll) {
                        format!(
                            "View: Tree Sticky Scroll [{}] · toggle",
                            if self.config.tree_sticky_scroll {
                                "On"
                            } else {
                                "Off"
                            }
                        )
                    } else if matches!(c, Command::CompactFolders) {
                        format!(
                            "View: Compact Folders [{}] · toggle",
                            if self.config.compact_folders {
                                "On"
                            } else {
                                "Off"
                            }
                        )
                    } else if matches!(c, Command::HistoryFileView) {
                        format!(
                            "View: Git files [{}] · toggle Tree / Flat",
                            if self.config.history_flat_files {
                                "Flat"
                            } else {
                                "Tree"
                            }
                        )
                    } else {
                        self.keys.command_label(label)
                    },
                    value: RowValue::Command(*c),
                })
                .collect();
            panel.message = if panel.rows.is_empty() {
                if !has_git_repo {
                    "No matching commands · Git operations need a repository".into()
                } else {
                    "No matching commands".into()
                }
            } else {
                String::new()
            };
            panel.detail = if self.tools.marks.is_empty() {
                String::new()
            } else {
                format!("{} selected", self.tools.marks.len())
            };
            return;
        }
        if let PanelKind::Lines(diff) = kind {
            panel.rows = diff
                .lines
                .iter()
                .enumerate()
                .filter(|(_, l)| {
                    matches!(
                        l.kind,
                        forge_git::DiffLineKind::Add | forge_git::DiffLineKind::Delete
                    )
                })
                .map(|(i, l)| ToolRow {
                    label: format!("{:>5} {}", i + 1, l.text),
                    value: RowValue::Line(i),
                })
                .collect();
            panel.detail = format!(
                "{} · {} · one changed line per operation; all other edits are preserved",
                diff.path,
                diff.side.label()
            );
            return;
        }
        let is_search = matches!(kind, PanelKind::Files | PanelKind::Content);
        let root = if is_search {
            self.files.root().to_path_buf()
        } else {
            self.repo_root()
                .unwrap_or_else(|| self.files.root().to_path_buf())
        };
        let git = self.services.git;
        let mut options = self.search_options(matches!(kind, PanelKind::Content), regex);
        options.match_case = match_case;
        options.whole_word = whole_word;
        self.cancel_tool_read();
        let mut matcher_slot = None;
        if matches!(kind, PanelKind::Content) {
            self.clear_search_context();
            let panel = self.tools.panel.as_mut().unwrap();
            panel.matcher = None;
            panel.pending_matcher = None;
            if query.is_empty() {
                panel.message = "Type text to search this workspace".into();
                panel.detail = "Alt+C Match Case · Alt+W Whole Word · Alt+R Regex · max 2,000 matching lines / 2 MiB per file".into();
                return;
            }
            let slot = Arc::new(std::sync::OnceLock::new());
            panel.pending_matcher = Some(slot.clone());
            matcher_slot = Some(slot);
        }
        let overlays = self.tools.search_overlays.clone();
        let preferred =
            if matches!(kind, PanelKind::Files) && query.trim().is_empty() {
                self.active_editor_path()
                    .map(Path::to_owned)
                    .into_iter()
                    .chain(self.workspace_tabs.tabs().iter().rev().filter_map(
                        |t| match &t.content {
                            crate::workspace_tabs::TabContent::File(path) => Some(path.clone()),
                            _ => None,
                        },
                    ))
                    .collect::<Vec<_>>()
            } else {
                Vec::new()
            };
        let generation = self.tools.search_generation;
        let index = if matches!(kind, PanelKind::Files) {
            if let Some(index) = self
                .tools
                .file_index
                .as_ref()
                .filter(|i| i.matches(&root, &options))
            {
                Some(index.clone())
            } else {
                let key = (root.clone(), options.clone());
                if self.tools.index_key.as_ref() != Some(&key) {
                    self.cancel_file_index();
                    self.tools.file_index = None;
                    let flag = Arc::new(AtomicBool::new(false));
                    self.tools.index_cancel = Some(flag.clone());
                    self.tools.index_key = Some(key);
                    let root = root.clone();
                    let options = options.clone();
                    self.tools.pending_index = Some(self.services.jobs.spawn(
                        JobPriority::High,
                        Some("tools:index".into()),
                        async move {
                            tokio::task::spawn_blocking(move || {
                                FileIndex::build(&root, &options, &flag).map(Arc::new)
                            })
                            .await?
                        },
                    ));
                }
                self.tools.panel.as_mut().unwrap().message = "Searching… indexing files".into();
                return;
            }
        } else {
            None
        };
        let cancel = Arc::new(AtomicBool::new(false));
        if let Some(flag) = self.tools.cancel.replace(cancel.clone()) {
            flag.store(true, Ordering::Relaxed);
        }
        if !is_search && !matches!(kind, PanelKind::Git(_)) {
            return;
        }
        if let Some(panel) = &mut self.tools.panel {
            panel.message = if is_search {
                "Searching…"
            } else {
                "Loading…"
            }
            .into();
        }
        let (hit_tx, hit_rx) = std::sync::mpsc::sync_channel(2000);
        self.tools.search_hits = is_search.then_some(Mutex::new(hit_rx));
        self.tools.streamed = false;
        let wake = self.services.jobs.completion_notifier();
        self.tools.pending_read = Some(self.services.jobs.spawn(JobPriority::High, Some("tools:read".into()), async move {
            if is_search {
                // Trailing-edge debounce for both filename and content searches.
                // The scheduler cancels the previous generation whenever the input
                // changes, so only the most recent non-empty query reaches a worker.
                // Empty queries render immediately (including the initial file list).
                if !query.is_empty() {
                    tokio::time::sleep(Duration::from_millis(if index.is_some() { 20 } else { 100 })).await;
                }
                let search_root=root.clone();
                let index_detail = index.as_ref().map(|index| {
                    let mut detail = String::new();
                    if index.truncated { detail.push_str(" · index capped at 100,000 paths / 32 MiB; narrow workspace to search remaining files"); }
                    if index.skipped > 0 { detail.push_str(&format!(" · {} unreadable paths skipped", index.skipped)); }
                    detail
                }).unwrap_or_default();
                let hits = tokio::task::spawn_blocking(move || {
                    if let Some(index) = index { return Ok(index.query_with_preferred(&query, &preferred, &cancel)); }
                    let matcher = Arc::new(forge_fs::workspace::ContentMatcher::with_options(&query, &options).map_err(|e|
                        anyhow::anyhow!("Invalid expression: {}", e.to_string().lines().last().unwrap_or("invalid pattern")))?);
                    if let Some(slot) = matcher_slot { let _ = slot.set(matcher.clone()); }
                    let mut_count = std::sync::atomic::AtomicUsize::new(0);
                    forge_fs::workspace::search_stream_with_matcher(&search_root, &options, &overlays, &cancel, &matcher, |hit| {
                        let _ = hit_tx.try_send((generation, hit.clone()));
                        if mut_count.fetch_add(1, Ordering::Relaxed).is_multiple_of(64) { wake.notify_one(); }
                    })
                }).await??;
                let count = hits.len();
                let detail = if matches!(kind, PanelKind::Files) {
                    format!("{count} matching files · Enter open · max 2,000 results{index_detail}")
                } else {
                    let file_count = hits.iter().map(|h| &h.path).collect::<HashSet<_>>().len();
                    let cap = if count == 2000 { " · limit reached; narrow your query" } else { "" };
                    format!("{count} matching lines in {file_count} files{cap} · max 2,000 lines / 2 MiB per file{index_detail}")
                };
                Ok(ReadReply { generation: Some(generation), history_has_older: false,
                    rows: hits.into_iter().map(|h| search_row(&root, h)).collect(), detail })
            } else if let PanelKind::Git(q) = kind {
                let (items, detail, history_has_older) = if let Some(search) = q.history() {
                    let (items, older) = git.write.history_page(&root, &search).await?;
                    let detail = search.description(items.len(), older);
                    (items, detail, older)
                } else {
                    let filter_remotes = matches!(q, GitQuery::RemoteBranches);
                    let (mut items, detail) = git.write.query(&root,q).await?;
                    if filter_remotes && !query.is_empty() {
                        let filter = query.to_lowercase();
                        items.retain(|item| item.id.to_lowercase().contains(&filter));
                    }
                    (items, detail, false)
                };
                Ok(ReadReply { generation: None, history_has_older, rows: items.into_iter().map(|item| ToolRow { label: item.label.clone(), value: RowValue::Git(item) }).collect(), detail })
            } else { unreachable!() }
        }));
    }

    pub(super) fn prompt(
        &mut self,
        action: PromptAction,
        title: &str,
        value: String,
        detail: &str,
    ) {
        // Any panel opening a child prompt must be preserved. Explicitly
        // enumerating parent kinds used to drop navigation history for
        // Workspaces and new workflows, making Esc close every dialog.
        self.open_history_child(PanelKind::Prompt(action));
        if let Some(panel) = &mut self.tools.panel {
            panel.title = title.into();
            panel.input = tui_input::Input::new(value);
            panel.detail = detail.into();
        }
    }

    pub(super) fn request_exit(&mut self) {
        if !self.request_editor_exit() {
            return;
        }
        if self.write_busy() {
            return;
        }
        self.cancel_pointer_capture();
        if self.config.confirm_exit {
            if self.editing.in_preview {
                self.session.focus = PaneFocus::List;
            }
            let (keep, stop) = self
                .terminals
                .active
                .iter()
                .chain(self.terminals.inactive().iter())
                .filter(|t| !t.ended.load(std::sync::atomic::Ordering::Acquire))
                .fold((0usize, 0usize), |(keep, stop), t| {
                    if t.persistent_id().is_some() {
                        (keep + 1, stop)
                    } else {
                        (keep, stop + 1)
                    }
                });
            let detail = match (keep, stop) {
                (0,0) => "Close Forge?".into(),
                (keep,0) => format!("Close Forge? {keep} live session(s) will keep running in the background. Reopen Agent to reconnect."),
                (0,stop) => format!("Close Forge? {stop} live terminal session(s) will be stopped. Running agents or commands may be interrupted."),
                (keep,stop) => format!("Close Forge? {keep} session(s) will keep running in the background; {stop} local session(s) will stop."),
            };
            self.confirm(Operation::Quit, detail, None);
        } else {
            self.session.should_quit = true;
        }
    }

    pub(super) fn confirm(
        &mut self,
        operation: Operation,
        detail: String,
        after: Option<PanelKind>,
    ) {
        // Confirmation is always a child of the page (or prompt) that
        // requested it. On Esc, restore that exact page and its draft.
        let title = if matches!(&operation, Operation::Quit) {
            "Exit Forge"
        } else if matches!(&operation, Operation::FinishRestart { .. }) {
            "Confirm replacement"
        } else if matches!(&operation, Operation::RestartSession(_)) {
            "Restart session"
        } else if matches!(&operation, Operation::CloseSessionGroup(_)) {
            "Close group"
        } else if matches!(
            &operation,
            Operation::CloseSession(_) | Operation::CloseRetainedSession { .. }
        ) {
            "Close session"
        } else if matches!(
            &operation,
            Operation::Git(
                GitAction::Discard(_)
                    | GitAction::RevertWorktree { .. }
                    | GitAction::RevertStaged(_)
            )
        ) {
            "Revert changes"
        } else if matches!(&operation, Operation::Files(FileOperation::Trash(_))) {
            "Move to trash"
        } else if matches!(&operation, Operation::Files(FileOperation::Delete(_))) {
            "Delete items"
        } else {
            "Confirm"
        };
        self.open_history_child(PanelKind::Confirm(operation));
        self.tools.after = after;
        if let Some(panel) = &mut self.tools.panel {
            panel.title = title.into();
            panel.detail = detail;
            panel.message.clear(); // Shared dialog renders both actions.
        }
    }

    pub(super) fn poll_tools(&mut self) {
        self.poll_path_picker();
        if let Some(panel) = self.tools.panel.as_mut() {
            panel.adopt_search_matcher();
        }
        self.request_search_context();
        if let Some((_, result)) =
            pending_request::take_ready(&mut self.tools.pending_context, JobHandle::try_join)
        {
            self.tools.content_context = Some(match result {
                Ok(Ok(context)) => Ok(context),
                Ok(Err(error)) => Err(format!("Context unavailable: {error}")),
                Err(error) => Err(format!("Context job failed: {error}")),
            });
        }
        if let Some((_, result)) =
            pending_request::take_ready(&mut self.tools.pending_index, JobHandle::try_join)
        {
            self.tools.index_key = None;
            self.tools.index_cancel = None;
            match result {
                Ok(Ok(index)) => {
                    self.tools.file_index = Some(index);
                    if self
                        .tools
                        .panel
                        .as_ref()
                        .is_some_and(|p| matches!(p.kind, PanelKind::Files))
                    {
                        self.reload_tools();
                    }
                }
                Ok(Err(error)) => {
                    if let Some(panel) = &mut self.tools.panel {
                        panel.message = format!("Failed: {error}");
                    }
                }
                _ => {}
            }
        }
        if let Some(receiver) = &self.tools.search_hits {
            let rows: Vec<_> = receiver
                .lock()
                .unwrap()
                .try_iter()
                .filter(|(generation, _)| *generation == self.tools.search_generation)
                .map(|(_, hit)| search_row(self.files.root(), hit))
                .collect();
            if !rows.is_empty() {
                if let Some(panel) = &mut self.tools.panel {
                    // The worker may publish after this poll tick began.
                    panel.adopt_search_matcher();
                    if !self.tools.streamed {
                        panel.replace_rows(rows);
                        if matches!(panel.kind, PanelKind::Content)
                            && !panel.search_selection_touched
                        {
                            // Never inherit the old query's selected row.
                            panel.selected = 0;
                            panel.list_offset = 0;
                            panel.scroll = 0;
                        }
                        self.tools.streamed = true;
                    } else {
                        panel.rows.extend(rows);
                    }
                    panel.message = format!("Searching… {} results", panel.rows.len());
                }
            }
        }
        if let Some((_, result)) =
            pending_request::take_ready(&mut self.tools.pending_read, JobHandle::try_join)
        {
            self.tools.search_hits = None;
            if let Some(panel) = &mut self.tools.panel {
                match result {
                    Ok(Ok(reply))
                        if reply
                            .generation
                            .is_none_or(|g| g == self.tools.search_generation) =>
                    {
                        panel.adopt_search_matcher();
                        panel.history_has_older = reply.history_has_older;
                        let first_load = panel.rows.is_empty();
                        panel.replace_rows(reply.rows);
                        // A branch manager should open on the checked-out
                        // branch, not the first alphabetically sorted branch.
                        // Don't steal selection on later background refreshes.
                        if first_load && matches!(panel.kind, PanelKind::Git(GitQuery::Branches)) {
                            if let Some(index) = panel.rows.iter().position(|row|
                                matches!(&row.value, RowValue::Git(item) if item.id == self.scm.branch)
                            ) {
                                panel.select_row(index);
                            }
                        }
                        if matches!(panel.kind, PanelKind::Content)
                            && !panel.search_selection_touched
                        {
                            // Parallel hits arrive unordered. The final result
                            // list is sorted: default to its true first row,
                            // not the first hit that happened to arrive.
                            panel.selected = 0;
                            panel.list_offset = 0;
                            panel.scroll = 0;
                        }
                        panel.detail = reply.detail;
                        if matches!(panel.kind, PanelKind::Git(GitQuery::Stashes)) {
                            // Title remains readable in 40-column terminals;
                            // actions live in the scrollable help/detail area.
                            panel.detail = format!(
                                "Enter View Diff  ·  A Save
                                 a Apply  ·  I Restore staged
                                 p Pop  ·  X Drop

{}",
                                panel.detail
                            );
                        }
                        panel.message = if let PanelKind::Git(GitQuery::SearchHistory(search)) =
                            &panel.kind
                        {
                            format!("Filter: {} · / edit", search.input())
                        } else if matches!(
                            panel.kind,
                            PanelKind::Git(GitQuery::InteractiveRebase(_))
                        ) {
                            "p pick · f fixup · s squash · d drop · J/K move · Enter review".into()
                        } else if matches!(panel.kind, PanelKind::Git(GitQuery::Sync)) {
                            "F Fetch · p Pull · P Push / Publish · I Compare upstream · O Operations".into()
                        } else if matches!(panel.kind, PanelKind::Git(GitQuery::PublishRemotes(_)))
                            && panel.rows.is_empty()
                        {
                            "No remotes configured · add a Git remote before publishing".into()
                        } else if matches!(
                            panel.kind,
                            PanelKind::Git(
                                GitQuery::Summary(_)
                                    | GitQuery::ConflictReview(_)
                                    | GitQuery::Operations
                                    | GitQuery::Integration(_)
                                    | GitQuery::Recover(_)
                                    | GitQuery::UndoCommit
                            )
                        ) {
                            "Ctrl+PgUp/PgDn scroll details · Esc back".into()
                        } else if panel.rows.is_empty() {
                            "No results · read details below".into()
                        } else {
                            String::new()
                        };
                        if matches!(panel.kind, PanelKind::Git(GitQuery::Sync)) {
                            self.tools.sync =
                                panel.detail.lines().next().unwrap_or_default().into();
                            panel.detail.push_str(&format!(
                                "\nLast session fetch: {}\nLast Pull/Push: {}",
                                self.tools.last_fetch, self.tools.remote_result
                            ));
                        }
                    }
                    Ok(Err(e)) => {
                        let error = e.to_string();
                        if matches!(panel.kind, PanelKind::Content)
                            && error.starts_with("Invalid expression:")
                        {
                            panel.message = error;
                            panel.detail =
                                "Edit the expression, or Alt+R to search literally".into();
                            panel.pending_matcher = None;
                        } else {
                            panel.message = format!("Failed: {e}");
                        }
                    }
                    _ => {}
                }
            }
        }
        self.request_search_context();
        if let Some((task, result)) =
            pending_request::take_ready(&mut self.tools.pending_task, |task| task.handle.try_join())
        {
            let discard_path = self.tools.pending_discard_path.take();
            let was_cut = std::mem::take(&mut self.tools.paste_in_progress);
            if was_cut {
                if let Some(clipboard) = &mut self.tools.file_clipboard {
                    clipboard
                        .paths
                        .retain(|p| std::fs::symlink_metadata(p).is_ok());
                    if clipboard.paths.is_empty() {
                        self.tools.file_clipboard = None;
                    }
                }
            }
            let show_completion = self
                .tools
                .panel
                .as_ref()
                .is_some_and(|p| p.title == "Working");
            // A stopped merge/rebase can have written files, refs and the
            // index even though Git returned a non-zero exit status.
            if task.git_plan {
                self.on_workspace_change(workspace_changes::WorkspaceChange::WorktreeWrite);
                self.request_sync_status();
            }
            match result {
                Ok(Ok(message)) => {
                    if message.starts_with("Fetch completed:") {
                        self.tools.last_fetch = message.clone();
                    }
                    if message.starts_with("Published ") {
                        self.tools.remote_result = message.clone();
                        self.request_sync_status();
                    }
                    self.tools.marks.clear();
                    if !task.git_plan {
                        self.on_workspace_change(workspace_changes::WorkspaceChange::ToolWrite);
                    }
                    if let Some(path) = discard_path {
                        if self
                            .preview_state
                            .preview
                            .as_ref()
                            .is_some_and(|p| p.path == path)
                        {
                            self.reset_inline_diff();
                            self.refresh_preview_if_affected(&[path]);
                        }
                    }
                    if show_completion {
                        if let Some(kind) = task.after {
                            self.open_tools(kind);
                            if let Some(p) = &mut self.tools.panel {
                                p.message = message.clone();
                            }
                        } else {
                            self.close_tools();
                        }
                    }
                    self.notify(
                        forge_ui::ToastLevel::Success,
                        "Operation completed",
                        message.clone(),
                    );
                    self.session.write_status = Some(message);
                }
                Ok(Err(e)) => {
                    let message = format!("Failed: {e}");
                    if matches!(task.after, Some(PanelKind::Git(GitQuery::Sync))) {
                        self.tools.last_fetch = message.clone();
                    }
                    if show_completion {
                        if task.git_plan {
                            self.open_tools(PanelKind::Git(GitQuery::Operations));
                        } else {
                            self.close_tools();
                        }
                    }
                    self.session.status = message.clone();
                    self.session.write_status = Some(message.clone());
                    self.notify(forge_ui::ToastLevel::Error, "Operation failed", message);
                    if !task.git_plan {
                        self.request_status();
                    }
                }
                _ => {}
            }
        }
        if let Some((_, Ok(Ok(summary)))) =
            pending_request::take_ready(&mut self.tools.pending_sync, JobHandle::try_join)
        {
            self.tools.sync = summary;
        }
    }

    pub(super) fn request_sync_status(&mut self) {
        let Some(repo) = self.repo_root() else {
            return;
        };
        let git = self.services.git;
        self.tools.pending_sync = Some(self.services.jobs.spawn(
            JobPriority::Normal,
            Some("tools:sync".into()),
            async move {
                let (_, detail) = git.write.query(&repo, GitQuery::Sync).await?;
                Ok(detail
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .trim_start_matches("## ")
                    .into())
            },
        ));
    }

    pub(super) fn open_editor(&mut self, path: Option<PathBuf>, line: usize) {
        if self.write_busy() {
            return;
        }
        if let Some(path) = path.filter(|p| !p.is_dir()) {
            self.tools.editor = Some(EditorRequest { path, line });
        } else {
            self.session.status = "Select a file to edit".into();
        }
    }

    pub(super) fn handle_tools_mouse(&mut self, mouse: MouseEvent) {
        if self.handle_path_picker_mouse(mouse) {
            return;
        }
        let Some(panel) = &mut self.tools.panel else {
            return;
        };
        let location = ratatui::layout::Position::new(mouse.column, mouse.row);
        // Form buttons share the exact keyboard confirmation/cancellation
        // path, including history return and deferred-operation cleanup.
        if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left))
            && matches!(panel.kind, PanelKind::Prompt(_) | PanelKind::Confirm(_))
        {
            let action = if panel.form_submit.contains(location) {
                Some(KeyCode::Enter)
            } else if panel.form_cancel.contains(location) {
                Some(KeyCode::Esc)
            } else {
                None
            };
            if let Some(key) = action {
                self.handle_tools_key(KeyEvent::new(key, KeyModifiers::NONE));
            }
            return;
        }
        let is_dropdown = panel.is_menu_dropdown();
        let active_menu = panel.menu;
        let in_panel = panel.area.contains(location);
        let in_list = panel.list_area.contains(location);
        if is_dropdown {
            if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
                if let Some(menu) = self.menu_hits.action_at(mouse.column, mouse.row) {
                    if Some(menu) == active_menu {
                        self.close_tools();
                    } else {
                        self.open_command_menu(menu);
                    }
                    return;
                }
                if !in_panel {
                    self.close_tools();
                    return;
                }
            } else if matches!(mouse.kind, MouseEventKind::Moved) {
                if let Some(menu) = self.menu_hits.action_at(mouse.column, mouse.row) {
                    if menu.is_dropdown() && Some(menu) != active_menu {
                        self.open_command_menu(menu);
                    }
                    return;
                }
                if in_list {
                    let index = (mouse.row - panel.list_area.y) as usize + panel.list_offset;
                    if index < panel.rows.len() {
                        panel.selected = index;
                    }
                }
                return;
            }
        }
        let previous_selected = panel.selected;
        let mut activate: Option<(PanelKind, RowValue)> = None;
        match mouse.kind {
            MouseEventKind::ScrollDown | MouseEventKind::ScrollUp => {
                let delta = if matches!(mouse.kind, MouseEventKind::ScrollDown) {
                    3
                } else {
                    -3
                };
                if in_list {
                    // A wheel gesture scrolls the hovered list without
                    // silently changing the selected row or its detail.
                    panel.scroll_rows(delta);
                } else {
                    panel.scroll = panel
                        .scroll
                        .saturating_add_signed(delta)
                        .min(panel.scroll_limit);
                }
                return;
            }
            MouseEventKind::Down(MouseButton::Left) if in_list => {
                let index = (mouse.row - panel.list_area.y) as usize + panel.list_offset;
                if index < panel.rows.len() {
                    let now = std::time::Instant::now();
                    let is_double_click = panel.last_click.is_some_and(|(old, when)| {
                        old == index && now.duration_since(when) <= Duration::from_millis(450)
                    });
                    panel.selected = index;
                    // Single-click Settings rows toggle immediately (the
                    // existing behavior). No second toggle on double click.
                    let single_click = matches!(panel.kind, PanelKind::Settings) || is_dropdown;
                    if single_click || is_double_click {
                        activate = Some((panel.kind.clone(), panel.rows[index].value.clone()));
                        panel.last_click = None;
                    } else {
                        panel.last_click = Some((index, now));
                    }
                }
            }
            _ => return,
        }
        if let Some(panel) = &mut self.tools.panel {
            if panel.selected != previous_selected {
                if matches!(panel.kind, PanelKind::Content) {
                    panel.search_selection_touched = true;
                }
                panel.scroll = 0;
            }
        }
        if let Some((kind, value)) = activate {
            self.activate_tool_row(kind, value);
        } else {
            self.request_search_context();
        }
    }

    fn clear_search_context(&mut self) {
        self.tools.clear_search_context(&self.services.jobs);
    }

    fn request_search_context(&mut self) {
        let path = self.tools.panel.as_ref().and_then(|panel| {
            if !matches!(panel.kind, PanelKind::Content) {
                return None;
            }
            panel
                .rows
                .get(panel.selected)?
                .value
                .file_target()
                .map(|(p, _)| p.to_owned())
        });
        if path == self.tools.context_path {
            return;
        }
        self.clear_search_context();
        let Some(path) = path else {
            return;
        };
        self.tools.context_path = Some(path.clone());
        let cancel = Arc::new(AtomicBool::new(false));
        self.tools.context_cancel = Some(cancel.clone());
        let overlays = self.tools.search_overlays.clone();
        self.tools.pending_context = Some(self.services.jobs.spawn(
            JobPriority::High,
            Some("tools:context".into()),
            async move {
                tokio::task::spawn_blocking(move || match overlays.get(&path) {
                    Some(text) => forge_fs::workspace::ContentContext::from_text(text, &cancel),
                    None => forge_fs::workspace::ContentContext::load(&path, &cancel),
                })
                .await?
            },
        ));
    }
}

#[cfg(test)]
mod menu_tests {
    use super::*;
    #[test]
    fn menu_categories_reuse_existing_commands() {
        assert!(CommandMenu::File.contains(Command::NewFile));
        assert!(CommandMenu::Edit.contains(Command::EditText));
        assert!(CommandMenu::View.contains(Command::Settings));
        assert!(CommandMenu::Go.contains(Command::FindFile));
        assert!(CommandMenu::Help.contains(Command::ShortcutSettings));
        assert!(!CommandMenu::Help.contains(Command::Delete));
        assert!(!CommandMenu::File.contains(Command::Stage));
    }
}
