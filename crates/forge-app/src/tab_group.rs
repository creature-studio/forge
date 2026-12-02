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
}

struct TabDrag {
    key: TabKey,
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

    pub(super) fn forget(&mut self, key: TabKey) {
        self.order.retain(|item| *item != key);
        if self.drag.as_ref().is_some_and(|drag| drag.key == key) {
            self.drag = None;
        }
    }

    pub(super) fn dragging(&self, key: TabKey) -> bool {
        self.drag
            .as_ref()
            .is_some_and(|drag| drag.key == key && drag.moved)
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
    pub(super) fn begin_tab_drag(&mut self, key: TabKey, mouse: MouseEvent) {
        if key == TabKey::Transient || self.write_busy() {
            return;
        }
        self.tab_interaction.drag = Some(TabDrag {
            key,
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
                if drag.moved && !self.write_busy() {
                    self.drop_tab(drag.key, mouse.column, mouse.row);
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
        let unified = self.terminals_in_main_group();
        let is_terminal = matches!(from, TabKey::Terminal(_));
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
        if !unified && main_target.is_none() {
            return;
        }
        if self.terminal_tab_group().items.len() != 1 {
            self.session.status =
                "Individual split needs independent terminal groups; other sessions unchanged"
                    .into();
            return;
        }
        if !unified {
            self.layout_state
                .set_terminal_position(layout_state::TerminalPosition::Main);
            self.activate_terminal_tab(id);
            self.session.status = "Terminal merged into workspace tabs".into();
            return;
        }
        // The current unified PTY occupies the main workspace. Edges of
        // that area create a split, never edges of the entire application.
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
        let right = area.right().saturating_sub(column + 1);
        let top = row.saturating_sub(area.y);
        let bottom = area.bottom().saturating_sub(row + 1);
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
            self.layout_state.dock_custom(axis, first);
            self.session.status = "Terminal split created".into();
        }
    }

    pub(super) fn terminals_in_main_group(&self) -> bool {
        self.layout_state.terminal_position() == layout_state::TerminalPosition::Main
    }

    pub(super) fn terminal_tab_group(&self) -> TabGroup {
        let active = self.terminals.active.as_ref().map(|t| t.id);
        let mut items: Vec<_> = self
            .terminals
            .inactive()
            .iter()
            .chain(self.terminals.active.iter())
            .map(|term| TabItem {
                key: TabKey::Terminal(term.id),
                label: term.draw_tab_title(),
                ended: term.ended.load(std::sync::atomic::Ordering::Acquire),
                history: if Some(term.id) == active {
                    term.scrollback_position()
                } else {
                    0
                },
            })
            .collect();
        items.sort_by_key(|item| match item.key {
            TabKey::Terminal(id) => id,
            _ => 0,
        });
        self.tab_interaction.sort(&mut items);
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
            if self
                .terminals
                .active
                .as_ref()
                .is_some_and(|t| t.is_visible())
            {
                active = terminals.active;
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
