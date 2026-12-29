//! Dormant terminal launch metadata; no serialized command or environment.
use std::path::{Path, PathBuf};

/// Dormant metadata, never a serialized command line or live process.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct RestorableTab {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) runtime_id: Option<String>,
    #[serde(default)]
    pub(crate) context_binding: crate::group_context::Binding,
    pub(crate) profile_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) sidebar_rank: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) sidebar_group: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) session_alias: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) agent_name: Option<String>,
    pub(crate) label: String,
    pub(crate) initial_cwd: PathBuf,
    pub(crate) reported_cwd: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) process_cwd: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) history: Option<super::HistorySnapshot>,
}

impl RestorableTab {
    /// Recognizable display name: explicit user alias, then stable Agent name, then fallback label.
    pub(crate) fn display_name(&self) -> &str {
        self.session_alias
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| self.agent_name.as_deref().filter(|s| !s.trim().is_empty()))
            .unwrap_or(&self.label)
    }

    /// A named, previously persistent Agent bound to a Group can be started
    /// again without reusing its old process or native conversation.
    pub(crate) fn offline_group_agent(&self) -> bool {
        self.runtime_id.is_some()
            && self.context_binding.id().is_some()
            && self.sidebar_group.is_some()
            && self
                .profile_id
                .as_deref()
                .is_some_and(|p| !p.trim().is_empty())
            && self
                .agent_name
                .as_deref()
                .is_some_and(|n| !n.trim().is_empty())
    }

    /// Ephemeral hit target identity, not a persisted or delivery identity.
    pub(crate) fn offline_hit(&self) -> Option<u64> {
        use std::hash::{Hash, Hasher};
        if !self.offline_group_agent() {
            return None;
        }
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.runtime_id.hash(&mut hasher);
        Some(hasher.finish())
    }

    pub(crate) fn directory(&self) -> &Path {
        self.process_cwd
            .as_deref()
            .or(self.reported_cwd.as_deref())
            .unwrap_or(&self.initial_cwd)
    }

    pub(crate) fn menu_label(&self) -> String {
        let label: String = self
            .display_name()
            .chars()
            .filter(|c| !c.is_control())
            .take(128)
            .collect();
        let directory: String = self
            .directory()
            .to_string_lossy()
            .chars()
            .filter(|c| !c.is_control())
            .collect();
        format!(
            "{} {label} · {}: {directory}",
            if self.runtime_id.is_some() {
                "Reattach"
            } else {
                "Relaunch"
            },
            if self.process_cwd.is_some() {
                "process cwd"
            } else if self.reported_cwd.is_some() {
                "reported cwd"
            } else {
                "initial cwd"
            }
        )
    }
}
