use super::*;
use crate::embedded_terminal::shell;
use forge_config::ShellProfileConfig;

#[cfg(all(test, unix))]
#[test]
fn leader_arguments_are_opt_in_and_never_reach_workers() {
    use crate::orchestrator_launch::Controller;
    let mut config = forge_config::Config::default();
    let mut profile = ShellProfileConfig {
        command: "/bin/sh".into(),
        agent: Some(true),
        args: vec!["-i".into()],
        ..Default::default()
    };
    let id = "test-agent";
    config.terminal.profiles.insert(id.into(), profile.clone());
    let mut launch = shell::local_profiles(&config.terminal)
        .into_iter()
        .find(|p| p.id == id)
        .unwrap();
    assert!(Controller::detect(&launch, &config.terminal).is_none());
    assert!(leader_args("--system").is_err());
    assert!(leader_args("{prompt} {prompt}").is_err());
    let root = std::env::current_dir().unwrap();
    profile.leader_args = leader_args("manual").unwrap();
    config.terminal.profiles.insert(id.into(), profile.clone());
    Controller::detect(&launch, &config.terminal)
        .unwrap()
        .configure(&mut launch, &root)
        .unwrap();
    assert_eq!(launch.args, ["-i"]);
    profile.leader_args = leader_args("--system {prompt}").unwrap();
    config.terminal.profiles.insert(id.into(), profile);
    Controller::detect(&launch, &config.terminal)
        .unwrap()
        .configure(&mut launch, &root)
        .unwrap();
    assert_eq!(launch.args.len(), 3);
    assert_eq!(launch.args[1], "--system");
    assert!(launch.args[2].contains("skill show orchestrator"));
    assert!(!launch.args[2].contains("FORGE_BIN"));
    let worker =
        crate::session_ops::create_launch(&config, id, &root, "parent", None, None, false).unwrap();
    assert_eq!(worker.args, ["-i"]);
}

fn leader_args(value: &str) -> Result<Option<Vec<String>>, String> {
    match value.trim() {
        "" => Ok(None),
        "manual" => Ok(Some(Vec::new())),
        text => {
            let args = shell_words::split(text).map_err(|e| e.to_string())?;
            if args.iter().filter(|a| a.as_str() == "{prompt}").count() != 1 {
                return Err("Supply exactly one standalone {prompt} argument".into());
            }
            Ok(Some(args))
        }
    }
}

impl App {
    pub(super) fn edit_agent_profile(&mut self, id: String) {
        let existing = self.config.terminal.profiles.get(&id);
        let name = existing
            .and_then(|p| p.name.clone())
            .unwrap_or_else(|| id.clone());
        let hint = if existing.is_some() {
            "Clear the name to remove this profile after confirmation"
        } else {
            "Display name in the Agent menu"
        };
        self.prompt(PromptAction::AgentName(id), "Agent · Name", name, hint);
    }

    pub(super) fn submit_agent_profile(
        &mut self,
        action: PromptAction,
        value: &str,
    ) -> Result<(), String> {
        use PromptAction::*;
        let value = value.trim();
        let profiles = &self.config.terminal.profiles;
        let (id, updated) = match action {
            AgentId => {
                if value.is_empty()
                    || value.len() > 64
                    || !value
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
                {
                    return Err("Use 1–64 letters, digits, - or _".into());
                }
                if profiles.contains_key(value)
                    || shell::local_profiles(&self.config.terminal)
                        .iter()
                        .any(|p| p.id == value || p.id == format!("agent:{value}"))
                {
                    return Err("Profile ID already in use".into());
                }
                self.edit_agent_profile(value.into());
                return Ok(());
            }
            AgentName(id) => {
                let current = profiles.get(&id);
                if value.is_empty() && current.is_some() {
                    let hint =
                        format!("Type {id} to remove this profile. Running sessions stay open.");
                    self.prompt(DeleteAgent(id), "Remove Agent?", String::new(), &hint);
                    return Ok(());
                }
                if value.is_empty() || value.chars().any(char::is_control) {
                    return Err("Enter a display name".into());
                }
                let line = current
                    .map(|p| {
                        shell_words::join(
                            std::iter::once(p.command.to_string_lossy().into_owned())
                                .chain(p.args.iter().cloned()),
                        )
                    })
                    .unwrap_or_default();
                self.prompt(
                    AgentLaunch(id, value.into()),
                    "Agent · Launch command",
                    line,
                    "Executable and arguments · quote paths with spaces · no shell expansion",
                );
                return Ok(());
            }
            AgentLaunch(id, name) => {
                let mut words = shell_words::split(value)
                    .map_err(|e| e.to_string())?
                    .into_iter();
                let command = words.next().ok_or("Enter a command")?;
                if shell::find_exe(&command).is_none() {
                    return Err(
                        "Executable unavailable. Enter an absolute path or a command on PATH."
                            .into(),
                    );
                }
                let profile = ShellProfileConfig {
                    name: Some(name),
                    agent: Some(true),
                    command: command.into(),
                    args: words.collect(),
                    ..profiles.get(&id).cloned().unwrap_or_default()
                };
                if cfg!(unix) {
                    let initial = match profile.leader_args.as_deref() {
                        None => String::new(),
                        Some([]) => "manual".into(),
                        Some(args) => shell_words::join(args),
                    };
                    self.prompt(AgentLeader(id, Box::new(profile)), "Agent · Leader arguments · Enter to save", initial, "Blank for default behavior, manual for manual loading, or arguments such as --system-prompt {prompt}");
                    return Ok(());
                }
                (id, Some(profile))
            }
            AgentLeader(id, mut profile) => {
                profile.leader_args = leader_args(value)?;
                (id, Some(*profile))
            }
            DeleteAgent(id) => {
                if value != id {
                    return Err(format!("Enter {id} to confirm removal"));
                }
                (id, None)
            }
            _ => unreachable!(),
        };
        let verb = if updated.is_some() {
            "Saved"
        } else {
            "Removed"
        };
        self.config.update_agent(&id, updated)?;
        self.shell_profiles = None;
        self.shell_discovery = None;
        self.close_tools();
        self.session.status = format!("{verb} Agent profile {id}");
        Ok(())
    }
}
