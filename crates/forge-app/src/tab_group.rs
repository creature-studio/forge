//! Shared tab-group projection. Document buffers and PTYs stay owned by
//! their domain stores; a group only holds typed references and presentation.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum TabKey {
    Document(workspace_tabs::TabId),
    Terminal(u64),
    Transient,
}

#[derive(Default)]
pub(super) struct TabInteraction {
    order: Vec<TabKey>,
    drag: Option<TabDrag>,
    // The detached leaf and main group's selected PTY are presentation
    // references, independent of the globally focused input owner.
    detached: Option<u64>,
    main_selected: Option<u64>,
    rendered: Vec<(u64, ratatui::layout::Rect)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DragSource {
    Tab(TabKey),
    Group(u64),
}

struct TabDrag {
    source: DragSource,
    column: u16,
    row: u16,
    moved: bool,
}

impl TabInteraction {
    fn sort(&self, items: &mut [TabItem]) {
        if self.order.is_empty() {
            return;
        }
        let ranks: HashMap<_, _> = self
            .order
            .iter()
            .enumerate()
            .map(|(i, key)| (*key, i))
            .collect();
        items.sort_by_key(|item| ranks.get(&item.key).copied().unwrap_or(usize::MAX));
    }

    fn reorder(&mut self, keys: &[TabKey], from: TabKey, to: TabKey) -> bool {
        if from == to || from == TabKey::Transient || to == TabKey::Transient {
            return false;
        }
        let Some(old) = keys.iter().position(|key| *key == from) else {
            return false;
        };
        let Some(new) = keys.iter().position(|key| *key == to) else {
            return false;
        };
        for key in keys.iter().copied().filter(|key| *key != TabKey::Transient) {
            if !self.order.contains(&key) {
                self.order.push(key);
            }
        }
        self.order.retain(|key| *key != from);
        let target = self.order.iter().position(|key| *key == to).unwrap();
        self.order.insert(target + usize::from(old < new), from);
        true
    }

    pub(super) fn clear_rendered(&mut self) {
        self.rendered.clear();
    }
    pub(super) fn record_terminal(&mut self, id: u64, area: ratatui::layout::Rect) {
        if area.width > 0 && area.height > 0 {
            self.rendered.push((id, area));
        }
    }
    pub(super) fn terminal_at(&self, point: ratatui::layout::Position) -> Option<u64> {
        self.rendered
            .iter()
            .find(|(_, area)| area.contains(point))
            .map(|(id, _)| *id)
    }

    pub(super) fn forget(&mut self, key: TabKey) {
        self.order.retain(|item| *item != key);
        if self
            .drag
            .as_ref()
            .is_some_and(|drag| drag.source == DragSource::Tab(key))
        {
            self.drag = None;
        }
    }

    pub(super) fn dragged_terminal(&self) -> Option<u64> {
        self.drag
            .as_ref()
            .filter(|drag| drag.moved)
            .and_then(|drag| match drag.source {
                DragSource::Tab(TabKey::Terminal(id)) => Some(id),
                _ => None,
            })
    }

    pub(super) fn dragged_group(&self) -> Option<u64> {
        self.drag
            .as_ref()
            .filter(|d| d.moved)
            .and_then(|d| match d.source {
                DragSource::Group(id) => Some(id),
                _ => None,
            })
    }

    pub(super) fn dragging(&self, key: TabKey) -> bool {
        self.drag
            .as_ref()
            .is_some_and(|drag| drag.source == DragSource::Tab(key) && drag.moved)
    }
}

pub(super) struct TabItem {
    pub(super) key: TabKey,
    pub(super) label: String,
    pub(super) ended: bool,
    pub(super) history: usize,
}

pub(super) struct TabGroup {
    pub(super) items: Vec<TabItem>,
    pub(super) active: Option<TabKey>,
}

impl TabGroup {
    pub(super) fn adjacent(&self, backward: bool) -> Option<TabKey> {
        let n = self.items.len();
        if n == 0 {
            return None;
        }
        let current = self
            .items
            .iter()
            .position(|item| Some(item.key) == self.active);
        let index = match current {
            Some(i) if backward => (i + n - 1) % n,
            Some(i) => (i + 1) % n,
            None if backward => n - 1,
            None => 0,
        };
        Some(self.items[index].key)
    }
}

impl App {
    pub(super) fn cancel_tab_drag(&mut self) {
        self.tab_interaction.drag = None;
    }

    pub(super) fn detached_terminal_id(&self) -> Option<u64> {
        // Reserved for a future independent split in the Agent desktop.
        None
    }

    pub(super) fn main_terminal_id(&self) -> Option<u64> {
        if self.detached_terminal_id().is_some() {
            self.tab_interaction
                .main_selected
                .filter(|id| self.terminals.get(*id).is_some())
        } else if self.terminals_in_main_group() {
            self.terminals
                .active
                .as_ref()
                .filter(|term| term.is_visible())
                .map(|term| term.id)
        } else {
            None
        }
    }

    pub(super) fn clear_detached_terminal(&mut self) {
        self.tab_interaction.detached = None;
        self.tab_interaction.main_selected = None;
        self.tab_interaction.clear_rendered();
    }

    pub(super) fn record_main_terminal_selection(&mut self) {
        if self.agent_desktop() {
            return;
        }
        if self.tab_interaction.detached.is_some() && self.detached_terminal_id().is_none() {
            self.clear_detached_terminal();
            self.layout_state
                .set_terminal_position(layout_state::TerminalPosition::Main);
        }
        if let Some(detached) = self.detached_terminal_id() {
            if let Some(term) = self
                .terminals
                .active
                .as_ref()
                .filter(|term| term.is_visible() && term.is_focused() && term.id != detached)
            {
                self.tab_interaction.main_selected = Some(term.id);
            }
        }
    }

    pub(super) fn select_document_in_split(&mut self) {
        if self.detached_terminal_id().is_some() {
            self.tab_interaction.main_selected = None;
        }
    }

    pub(super) fn after_split_terminal_close(
        &mut self,
        id: u64,
        was_detached: bool,
        main: Option<u64>,
    ) {
        if was_detached {
            self.clear_detached_terminal();
            self.layout_state
                .set_terminal_position(layout_state::TerminalPosition::Main);
            if let Some(main) = main.filter(|main| self.terminals.get(*main).is_some()) {
                self.activate_terminal_tab(main);
            } else {
                self.focus_workspace_input();
            }
        } else if self.detached_terminal_id().is_some() && main == Some(id) {
            self.tab_interaction.main_selected = None;
            self.focus_workspace_input();
        }
    }

    pub(super) fn begin_tab_drag(&mut self, key: TabKey, mouse: MouseEvent) {
        if self.agent_desktop() && !matches!(key, TabKey::Terminal(_)) {
            return;
        }
        if key == TabKey::Transient || self.write_busy() {
            return;
        }
        self.tab_interaction.drag = Some(TabDrag {
            source: DragSource::Tab(key),
            column: mouse.column,
            row: mouse.row,
            moved: false,
        });
    }

    pub(super) fn begin_agent_group_drag(&mut self, id: u64, mouse: MouseEvent) {
        // A stationary click opens the read-only view even if a persistence
        // write is queued. The release path still gates actual reordering.
        self.tab_interaction.drag = Some(TabDrag {
            source: DragSource::Group(id),
            column: mouse.column,
            row: mouse.row,
            moved: false,
        });
    }

    /// The tab strip owns the complete drag/release gesture. In particular
    /// releases over a PTY or a divider never become child mouse events.
    pub(super) fn continue_tab_drag(&mut self, mouse: MouseEvent, modal: bool) -> bool {
        if modal || matches!(mouse.kind, MouseEventKind::Down(_)) {
            self.tab_interaction.drag = None;
            return false;
        }
        let Some(drag) = self.tab_interaction.drag.as_mut() else {
            return false;
        };
        match mouse.kind {
            MouseEventKind::Drag(MouseButton::Left) => {
                drag.moved |= drag.row != mouse.row || drag.column.abs_diff(mouse.column) >= 2;
                true
            }
            MouseEventKind::Up(MouseButton::Left) => {
                let drag = self.tab_interaction.drag.take().unwrap();
                match drag.source {
                    DragSource::Group(id) => {
                        if drag.moved && !self.write_busy() {
                            use terminal_sessions::SidebarBlock;
                            let root =
                                terminal_sessions::TerminalSessions::root_key(self.files.root());
                            let target = match self.agent_hits.action_at(mouse.column, mouse.row) {
                                Some(
                                    desktop::AgentAction::Group(g)
                                    | desktop::AgentAction::ToggleGroup(g)
                                    | desktop::AgentAction::Menu(g, true),
                                ) => Some(SidebarBlock::Group(g)),
                                Some(
                                    desktop::AgentAction::Select(t)
                                    | desktop::AgentAction::Menu(t, false),
                                ) => Some(
                                    self.terminals
                                        .session_group_id(&root, t)
                                        .map(SidebarBlock::Group)
                                        .unwrap_or(SidebarBlock::Session(t)),
                                ),
                                _ => None,
                            };
                            if target.is_some_and(|b| self.terminals.move_group_to(&root, id, b)) {
                                self.desktop.agent_reveal_selection = false;
                                self.save_workspace_state();
                            }
                        } else if !drag.moved {
                            self.handle_agent_action(desktop::AgentAction::Group(id));
                        }
                    }
                    DragSource::Tab(key) if drag.moved && !self.write_busy() => {
                        self.drop_tab(key, mouse.column, mouse.row)
                    }
                    _ => {}
                }
                true
            }
            _ => false,
        }
    }

    fn drop_tab(&mut self, from: TabKey, column: u16, row: u16) {
        use workspace_tabs::TabAction;
        let main_target = self
            .workspace_tab_hits
            .action_at(column, row)
            .and_then(|action| match action {
                TabAction::Activate(id) | TabAction::Close(id) => Some(TabKey::Document(id)),
                TabAction::ActivateTerminal(id) | TabAction::CloseTerminal(id) => {
                    Some(TabKey::Terminal(id))
                }
                TabAction::FocusPreview => Some(TabKey::Transient),
                _ => None,
            });
        let dock_target = self
            .terminal_tab_hits
            .action_at(column, row)
            .and_then(|action| match action {
                TerminalTabAction::Activate(id) | TerminalTabAction::Close(id) => {
                    Some(TabKey::Terminal(id))
                }
                _ => None,
            });
        if self.agent_desktop() {
            if let TabKey::Terminal(id) = from {
                let root = terminal_sessions::TerminalSessions::root_key(self.files.root());
                if let Some(
                    desktop::AgentAction::Group(gid)
                    | desktop::AgentAction::ToggleGroup(gid)
                    | desktop::AgentAction::Menu(gid, true),
                ) = self.agent_hits.action_at(column, row)
                {
                    if let Some(name) = self.terminals.group(&root, gid).map(|g| g.name.clone()) {
                        self.set_session_group(id, &name);
                    }
                    return;
                }
                let target = match self.agent_hits.action_at(column, row) {
                    Some(
                        desktop::AgentAction::Select(to) | desktop::AgentAction::Menu(to, false),
                    ) => Some((to, false)),
                    _ => match dock_target {
                        Some(TabKey::Terminal(to)) => Some((to, false)),
                        _ => None,
                    },
                };
                if let Some((to, group)) = target {
                    let root = terminal_sessions::TerminalSessions::root_key(self.files.root());
                    if self.terminals.move_session(&root, id, to, group) {
                        self.desktop.agent_reveal_selection = true;
                        self.save_workspace_state();
                    }
                }
            }
            return;
        }
        let detached = self.detached_terminal_id();
        let unified = self.terminals_in_main_group();
        let is_terminal = matches!(from, TabKey::Terminal(_));
        if let TabKey::Terminal(id) = from {
            if detached == Some(id) {
                if main_target.is_some_and(|target| target != from) {
                    self.clear_detached_terminal();
                    self.layout_state
                        .set_terminal_position(layout_state::TerminalPosition::Main);
                    self.activate_terminal_tab(id);
                    self.session.status = "Terminal merged into workspace tabs".into();
                }
                return;
            }
        }
        let group = if unified || !is_terminal {
            self.main_tab_group()
        } else {
            self.terminal_tab_group()
        };
        let keys: Vec<_> = group.items.iter().map(|item| item.key).collect();
        if let Some(to) = if unified || !is_terminal {
            main_target
        } else {
            dock_target
        } {
            if self.tab_interaction.reorder(&keys, from, to) {
                self.session.status = "Tab moved".into();
            }
            return;
        }
        let TabKey::Terminal(id) = from else {
            return;
        };
        if !keys.contains(&from) {
            return;
        }
        if !unified {
            if main_target.is_none() {
                return;
            }
            if self.terminal_tab_group().items.len() != 1 {
                self.session.status = "Use Tabs layout to merge this terminal group first".into();
                return;
            }
            self.layout_state
                .set_terminal_position(layout_state::TerminalPosition::Main);
            self.activate_terminal_tab(id);
            self.session.status = "Terminal merged into workspace tabs".into();
            return;
        }
        if detached.is_some() {
            self.session.status =
                "This layout supports two groups; merge the detached tab first".into();
            return;
        }
        let Some(area) = self
            .terminals
            .active
            .as_ref()
            .filter(|term| term.id == id && term.is_visible())
            .map(|term| term.area)
        else {
            return;
        };
        if !area.contains(ratatui::layout::Position::new(column, row)) {
            return;
        }
        let left = column.saturating_sub(area.x);
        let right = area.right().saturating_sub(column.saturating_add(1));
        let top = row.saturating_sub(area.y);
        let bottom = area.bottom().saturating_sub(row.saturating_add(1));
        use layout_state::SplitAxis;
        let edge = if left < 6 {
            Some((SplitAxis::Columns, true))
        } else if right < 6 {
            Some((SplitAxis::Columns, false))
        } else if top < 2 {
            Some((SplitAxis::Rows, true))
        } else if bottom < 2 {
            Some((SplitAxis::Rows, false))
        } else {
            None
        };
        if let Some((axis, first)) = edge {
            self.tab_interaction.detached = Some(id);
            self.tab_interaction.main_selected = None;
            self.layout_state.dock_custom(axis, first);
            self.session.status = "Independent terminal split created".into();
        }
    }

    pub(super) fn terminals_in_main_group(&self) -> bool {
        // Documents and PTYs are now presented on separate desktops.
        false
    }

    pub(super) fn terminal_tab_group(&self) -> TabGroup {
        let allowed = self.agent_desktop().then(|| self.agent_session_ids());
        let active = self
            .terminals
            .active
            .as_ref()
            .map(|t| t.id)
            .filter(|id| allowed.as_ref().is_none_or(|ids| ids.contains(id)));
        let mut items: Vec<_> = self
            .terminals
            .inactive()
            .iter()
            .chain(self.terminals.active.iter())
            .filter(|term| allowed.as_ref().is_none_or(|ids| ids.contains(&term.id)))
            .map(|term| TabItem {
                key: TabKey::Terminal(term.id),
                label: {
                    let title = term.draw_tab_title();
                    if self.agent_desktop() && Self::agent_session_badge(term).1 {
                        format!("*{title}")
                    } else {
                        title
                    }
                },
                ended: term.ended.load(std::sync::atomic::Ordering::Acquire),
                history: if Some(term.id) == active {
                    term.scrollback_position()
                } else {
                    0
                },
            })
            .collect();
        if let Some(ids) = allowed {
            items.sort_by_key(|item| match item.key {
                TabKey::Terminal(id) => ids.iter().position(|x| *x == id).unwrap_or(usize::MAX),
                _ => usize::MAX,
            });
        } else {
            items.sort_by_key(|item| match item.key {
                TabKey::Terminal(id) => id,
                _ => 0,
            });
            self.tab_interaction.sort(&mut items);
        }
        TabGroup {
            items,
            active: active.map(TabKey::Terminal),
        }
    }

    pub(super) fn main_tab_group(&self) -> TabGroup {
        let mut name_counts = HashMap::new();
        for tab in self.workspace_tabs.tabs() {
            *name_counts.entry(tab.path().file_name()).or_insert(0usize) += 1;
        }
        let mut items: Vec<_> = self
            .workspace_tabs
            .tabs()
            .iter()
            .map(|tab| {
                let path = tab.path();
                let label = if name_counts.get(&path.file_name()).copied().unwrap_or(0) > 1 {
                    path.strip_prefix(self.files.root())
                        .unwrap_or(path)
                        .display()
                        .to_string()
                } else {
                    path.file_name()
                        .unwrap_or(path.as_os_str())
                        .to_string_lossy()
                        .into_owned()
                };
                let label = match &tab.content {
                    workspace_tabs::TabContent::File(_) if self.editor_path_dirty(path) => {
                        format!("{label} •")
                    }
                    workspace_tabs::TabContent::File(_) => label,
                    workspace_tabs::TabContent::WorkingDiff { side, .. } => format!(
                        "{} · {label}",
                        if *side == DiffSide::Staged { "S" } else { "U" }
                    ),
                };
                TabItem {
                    key: TabKey::Document(tab.id),
                    label,
                    ended: false,
                    history: 0,
                }
            })
            .collect();
        let mut active = self.active_workspace_tab().map(TabKey::Document);
        if active.is_none() {
            if let Some(label) = self
                .transient_workspace_label()
                .or_else(|| self.terminals_in_main_group().then(|| "Workspace".into()))
            {
                items.push(TabItem {
                    key: TabKey::Transient,
                    label,
                    ended: false,
                    history: 0,
                });
                active = Some(TabKey::Transient);
            }
        }
        if self.terminals_in_main_group() {
            let mut terminals = self.terminal_tab_group();
            for item in &mut terminals.items {
                item.label = format!(">_ {}{}", item.label, if item.ended { "!" } else { "" });
            }
            if let Some(detached) = self.detached_terminal_id() {
                terminals
                    .items
                    .retain(|item| item.key != TabKey::Terminal(detached));
            }
            if let Some(id) = self.main_terminal_id() {
                active = Some(TabKey::Terminal(id));
            }
            items.extend(terminals.items);
        }
        self.tab_interaction.sort(&mut items);
        TabGroup { items, active }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reorder_mixed_keys_and_keep_other_group_positions() {
        let a = TabKey::Document(1);
        let b = TabKey::Terminal(1);
        let c = TabKey::Document(2);
        let mut state = TabInteraction::default();
        assert!(state.reorder(&[a, c, b], b, a));
        assert_eq!(state.order, vec![b, a, c]);
        assert!(state.reorder(&[a, c], a, c));
        assert_eq!(state.order, vec![b, c, a]);
        state.forget(b);
        assert_eq!(state.order, vec![c, a]);
        assert!(!state.reorder(&[a, c], a, TabKey::Transient));
    }

    #[test]
    fn typed_keys_do_not_alias_across_document_and_session_stores() {
        let item = |key| TabItem {
            key,
            label: "same".into(),
            ended: false,
            history: 0,
        };
        let group = TabGroup {
            items: vec![
                item(TabKey::Document(1)),
                item(TabKey::Terminal(1)),
                item(TabKey::Transient),
            ],
            active: Some(TabKey::Terminal(1)),
        };
        assert_eq!(group.adjacent(true), Some(TabKey::Document(1)));
        assert_eq!(group.adjacent(false), Some(TabKey::Transient));
        assert_ne!(TabKey::Document(1), TabKey::Terminal(1));
    }
}
