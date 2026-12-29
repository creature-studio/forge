//! Child-only OpenCode tab isolation. In OpenCode 2.2 a root tab can emit
//! aggregate activity for other tabs in the same project. Forge already owns
//! the panes; one managed OpenCode process should report only its own activity.
use anyhow::{anyhow, Result};
use portable_pty::CommandBuilder;
use serde_json::value::{to_raw_value, RawValue};
use std::{collections::BTreeMap, path::Path};

/// Forge owns the inner terminal. A Windows Terminal identity inherited
/// from the outer WSL host is not the PTY Grok actually talks to. Grok
/// 1.0.116 skips the OSC 7501 capability probe for that recognized terminal;
/// losing the false WT_SESSION marker restores normal auto negotiation.
/// Only normalize a new, exact Grok agent launch. No configuration or
/// permission settings are changed, and no terminal brand is fabricated.
pub fn normalize_grok_terminal(cmd: &mut CommandBuilder, profile_id: Option<&str>, is_agent: bool) {
    if !is_agent || profile_id != Some("agent:grok") {
        return;
    }
    let name = cmd
        .get_argv()
        .first()
        .and_then(|s| Path::new(s).file_name())
        .and_then(|s| s.to_str());
    if name.is_some_and(|name| {
        ["grok", "grok.exe", "grok.cmd", "grok.bat"]
            .iter()
            .any(|n| name.eq_ignore_ascii_case(n))
    }) {
        cmd.env_remove("WT_SESSION");
    }
}

const CONFIG: &str = "OPENCODE_CLI_CONFIG_CONTENT";
type Fields = BTreeMap<String, Box<RawValue>>;

/// Apply only to the native agent profile and its matching executable, after
/// the caller has composed the child environment. Never edit files, parent
/// environment, group metadata or existing PTYs. Errors must not quote config.
pub fn isolate_opencode_tabs(
    cmd: &mut CommandBuilder,
    profile_id: Option<&str>,
    is_agent: bool,
) -> Result<()> {
    if !is_agent || profile_id != Some("agent:opencode") {
        return Ok(());
    }
    let name = cmd
        .get_argv()
        .first()
        .and_then(|s| Path::new(s).file_name())
        .and_then(|s| s.to_str());
    if !name.is_some_and(|name| {
        ["opencode", "opencode.exe", "opencode.cmd", "opencode.bat"]
            .iter()
            .any(|n| name.eq_ignore_ascii_case(n))
    }) {
        return Ok(());
    }

    let mut config: Fields = match cmd.get_env(CONFIG) {
        None => Fields::new(),
        Some(value) => value.to_str().and_then(|s| serde_json::from_str(s).ok())
            .ok_or_else(|| anyhow!("OpenCode not started: {CONFIG} must be a UTF-8 JSON object; existing configuration was not changed"))?,
    };
    let mut tabs: Fields = match config.get("tabs") {
        None => Fields::new(),
        Some(raw) => serde_json::from_str(raw.get())
            .map_err(|_| anyhow!("OpenCode not started: {CONFIG}.tabs must be a JSON object; existing configuration was not changed"))?,
    };
    if tabs.get("mode").is_some_and(|raw| raw.get() == r#""off""#) {
        return Ok(());
    }
    // Forge wins for this one key; retain arbitrary valid values elsewhere,
    // including numeric tokens too large to round-trip through an f64.
    tabs.insert("mode".into(), to_raw_value("off")?);
    config.insert("tabs".into(), to_raw_value(&tabs)?);
    cmd.env(CONFIG, serde_json::to_string(&config)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    const PROFILE: Option<&str> = Some("agent:opencode");
    fn child(program: &str) -> CommandBuilder {
        let mut c = CommandBuilder::new(program);
        // A deterministic child fixture, independent of the developer's environment.
        c.env_clear();
        c.env("FORGE_GROUP_ID", "group-test");
        c.env("OTHER_SETTING", "untouched");
        c
    }
    fn content(cmd: &CommandBuilder) -> &str {
        cmd.get_env(CONFIG).unwrap().to_str().unwrap()
    }

    #[test]
    fn only_grok_agent_loses_false_outer_windows_terminal_marker() {
        for (program, profile, is_agent, normalized) in [
            ("/usr/bin/grok", Some("agent:grok"), true, true),
            ("Grok.EXE", Some("agent:grok"), true, true),
            ("grok", Some("agent:grok"), false, false),
            ("grok", Some("agent:codex"), true, false),
            ("grok-wrapper", Some("agent:grok"), true, false),
            ("bash", None, false, false),
        ] {
            let mut cmd = child(program);
            cmd.env("WT_SESSION", "outer-windows-terminal");
            cmd.env("TERM", "xterm-256color");
            cmd.env("TERM_PROGRAM", "");
            cmd.env("GROK_CONFIG", "unchanged");
            cmd.env("GROK_HOME", "/existing-home");
            normalize_grok_terminal(&mut cmd, profile, is_agent);
            normalize_grok_terminal(&mut cmd, profile, is_agent);
            assert_eq!(cmd.get_env("WT_SESSION").is_none(), normalized);
            assert_eq!(cmd.get_env("TERM").unwrap(), "xterm-256color");
            assert_eq!(cmd.get_env("TERM_PROGRAM").unwrap(), "");
            assert_eq!(cmd.get_env("GROK_CONFIG").unwrap(), "unchanged");
            assert_eq!(cmd.get_env("GROK_HOME").unwrap(), "/existing-home");
            assert_eq!(cmd.get_env("OTHER_SETTING").unwrap(), "untouched");
        }
    }

    #[test]
    fn absent_setting_only_adds_child_key_even_for_same_workspace() {
        let mut a = child("opencode");
        let mut b = child("opencode");
        a.cwd(".");
        b.cwd(".");
        isolate_opencode_tabs(&mut a, PROFILE, true).unwrap();
        assert_eq!(content(&a), r#"{"tabs":{"mode":"off"}}"#);
        assert!(b.get_env(CONFIG).is_none());
        isolate_opencode_tabs(&mut b, PROFILE, true).unwrap();
        let snapshot = |c: &CommandBuilder| {
            c.iter_full_env_as_str()
                .map(|(k, v)| (k.to_owned(), v.to_owned()))
                .collect::<BTreeMap<_, _>>()
        };
        let expected = [
            (CONFIG, r#"{"tabs":{"mode":"off"}}"#),
            ("FORGE_GROUP_ID", "group-test"),
            ("OTHER_SETTING", "untouched"),
        ]
        .map(|(k, v)| (k.into(), v.into()))
        .into();
        assert_eq!(snapshot(&a), expected);
        assert_eq!(snapshot(&b), expected);
    }

    #[test]
    fn config_merge_preserves_unrelated_values_and_replaces_explicit_mode() {
        let mut cmd = child("/usr/bin/opencode");
        cmd.env(CONFIG, r#"{"schema":1,"tabs":{"mode":"auto","custom":{"n":12345678901234567890123456789}},"other":["$literal",{"a":"ü"}]}"#);
        isolate_opencode_tabs(&mut cmd, PROFILE, true).unwrap();
        let fields: Fields = serde_json::from_str(content(&cmd)).unwrap();
        let tabs: Fields = serde_json::from_str(fields["tabs"].get()).unwrap();
        assert_eq!(tabs["mode"].get(), r#""off""#);
        assert_eq!(
            tabs["custom"].get(),
            r#"{"n":12345678901234567890123456789}"#
        );
        assert_eq!(fields["schema"].get(), "1");
        assert_eq!(fields["other"].get(), r#"["$literal",{"a":"ü"}]"#);
    }

    #[test]
    fn already_off_is_byte_preserving_and_idempotent() {
        let mut cmd = child("opencode");
        let raw = r#"{ "z":1, "tabs": { "mode": "off", "color": "red" } }"#;
        cmd.env(CONFIG, raw);
        for _ in 0..2 {
            isolate_opencode_tabs(&mut cmd, PROFILE, true).unwrap();
            assert_eq!(content(&cmd), raw);
        }
    }

    #[test]
    fn malformed_or_non_object_fails_without_disclosing_or_mutating_input() {
        for raw in [
            "",
            "{bad",
            "[]",
            "null",
            r#"{"tabs":null}"#,
            r#"{"tabs":["private-test-marker"]}"#,
            r#"{"tabs":"private-test-marker"}"#,
        ] {
            let mut cmd = child("opencode");
            cmd.env(CONFIG, raw);
            let error = isolate_opencode_tabs(&mut cmd, PROFILE, true)
                .unwrap_err()
                .to_string();
            assert!(error.contains(CONFIG));
            assert!(!error.contains("private-test-marker"));
            assert_eq!(content(&cmd), raw);
        }
    }

    #[test]
    fn name_profile_and_agent_flag_are_all_required() {
        for (program, profile, agent) in [
            ("codex", PROFILE, true),
            ("bash", PROFILE, true),
            ("opencode-wrapper", PROFILE, true),
            ("opencode", Some("agent:droid"), true),
            ("opencode", Some("custom"), true),
            ("opencode", None, true),
            ("opencode", PROFILE, false),
        ] {
            let mut cmd = child(program);
            cmd.env(CONFIG, "unchanged-invalid");
            isolate_opencode_tabs(&mut cmd, profile, agent).unwrap();
            assert_eq!(content(&cmd), "unchanged-invalid");
        }
        for program in ["opencode", "opencode.exe", "OpenCode.CMD", "opencode.bat"] {
            let mut cmd = child(program);
            isolate_opencode_tabs(&mut cmd, PROFILE, true).unwrap();
            assert_eq!(content(&cmd), r#"{"tabs":{"mode":"off"}}"#);
        }
    }
    #[cfg(unix)]
    #[test]
    fn non_utf8_is_not_silently_replaced() {
        use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
        let raw = OsStr::from_bytes(b"{\xFE}");
        let mut cmd = child("opencode");
        cmd.env(CONFIG, raw);
        assert!(isolate_opencode_tabs(&mut cmd, PROFILE, true).is_err());
        assert_eq!(cmd.get_env(CONFIG), Some(raw));
    }
}
