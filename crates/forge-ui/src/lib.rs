//! Terminal UI widgets and layout helpers (Ratatui).
//!
//! Native content renderers and view models hosted by ratatui-kit components.

#![forbid(unsafe_code)]

pub mod interactive;
pub use interactive::{HoverTargets, Link};
mod tooltip;
pub use tooltip::{Tooltip, TooltipPlacement};
mod toast;
pub use toast::{ToastAction, ToastLevel, ToastStack};
mod context_menu;
mod file_list;
mod graph;
mod icons;
mod list_viewport;
mod markdown;
pub mod path_picker;
mod preview_pane;
mod scrollbar;
mod staging;
mod sticky;
mod style;
mod syntax;
mod tree;

use ratatui::layout::{Position, Rect};

pub use context_menu::{
    diff_items, draw_context_menu, file_list_items, staging_items, ContextAction, ContextMenu,
    ContextMenuItem, ContextTarget,
};
pub use file_list::{draw_file_list, ensure_selected_visible, list_index_at, FileListState};
pub use forge_theme::ColorMode;
pub use graph::{
    change_color, dir_key, flatten_changes, lane_color, layout_graph, ChangeRow, GraphCell,
    GraphLayout, GraphRow, LANE_WIDTH,
};
pub use icons::{
    icon_mode, init_from_env as init_icons_from_env, set_icon_mode, ActivityIcon, IconMode, Icons,
};
pub use list_viewport::ListViewport;
pub use markdown::{wrap_line as wrap_text_line, MarkdownPreview};
pub use preview_pane::{
    diff_render_hunk_start, draw_preview, highlight_code_lines, preview_line_count, scroll_to_hunk,
    source_gutter_spans, DiffColumn, DiffSnapshot, PreviewView, SplitRowsCache, TextLang,
    TextRowsCache,
};
pub use scrollbar::{HorizontalScrollbar, ScrollbarDrag, VerticalScrollbar};
pub use staging::{
    build_scm_rows, build_scm_rows_with_compact, compact_scm_rows, draw_commit_modal,
    draw_git_strip, draw_scm_sidebar, draw_scm_sidebar_indexed, draw_scm_sidebar_rows,
    draw_staging, expand_ancestors_for_path, find_scm_parent_row, scm_entry, scm_index_at,
    scm_jump_to_column, staging_index_at, HistoryView, ScmProjection, ScmRow, StagingColumn,
    StagingLayout, StagingState,
};
pub use sticky::index_at as sticky_index_at;
pub use style::rgb as to_color;
pub use style::{color_mode, set_color_mode};
pub use tree::{compact_tree_rows, find_parent_row, flatten_tree, TreeRow};

/// Legacy constant — bottom staging strip removed (VS Code sidebar layout).
pub const STAGING_EXPANDED_HEIGHT: u16 = 10;

/// Which pane currently receives keyboard focus / mouse-wheel fallback.
///
/// `List` = left sidebar (Files tree **or** Git SCM, depending on [`ActivityTab`]).
/// `Preview` = right pane. `Staging` is deprecated (mapped to List in app logic).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PaneFocus {
    #[default]
    List,
    Preview,
    /// Deprecated: prefer [`PaneFocus::List`] + [`ActivityTab::Git`].
    Staging,
}

/// Left-sidebar mode: file tree vs Source Control (VS Code–style).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ActivityTab {
    #[default]
    Files,
    Search,
    Git,
}

/// Hit regions recorded on the last draw (screen coords).
#[derive(Debug, Clone, Copy, Default)]
pub struct PaneLayout {
    pub list: Rect,
    pub list_inner: Rect,
    /// Mouse-interactive scrollbar for Files or Git sidebar.
    pub sidebar_scrollbar: Rect,
    pub git_history_header: Rect,
    pub git_history_body: Rect,
    pub git_history_scrollbar: Rect,
    pub git_history_divider: Rect,
    pub preview: Rect,
    pub preview_inner: Rect,
    /// Clickable focus overview ruler beside a code preview.
    pub overview_ruler: Rect,
    /// Dedicated one-cell vertical scrollbar lane for file and Git Diff previews.
    pub preview_scrollbar: Rect,
    /// One-row draggable horizontal scrollbar; empty when code wraps or fits.
    pub preview_horizontal_scrollbar: Rect,
    /// Maximum horizontal code offset associated with this scrollbar's geometry.
    pub preview_horizontal_max: usize,
    /// Floating in-file find widget, empty when closed.
    pub file_find_rect: Rect,
    pub markdown_preview_tab: Rect,
    pub markdown_code_tab: Rect,
    /// Clickable Open file action in the Git Diff header.
    pub open_file_tab: Rect,
    /// Editable text preview action.
    pub edit_file_tab: Rect,
    /// Visible contextual Agent action in the Diff heading.
    pub explain_diff_tab: Rect,
    /// Hover action on a rendered hunk heading (not on source code).
    pub explain_hunk_tab: Rect,
    pub staging: StagingLayout,
    pub header: Rect,
    pub footer: Rect,
    /// Clickable current Git branch.
    pub git_branch_status: Rect,
    /// Clickable ahead / behind / remote synchronization status.
    pub git_sync_status: Rect,
    pub hotkeys: Rect,
    /// Left Activity Bar, independent of Sidebar visibility.
    pub activity: Rect,
    pub files_tab: Rect,
    pub git_tab: Rect,
    pub search_tab: Rect,
    pub terminal_activity: Rect,
    pub settings_tab: Rect,
    /// Sidebar header collapse button and draggable boundary.
    pub sidebar_toggle: Rect,
    pub sidebar_divider: Rect,
    /// One-row draggable horizontal boundary above the embedded Terminal.
    pub terminal_divider: Rect,
    pub window: Rect,
    /// False when terminal width &lt; 80 (single-pane Tab switch).
    pub dual_pane: bool,
}

impl PaneLayout {
    pub fn contains_list(&self, column: u16, row: u16) -> bool {
        self.list.contains(Position { x: column, y: row })
    }

    pub fn contains_preview(&self, column: u16, row: u16) -> bool {
        self.preview.contains(Position { x: column, y: row })
    }

    pub fn contains_staging(&self, column: u16, row: u16) -> bool {
        self.staging.contains(column, row)
    }

    pub fn contains_activity(&self, column: u16, row: u16) -> bool {
        self.activity.contains(Position { x: column, y: row })
    }
}
