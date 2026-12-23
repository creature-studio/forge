//! Explicit local task handoff for Skill-driven coordination.
//! Only explicitly wake-enabled tasks may enqueue a neutral reminder.
use clap::{Subcommand, ValueEnum};

#[derive(Debug, clap::Args)]
pub struct StartArgs {
    #[arg(long)]
    profile: String,
    #[arg(long)]
    model: Option<String>,
    /// Optional stable name for the new Worker (must be unique in its group).
    #[arg(long)]
    name: Option<String>,
    /// Maximum seconds to wait for an empty prompt.
    #[arg(long, default_value_t=30, value_parser=clap::value_parser!(u64).range(1..=600))]
    seconds: u64,
}

#[derive(Debug, clap::Args)]
pub struct RunArgs {
    #[command(flatten)]
    start: StartArgs,
    /// Existing team created with agent init-task.
    #[arg(long)]
    team: Option<String>,
    /// Unique request ID. Supply one to prevent duplicate launches on retries.
    #[arg(long)]
    task_id: Option<String>,
    #[arg(long)]
    message: String,
}

#[cfg(unix)]
pub(crate) enum Delivery {
    Queued,
    Changed,
    Unknown,
}

#[derive(Debug, Subcommand)]
pub enum AgentCommand {
    /// Start a Worker and check readiness without sending any task.
    Start(StartArgs),
    /// Recheck the original Worker and submit a previously unsent task.
    Resume {
        id: String,
        #[arg(long, default_value_t=30, value_parser=clap::value_parser!(u64).range(1..=600))]
        seconds: u64,
    },
    /// Create a Worker and submit one tracked task at a verified empty prompt.
    Run(RunArgs),
    /// List Agent sessions as JSON (current workspace when inside an Agent).
    List,
    /// Identify the current persistent Agent session.
    #[command(name = "self")]
    SelfInfo,
    /// Read user and workspace orchestration preferences for this Forge session.
    Preferences,
    /// Create a shared task folder with a Leader-owned CONTEXT.md.
    InitTask {
        name: String,
        #[arg(long)]
        brief: String,
    },
    /// Record a task for an existing Agent in the same workspace.
    Delegate {
        #[arg(long)]
        id: String,
        #[arg(long)]
        worker: String,
        #[arg(long)]
        prompt: String,
    },
    /// Record a tracked draft without sending any input.
    Draft {
        #[arg(long)]
        id: String,
        #[arg(long)]
        worker: String,
        #[arg(long)]
        prompt: String,
    },
    /// List pending tasks addressed to the current Agent.
    Inbox,
    /// List unread Worker reports and interruptions addressed to this controller.
    Results,
    /// Reply to one blocked report. Repeating the same decision is idempotent.
    Reply {
        id: String,
        #[arg(long)]
        sequence: usize,
        #[arg(long)]
        answer: String,
    },
    /// Read the current decision as the assigned Worker.
    Answer { id: String },
    /// Acknowledge one observed report revision; later reports remain unread.
    Ack {
        id: String,
        #[arg(long)]
        sequence: usize,
    },
    /// Record explicit Worker acceptance or start for this attempt.
    Accept {
        id: String,
        #[arg(long)]
        attempt: u64,
        #[arg(long)]
        running: bool,
    },
    /// Record external evidence that a task is waiting for human input or a ready Worker.
    Block {
        id: String,
        #[arg(long, value_enum)]
        reason: BlockReason,
    },
    /// Clear a previously reported blocker after verifying it is resolved; never sends input.
    Unblock { id: String },
    /// Cancel an unsent task, or request cancellation without claiming the PTY stopped.
    Cancel { id: String },
    /// Inspect a tracked task from its workspace, even if its controller has exited.
    Inspect { id: String },
    /// Publish an explicit, immutable task outcome.
    Report {
        id: String,
        #[arg(long, value_enum)]
        status: Outcome,
        #[arg(long)]
        summary: String,
        /// Required for tasks created with tracked send.
        #[arg(long)]
        attempt: Option<u64>,
    },
    /// Inspect a delegated task and its outcome without waiting.
    Result { id: String },
    /// Wait for an explicit outcome, not terminal inactivity.
    Wait {
        id: String,
        #[arg(long, default_value_t = 15, value_parser = clap::value_parser!(u64).range(0..=30))]
        seconds: u64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
#[cfg_attr(
    unix,
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "snake_case")
)]
pub enum Outcome {
    ReadyForReview,
    Failed,
    Blocked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum BlockReason {
    Login,
    WorkspaceTrust,
    Approval,
    UserInput,
    WorkerBusy,
    ExistingDraft,
    KeyboardOwned,
    Disconnected,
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
    use serde::{Deserialize, Serialize};
    use std::{
        ffi::CString,
        fs::{self, File, OpenOptions},
        io::{Read, Write},
        os::{
            fd::{AsRawFd, FromRawFd},
            unix::{
                ffi::OsStrExt,
                fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
            },
        },
        path::{Path, PathBuf},
        time::{Duration, Instant, SystemTime, UNIX_EPOCH},
    };

    const MAX_TEXT: usize = 16 * 1024;
    const MAX_RECORD: u64 = 128 * 1024;
    const MAX_EVENTS: usize = 256;
    // Keep room for a late receipt, lost submitter/worker, cancellation and
    // a final report even when the ordinary event budget is exhausted.
    const RECOVERY_EVENTS: usize = 8;
    // Each event carries at most one text, plus the current report at top
    // level. JSON can escape a single control byte as six ASCII bytes.
    const MAX_LEDGER: u64 = ((MAX_EVENTS + RECOVERY_EVENTS + 1) * (6 * MAX_TEXT + 1024)) as u64;

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    struct Task {
        id: String,
        controller: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        controller_name: Option<String>,
        worker: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        worker_name: Option<String>,
        workspace: PathBuf,
        prompt: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        tracked: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        file_report: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        wake: bool,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        context_files: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        team: Option<String>,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    struct Report {
        status: Outcome,
        summary: String,
    }

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct FileReport {
        task_id: String,
        attempt: u64,
        seq: u64,
        status: Outcome,
        summary: String,
    }

    #[derive(Serialize)]
    struct UnreadReport {
        task_id: String,
        worker: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        worker_name: Option<String>,
        attempt: u64,
        sequence: usize,
        // A runtime event is never a fabricated Worker report.
        report: Option<Report>,
        #[serde(skip_serializing_if = "Option::is_none")]
        phase: Option<Phase>,
        #[serde(skip_serializing_if = "Option::is_none")]
        reason: Option<&'static str>,
        #[serde(skip_serializing_if = "Option::is_none")]
        findings: Option<String>,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    enum Phase {
        Draft,
        WaitingReady,
        Submitting,
        Queued,
        Accepted,
        Running,
        NotSent,
        DeliveryUnknown,
        ReadyForReview,
        Failed,
        Cancelled,
        Interrupted,
    }

    impl Phase {
        fn in_flight(self) -> bool {
            matches!(
                self,
                Self::Submitting
                    | Self::Queued
                    | Self::Accepted
                    | Self::Running
                    | Self::DeliveryUnknown
            )
        }
        fn terminal(self) -> bool {
            matches!(
                self,
                Self::ReadyForReview | Self::Failed | Self::Cancelled | Self::Interrupted
            )
        }
    }

    #[derive(Debug, Clone, Serialize, Deserialize)]
    struct Event {
        at_ms: u64,
        #[serde(default)]
        sequence: usize,
        attempt: u64,
        from: Phase,
        to: Phase,
        source: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        report: Option<Report>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        decision: Option<String>,
    }

    impl Event {
        fn worker_lost(&self) -> bool {
            matches!(
                self.source.as_str(),
                "worker_lost" | "worker_lost_result_unverified"
            )
        }

        fn for_controller(&self) -> bool {
            self.report.is_some() || self.worker_lost()
        }
    }

    #[derive(Debug, Clone, Serialize, Deserialize)]
    struct Ledger {
        phase: Phase,
        attempt: u64,
        // A report after an interrupted process is kept as evidence, not used
        // to run another attempt implicitly.
        report: Option<Report>,
        blocked_reason: Option<String>,
        cancel_requested: bool,
        events: Vec<Event>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        file_report_dir: Option<String>,
        #[serde(default)]
        file_report_seq: u64,
        #[serde(default)]
        controller_seen: usize,
        #[serde(default)]
        wake_claim: usize,
    }

    impl Ledger {
        fn new(phase: Phase) -> Self {
            Self {
                phase,
                attempt: 0,
                report: None,
                blocked_reason: None,
                cancel_requested: false,
                events: Vec::new(),
                file_report_dir: None,
                file_report_seq: 0,
                controller_seen: 0,
                wake_claim: 0,
            }
        }

        fn advance(&mut self, phase: Phase, source: &str) -> Result<()> {
            let recovery = phase.terminal()
                || matches!(
                    source,
                    "cancel_requested_pty_unconfirmed"
                        | "submitter_lost_without_receipt"
                        | "worker_lost"
                        | "pty_queue_receipt"
                        | "prompt_changed"
                        | "no_trustworthy_queue_receipt"
                        | "late_pty_queue_receipt"
                        | "late_receipt_unknown"
                );
            let limit = if recovery {
                MAX_EVENTS + RECOVERY_EVENTS
            } else {
                MAX_EVENTS
            };
            ensure!(
                self.events.len() < limit,
                "task event limit reached; inspect the task"
            );
            let at_ms = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis()
                .min(u64::MAX as u128) as u64;
            self.events.push(Event {
                at_ms,
                sequence: self.events.len() + 1,
                attempt: self.attempt,
                from: self.phase,
                to: phase,
                source: source.into(),
                report: None,
                reason: self.blocked_reason.clone(),
                decision: None,
            });
            self.phase = phase;
            Ok(())
        }
    }

    #[derive(Serialize)]
    struct InboxTask {
        #[serde(flatten)]
        task: Task,
        #[serde(skip_serializing_if = "Option::is_none")]
        attempt_id: Option<u64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        decision: Option<String>,
    }

    #[derive(Serialize)]
    struct TaskView {
        task: Task,
        report: Option<Report>,
        #[serde(skip_serializing_if = "Option::is_none")]
        state: Option<Ledger>,
    }

    struct Store {
        directory: PathBuf,
    }

    fn validate_id(id: &str) -> Result<()> {
        ensure!(
            !id.is_empty()
                && id.len() <= 64
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'),
            "task ID must contain 1–64 ASCII letters, digits, hyphens or underscores"
        );
        Ok(())
    }

    fn validate_text(text: &str) -> Result<()> {
        ensure!(
            !text.trim().is_empty() && text.len() <= MAX_TEXT,
            "task text must be nonempty and at most 16 KiB"
        );
        Ok(())
    }

    fn write_once<T: Serialize>(path: &Path, value: &T) -> Result<()> {
        let bytes = serde_json::to_vec(value)?;
        ensure!(bytes.len() as u64 <= MAX_RECORD, "record too large");
        let mut temporary =
            tempfile::NamedTempFile::new_in(path.parent().context("missing record parent")?)?;
        temporary.write_all(&bytes)?;
        temporary.as_file().sync_all()?;
        temporary
            .persist_noclobber(path)
            .map_err(|error| error.error)
            .with_context(|| {
                format!(
                    "record already exists or could not be published: {}",
                    path.display()
                )
            })?;
        Ok(())
    }

    fn read_record<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Option<T>> {
        read_bounded(path, MAX_RECORD)
    }

    fn read_bounded<T: serde::de::DeserializeOwned>(path: &Path, limit: u64) -> Result<Option<T>> {
        let file = match File::open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        ensure!(file.metadata()?.is_file(), "not a regular task record");
        let mut bytes = Vec::new();
        file.take(limit + 1).read_to_end(&mut bytes)?;
        ensure!(bytes.len() as u64 <= limit, "record too large");
        Ok(Some(serde_json::from_slice(&bytes)?))
    }

    fn replace_ledger(path: &Path, value: &Ledger) -> Result<()> {
        let data = serde_json::to_vec(value)?;
        ensure!(data.len() as u64 <= MAX_LEDGER, "ledger too large");
        let parent = path.parent().context("missing record parent")?;
        let mut file = tempfile::NamedTempFile::new_in(parent)?;
        file.write_all(&data)?;
        file.as_file().sync_all()?;
        file.persist(path).map_err(|e| e.error)?;
        File::open(parent)?.sync_all()?;
        Ok(())
    }

    mod polling;
    mod team;

    // Walk an anchored descriptor chain and never follow a symlink component.
    // The path is ours, not a document path or shell command supplied by a Worker.
    fn open_at(dir: &File, name: &std::ffi::OsStr, flags: i32) -> std::io::Result<File> {
        let c_name = CString::new(name.as_bytes())?;
        let fd = unsafe {
            libc::openat(
                dir.as_raw_fd(),
                c_name.as_ptr(),
                flags | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK,
            )
        };
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(unsafe { File::from_raw_fd(fd) })
    }

    fn preference_text(root: &Path, project: bool) -> Result<Option<String>> {
        let open = || -> std::io::Result<File> {
            let mut dir = File::open(root)?;
            if project {
                dir = open_at(&dir, ".forge".as_ref(), libc::O_DIRECTORY | libc::O_RDONLY)?;
            }
            open_at(&dir, "ORCHESTRATION.md".as_ref(), libc::O_RDONLY)
        };
        let file = match open() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            other => other?,
        };
        ensure!(
            file.metadata()?.is_file(),
            "expected a regular Markdown file"
        );
        let mut text = String::new();
        file.take(MAX_TEXT as u64 + 1).read_to_string(&mut text)?;
        ensure!(
            text.len() <= MAX_TEXT,
            "preferences exceed {MAX_TEXT} bytes"
        );
        Ok(Some(text))
    }

    fn folder_at(dir: &File, name: &str, create: bool) -> Result<File> {
        let name = std::ffi::OsStr::new(name);
        if create {
            let c_name = CString::new(name.as_bytes())?;
            if unsafe { libc::mkdirat(dir.as_raw_fd(), c_name.as_ptr(), 0o700) } < 0 {
                let err = std::io::Error::last_os_error();
                if err.kind() != std::io::ErrorKind::AlreadyExists {
                    return Err(err.into());
                }
            }
        }
        Ok(open_at(dir, name, libc::O_RDONLY | libc::O_DIRECTORY)?)
    }

    fn anchored_workspace(workspace: &Path) -> Result<File> {
        let mut dir = File::open("/")?;
        ensure!(workspace.is_absolute(), "invalid workspace root");
        for part in workspace.components() {
            match part {
                std::path::Component::RootDir => (),
                std::path::Component::Normal(name) => {
                    dir = open_at(&dir, name, libc::O_RDONLY | libc::O_DIRECTORY)?;
                }
                _ => bail!("invalid workspace directory component"),
            }
        }
        Ok(dir)
    }

    fn anchored_outbox(task: &Task, create: bool) -> Result<File> {
        let mut dir = anchored_workspace(&task.workspace)?;
        for name in task.outbox().split('/') {
            dir = folder_at(&dir, name, create && task.team.is_none())?;
            if create && name == ".forge" {
                team::ignore_generated(&dir)?;
            }
        }
        Ok(dir)
    }

    const MAX_SHARED_DOCUMENT: u64 = 64 * 1024;
    const MAX_SHARED_FILES: usize = 6;

    fn read_shared_text(file: File) -> Result<Vec<u8>> {
        ensure!(
            file.metadata()?.is_file(),
            "shared document must be a regular file"
        );
        let mut bytes = Vec::new();
        file.take(MAX_SHARED_DOCUMENT + 1).read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() as u64 <= MAX_SHARED_DOCUMENT,
            "shared document is over 64 KiB"
        );
        let text = std::str::from_utf8(&bytes).context("shared document must be UTF-8")?;
        ensure!(
            !text.trim().is_empty() && !text.contains('\0'),
            "shared document is empty or binary"
        );
        Ok(bytes)
    }

    fn read_context(workspace: &Path, relative: &str) -> Result<Vec<u8>> {
        ensure!(
            relative.len() <= 512 && !relative.chars().any(char::is_control),
            "invalid shared context path"
        );
        let mut dir = anchored_workspace(workspace)?;
        let mut parts = Path::new(relative).components().peekable();
        while let Some(part) = parts.next() {
            let std::path::Component::Normal(name) = part else {
                bail!("shared context path must stay inside the workspace");
            };
            if parts.peek().is_none() {
                return read_shared_text(open_at(&dir, name, libc::O_RDONLY)?);
            }
            dir = open_at(&dir, name, libc::O_RDONLY | libc::O_DIRECTORY)?;
        }
        bail!("missing context file");
    }

    fn freeze_context(task: &Task, outbox: &Path) -> Result<()> {
        if task.context_files.is_empty() {
            return Ok(());
        }
        ensure!(
            task.context_files.len() <= MAX_SHARED_FILES,
            "at most six context files"
        );
        let mut entries = Vec::with_capacity(task.context_files.len());
        for (index, source) in task.context_files.iter().enumerate() {
            let bytes = read_context(&task.workspace, source)
                .with_context(|| format!("could not snapshot {source}"))?;
            let name = format!("context-{:02}.txt", index + 1);
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(outbox.join(&name))?;
            file.write_all(&bytes)?;
            file.sync_all()?;
            entries.push(serde_json::json!({"source": source, "snapshot": name}));
        }
        write_once(&outbox.join("context.json"), &entries)
    }

    fn findings_path(task: &Task, name: &str) -> String {
        format!("{}/{name}/findings.md", task.outbox())
    }

    fn has_findings(task: &Task, name: &str) -> Result<()> {
        let parent = anchored_outbox(task, false)?;
        let dir = folder_at(&parent, name, false)?;
        let file = open_at(&dir, std::ffi::OsStr::new("findings.md"), libc::O_RDONLY)?;
        let meta = file.metadata()?;
        ensure!(
            meta.nlink() == 1 && meta.uid() == dir.metadata()?.uid(),
            "findings must be a regular user-owned document"
        );
        read_shared_text(file)?;
        Ok(())
    }

    fn allocate_file_report(task: &Task) -> Result<String> {
        let _dir = anchored_outbox(task, true)?;
        let base = task.workspace.join(task.outbox());
        let dir = tempfile::Builder::new()
            .prefix("report-")
            .rand_bytes(16)
            .tempdir_in(base)?;
        let name = dir
            .path()
            .file_name()
            .and_then(|n| n.to_str())
            .context("invalid allocated report directory")?
            .to_owned();
        freeze_context(task, dir.path())?;
        let _ = dir.keep();
        Ok(name)
    }

    fn read_file_report(task: &Task, name: &str) -> Result<FileReport> {
        validate_id(name)?;
        ensure!(name.starts_with("report-"), "invalid report directory");
        let parent = anchored_outbox(task, false)?;
        let dir = folder_at(&parent, name, false)?;
        let file = open_at(&dir, std::ffi::OsStr::new("report.json"), libc::O_RDONLY)?;
        let meta = file.metadata()?;
        ensure!(
            meta.is_file() && meta.nlink() == 1 && meta.uid() == dir.metadata()?.uid(),
            "report must be a regular, user-owned file"
        );
        let mut bytes = Vec::new();
        file.take(MAX_RECORD + 1).read_to_end(&mut bytes)?;
        ensure!(bytes.len() as u64 <= MAX_RECORD, "report too large");
        Ok(serde_json::from_slice(&bytes)?)
    }

    impl Store {
        // The parent is the existing validated runtime directory. Like its
        // socket, this is a same-OS-user trust boundary, not Agent isolation.
        fn new(runtime: &Path) -> Result<Self> {
            let directory = runtime.join("agent-mailbox");
            match fs::DirBuilder::new().mode(0o700).create(&directory) {
                Ok(()) => (),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => (),
                Err(error) => return Err(error.into()),
            }
            let meta = fs::symlink_metadata(&directory)?;
            ensure!(
                meta.is_dir()
                    && meta.mode() & 0o077 == 0
                    && meta.uid() == fs::metadata(runtime)?.uid(),
                "mailbox must be private and user-owned"
            );
            Ok(Self { directory })
        }

        fn task_path(&self, id: &str) -> Result<PathBuf> {
            validate_id(id)?;
            Ok(self.directory.join(format!("{id}.task.json")))
        }

        fn report_path(&self, id: &str) -> Result<PathBuf> {
            validate_id(id)?;
            Ok(self.directory.join(format!("{id}.report.json")))
        }

        fn lock_file(&self, name: &str) -> Result<File> {
            let path = self.directory.join(name);
            if let Ok(meta) = fs::symlink_metadata(&path) {
                ensure!(
                    meta.is_file() && meta.uid() == fs::metadata(&self.directory)?.uid(),
                    "invalid mailbox lock file"
                );
            }
            Ok(OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .mode(0o600)
                .open(path)?)
        }

        fn journal(&self) -> Result<File> {
            let lock = self.lock_file("journal.lock")?;
            lock.lock()?;
            Ok(lock)
        }

        fn attempt_lock(&self, id: &str) -> Result<File> {
            validate_id(id)?;
            self.lock_file(&format!("{id}.attempt.lock"))
        }

        fn state_path(&self, id: &str) -> Result<PathBuf> {
            validate_id(id)?;
            Ok(self.directory.join(format!("{id}.state.json")))
        }

        fn state(&self, task: &Task) -> Result<Ledger> {
            ensure!(task.tracked, "legacy mailbox task has no tracked attempt");
            Ok(read_bounded(&self.state_path(&task.id)?, MAX_LEDGER)?
                .unwrap_or_else(|| Ledger::new(Phase::WaitingReady)))
        }

        fn save(&self, task: &Task, state: &Ledger) -> Result<()> {
            let path = self.state_path(&task.id)?;
            let marker = self.poll_marker(task, state)?;
            replace_ledger(&path, state)?;
            if let Some(obsolete) = marker {
                // A stale marker only costs a read. Never report a committed
                // transition as failed because index cleanup failed.
                let _ = fs::remove_file(obsolete);
            }
            Ok(())
        }

        fn get_or_register(&self, task: &Task, initial: Phase) -> Result<Ledger> {
            if let Some(record) = read_record::<Task>(&self.task_path(&task.id)?)? {
                ensure!(
                    record.controller == task.controller && record.workspace == task.workspace,
                    "task belongs to another controller or workspace"
                );
                ensure!(
                    &record == task,
                    "task ID already exists with different content or transport"
                );
                return self.state(task);
            }
            self.submit(task)?;
            let state = Ledger::new(initial);
            self.save(task, &state)?;
            Ok(state)
        }

        fn reconcile(&self, task: &Task, state: &mut Ledger, worker_alive: bool) -> Result<()> {
            if state.phase == Phase::Submitting {
                let lock = self.attempt_lock(&task.id)?;
                if lock.try_lock().is_ok() {
                    state.advance(Phase::DeliveryUnknown, "submitter_lost_without_receipt")?;
                    self.save(task, state)?;
                } else {
                    return Ok(());
                }
            }
            if !worker_alive && state.phase.in_flight() {
                if state.phase == Phase::DeliveryUnknown {
                    // Preserve the fact that original delivery is unknown even if the
                    // Worker is gone; a new Worker is not the same attempt.
                    if state.blocked_reason.as_deref() != Some("worker_lost") {
                        state.blocked_reason = Some("worker_lost".into());
                        state.advance(state.phase, "worker_lost")?;
                        self.save(task, state)?;
                    }
                } else {
                    // Preserve earlier questions in the event stream, but
                    // don't present them as actionable after the Worker exits.
                    state.report = None;
                    state.blocked_reason = Some("worker_lost".into());
                    state.advance(Phase::Interrupted, "worker_lost_result_unverified")?;
                    self.save(task, state)?;
                }
            }
            Ok(())
        }

        fn worker_busy(&self, task: &Task) -> Result<bool> {
            for entry in fs::read_dir(&self.directory)? {
                let name = entry?.file_name();
                let Some(id) = name.to_str().and_then(|n| n.strip_suffix(".state.json")) else {
                    continue;
                };
                if id == task.id {
                    continue;
                }
                let other = self.task(id)?;
                if other.tracked
                    && other.worker == task.worker
                    && other.workspace == task.workspace
                    && self.state(&other)?.phase.in_flight()
                {
                    return Ok(true);
                }
            }
            Ok(false)
        }

        fn submit(&self, task: &Task) -> Result<()> {
            validate_text(&task.prompt)?;
            write_once(&self.task_path(&task.id)?, task)
        }

        fn task(&self, id: &str) -> Result<Task> {
            let task: Task = read_record(&self.task_path(id)?)?.context("unknown task")?;
            ensure!(task.id == id, "task identity mismatch");
            if let Some(team) = &task.team {
                validate_id(team)?;
            }
            Ok(task)
        }

        fn controlled(&self, id: &str, controller: &SessionInfo) -> Result<Task> {
            let task = self.task(id)?;
            ensure!(
                task.controller == controller.id && task.workspace == workspace(controller)?,
                "task belongs to another controller or workspace"
            );
            Ok(task)
        }

        fn try_file_report(&self, task: &Task, state: &mut Ledger) -> Result<()> {
            let Some(name) = state.file_report_dir.as_deref() else {
                return Ok(());
            };
            if !task.file_report || !state.phase.in_flight() {
                return Ok(());
            }
            // Missing, partial, malformed and untrusted reports never change state.
            let Ok(file) = read_file_report(task, name) else {
                return Ok(());
            };
            if file.task_id != task.id
                || file.attempt != state.attempt
                || file.seq <= state.file_report_seq
                || validate_text(&file.summary).is_err()
            {
                return Ok(());
            }
            if !task.context_files.is_empty()
                && file.status == Outcome::ReadyForReview
                && has_findings(task, name).is_err()
            {
                return Ok(());
            }
            let report = Report {
                status: file.status,
                summary: file.summary,
            };
            Self::advance_report(state, &report, true)?;
            state.file_report_seq = file.seq;
            self.save(task, state)
        }

        // Freeze IDs before observing the host. A Worker created after a
        // snapshot cannot be misclassified as missing from that snapshot.
        fn pending_ids(&self) -> Result<Vec<String>> {
            let mut ids = Vec::new();
            for entry in self.poll_entries()? {
                if let Some(id) = entry?
                    .file_name()
                    .to_str()
                    .and_then(|n| n.strip_suffix(".state.json"))
                {
                    ids.push(id.to_owned());
                }
            }
            Ok(ids)
        }

        /// Shared by the daemon and batch CLI. Never infer loss from a failed
        /// registry read. A committed, valid final report wins over exit.
        fn refresh_pending(
            &self,
            task: &Task,
            state: &mut Ledger,
            sessions: Option<&[SessionInfo]>,
        ) -> Result<()> {
            let lost =
                sessions.is_some_and(|known| !known.iter().any(|s| s.id == task.worker && live(s)));
            if !state.phase.in_flight() || (!task.file_report && !lost) {
                return Ok(());
            }
            let _guard = self.journal()?;
            *state = self.state(task)?;
            self.try_file_report(task, state)?;
            if lost {
                self.reconcile(task, state, false)?;
            }
            Ok(())
        }

        fn unread(state: &Ledger) -> Option<&Event> {
            state
                .events
                .iter()
                .rev()
                .find(|e| e.for_controller() && e.sequence > state.controller_seen)
        }

        fn notices(&self, root: &Path) -> Result<Vec<forge_app::ReportNotice>> {
            let mut notices = Vec::new();
            for entry in self.poll_entries()? {
                let name = entry?.file_name();
                let Some(id) = name.to_str().and_then(|n| n.strip_suffix(".state.json")) else {
                    continue;
                };
                let Ok(task) = self.task(id) else { continue };
                if task.workspace != root || !task.tracked {
                    continue;
                }
                let Ok(state) = self.state(&task) else {
                    continue;
                };
                if state.cancel_requested {
                    continue;
                }
                let Some(event) = Self::unread(&state) else {
                    continue;
                };
                notices.push(forge_app::ReportNotice {
                    task: task.id,
                    controller: task.controller,
                    worker: task.worker,
                    worker_name: task.worker_name,
                    label: match event.report.as_ref().map(|r| r.status) {
                        Some(Outcome::ReadyForReview) => "Review",
                        Some(Outcome::Failed) => "Failed",
                        Some(Outcome::Blocked) => "Question",
                        None if event.to == Phase::DeliveryUnknown => "Uncertain",
                        None => "Interrupted",
                    },
                });
            }
            notices.sort_by(|a, b| a.task.cmp(&b.task));
            Ok(notices)
        }

        #[cfg(test)]
        fn collect_pending(&self, controller: Option<&SessionInfo>) -> Result<Vec<UnreadReport>> {
            self.collect_observed(controller, self.pending_ids()?, None)
        }

        fn collect_observed(
            &self,
            controller: Option<&SessionInfo>,
            ids: Vec<String>,
            sessions: Option<&[SessionInfo]>,
        ) -> Result<Vec<UnreadReport>> {
            let root = controller.map(workspace).transpose()?;
            let mut reports = Vec::new();
            for id in ids {
                let Ok(task) = self.task(&id) else { continue };
                if !task.tracked
                    || controller.is_some_and(|s| {
                        task.controller != s.id || root.as_ref() != Some(&task.workspace)
                    })
                {
                    continue;
                }
                // A background tick does not open workspaces for CLI-only tasks.
                if controller.is_none() && !task.file_report {
                    continue;
                }
                let Ok(mut state) = self.state(&task) else {
                    continue;
                };
                self.refresh_pending(&task, &mut state, sessions)?;
                if controller.is_some() && !state.cancel_requested {
                    if let Some(event) = Self::unread(&state) {
                        reports.push(UnreadReport {
                            task_id: task.id.clone(),
                            worker: task.worker.clone(),
                            worker_name: session_name(
                                sessions,
                                &task.worker,
                                task.worker_name.as_deref(),
                            ),
                            attempt: event.attempt,
                            sequence: event.sequence,
                            report: event.report.clone(),
                            phase: event.worker_lost().then_some(event.to),
                            reason: event.worker_lost().then_some("worker_lost"),
                            findings: if event.source == "file_worker_ready_for_review"
                                && !task.context_files.is_empty()
                            {
                                state
                                    .file_report_dir
                                    .as_deref()
                                    .map(|name| findings_path(&task, name))
                            } else {
                                None
                            },
                        });
                    }
                }
            }
            reports.sort_by(|a, b| a.task_id.cmp(&b.task_id));
            Ok(reports)
        }

        fn ack_result(&self, id: &str, controller: &SessionInfo, sequence: usize) -> Result<()> {
            let _guard = self.journal()?;
            let task = self.controlled(id, controller)?;
            let mut state = self.state(&task)?;
            ensure!(
                state
                    .events
                    .iter()
                    .any(|e| e.sequence == sequence && e.for_controller()),
                "no report at that sequence"
            );
            if sequence > state.controller_seen {
                state.controller_seen = sequence;
                self.save(&task, &state)?;
            }
            Ok(())
        }

        fn task_view(&self, mut task: Task, sessions: &[SessionInfo]) -> Result<TaskView> {
            let _guard = self.journal()?;
            task.controller_name = session_name(
                Some(sessions),
                &task.controller,
                task.controller_name.as_deref(),
            );
            task.worker_name = session_name(
                Some(sessions),
                &task.worker,
                task.worker_name.as_deref(),
            );
            if !task.tracked {
                let report = read_record(&self.report_path(&task.id)?)?;
                return Ok(TaskView {
                    task,
                    report,
                    state: None,
                });
            }
            let mut state = self.state(&task)?;
            self.try_file_report(&task, &mut state)?;
            self.reconcile(
                &task,
                &mut state,
                sessions.iter().any(|s| s.id == task.worker && live(s)),
            )?;
            Ok(TaskView {
                task,
                report: state.report.clone(),
                state: Some(state),
            })
        }

        fn view(
            &self,
            id: &str,
            controller: &SessionInfo,
            sessions: &[SessionInfo],
        ) -> Result<TaskView> {
            self.task_view(self.controlled(id, controller)?, sessions)
        }

        fn inbox(&self, worker: &SessionInfo, sessions: &[SessionInfo]) -> Result<Vec<InboxTask>> {
            let root = workspace(worker)?;
            let mut tasks = Vec::new();
            for entry in fs::read_dir(&self.directory)? {
                let entry = entry?;
                let name = entry.file_name();
                let Some(id) = name.to_str().and_then(|n| n.strip_suffix(".task.json")) else {
                    continue;
                };
                let mut task = self.task(id)?;
                if task.worker != worker.id || task.workspace != root {
                    continue;
                }
                task.controller_name = session_name(
                    Some(sessions),
                    &task.controller,
                    task.controller_name.as_deref(),
                );
                task.worker_name = session_name(
                    Some(sessions),
                    &task.worker,
                    task.worker_name.as_deref(),
                );
                let mut decision = None;
                let attempt_id = if task.tracked {
                    let state = self.state(&task)?;
                    // Drafts and unbound attempts are private until an actual dispatch.
                    if !state.phase.in_flight() {
                        continue;
                    }
                    if !state.cancel_requested {
                        decision = wake::latest(&state).and_then(|event| event.decision.clone());
                    }
                    Some(state.attempt)
                } else {
                    if read_record::<Report>(&self.report_path(id)?)?.is_some() {
                        continue;
                    }
                    None
                };
                tasks.push(InboxTask {
                    task,
                    attempt_id,
                    decision,
                });
            }
            tasks.sort_by(|a, b| a.task.id.cmp(&b.task.id));
            Ok(tasks)
        }

        fn assigned(&self, id: &str, worker: &SessionInfo) -> Result<Task> {
            let task = self.task(id)?;
            ensure!(
                task.worker == worker.id && task.workspace == workspace(worker)?,
                "task belongs to another worker or workspace"
            );
            Ok(task)
        }

        fn accept(
            &self,
            id: &str,
            worker: &SessionInfo,
            attempt: u64,
            running: bool,
        ) -> Result<Ledger> {
            let _guard = self.journal()?;
            let task = self.assigned(id, worker)?;
            let mut state = self.state(&task)?;
            ensure!(
                state.attempt == attempt && state.phase.in_flight(),
                "no matching live attempt"
            );
            let phase = if running || state.phase == Phase::Running {
                Phase::Running
            } else {
                Phase::Accepted
            };
            let clear_worker_blocker =
                state.blocked_reason.as_deref() == Some("worker_reported_blocked");
            if state.phase != phase || clear_worker_blocker {
                if clear_worker_blocker {
                    state.blocked_reason = None;
                }
                state.advance(phase, "worker_accept")?;
                self.save(&task, &state)?;
            }
            Ok(state)
        }

        fn set_blocker(
            &self,
            id: &str,
            controller: &SessionInfo,
            updates: Option<BlockReason>,
        ) -> Result<Ledger> {
            let _guard = self.journal()?;
            let task = self.controlled(id, controller)?;
            let mut state = self.state(&task)?;
            ensure!(
                !state.phase.terminal(),
                "task already has a terminal outcome"
            );
            let reason = updates.map(|reason| {
                format!(
                    "external:{}",
                    reason.to_possible_value().unwrap().get_name()
                )
            });
            if reason == state.blocked_reason {
                return Ok(state);
            }
            state.blocked_reason = reason;
            let phase = if updates.is_some() && state.phase == Phase::Draft {
                Phase::WaitingReady
            } else {
                state.phase
            };
            state.advance(
                phase,
                if updates.is_some() {
                    "external_blocker"
                } else {
                    "blocker_verified_clear"
                },
            )?;
            self.save(&task, &state)?;
            Ok(state)
        }

        fn cancel(&self, id: &str, controller: &SessionInfo) -> Result<Ledger> {
            let _guard = self.journal()?;
            let task = self.controlled(id, controller)?;
            let mut state = self.state(&task)?;
            if state.phase.terminal() || state.cancel_requested {
                return Ok(state);
            }
            if state.phase.in_flight() {
                state.cancel_requested = true;
                state.advance(state.phase, "cancel_requested_pty_unconfirmed")?;
            } else {
                state.advance(Phase::Cancelled, "cancelled_before_send")?;
            }
            self.save(&task, &state)?;
            Ok(state)
        }

        fn report(
            &self,
            id: &str,
            worker: &SessionInfo,
            report: &Report,
            attempt: Option<u64>,
        ) -> Result<()> {
            validate_text(&report.summary)?;
            let _guard = self.journal()?;
            let task = self.assigned(id, worker)?;
            if !task.tracked {
                ensure!(attempt.is_none(), "legacy mailbox task has no attempt ID");
                return write_once(&self.report_path(id)?, report);
            }
            ensure!(
                task.context_files.is_empty(),
                "this task uses the assigned workspace file for reporting"
            );
            let mut state = self.state(&task)?;
            ensure!(
                attempt == Some(state.attempt) && state.attempt > 0,
                "report must name the current attempt"
            );
            if Self::advance_report(&mut state, report, false)? {
                self.save(&task, &state)?;
            }
            Ok(())
        }

        fn advance_report(state: &mut Ledger, report: &Report, from_file: bool) -> Result<bool> {
            if state.report.as_ref() == Some(report)
                && (report.status != Outcome::Blocked
                    || state.blocked_reason.as_deref() == Some("worker_reported_blocked"))
            {
                return Ok(false);
            }
            ensure!(
                state.phase.in_flight(),
                "attempt is not available for a new report"
            );
            let resulting_phase = match report.status {
                Outcome::ReadyForReview => Phase::ReadyForReview,
                Outcome::Failed => Phase::Failed,
                // The assigned Worker naming the attempt is stronger evidence
                // than a lost queue receipt, even when reporting a blocker.
                Outcome::Blocked if state.phase != Phase::Running => Phase::Accepted,
                Outcome::Blocked => Phase::Running,
            };
            state.advance(
                resulting_phase,
                match report.status {
                    Outcome::ReadyForReview if from_file => "file_worker_ready_for_review",
                    Outcome::Failed if from_file => "file_worker_failed",
                    Outcome::Blocked if from_file => "file_worker_blocked",
                    Outcome::ReadyForReview => "worker_ready_for_review",
                    Outcome::Failed => "worker_failed",
                    Outcome::Blocked => "worker_blocked",
                },
            )?;
            state.blocked_reason = if report.status == Outcome::Blocked {
                Some("worker_reported_blocked".into())
            } else {
                None
            };
            state.events.last_mut().expect("report event").report = Some(report.clone());
            state.report = Some(report.clone());
            Ok(true)
        }
    }

    fn workspace(session: &SessionInfo) -> Result<PathBuf> {
        session
            .workspace
            .as_ref()
            .unwrap_or(&session.cwd)
            .canonicalize()
            .context("workspace unavailable")
    }

    fn live(session: &SessionInfo) -> bool {
        session.is_agent && session.pid.is_some() && session.exit_code.is_none()
    }

    fn identity<'a>(sessions: &'a [SessionInfo], id: &str) -> Result<&'a SessionInfo> {
        sessions
            .iter()
            .find(|s| s.id == id && live(s))
            .context("not a live persistent Agent session")
    }

    fn current(sessions: &[SessionInfo]) -> Result<&SessionInfo> {
        forge_app::session_ops::caller(sessions, None)
            .context("run inside a live persistent Forge Agent")
    }

    fn session_name(
        sessions: Option<&[SessionInfo]>,
        id: &str,
        fallback: Option<&str>,
    ) -> Option<String> {
        sessions
            .and_then(|list| list.iter().find(|s| s.id == id))
            .and_then(|s| s.display_name().map(str::to_owned))
            .or_else(|| {
                fallback
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
            })
    }

    fn make_task(
        me: &SessionInfo,
        worker: &SessionInfo,
        id: String,
        prompt: String,
    ) -> Result<Task> {
        let root = workspace(me)?;
        ensure!(
            worker.id != me.id && live(worker) && workspace(worker)? == root,
            "worker must be another live Agent in the same workspace"
        );
        Ok(Task {
            id,
            controller: me.id.clone(),
            controller_name: me.display_name().map(str::to_owned),
            worker: worker.id.clone(),
            worker_name: worker.display_name().map(str::to_owned),
            workspace: root,
            prompt,
            tracked: false,
            file_report: false,
            wake: false,
            context_files: Vec::new(),
            team: None,
        })
    }

    pub(crate) fn tracked_send(
        runtime: &Path,
        sessions: &[SessionInfo],
        worker: &SessionInfo,
        id: &str,
        prompt: &str,
        confirm_ready: bool,
        wake: bool,
        file_report: bool,
        context_files: Vec<String>,
        team: Option<String>,
        prepare: impl FnOnce(u64, Option<&str>) -> Result<Vec<u8>>,
        send: impl FnOnce(&[u8]) -> Delivery,
    ) -> Result<serde_json::Value> {
        let me = current(sessions)?;
        let mut task = make_task(me, worker, id.to_owned(), prompt.to_owned())?;
        task.tracked = true;
        task.file_report = file_report;
        task.wake = wake;
        task.context_files = context_files;
        if let Some(name) = team {
            task.use_team(name)?;
        }
        let store = Store::new(runtime)?;
        submit_tracked(&store, &task, confirm_ready, prepare, send)
    }

    fn tracked_receipt(task: &Task, state: &Ledger, replayed: bool) -> serde_json::Value {
        let id = &task.id;
        serde_json::json!({
            "task_id": id, "worker": task.worker, "worker_name": task.worker_name,
            "wake": task.wake, "attempt_id": state.attempt, "task": "published",
            "input": match state.phase {
                Phase::Queued => "queued",
                Phase::Submitting | Phase::DeliveryUnknown => "unknown",
                Phase::Accepted | Phase::Running | Phase::ReadyForReview | Phase::Failed => "accepted",
                Phase::Interrupted => "unconfirmed",
                _ => "not_sent",
            },
            "phase": state.phase, "report": state.report, "blocked_reason": state.blocked_reason,
            "cancel_requested": state.cancel_requested, "replayed": replayed,
            "report_file": state.file_report_dir.as_deref()
                .map(|name| format!("{}/{name}/report.json",task.outbox())),
            "findings_file": if task.context_files.is_empty() { None }
                else { state.file_report_dir.as_deref().map(|name| findings_path(task,name)) },
        })
    }

    fn submit_tracked(
        store: &Store,
        task: &Task,
        confirm_ready: bool,
        prepare: impl FnOnce(u64, Option<&str>) -> Result<Vec<u8>>,
        send: impl FnOnce(&[u8]) -> Delivery,
    ) -> Result<serde_json::Value> {
        let id = &task.id;
        let receipt = |state: &Ledger, replayed| tracked_receipt(task, state, replayed);
        let (attempt_guard, packet, attempt) = {
            let _journal = store.journal()?;
            let initial = if confirm_ready {
                Phase::WaitingReady
            } else {
                Phase::Draft
            };
            let mut state = store.get_or_register(task, initial)?;
            store.reconcile(task, &mut state, true)?;
            if !matches!(
                state.phase,
                Phase::Draft | Phase::WaitingReady | Phase::NotSent
            ) {
                return Ok(receipt(&state, true));
            }
            if !confirm_ready
                || state
                    .blocked_reason
                    .as_deref()
                    .is_some_and(|reason| reason.starts_with("external:"))
            {
                return Ok(receipt(&state, false));
            }
            if store.worker_busy(task)? {
                if state.blocked_reason.as_deref() != Some("worker_busy") {
                    state.blocked_reason = Some("worker_busy".into());
                    state.advance(Phase::WaitingReady, "worker_has_unresolved_attempt")?;
                    store.save(task, &state)?;
                }
                return Ok(receipt(&state, false));
            }
            let attempt_guard = store.attempt_lock(id)?;
            attempt_guard
                .try_lock()
                .map_err(|_| anyhow::anyhow!("another process is handling this attempt"))?;
            state.attempt = state
                .attempt
                .checked_add(1)
                .context("attempt counter exhausted")?;
            state.file_report_dir = None;
            state.file_report_seq = 0;
            let file = if task.file_report {
                let name = match allocate_file_report(task) {
                    Ok(name) => name,
                    Err(error) => {
                        state.advance(Phase::NotSent, "context_preparation_failed")?;
                        store.save(task, &state)?;
                        return Err(error.context("not sent"));
                    }
                };
                let path = format!("{}/{name}/report.json", task.outbox());
                state.file_report_dir = Some(name);
                Some(path)
            } else {
                None
            };
            let packet = match prepare(state.attempt, file.as_deref()) {
                Ok(packet) => packet,
                Err(error) => {
                    state.advance(Phase::NotSent, "input_preparation_failed")?;
                    store.save(task, &state)?;
                    return Err(error.context("not sent"));
                }
            };
            state.blocked_reason = None;
            state.advance(Phase::Submitting, "submit_intent")?;
            store.save(task, &state)?;
            (attempt_guard, packet, state.attempt)
        };
        let delivery = send(&packet);
        let _journal = store.journal()?;
        let mut state = store.state(task)?;
        ensure!(
            state.attempt == attempt,
            "attempt changed during submission"
        );
        if state.phase == Phase::Submitting {
            let (phase, why) = match delivery {
                Delivery::Queued => (Phase::Queued, "pty_queue_receipt"),
                Delivery::Changed => (Phase::NotSent, "prompt_changed"),
                Delivery::Unknown => (Phase::DeliveryUnknown, "no_trustworthy_queue_receipt"),
            };
            state.advance(phase, why)?;
            store.save(task, &state)?;
        } else {
            // A fast Worker can report before the dispatch receipt gets to
            // this process. Do not overwrite that stronger evidence.
            let phase = state.phase;
            state.advance(
                phase,
                if matches!(delivery, Delivery::Queued) {
                    "late_pty_queue_receipt"
                } else {
                    "late_receipt_unknown"
                },
            )?;
            store.save(task, &state)?;
        }
        drop(attempt_guard);
        Ok(receipt(&state, false))
    }

    fn json<T: Serialize>(value: &T) -> Result<()> {
        println!("{}", serde_json::to_string(value)?);
        Ok(())
    }

    pub(super) fn run(command: AgentCommand) -> Result<()> {
        let home = forge_config::user_directory().context("Forge home unavailable")?;
        let endpoint = Endpoint::new(&home)?;
        // Capture candidate IDs on the same connection before List; one
        // authoritative snapshot is enough for identity and loss checks.
        let mut pending = Vec::new();
        let sessions = match endpoint.connect_existing()? {
            Some(mut client) => {
                if matches!(command, AgentCommand::Results) {
                    let socket = endpoint.socket();
                    pending =
                        Store::new(socket.parent().context("runtime directory unavailable")?)?
                            .pending_ids()?;
                }
                let Response::Sessions(sessions) = client.call(Request::List, &[])?.0 else {
                    bail!("invalid session list response");
                };
                sessions
            }
            None if matches!(command, AgentCommand::List | AgentCommand::Inspect { .. }) => {
                Vec::new()
            }
            None => bail!("persistent runtime is not running"),
        };

        if matches!(command, AgentCommand::List) {
            let scope = match std::env::var("FORGE_SESSION_ID") {
                Ok(id) => {
                    let session = sessions
                        .iter()
                        .find(|s| s.id == id)
                        .context("stale session identity")?;
                    Some(workspace(session)?)
                }
                Err(std::env::VarError::NotPresent) => None,
                Err(error) => return Err(error.into()),
            };
            let visible: Vec<_> = sessions
                .iter()
                .filter(|s| {
                    s.is_agent
                        && scope
                            .as_ref()
                            .is_none_or(|root| workspace(s).ok().as_ref() == Some(root))
                })
                .collect();
            return json(&visible);
        }

        if let AgentCommand::Inspect { id } = &command {
            let socket = endpoint.socket();
            let store = Store::new(socket.parent().context("runtime directory unavailable")?)?;
            let task = store.task(id)?;
            ensure!(
                std::env::current_dir()?.canonicalize()? == task.workspace,
                "inspect the task from its workspace root"
            );
            let me = current(&sessions);
            if std::env::var_os("FORGE_SESSION_ID").is_some() || me.is_ok() {
                let me = me?;
                ensure!(
                    me.id == task.controller || me.id == task.worker,
                    "task is outside this Agent's authorization"
                );
            }
            return json(&store.task_view(task, &sessions)?);
        }
        let me = current(&sessions)?;
        if matches!(command, AgentCommand::SelfInfo) {
            return json(me);
        }
        if let AgentCommand::InitTask { name, brief } = &command {
            return json(&team::initialize(&workspace(me)?, name, brief)?);
        }
        if matches!(command, AgentCommand::Preferences) {
            let root = workspace(me)?;
            let user = preference_text(&home, false).context("read user ORCHESTRATION.md")?;
            let project = if root.join(".forge") == home {
                None
            } else {
                preference_text(&root, true).context("read project .forge/ORCHESTRATION.md")?
            };
            return json(&serde_json::json!({"user": user, "project": project}));
        }
        let socket = endpoint.socket();
        let store = Store::new(socket.parent().context("runtime directory unavailable")?)?;
        match command {
            AgentCommand::Start(args) => json(&dispatch::start(&endpoint, &sessions, me, args)?),
            AgentCommand::Resume { id, seconds } => json(&dispatch::resume(
                &endpoint, &store, &sessions, me, &id, seconds,
            )?),
            AgentCommand::Run(args) => {
                json(&dispatch::launch(&endpoint, &store, &sessions, me, args)?)
            }
            AgentCommand::Delegate { id, worker, prompt } => {
                let target = identity(&sessions, &worker)?;
                let task = make_task(me, target, id, prompt)?;
                store.submit(&task)?;
                json(&task)
            }
            AgentCommand::Draft { id, worker, prompt } => {
                let target = identity(&sessions, &worker)?;
                let mut task = make_task(me, target, id, prompt)?;
                task.tracked = true;
                let _guard = store.journal()?;
                let state = store.get_or_register(&task, Phase::Draft)?;
                json(&TaskView {
                    task,
                    report: state.report.clone(),
                    state: Some(state),
                })
            }
            AgentCommand::Inbox => json(&store.inbox(me, &sessions)?),
            AgentCommand::Reply {
                id,
                sequence,
                answer,
            } => {
                let file = store.reply(&id, me, sequence, &answer)?;
                json(
                    &serde_json::json!({"recorded":true, "task_id":id, "sequence":sequence, "decision_file":file}),
                )
            }
            AgentCommand::Answer { id } => json(&store.answer(&id, me)?),
            AgentCommand::Results => {
                json(&store.collect_observed(Some(me), pending, Some(&sessions))?)
            }
            AgentCommand::Ack { id, sequence } => {
                store.ack_result(&id, me, sequence)?;
                json(&serde_json::json!({"task_id": id, "acknowledged": sequence}))
            }
            AgentCommand::Accept {
                id,
                attempt,
                running,
            } => json(&store.accept(&id, me, attempt, running)?),
            AgentCommand::Block { id, reason } => {
                json(&store.set_blocker(&id, me, Some(reason))?)
            }
            AgentCommand::Unblock { id } => json(&store.set_blocker(&id, me, None)?),
            AgentCommand::Cancel { id } => json(&store.cancel(&id, me)?),
            AgentCommand::Report {
                id,
                status,
                summary,
                attempt,
            } => {
                let report = Report { status, summary };
                store.report(&id, me, &report, attempt)?;
                json(&report)
            }
            AgentCommand::Result { id } => json(&store.view(&id, me, &sessions)?),
            AgentCommand::Wait { id, seconds } => {
                let until = Instant::now() + Duration::from_secs(seconds);
                loop {
                    // Refresh liveness while waiting rather than reusing the entry snapshot.
                    let mut connection = endpoint.connect_existing()?;
                    let observed = match connection.as_mut() {
                        Some(c) => match c.call(Request::List, &[])?.0 {
                            Response::Sessions(observed) => observed,
                            _ => bail!("invalid session list response"),
                        },
                        None => Vec::new(),
                    };
                    let view = store.view(&id, me, &observed)?;
                    let remaining = until.saturating_duration_since(Instant::now());
                    let attention = view.state.as_ref().is_some_and(|s| {
                        s.phase.terminal()
                            || s.blocked_reason.is_some()
                            || s.phase == Phase::DeliveryUnknown
                    });
                    if attention
                        || view.state.is_none() && view.report.is_some()
                        || remaining.is_zero()
                    {
                        return json(&view);
                    }
                    std::thread::sleep(remaining.min(Duration::from_millis(250)));
                }
            }
            AgentCommand::List
            | AgentCommand::SelfInfo
            | AgentCommand::Preferences
            | AgentCommand::InitTask { .. }
            | AgentCommand::Inspect { .. } => {
                unreachable!()
            }
        }
    }

    mod dispatch;
    mod wake;
    pub(crate) use wake::prompt_state as composer_state;

    pub(crate) fn report_notices(root: &Path) -> Result<Vec<forge_app::ReportNotice>> {
        let runtime = forge_config::user_directory()
            .context("Forge home unavailable")?
            .join("runtime");
        let root = root.canonicalize()?;
        let mut notices = if runtime.join("agent-mailbox").try_exists()? {
            Store::new(&runtime)?.notices(&root)?
        } else {
            Vec::new()
        };
        notices.extend(crate::group::notices(&root).unwrap_or_default());
        Ok(notices)
    }

    pub(crate) fn start_file_report_pump(
        directory: PathBuf,
        host: std::sync::Arc<forge_runtime::Host>,
    ) {
        struct WakeGuard(std::sync::Arc<forge_runtime::Host>);
        impl Drop for WakeGuard {
            fn drop(&mut self) {
                self.0.set_agent_wake(false);
            }
        }
        host.set_agent_wake(true);
        let guard = WakeGuard(host.clone());
        let _ = std::thread::Builder::new()
            .name("forge-file-reports".into())
            .spawn(move || {
                let _guard = guard;
                let mut wakes = wake::Pump::default();
                let mut groups = crate::group_wake::GroupWake::new(&directory);
                loop {
                    // Active paths come only from the private task ledger, not recursive
                    // workspace scans. The runtime process owns this thread's lifetime.
                    if directory.join("agent-mailbox").is_dir() {
                        if let Ok(store) = Store::new(&directory) {
                            wakes.tick(&store, &host);
                        }
                    }
                    let soon = groups.tick(&directory, &host);
                    // A new marker interrupts the wait; otherwise keep the existing 2 s cadence.
                    groups.wait(Duration::from_millis(if soon { 250 } else { 2000 }));
                }
            });
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn preferences_are_optional_scoped_and_read_only() {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            let project = root.join(".forge");
            let user = root.join("ORCHESTRATION.md");
            fs::write(&user, "个人偏好").unwrap();
            assert_eq!(
                preference_text(root, false).unwrap().as_deref(),
                Some("个人偏好")
            );
            assert_eq!(preference_text(root, true).unwrap(), None);
            assert!(!project.exists());
            fs::create_dir(&project).unwrap();
            let path = project.join("ORCHESTRATION.md");
            fs::write(&path, "project").unwrap();
            assert_eq!(
                preference_text(root, true).unwrap().as_deref(),
                Some("project")
            );
            fs::write(&path, vec![b'x'; MAX_TEXT + 1]).unwrap();
            assert!(preference_text(root, true).is_err());
            fs::remove_file(&path).unwrap();
            std::os::unix::fs::symlink(user, path).unwrap();
            assert!(preference_text(root, true).is_err());
        }

        fn session(id: &str, dir: &Path) -> SessionInfo {
            SessionInfo {
                id: id.into(),
                workspace: Some(dir.into()),
                profile_id: None,
                name: None,
                agent_name: None,
                agent_name_custom: false,
                is_agent: true,
                coordination: None,
                pid: Some(1),
                cwd: dir.into(),
                rows: 24,
                cols: 80,
                exit_code: None,
                eof: Some(false),
                archive_bytes: None,
                checkpoint_bytes: None,
            }
        }

        #[test]
        fn guarded_receipts_distinguish_rejection_from_uncertain_delivery() {
            let temp = tempfile::tempdir().unwrap();
            let root = temp.path();
            let store = Store::new(root).unwrap();
            let leader = session("leader", root);
            let worker = session("worker", root);
            let mut task = make_task(&leader, &worker, "guard".into(), "Review".into()).unwrap();
            task.tracked = true;
            let submit = |delivery| {
                submit_tracked(&store, &task, true, |_, _| Ok(vec![1]), |_| delivery).unwrap()
            };
            let rejected = submit(Delivery::Changed);
            assert_eq!(rejected["input"], "not_sent");
            assert_eq!(rejected["phase"], "not_sent");
            let uncertain = submit(Delivery::Unknown);
            assert_eq!(uncertain["attempt_id"], 2);
            assert_eq!(uncertain["input"], "unknown");
            let repeated = submit_tracked(
                &store,
                &task,
                true,
                |_, _| panic!("reprepared"),
                |_| panic!("resent"),
            )
            .unwrap();
            assert_eq!(repeated["replayed"], true);
            assert_eq!(repeated["input"], "unknown");
        }

        #[test]
        fn explicit_handoff_and_immutable_report() {
            let temp = tempfile::tempdir().unwrap();
            let store = Store::new(temp.path()).unwrap();
            let controller = session("controller", temp.path());
            let worker = session("worker", temp.path());
            let other = session("other", temp.path());
            let task = Task {
                id: "task-1".into(),
                controller: controller.id.clone(),
                controller_name: None,
                worker: worker.id.clone(),
                worker_name: None,
                workspace: workspace(&controller).unwrap(),
                prompt: "Review documentation".into(),
                tracked: false,
                file_report: false,
                wake: false,
                context_files: Vec::new(),
                team: None,
            };
            store.submit(&task).unwrap();
            assert!(store.submit(&task).is_err());
            assert!(store
                .view(&task.id, &controller, &[])
                .unwrap()
                .report
                .is_none());
            assert!(store.view(&task.id, &other, &[]).is_err());
            assert_eq!(store.inbox(&worker, &[]).unwrap().len(), 1);
            assert!(store.inbox(&other, &[]).unwrap().is_empty());
            let report = Report {
                status: Outcome::ReadyForReview,
                summary: "Reviewed".into(),
            };
            assert!(store.report(&task.id, &other, &report, None).is_err());
            store.report(&task.id, &worker, &report, None).unwrap();
            assert!(store.report(&task.id, &worker, &report, None).is_err());
            assert!(store.inbox(&worker, &[]).unwrap().is_empty());
            assert_eq!(
                store
                    .view(&task.id, &controller, &[])
                    .unwrap()
                    .report
                    .unwrap()
                    .status,
                Outcome::ReadyForReview
            );
        }

        #[test]
        fn lost_receipt_recovery_never_promotes_or_replays() {
            let temp = tempfile::tempdir().unwrap();
            let store = Store::new(temp.path()).unwrap();
            let controller = session("controller", temp.path());
            let worker = session("worker@host-generation", temp.path());
            let mut task =
                make_task(&controller, &worker, "lost".into(), "Review README".into()).unwrap();
            task.tracked = true;
            let mut state = store.get_or_register(&task, Phase::WaitingReady).unwrap();
            state.attempt = 1;
            state.advance(Phase::Submitting, "submit_intent").unwrap();
            store.save(&task, &state).unwrap();
            let lock = store.attempt_lock(&task.id).unwrap();
            lock.lock().unwrap();
            let sessions = [worker.clone()];
            assert_eq!(
                store
                    .view(&task.id, &controller, &sessions)
                    .unwrap()
                    .state
                    .unwrap()
                    .phase,
                Phase::Submitting
            );
            // Concurrent PTY tests may briefly inherit this open descriptor
            // between fork and exec. Release the lock deterministically.
            lock.unlock().unwrap();
            drop(lock);
            assert_eq!(
                store
                    .view(&task.id, &controller, &sessions)
                    .unwrap()
                    .state
                    .unwrap()
                    .phase,
                Phase::DeliveryUnknown
            );
            assert!(store
                .worker_busy(&Task {
                    id: "another".into(),
                    ..task.clone()
                })
                .unwrap());
            let blocked = Report {
                status: Outcome::Blocked,
                summary: "approval".into(),
            };
            assert!(store.report(&task.id, &worker, &blocked, Some(2)).is_err());
            store.report(&task.id, &worker, &blocked, Some(1)).unwrap();
            let pending = store.cancel(&task.id, &controller).unwrap();
            assert!(pending.cancel_requested);
            assert_eq!(pending.phase, Phase::Accepted);
            let final_report = Report {
                status: Outcome::ReadyForReview,
                summary: "done".into(),
            };
            store
                .report(&task.id, &worker, &final_report, Some(1))
                .unwrap();
            let completed = store
                .view(&task.id, &controller, &sessions)
                .unwrap()
                .state
                .unwrap();
            assert_eq!(completed.phase, Phase::ReadyForReview);
            assert!(store.collect_pending(Some(&controller)).unwrap().is_empty());
            assert!(store.notices(&task.workspace).unwrap().is_empty());
            assert!(completed
                .events
                .iter()
                .any(|e| e.report.as_ref() == Some(&blocked)));
            assert!(!store
                .worker_busy(&Task {
                    id: "another".into(),
                    ..task
                })
                .unwrap());
        }

        #[test]
        fn long_conversations_preserve_history_and_reserve_completion() {
            let tmp = tempfile::tempdir().unwrap();
            let store = Store::new(tmp.path()).unwrap();
            let leader = session("leader", tmp.path());
            let worker = session("worker", tmp.path());
            let mut task = make_task(&leader, &worker, "long".into(), "fixture".into()).unwrap();
            task.tracked = true;
            store.initialize_polling().unwrap();
            let mut state = store.get_or_register(&task, Phase::Draft).unwrap();
            assert_eq!(store.poll_entries().unwrap().count(), 0);
            state.attempt = 1;
            state.advance(Phase::Queued, "queued").unwrap();
            store.save(&task, &state).unwrap();
            assert_eq!(store.poll_entries().unwrap().count(), 1);
            let text = "\u{1}".repeat(MAX_TEXT);
            for _ in 0..5 {
                let question = Report {
                    status: Outcome::Blocked,
                    summary: text.clone(),
                };
                store.report(&task.id, &worker, &question, Some(1)).unwrap();
                let sequence = store.collect_pending(Some(&leader)).unwrap()[0].sequence;
                store.reply(&task.id, &leader, sequence, &text).unwrap();
            }
            let mut state = store.state(&task).unwrap();
            assert_eq!(state.events.len(), 11);
            while state.events.len() < MAX_EVENTS {
                state.advance(Phase::Running, "worker_accept").unwrap();
            }
            assert!(state.advance(Phase::Running, "worker_accept").is_err());
            store.save(&task, &state).unwrap();
            store.cancel(&task.id, &leader).unwrap();
            let report = Report {
                status: Outcome::ReadyForReview,
                summary: text,
            };
            store.report(&task.id, &worker, &report, Some(1)).unwrap();
            assert_eq!(store.state(&task).unwrap().report, Some(report));
            assert_eq!(store.poll_entries().unwrap().count(), 0);
        }

        #[test]
        fn file_reports_are_scoped_revisioned_and_never_follow_links() {
            let tmp = tempfile::tempdir().unwrap();
            let store = Store::new(tmp.path()).unwrap();
            let controller = session("controller", tmp.path());
            let worker = session("worker", tmp.path());
            let outsider = session("outsider", tmp.path());
            let mut task =
                make_task(&controller, &worker, "file-job".into(), "fixture".into()).unwrap();
            task.tracked = true;
            task.file_report = true;
            let mut state = store.get_or_register(&task, Phase::Queued).unwrap();
            state.attempt = 2;
            let name = allocate_file_report(&task).unwrap();
            state.file_report_dir = Some(name.clone());
            store.save(&task, &state).unwrap();
            let path = task
                .workspace
                .join(".forge/dispatch-outbox")
                .join(name)
                .join("report.json");
            let report = |attempt, seq, status, summary| {
                serde_json::json!({
                    "task_id": "file-job", "attempt": attempt, "seq": seq,
                    "status": status, "summary": summary,
                })
            };
            let wrong_readable = tmp.path().join("elsewhere.json");
            fs::write(
                &wrong_readable,
                report(2, 1, "ready_for_review", "symlink").to_string(),
            )
            .unwrap();
            std::os::unix::fs::symlink(&wrong_readable, &path).unwrap();
            store.collect_pending(None).unwrap();
            assert!(store.state(&task).unwrap().report.is_none());
            fs::remove_file(&path).unwrap();
            fs::write(
                &path,
                report(1, 1, "ready_for_review", "old attempt").to_string(),
            )
            .unwrap();
            store.collect_pending(None).unwrap();
            assert!(store.state(&task).unwrap().report.is_none());
            fs::write(&path, report(2, 1, "blocked", "need input").to_string()).unwrap();
            assert!(store.notices(&task.workspace).unwrap().is_empty());
            assert_eq!(store.state(&task).unwrap().file_report_seq, 0);
            assert!(store.collect_pending(Some(&outsider)).unwrap().is_empty());
            assert!(store.state(&task).unwrap().report.is_none());
            store.collect_pending(None).unwrap();
            let first = store.collect_pending(Some(&controller)).unwrap();
            assert_eq!(first.len(), 1);
            assert_eq!(first[0].report.as_ref().unwrap().status, Outcome::Blocked);
            store.initialize_polling().unwrap();
            assert_eq!(store.poll_entries().unwrap().count(), 1);
            let notices = store.notices(&task.workspace).unwrap();
            assert_eq!(notices.len(), 1);
            assert_eq!(notices[0].label, "Question");
            assert_eq!(notices[0].worker, task.worker);
            assert!(store
                .notices(&task.workspace.join("other"))
                .unwrap()
                .is_empty());
            assert_eq!(store.state(&task).unwrap().controller_seen, 0);
            assert!(store
                .ack_result(&task.id, &outsider, first[0].sequence)
                .is_err());
            store
                .ack_result(&task.id, &controller, first[0].sequence)
                .unwrap();
            assert!(store.notices(&task.workspace).unwrap().is_empty());
            assert!(store.collect_pending(Some(&controller)).unwrap().is_empty());
            fs::write(
                &path,
                report(2, 2, "ready_for_review", "peer.md").to_string(),
            )
            .unwrap();
            let done = store.collect_pending(Some(&controller)).unwrap();
            assert_eq!(done.len(), 1);
            assert!(done[0].sequence > first[0].sequence);
            assert_eq!(
                done[0].report.as_ref().unwrap().status,
                Outcome::ReadyForReview
            );
            assert_eq!(store.state(&task).unwrap().events.len(), 2);
            store
                .ack_result(&task.id, &controller, done[0].sequence)
                .unwrap();
            assert_eq!(store.poll_entries().unwrap().count(), 0);
            fs::write(&path, report(2, 3, "failed", "late conflict").to_string()).unwrap();
            store.collect_pending(None).unwrap();
            assert_eq!(
                store.state(&task).unwrap().report.unwrap().summary,
                "peer.md"
            );
        }

        #[test]
        fn shared_teams_isolate_snapshots_and_preserve_existing_work() {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path().canonicalize().unwrap();
            let controller = session("controller", &root);
            let worker = session("worker", &root);
            assert!(team::initialize(&root, "../escape", "bad").is_err());
            assert!(!root.join(".forge").exists());
            for name in ["alpha", "beta"] {
                team::initialize(&root, name, name).unwrap();
                assert!(team::initialize(&root, name, "overwrite").is_err());
            }
            let git = |args: &[&str]| {
                std::process::Command::new("git")
                    .current_dir(&root)
                    .args(args)
                    .output()
                    .unwrap()
                    .status
                    .success()
            };
            assert!(git(&["init", "-q"]));
            fs::write(root.join(".forge/ORCHESTRATION.md"), "project").unwrap();
            assert!(!git(&["check-ignore", "-q", ".forge/ORCHESTRATION.md"]));
            let dispatch = |name: &str| {
                let mut task = make_task(&controller, &worker, name.into(), "work".into()).unwrap();
                task.use_team(name.into()).unwrap();
                let report = allocate_file_report(&task).unwrap();
                root.join(task.outbox()).join(report)
            };
            let (a, b) = std::thread::scope(|s| {
                let first = s.spawn(|| dispatch("alpha"));
                let second = dispatch("beta");
                (first.join().unwrap(), second)
            });
            for (folder, expected) in [(&a, "alpha"), (&b, "beta")] {
                assert!(folder.starts_with(root.join(format!(".forge/tasks/{expected}/results"))));
                assert_eq!(
                    fs::read_to_string(folder.join("context-01.txt")).unwrap(),
                    expected
                );
                assert!(git(&["check-ignore", "-q", folder.to_str().unwrap()]));
            }
            assert_ne!(a, dispatch("alpha"));
            let tasks = root.join(".forge/tasks");
            assert!(!tasks.join(".gitignore").exists());
            assert!(!root.join(".gitignore").exists());
            let rules = root.join(".forge/.gitignore");
            assert_eq!(
                fs::read_to_string(&rules).unwrap(),
                "/tasks/\n/dispatch-outbox/\n"
            );
            fs::write(&rules, "/tasks/\r\n# keep").unwrap();
            team::initialize(&root, "gamma", "g").unwrap();
            let legacy = make_task(&controller, &worker, "legacy".into(), "work".into()).unwrap();
            let report = allocate_file_report(&legacy).unwrap();
            assert!(git(&[
                "check-ignore",
                "-q",
                &format!(".forge/dispatch-outbox/{report}")
            ]));
            assert!(!root.join(".forge/dispatch-outbox/.gitignore").exists());
            assert_eq!(
                fs::read_to_string(&rules).unwrap(),
                "/tasks/\r\n# keep\n/dispatch-outbox/\n"
            );
            std::os::unix::fs::symlink(&root, tasks.join("link")).unwrap();
            assert!(team::initialize(&root, "link", "bad").is_err());
            assert!(!root.join("CONTEXT.md").exists());
        }

        #[test]
        fn context_snapshot_is_exact_and_ready_report_requires_findings() {
            let tmp = tempfile::tempdir().unwrap();
            let store = Store::new(tmp.path()).unwrap();
            let controller = session("controller", tmp.path());
            let worker = session("worker", tmp.path());
            let mut task =
                make_task(&controller, &worker, "context-job".into(), "fixture".into()).unwrap();
            task.tracked = true;
            task.file_report = true;
            task.context_files = vec!["brief.md".into()];
            let original = task.workspace.join("brief.md");
            fs::write(&original, b"Decision v1\n").unwrap();
            let mut state = store.get_or_register(&task, Phase::Queued).unwrap();
            state.attempt = 1;
            let name = allocate_file_report(&task).unwrap();
            state.file_report_dir = Some(name.clone());
            store.save(&task, &state).unwrap();
            let folder = task.workspace.join(".forge/dispatch-outbox").join(&name);
            fs::write(&original, b"Decision v2\n").unwrap();
            assert_eq!(
                fs::read(folder.join("context-01.txt")).unwrap(),
                b"Decision v1\n"
            );
            let manifest: serde_json::Value =
                serde_json::from_slice(&fs::read(folder.join("context.json")).unwrap()).unwrap();
            assert_eq!(manifest[0]["source"], "brief.md");
            assert!(read_context(&task.workspace, "../brief.md").is_err());
            std::os::unix::fs::symlink(&original, task.workspace.join("link.md")).unwrap();
            assert!(read_context(&task.workspace, "link.md").is_err());
            fs::write(folder.join("report.json"), br#"{"task_id":"context-job","attempt":1,"seq":1,"status":"ready_for_review","summary":"See findings"}"#).unwrap();
            assert!(store.collect_pending(Some(&controller)).unwrap().is_empty());
            fs::write(folder.join("findings.md"), b"Found the original line.\n").unwrap();
            let results = store.collect_pending(Some(&controller)).unwrap();
            assert_eq!(results.len(), 1);
            assert_eq!(
                results[0].findings.as_deref(),
                Some(findings_path(&task, &name).as_str())
            );
        }

        #[test]
        fn worker_exit_never_fabricates_a_report_replays_a_send_or_confirms_cancellation() {
            let temp = tempfile::tempdir().unwrap();
            let root = temp.path();
            let store = Store::new(root).unwrap();
            store.initialize_polling().unwrap();
            let leader = session("leader", root);
            let worker = session("worker", root);
            let outsider = session("outsider", root);
            let observed = [leader.clone()];
            let collect = |who| {
                store
                    .collect_observed(Some(who), store.pending_ids().unwrap(), Some(&observed))
                    .unwrap()
            };
            for (id, phase) in [
                ("uncertain", Phase::DeliveryUnknown),
                ("cancelled", Phase::Running),
                ("asking", Phase::Running),
            ] {
                let mut task = make_task(&leader, &worker, id.into(), "Review".into()).unwrap();
                task.tracked = true;
                task.wake = true;
                let mut state = store.get_or_register(&task, phase).unwrap();
                state.attempt = 1;
                state.advance(phase, "fixture").unwrap();
                store.save(&task, &state).unwrap();
                if id == "cancelled" {
                    store.cancel(id, &leader).unwrap();
                }
                if id == "asking" {
                    store
                        .report(
                            id,
                            &worker,
                            &Report {
                                summary: "source?".into(),
                                status: Outcome::Blocked,
                            },
                            Some(1),
                        )
                        .unwrap();
                }
                assert!(collect(&outsider).is_empty());
                assert_eq!(store.state(&task).unwrap().phase, phase);
                let items = collect(&leader);
                let latest = store.state(&task).unwrap();
                assert_eq!(latest.attempt, 1);
                assert!(latest.report.is_none());
                assert_eq!(latest.cancel_requested, id == "cancelled");
                if id == "cancelled" {
                    assert!(items.is_empty());
                    assert_eq!(latest.phase, Phase::Interrupted);
                    continue;
                }
                assert_eq!(items.len(), 1);
                let entry = &items[0];
                assert_eq!(
                    entry.phase,
                    Some(if id == "uncertain" {
                        Phase::DeliveryUnknown
                    } else {
                        Phase::Interrupted
                    })
                );
                assert_eq!(entry.reason, Some("worker_lost"));
                assert!(entry.report.is_none());
                assert_eq!(collect(&leader)[0].sequence, entry.sequence);
                assert_eq!(
                    store.state(&task).unwrap().events.len(),
                    latest.events.len()
                );
                store.ack_result(id, &leader, entry.sequence).unwrap();
                assert!(collect(&leader).is_empty());
                assert!(store
                    .notices(&workspace(&leader).unwrap())
                    .unwrap()
                    .is_empty());
            }
        }

        #[test]
        fn rejects_invalid_ids_and_cross_workspace() {
            let temp = tempfile::tempdir().unwrap();
            let other_dir = tempfile::tempdir().unwrap();
            let store = Store::new(temp.path()).unwrap();
            assert!(store.task_path("../escape").is_err());
            assert!(store.task_path("").is_err());
            assert!(validate_text(" ").is_err());
            let controller = session("controller", temp.path());
            let worker = session("worker", other_dir.path());
            let task = Task {
                id: "task-2".into(),
                controller: controller.id.clone(),
                controller_name: None,
                worker: worker.id.clone(),
                worker_name: None,
                workspace: workspace(&controller).unwrap(),
                prompt: "Review".into(),
                tracked: false,
                file_report: false,
                wake: false,
                context_files: Vec::new(),
                team: None,
            };
            store.submit(&task).unwrap();
            assert!(store.inbox(&worker, &[]).unwrap().is_empty());
            assert!(store
                .report(
                    &task.id,
                    &worker,
                    &Report {
                        status: Outcome::Failed,
                        summary: "not mine".into()
                    },
                    None
                )
                .is_err());
        }
    }
}

#[cfg(unix)]
pub(crate) use local::{
    composer_state, report_notices, start_file_report_pump, tracked_send,
};

#[cfg(unix)]
pub fn run(command: AgentCommand) -> anyhow::Result<()> {
    local::run(command)
}

#[cfg(not(unix))]
pub fn run(_: AgentCommand) -> anyhow::Result<()> {
    anyhow::bail!("Agent handoff requires the persistent Unix runtime")
}
