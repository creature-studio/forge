//! Platform-independent shell profiles; all profiles share the native PTY.
use forge_config::TerminalConfig;
use portable_pty::CommandBuilder;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};
#[cfg(not(windows))]
mod unix;
#[cfg(windows)]
mod windows;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ShellProfile {
    pub id: String,
    pub name: String,
    pub is_agent: bool,
    pub command: PathBuf,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub cwd: Option<PathBuf>,
    #[cfg(windows)]
    pub wsl: bool,
}
impl ShellProfile {
    fn new(
        id: impl Into<String>,
        name: impl Into<String>,
        command: PathBuf,
        args: &[&str],
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            is_agent: agent_name(&command).is_some(),
            command,
            args: args.iter().map(|s| (*s).to_owned()).collect(),
            env: BTreeMap::new(),
            cwd: None,
            #[cfg(windows)]
            wsl: false,
        }
    }
    pub fn builder(&self, workspace: &Path) -> CommandBuilder {
        let mut cmd = CommandBuilder::new(&self.command);
        cmd.args(&self.args);
        let cwd = self.cwd.as_deref().unwrap_or(workspace);
        #[cfg(windows)]
        if self.wsl {
            cmd.arg("--cd");
            cmd.arg(cwd);
        }
        cmd.cwd(cwd);
        cmd.env_remove("FORGE_GROUP_DIR");
        cmd.env_remove("FORGE_WORKSPACE_GROUP_ID");
        cmd.env_remove("FORGE_CONTEXT_BIN");
        cmd.env_remove("FORGE_CONTEXT_FILE");
        for (key, value) in &self.env {
            cmd.env(key, value);
        }
        cmd
    }
}
// One registry drives both discovery and launch identity. The executable
// must exist on PATH before a built-in profile is offered.
const AGENT_COMMANDS: &[(&str, &str)] = &[
    ("codex", "Codex"),
    ("claude", "Claude Code"),
    ("opencode", "OpenCode"),
    ("agy", "Antigravity"),
    ("gemini", "Gemini CLI"),
    ("grok", "Grok"),
    ("grok-build", "Grok Build"),
    ("droid", "Droid"),
];

/// Identify the explicitly launched executable, never its mutable OSC title.
pub(crate) fn agent_name(command: &Path) -> Option<&'static str> {
    let name = command.file_name()?.to_str()?.to_ascii_lowercase();
    let name = name
        .trim_end_matches(".exe")
        .trim_end_matches(".cmd")
        .trim_end_matches(".bat");
    AGENT_COMMANDS
        .iter()
        .find_map(|&(command, label)| (command == name).then_some(label))
}

/// Opt-in launches only. Discovery does not execute the CLI or change the
/// default shell. Windows script shims are left to configured profiles.
pub(crate) fn agent_profiles() -> Vec<ShellProfile> {
    AGENT_COMMANDS
        .iter()
        .copied()
        .filter_map(|(command, name)| {
            let path = find_exe(command);
            #[cfg(windows)]
            let path = path.or_else(|| find_exe(&format!("{command}.exe")));
            let path = path?;
            Some(ShellProfile::new(
                format!("agent:{command}"),
                name,
                path,
                &[],
            ))
        })
        .collect()
}

pub(crate) fn find_exe(name: &str) -> Option<PathBuf> {
    let path = Path::new(name);
    if path.is_absolute() {
        return executable(path).then(|| path.to_path_buf());
    }
    std::env::var_os("PATH")
        .into_iter()
        .flat_map(|v| std::env::split_paths(&v).collect::<Vec<_>>())
        .map(|p| p.join(name))
        .find(|p| executable(p))
}
fn executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}
pub(crate) fn local_profiles(config: &TerminalConfig) -> Vec<ShellProfile> {
    #[cfg(windows)]
    let mut profiles = windows::discover_local();
    #[cfg(not(windows))]
    let mut profiles = unix::discover();
    for (id, p) in &config.profiles {
        if p.command.as_os_str().is_empty() {
            continue;
        }
        let command = if p.command.is_absolute() && executable(&p.command) {
            Some(p.command.clone())
        } else {
            find_exe(&p.command.to_string_lossy())
        };
        let Some(command) = command else {
            continue;
        };
        let profile = ShellProfile {
            id: id.clone(),
            name: p.name.clone().unwrap_or_else(|| id.clone()),
            is_agent: p.agent.unwrap_or_else(|| agent_name(&command).is_some()),
            command,
            args: p.args.clone(),
            env: p.env.clone(),
            cwd: p.cwd.clone(),
            #[cfg(windows)]
            wsl: false,
        };
        if let Some(existing) = profiles.iter_mut().find(|existing| existing.id == *id) {
            *existing = profile;
        } else {
            profiles.push(profile);
        }
    }
    for profile in agent_profiles() {
        if !profiles.iter().any(|p| p.id == profile.id) {
            profiles.push(profile);
        }
    }
    profiles
}
pub(crate) fn discover(config: &TerminalConfig) -> Vec<ShellProfile> {
    let profiles = local_profiles(config);
    #[cfg(windows)]
    {
        let mut profiles = profiles;
        for profile in windows::discover_wsl() {
            if !profiles.iter().any(|p| p.id == profile.id) {
                profiles.push(profile);
            }
        }
        profiles
    }
    #[cfg(not(windows))]
    {
        profiles
    }
}
/// Prompt arguments are explicit and passed as argv, never shell commands.
pub(crate) fn prompt_template(
    config: &TerminalConfig,
    profile: &ShellProfile,
) -> Option<Vec<String>> {
    if !profile.is_agent {
        return None;
    }
    let template = if let Some(args) = config
        .profiles
        .get(&profile.id)
        .and_then(|p| p.prompt_args.as_ref())
    {
        args.clone()
    } else {
        match agent_name(&profile.command)? {
            "Codex" | "Claude Code" | "Grok" | "Droid" => vec!["{prompt}".into()],
            "Gemini CLI" => vec!["--prompt-interactive".into(), "{prompt}".into()],
            "OpenCode" => vec!["--prompt".into(), "{prompt}".into()],
            _ => return None,
        }
    };
    (template.iter().filter(|a| a.as_str() == "{prompt}").count() == 1).then_some(template)
}

pub(crate) fn with_initial_prompt(
    config: &TerminalConfig,
    profile: &ShellProfile,
    prompt: &str,
) -> Option<ShellProfile> {
    let template = prompt_template(config, profile)?;
    let mut launch = profile.clone();
    launch.args.extend(template.into_iter().map(|arg| {
        if arg == "{prompt}" {
            prompt.to_owned()
        } else {
            arg
        }
    }));
    Some(launch)
}

pub(crate) fn resolve_default(
    config: &TerminalConfig,
    profiles: &[ShellProfile],
) -> anyhow::Result<Option<ShellProfile>> {
    if let Some(id) = &config.default_profile {
        if let Some(profile) = profiles.iter().find(|p| &p.id == id) {
            return Ok(Some(profile.clone()));
        }
        #[cfg(windows)]
        if let Some(distro) = id.strip_prefix("wsl:") {
            if let Some(p) = windows::wsl_profile(distro) {
                return Ok(Some(p));
            }
        }
        anyhow::bail!("Default shell profile '{id}' is unavailable; select another profile");
    }
    Ok(profiles.iter().find(|p| !p.is_agent).cloned())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn agent_identity_depends_on_launch_executable_and_does_not_change_default_shell() {
        assert_eq!(agent_name(Path::new("/usr/bin/codex")), Some("Codex"));
        assert_eq!(agent_name(Path::new("claude.exe")), Some("Claude Code"));
        assert_eq!(agent_name(Path::new("opencode")), Some("OpenCode"));
        assert_eq!(agent_name(Path::new("agy")), Some("Antigravity"));
        assert_eq!(agent_name(Path::new("gemini.cmd")), Some("Gemini CLI"));
        assert_eq!(agent_name(Path::new("grok")), Some("Grok"));
        assert_eq!(agent_name(Path::new("grok-build.exe")), Some("Grok Build"));
        assert_eq!(agent_name(Path::new("/usr/local/bin/droid")), Some("Droid"));
        assert_eq!(agent_name(Path::new("droid.exe")), Some("Droid"));
        assert_eq!(agent_name(Path::new("bash")), None);
        let agent = ShellProfile::new("agent:codex", "Codex", PathBuf::from("codex"), &[]);
        let shell = ShellProfile::new("shell", "Shell", PathBuf::from("bash"), &[]);
        assert_eq!(
            resolve_default(&TerminalConfig::default(), &[agent.clone(), shell])
                .unwrap()
                .unwrap()
                .id,
            "shell"
        );
        assert!(
            resolve_default(&TerminalConfig::default(), std::slice::from_ref(&agent))
                .unwrap()
                .is_none()
        );
        let config = TerminalConfig {
            default_profile: Some(agent.id.clone()),
            ..TerminalConfig::default()
        };
        assert_eq!(
            resolve_default(&config, &[agent]).unwrap().unwrap().id,
            "agent:codex"
        );
    }

    #[cfg(unix)]
    #[test]
    fn configured_agent_identity_is_independent_of_command_name() {
        let mut config = TerminalConfig::default();
        config.profiles.insert(
            "custom".into(),
            forge_config::ShellProfileConfig {
                name: Some("Custom Agent".into()),
                agent: Some(true),
                command: "/bin/sh".into(),
                args: vec!["-i".into()],
                ..Default::default()
            },
        );
        let profiles = local_profiles(&config);
        let custom = profiles.iter().find(|p| p.id == "custom").unwrap();
        assert!(custom.is_agent);
        assert_eq!(custom.name, "Custom Agent");
        assert_eq!(custom.args, ["-i"]);
        assert!(resolve_default(&config, std::slice::from_ref(custom))
            .unwrap()
            .is_none());
        config.profiles.get_mut("custom").unwrap().agent = Some(false);
        let profiles = local_profiles(&config);
        let custom = profiles.iter().find(|p| p.id == "custom").unwrap();
        assert!(!custom.is_agent);
    }

    #[test]
    fn contextual_agent_prompt_is_one_literal_argument() {
        let prompt = "Explain 'a.txt' ; $(echo ignored)\nSecond line";
        let config = TerminalConfig::default();
        for (command, prefix) in [
            ("codex", None),
            ("claude", None),
            ("grok", None),
            ("droid", None),
            ("gemini", Some("--prompt-interactive")),
            ("opencode", Some("--prompt")),
        ] {
            let profile =
                ShellProfile::new(command, command, PathBuf::from(command), &["--existing"]);
            let launch = with_initial_prompt(&config, &profile, prompt).unwrap();
            let mut expected = vec!["--existing".to_string()];
            if let Some(prefix) = prefix {
                expected.push(prefix.into());
            }
            expected.push(prompt.into());
            assert_eq!(launch.args, expected);
            assert_eq!(profile.args, ["--existing"]);
        }
        let profile = ShellProfile::new("agy", "Antigravity", PathBuf::from("agy"), &[]);
        assert!(with_initial_prompt(&config, &profile, prompt).is_none());
        let shell = ShellProfile::new("shell", "Shell", PathBuf::from("bash"), &[]);
        assert!(with_initial_prompt(&config, &shell, prompt).is_none());
    }

    #[test]
    fn profile_arguments_and_custom_defaults() {
        let config = TerminalConfig::default();
        let p = ShellProfile::new("a", "A", PathBuf::from("shell"), &["-i"]);
        assert_eq!(
            resolve_default(&config, std::slice::from_ref(&p))
                .unwrap()
                .unwrap()
                .id,
            "a"
        );
        let config = TerminalConfig {
            default_profile: Some("missing".into()),
            ..config
        };
        assert!(resolve_default(&config, &[p]).is_err());
    }
    #[test]
    fn discovered_local_profiles_have_unique_ids_and_executables() {
        let profiles = local_profiles(&TerminalConfig::default());
        assert!(!profiles.is_empty());
        let ids: std::collections::HashSet<_> = profiles.iter().map(|p| &p.id).collect();
        assert_eq!(ids.len(), profiles.len());
        assert!(profiles.iter().all(|p| executable(&p.command)));
    }
}
