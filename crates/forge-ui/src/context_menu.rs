//! Floating right-click context menu.

use std::path::PathBuf;

use forge_theme::Theme;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph};
use ratatui::Frame;

use crate::staging::StagingColumn;
use crate::style::rgb;

/// Action ids emitted when the user confirms a menu item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ContextAction {
    ShellProfile(usize),
    ShowSavedTerminals,
    RestoreTerminal(usize),
    ForgetSavedTerminal(usize),
    CloseRetainedTerminal(usize),
    DiscardSavedTerminals,
    NewTerminalWithoutRestore,
    ShellDefaultMenu,
    AgentDefaultMenu,
    ClearDefaultAgent,
    ExplainHunk,
    AddAgent,
    ShellConfigure,
    ShellLoading,
    RenameSession,
    ResetSessionTitle,
    CloseSession,
    ReconnectSession,
    DuplicateSession,
    SessionDetails,
    AgentLearningToggle,
    AgentLearningFeedback,
    AgentTraining,
    TrainingProfile,
    TrainingProgress,
    TrainingCoverage,
    TrainingGate,
    TrainingScore,
    TrainingRefresh,
    TrainingReminders,
    TrainCandidate,
    AgentLearningLabel(usize),
    SessionInfoLine(usize),
    RestartSession,
    SessionGroup,
    UngroupSession,
    RenameSessionGroup,
    EditGroupContext,
    BindGroupContext,
    ToggleSessionGroup,
    NewShellInGroup,
    NewAgentInGroup,
    MoveGroupUp,
    MoveGroupDown,
    DissolveSessionGroup,
    PruneExitedSessions,
    CloseSessionGroup,
    NewSessionGroup,
    CreateEmptyGroup,
    GroupDestination(usize),
    HistoryTree,
    HistoryFlat,
    Open,
    OpenFile,
    OpenTerminalHere,
    OpenTerminalLocation,
    DiscardChanges,
    DiscardAllChanges,
    StageAllChanges,
    UnstageAllChanges,
    StashUnstagedChanges,
    StashAllChanges,
    Preview,
    Stage,
    Unstage,
    StageFolder,
    UnstageFolder,
    Diff,
    Commit,
    CopyPath,
    Push,
    Pull,
    SyncRemote,
    FetchRemote,
    RemoteStatus,
    StageHunk,
    UnstageHunk,
    NewFile,
    NewDirectory,
    Rename,
    Copy,
    Move,
    CopyFiles,
    CutFiles,
    PasteFiles,
    TrashFiles,
    DeleteFile,
    DeleteDirectory,
    EditText,
    ExternalEditor,
}

impl ContextAction {
    pub fn label(self) -> &'static str {
        match self {
            Self::ShellProfile(_) => "Shell",
            Self::ShowSavedTerminals => "Restore saved terminals…",
            Self::RestoreTerminal(_) => "Restore terminal",
            Self::ForgetSavedTerminal(_) => "Forget launch record…",
            Self::CloseRetainedTerminal(_) => "Close session…",
            Self::DiscardSavedTerminals => "Forget saved launch records",
            Self::NewTerminalWithoutRestore => "New shell",
            Self::ShellDefaultMenu => "Select Default Profile…",
            Self::AgentDefaultMenu => "Select Default Agent…",
            Self::ClearDefaultAgent => "No default agent",
            Self::ExplainHunk => "Explain this change with Agent",
            Self::AddAgent => "Add custom Agent…",
            Self::ShellConfigure => "Configure Profiles…",
            Self::ShellLoading => "Discovering shells…",
            Self::RenameSession => "Rename session…",
            Self::ResetSessionTitle => "Use automatic title",
            Self::CloseSession => "Close session…",
            Self::ReconnectSession => "Reconnect original session",
            Self::DuplicateSession => "Duplicate session",
            Self::SessionDetails => "Session details…",
            Self::AgentLearningToggle => "Enable local learning",
            Self::AgentLearningFeedback => "Correct latest state…",
            Self::AgentTraining => "Model training…",
            Self::TrainingProfile => "Manual training",
            Self::TrainingProgress => "Checking samples…",
            Self::TrainingCoverage => "Session coverage",
            Self::TrainingGate => "Manual training only",
            Self::TrainingScore => "Last candidate F1",
            Self::TrainingRefresh => "Refresh progress",
            Self::TrainingReminders => "Ready alerts (all)",
            Self::TrainCandidate => "Train candidate",
            Self::AgentLearningLabel(0) => "Idle",
            Self::AgentLearningLabel(1) => "Working",
            Self::AgentLearningLabel(2) => "Waiting",
            Self::AgentLearningLabel(3) => "Done",
            Self::AgentLearningLabel(4) => "Failed",
            Self::AgentLearningLabel(_) => "Learning label",
            Self::SessionInfoLine(_) => "Session info",
            Self::RestartSession => "Restart session…",
            Self::SessionGroup => "Move to group…",
            Self::UngroupSession => "Remove from group",
            Self::RenameSessionGroup => "Rename group…",
            Self::EditGroupContext => "Edit shared context…",
            Self::BindGroupContext => "Use shared context…",
            Self::ToggleSessionGroup => "Toggle group",
            Self::NewShellInGroup => "New shell in group",
            Self::NewAgentInGroup => "New agent in group…",
            Self::MoveGroupUp => "Move group up",
            Self::MoveGroupDown => "Move group down",
            Self::DissolveSessionGroup => "Ungroup all sessions",
            Self::PruneExitedSessions => "Prune exited sessions",
            Self::CloseSessionGroup => "Close group and sessions…",
            Self::NewSessionGroup | Self::CreateEmptyGroup => "New group…",
            Self::GroupDestination(_) => "Group",
            Self::HistoryTree => "View as Tree",
            Self::HistoryFlat => "View as Flat List",
            ContextAction::Open => "Open",
            ContextAction::OpenFile => "Open file in Files",
            ContextAction::OpenTerminalHere => "Open Terminal Here",
            ContextAction::OpenTerminalLocation => "Open source location",
            ContextAction::DiscardChanges => "Revert changes…",
            ContextAction::DiscardAllChanges => "Revert All Changes…",
            ContextAction::StageAllChanges => "Stage All Changes",
            ContextAction::UnstageAllChanges => "Unstage All Changes",
            ContextAction::StashUnstagedChanges => "Stash Unstaged Changes…",
            ContextAction::StashAllChanges => "Stash All Changes…",
            ContextAction::Preview => "Preview",
            ContextAction::Stage => "Stage file",
            ContextAction::Unstage => "Unstage file",
            ContextAction::StageFolder => "Stage folder",
            ContextAction::UnstageFolder => "Unstage folder",
            ContextAction::Diff => "Diff",
            ContextAction::Commit => "Commit staged...",
            ContextAction::CopyPath => "Copy path",
            ContextAction::Push => "Push repository",
            ContextAction::Pull => "Pull (fast-forward only)",
            ContextAction::SyncRemote => "Sync Changes",
            ContextAction::FetchRemote => "Fetch",
            ContextAction::RemoteStatus => "Remote status…",
            ContextAction::StageHunk => "Stage hunk",
            ContextAction::UnstageHunk => "Unstage hunk",
            ContextAction::NewFile => "New file…",
            ContextAction::NewDirectory => "New folder…",
            ContextAction::Rename => "Rename…",
            ContextAction::CopyFiles => "Copy (Ctrl+C)",
            ContextAction::CutFiles => "Cut (Ctrl+X)",
            ContextAction::PasteFiles => "Paste (Ctrl+V)",
            ContextAction::TrashFiles => "Move to trash (Del)…",
            ContextAction::Copy => "Copy to folder…",
            ContextAction::Move => "Move to folder…",
            ContextAction::DeleteFile => "Permanently delete file…",
            ContextAction::DeleteDirectory => "Permanently delete folder…",
            ContextAction::EditText => "Edit text",
            ContextAction::ExternalEditor => "Open in $EDITOR",
        }
    }
}

/// Where the menu was opened from (app uses this to resolve the target).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContextTarget {
    RemoteSync { root: PathBuf },
    AgentSession {
        id: u64,
        group: bool,
    },
    NamedAgentGroup {
        root: PathBuf,
        id: u64,
    },
    AgentGroupPicker {
        id: u64,
        groups: Vec<u64>,
    },
    TerminalProfiles {
        set_default: bool,
    },
    AgentProfiles,
    OrchestratorProfiles {
        root: PathBuf,
    },
    SessionInfo,
    GroupAgentProfiles {
        root: PathBuf,
        id: u64,
    },
    DefaultAgent {
        profile_ids: Vec<String>,
        explanation: Option<(PathBuf, String)>,
    },
    SavedTerminals {
        root: PathBuf,
    },
    TerminalLocation {
        root: PathBuf,
        path: PathBuf,
        line: usize,
    },
    FileList {
        path: PathBuf,
    },
    FileRoot {
        path: PathBuf,
    },
    Staging {
        column: StagingColumn,
        root: PathBuf,
        path: String,
    },
    StagingFolder {
        column: StagingColumn,
        path: String,
    },
    StagingSection {
        column: StagingColumn,
    },
    Diff {
        explanation: Option<(PathBuf, String)>,
    },
    HistoryView,
}

/// One row in the floating menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContextMenuItem {
    pub action: ContextAction,
    pub enabled: bool,
}

/// Live floating menu state.
#[derive(Debug, Clone)]
pub struct ContextMenu {
    pub items: Vec<ContextMenuItem>,
    pub labels: std::collections::HashMap<ContextAction, String>,
    pub selected: usize,
    pub scroll: usize,
    pub anchor_x: u16,
    pub anchor_y: u16,
    pub target: ContextTarget,
    /// Screen rect of the last draw (for hit-testing).
    pub area: Rect,
}

impl ContextMenu {
    pub fn new(
        items: Vec<ContextMenuItem>,
        anchor_x: u16,
        anchor_y: u16,
        target: ContextTarget,
    ) -> Option<Self> {
        if items.is_empty() {
            return None;
        }
        let selected = items.iter().position(|i| i.enabled).unwrap_or(0);
        Some(Self {
            items,
            labels: Default::default(),
            selected,
            scroll: 0,
            anchor_x,
            anchor_y,
            target,
            area: Rect::default(),
        })
    }

    pub fn move_sel(&mut self, delta: isize) {
        if self.items.is_empty() {
            return;
        }
        let len = self.items.len() as isize;
        let mut next = self.selected as isize;
        for _ in 0..len {
            next = (next + delta).rem_euclid(len);
            if self.items[next as usize].enabled {
                self.selected = next as usize;
                return;
            }
        }
    }

    pub fn current_action(&self) -> Option<ContextAction> {
        self.items
            .get(self.selected)
            .and_then(|i| if i.enabled { Some(i.action) } else { None })
    }

    pub fn action_at_row(&self, column: u16, row: u16) -> Option<(usize, ContextAction)> {
        if !self.area.contains(Position { x: column, y: row }) {
            return None;
        }
        // Top/bottom borders: first content row is y + 1.
        if row <= self.area.y
            || row
                >= self
                    .area
                    .y
                    .saturating_add(self.area.height.saturating_sub(1))
        {
            return None;
        }
        let idx = (row - self.area.y - 1) as usize + self.scroll;
        self.items.get(idx).map(|item| (idx, item.action))
    }

    pub fn contains(&self, column: u16, row: u16) -> bool {
        self.area.contains(Position { x: column, y: row })
    }

    /// Update selection from mouse hover when over a row.
    pub fn hover_at(&mut self, column: u16, row: u16) {
        if let Some((idx, _)) = self.action_at_row(column, row) {
            if self.items.get(idx).is_some_and(|i| i.enabled) {
                self.selected = idx;
            }
        }
    }
}

/// Build file-list context items (only relevant / enabled ones).
pub fn file_list_items(is_dir: bool) -> Vec<ContextMenuItem> {
    let mut items = Vec::new();
    if is_dir {
        items.push(ContextMenuItem {
            action: ContextAction::Open,
            enabled: true,
        });
    } else {
        items.push(ContextMenuItem {
            action: ContextAction::EditText,
            enabled: true,
        });
        items.push(ContextMenuItem {
            action: ContextAction::ExternalEditor,
            enabled: true,
        });
        items.push(ContextMenuItem {
            action: ContextAction::Preview,
            enabled: true,
        });
    }
    for action in [
        ContextAction::OpenTerminalHere,
        ContextAction::NewFile,
        ContextAction::NewDirectory,
        ContextAction::Rename,
        ContextAction::CopyFiles,
        ContextAction::CutFiles,
        ContextAction::PasteFiles,
        ContextAction::TrashFiles,
        ContextAction::Copy,
        ContextAction::Move,
        if is_dir {
            ContextAction::DeleteDirectory
        } else {
            ContextAction::DeleteFile
        },
    ] {
        items.push(ContextMenuItem {
            action,
            enabled: true,
        });
    }
    items.push(ContextMenuItem {
        action: ContextAction::CopyPath,
        enabled: true,
    });
    items
}

/// Build staging-panel context items.
pub fn staging_items(
    column: StagingColumn,
    _has_staged: bool,
    _in_repo: bool,
) -> Vec<ContextMenuItem> {
    let mut items = Vec::new();
    match column {
        StagingColumn::Unstaged => {
            items.push(ContextMenuItem {
                action: ContextAction::Stage,
                enabled: true,
            });
        }
        StagingColumn::Staged => {
            items.push(ContextMenuItem {
                action: ContextAction::Unstage,
                enabled: true,
            });
        }
    }
    items.push(ContextMenuItem {
        action: ContextAction::Diff,
        enabled: true,
    });
    items.push(ContextMenuItem {
        action: ContextAction::OpenFile,
        enabled: true,
    });
    items.push(ContextMenuItem {
        action: ContextAction::DiscardChanges,
        enabled: true,
    });
    // Commit, Pull and Push are repository-level actions, never
    // properties of the file or folder that was right-clicked.
    // Keep them in the Git sidebar and the Sync panel instead.
    items.push(ContextMenuItem {
        action: ContextAction::CopyPath,
        enabled: true,
    });
    items
}

/// Diff-pane context items for hunk ops.
pub fn diff_items(side_unstaged: bool, has_hunk: bool) -> Vec<ContextMenuItem> {
    let mut items = vec![ContextMenuItem {
        action: ContextAction::OpenFile,
        enabled: true,
    }];
    if side_unstaged {
        items.push(ContextMenuItem {
            action: ContextAction::StageHunk,
            enabled: has_hunk,
        });
    } else {
        items.push(ContextMenuItem {
            action: ContextAction::UnstageHunk,
            enabled: has_hunk,
        });
    }
    items.push(ContextMenuItem {
        action: ContextAction::CopyPath,
        enabled: true,
    });
    items
}

/// Draw a compact floating menu clipped to the frame. Updates `menu.area`.
pub fn draw_context_menu(frame: &mut Frame<'_>, theme: &Theme, menu: &mut ContextMenu) {
    let frame_area = frame.area();
    let label_w = menu
        .items
        .iter()
        .map(|i| {
            unicode_width::UnicodeWidthStr::width(
                menu.labels
                    .get(&i.action)
                    .map(String::as_str)
                    .unwrap_or_else(|| i.action.label()),
            ) + 4
        })
        .max()
        .unwrap_or(12)
        .clamp(12, 30) as u16;
    let width = (label_w + 2).min(frame_area.width); // left/right border
    let height = (menu.items.len() as u16)
        .saturating_add(2)
        .min(frame_area.height.max(1));

    let mut x = menu.anchor_x.min(
        frame_area
            .x
            .saturating_add(frame_area.width.saturating_sub(1)),
    );
    let mut y = menu.anchor_y.min(
        frame_area
            .y
            .saturating_add(frame_area.height.saturating_sub(1)),
    );
    if x + width > frame_area.x + frame_area.width {
        x = (frame_area.x + frame_area.width).saturating_sub(width);
    }
    if y + height > frame_area.y + frame_area.height {
        y = (frame_area.y + frame_area.height).saturating_sub(height);
    }

    let area = Rect {
        x,
        y,
        width,
        height,
    };
    menu.area = area;

    frame.render_widget(Clear, area);

    // Edit File menu: dark surface, white text, solid cyan selected row.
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
        );
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let mut lines: Vec<Line<'static>> = Vec::with_capacity(menu.items.len());
    if menu.selected < menu.scroll {
        menu.scroll = menu.selected;
    }
    if menu.selected >= menu.scroll + inner.height as usize {
        menu.scroll = menu
            .selected
            .saturating_sub(inner.height.saturating_sub(1) as usize);
    }
    for (i, item) in menu
        .items
        .iter()
        .enumerate()
        .skip(menu.scroll)
        .take(inner.height as usize)
    {
        // Edit File menu: solid cyan selected row, no `>` gutter.
        let label = format!(
            " {} ",
            menu.labels
                .get(&item.action)
                .map(String::as_str)
                .unwrap_or_else(|| item.action.label())
        );
        let style = if !item.enabled {
            Style::default().fg(rgb(theme.muted)).bg(rgb(theme.menu_bg))
        } else if i == menu.selected {
            Style::default()
                .fg(rgb(theme.selection_fg))
                .bg(rgb(theme.selection_bg))
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default()
                .fg(rgb(theme.menu_fg))
                .bg(rgb(theme.menu_bg))
        };
        lines.push(Line::from(Span::styled(label, style)));
    }
    let para = Paragraph::new(lines);
    frame.render_widget(para, inner);
}
