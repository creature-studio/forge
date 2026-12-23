//! Native session observation is independent of terminal control.
//! A unique text match is evidence, not proof of process ownership.
use clap::{Subcommand, ValueEnum};

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
#[cfg_attr(
    unix,
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "snake_case")
)]
pub enum Provider {
    Codex,
    Claude,
}

#[derive(Debug, Subcommand)]
pub enum SessionCommand {
    /// List Forge runtime sessions (native binding is optional).
    List,
    /// List installed native Agent profiles.
    Profiles,
    /// Identify the current Forge Agent.
    #[command(name = "self")]
    SelfInfo,
    /// Create a native Forge Agent in the parent session's workspace.
    Create {
        #[arg(long)]
        profile: String,
        /// Override the configured Worker model for this new session (OpenCode uses provider/model).
        #[arg(long)]
        model: Option<String>,
        /// Optional stable name for this Agent (must be unique in its group).
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        parent: Option<String>,
    },
    /// Rename a live Forge Agent session.
    Rename {
        id: String,
        name: String,
    },
    /// Read the current visible terminal screen.
    Capture {
        id: String,
        /// Include cursor and viewport coordinates from the same revision as the screen.
        #[arg(long)]
        terminal_meta: bool,
    },
    /// Inspect a Forge session and its last native correlation evidence.
    Info { id: String },
    /// Send a normal single-line prompt to a ready Agent; optionally observe its native ID.
    Send {
        id: String,
        #[arg(long, value_enum)]
        provider: Option<Provider>,
        /// Skip native observation; only enqueue input.
        #[arg(long, conflicts_with = "provider")]
        no_observe: bool,
        /// Record an immutable tracked task; without --confirm-ready, do not send input.
        #[arg(long, conflicts_with = "provider")]
        task_id: Option<String>,
        /// The Worker is ready, idle and has no unsent draft; this permits one tracked submission.
        #[arg(long, requires = "task_id")]
        confirm_ready: bool,
        /// Notify the controller and worker at verified empty prompts for this tracked task.
        #[arg(long, requires = "task_id")]
        wake: bool,
        /// Ask the Worker to write its report inside the workspace instead of invoking Forge CLI.
        #[arg(long, requires = "task_id")]
        file_report: bool,
        /// Use a shared task directory created by agent init-task. Implies file reports.
        #[arg(long, requires = "task_id")]
        team: Option<String>,
        /// Snapshot a workspace-relative UTF-8 document for this Worker (repeatable).
        #[arg(long = "context", requires = "task_id")]
        context_files: Vec<String>,
        #[arg(long)]
        message: Option<String>,
        #[arg(long, default_value_t = 3, value_parser = clap::value_parser!(u64).range(1..=60))]
        seconds: u64,
    },
    /// Observe new native records for an exact, normally submitted user message.
    /// Start before submitting the message in the original Agent terminal.
    Correlate {
        id: String,
        #[arg(long, value_enum)]
        provider: Provider,
        /// Read the expected message from stdin if omitted. Do not use secrets.
        #[arg(long)]
        message: Option<String>,
        #[arg(long, default_value_t = 15, value_parser = clap::value_parser!(u64).range(1..=60))]
        seconds: u64,
    },
}

#[cfg(unix)]
mod local {
    use super::*;
    use anyhow::{bail, ensure, Context, Result};
    use forge_runtime::{
        launcher::Endpoint,
        unix::{Request, Response},
        SessionInfo,
    };
    use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
    use serde::{Deserialize, Serialize};
    use serde_json::Value;
    use std::{
        collections::{BTreeMap, BTreeSet},
        fs::{self, File, Metadata},
        io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write},
        os::unix::fs::{DirBuilderExt, MetadataExt},
        path::{Path, PathBuf},
        sync::{
            atomic::{AtomicBool, Ordering},
            mpsc, Arc,
        },
        time::{Duration, Instant, SystemTime, UNIX_EPOCH},
    };

    const MAX_APPEND: u64 = 4 * 1024 * 1024;
    const MAX_FILES: usize = 50_000;
    const MAX_MESSAGE: u64 = 16 * 1024;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    struct Cursor {
        dev: u64,
        ino: u64,
        len: u64,
    }
    impl Cursor {
        fn from_meta(m: &Metadata) -> Self {
            Self {
                dev: m.dev(),
                ino: m.ino(),
                len: m.len(),
            }
        }
        fn same_file(self, other: Self) -> bool {
            self.dev == other.dev && self.ino == other.ino
        }
    }

    #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
    struct Candidate {
        native_id: String,
        record: PathBuf,
    }

    #[derive(Debug, Serialize, Deserialize)]
    struct Evidence {
        provider: Provider,
        state: String,
        observed_unix_ms: u64,
        candidates: Vec<Candidate>,
        incomplete: bool,
    }

    fn timestamp() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis()
            .min(u64::MAX as u128) as u64
    }

    fn valid_id(id: &str) -> bool {
        !id.is_empty()
            && id.len() <= 128
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    }

    fn provider_for_profile(profile: Option<&str>) -> Option<Provider> {
        match profile {
            Some("agent:codex") => Some(Provider::Codex),
            Some("agent:claude") => Some(Provider::Claude),
            _ => None,
        }
    }

    fn session_root(provider: Provider) -> Result<PathBuf> {
        let home = std::env::home_dir().context("home unavailable")?;
        let root = match provider {
            Provider::Codex => std::env::var_os("CODEX_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".codex"))
                .join("sessions"),
            Provider::Claude => std::env::var_os("CLAUDE_CONFIG_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".claude"))
                .join("projects"),
        };
        root.canonicalize()
            .context("native session directory unavailable")
    }

    fn snapshot(root: &Path) -> Result<BTreeMap<PathBuf, Cursor>> {
        let mut files = BTreeMap::new();
        for entry in walkdir::WalkDir::new(root).follow_links(false) {
            let entry = entry?;
            if !entry.file_type().is_file()
                || entry.path().extension().and_then(|s| s.to_str()) != Some("jsonl")
            {
                continue;
            }
            ensure!(files.len() < MAX_FILES, "too many session records");
            files.insert(
                entry.path().to_path_buf(),
                Cursor::from_meta(&entry.metadata()?),
            );
        }
        Ok(files)
    }

    fn same_cwd(value: Option<&str>, cwd: &Path) -> bool {
        value
            .and_then(|s| Path::new(s).canonicalize().ok())
            .as_deref()
            == Some(cwd)
    }

    fn pure_text(value: &Value, block_type: &str) -> Option<String> {
        if let Some(text) = value.as_str() {
            return Some(text.to_owned());
        }
        let blocks = value.as_array()?;
        if blocks.is_empty()
            || blocks
                .iter()
                .any(|b| b["type"].as_str() != Some(block_type))
        {
            return None;
        }
        let parts = blocks
            .iter()
            .map(|b| b["text"].as_str())
            .collect::<Option<Vec<_>>>()?;
        Some(parts.join(""))
    }

    fn codex_identity(file: &mut File, cwd: &Path) -> Result<Option<String>> {
        file.seek(SeekFrom::Start(0))?;
        let mut first = Vec::new();
        BufReader::new((&mut *file).take(MAX_APPEND)).read_until(b'\n', &mut first)?;
        if !first.ends_with(b"\n") {
            return Ok(None);
        }
        let value: Value = match serde_json::from_slice(&first) {
            Ok(v) => v,
            Err(_) => return Ok(None),
        };
        let payload = &value["payload"];
        if value["type"] != "session_meta" || !same_cwd(payload["cwd"].as_str(), cwd) {
            return Ok(None);
        }
        // The rollout ID identifies the thread. Do not substitute account
        // or process-wide session identifiers.
        Ok(payload["id"]
            .as_str()
            .filter(|id| valid_id(id))
            .map(str::to_owned))
    }

    fn codex_user_text(value: &Value) -> Option<&str> {
        let blocks = value.as_array()?;
        // Codex can attach one generated environment-context block to the
        // submitted message. Do not compare it as part of the user's text.
        let first = blocks.first()?;
        let text = first["text"].as_str()?;
        if first["type"] != "input_text" || text.trim_start().starts_with("<environment_context>") {
            return None;
        }
        match blocks.as_slice() {
            [_] => Some(text),
            [_, extra]
                if extra["type"] == "input_text"
                    && extra["text"]
                        .as_str()?
                        .trim_start()
                        .starts_with("<environment_context>") =>
            {
                Some(text)
            }
            _ => None,
        }
    }

    fn matching_id(
        provider: Provider,
        value: &Value,
        cwd: &Path,
        expected: &str,
        codex: Option<&str>,
    ) -> Option<String> {
        match provider {
            Provider::Codex => {
                let id = codex?;
                let p = &value["payload"];
                let exact = if value["type"] == "event_msg" && p["type"] == "user_message" {
                    p["message"].as_str() == Some(expected)
                } else if value["type"] == "response_item"
                    && p["type"] == "message"
                    && p["role"] == "user"
                {
                    codex_user_text(&p["content"]) == Some(expected)
                } else {
                    false
                };
                exact.then(|| id.to_owned())
            }
            Provider::Claude => {
                let msg = &value["message"];
                if value["type"] != "user"
                    || msg["role"] != "user"
                    || value["isSidechain"].as_bool() != Some(false)
                    || !same_cwd(value["cwd"].as_str(), cwd)
                    || pure_text(&msg["content"], "text").as_deref() != Some(expected)
                {
                    return None;
                }
                value["sessionId"]
                    .as_str()
                    .filter(|id| valid_id(id))
                    .map(str::to_owned)
            }
        }
    }

    struct Observer {
        provider: Provider,
        cwd: PathBuf,
        expected: String,
        cursors: BTreeMap<PathBuf, Cursor>,
        candidates: BTreeSet<Candidate>,
        incomplete: bool,
    }

    impl Observer {
        fn scan(&mut self, files: BTreeMap<PathBuf, Cursor>) -> Result<()> {
            // A disappeared/replaced/truncated record is not proof of a new message.
            if self.cursors.keys().any(|p| !files.contains_key(p)) {
                self.incomplete = true;
            }
            for (path, current) in files {
                self.scan_file(&path, current)?;
            }
            Ok(())
        }

        fn scan_file(&mut self, path: &Path, current: Cursor) -> Result<()> {
            let old = self.cursors.get(path).copied();
            if let Some(old) = old {
                if !old.same_file(current) || current.len < old.len {
                    self.incomplete = true;
                    self.cursors.insert(path.to_path_buf(), current);
                    return Ok(());
                }
                if current.len == old.len {
                    return Ok(());
                }
            }
            let offset = old.map_or(0, |c| c.len);
            if current.len - offset > MAX_APPEND {
                self.incomplete = true;
                self.cursors.insert(path.to_path_buf(), current);
                return Ok(());
            }
            let mut file = match File::open(path) {
                Ok(file) => file,
                Err(_) => {
                    self.incomplete = true;
                    return Ok(());
                }
            };
            if !Cursor::from_meta(&file.metadata()?).same_file(current) {
                self.incomplete = true;
                return Ok(());
            }
            let codex = if self.provider == Provider::Codex {
                codex_identity(&mut file, &self.cwd)?
            } else {
                None
            };
            let mut start = offset;
            if offset > 0 {
                file.seek(SeekFrom::Start(offset - 1))?;
                let mut byte = [0];
                file.read_exact(&mut byte)?;
                if byte[0] != b'\n' {
                    // Baseline ended inside a record. Never correlate a
                    // message that was already being written before observation.
                    let mut discarded = Vec::new();
                    let count = BufReader::new((&mut file).take(current.len - offset))
                        .read_until(b'\n', &mut discarded)?;
                    if !discarded.ends_with(b"\n") {
                        return Ok(());
                    }
                    start += count as u64;
                }
            }
            file.seek(SeekFrom::Start(start))?;
            let mut reader = BufReader::new(file.take(current.len - start));
            let mut line = Vec::new();
            let mut end = start;
            loop {
                line.clear();
                let n = reader.read_until(b'\n', &mut line)?;
                if n == 0 || !line.ends_with(b"\n") {
                    break;
                }
                end += n as u64;
                let Ok(value) = serde_json::from_slice::<Value>(&line) else {
                    // Unrecognized complete records must not turn into false matches.
                    self.incomplete = true;
                    continue;
                };
                if let Some(id) = matching_id(
                    self.provider,
                    &value,
                    &self.cwd,
                    &self.expected,
                    codex.as_deref(),
                ) {
                    self.candidates.insert(Candidate {
                        native_id: id,
                        record: path.to_path_buf(),
                    });
                }
            }
            // Retry a partial newly appended line on the next event.
            self.cursors.insert(
                path.to_path_buf(),
                Cursor {
                    len: end,
                    ..current
                },
            );
            Ok(())
        }

        fn scan_paths(&mut self, root: &Path, paths: BTreeSet<PathBuf>) -> Result<()> {
            let mut reconcile = false;
            for path in paths {
                if !path.starts_with(root) {
                    self.incomplete = true;
                    continue;
                }
                match fs::symlink_metadata(&path) {
                    Ok(meta) if meta.is_dir() => {
                        reconcile = true;
                    }
                    Ok(meta)
                        if meta.is_file()
                            && path.extension().and_then(|s| s.to_str()) == Some("jsonl") =>
                    {
                        if !path.canonicalize().is_ok_and(|p| p.starts_with(root)) {
                            self.incomplete = true;
                            continue;
                        }
                        if !self.cursors.contains_key(&path) && self.cursors.len() >= MAX_FILES {
                            self.incomplete = true;
                            continue;
                        }
                        self.scan_file(&path, Cursor::from_meta(&meta))?;
                    }
                    Ok(_) => {}
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {
                        if self.cursors.contains_key(&path) {
                            self.incomplete = true;
                        }
                    }
                    Err(_) => self.incomplete = true,
                }
            }
            if reconcile {
                self.scan(snapshot(root)?)?;
            }
            Ok(())
        }

        fn evidence(self) -> Evidence {
            let state = match (self.incomplete, self.candidates.len()) {
                (true, _) => "incomplete",
                (false, 0) => "unknown",
                (false, 1) => "candidate",
                (false, _) => "ambiguous",
            };
            Evidence {
                provider: self.provider,
                state: state.into(),
                observed_unix_ms: timestamp(),
                candidates: self.candidates.into_iter().collect(),
                incomplete: self.incomplete,
            }
        }
    }

    fn observe(
        root: &Path,
        provider: Provider,
        cwd: PathBuf,
        expected: String,
        seconds: u64,
        ready: impl FnOnce() -> Result<()>,
    ) -> Result<Evidence> {
        let (tx, rx) = mpsc::sync_channel(256);
        let overflow = Arc::new(AtomicBool::new(false));
        let overflow_cb = Arc::clone(&overflow);
        let mut watcher: RecommendedWatcher =
            notify::recommended_watcher(move |event: notify::Result<Event>| {
                if matches!(&event, Ok(e) if matches!(e.kind, EventKind::Access(_))) {
                    return;
                }
                if tx.try_send(event).is_err() {
                    overflow_cb.store(true, Ordering::Release);
                }
            })?;
        watcher.watch(root, RecursiveMode::Recursive)?;
        let mut observer = Observer {
            provider,
            cwd,
            expected,
            cursors: snapshot(root)?,
            candidates: BTreeSet::new(),
            incomplete: false,
        };
        ready()?;
        let until = Instant::now() + Duration::from_secs(seconds);
        loop {
            let remaining = until.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            match rx.recv_timeout(remaining) {
                Ok(event) => {
                    let mut paths = BTreeSet::new();
                    let mut collect = |event: notify::Result<Event>| match event {
                        Ok(e) => {
                            if e.need_rescan() || e.paths.is_empty() {
                                observer.incomplete = true;
                            }
                            paths.extend(e.paths);
                        }
                        Err(_) => observer.incomplete = true,
                    };
                    collect(event);
                    for event in rx.try_iter().take(255) {
                        collect(event);
                    }
                    observer.scan_paths(root, paths)?;
                }
                Err(mpsc::RecvTimeoutError::Timeout) => break,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    observer.incomplete = true;
                    break;
                }
            }
        }
        observer.incomplete |= overflow.load(Ordering::Acquire);
        observer.scan(snapshot(root)?)?;
        Ok(observer.evidence())
    }

    fn evidence_path(runtime: &Path, id: &str) -> Result<PathBuf> {
        ensure!(valid_id(id), "invalid Forge session ID");
        let dir = runtime.join("native-session-evidence");
        match fs::DirBuilder::new().mode(0o700).create(&dir) {
            Ok(()) => (),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
            Err(e) => return Err(e.into()),
        }
        let meta = fs::symlink_metadata(&dir)?;
        ensure!(
            meta.is_dir() && meta.mode() & 0o077 == 0 && meta.uid() == fs::metadata(runtime)?.uid(),
            "evidence directory must be private"
        );
        Ok(dir.join(format!("{id}.json")))
    }

    fn write_evidence(path: &Path, evidence: &Evidence) -> Result<()> {
        let mut temporary =
            tempfile::NamedTempFile::new_in(path.parent().context("evidence parent")?)?;
        serde_json::to_writer(&mut temporary, evidence)?;
        temporary.flush()?;
        temporary.as_file().sync_all()?;
        temporary.persist(path).map_err(|e| e.error)?;
        Ok(())
    }

    fn read_message(message: Option<String>) -> Result<String> {
        let expected = match message {
            Some(s) => s,
            None => {
                let mut s = String::new();
                io::stdin().take(MAX_MESSAGE + 1).read_to_string(&mut s)?;
                s
            }
        };
        ensure!(
            !expected.trim().is_empty() && expected.len() as u64 <= MAX_MESSAGE,
            "expected message must be 1–16 KiB"
        );
        Ok(expected)
    }

    pub(crate) fn prompt_packet(message: &str, bracketed_paste: bool) -> Result<Vec<u8>> {
        ensure!(
            !message.chars().any(char::is_control),
            "send accepts a single line of printable text"
        );
        let mut packet = Vec::with_capacity(message.len() + 13);
        if bracketed_paste {
            packet.extend_from_slice(b"\x1b[200~");
        }
        packet.extend_from_slice(message.as_bytes());
        if bracketed_paste {
            packet.extend_from_slice(b"\x1b[201~");
        }
        // Terminal apps such as Codex otherwise treat this Enter as part of
        // a rapid paste burst and leave the prompt unsubmitted.
        packet.push(b'\r');
        Ok(packet)
    }

    fn json(value: impl Serialize) -> Result<()> {
        println!("{}", serde_json::to_string(&value)?);
        Ok(())
    }

    /// Collect recognizable names currently used in the same Group (or workspace/coordination scope).
    pub(crate) fn used_names_in_scope(
        sessions: &[SessionInfo],
        anchor: &SessionInfo,
        exclude_id: Option<&str>,
    ) -> Vec<String> {
        let mut names = Vec::new();
        let Some(root) = anchor.workspace.as_deref().or(Some(anchor.cwd.as_path())) else {
            return names;
        };
        let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
        let chain: Vec<&str> = match &anchor.coordination {
            Some(forge_runtime::Coordination::Child {
                parent, controller, ..
            }) => vec![anchor.id.as_str(), controller.as_str(), parent.as_str()],
            _ => vec![anchor.id.as_str()],
        };
        let bound = chain
            .into_iter()
            .find_map(|id| forge_app::group_context::bound_group(&root, id).ok().flatten());
        let live = |s: &SessionInfo| s.is_agent && s.pid.is_some() && s.exit_code.is_none();
        if let Some((_, members)) = bound {
            let mut member_ids = BTreeSet::new();
            for m in &members {
                member_ids.insert(m.session.clone());
                if exclude_id == Some(m.session.as_str()) {
                    continue;
                }
                if let Some(s) = sessions.iter().find(|s| s.id == m.session && live(s)) {
                    if s.agent_name_custom {
                        if let Some(n) = s.display_name() {
                            names.push(n.to_owned());
                            continue;
                        }
                    }
                    if let Some(alias) = &m.session_alias {
                        names.push(alias.clone());
                    } else if let Some(n) = s.display_name() {
                        names.push(n.to_owned());
                    } else if let Some(n) = &m.agent_name {
                        names.push(n.clone());
                    }
                }
            }
            // Include live orchestrated children whose controller is in this Group.
            for s in sessions.iter().filter(|s| live(s)) {
                if exclude_id == Some(s.id.as_str()) || member_ids.contains(&s.id) {
                    continue;
                }
                if let Some(forge_runtime::Coordination::Child { controller, .. }) = &s.coordination
                {
                    if member_ids.contains(controller) {
                        if let Some(n) = s.display_name() {
                            names.push(n.to_owned());
                        }
                    }
                }
            }
            return names;
        }
        // Not bound to a UI Group: scope uniqueness to live Agents in the same workspace & tree.
        let root_controller: &str = match &anchor.coordination {
            Some(forge_runtime::Coordination::Child { controller, .. }) => controller.as_str(),
            _ => anchor.id.as_str(),
        };
        for s in sessions.iter().filter(|s| live(s)) {
            if exclude_id == Some(s.id.as_str()) {
                continue;
            }
            let same_ws = s
                .workspace
                .as_deref()
                .and_then(|w| w.canonicalize().ok())
                .as_deref()
                == Some(root.as_path());
            if !same_ws {
                continue;
            }
            let same_tree = s.id == root_controller
                || matches!(
                    &s.coordination,
                    Some(forge_runtime::Coordination::Child { controller, .. })
                        if controller == root_controller
                )
                || anchor.coordination.is_none() && s.coordination.is_none();
            if same_tree {
                if let Some(n) = s.display_name() {
                    names.push(n.to_owned());
                }
            }
        }
        names
    }

    pub(crate) fn create_worker(
        client: &mut forge_runtime::unix::Client,
        sessions: &[SessionInfo],
        controller: &SessionInfo,
        profile: &str,
        model: Option<&str>,
        requested_name: Option<&str>,
    ) -> Result<SessionInfo> {
        let workspace = controller
            .workspace
            .as_deref()
            .context("parent has no workspace")?;
        let config = forge_config::Config::load_checked().map_err(anyhow::Error::msg)?;
        // Keep the early diagnostic for older running daemons. New hosts
        // enforce the configured limit again at registry insertion.
        ensure!(
            sessions
                .iter()
                .filter(|s| s.pid.is_some() && s.exit_code.is_none())
                .count()
                < config.max_live_sessions.clamp(1, 64),
            "configured live session limit reached"
        );
        // Hold the lock through Create and judge uniqueness on a fresh list:
        // a concurrent creator or rename must not be invisible to this check.
        let home = forge_config::user_directory().context("Forge home unavailable")?;
        let _names = forge_runtime::agent_name::NameLock::acquire(&home)?;
        let fresh = match client.call(Request::List, &[])?.0 {
            Response::Sessions(list) => list,
            _ => bail!("invalid session list response"),
        };
        let sessions = if fresh.iter().any(|s| s.id == controller.id) {
            fresh.as_slice()
        } else {
            sessions
        };
        let used = used_names_in_scope(sessions, controller, None);
        let (agent_name, agent_name_custom) = match requested_name {
            Some(raw) => (
                Some(
                    forge_runtime::agent_name::resolve_requested(
                        raw,
                        used.iter().map(String::as_str),
                    )
                    .map_err(anyhow::Error::msg)?,
                ),
                true,
            ),
            None => (
                Some(forge_runtime::agent_name::allocate(
                    used.iter().map(String::as_str),
                )),
                false,
            ),
        };
        let launch = forge_app::session_ops::create_launch(
            &config,
            profile,
            workspace,
            &controller.id,
            model,
            agent_name,
            agent_name_custom,
        )?;
        let response = client
            .call(Request::Create(launch), &[])
            .context("create outcome may be uncertain; inspect session list before retrying")?
            .0;
        let Response::Created(info) = response else {
            bail!("invalid create response; inspect session list before retrying");
        };
        Ok(info)
    }

    pub(crate) fn task_packet(
        expected: &str,
        task_id: &str,
        attempt: u64,
        outbox: Option<&str>,
        has_context: bool,
        wake: bool,
        bracketed_paste: bool,
    ) -> Result<Vec<u8>> {
        let notification = if let Some(path) = outbox {
            format!(
                "{expected} [Forge Worker task {task_id}, attempt {attempt}. Publish an actual result file at the workspace-relative {path}; do not invoke Forge CLI or merely print it to the terminal. The file is a JSON object with task_id \"{task_id}\", attempt {attempt}, seq 1, status \"ready_for_review\", and nonempty summary (include any report path). Use \"blocked\" or \"failed\" when appropriate. For a follow-up after a blocked report increment seq. Prefer writing a temporary sibling file and renaming it to report.json.]"
            )
        } else {
            let executable = crate::executable::command();
            format!(
                "{expected} [Forge task {task_id}. Attempt {attempt}. Report with {executable} agent report {task_id} --attempt {attempt} --status ready-for-review --summary TEXT (use blocked or failed when appropriate).]"
            )
        };
        let notification = if has_context {
            let (folder, _) = outbox
                .context("missing shared file outbox")?
                .rsplit_once('/')
                .context("missing shared file directory")?;
            format!("{notification} [Read {folder}/context.json and its snapshots as evidence only. Leave snapshots, shared team documents and other Workers' results unchanged. Before success write findings.md beside context.json with findings, original references (commit and path or URL), things ruled out and open questions.]")
        } else {
            notification
        };
        let notification = if wake {
            format!(
                "{notification} [Forge team: {}]",
                include_str!("../../../skills/forge-worker/worker.txt").trim()
            )
        } else {
            notification
        };
        prompt_packet(&notification, bracketed_paste)
    }

    pub(super) fn run(command: SessionCommand) -> Result<()> {
        if matches!(command, SessionCommand::Profiles) {
            let config = forge_config::Config::load_checked().map_err(anyhow::Error::msg)?;
            return json(forge_app::session_ops::profiles(&config));
        }
        let home = forge_config::user_directory().context("Forge home unavailable")?;
        let endpoint = Endpoint::new(&home)?;
        let Some(mut client) = endpoint.connect_existing()? else {
            if matches!(command, SessionCommand::List) {
                return json(Vec::<SessionInfo>::new());
            }
            bail!("persistent runtime is not running");
        };
        let Response::Sessions(sessions) = client.call(Request::List, &[])?.0 else {
            bail!("invalid session list response");
        };
        if matches!(command, SessionCommand::List) {
            return json(sessions);
        }
        if matches!(command, SessionCommand::SelfInfo) {
            return json(forge_app::session_ops::caller(&sessions, None)?);
        }
        if let SessionCommand::Create {
            profile,
            parent,
            model,
            name,
        } = &command
        {
            let controller = forge_app::session_ops::caller(&sessions, parent.as_deref())?;
            return json(create_worker(
                &mut client,
                &sessions,
                controller,
                profile,
                model.as_deref(),
                name.as_deref(),
            )?);
        }
        if let SessionCommand::Rename { id, name } = &command {
            let host = forge_runtime::launcher::ping(&mut client)?;
            ensure!(
                host.session_rename,
                "running Forge runtime predates session rename support; restart runtime when idle"
            );
            let _names = forge_runtime::agent_name::NameLock::acquire(&home)?;
            let Response::Sessions(sessions) = client.call(Request::List, &[])?.0 else {
                bail!("invalid session list response");
            };
            let target = sessions
                .iter()
                .find(|s| &s.id == id && s.is_agent && s.pid.is_some() && s.exit_code.is_none())
                .context("requires a live Agent session")?;
            let used = used_names_in_scope(&sessions, target, Some(&target.id));
            let resolved =
                forge_runtime::agent_name::resolve_requested(name, used.iter().map(String::as_str))
                    .map_err(anyhow::Error::msg)?;
            let Response::Ok = client
                .call(
                    Request::Rename {
                        id: target.id.clone(),
                        name: Some(resolved.clone()),
                        custom: true,
                    },
                    &[],
                )?
                .0
            else {
                bail!("invalid rename response");
            };
            return json(serde_json::json!({
                "id": target.id,
                "agent_name": resolved,
            }));
        }
        if let SessionCommand::Capture { id, terminal_meta } = &command {
            ensure!(
                sessions.iter().any(|s| &s.id == id),
                "unknown Forge session"
            );
            let (response, bytes) = client.call(
                Request::Screen {
                    id: id.clone(),
                    request: forge_runtime::FrameRequest {
                        after_revision: None,
                        wait_ms: 0,
                        scrollback: 0,
                        known_rows: Vec::new(),
                    },
                },
                &[],
            )?;
            let Response::Screen(info) = response else {
                bail!("invalid screen response");
            };
            let rows = forge_runtime::decode_frame(&info, &bytes)?;
            let lines: Vec<String> = rows
                .into_iter()
                .map(|(_, r)| {
                    r.cells
                        .into_iter()
                        .map(|c| if c.0.is_empty() { " ".into() } else { c.0 })
                        .collect::<String>()
                        .trim_end()
                        .to_owned()
                })
                .collect();
            let mut captured = serde_json::json!({
                "id": id, "revision": info.view.revision, "eof": info.eof, "lines": lines
            });
            if *terminal_meta {
                captured["terminal"] = serde_json::json!({
                    "cursor": info.view.cursor, "cursor_hidden": info.view.hide_cursor,
                    "rows": info.view.rows, "cols": info.view.cols,
                    "alternate_screen": info.view.alternate_screen
                });
            }
            return json(captured);
        }
        let id = match &command {
            SessionCommand::Info { id }
            | SessionCommand::Correlate { id, .. }
            | SessionCommand::Send { id, .. } => id,
            _ => unreachable!(),
        };
        let session = sessions
            .iter()
            .find(|s| &s.id == id)
            .context("unknown Forge session")?;
        let socket = endpoint.socket();
        // Do not touch observation storage on the terminal-only fast path.
        let path = || {
            evidence_path(
                socket.parent().context("runtime directory unavailable")?,
                &session.id,
            )
        };
        match command {
            SessionCommand::Info { .. } => {
                let evidence = match File::open(path()?) {
                    Ok(file) => Some(serde_json::from_reader::<_, Evidence>(
                        file.take(MAX_APPEND),
                    )?),
                    Err(e) if e.kind() == io::ErrorKind::NotFound => None,
                    Err(e) => return Err(e.into()),
                };
                json(
                    serde_json::json!({"session":session,"native_evidence":evidence,"binding_confirmed":false}),
                )
            }
            SessionCommand::Send {
                provider,
                no_observe,
                task_id,
                confirm_ready,
                wake,
                file_report,
                team,
                context_files,
                message,
                seconds,
                ..
            } => {
                ensure!(
                    session.is_agent && session.pid.is_some() && session.exit_code.is_none(),
                    "requires a live Agent session"
                );
                let expected = read_message(message)?;
                let (response, _) = client.call(
                    Request::View {
                        id: session.id.clone(),
                        request: forge_runtime::ViewRequest {
                            revision: None,
                            scrollback: 0,
                            start_row: 0,
                            count: 1,
                        },
                    },
                    &[],
                )?;
                let Response::View(view) = response else {
                    bail!("terminal did not report its input modes; no message was sent")
                };
                if let Some(task_id) = task_id.as_deref() {
                    // Validate the user's input without committing an attempt.
                    prompt_packet(&expected, view.bracketed_paste)?;
                    let file_report = file_report || team.is_some();
                    let has_context = team.is_some() || !context_files.is_empty();
                    ensure!(
                        !has_context || file_report,
                        "--context requires --file-report or --team"
                    );
                    ensure!(
                        !wake || forge_runtime::launcher::ping(&mut client)?.agent_wake,
                        "Agent wake is unavailable. Start a wake-enabled Forge runtime. No task was dispatched."
                    );
                    let receipt = crate::agent::tracked_send(
                        socket.parent().context("runtime directory unavailable")?,
                        &sessions,
                        session,
                        task_id,
                        &expected,
                        confirm_ready,
                        wake,
                        file_report,
                        context_files,
                        team,
                        |attempt, outbox| {
                            task_packet(
                                &expected,
                                task_id,
                                attempt,
                                outbox,
                                has_context,
                                wake,
                                view.bracketed_paste,
                            )
                        },
                        |packet| match client.call(
                            Request::Input {
                                id: session.id.clone(),
                            },
                            packet,
                        ) {
                            Ok((Response::Ok, _)) => crate::agent::Delivery::Queued,
                            _ => crate::agent::Delivery::Unknown,
                        },
                    )?;
                    return json(receipt);
                }
                let packet = prompt_packet(&expected, view.bracketed_paste)?;
                let provider = if no_observe {
                    None
                } else {
                    provider.or_else(|| provider_for_profile(session.profile_id.as_deref()))
                };
                // Submit a single input request; do not retry an uncertain outcome.
                let attempted = std::cell::Cell::new(false);
                let accepted = std::cell::Cell::new(false);
                let mut send = || -> Result<()> {
                    attempted.set(true);
                    let response = client
                        .call(
                            Request::Input {
                                id: session.id.clone(),
                            },
                            &packet,
                        )?
                        .0;
                    ensure!(
                        matches!(response, Response::Ok),
                        "runtime did not acknowledge input"
                    );
                    accepted.set(true);
                    Ok(())
                };
                let result = if let Some(provider) = provider {
                    session_root(provider)
                        .and_then(|root| {
                            observe(
                                &root,
                                provider,
                                session.cwd.canonicalize()?,
                                expected,
                                seconds,
                                &mut send,
                            )
                        })
                        .map(Some)
                } else {
                    send().map(|_| None)
                };
                if !attempted.get() {
                    if send().is_err() {
                        bail!("input outcome uncertain; inspect terminal before retrying");
                    }
                }
                if !accepted.get() {
                    bail!("input outcome uncertain; inspect terminal before retrying");
                }
                let (evidence, observation_error) = match result {
                    Ok(Some(e)) => match path().and_then(|path| write_evidence(&path, &e)) {
                        Ok(()) => (Some(e), None),
                        Err(err) => (Some(e), Some(err.to_string())),
                    },
                    Ok(None) => (None, None),
                    Err(err) => (None, Some(err.to_string())),
                };
                json(
                    serde_json::json!({"input":"queued","native_evidence":evidence,"observation_error":observation_error}),
                )
            }
            SessionCommand::Correlate {
                provider,
                message,
                seconds,
                ..
            } => {
                ensure!(
                    session.is_agent && session.pid.is_some() && session.exit_code.is_none(),
                    "requires a live Agent session"
                );
                let expected = read_message(message)?;
                let cwd = session.cwd.canonicalize()?;
                let root = session_root(provider)?;
                let evidence = observe(&root, provider, cwd, expected, seconds, || {
                    eprintln!("Observation ready; submit the normal message in the selected Agent terminal.");
                    Ok(())
                })?;
                write_evidence(&path()?, &evidence)?;
                json(evidence)
            }
            _ => unreachable!(),
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::fs::OpenOptions;

        fn append(path: &Path, value: Value) {
            let mut f = OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .unwrap();
            writeln!(f, "{}", value).unwrap();
        }

        fn claude(id: &str, cwd: &Path, message: &str) -> Value {
            serde_json::json!({"type":"user","isSidechain":false,"sessionId":id,"cwd":cwd,
                "message":{"role":"user","content":message}})
        }

        fn observer(root: &Path, cwd: &Path, provider: Provider) -> Observer {
            Observer {
                provider,
                cwd: cwd.into(),
                expected: "normal prompt".into(),
                cursors: snapshot(root).unwrap(),
                candidates: BTreeSet::new(),
                incomplete: false,
            }
        }

        #[test]
        fn codex_message_with_native_environment_metadata() {
            let value = serde_json::json!([
                {"type":"input_text","text":"normal prompt"},
                {"type":"input_text","text":"<environment_context>metadata</environment_context>"}
            ]);
            assert_eq!(codex_user_text(&value), Some("normal prompt"));
            let environment_only = serde_json::json!([{"type":"input_text","text":"<environment_context>metadata</environment_context>"}]);
            assert_eq!(codex_user_text(&environment_only), None);
        }

        #[test]
        fn filesystem_observation_sees_append_after_baseline() {
            let t = tempfile::tempdir().unwrap();
            let root = t.path().canonicalize().unwrap();
            let path = root.join("session.jsonl");
            append(&path, claude("before", &root, "normal prompt"));
            let result = observe(
                &root,
                Provider::Claude,
                root.clone(),
                "normal prompt".into(),
                1,
                || {
                    append(&path, claude("after", &root, "normal prompt"));
                    Ok(())
                },
            )
            .unwrap();
            assert_eq!(result.state, "candidate");
            assert_eq!(result.candidates[0].native_id, "after");
        }

        #[test]
        fn changed_path_does_not_read_unrelated_files() {
            let t = tempfile::tempdir().unwrap();
            let root = t.path().canonicalize().unwrap();
            let a = root.join("a.jsonl");
            let b = root.join("b.jsonl");
            let mut o = observer(&root, &root, Provider::Claude);
            append(&a, claude("a", &root, "normal prompt"));
            append(&b, claude("b", &root, "normal prompt"));
            o.scan_paths(&root, BTreeSet::from([a])).unwrap();
            assert_eq!(o.candidates.len(), 1);
            assert_eq!(o.candidates.first().unwrap().native_id, "a");
            o.scan(snapshot(&root).unwrap()).unwrap();
            assert_eq!(o.evidence().state, "ambiguous");
        }

        #[test]
        fn provider_selection_uses_exact_profile_not_display_name() {
            assert_eq!(
                provider_for_profile(Some("agent:codex")),
                Some(Provider::Codex)
            );
            assert_eq!(
                provider_for_profile(Some("agent:claude")),
                Some(Provider::Claude)
            );
            assert_eq!(provider_for_profile(Some("agent:agy")), None);
            assert_eq!(provider_for_profile(Some("custom-codex")), None);
        }

        #[test]
        fn input_packet_is_single_submit_and_rejects_control_bytes() {
            assert_eq!(
                prompt_packet("普通消息", false).unwrap(),
                "普通消息\r".as_bytes()
            );
            assert_eq!(
                prompt_packet("普通消息", true).unwrap(),
                "\x1b[200~普通消息\x1b[201~\r".as_bytes()
            );
            for mode in [false, true] {
                assert!(prompt_packet("one\ntwo", mode).is_err());
                assert!(prompt_packet("escape\x1b", mode).is_err());
            }
        }

        #[test]
        fn old_messages_do_not_match_and_two_new_sessions_are_ambiguous() {
            let t = tempfile::tempdir().unwrap();
            let root = t.path().canonicalize().unwrap();
            let a = root.join("a.jsonl");
            append(&a, claude("old", &root, "normal prompt"));
            let mut o = observer(&root, &root, Provider::Claude);
            o.scan(snapshot(&root).unwrap()).unwrap();
            assert!(o.candidates.is_empty());
            for id in ["new-a", "new-b"] {
                append(
                    &root.join(format!("{id}.jsonl")),
                    claude(id, &root, "normal prompt"),
                );
            }
            o.scan(snapshot(&root).unwrap()).unwrap();
            assert_eq!(o.evidence().state, "ambiguous");
        }

        #[test]
        fn codex_matches_exact_user_record_not_assistant_or_other_workspace() {
            let t = tempfile::tempdir().unwrap();
            let root = t.path().canonicalize().unwrap();
            let other = tempfile::tempdir().unwrap();
            let mut o = observer(&root, &root, Provider::Codex);
            for (id, cwd) in [("thread-a", root.as_path()), ("thread-b", other.path())] {
                let path = root.join(format!("{id}.jsonl"));
                append(
                    &path,
                    serde_json::json!({"type":"session_meta","payload":{"id":id,"cwd":cwd}}),
                );
                append(
                    &path,
                    serde_json::json!({"type":"response_item","payload":{"type":"message","role":"assistant",
                    "content":[{"type":"output_text","text":"normal prompt"}]}}),
                );
                append(
                    &path,
                    serde_json::json!({"type":"event_msg","payload":{"type":"user_message","message":"normal prompt"}}),
                );
            }
            o.scan(snapshot(&root).unwrap()).unwrap();
            let evidence = o.evidence();
            assert_eq!(evidence.state, "candidate");
            assert_eq!(evidence.candidates[0].native_id, "thread-a");
        }

        #[test]
        fn partial_new_record_is_retried_and_tool_result_is_not_user_text() {
            let t = tempfile::tempdir().unwrap();
            let root = t.path().canonicalize().unwrap();
            let p = root.join("a.jsonl");
            fs::write(&p, b"").unwrap();
            let mut o = observer(&root, &root, Provider::Claude);
            let line = claude("session-a", &root, "normal prompt").to_string();
            let mut f = OpenOptions::new().append(true).open(&p).unwrap();
            let mid = line.len() / 2;
            f.write_all(&line.as_bytes()[..mid]).unwrap();
            o.scan(snapshot(&root).unwrap()).unwrap();
            assert!(o.candidates.is_empty());
            f.write_all(&line.as_bytes()[mid..]).unwrap();
            f.write_all(b"\n").unwrap();
            o.scan(snapshot(&root).unwrap()).unwrap();
            assert_eq!(o.candidates.len(), 1);
            let tool = serde_json::json!({"type":"user","isSidechain":false,"sessionId":"tool","cwd":root,
                "message":{"role":"user","content":[{"type":"tool_result","text":"normal prompt"}]}});
            append(&p, tool);
            o.scan(snapshot(&root).unwrap()).unwrap();
            assert_eq!(o.evidence().candidates.len(), 1);
        }
    }
}

#[cfg(unix)]
pub(crate) use local::{create_worker, prompt_packet, task_packet};

#[cfg(unix)]
pub fn run(command: SessionCommand) -> anyhow::Result<()> {
    local::run(command)
}
#[cfg(not(unix))]
pub fn run(_: SessionCommand) -> anyhow::Result<()> {
    anyhow::bail!("native observation requires the persistent Unix runtime")
}
