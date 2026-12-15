//! User configuration for Forge, separate from keyboard overrides.
#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};
use std::io;
use std::path::PathBuf;

/// One root for every Forge-owned user file. FORGE_HOME is an explicit
/// override for portable installations, test isolation and custom storage.
pub fn user_directory() -> Option<PathBuf> {
    let directory = match std::env::var_os("FORGE_HOME") {
        Some(path) => PathBuf::from(path),
        None => std::env::home_dir()?.join(".forge"),
    };
    directory.is_absolute().then_some(directory)
}

fn legacy_directory() -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|p| PathBuf::from(p).join(".config")))
        .or({
            #[cfg(windows)]
            {
                std::env::var_os("APPDATA").map(PathBuf::from)
            }
            #[cfg(not(windows))]
            {
                None
            }
        })
        .map(|p| p.join("forge"))
}

/// Migrate once, before any module reads its state. A populated new root
/// always wins. No fallback reads or overwrites of an existing destination.
/// On failure, retain the old directory and report the error.
pub fn migrate_user_directory() -> Result<(), String> {
    let destination =
        user_directory().ok_or("Forge home directory is unavailable or not absolute")?;
    if std::env::var_os("FORGE_HOME").is_none() {
        if let Some(source) = legacy_directory() {
            migrate_directory(&source, &destination).map_err(|e| {
                format!(
                    "Cannot migrate Forge data from {} to {}: {e}",
                    source.display(),
                    destination.display()
                )
            })?;
        }
    }
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        // History and user configuration may contain sensitive material.
        builder.mode(0o700);
    }
    builder.create(&destination).map_err(|e| {
        format!(
            "Cannot initialize Forge directory {}: {e}",
            destination.display()
        )
    })?;
    Ok(())
}

fn migrate_directory(source: &std::path::Path, destination: &std::path::Path) -> io::Result<()> {
    if source == destination {
        return Ok(());
    }
    match std::fs::symlink_metadata(destination) {
        Ok(_) => return Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let metadata = match std::fs::symlink_metadata(source) {
        Ok(metadata) => metadata,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    if !metadata.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "legacy Forge root is not a real directory",
        ));
    }
    // Both paths normally live in the same home directory. Atomic rename
    // preserves every file and permission. Cross-device errors are explicit.
    match std::fs::rename(source, destination) {
        Err(e) if e.kind() == io::ErrorKind::NotFound && destination.is_dir() => Ok(()),
        result => result,
    }
}

fn default_sticky() -> bool {
    true
}

fn default_compact() -> bool {
    true
}

/// Missing fields are compatible with older Forge configurations.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub terminal: TerminalConfig,
    pub ui_language: Language,
    pub terminal_restore: TerminalRestoreMode,
    pub terminal_history: bool,
    pub terminal_persistence: TerminalPersistence,
    /// Require explicit confirmation before quitting Forge.
    pub confirm_exit: bool,
    pub confirm_session_close: bool,
    /// Global live PTY budget; ended sessions do not count.
    pub max_live_sessions: usize,
    pub git: GitConfig,
    pub theme: Option<String>,
    /// Pin parent directories above scrolled Files / Git / History trees.
    #[serde(default = "default_sticky")]
    pub tree_sticky_scroll: bool,
    /// Merge expanded, single-child folder paths in Files and Git trees.
    #[serde(default = "default_compact")]
    pub compact_folders: bool,
    /// Flat file lists for all Source Control sections (legacy config key).
    pub history_flat_files: bool,
    /// Include dotfiles in the Files tree (Git tracked changes remain visible).
    pub show_hidden_files: bool,
    /// Soft-wrap code previews; enabled for existing installations by default.
    pub wrap_code: bool,
    /// Show compact Git/search navigation marks beside the preview.
    #[serde(alias = "show_minimap")]
    pub show_overview_ruler: bool,
    /// Last used workspace roots, most recent first (up to 12).
    pub recent_workspaces: Vec<PathBuf>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            terminal: TerminalConfig::default(),
            ui_language: Language::Auto,
            terminal_restore: TerminalRestoreMode::default(),
            terminal_history: true,
            terminal_persistence: TerminalPersistence::default(),
            confirm_exit: true,
            confirm_session_close: true,
            max_live_sessions: 16,
            git: GitConfig::default(),
            theme: None,
            tree_sticky_scroll: true,
            compact_folders: true,
            history_flat_files: false,
            show_hidden_files: false,
            wrap_code: true,
            show_overview_ruler: true,
            recent_workspaces: Vec::new(),
        }
    }
}

/// Select the backend for newly launched terminals. Existing processes
/// never migrate or terminate merely because a setting changes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TerminalPersistence {
    #[default]
    Off,
    Agents,
    All,
}
impl TerminalPersistence {
    pub fn next(self) -> Self {
        match self {
            Self::Off => Self::Agents,
            Self::Agents => Self::All,
            Self::All => Self::Off,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Agents => "Agents",
            Self::All => "All",
        }
    }
    pub fn retains(self, is_agent: bool) -> bool {
        matches!(self, Self::All) || (self == Self::Agents && is_agent)
    }
}

/// Controls fresh-shell restoration on explicit Terminal opening.
/// No application resume command is authorized by this preference.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TerminalRestoreMode {
    #[default]
    Auto,
    Ask,
    Manual,
}
impl TerminalRestoreMode {
    pub fn next(self) -> Self {
        match self {
            Self::Auto => Self::Ask,
            Self::Ask => Self::Manual,
            Self::Manual => Self::Auto,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Ask => "Ask",
            Self::Manual => "Manual",
        }
    }
}

/// Locale preference for interface strings and contextual agent replies.
/// Auto UI follows the process locale; Auto agent replies follow the UI.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Language {
    #[default]
    Auto,
    En,
    Zh,
    Ja,
    Fr,
}
impl Language {
    pub fn from_locale(locale: &str) -> Self {
        match locale
            .split(['_', '-', '.', '@'])
            .next()
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str()
        {
            "zh" => Self::Zh,
            "ja" => Self::Ja,
            "fr" => Self::Fr,
            _ => Self::En,
        }
    }
    pub fn resolved(self) -> Self {
        if self != Self::Auto {
            return self;
        }
        let locale = ["LC_ALL", "LC_MESSAGES", "LANG"]
            .into_iter()
            .find_map(|key| std::env::var(key).ok().filter(|v| !v.is_empty()));
        Self::from_locale(locale.as_deref().unwrap_or("en"))
    }
    pub fn pick(
        self,
        en: &'static str,
        zh: &'static str,
        ja: &'static str,
        fr: &'static str,
    ) -> &'static str {
        match self.resolved() {
            Self::Zh => zh,
            Self::Ja => ja,
            Self::Fr => fr,
            _ => en,
        }
    }
    pub fn next(self) -> Self {
        match self {
            Self::Auto => Self::En,
            Self::En => Self::Zh,
            Self::Zh => Self::Ja,
            Self::Ja => Self::Fr,
            Self::Fr => Self::Auto,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::En => "English",
            Self::Zh => "简体中文",
            Self::Ja => "日本語",
            Self::Fr => "Français",
        }
    }
    pub fn prompt_name(self) -> &'static str {
        self.pick("English", "Simplified Chinese", "Japanese", "French")
    }
}
impl Config {
    pub fn agent_reply_language(&self) -> Language {
        if self.terminal.agent_response_language == Language::Auto {
            self.ui_language.resolved()
        } else {
            self.terminal.agent_response_language
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TerminalConfig {
    pub default_profile: Option<String>,
    /// Explicit default for context-driven agent sessions; never a shell fallback.
    pub default_agent_profile: Option<String>,
    /// Native model IDs by built-in client name, scoped to new orchestrated sessions.
    pub leader_models: std::collections::BTreeMap<String, String>,
    pub worker_models: std::collections::BTreeMap<String, String>,
    pub agent_response_language: Language,
    pub profiles: std::collections::BTreeMap<String, ShellProfileConfig>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShellProfileConfig {
    /// Leader-only suffix. Empty selects manual loading, absent keeps native discovery.
    pub leader_args: Option<Vec<String>>,
    #[serde(alias = "title")]
    pub name: Option<String>,
    /// Explicit classification; absent retains executable-name discovery.
    pub agent: Option<bool>,
    pub command: PathBuf,
    pub args: Vec<String>,
    /// Optional initial prompt arguments. A single literal {prompt} token is replaced.
    pub prompt_args: Option<Vec<String>>,
    pub env: std::collections::BTreeMap<String, String>,
    pub cwd: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct GitConfig {
    pub blame: BlameConfig,
    pub show_unstaged_gutter: bool,
    pub show_staged_gutter: bool,
}
impl Default for GitConfig {
    fn default() -> Self {
        Self {
            blame: BlameConfig::default(),
            show_unstaged_gutter: true,
            show_staged_gutter: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct BlameConfig {
    pub enabled: bool,
    pub show_inline: bool,
    pub show_popup: bool,
    pub show_uncommitted: bool,
}

impl Default for BlameConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            show_inline: false,
            show_popup: true,
            show_uncommitted: true,
        }
    }
}

impl Config {
    pub fn path() -> Option<PathBuf> {
        user_directory().map(|p| p.join("config.toml"))
    }

    pub fn parse(content: &str) -> Result<Self, String> {
        toml::from_str(content).map_err(|e| e.to_string())
    }

    // The old environment opt-in is a migration default only. Once the
    // user saves a preference, Settings wins even in the same shell.
    fn parse_with_legacy_persistence(content: &str, legacy_opt_in: bool) -> Result<Self, String> {
        let mut table: toml::Table = toml::from_str(content).map_err(|e| e.to_string())?;
        if legacy_opt_in && !table.contains_key("terminal_persistence") {
            table.insert(
                "terminal_persistence".into(),
                toml::Value::String("all".into()),
            );
        }
        toml::Value::Table(table)
            .try_into()
            .map_err(|e: toml::de::Error| e.to_string())
    }

    pub fn load_checked() -> Result<Self, String> {
        let path = Self::path().ok_or("Forge home directory is unavailable")?;
        let legacy_opt_in =
            std::env::var_os("FORGE_PERSISTENT_TERMINALS").is_some_and(|v| v == "1");
        match std::fs::read_to_string(&path) {
            Ok(content) => Self::parse_with_legacy_persistence(&content, legacy_opt_in)
                .map_err(|e| format!("{}: {e}", path.display())),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                Self::parse_with_legacy_persistence("", legacy_opt_in)
            }
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    pub fn load_default() -> Self {
        Self::load_checked().unwrap_or_default()
    }

    /// Preserve unrelated settings and fail visibly instead of reporting a
    /// successful toggle that would be lost after restart.
    pub fn save_sticky_scroll(&self) -> Result<(), String> {
        self.save()
    }

    /// Preserve unrelated TOML keys when changing preferences.
    pub fn save(&self) -> Result<(), String> {
        self.save_change(None)
    }

    /// Update one profile without serializing unrelated in-memory settings.
    pub fn update_agent(
        &mut self,
        id: &str,
        profile: Option<ShellProfileConfig>,
    ) -> Result<(), String> {
        self.save_change(Some((id, profile.as_ref())))?;
        if let Some(profile) = profile {
            self.terminal.profiles.insert(id.to_owned(), profile);
        } else {
            self.terminal.profiles.remove(id);
            if self.terminal.default_agent_profile.as_deref() == Some(id) {
                self.terminal.default_agent_profile = None;
            }
        }
        Ok(())
    }

    fn save_change(
        &self,
        change: Option<(&str, Option<&ShellProfileConfig>)>,
    ) -> Result<(), String> {
        let path = Self::path().ok_or("Forge home directory is unavailable")?;
        let mut table: toml::Table = match std::fs::read_to_string(&path) {
            Ok(content) => toml::from_str(&content)
                .map_err(|e| format!("Cannot update invalid config: {e}"))?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => toml::Table::new(),
            Err(e) => return Err(e.to_string()),
        };
        if let Some((id, profile)) = change {
            self.patch_profile(&mut table, id, profile)?;
            return Self::write_table(path, table);
        }
        table.insert(
            "ui_language".into(),
            toml::Value::try_from(self.ui_language).map_err(|e| e.to_string())?,
        );
        table.insert(
            "tree_sticky_scroll".into(),
            toml::Value::Boolean(self.tree_sticky_scroll),
        );
        table.insert(
            "compact_folders".into(),
            toml::Value::Boolean(self.compact_folders),
        );
        table.insert(
            "history_flat_files".into(),
            toml::Value::Boolean(self.history_flat_files),
        );
        table.insert(
            "show_hidden_files".into(),
            toml::Value::Boolean(self.show_hidden_files),
        );
        table.insert("wrap_code".into(), toml::Value::Boolean(self.wrap_code));
        table.remove("show_minimap");
        table.insert(
            "show_overview_ruler".into(),
            toml::Value::Boolean(self.show_overview_ruler),
        );
        table.insert(
            "confirm_session_close".into(),
            toml::Value::Boolean(self.confirm_session_close),
        );
        table.insert(
            "max_live_sessions".into(),
            toml::Value::Integer(self.max_live_sessions.clamp(1, 64) as i64),
        );
        table.insert(
            "confirm_exit".into(),
            toml::Value::Boolean(self.confirm_exit),
        );
        table.insert(
            "terminal_history".into(),
            toml::Value::Boolean(self.terminal_history),
        );
        table.insert(
            "terminal_persistence".into(),
            toml::Value::String(self.terminal_persistence.label().to_ascii_lowercase()),
        );
        table.insert(
            "terminal_restore".into(),
            toml::Value::String(self.terminal_restore.label().to_ascii_lowercase()),
        );
        table.insert(
            "recent_workspaces".into(),
            toml::Value::Array(
                self.recent_workspaces
                    .iter()
                    .map(|path| toml::Value::String(path.to_string_lossy().into_owned()))
                    .collect(),
            ),
        );
        // Update only the explicitly managed keys. Preserve [git.blame] and
        // all unknown plugin/custom preferences in the same configuration.
        let git = table
            .entry("git")
            .or_insert_with(|| toml::Value::Table(toml::Table::new()));
        let git = git
            .as_table_mut()
            .ok_or("Cannot save config: [git] must be a table")?;
        git.insert(
            "show_staged_gutter".into(),
            toml::Value::Boolean(self.git.show_staged_gutter),
        );
        git.insert(
            "show_unstaged_gutter".into(),
            toml::Value::Boolean(self.git.show_unstaged_gutter),
        );
        if let Some(theme) = &self.theme {
            table.insert("theme".into(), toml::Value::String(theme.clone()));
        } else {
            table.remove("theme");
        }
        let terminal = table
            .entry("terminal")
            .or_insert_with(|| toml::Value::Table(toml::Table::new()))
            .as_table_mut()
            .ok_or("Cannot save config: [terminal] must be a table")?;
        if let Some(profile) = &self.terminal.default_profile {
            terminal.insert(
                "default_profile".into(),
                toml::Value::String(profile.clone()),
            );
        } else {
            terminal.remove("default_profile");
        }
        if let Some(profile) = &self.terminal.default_agent_profile {
            terminal.insert(
                "default_agent_profile".into(),
                toml::Value::String(profile.clone()),
            );
        } else {
            terminal.remove("default_agent_profile");
        }
        terminal.insert(
            "agent_response_language".into(),
            toml::Value::try_from(self.terminal.agent_response_language)
                .map_err(|e| e.to_string())?,
        );
        Self::write_table(path, table)
    }

    fn patch_profile(
        &self,
        table: &mut toml::Table,
        id: &str,
        profile: Option<&ShellProfileConfig>,
    ) -> Result<(), String> {
        let terminal = table
            .entry("terminal")
            .or_insert_with(|| toml::Value::Table(Default::default()))
            .as_table_mut()
            .ok_or("Invalid terminal configuration")?;
        let profiles = terminal
            .entry("profiles")
            .or_insert_with(|| toml::Value::Table(Default::default()))
            .as_table_mut()
            .ok_or("Invalid profiles")?;
        let existing = profiles
            .get(id)
            .cloned()
            .map(toml::Value::try_into::<ShellProfileConfig>)
            .transpose()
            .map_err(|e| e.to_string())?;
        if existing.as_ref() != self.terminal.profiles.get(id) {
            return Err("Profile changed on disk. Reload config before editing.".into());
        }
        if let Some(profile) = profile {
            let item = profiles
                .entry(id)
                .or_insert_with(|| toml::Value::Table(Default::default()))
                .as_table_mut()
                .ok_or("Invalid profile")?;
            item.remove("title");
            item.remove("leader_args");
            let value = toml::Value::try_from(profile).map_err(|e| e.to_string())?;
            item.extend(value.as_table().ok_or("Invalid profile")?.clone());
        } else {
            profiles.remove(id);
            if terminal
                .get("default_agent_profile")
                .and_then(|v| v.as_str())
                == Some(id)
            {
                terminal.remove("default_agent_profile");
            }
        }
        Ok(())
    }

    fn write_table(path: PathBuf, table: toml::Table) -> Result<(), String> {
        let text = toml::to_string_pretty(&table).map_err(|e| e.to_string())?;
        let parent = path.parent().ok_or("Invalid configuration path")?;
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        let temp = path.with_extension(format!("toml.tmp-{}", std::process::id()));
        std::fs::write(&temp, text).map_err(|e| e.to_string())?;
        if let Err(e) = std::fs::rename(&temp, &path) {
            let _ = std::fs::remove_file(&temp);
            return Err(e.to_string());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn edits_preserve_other_settings_and_reject_stale_profile_changes() {
        let source = r#"
            [terminal]
            default_agent_profile = "demo"
            [terminal.profiles.demo]
            agent = true
            title = "Demo"
            command = "sample"
            leader_args = ["--role", "{prompt}"]
            plugin_flag = true
            [terminal.profiles.demo.env]
            LANG = "C"
            [terminal.profiles.other]
            command = "other"
        "#;
        let mut table: toml::Table = toml::from_str(source).unwrap();
        let config: Config = toml::from_str(source).unwrap();
        let mut edit = config.terminal.profiles["demo"].clone();
        edit.name = Some("Renamed".into());
        edit.leader_args = None;
        config
            .patch_profile(&mut table, "demo", Some(&edit))
            .unwrap();
        let demo = &table["terminal"]["profiles"]["demo"];
        assert_eq!(demo["plugin_flag"].as_bool(), Some(true));
        assert_eq!(demo["env"]["LANG"].as_str(), Some("C"));
        assert!(demo.get("leader_args").is_none());
        assert!(config.patch_profile(&mut table, "demo", None).is_err());
        let latest: Config = table.clone().try_into().unwrap();
        latest.patch_profile(&mut table, "demo", None).unwrap();
        assert!(table["terminal"].get("default_agent_profile").is_none());
        assert!(table["terminal"]["profiles"].get("other").is_some());
    }

    #[test]
    fn agent_language_preferences_are_independent_and_backward_compatible() {
        let defaults = Config::parse("").unwrap();
        assert_eq!(defaults.ui_language, Language::Auto);
        assert_eq!(defaults.terminal.agent_response_language, Language::Auto);
        assert_eq!(Language::from_locale("zh_CN.UTF-8"), Language::Zh);
        assert_eq!(Language::from_locale("ja-JP"), Language::Ja);
        assert_eq!(Language::from_locale("fr_FR@euro"), Language::Fr);
        assert_eq!(Language::from_locale("C.UTF-8"), Language::En);
        let mut config =
            Config::parse("ui_language = \"zh\"\n[terminal]\nagent_response_language = \"fr\"")
                .unwrap();
        assert_eq!(config.agent_reply_language(), Language::Fr);
        let again = Config::parse(&toml::to_string(&config).unwrap()).unwrap();
        assert_eq!(again.ui_language, Language::Zh);
        assert_eq!(again.agent_reply_language(), Language::Fr);
        config.terminal.agent_response_language = Language::Auto;
        assert_eq!(config.agent_reply_language(), Language::Zh);
    }

    #[test]
    fn session_preferences_are_compatible_with_old_configs() {
        let defaults = Config::parse("").unwrap();
        assert!(defaults.confirm_session_close);
        assert_eq!(defaults.max_live_sessions, 16);
        let config =
            Config::parse("confirm_session_close = false\nmax_live_sessions = 32").unwrap();
        let again = Config::parse(&toml::to_string(&config).unwrap()).unwrap();
        assert!(!again.confirm_session_close);
        assert_eq!(again.max_live_sessions, 32);
    }

    #[test]
    fn confirm_exit_defaults_on_and_can_be_disabled() {
        assert!(Config::parse("").unwrap().confirm_exit);
        let config = Config::parse("confirm_exit = false").unwrap();
        assert!(!config.confirm_exit);
        assert!(
            !Config::parse(&toml::to_string(&config).unwrap())
                .unwrap()
                .confirm_exit
        );
    }

    #[test]
    fn saved_persistence_wins_over_legacy_environment_opt_in() {
        assert_eq!(
            Config::parse_with_legacy_persistence("", true)
                .unwrap()
                .terminal_persistence,
            TerminalPersistence::All
        );
        for mode in [
            TerminalPersistence::Off,
            TerminalPersistence::Agents,
            TerminalPersistence::All,
        ] {
            let text = format!(
                "terminal_persistence = \"{}\"",
                mode.label().to_ascii_lowercase()
            );
            assert_eq!(
                Config::parse_with_legacy_persistence(&text, true)
                    .unwrap()
                    .terminal_persistence,
                mode
            );
        }
    }

    #[test]
    fn terminal_persistence_roundtrips_and_matches_launch_kind() {
        assert_eq!(
            Config::parse("").unwrap().terminal_persistence,
            TerminalPersistence::Off
        );
        for (mode, shell, agent) in [
            (TerminalPersistence::Off, false, false),
            (TerminalPersistence::Agents, false, true),
            (TerminalPersistence::All, true, true),
        ] {
            let config = Config::parse(&format!(
                "terminal_persistence = \"{}\"",
                mode.label().to_ascii_lowercase()
            ))
            .unwrap();
            assert_eq!(config.terminal_persistence, mode);
            assert_eq!(mode.retains(false), shell);
            assert_eq!(mode.retains(true), agent);
            assert_eq!(
                Config::parse(&toml::to_string(&config).unwrap())
                    .unwrap()
                    .terminal_persistence,
                mode
            );
        }
        assert_eq!(
            TerminalPersistence::Off.next().next().next(),
            TerminalPersistence::Off
        );
    }

    #[test]
    fn terminal_restore_mode_defaults_and_roundtrips() {
        assert_eq!(
            Config::parse("").unwrap().terminal_restore,
            TerminalRestoreMode::Auto
        );
        for mode in [
            TerminalRestoreMode::Auto,
            TerminalRestoreMode::Ask,
            TerminalRestoreMode::Manual,
        ] {
            let config = Config {
                terminal_restore: mode,
                ..Config::default()
            };
            assert_eq!(
                Config::parse(&toml::to_string(&config).unwrap())
                    .unwrap()
                    .terminal_restore,
                mode
            );
        }
        assert_eq!(
            TerminalRestoreMode::Auto.next().next().next(),
            TerminalRestoreMode::Auto
        );
    }

    #[test]
    fn terminal_profiles_roundtrip_and_legacy_config_defaults() {
        let legacy: Config = toml::from_str("wrap_code = true").unwrap();
        assert!(legacy.terminal.default_profile.is_none());
        assert!(legacy.terminal.profiles.is_empty());
        let config: Config = toml::from_str(
            r#"
[terminal]
default_profile = "work"
[terminal.profiles.work]
name = "Work Bash"
command = "/bin/bash"
args = ["-i"]
cwd = "/tmp"
[terminal.profiles.work.env]
FORGE_TEST = "yes"
[terminal.profiles.custom]
title = "My Agent"
command = "custom-cli"
agent = true
args = ["--model", "custom"]
"#,
        )
        .unwrap();
        let p = &config.terminal.profiles["work"];
        assert_eq!(p.args, ["-i"]);
        assert_eq!(p.agent, None);
        let custom = &config.terminal.profiles["custom"];
        assert_eq!(custom.name.as_deref(), Some("My Agent"));
        assert_eq!(custom.agent, Some(true));
        assert_eq!(p.env["FORGE_TEST"], "yes");
        assert_eq!(p.cwd.as_deref(), Some(std::path::Path::new("/tmp")));
        let again: Config = toml::from_str(&toml::to_string(&config).unwrap()).unwrap();
        assert_eq!(again.terminal.default_profile.as_deref(), Some("work"));
        assert_eq!(again.terminal.profiles["custom"].agent, Some(true));
        assert_eq!(
            again.terminal.profiles["work"].command,
            PathBuf::from("/bin/bash")
        );
    }
    #[test]
    fn focus_ruler_defaults_on_and_can_be_persistently_disabled() {
        let old: Config = toml::from_str("wrap_code = true").unwrap();
        assert!(old.show_overview_ruler);
        let off: Config = toml::from_str("show_overview_ruler = false").unwrap();
        assert!(!off.show_overview_ruler);
        let encoded = toml::to_string(&off).unwrap();
        assert!(
            !toml::from_str::<Config>(&encoded)
                .unwrap()
                .show_overview_ruler
        );
    }

    #[test]
    fn code_wrap_is_enabled_for_old_files_and_persists_disabled() {
        let old: Config = toml::from_str("theme = 'current'").unwrap();
        assert!(old.wrap_code);
        let disabled: Config = toml::from_str("wrap_code = false").unwrap();
        assert!(!disabled.wrap_code);
        let encoded = toml::to_string(&disabled).unwrap();
        assert!(!toml::from_str::<Config>(&encoded).unwrap().wrap_code);
    }

    #[test]
    fn defaults_and_old_configuration() {
        assert!(Config::default().tree_sticky_scroll);
        let old: Config = toml::from_str("theme = 'classic'").unwrap();
        assert!(old.tree_sticky_scroll);
        assert_eq!(old.theme.as_deref(), Some("classic"));
        let off: Config = toml::from_str("tree_sticky_scroll = false").unwrap();
        assert!(!off.tree_sticky_scroll);
        assert!(!off.show_hidden_files);
        assert!(
            off.compact_folders,
            "old configurations default to compact folders"
        );
        let verbose: Config = toml::from_str("compact_folders = false").unwrap();
        assert!(!verbose.compact_folders);
        let shown: Config = toml::from_str("show_hidden_files = true").unwrap();
        assert!(shown.show_hidden_files);
    }

    #[test]
    fn history_file_view_defaults_to_tree_and_roundtrips_flat() {
        let old: Config = toml::from_str("theme = 'classic'").unwrap();
        assert!(!old.history_flat_files);
        let flat: Config = toml::from_str("history_flat_files = true").unwrap();
        assert!(flat.history_flat_files);
        let encoded = toml::to_string(&flat).unwrap();
        assert!(
            toml::from_str::<Config>(&encoded)
                .unwrap()
                .history_flat_files
        );
    }

    #[test]
    fn dual_git_gutter_layers_default_on_and_can_be_disabled_independently() {
        let default: Config = toml::from_str("").unwrap();
        assert!(default.git.show_staged_gutter && default.git.show_unstaged_gutter);
        let staged_off: Config = toml::from_str("[git]\nshow_staged_gutter = false").unwrap();
        assert!(!staged_off.git.show_staged_gutter && staged_off.git.show_unstaged_gutter);
        let unstaged_off: Config = toml::from_str("[git]\nshow_unstaged_gutter = false").unwrap();
        assert!(unstaged_off.git.show_staged_gutter && !unstaged_off.git.show_unstaged_gutter);
        let encoded = toml::to_string(&unstaged_off).unwrap();
        let restored: Config = toml::from_str(&encoded).unwrap();
        assert!(restored.git.show_staged_gutter && !restored.git.show_unstaged_gutter);
    }

    #[test]
    fn nested_blame_preferences_default_independently() {
        let old: Config = toml::from_str("").unwrap();
        assert!(old.git.blame.enabled && !old.git.blame.show_inline);
        assert!(old.git.blame.show_popup && old.git.blame.show_uncommitted);
        let custom: Config =
            toml::from_str("[git.blame]\nshow_inline = false\nshow_uncommitted = false").unwrap();
        assert!(custom.git.blame.enabled && custom.git.blame.show_popup);
        assert!(!custom.git.blame.show_inline && !custom.git.blame.show_uncommitted);
        let disabled: Config =
            toml::from_str("[git.blame]\nenabled = false\nshow_popup = false").unwrap();
        assert!(!disabled.git.blame.enabled && !disabled.git.blame.show_popup);
    }
}
