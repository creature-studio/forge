//! Configure native controller identity without sending a user message.
use crate::embedded_terminal::shell::{agent_name, ShellProfile};
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs, io,
    io::{BufRead, BufReader, Read, Write},
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc,
    time::Duration,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Controller<'a> {
    Custom(&'a [String]),
    Codex,
    Antigravity,
    LegacyClaude,
}

impl<'a> Controller<'a> {
    pub(super) fn detect(
        profile: &ShellProfile,
        config: &'a forge_config::TerminalConfig,
    ) -> Option<Self> {
        if !profile.is_agent {
            return None;
        }
        if let Some(args) = config
            .profiles
            .get(&profile.id)
            .and_then(|p| p.leader_args.as_deref())
        {
            return (args.is_empty()
                || args.iter().filter(|a| a.as_str() == "{prompt}").count() == 1)
                .then_some(Self::Custom(args));
        }
        if !profile.args.is_empty() {
            return None;
        }
        match (profile.id.as_str(), agent_name(&profile.command)) {
            ("agent:codex", Some("Codex")) => Some(Self::Codex),
            ("agent:agy", Some("Antigravity")) => Some(Self::Antigravity),
            ("agent:claude", Some("Claude Code")) => Some(Self::LegacyClaude),
            _ => None,
        }
    }

    pub(super) fn configure(self, profile: &mut ShellProfile, workspace: &Path) -> Result<()> {
        if self == Self::Custom(&[]) {
            return Ok(());
        }
        if self == Self::LegacyClaude {
            crate::agent_skill::Provider::Claude.install()?;
            return Ok(());
        }
        let forge = std::env::current_exe().context("find the running Forge executable")?;
        let instructions = role_instructions(&forge)?;
        match self {
            Self::Codex => {
                let directory = profile.cwd.as_deref().unwrap_or(workspace);
                codex_check_config(profile, directory)?;
                profile.args = codex_arguments(&instructions)?;
            }
            Self::Antigravity => {
                let home = forge_config::user_directory().context("Forge home unavailable")?;
                let (asset, id) = agy_asset(&home, &instructions)?;
                profile.args = vec![
                    "--add-dir".into(),
                    asset
                        .to_str()
                        .context("non-UTF8 Forge role directory")?
                        .into(),
                    "--agent".into(),
                    id,
                ];
            }
            Self::Custom(args) => {
                profile.args.extend(args.iter().map(|arg| {
                    if arg == "{prompt}" {
                        instructions.clone()
                    } else {
                        arg.clone()
                    }
                }));
            }
            Self::LegacyClaude => unreachable!(),
        }
        Ok(())
    }
}

fn role_instructions(forge: &Path) -> Result<String> {
    let path = forge.to_str().context("non-UTF8 Forge executable")?;
    ensure!(
        !path.chars().any(char::is_control),
        "invalid Forge executable path"
    );
    let cli = shell_words::quote(path);
    Ok(include_str!("../../../skills/forge-controller/leader.txt")
        .trim()
        .replace("FORGE_BIN", &cli))
}

pub(super) fn codex_arguments(instructions: &str) -> Result<Vec<String>> {
    // The string is ASCII in normal installs. Serialize control characters,
    // quotes and backslashes as a TOML basic string rather than shell syntax.
    let quoted = serde_json::to_string(instructions)?;
    Ok(vec![
        "-c".into(),
        format!("developer_instructions={quoted}"),
    ])
}

fn validate_codex_config(result: &Value) -> Result<()> {
    let config = result
        .get("config")
        .and_then(Value::as_object)
        .context("Codex did not return its effective config")?;
    // Require evidence the installed Codex knows the field. Keep existing
    // custom instructions intact and out of argv (which the OS can expose).
    match config.get("developer_instructions") {
        Some(Value::Null) => Ok(()),
        Some(Value::String(old)) if old.is_empty() => Ok(()),
        Some(Value::String(_)) => bail!(
            "Codex already has developer instructions; Forge left them unchanged. Open it as a regular Agent and invoke the Forge skill explicitly"
        ),
        _ => bail!("this Codex did not expose developer instructions in its effective config"),
    }
}

pub(super) fn codex_check_config(profile: &ShellProfile, cwd: &Path) -> Result<()> {
    codex_check_config_with_timeout(profile, cwd, Duration::from_secs(2))
        .context("Codex controller configuration could not be verified; no controller was launched")
}

/// Group launches probe off the UI thread. A native app-server cold start can
/// take several seconds; never turn a slow probe into a user-message turn.
pub(super) fn codex_check_group_config(profile: &ShellProfile, cwd: &Path) -> Result<()> {
    codex_check_config_with_timeout(profile, cwd, Duration::from_secs(15))
}

fn codex_check_config_with_timeout(
    profile: &ShellProfile,
    cwd: &Path,
    timeout: Duration,
) -> Result<()> {
    let cwd_text = cwd.to_str().context("non-UTF8 Codex workspace")?.to_owned();
    let mut child = Command::new(&profile.command)
        .args(["app-server", "--listen", "stdio://"])
        .envs(&profile.env)
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("read Codex session configuration")?;
    let (Some(mut input), Some(output)) = (child.stdin.take(), child.stdout.take()) else {
        let _ = child.kill();
        let _ = child.wait();
        bail!("Codex config connection is unavailable");
    };
    let (tx, rx) = mpsc::sync_channel(1);
    let worker = std::thread::Builder::new()
        .name("forge-codex-config".into())
        .spawn(move || {
            let mut output = BufReader::new(output).take(4 * 1024 * 1024);
            let result = (|| {
                send(
                    &mut input,
                    json!({"id":1,"method":"initialize","params":{
                        "clientInfo":{"name":"forge","version":env!("CARGO_PKG_VERSION")}
                    }}),
                )?;
                let _ = read_result(&mut output, 1)?;
                send(&mut input, json!({"method":"initialized"}))?;
                send(
                    &mut input,
                    json!({"id":2,"method":"config/read","params":{
                        "cwd":cwd_text,"includeLayers":false
                    }}),
                )?;
                validate_codex_config(&read_result(&mut output, 2)?)
            })();
            let _ = tx.send(result);
        });
    let outcome = if worker.is_ok() {
        rx.recv_timeout(timeout)
            .context("Codex config read timed out")
            .and_then(|result| result)
    } else {
        worker.map(|_| ()).context("start Codex config reader")
    };
    let _ = child.kill();
    let _ = child.wait();
    outcome
}

fn send(w: &mut impl Write, value: Value) -> Result<()> {
    serde_json::to_writer(&mut *w, &value)?;
    w.write_all(b"\n")?;
    w.flush()?;
    Ok(())
}

fn read_result(r: &mut impl BufRead, id: u64) -> Result<Value> {
    let mut line = Vec::new();
    while r.read_until(b'\n', &mut line)? != 0 {
        if let Ok(value) = serde_json::from_slice::<Value>(&line) {
            if value.get("id").and_then(Value::as_u64) == Some(id) {
                return value
                    .get("result")
                    .cloned()
                    .context("Codex rejected the configuration read");
            }
        }
        line.clear();
    }
    bail!("Codex closed the configuration connection")
}

fn private_directory(path: &Path) -> Result<()> {
    match fs::DirBuilder::new().mode(0o700).create(path) {
        Ok(()) => (),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
        Err(e) => return Err(e.into()),
    }
    let meta = fs::symlink_metadata(path)?;
    ensure!(
        meta.is_dir() && meta.permissions().mode() & 0o077 == 0,
        "Forge role directory is not private"
    );
    Ok(())
}

fn agy_asset(home: &Path, instructions: &str) -> Result<(PathBuf, String)> {
    fs::create_dir_all(home)?;
    let parent = home.join("orchestrator-assets");
    private_directory(&parent)?;
    // Version the bundle and its name. Reattach never rewrites an active
    // controller's assets, and an unrelated project agent has a distinct name.
    // Antigravity's custom agent tool list is separate from permissions.
    // Expose the CLI transport but keep normal shell approval and sandbox policy.
    let role = format!(
        "description: Forge workspace orchestration\nmainAgent: true\nsubagent: false\ntools:\n  - view_file\n  - run_command\n---\n{instructions}\n"
    );
    let digest = format!("{:x}", Sha256::digest(role.as_bytes()));
    let id = format!("forge-orchestrator-{}", &digest[..16]);
    let root = parent.join(&id);
    let discovery = root.join(".agents");
    let definitions = discovery.join("agents");
    for directory in [&root, &discovery, &definitions] {
        private_directory(directory)?;
    }
    let file = definitions.join(format!("{id}.md"));
    let body = format!("---\nname: {id}\n{role}");
    let mut draft = tempfile::NamedTempFile::new_in(&definitions)?;
    draft.write_all(body.as_bytes())?;
    draft.flush()?;
    match draft.persist_noclobber(&file) {
        Ok(_) => (),
        Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => {
            let meta = fs::symlink_metadata(&file)?;
            ensure!(
                meta.is_file()
                    && meta.len() == body.len() as u64
                    && fs::read(&file)? == body.as_bytes(),
                "Forge role definition differs; existing file was not overwritten"
            );
        }
        Err(e) => return Err(e.error.into()),
    }
    Ok((root, id))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn codex_uses_only_a_developer_override_never_a_user_prompt() {
        let prompt = role_instructions(Path::new("/test/Forge Build/bin/forge")).unwrap();
        assert!(prompt.contains("'/test/Forge Build/bin/forge' skill show orchestrator"));
        let args = codex_arguments(&prompt).unwrap();
        assert_eq!(args.len(), 2);
        assert_eq!(args[0], "-c");
        let rhs = args[1].strip_prefix("developer_instructions=").unwrap();
        assert_eq!(serde_json::from_str::<String>(rhs).unwrap(), prompt);
        assert!(validate_codex_config(&json!({"config":{"developer_instructions":null}})).is_ok());
        assert!(validate_codex_config(
            &json!({"config":{"developer_instructions":"existing private instructions"}})
        )
        .is_err());
        assert!(validate_codex_config(&json!({"config":{}})).is_err());
    }

    #[test]
    fn agy_definition_is_opt_in_versioned_and_never_overwrites() {
        let temp = tempfile::tempdir().unwrap();
        let (root, id) = agy_asset(temp.path(), "sample role").unwrap();
        assert_eq!(
            agy_asset(temp.path(), "sample role").unwrap(),
            (root.clone(), id.clone())
        );
        let path = root.join(".agents/agents").join(format!("{id}.md"));
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("mainAgent: true\nsubagent: false"));
        assert!(text.contains("\ntools:\n  - view_file\n  - run_command\n---\n"));
        assert!(!text.contains("permissionMode:"));
        assert!(!text.contains("commandExecutionPolicy:"));
        let legacy_digest = format!("{:x}", Sha256::digest(b"sample role"));
        assert_ne!(id, format!("forge-orchestrator-{}", &legacy_digest[..16]));
        assert!(text.ends_with("sample role\n"));
        assert_ne!(agy_asset(temp.path(), "new role").unwrap().0, root);
        fs::write(&path, "user-owned").unwrap();
        assert!(agy_asset(temp.path(), "sample role").is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "user-owned");
    }
}
