//! External session creation shares the frontend's native profile registry.
//! Links are coordination metadata, not an authorization boundary.
use anyhow::{bail, ensure, Context, Result};
use std::{fs, path::Path};

/// Resolve the workspace for Agent and Group commands, including older sessions
/// that only recorded a working directory.
#[cfg(unix)]
pub fn session_root(session: &forge_runtime::SessionInfo) -> Result<std::path::PathBuf> {
    session
        .workspace
        .as_ref()
        .unwrap_or(&session.cwd)
        .canonicalize()
        .context("workspace unavailable")
}

/// Identifier syntax shared by session lookup and parent selection.
pub fn valid_session_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

#[test]
fn session_id_accepts_only_bounded_ascii_components() {
    assert!(valid_session_id("agent-A_09"));
    assert!(valid_session_id(&"a".repeat(128)));
    assert!(!valid_session_id(&"a".repeat(129)));
    for invalid in ["", "a/b", "..", "a b", "中文"] {
        assert!(!valid_session_id(invalid));
    }
}

#[cfg(all(unix, test))]
#[test]
fn model_selection_is_scoped_to_native_launch_arguments() {
    let mut profile = crate::embedded_terminal::shell::ShellProfile {
        id: "agent:opencode".into(),
        name: "OpenCode".into(),
        is_agent: true,
        command: "opencode".into(),
        args: vec![],
        env: Default::default(),
        cwd: None,
    };
    apply_model(&mut profile, &Default::default(), None).unwrap();
    assert!(profile.args.is_empty());
    for bad in ["", "--help", "missing-provider", "provider/", "x/y\nz"] {
        assert!(apply_model(&mut profile, &Default::default(), Some(bad)).is_err());
        assert!(profile.args.is_empty());
    }
    let defaults = [("opencode".into(), "provider/cheap".into())].into();
    apply_model(&mut profile, &defaults, None).unwrap();
    assert_eq!(profile.args, ["mini", "--model", "provider/cheap"]);
    profile.id = "custom".into();
    assert!(apply_model(&mut profile, &defaults, Some("provider/other")).is_err());
}

#[cfg(unix)]
pub(crate) fn apply_model(
    profile: &mut crate::embedded_terminal::shell::ShellProfile,
    defaults: &std::collections::BTreeMap<String, String>,
    requested: Option<&str>,
) -> Result<()> {
    let client = profile.id.strip_prefix("agent:");
    let Some(model) =
        requested.or_else(|| client.and_then(|id| defaults.get(id).map(String::as_str)))
    else {
        return Ok(());
    };
    ensure!(
        !model.is_empty()
            && model.trim() == model
            && !model.starts_with('-')
            && !model.chars().any(char::is_control),
        "invalid model name"
    );
    match (
        client,
        crate::embedded_terminal::shell::agent_name(&profile.command),
    ) {
        (Some("codex"), Some("Codex"))
        | (Some("agy"), Some("Antigravity"))
        | (Some("claude"), Some("Claude Code")) => {}
        (Some("opencode"), Some("OpenCode")) => {
            ensure!(
                model
                    .split_once('/')
                    .is_some_and(|(p, m)| !p.trim().is_empty() && !m.trim().is_empty()),
                "OpenCode requires provider/model"
            );
            // OpenCode 2.2 exposes model selection on its interactive mini command.
            profile.args.push("mini".into());
        }
        _ => bail!("model selection unsupported for profile {}", profile.id),
    }
    profile.args.extend(["--model".into(), model.into()]);
    Ok(())
}

#[cfg(unix)]
pub fn create_launch(
    config: &forge_config::Config,
    profile_id: &str,
    workspace: &Path,
    parent: &str,
    model: Option<&str>,
    agent_name: Option<String>,
    agent_name_custom: bool,
) -> Result<forge_runtime::Launch> {
    use crate::embedded_terminal::shell;
    ensure!(valid_session_id(parent), "invalid parent session");
    let mut profiles = shell::local_profiles(&config.terminal);
    let id = if profile_id.contains(':') || profiles.iter().any(|p| p.id == profile_id) {
        profile_id.to_owned()
    } else {
        format!("agent:{profile_id}")
    };
    let mut profile = profiles
        .drain(..)
        .find(|p| p.id == id && p.is_agent)
        .context("unknown or unavailable Agent profile; use forge session profiles")?;
    if !profile.args.is_empty() {
        ensure!(
            model.is_none()
                && !profile
                    .id
                    .strip_prefix("agent:")
                    .is_some_and(|key| config.terminal.worker_models.contains_key(key)),
            "set the model in this custom profile's existing arguments"
        );
    } else {
        apply_model(&mut profile, &config.terminal.worker_models, model)?;
    }
    let workspace = workspace.canonicalize()?;
    let cwd = profile
        .cwd
        .as_deref()
        .unwrap_or(&workspace)
        .canonicalize()?;
    ensure!(
        cwd.starts_with(&workspace) && cwd.is_dir(),
        "profile directory is outside the controller workspace"
    );
    let mut env: std::collections::BTreeMap<String, String> = std::env::vars_os()
        .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
        .collect();
    env.extend(profile.env);
    // A worker must not inherit its controller's identity or role.
    for key in [
        "FORGE_SESSION_ID",
        "FORGE_ROLE",
        "FORGE_GROUP_NAME",
        "FORGE_PARENT_SESSION_ID",
    ] {
        env.remove(key);
    }
    env.insert("FORGE_PARENT_SESSION_ID".into(), parent.into());
    env.insert("TERM".into(), "xterm-256color".into());
    let program = profile
        .command
        .to_str()
        .context("non-UTF8 Agent program")?
        .to_owned();
    Ok(forge_runtime::Launch {
        program,
        args: profile.args,
        env: Some(env),
        workspace: Some(workspace),
        profile_id: Some(profile.id),
        name: Some(profile.name),
        agent_name,
        agent_name_custom,
        is_agent: true,
        coordination: Some(forge_runtime::Coordination::Child {
            parent: parent.into(),
            controller: String::new(),
            group: String::new(),
        }),
        cwd,
        rows: 24,
        cols: 100,
    })
}

pub fn profiles(config: &forge_config::Config) -> Vec<(String, String)> {
    crate::embedded_terminal::shell::local_profiles(&config.terminal)
        .into_iter()
        .filter(|p| p.is_agent)
        .map(|p| (p.id, p.name))
        .collect()
}

#[cfg(unix)]
pub fn caller<'a>(
    sessions: &'a [forge_runtime::SessionInfo],
    explicit: Option<&str>,
) -> Result<&'a forge_runtime::SessionInfo> {
    let live =
        |s: &&forge_runtime::SessionInfo| s.is_agent && s.pid.is_some() && s.exit_code.is_none();
    if let Some(id) = explicit {
        return sessions
            .iter()
            .filter(live)
            .find(|s| s.id == id)
            .context("parent is not a live Forge Agent");
    }
    if let Ok(id) = std::env::var("FORGE_SESSION_ID") {
        if let Some(s) = sessions.iter().filter(live).find(|s| s.id == id) {
            return Ok(s);
        }
    }
    #[cfg(target_os = "linux")]
    {
        let mut pid = std::process::id();
        for _ in 0..64 {
            if let Some(s) = sessions.iter().filter(live).find(|s| s.pid == Some(pid)) {
                return Ok(s);
            }
            let Ok(stat) = fs::read_to_string(format!("/proc/{pid}/stat")) else {
                break;
            };
            let Some(tail) = stat.rsplit_once(')').map(|(_, tail)| tail) else {
                break;
            };
            let Some(ppid) = tail
                .split_whitespace()
                .nth(1)
                .and_then(|v| v.parse::<u32>().ok())
            else {
                break;
            };
            if ppid == 0 || ppid == pid {
                break;
            }
            pid = ppid;
        }
    }
    bail!("cannot identify parent session; use forge session list and --parent ID")
}
