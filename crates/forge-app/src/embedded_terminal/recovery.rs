//! Dormant terminal launch metadata; no serialized command or environment.
use std::path::{Path, PathBuf};

/// Dormant metadata, never a serialized command line or live process.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct RestorableTab {
    pub(crate) profile_id: Option<String>,
    pub(crate) label: String,
    pub(crate) initial_cwd: PathBuf,
    pub(crate) reported_cwd: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) process_cwd: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) history: Option<super::HistorySnapshot>,
}

impl RestorableTab {
    pub(crate) fn directory(&self) -> &Path {
        self.process_cwd
            .as_deref()
            .or(self.reported_cwd.as_deref())
            .unwrap_or(&self.initial_cwd)
    }

    pub(crate) fn menu_label(&self) -> String {
        let label: String = self
            .label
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
            "Restore {label} · {}: {directory}",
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
