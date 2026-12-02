//! Workbench layout geometry and resizing, independent of domain state.
use super::{splitter::SplitterState, PaneFocus, PaneLayout};

pub(super) struct LayoutState {
    sidebar_visible: bool,
    sidebar_width: u16,
    terminal_height: Option<u16>,
    terminal_width: Option<u16>,
    terminal_position: TerminalPosition,
    pub(super) splitter: SplitterState,
    pub(super) geometry: PaneLayout,
}

impl Default for LayoutState {
    fn default() -> Self {
        Self {
            sidebar_visible: true,
            sidebar_width: 30,
            terminal_height: None,
            terminal_width: None,
            terminal_position: TerminalPosition::Bottom,
            splitter: SplitterState::default(),
            geometry: PaneLayout::default(),
        }
    }
}

pub(super) struct PanePlan {
    pub(super) dual: bool,
    pub(super) sidebar_width: u16,
    pub(super) terminal_height: u16,
    pub(super) terminal_width: u16,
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
    #[default]
    Bottom,
    Right,
    Main,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(super) struct LayoutSnapshot {
    sidebar_visible: bool,
    sidebar_width: u16,
    terminal_height: Option<u16>,
    #[serde(default)]
    terminal_width: Option<u16>,
    #[serde(default)]
    terminal_position: TerminalPosition,
}

impl LayoutState {
    pub(super) fn snapshot(&self) -> LayoutSnapshot {
        LayoutSnapshot {
            sidebar_visible: self.sidebar_visible,
            sidebar_width: self.sidebar_width,
            terminal_height: self.terminal_height,
            terminal_width: self.terminal_width,
            terminal_position: self.terminal_position,
        }
    }

    pub(super) fn restore(&mut self, snapshot: LayoutSnapshot) {
        self.sidebar_visible = snapshot.sidebar_visible;
        self.sidebar_width = snapshot.sidebar_width.clamp(20, 1000);
        self.terminal_height = snapshot.terminal_height.map(|h| h.clamp(3, 1000));
        self.terminal_width = snapshot.terminal_width.map(|w| w.clamp(40, 1000));
        self.terminal_position = snapshot.terminal_position;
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
            TerminalPosition::Right | TerminalPosition::Main => TerminalPosition::Bottom,
        };
        self.set_terminal_position(position);
        position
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
        let dual = width >= 80;
        let sidebar_width = if dual {
            self.sidebar_width.clamp(
                20,
                workspace_width.saturating_sub(activity_width + 25).max(20),
            )
        } else {
            workspace_width.saturating_sub(activity_width)
        };
        PanePlan {
            dual,
            sidebar_width,
            terminal_width,
            terminal_height: if terminal_open
                && !terminal_maximized
                && terminal_width == 0
                && self.terminal_position != TerminalPosition::Main
            {
                terminal_panel_height(height, self.terminal_height)
            } else {
                0
            },
            show_list: self.sidebar_visible && (dual || focus != PaneFocus::Preview),
            show_preview: !self.sidebar_visible || dual || focus == PaneFocus::Preview,
        }
    }

    fn sidebar_max(&self) -> u16 {
        let divider = self.geometry.terminal_divider;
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

    pub(super) fn resize_sidebar_at(&mut self, column: u16) {
        let desired = column.saturating_sub(self.geometry.activity.right());
        self.sidebar_width = desired.clamp(20, self.sidebar_max());
    }

    pub(super) fn resize_terminal_width_at(&mut self, column: u16) {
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
        let height = self.geometry.window.height;
        if height < 14 {
            return;
        }
        let requested = self.geometry.footer.y.saturating_sub(row.saturating_add(1));
        self.terminal_height = Some(terminal_panel_height(height, Some(requested)));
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
    fn pane_plan_uses_only_geometry_and_focus_inputs() {
        let layout = LayoutState::default();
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
    fn legacy_snapshot_defaults_to_bottom() {
        let mut layout = LayoutState::default();
        layout.restore(
            serde_json::from_str(
                r#"{"sidebar_visible":true,"sidebar_width":30,"terminal_height":12}"#,
            )
            .unwrap(),
        );
        assert_eq!(layout.terminal_position(), TerminalPosition::Bottom);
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
