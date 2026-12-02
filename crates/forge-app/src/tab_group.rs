//! Shared tab-group projection. Document buffers and PTYs stay owned by
//! their domain stores; a group only holds typed references and presentation.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TabKey {
    Document(workspace_tabs::TabId),
    Terminal(u64),
    Transient,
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
        TabGroup { items, active }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
