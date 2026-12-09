//! Workbench layout geometry and resizing, independent of domain state.
use super::{splitter::SplitterState, PaneFocus, PaneLayout};

pub(super) struct LayoutState {
    sidebar_visible: bool,
    sidebar_width: u16,
    agent_sidebar_width: u16,
    terminal_height: Option<u16>,
    terminal_width: Option<u16>,
    terminal_position: TerminalPosition,
    custom: CustomLayout,
    pub(super) splitter: SplitterState,
    pub(super) geometry: PaneLayout,
}

impl Default for LayoutState {
    fn default() -> Self {
        Self {
            sidebar_visible: true,
            sidebar_width: 30,
            agent_sidebar_width: 25,
            terminal_height: None,
            terminal_width: None,
            terminal_position: TerminalPosition::default(),
            custom: CustomLayout::default(),
            splitter: SplitterState::default(),
            geometry: PaneLayout::default(),
        }
    }
}

pub(super) struct PanePlan {
    pub(super) dual: bool,
    pub(super) sidebar_width: u16,
    pub(super) terminal_height: u16,
    #[cfg(test)]
    pub(super) terminal_width: u16,
    pub(super) split: Option<WorkspaceSplit>,
    pub(super) show_list: bool,
    pub(super) show_preview: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SidebarTransition {
    Unchanged,
    Revealed,
    Hidden,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum TerminalPosition {
    Bottom,
    Right,
    #[default]
    Main,
    Custom,
}

/// The first editable workbench split: the document and terminal groups.
/// Keep this independent from domain state; a later nested group model
/// can replace the two leaves without changing their content stores.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum SplitAxis {
    #[default]
    Columns,
    Rows,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(super) struct CustomLayout {
    pub(super) axis: SplitAxis,
    pub(super) terminal_first: bool,
    column_share: u16,
    row_share: u16,
}

impl Default for CustomLayout {
    fn default() -> Self {
        Self {
            axis: SplitAxis::Columns,
            terminal_first: false,
            column_share: 450,
            row_share: 450,
        }
    }
}

impl CustomLayout {
    fn share(self, axis: SplitAxis) -> u16 {
        match axis {
            SplitAxis::Columns => self.column_share,
            SplitAxis::Rows => self.row_share,
        }
    }
    fn set_share(&mut self, axis: SplitAxis, share: u16) {
        let share = share.clamp(100, 900);
        match axis {
            SplitAxis::Columns => self.column_share = share,
            SplitAxis::Rows => self.row_share = share,
        }
    }
    fn size(self, axis: SplitAxis, available: u16, minimum: u16, reserve: u16) -> u16 {
        (((u32::from(available) * u32::from(self.share(axis))) / 1000) as u16)
            .clamp(minimum, available.saturating_sub(reserve).max(minimum))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct WorkspaceSplit {
    pub(super) axis: SplitAxis,
    pub(super) terminal_first: bool,
    pub(super) terminal_size: u16,
}

#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LayoutHeaderAction {
    Rotate,
    Swap,
    Reset,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(super) struct LayoutSnapshot {
    sidebar_visible: bool,
    sidebar_width: u16,
    #[serde(default = "default_agent_sidebar_width")]
    agent_sidebar_width: u16,
    terminal_height: Option<u16>,
    #[serde(default)]
    terminal_width: Option<u16>,
    #[serde(default)]
    terminal_position: TerminalPosition,
    #[serde(default)]
    custom: CustomLayout,
}

fn default_agent_sidebar_width() -> u16 {
    25
}

impl LayoutState {
    pub(super) fn snapshot(&self) -> LayoutSnapshot {
        LayoutSnapshot {
            sidebar_visible: self.sidebar_visible,
            sidebar_width: self.sidebar_width,
            agent_sidebar_width: self.agent_sidebar_width,
            terminal_height: self.terminal_height,
            terminal_width: self.terminal_width,
            terminal_position: self.terminal_position,
            custom: self.custom,
        }
    }

    pub(super) fn restore(&mut self, snapshot: LayoutSnapshot) {
        self.sidebar_visible = snapshot.sidebar_visible;
        self.sidebar_width = snapshot.sidebar_width.clamp(20, 1000);
        self.agent_sidebar_width = snapshot.agent_sidebar_width.clamp(21, 1000);
        self.terminal_height = snapshot.terminal_height.map(|h| h.clamp(3, 1000));
        self.terminal_width = snapshot.terminal_width.map(|w| w.clamp(40, 1000));
        self.terminal_position = snapshot.terminal_position;
        self.custom = snapshot.custom;
        self.custom.column_share = self.custom.column_share.clamp(100, 900);
        self.custom.row_share = self.custom.row_share.clamp(100, 900);
    }

    pub(super) fn terminal_position(&self) -> TerminalPosition {
        self.terminal_position
    }

    pub(super) fn set_terminal_position(&mut self, position: TerminalPosition) {
        self.splitter.cancel();
        self.terminal_position = position;
    }

    pub(super) fn toggle_terminal_position(&mut self) -> TerminalPosition {
        let position = match self.terminal_position {
            TerminalPosition::Bottom => TerminalPosition::Right,
            TerminalPosition::Right | TerminalPosition::Main | TerminalPosition::Custom => {
                TerminalPosition::Bottom
            }
        };
        self.set_terminal_position(position);
        position
    }

    pub(super) fn dock_custom(&mut self, axis: SplitAxis, terminal_first: bool) {
        self.set_terminal_position(TerminalPosition::Custom);
        self.custom.axis = axis;
        self.custom.terminal_first = terminal_first;
    }

    #[cfg(test)]
    pub(super) fn custom(&self) -> CustomLayout {
        self.custom
    }

    #[cfg(test)]
    pub(super) fn edit_custom(&mut self, action: LayoutHeaderAction) {
        self.splitter.cancel();
        match action {
            LayoutHeaderAction::Rotate => {
                self.custom.axis = match self.custom.axis {
                    SplitAxis::Columns => SplitAxis::Rows,
                    SplitAxis::Rows => SplitAxis::Columns,
                }
            }
            LayoutHeaderAction::Swap => self.custom.terminal_first = !self.custom.terminal_first,
            LayoutHeaderAction::Reset => self.custom = CustomLayout::default(),
        }
    }

    pub(super) fn sidebar_visible(&self) -> bool {
        self.sidebar_visible
    }
    #[cfg(test)]
    pub(super) fn sidebar_width(&self) -> u16 {
        self.sidebar_width
    }
    #[cfg(test)]
    pub(super) fn terminal_height(&self) -> Option<u16> {
        self.terminal_height
    }
    pub(super) fn set_sidebar_visible(&mut self, visible: bool) -> SidebarTransition {
        let changed = self.sidebar_visible != visible;
        self.sidebar_visible = visible;
        match (changed, visible) {
            (true, true) => SidebarTransition::Revealed,
            (true, false) => SidebarTransition::Hidden,
            (false, _) => SidebarTransition::Unchanged,
        }
    }

    pub(super) fn plan(
        &self,
        width: u16,
        height: u16,
        focus: PaneFocus,
        terminal_open: bool,
        terminal_maximized: bool,
        activity_width: u16,
    ) -> PanePlan {
        // Narrow screens temporarily fall back to bottom docking without
        // changing the saved preference or restarting the terminal session.
        let terminal_width = if terminal_open
            && !terminal_maximized
            && self.terminal_position == TerminalPosition::Right
        {
            terminal_panel_width(width, self.terminal_width)
        } else {
            0
        };
        let workspace_width = width.saturating_sub(terminal_width + u16::from(terminal_width > 0));
        let custom_visible = terminal_open
            && !terminal_maximized
            && self.terminal_position == TerminalPosition::Custom
            && width >= 80
            && height >= 14;
        // A column split needs 40 terminal columns, 24 document columns
        // and a divider. Fall back to rows on narrow windows without
        // overwriting the user's saved orientation.
        let custom_axis = if self.custom.axis == SplitAxis::Columns
            && width
                >= activity_width
                    .saturating_add(if self.sidebar_visible { 21 } else { 0 })
                    .saturating_add(65)
        {
            SplitAxis::Columns
        } else {
            SplitAxis::Rows
        };
        let dual = width >= 80;
        let sidebar_width = if dual {
            self.sidebar_width.clamp(
                20,
                workspace_width
                    .saturating_sub(
                        activity_width
                            + if custom_visible && custom_axis == SplitAxis::Columns {
                                66
                            } else {
                                25
                            },
                    )
                    .max(20),
            )
        } else {
            workspace_width.saturating_sub(activity_width)
        };
        let custom_split = custom_visible.then(|| {
            let content_width = width.saturating_sub(
                activity_width
                    + if self.sidebar_visible {
                        sidebar_width + 1
                    } else {
                        0
                    },
            );
            let (available, minimum, reserve) = match custom_axis {
                SplitAxis::Columns => (content_width.saturating_sub(1), 40, 24),
                // Header, footer and divider occupy five rows total.
                SplitAxis::Rows => (height.saturating_sub(5), 5, 4),
            };
            WorkspaceSplit {
                axis: custom_axis,
                terminal_first: self.custom.terminal_first,
                terminal_size: self.custom.size(custom_axis, available, minimum, reserve),
            }
        });
        PanePlan {
            dual,
            sidebar_width,
            #[cfg(test)]
            terminal_width,
            split: custom_split.or_else(|| {
                (terminal_width > 0).then_some(WorkspaceSplit {
                    axis: SplitAxis::Columns,
                    terminal_first: false,
                    terminal_size: terminal_width,
                })
            }),
            terminal_height: if terminal_open
                && !terminal_maximized
                && terminal_width == 0
                && self.terminal_position != TerminalPosition::Main
                && custom_split.is_none()
            {
                if self.terminal_position == TerminalPosition::Custom && height >= 14 {
                    self.custom.size(SplitAxis::Rows, height - 5, 5, 4)
                } else {
                    terminal_panel_height(height, self.terminal_height)
                }
            } else {
                0
            },
            show_list: self.sidebar_visible && (dual || focus != PaneFocus::Preview),
            show_preview: !self.sidebar_visible || dual || focus == PaneFocus::Preview,
        }
    }

    fn sidebar_max(&self) -> u16 {
        let divider = self.geometry.terminal_divider;
        if self.terminal_position == TerminalPosition::Custom
            && divider.width == 1
            && divider.height > 1
        {
            return self
                .geometry
                .window
                .right()
                .saturating_sub(self.geometry.activity.right() + 66)
                .max(20);
        }
        let right = if divider.width == 1 && divider.height > 1 {
            divider.x
        } else {
            self.geometry.window.right()
        };
        right
            .saturating_sub(self.geometry.activity.right() + 25)
            .max(20)
    }

    pub(super) fn adjust_sidebar(&mut self, delta: i16) {
        if delta < 0 {
            self.sidebar_width = self
                .sidebar_width
                .saturating_sub(delta.unsigned_abs())
                .max(20);
        } else {
            self.sidebar_width = self
                .sidebar_width
                .saturating_add(delta as u16)
                .min(self.sidebar_max());
        }
    }

    // Includes the one-cell splitter. Preserve the requested width across
    // temporary narrow windows; only an explicit drag changes it.
    pub(super) fn agent_sidebar_width(&self, width: u16) -> u16 {
        self.agent_sidebar_width
            .clamp(21, width.saturating_sub(40).max(21))
    }

    pub(super) fn resize_agent_sidebar_at(&mut self, column: u16) {
        let window = self.geometry.window;
        self.agent_sidebar_width = column
            .saturating_sub(window.x)
            .saturating_add(1)
            .clamp(21, window.width.saturating_sub(40).max(21));
    }

    pub(super) fn resize_sidebar_at(&mut self, column: u16) {
        let desired = column.saturating_sub(self.geometry.activity.right());
        self.sidebar_width = desired.clamp(20, self.sidebar_max());
    }

    pub(super) fn resize_terminal_width_at(&mut self, column: u16) {
        if self.terminal_position == TerminalPosition::Custom {
            let start = if self.geometry.sidebar_divider.width > 0 {
                self.geometry.sidebar_divider.right()
            } else {
                self.geometry.activity.right()
            };
            let end = self.geometry.window.right();
            self.resize_custom_split(SplitAxis::Columns, start, end, column);
            return;
        }
        let width = self.geometry.window.width;
        let requested = self
            .geometry
            .window
            .right()
            .saturating_sub(column.saturating_add(1));
        let size = terminal_panel_width(width, Some(requested));
        if size > 0 {
            self.terminal_width = Some(size);
        }
    }

    pub(super) fn resize_terminal_at(&mut self, row: u16) {
        if self.terminal_position == TerminalPosition::Custom && self.geometry.window.height >= 14 {
            // The very narrow fallback always docks below the workspace,
            // regardless of the saved swap preference.
            if self.geometry.window.width < 80 {
                let first = self.custom.terminal_first;
                self.custom.terminal_first = false;
                self.resize_custom_split(
                    SplitAxis::Rows,
                    self.geometry.header.bottom(),
                    self.geometry.footer.y,
                    row,
                );
                self.custom.terminal_first = first;
                return;
            }
            self.resize_custom_split(
                SplitAxis::Rows,
                self.geometry.header.bottom(),
                self.geometry.footer.y,
                row,
            );
            return;
        }
        let height = self.geometry.window.height;
        if height < 14 {
            return;
        }
        let requested = self.geometry.footer.y.saturating_sub(row.saturating_add(1));
        self.terminal_height = Some(terminal_panel_height(height, Some(requested)));
    }

    fn resize_custom_split(&mut self, axis: SplitAxis, start: u16, end: u16, coordinate: u16) {
        let available = end.saturating_sub(start).saturating_sub(1);
        if available == 0 {
            return;
        }
        let (minimum, reserve) = match axis {
            SplitAxis::Columns => (40, 24),
            SplitAxis::Rows => (5, 4),
        };
        if available < minimum + reserve {
            return;
        }
        let requested = if self.custom.terminal_first {
            coordinate.saturating_sub(start)
        } else {
            end.saturating_sub(coordinate.saturating_add(1))
        };
        let requested = requested.clamp(minimum, available - reserve);
        let share = (u32::from(requested) * 1000).div_ceil(u32::from(available)) as u16;
        self.custom.set_share(axis, share);
    }
}

/// Keep 65 columns for the existing workspace and at least 40 for the PTY.
fn terminal_panel_width(width: u16, requested: Option<u16>) -> u16 {
    if width < 110 {
        return 0;
    }
    requested
        .unwrap_or((u32::from(width) * 2 / 5) as u16)
        .clamp(40, width - 65)
}

/// Terminal body height in rows; reserve Header, Footer and a dedicated
/// splitter row, plus at least four rows of workspace above the splitter.
pub(super) fn terminal_panel_height(window_height: u16, requested: Option<u16>) -> u16 {
    if window_height < 14 {
        return 0;
    }
    let max = window_height.saturating_sub(1 + 3 + 1 + 4);
    requested
        .unwrap_or((window_height / 3).clamp(5, 16))
        .clamp(5, max)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::layout::Rect;

    #[test]
    fn new_workspaces_default_to_one_group_and_saved_presets_survive() {
        let mut layout = LayoutState::default();
        assert_eq!(layout.terminal_position(), TerminalPosition::Main);
        let plan = layout.plan(120, 40, PaneFocus::Preview, true, false, 5);
        assert!(plan.split.is_none());
        assert_eq!(plan.terminal_height, 0);
        for position in [
            TerminalPosition::Bottom,
            TerminalPosition::Right,
            TerminalPosition::Custom,
        ] {
            layout.set_terminal_position(position);
            let mut restored = LayoutState::default();
            restored.restore(
                serde_json::from_str(&serde_json::to_string(&layout.snapshot()).unwrap()).unwrap(),
            );
            assert_eq!(restored.terminal_position(), position);
        }
    }

    #[test]
    fn pane_plan_uses_only_geometry_and_focus_inputs() {
        let mut layout = LayoutState::default();
        layout.set_terminal_position(TerminalPosition::Bottom);
        let wide = layout.plan(100, 40, PaneFocus::List, true, false, 5);
        assert!(wide.dual && wide.show_list && wide.show_preview);
        assert!(wide.terminal_height > 0);
        let narrow = layout.plan(60, 40, PaneFocus::Preview, true, false, 5);
        assert!(!narrow.dual && !narrow.show_list && narrow.show_preview);
        let maximized = layout.plan(100, 40, PaneFocus::List, true, true, 5);
        assert_eq!(maximized.terminal_height, 0);
        assert_eq!(layout.sidebar_width(), 30);
    }

    #[test]
    fn right_dock_retains_preference_and_independent_dimensions() {
        let mut layout = LayoutState::default();
        layout.set_terminal_position(TerminalPosition::Bottom);
        assert_eq!(layout.toggle_terminal_position(), TerminalPosition::Right);
        let right = layout.plan(160, 40, PaneFocus::List, true, false, 5);
        assert_eq!(right.terminal_width, 64);
        assert_eq!(right.terminal_height, 0);
        let narrow = layout.plan(90, 40, PaneFocus::List, true, false, 5);
        assert_eq!(narrow.terminal_width, 0);
        assert!(narrow.terminal_height > 0);
        assert_eq!(layout.terminal_position(), TerminalPosition::Right);
        let max = layout.plan(160, 40, PaneFocus::List, true, true, 5);
        assert_eq!((max.terminal_width, max.terminal_height), (0, 0));
        layout.geometry.window = Rect::new(0, 0, 160, 40);
        layout.resize_terminal_width_at(99);
        let mut restored = LayoutState::default();
        restored.restore(
            serde_json::from_str(&serde_json::to_string(&layout.snapshot()).unwrap()).unwrap(),
        );
        assert_eq!(
            restored
                .plan(160, 40, PaneFocus::List, true, false, 5)
                .terminal_width,
            60
        );
        restored.toggle_terminal_position();
        assert_eq!(restored.terminal_height(), None);
    }

    #[test]
    fn custom_split_keeps_orientation_ratios_and_presets_independent() {
        let mut layout = LayoutState::default();
        layout.set_terminal_position(TerminalPosition::Custom);
        let plan = |state: &LayoutState, w, h| state.plan(w, h, PaneFocus::List, true, false, 5);
        let initial = plan(&layout, 160, 40).split.unwrap();
        assert_eq!(initial.axis, SplitAxis::Columns);
        assert!(!initial.terminal_first);
        assert_eq!(initial.terminal_size, 55);
        layout.geometry.window = Rect::new(0, 0, 160, 40);
        layout.geometry.activity = Rect::new(0, 1, 5, 36);
        layout.geometry.sidebar_divider = Rect::new(35, 1, 1, 36);
        layout.geometry.header = Rect::new(0, 0, 160, 1);
        layout.geometry.footer = Rect::new(0, 37, 160, 3);
        layout.resize_terminal_width_at(89);
        assert_eq!(plan(&layout, 160, 40).split.unwrap().terminal_size, 70);
        layout.edit_custom(LayoutHeaderAction::Swap);
        assert!(plan(&layout, 160, 40).split.unwrap().terminal_first);
        layout.resize_terminal_width_at(96);
        assert_eq!(plan(&layout, 160, 40).split.unwrap().terminal_size, 60);
        layout.edit_custom(LayoutHeaderAction::Rotate);
        let row = plan(&layout, 160, 40).split.unwrap();
        assert_eq!(row.axis, SplitAxis::Rows);
        assert!(row.terminal_first);
        layout.resize_terminal_at(11);
        assert_eq!(plan(&layout, 160, 40).split.unwrap().terminal_size, 10);
        layout.edit_custom(LayoutHeaderAction::Rotate);
        assert_eq!(plan(&layout, 160, 40).split.unwrap().terminal_size, 60);
        // Temporary row fallback retains the requested column orientation.
        assert_eq!(plan(&layout, 85, 40).split.unwrap().axis, SplitAxis::Rows);
        assert_eq!(layout.custom().axis, SplitAxis::Columns);
        assert!(plan(&layout, 60, 40).split.is_none());
        assert_eq!(plan(&layout, 60, 40).terminal_height, 10);
        let saved = serde_json::to_string(&layout.snapshot()).unwrap();
        let mut restored = LayoutState::default();
        restored.restore(serde_json::from_str(&saved).unwrap());
        assert_eq!(restored.terminal_position(), TerminalPosition::Custom);
        assert_eq!(restored.custom(), layout.custom());
        restored.set_terminal_position(TerminalPosition::Right);
        assert_eq!(plan(&restored, 160, 40).terminal_width, 64);
        restored.set_terminal_position(TerminalPosition::Bottom);
        assert_eq!(restored.terminal_height(), None);
        restored.set_terminal_position(TerminalPosition::Custom);
        assert_eq!(plan(&restored, 160, 40).split.unwrap().terminal_size, 60);
        restored.edit_custom(LayoutHeaderAction::Reset);
        assert_eq!(restored.custom(), CustomLayout::default());
    }

    #[test]
    fn legacy_snapshot_without_position_uses_unified_default() {
        let mut layout = LayoutState::default();
        layout.restore(
            serde_json::from_str(
                r#"{"sidebar_visible":true,"sidebar_width":30,"terminal_height":12}"#,
            )
            .unwrap(),
        );
        assert_eq!(layout.terminal_position(), TerminalPosition::Main);
        assert_eq!(layout.terminal_height(), Some(12));
    }

    #[test]
    fn independent_splitters_do_not_change_each_others_preferences() {
        let mut layout = LayoutState::default();
        layout.geometry.window = Rect::new(0, 0, 120, 43);
        layout.geometry.activity = Rect::new(0, 0, 5, 43);
        layout.geometry.footer = Rect::new(0, 40, 120, 3);
        layout.resize_sidebar_at(60);
        assert_eq!(layout.sidebar_width(), 55);
        assert_eq!(layout.terminal_height(), None);
        layout.resize_terminal_at(20);
        assert_eq!(layout.terminal_height(), Some(19));
        assert_eq!(layout.sidebar_width(), 55);
        layout.set_sidebar_visible(false);
        assert_eq!(layout.sidebar_width(), 55);
        assert_eq!(layout.terminal_height(), Some(19));
        layout.adjust_sidebar(-2);
        assert_eq!(layout.sidebar_width(), 53);
        assert_eq!(layout.terminal_height(), Some(19));
    }
}
