//! Group discovery is a launch-time pointer, never a copy of group contents.
//! Configure only the child profile; no global settings, role or PTY mutation.
use crate::embedded_terminal::shell::{agent_name, ShellProfile};
use anyhow::{bail, ensure, Context, Result};
use std::path::Path;

pub(super) fn discovery(path: &Path) -> Result<String> {
    let file = path.to_str().context("Non-UTF8 shared context path")?;
    ensure!(
        path.is_absolute() && !file.chars().any(|c| c.is_control() || c == '`'),
        "Invalid shared context path"
    );
    Ok(format!("You are working in a Forge workspace. Before starting each new task, consider shared facts. Bound context only: `{file}`. Use exact executable {} for these subcommands. {}", crate::executable::command(), crate::group_context::GROUP_COLLABORATION_HINT))
}

fn has_flag(args: &[String], name: &str) -> bool {
    args.iter().any(|arg| {
        arg == name
            || arg
                .strip_prefix(name)
                .is_some_and(|tail| tail.starts_with('='))
    })
}

/// Preserve an existing inline append value, rather than passing duplicate
/// flags whose parser semantics differ across providers.
fn append_text(
    args: &mut Vec<String>,
    flag: &str,
    incompatible: &[&str],
    discovery: &str,
) -> Result<()> {
    ensure!(
        !incompatible.iter().any(|name| has_flag(args, name)),
        "An existing custom prompt or prompt file was left unchanged"
    );
    let positions: Vec<_> = args
        .iter()
        .enumerate()
        .filter(|(_, arg)| {
            *arg == flag
                || arg
                    .strip_prefix(flag)
                    .is_some_and(|tail| tail.starts_with('='))
        })
        .map(|(i, _)| i)
        .collect();
    ensure!(
        positions.len() <= 1,
        "Multiple custom prompt arguments were left unchanged"
    );
    if let Some(&i) = positions.first() {
        if args[i] == flag {
            let existing = args
                .get_mut(i + 1)
                .context("Existing prompt argument has no value")?;
            ensure!(
                !existing.starts_with("--"),
                "Existing prompt argument has no clear value"
            );
            if !existing.contains(discovery) {
                existing.push_str("\n\n");
                existing.push_str(discovery);
            }
        } else {
            let (_, old) = args[i].split_once('=').context("Missing prompt argument")?;
            if !old.contains(discovery) {
                args[i] = format!("{flag}={old}\n\n{discovery}");
            }
        }
    } else {
        args.splice(0..0, [flag.to_owned(), discovery.to_owned()]);
    }
    Ok(())
}

#[cfg(unix)]
fn process_env(profile: &ShellProfile, key: &str) -> Option<String> {
    profile
        .env
        .get(key)
        .cloned()
        .or_else(|| std::env::var(key).ok())
}

#[cfg(unix)]
fn gemini_directory(
    profile: &mut ShellProfile,
    root: &Path,
    context_id: u64,
    discovery: &str,
) -> Result<()> {
    // Only supply a missing default. Never replace administrator settings or
    // an existing defaults file. User/workspace/system values remain higher
    // precedence than this per-process default.
    const DEFAULTS: &str = "{\"context\":{\"loadMemoryFromIncludeDirectories\":true}}\n";
    for key in [
        "GEMINI_CLI_SYSTEM_SETTINGS_PATH",
        "GEMINI_CLI_SYSTEM_DEFAULTS_PATH",
    ] {
        ensure!(
            process_env(profile, key).is_none(),
            "Gemini has a custom system configuration; left unchanged"
        );
    }
    #[cfg(target_os = "macos")]
    let system = Path::new("/Library/Application Support/GeminiCli");
    #[cfg(not(target_os = "macos"))]
    let system = Path::new("/etc/gemini-cli");
    for name in ["settings.json", "system-defaults.json"] {
        ensure!(
            matches!(std::fs::symlink_metadata(system.join(name)), Err(e) if e.kind() == std::io::ErrorKind::NotFound),
            "Gemini has system settings/defaults; left unchanged"
        );
    }
    let dir =
        crate::group_context::bootstrap_file(root, context_id, "gemini", "GEMINI.md", discovery)?;
    let defaults = crate::group_context::bootstrap_file(
        root,
        context_id,
        "gemini",
        "defaults.json",
        DEFAULTS,
    )?;
    let directory = dir
        .parent()
        .context("Missing Gemini rule directory")?
        .to_str()
        .context("Non-UTF8 rule directory")?;
    let defaults = defaults.to_str().context("Non-UTF8 Gemini defaults path")?;
    // The local parser supports repeating --include-directories. Do not
    // duplicate or rewrite a user's existing included directories.
    profile
        .args
        .splice(0..0, ["--include-directories".into(), directory.into()]);
    profile
        .env
        .insert("GEMINI_CLI_SYSTEM_DEFAULTS_PATH".into(), defaults.into());
    Ok(())
}

/// Only ordinary native Agent profiles are augmented. A failed probe or
/// ambiguous configuration leaves the launch profile byte-for-byte unchanged.
#[cfg(unix)]
pub(super) fn configure(
    profile: &mut ShellProfile,
    root: &Path,
    context_id: u64,
    path: &Path,
) -> Result<()> {
    let discovery = discovery(path)?;
    let mut next = profile.clone();
    next.env.insert(
        "FORGE_CONTEXT_FILE".into(),
        path.to_str().context("Non-UTF8 context path")?.into(),
    );
    match agent_name(&profile.command) {
        Some("Claude Code") | Some("Droid") => append_text(
            &mut next.args, "--append-system-prompt",
            &["--append-system-prompt-file", "--system-prompt", "--system-prompt-file"], &discovery
        )?,
        Some("Grok") | Some("Grok Build") => append_text(
            &mut next.args, "--rules",
            &["--system-prompt", "--system-prompt-file", "--system-prompt-override", "--append-system-prompt", "--append-system-prompt-file"], &discovery
        )?,
        Some("Codex") => {
            // The existing controller probe reads the effective native config
            // without exposing private instruction text in argv. Custom config
            // overrides/profiles may change that result, so do not guess.
            ensure!(next.args.is_empty(), "Codex has custom launch arguments; left unchanged");
            let cwd = next.cwd.as_deref().unwrap_or(root);
            crate::orchestrator_launch::codex_check_group_config(&next, cwd)?;
            next.args.extend(crate::orchestrator_launch::codex_arguments(&discovery)?);
        }
        Some("Antigravity") => {
            // Mount the context-specific native rules without changing the Agent.
            let file = crate::group_context::bootstrap_file(root, context_id, "agy", "AGENTS.md", &discovery)?;
            let dir = file.parent().context("Missing AGY rule directory")?
                .to_str().context("Non-UTF8 rule directory")?;
            if !next.args.windows(2).any(|p| p[0] == "--add-dir" && p[1] == dir) {
                next.args.splice(0..0, ["--add-dir".into(), dir.into()]);
            }
        }
        Some("Gemini CLI") => gemini_directory(&mut next, root, context_id, &discovery)?,
        Some("OpenCode") => bail!("OpenCode's shared service needs a native session binding; use the existing context Skill manually"),
        _ => bail!("No verified native context injection for this Agent"),
    }
    *profile = next;
    Ok(())
}

#[cfg(not(unix))]
pub(super) fn configure(_: &mut ShellProfile, _: &Path, _: u64, _: &Path) -> Result<()> {
    bail!("Native context carriers have not been verified on this platform")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{collections::BTreeMap, path::PathBuf};
    fn profile(command: &str, args: &[&str]) -> ShellProfile {
        ShellProfile {
            id: format!("agent:{command}"),
            name: command.into(),
            is_agent: true,
            command: PathBuf::from(command),
            args: args.iter().map(|s| s.to_string()).collect(),
            env: BTreeMap::new(),
            cwd: None,
            #[cfg(windows)]
            wsl: false,
        }
    }

    #[test]
    fn group_discovery_stays_small_and_does_not_publish_local_state() {
        let root = tempfile::tempdir().unwrap();
        let path = crate::group_context::ensure_file(root.path(), 1).unwrap();
        let original = "private context and scratch sentinel";
        std::fs::write(&path, original).unwrap();
        let hint = crate::group_context::GROUP_COLLABORATION_HINT;
        assert!(
            hint.len() <= 1024,
            "keep detail in the optional context skill"
        );
        let message = discovery(&path).unwrap();
        let exe = crate::executable::command();
        assert!(message.ends_with(hint));
        assert_eq!(message.matches(hint).count(), 1);
        assert_eq!(message.matches("plan:work").count(), 1);
        assert!(message.contains("no edits") && message.contains("separate Review or Work"));
        assert_eq!(
            message.matches(&exe).count(),
            1,
            "declare the executable only once"
        );
        assert!(
            message.len() <= hint.len() + path.to_str().unwrap().len() + exe.len() + 190,
            "keep launch overhead small as paths vary"
        );
        assert!(
            hint.contains("group send")
                && hint.contains("--to @name")
                && hint.contains("--reply ID")
        );
        assert!(
            !hint.contains("group ask")
                && !hint.contains("group reply")
                && !hint.contains("group post")
        );
        assert!(!message.contains(original));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
        let log = crate::group_context::space_directory(root.path(), 1)
            .unwrap()
            .join("log.jsonl");
        assert!(
            !log.exists(),
            "launch guidance must not publish a Group entry"
        );
    }

    #[test]
    fn inline_append_is_composed_without_overriding_or_duplicate_flags() {
        let root = tempfile::tempdir().unwrap();
        let context = root.path().join("context.md");
        let discovery = discovery(&context).unwrap();
        let mut args = vec![
            "--model".into(),
            "custom".into(),
            "--append-system-prompt".into(),
            "user instruction".into(),
        ];
        append_text(&mut args, "--append-system-prompt", &[], &discovery).unwrap();
        assert_eq!(&args[..3], ["--model", "custom", "--append-system-prompt"]);
        assert_eq!(args[3], format!("user instruction\n\n{discovery}"));
        let previous = args.clone();
        append_text(&mut args, "--append-system-prompt", &[], &discovery).unwrap();
        assert_eq!(args, previous);
        let mut inline = vec!["--rules=user rules".into()];
        append_text(&mut inline, "--rules", &[], &discovery).unwrap();
        assert_eq!(inline, [format!("--rules=user rules\n\n{discovery}")]);
        let mut file = vec!["--append-system-prompt-file".into(), "user.md".into()];
        let original = file.clone();
        assert!(append_text(
            &mut file,
            "--append-system-prompt",
            &["--append-system-prompt-file"],
            &discovery
        )
        .is_err());
        assert_eq!(file, original);
    }

    #[cfg(unix)]
    #[test]
    fn text_providers_preserve_model_mode_and_permissions() {
        let root = tempfile::tempdir().unwrap();
        let path = crate::group_context::ensure_file(root.path(), 1).unwrap();
        for (command, flag) in [
            ("claude", "--append-system-prompt"),
            ("droid", "--append-system-prompt"),
            ("grok", "--rules"),
            ("grok-build", "--rules"),
        ] {
            let mut p = profile(command, &["--model", "custom"]);
            p.env.insert("USER_ENV".into(), "untouched".into());
            configure(&mut p, root.path(), 1, &path).unwrap();
            assert_eq!(
                p.args,
                [
                    flag,
                    discovery(&path).unwrap().as_str(),
                    "--model",
                    "custom"
                ]
            );
            assert_eq!(p.env["USER_ENV"], "untouched");
            assert_eq!(Path::new(&p.env["FORGE_CONTEXT_FILE"]), path);
        }
    }
    #[cfg(unix)]
    #[test]
    fn agy_shares_rules_by_context_and_preserves_user_files() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("AGENTS.md"), "user rules").unwrap();
        let path = crate::group_context::ensure_file(root.path(), 1).unwrap();
        std::fs::write(&path, "private shared facts").unwrap();
        let mut p = profile("agy", &["--model", "custom"]);
        configure(&mut p, root.path(), 1, &path).unwrap();
        assert_eq!(p.args[0], "--add-dir");
        let dir = PathBuf::from(&p.args[1]);
        assert_eq!(dir, root.path().join(".forge/contexts/1/agy"));
        assert_eq!(
            std::fs::read_to_string(dir.join("AGENTS.md")).unwrap(),
            discovery(&path).unwrap()
        );
        assert_eq!(&p.args[2..], ["--model", "custom"]);
        assert_eq!(
            std::fs::read_to_string(root.path().join("AGENTS.md")).unwrap(),
            "user rules"
        );
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "private shared facts"
        );
        let mut other = profile("agy", &[]);
        configure(&mut other, root.path(), 1, &path).unwrap();
        assert_eq!(other.args[1], p.args[1]);
        std::fs::write(dir.join("AGENTS.md"), "user modified").unwrap();
        let mut fresh = profile("agy", &[]);
        assert!(configure(&mut fresh, root.path(), 1, &path).is_err());
        assert!(fresh.args.is_empty());
        assert_eq!(
            std::fs::read_to_string(dir.join("AGENTS.md")).unwrap(),
            "user modified"
        );
    }
    #[cfg(unix)]
    #[test]
    fn ambiguous_codex_and_shared_opencode_are_not_modified() {
        let root = tempfile::tempdir().unwrap();
        let path = crate::group_context::ensure_file(root.path(), 1).unwrap();
        for (command, args) in [
            ("codex", vec!["-c", "developer_instructions=\"custom\""]),
            ("opencode", vec!["mini"]),
        ] {
            let mut p = profile(command, &args);
            let original = p.args.clone();
            assert!(configure(&mut p, root.path(), 1, &path).is_err());
            assert_eq!(p.args, original);
            assert!(p.env.is_empty());
        }
    }
}
