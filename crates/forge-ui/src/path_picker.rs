//! Reusable, non-recursive path selection model. The host owns I/O scheduling.
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathPickerMode {
    Directory,
    File,
    Any,
}

#[derive(Clone, Debug)]
pub struct PathEntry {
    pub path: PathBuf,
    pub directory: bool,
}

#[derive(Clone, Debug)]
pub struct PathPicker {
    directory: PathBuf,
    mode: PathPickerMode,
    show_hidden: bool,
}

impl PathPicker {
    pub fn new(directory: PathBuf, mode: PathPickerMode) -> Self {
        Self {
            directory,
            mode,
            show_hidden: false,
        }
    }

    pub fn directory(&self) -> &Path {
        &self.directory
    }

    pub fn set_directory(&mut self, directory: PathBuf) {
        self.directory = directory;
    }

    pub fn toggle_hidden(&mut self) {
        self.show_hidden = !self.show_hidden;
    }

    pub fn shows_hidden(&self) -> bool {
        self.show_hidden
    }

    /// Keep native paths intact; display names are never used as identity.
    /// Call from a blocking I/O worker, not a render or input handler.
    pub fn read(&self) -> std::io::Result<Vec<PathEntry>> {
        let mut entries = Vec::new();
        for entry in std::fs::read_dir(&self.directory)? {
            let Ok(entry) = entry else { continue };
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let directory = kind.is_dir() || (kind.is_symlink() && entry.path().is_dir());
            if directory || self.mode != PathPickerMode::Directory {
                entries.push(PathEntry {
                    path: entry.path(),
                    directory,
                });
            }
        }
        entries.sort_by(|a, b| {
            b.directory
                .cmp(&a.directory)
                .then_with(|| a.path.file_name().cmp(&b.path.file_name()))
        });
        Ok(entries)
    }

    pub fn matches(&self, entry: &PathEntry, query: &str) -> bool {
        let name = entry.path.file_name().unwrap_or_default().to_string_lossy();
        (self.show_hidden || !name.starts_with('.'))
            && name.to_lowercase().contains(&query.to_lowercase())
    }

    pub fn can_select(&self, entry: &PathEntry) -> bool {
        match self.mode {
            PathPickerMode::Directory => entry.directory,
            PathPickerMode::File => !entry.directory,
            PathPickerMode::Any => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn filter_and_mode_keep_navigation_independent() {
        let mut picker = PathPicker::new(PathBuf::from("/"), PathPickerMode::File);
        let dir = PathEntry {
            path: PathBuf::from("/.config"),
            directory: true,
        };
        let file = PathEntry {
            path: PathBuf::from("/README.md"),
            directory: false,
        };
        assert!(!picker.matches(&dir, ""));
        picker.toggle_hidden();
        assert!(picker.matches(&dir, "CONF"));
        assert!(!picker.can_select(&dir));
        assert!(picker.can_select(&file));
        assert!(picker.matches(&file, "read"));
        assert!(!picker.matches(&file, "other"));
    }
}
