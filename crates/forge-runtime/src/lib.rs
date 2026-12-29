//! A UI-independent, bounded PTY host. The owner is the host, not a connection.
//! Raw output and authoritative terminal view share one ordered session state.
use anyhow::{anyhow, ensure, Result};
use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    io::{Read, Write},
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{self, SyncSender},
        Arc, Condvar, Mutex,
    },
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub mod agent_name;
mod display;
mod group_input;
pub mod image_attachment;
pub mod image_composer;
pub mod image_retention;
pub mod launch_env;
#[cfg(target_os = "linux")]
mod process_cleanup;
pub mod program_status;
pub mod protocol;
mod raw;
mod state;
pub mod sync_gate;
pub mod terminal_colors;
pub use display::{Display, DisplayInfo, DisplayRequest, HistoryCursor};
pub use raw::{CheckpointInfo, StreamInfo, StreamKind};
pub use state::{
    csi_query_reply, decode_frame, Cell, FrameInfo, FrameRequest, Row, ViewInfo, ViewRequest,
};

// Active parsers/PTYs and compressed archives have different costs.
const MAX_LIVE_SESSIONS: usize = 64;
const MAX_RETAINED_SESSIONS: usize = 80;
pub const MAX_DATA: usize = 64 * 1024;
// (1000 retained + 512 visible) x 512 cells, up to 32 bytes per cell.
pub const MAX_FRAME: usize = 32 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum Coordination {
    Controller {
        group: String,
    },
    Child {
        parent: String,
        controller: String,
        group: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RegistryCursor {
    pub generation: String,
    pub revision: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegistrySnapshot {
    pub cursor: RegistryCursor,
    pub sessions: Vec<SessionInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Launch {
    pub program: String,
    pub args: Vec<String>,
    #[serde(default)]
    pub env: Option<BTreeMap<String, String>>,
    #[serde(default)]
    pub workspace: Option<PathBuf>,
    #[serde(default)]
    pub profile_id: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    /// Stable human-friendly Agent name (separate from CLI/profile name and dynamic OSC title).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_name: Option<String>,
    /// True when `agent_name` was explicitly chosen (`--name` or rename), not auto-assigned.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub agent_name_custom: bool,
    #[serde(default)]
    pub is_agent: bool,
    pub coordination: Option<Coordination>,
    pub cwd: PathBuf,
    pub rows: u16,
    pub cols: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionInfo {
    pub id: String,
    #[serde(default)]
    pub workspace: Option<PathBuf>,
    #[serde(default)]
    pub profile_id: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    /// Stable human-friendly Agent name (separate from CLI/profile name and dynamic OSC title).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_name: Option<String>,
    /// True when `agent_name` was explicitly chosen (`--name` or rename), not auto-assigned.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub agent_name_custom: bool,
    #[serde(default)]
    pub is_agent: bool,
    pub coordination: Option<Coordination>,
    pub pid: Option<u32>,
    pub cwd: PathBuf,
    pub rows: u16,
    pub cols: u16,
    pub exit_code: Option<u32>,
    /// None only for a host predating lifecycle notifications.
    #[serde(default)]
    pub eof: Option<bool>,
    #[serde(default)]
    pub archive_bytes: Option<usize>,
    #[serde(default)]
    pub checkpoint_bytes: Option<usize>,
}

impl SessionInfo {
    /// Stable recognizable Agent name if assigned.
    pub fn display_name(&self) -> Option<&str> {
        self.agent_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }

    /// EOF and the leader's exit can arrive in either order. The runtime
    /// releases a live slot only when both have been observed.
    pub fn archived(&self) -> bool {
        self.exit_code.is_some() && self.eof.unwrap_or(true)
    }

    pub fn finishing(&self) -> bool {
        self.eof.is_some_and(|eof| eof != self.exit_code.is_some())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OutputInfo {
    /// Actual first byte offset. If greater than requested, the client fell behind.
    pub start: u64,
    pub next: u64,
    pub latest: u64,
    pub eof: bool,
    pub exit_code: Option<u32>,
}

#[derive(Default)]
struct Buffer {
    terminal: Option<state::Terminal>,
    archive: Option<Arc<state::Archive>>,
    parsed: u64,
    end: u64,
    eof: bool,
    exit_code: Option<u32>,
}
impl Buffer {
    fn observe<T>(&mut self, f: impl FnOnce(&mut state::Terminal) -> Result<T>) -> Result<T> {
        if let Some(terminal) = &mut self.terminal {
            return f(terminal);
        }
        let mut terminal = self
            .archive
            .as_ref()
            .ok_or_else(|| anyhow!("terminal state unavailable"))?
            .restore()?;
        f(&mut terminal)
    }
    fn push(&mut self, data: &[u8]) {
        if let Some(terminal) = &mut self.terminal {
            terminal.process(data);
        }
        self.end += data.len() as u64;
    }
}

type Output = Arc<(Mutex<Buffer>, Condvar)>;
struct Process {
    child: Box<dyn Child + Send + Sync>,
    #[cfg(target_os = "linux")]
    cleanup: process_cleanup::Cleanup,
}

impl Process {
    fn poll(&mut self, _notified: bool) -> std::io::Result<Option<portable_pty::ExitStatus>> {
        #[cfg(target_os = "linux")]
        if _notified {
            self.cleanup
                .pin_before_reap(self.child.process_id().and_then(|id| id.try_into().ok()));
        }
        let status = self.child.try_wait()?;
        #[cfg(target_os = "linux")]
        if status.is_some() {
            self.cleanup.reaped();
        }
        Ok(status)
    }
}
pub(crate) enum InputPacket {
    Bytes(Vec<u8>),
    Mouse {
        bytes: Vec<u8>,
        owner: i32,
    },
    ImagePath {
        owner: image_attachment::ImageOwner,
        path: PathBuf,
        deadline: std::time::Instant,
        ack: SyncSender<bool>,
    },
    Shutdown,
}
fn foreground(master: &(dyn MasterPty + Send)) -> Option<i32> {
    #[cfg(unix)]
    {
        master.process_group_leader()
    }
    #[cfg(not(unix))]
    {
        let _ = master;
        Some(0)
    }
}

// The daemon keeps a bounded number of live parsers. On glibc, freed
// per-thread arenas may retain resident pages after a burst. Return those
// pages only when the last parser is finished, never on an output update.
struct ActiveParser(Arc<AtomicUsize>);
impl ActiveParser {
    fn new(count: Arc<AtomicUsize>) -> Self {
        count.fetch_add(1, Ordering::AcqRel);
        Self(count)
    }
}
impl Drop for ActiveParser {
    fn drop(&mut self) {
        if self.0.fetch_sub(1, Ordering::AcqRel) == 1 {
            #[cfg(all(target_os = "linux", target_env = "gnu"))]
            unsafe {
                libc::malloc_trim(0);
            }
        }
    }
}

struct Session {
    launch: Launch,
    image_executable: Option<image_attachment::CodexExecutable>,
    agent_name: Mutex<(Option<String>, bool)>,
    pid: Option<u32>,
    master: Arc<Mutex<Option<Box<dyn MasterPty + Send>>>>,
    io_closed: Arc<AtomicBool>,
    input_epoch: Mutex<group_input::Stamp>,
    writer: SyncSender<InputPacket>,
    process: Arc<Mutex<Process>>,
    output: Output,
    stream: Arc<raw::Stream>,
    producer: Arc<Mutex<raw::Producer>>,
    size: Mutex<(u16, u16)>,
}

/// Presentation fallback for children of an ordinary Agent. The frontend
/// prefers the parent tab's sidebar group; this label is only used when the
/// parent tab is unknown to it.
fn ordinary_group_label(name: Option<&str>) -> String {
    let label: String = name
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_control())
        .take(80)
        .collect();
    let label = label.trim();
    if label.is_empty() { "Agent" } else { label }.to_owned()
}

fn size(rows: u16, cols: u16) -> Result<PtySize> {
    ensure!(
        (1..=512).contains(&rows) && (1..=512).contains(&cols),
        "invalid PTY size"
    );
    Ok(PtySize {
        rows,
        cols,
        pixel_width: 0,
        pixel_height: 0,
    })
}
impl Session {
    fn start(
        mut launch: Launch,
        active: Arc<AtomicUsize>,
        id: &str,
        changed: LifecycleWatch,
    ) -> Result<Self> {
        ensure!(
            launch.cwd.is_absolute() && launch.cwd.is_dir(),
            "invalid cwd"
        );
        ensure!(!launch.program.is_empty(), "empty program");
        let pair = native_pty_system().openpty(size(launch.rows, launch.cols)?)?;
        let mut reader = pair.master.try_clone_reader()?;
        let mut writer = pair.master.take_writer()?;
        let mut command = CommandBuilder::new(&launch.program);
        command.args(&launch.args);
        command.cwd(&launch.cwd);
        // Launch environment belongs to the requesting frontend, not whichever
        // Forge started the daemon. Never retain or persist it in session metadata.
        let colors = terminal_colors::TerminalColors::from_colorfgbg(
            launch
                .env
                .as_ref()
                .and_then(|env| env.get("COLORFGBG"))
                .map(String::as_str),
        );
        // Save only the launched executable identity, not the environment.
        // The daemon's PATH may be unrelated to the frontend's launch PATH.
        let launch_path = match launch.env.as_ref() {
            Some(env) => env.get("PATH").map(std::ffi::OsString::from),
            None => std::env::var_os("PATH"),
        };
        let image_executable = image_attachment::expected_codex(
            launch.profile_id.as_deref(),
            &launch.program,
            launch_path.as_deref(),
        );
        if let Some(env) = launch.env.take() {
            command.env_clear();
            for (key, value) in env {
                command.env(key, value);
            }
        }
        command.env("TERM", "xterm-256color");
        command.env_remove("TMUX");
        command.env_remove("TMUX_PANE");
        if command
            .get_env("TERM_PROGRAM")
            .and_then(|v| v.to_str())
            .is_none_or(|v| v.trim().is_empty())
        {
            command.env("TERM_PROGRAM", "iTerm.app");
        }
        // Override any inherited ID; each child belongs to exactly this PTY.
        command.env("FORGE_SESSION_ID", id);
        // Role is derived from authoritative launch metadata, never inherited.
        for key in [
            "FORGE_ROLE",
            "FORGE_GROUP_NAME",
            "FORGE_PARENT_SESSION_ID",
            "FORGE_GROUP_ID",
        ] {
            command.env_remove(key);
        }
        match &launch.coordination {
            Some(Coordination::Controller { group }) => {
                command.env("FORGE_ROLE", "orchestrator");
                command.env("FORGE_GROUP_NAME", group);
                command.env("FORGE_GROUP_ID", id);
            }
            Some(Coordination::Child {
                parent,
                controller,
                group,
            }) => {
                command.env("FORGE_PARENT_SESSION_ID", parent);
                command.env("FORGE_GROUP_ID", controller);
                command.env("FORGE_GROUP_NAME", group);
            }
            None => {}
        }
        launch_env::isolate_opencode_tabs(
            &mut command,
            launch.profile_id.as_deref(),
            launch.is_agent,
        )?;
        launch_env::normalize_grok_terminal(
            &mut command,
            launch.profile_id.as_deref(),
            launch.is_agent,
        );
        let child = pair.slave.spawn_command(command)?;
        drop(pair.slave);
        let pid = child.process_id();
        let process = Arc::new(Mutex::new(Process {
            child,
            #[cfg(target_os = "linux")]
            cleanup: process_cleanup::Cleanup::default(),
        }));
        let master = Arc::new(Mutex::new(Some(pair.master)));
        let io_closed = Arc::new(AtomicBool::new(false));
        let shell_owner = std::path::Path::new(&launch.program)
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|n| protocol::is_shell_name(n))
            .and_then(|_| pid.and_then(|pid| i32::try_from(pid).ok()));
        let (input, pending) = mpsc::sync_channel::<InputPacket>(64);
        let mut terminal = state::Terminal::new(launch.rows, launch.cols, input.clone());
        terminal.set_colors(colors);
        terminal.set_shell_owner(shell_owner);
        let output: Output = Arc::new((
            Mutex::new(Buffer {
                terminal: Some(terminal),
                ..Buffer::default()
            }),
            Condvar::new(),
        ));
        let write_master = Arc::downgrade(&master);
        let write_output = Arc::downgrade(&output);
        let write_closed = io_closed.clone();
        let image_cwd = launch.cwd.clone();
        thread::spawn(move || {
            let mut images = image_retention::RetainedImages::default();
            while let Ok(packet) = pending.recv() {
                if write_closed.load(Ordering::Acquire) {
                    break;
                }
                let bytes = match packet {
                    InputPacket::Shutdown => break,
                    InputPacket::Bytes(bytes) => bytes,
                    InputPacket::ImagePath {
                        owner,
                        path,
                        deadline,
                        ack,
                    } => {
                        // No command is synthesized, and image paths never use plain input.
                        // Recheck after queued input has drained, on the actual PTY writer.
                        let allowed = std::time::Instant::now() < deadline
                            && images.available()
                            && image_attachment::current_launched_codex(image_executable, pid)
                                == Some(owner)
                            && write_master
                                .upgrade()
                                .and_then(|m| m.lock().ok()?.as_deref().and_then(foreground))
                                == i32::try_from(owner.pid).ok()
                            && write_output.upgrade().is_some_and(|o| {
                                o.0.lock().is_ok_and(|b| {
                                    b.terminal
                                        .as_ref()
                                        .is_some_and(|t| t.image_paste_mode(&image_cwd))
                                })
                            });
                        let bytes = allowed
                            .then(|| image_attachment::bracketed_path(owner, &path).ok())
                            .flatten();
                        if let Some(bytes) = bytes {
                            if writer
                                .write_all(&bytes)
                                .and_then(|_| writer.flush())
                                .is_err()
                            {
                                let _ = ack.send(false);
                                break;
                            }
                            images.retain(owner, path);
                            let _ = ack.send(true);
                        } else {
                            let _ = ack.send(false);
                        }
                        continue;
                    }
                    InputPacket::Mouse { bytes, owner } => {
                        let (Some(write_master), Some(write_output)) =
                            (write_master.upgrade(), write_output.upgrade())
                        else {
                            break;
                        };
                        let current = write_master.lock().unwrap().as_deref().and_then(foreground);
                        if current != Some(owner)
                            || !write_output
                                .0
                                .lock()
                                .unwrap()
                                .terminal
                                .as_ref()
                                .is_some_and(|t| t.has_mouse_lease(current))
                        {
                            continue;
                        }
                        bytes
                    }
                };
                if writer.write_all(&bytes).is_err() {
                    break;
                }
            }
        });
        let stream = Arc::new(raw::Stream::default());
        let (parse_tx, parse_rx) = mpsc::sync_channel::<(u64, Arc<raw::Event>)>(64);
        let producer = Arc::new(Mutex::new(raw::Producer {
            stream: stream.clone(),
            parser: parse_tx,
            foreground: None,
        }));
        let read_output = output.clone();
        let parsed = changed.clone();
        let wait_output = output.clone();
        let wait_process = process.clone();
        #[cfg(target_os = "linux")]
        let exit_fd = pid
            .and_then(|pid| i32::try_from(pid).ok())
            .and_then(|pid| process_cleanup::pidfd(pid).ok());
        let active = ActiveParser::new(active);
        // Raw publication never needs the emulator lock. The queue is bounded:
        // if the emulator falls irrecoverably behind, apply backpressure
        // rather than drop bytes and corrupt future checkpoints.
        thread::spawn(move || {
            let _active = active;
            while let Ok((seq, event)) = parse_rx.recv() {
                let mut buffer = read_output.0.lock().unwrap();
                debug_assert_eq!(seq, buffer.parsed + 1);
                match &*event {
                    raw::Event::Data(bytes) => buffer.push(bytes),
                    raw::Event::Resize { rows, cols } => buffer
                        .terminal
                        .as_mut()
                        .expect("live terminal")
                        .resize(*rows, *cols),
                    raw::Event::Foreground(owner) => buffer
                        .terminal
                        .as_mut()
                        .expect("live terminal")
                        .sync_foreground(*owner),
                    raw::Event::Eof => buffer.eof = true,
                }
                buffer.parsed = seq;
                let done = buffer.eof;
                drop(buffer);
                read_output.1.notify_all();
                if done {
                    // EOF is immutable. Compact only this ended session;
                    // retain the original state until compression succeeds.
                    let mut b = read_output.0.lock().unwrap();
                    if let Some(terminal) = b.terminal.as_ref() {
                        if let Ok(archive) = terminal.archive(seq) {
                            b.archive = Some(Arc::new(archive));
                            b.terminal = None;
                        }
                    }
                    drop(b);
                    parsed.notify();
                    break;
                }
            }
        });
        let read_producer = producer.clone();
        let read_master = master.clone();
        let read_closed = io_closed.clone();
        let wake_writer = input.clone();
        thread::spawn(move || {
            let mut chunk = [0; 8192];
            loop {
                match reader.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(n) => {
                        let mut producer = read_producer.lock().unwrap();
                        let owner = read_master.lock().unwrap().as_deref().and_then(foreground);
                        if producer
                            .sync_owner(owner)
                            .and_then(|()| {
                                producer.publish(raw::Event::Data(Arc::from(&chunk[..n])))
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
            }
            // EOF means the slave side is gone. Keep the archived screen, not
            // the open PTY or a writer thread waiting on the parser's sender.
            read_closed.store(true, Ordering::Release);
            read_master.lock().unwrap().take();
            let _ = wake_writer.try_send(InputPacket::Shutdown);
            let _ = read_producer.lock().unwrap().publish(raw::Event::Eof);
        });
        // A pidfd delivers exit notification without 4 wakeups per second
        // per idle child. Keep a portable polling fallback for old kernels.
        thread::spawn(move || {
            #[cfg(target_os = "linux")]
            if let Some(fd) = exit_fd {
                if process_cleanup::wait_for_exit(&fd).is_ok() {
                    let result = wait_process.lock().unwrap().poll(true);
                    if let Ok(Some(status)) = result {
                        wait_output.0.lock().unwrap().exit_code = Some(status.exit_code());
                        wait_output.1.notify_all();
                        changed.notify();
                        return;
                    }
                }
            }
            loop {
                let result = wait_process.lock().unwrap().poll(false);
                match result {
                    Ok(Some(status)) => {
                        wait_output.0.lock().unwrap().exit_code = Some(status.exit_code());
                        wait_output.1.notify_all();
                        changed.notify();
                        break;
                    }
                    Ok(None) => thread::sleep(Duration::from_millis(250)),
                    Err(_) => break,
                }
            }
        });
        let dims = (launch.rows, launch.cols);
        let initial_agent_name = (launch.agent_name.clone(), launch.agent_name_custom);
        Ok(Self {
            launch,
            image_executable,
            agent_name: Mutex::new(initial_agent_name),
            pid,
            master,
            io_closed,
            input_epoch: Mutex::new(group_input::Stamp::default()),
            writer: input,
            process,
            output,
            stream,
            producer,
            size: Mutex::new(dims),
        })
    }

    fn info(&self, id: String) -> SessionInfo {
        let (rows, cols) = *self.size.lock().unwrap();
        let (agent_name, agent_name_custom) = self.agent_name.lock().unwrap().clone();
        let buffer = self.output.0.lock().unwrap();
        let sizes = buffer.archive.as_ref().map(|a| a.sizes());
        SessionInfo {
            id,
            workspace: self.launch.workspace.clone(),
            profile_id: self.launch.profile_id.clone(),
            name: self.launch.name.clone(),
            agent_name,
            agent_name_custom,
            is_agent: self.launch.is_agent,
            coordination: self.launch.coordination.clone(),
            pid: self.pid,
            cwd: self.launch.cwd.clone(),
            rows,
            cols,
            exit_code: buffer.exit_code,
            eof: Some(buffer.eof),
            archive_bytes: sizes.map(|s| s.0),
            checkpoint_bytes: sizes.map(|s| s.1),
        }
    }
    fn terminate(&self) -> Result<()> {
        let mut process = self.process.lock().unwrap();
        // Inspect the owned session before the first potentially reaping
        // operation. A previous waiter may already hold a pinned job set.
        #[cfg(target_os = "linux")]
        let verified = process
            .cleanup
            .close(self.pid.and_then(|pid| pid.try_into().ok()))?;
        #[cfg(target_os = "linux")]
        if !verified {
            process.cleanup.reaped(); // from here on only the direct Child is safe
        }
        if process.child.try_wait()?.is_none() {
            process.child.kill()?;
            let deadline = std::time::Instant::now() + Duration::from_secs(2);
            while process.child.try_wait()?.is_none() {
                ensure!(
                    std::time::Instant::now() < deadline,
                    "terminal child did not exit after termination"
                );
                thread::sleep(Duration::from_millis(10));
            }
        }
        drop(process);
        #[cfg(target_os = "linux")]
        ensure!(
            verified,
            "session cleanup unverified: safe process handles unavailable; record retained"
        );
        // Even a confirmed child and a confirmed set of jobs do not imply
        // that the slave is closed. An unowned session or a late fork may
        // still hold it. Keep the record for retry; don't broaden the kill.
        let (buffer, _) = self
            .output
            .1
            .wait_timeout_while(
                self.output.0.lock().unwrap(),
                Duration::from_millis(700),
                |b| !b.eof,
            )
            .unwrap();
        ensure!(
            buffer.eof,
            "session cleanup unverified: PTY still open; record retained for retry"
        );
        Ok(())
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.terminate();
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HostInfo {
    pub pid: u32,
    pub generation: String,
    pub sessions: usize,
    pub shutting_down: bool,
    #[serde(default)]
    pub raw_protocol: u16,
    /// Only an explicit positive capability permits wake-enabled dispatch.
    #[serde(default)]
    pub agent_wake: bool,
    /// Older hosts can deliver direct reminders but cannot schedule @all turns.
    #[serde(default)]
    pub group_coordination: bool,
    #[serde(default)]
    pub guarded_input: bool,
    #[serde(default)]
    pub session_rename: bool,
}
#[test]
fn legacy_agent_wake_does_not_imply_group_coordination() {
    let host = Host::default();
    assert!(!host.status().group_coordination);
    host.set_agent_wake(true);
    assert!(host.status().group_coordination);
    let mut legacy = serde_json::to_value(host.status()).unwrap();
    legacy.as_object_mut().unwrap().remove("group_coordination");
    let info: HostInfo = serde_json::from_value(legacy).unwrap();
    assert!(info.agent_wake && !info.group_coordination);
}

struct Registry {
    shutting_down: bool,
    next: u64,
    revision: u64,
    sessions: BTreeMap<String, Arc<Session>>,
}

/// The registry owns the sessions, never the other way around. Publish
/// terminal transitions after dropping the output lock: admission acquires
/// registry before output. Do not wake subscribers on every output packet.
#[derive(Clone)]
struct LifecycleWatch {
    registry: std::sync::Weak<Mutex<Registry>>,
    changed: Arc<Condvar>,
    id: String,
}

impl LifecycleWatch {
    fn notify(&self) {
        if let Some(registry) = self.registry.upgrade() {
            let mut reg = registry.lock().unwrap();
            if reg.sessions.contains_key(&self.id) {
                reg.revision += 1;
                self.changed.notify_all();
            }
        }
    }
}

/// One host can own sessions for many workspaces. Dropping clients has no effect.
pub struct Host {
    live_limit: fn() -> Result<usize>,
    agent_wake: AtomicBool,
    generation: String,
    registry: Arc<Mutex<Registry>>,
    registry_changed: Arc<Condvar>,
    active_parsers: Arc<AtomicUsize>,
}
impl Default for Host {
    fn default() -> Self {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        Self {
            live_limit: || Ok(16),
            generation: format!("{:x}-{:x}", std::process::id(), stamp),
            agent_wake: AtomicBool::new(false),
            active_parsers: Arc::new(AtomicUsize::new(0)),
            registry_changed: Arc::new(Condvar::new()),
            registry: Arc::new(Mutex::new(Registry {
                shutting_down: false,
                next: 0,
                revision: 0,
                sessions: BTreeMap::new(),
            })),
        }
    }
}
impl Host {
    pub fn with_live_limit(read: fn() -> Result<usize>) -> Self {
        Self {
            live_limit: read,
            ..Self::default()
        }
    }

    pub fn set_agent_wake(&self, running: bool) {
        self.agent_wake.store(running, Ordering::Release);
    }

    pub fn status(&self) -> HostInfo {
        let reg = self.registry.lock().unwrap();
        let wake = self.agent_wake.load(Ordering::Acquire);
        HostInfo {
            pid: std::process::id(),
            generation: self.generation.clone(),
            sessions: reg.sessions.len(),
            shutting_down: reg.shutting_down,
            raw_protocol: 1,
            agent_wake: wake,
            group_coordination: wake,
            guarded_input: true,
            session_rename: true,
        }
    }
    pub fn request_shutdown(&self) -> Result<()> {
        let mut reg = self.registry.lock().unwrap();
        ensure!(
            reg.sessions.is_empty(),
            "runtime has retained sessions; terminate them explicitly first"
        );
        reg.shutting_down = true;
        self.registry_changed.notify_all();
        Ok(())
    }
    #[cfg(unix)]
    pub(crate) fn shutting_down(&self) -> bool {
        self.registry.lock().unwrap().shutting_down
    }
    fn session(&self, id: &str) -> Result<Arc<Session>> {
        self.registry
            .lock()
            .unwrap()
            .sessions
            .get(id)
            .cloned()
            .ok_or_else(|| anyhow!("unknown session"))
    }
    pub fn create(&self, mut launch: Launch) -> Result<SessionInfo> {
        // Read configuration outside the registry lock. Admission and insertion
        // share the lock, so concurrent clients cannot reserve the same slot.
        let limit = (self.live_limit)()?.clamp(1, MAX_LIVE_SESSIONS);
        let mut reg = self.registry.lock().unwrap();
        ensure!(!reg.shutting_down, "runtime is shutting down");
        let live = reg
            .sessions
            .values()
            .filter(|session| {
                let buffer = session.output.0.lock().unwrap();
                !(buffer.eof && buffer.exit_code.is_some())
            })
            .count();
        ensure!(live < limit, "runtime live session limit reached ({limit})");
        ensure!(
            reg.sessions.len() < MAX_RETAINED_SESSIONS,
            "runtime retained session limit reached (80); close exited session archives to free space"
        );
        if let Some(coordination) = &mut launch.coordination {
            ensure!(
                launch.is_agent && launch.workspace.is_some(),
                "coordination requires an Agent workspace"
            );
            match coordination {
                Coordination::Controller { group } => {
                    ensure!(
                        !group.is_empty()
                            && group.chars().count() <= 80
                            && !group.chars().any(char::is_control),
                        "invalid controller group"
                    );
                }
                Coordination::Child {
                    parent,
                    controller,
                    group,
                } => {
                    let owner = reg
                        .sessions
                        .get(parent)
                        .ok_or_else(|| anyhow!("unknown parent session"))?;
                    ensure!(
                        owner.launch.is_agent
                            && owner.launch.workspace == launch.workspace
                            && owner.output.0.lock().unwrap().exit_code.is_none(),
                        "parent must be a live Agent in the same workspace"
                    );
                    match &owner.launch.coordination {
                        Some(Coordination::Controller { group: name }) => {
                            *controller = parent.clone();
                            *group = name.clone();
                        }
                        Some(Coordination::Child {
                            controller: root,
                            group: name,
                            ..
                        }) => {
                            *controller = root.clone();
                            *group = name.clone();
                        }
                        // An ordinary Agent becomes the root of its own tree only through
                        // its children. Its launch metadata, identity and environment
                        // stay unchanged (no Controller role is granted).
                        None => {
                            *controller = parent.clone();
                            *group = ordinary_group_label(owner.launch.name.as_deref());
                        }
                    }
                }
            }
        }
        if launch.is_agent {
            if let Some(raw) = launch.agent_name.take() {
                let valid = agent_name::validate(&raw).map_err(anyhow::Error::msg)?;
                launch.agent_name = Some(valid);
            } else {
                let used: Vec<String> = reg
                    .sessions
                    .values()
                    .filter(|s| {
                        s.launch.is_agent
                            && s.launch.workspace == launch.workspace
                            && s.output.0.lock().unwrap().exit_code.is_none()
                    })
                    .filter_map(|s| s.agent_name.lock().unwrap().0.clone())
                    .collect();
                let allocated = agent_name::allocate(used.iter().map(String::as_str));
                launch.agent_name = Some(allocated);
                launch.agent_name_custom = false;
            }
        } else if let Some(raw) = launch.agent_name.take() {
            let valid = agent_name::validate(&raw).map_err(anyhow::Error::msg)?;
            launch.agent_name = Some(valid);
        }
        let next = reg.next + 1;
        let id = format!("{}-{}", self.generation, next);
        let changed = LifecycleWatch {
            registry: Arc::downgrade(&self.registry),
            changed: self.registry_changed.clone(),
            id: id.clone(),
        };
        let session = Arc::new(Session::start(
            launch,
            self.active_parsers.clone(),
            &id,
            changed,
        )?);
        reg.next = next;
        let info = session.info(id.clone());
        reg.sessions.insert(id, session);
        reg.revision += 1;
        self.registry_changed.notify_all();
        Ok(info)
    }
    /// Wait for membership and lifecycle changes; no per-session scans on idle timeout.
    pub fn registry_snapshot(
        &self,
        after: Option<RegistryCursor>,
        wait_ms: u64,
    ) -> RegistrySnapshot {
        let reg = self.registry.lock().unwrap();
        let (reg, _) = self
            .registry_changed
            .wait_timeout_while(reg, Duration::from_millis(wait_ms.min(20_000)), |r| {
                !r.shutting_down
                    && after.as_ref().is_some_and(|c| {
                        c.generation == self.generation && c.revision == r.revision
                    })
            })
            .unwrap();
        let revision = reg.revision;
        let cursor = RegistryCursor {
            generation: self.generation.clone(),
            revision,
        };
        let sessions: Vec<_> = if after.as_ref() == Some(&cursor) {
            Vec::new()
        } else {
            reg.sessions
                .iter()
                .map(|(id, session)| (id.clone(), session.clone()))
                .collect()
        };
        drop(reg);
        RegistrySnapshot {
            cursor,
            sessions: sessions.into_iter().map(|(id, s)| s.info(id)).collect(),
        }
    }

    pub fn rename(&self, id: &str, name: Option<String>, custom: bool) -> Result<()> {
        let validated = match name {
            Some(raw) => Some(agent_name::validate(&raw).map_err(anyhow::Error::msg)?),
            None => None,
        };
        let mut reg = self.registry.lock().unwrap();
        let session = reg
            .sessions
            .get(id)
            .ok_or_else(|| anyhow!("unknown session"))?;
        let mut guard = session.agent_name.lock().unwrap();
        if *guard != (validated.clone(), custom) {
            *guard = (validated, custom);
            drop(guard);
            reg.revision += 1;
            self.registry_changed.notify_all();
        }
        Ok(())
    }

    pub fn list(&self) -> Vec<SessionInfo> {
        let sessions: Vec<_> = self
            .registry
            .lock()
            .unwrap()
            .sessions
            .iter()
            .map(|(id, session)| (id.clone(), session.clone()))
            .collect();
        // An expensive per-session observation must not hold the registry lock.
        sessions
            .into_iter()
            .map(|(id, session)| session.info(id))
            .collect()
    }
    /// Read before sampling a frame. Any intervening input invalidates the sample.
    pub fn input_epoch(&self, id: &str) -> Result<u64> {
        Ok(self.session(id)?.input_epoch.lock().unwrap().epoch)
    }

    /// Additional proof for a hidden-caret Droid composer. This is not a replacement
    /// for input_if_unchanged: the final enqueue must still check both revisions.
    pub fn droid_input_evidence(
        &self,
        id: &str,
        epoch: u64,
        revision: u64,
        placeholder: bool,
    ) -> Result<bool> {
        let session = self.session(id)?;
        if session.launch.profile_id.as_deref() != Some("agent:droid") {
            return Ok(false);
        }
        let current = session.input_epoch.lock().unwrap();
        if current.epoch != epoch {
            return Ok(false);
        }
        let buffer = session.output.0.lock().unwrap();
        Ok(!buffer.eof
            && buffer.exit_code.is_none()
            && buffer.terminal.as_ref().is_some_and(|t| {
                let (status, working) = t.wake_status();
                t.revision() == revision
                    && current.permits(
                        placeholder,
                        revision,
                        buffer.end,
                        status,
                        working,
                        t.wake_scope(),
                    )
            }))
    }

    /// Check both input and terminal revisions under the same locks as enqueue.
    pub fn input_if_unchanged(
        &self,
        id: &str,
        epoch: u64,
        revision: u64,
        data: &[u8],
    ) -> Result<bool> {
        ensure!(data.len() <= MAX_DATA, "input too large");
        let session = self.session(id)?;
        let mut current = session.input_epoch.lock().unwrap();
        let buffer = session.output.0.lock().unwrap();
        if current.epoch != epoch
            || buffer.eof
            || buffer.exit_code.is_some()
            || session.io_closed.load(Ordering::Acquire)
            || buffer.terminal.as_ref().map(|t| t.revision()) != Some(revision)
        {
            return Ok(false);
        }
        session
            .writer
            .try_send(InputPacket::Bytes(data.to_vec()))
            .map_err(|e| anyhow!("PTY input queue: {e}"))?;
        current.epoch += 1;
        current.mark = group_input::Action::from_input(session.launch.profile_id.as_deref(), data)
            .and_then(|action| buffer.terminal.as_ref().and_then(|t| action.observed(t)));
        Ok(true)
    }

    pub fn input(&self, id: &str, data: &[u8]) -> Result<()> {
        ensure!(data.len() <= MAX_DATA, "input too large");
        let session = self.session(id)?;
        ensure!(
            !session.io_closed.load(Ordering::Acquire),
            "PTY output closed"
        );
        let mut epoch = session.input_epoch.lock().unwrap();
        epoch.epoch += 1;
        epoch.mark = None;
        let output = (session.launch.profile_id.as_deref() == Some("agent:droid"))
            .then(|| session.output.0.lock().unwrap());
        session
            .writer
            .try_send(InputPacket::Bytes(data.to_vec()))
            .map_err(|e| anyhow!("PTY input queue: {e}"))?;
        epoch.mark = output
            .as_deref()
            .and_then(|buffer| group_input::Mark::after_input(buffer, Some(data)));
        Ok(())
    }
    pub fn image_path(
        &self,
        id: &str,
        owner: image_attachment::ImageOwner,
        path: PathBuf,
    ) -> Result<bool> {
        let session = self.session(id)?;
        if session.io_closed.load(Ordering::Acquire)
            || !session.launch.is_agent
            || image_attachment::current_launched_codex(session.image_executable, session.pid)
                != Some(owner)
            || !image_attachment::validate_staged(owner, &path)
        {
            return Ok(false);
        }
        let mut epoch = session.input_epoch.lock().unwrap();
        let (ack, rx) = mpsc::sync_channel(1);
        let deadline = std::time::Instant::now() + Duration::from_millis(700);
        session
            .writer
            .try_send(InputPacket::ImagePath {
                owner,
                path,
                deadline,
                ack,
            })
            .map_err(|e| anyhow!("PTY attachment queue: {e}"))?;
        let ok = rx.recv_timeout(Duration::from_millis(950)).unwrap_or(false);
        if ok {
            epoch.epoch += 1;
            epoch.mark = None;
        }
        Ok(ok)
    }
    pub fn mouse_input(&self, id: &str, owner: i32, data: &[u8]) -> Result<()> {
        ensure!(data.len() <= MAX_DATA, "input too large");
        let session = self.session(id)?;
        let current = session
            .master
            .lock()
            .unwrap()
            .as_deref()
            .and_then(foreground);
        if current == Some(owner) {
            let mut epoch = session.input_epoch.lock().unwrap();
            epoch.epoch += 1;
            epoch.mark = None;
            let output = (session.launch.profile_id.as_deref() == Some("agent:droid"))
                .then(|| session.output.0.lock().unwrap());
            session
                .writer
                .try_send(InputPacket::Mouse {
                    bytes: data.to_vec(),
                    owner,
                })
                .map_err(|e| anyhow!("PTY mouse input queue: {e}"))?;
            epoch.mark = output
                .as_deref()
                .and_then(|buffer| group_input::Mark::after_input(buffer, None));
        }
        Ok(())
    }
    pub fn resize(&self, id: &str, rows: u16, cols: u16) -> Result<()> {
        let session = self.session(id)?;
        let mut dims = session.size.lock().unwrap();
        let producer = session.producer.lock().unwrap();
        if *dims == (rows, cols) {
            return Ok(());
        }
        session
            .master
            .lock()
            .unwrap()
            .as_ref()
            .ok_or_else(|| anyhow!("PTY output closed"))?
            .resize(size(rows, cols)?)?;
        producer.publish(raw::Event::Resize { rows, cols })?;
        *dims = (rows, cols);
        Ok(())
    }
    /// Exact emulator state and the last event applied to it. The raw stream
    /// may already be ahead; a consumer starts at this cursor, not at log end.
    pub fn checkpoint(&self, id: &str) -> Result<(CheckpointInfo, Vec<u8>)> {
        let session = self.session(id)?;
        let buffer = session.output.0.lock().unwrap();
        if let Some(archive) = buffer.archive.clone() {
            drop(buffer);
            return Ok((archive.info.clone(), archive.decode()?));
        }
        let (mut info, snapshot) = buffer
            .terminal
            .as_ref()
            .ok_or_else(|| anyhow!("terminal state unavailable"))?
            .capture_checkpoint(buffer.parsed, buffer.eof);
        info.program_status = info.program_status.at_end(buffer.exit_code.is_some());
        drop(buffer);
        Ok((info, snapshot.encode()?))
    }
    pub fn raw_read(&self, id: &str, after: u64, wait_ms: u64) -> Result<(StreamInfo, Vec<u8>)> {
        self.session(id)?.stream.read(after, wait_ms)
    }
    pub fn read(&self, id: &str, after: u64, wait_ms: u64) -> Result<(OutputInfo, Vec<u8>)> {
        let session = self.session(id)?;
        let (mut info, data) = session.stream.read_bytes(after, wait_ms)?;
        info.exit_code = session.output.0.lock().unwrap().exit_code;
        Ok((info, data))
    }
    /// Obtain one page of the authoritative terminal view. Never replay raw output
    /// into a new emulator after the host has discarded old bytes.
    pub fn view(&self, id: &str, request: ViewRequest) -> Result<(ViewInfo, Vec<u8>)> {
        let session = self.session(id)?;
        let mut buffer = session.output.0.lock().unwrap();
        let cursor = buffer.end;
        buffer.observe(|terminal| terminal.view(request, cursor))
    }
    /// Wait for a terminal revision without polling, then capture one coherent
    /// binary frame. Other sessions and the socket writer are independent.
    pub fn frame(&self, id: &str, request: FrameRequest) -> Result<(FrameInfo, Vec<u8>)> {
        let session = self.session(id)?;
        let (lock, ready) = &*session.output;
        let buffer = lock.lock().unwrap();
        let (mut buffer, _) = ready
            .wait_timeout_while(
                buffer,
                Duration::from_millis(request.wait_ms.min(1000)),
                |b| {
                    !b.eof
                        && b.exit_code.is_none()
                        && request.after_revision == b.terminal.as_ref().map(|t| t.revision())
                },
            )
            .unwrap();
        let (cursor, eof, exit_code) = (buffer.end, buffer.eof, buffer.exit_code);
        buffer.observe(|terminal| terminal.frame(request, cursor, eof, exit_code))
    }
    pub fn display(&self, id: &str, request: DisplayRequest) -> Result<(DisplayInfo, Vec<u8>)> {
        let session = self.session(id)?;
        let (lock, ready) = &*session.output;
        let buffer = lock.lock().unwrap();
        let (mut buffer, _) = ready
            .wait_timeout_while(
                buffer,
                Duration::from_millis(request.frame.wait_ms.min(1000)),
                |b| {
                    !b.eof
                        && b.exit_code.is_none()
                        && request.frame.after_revision == b.terminal.as_ref().map(|t| t.revision())
                },
            )
            .unwrap();
        let (cursor, eof, exit_code) = (buffer.end, buffer.eof, buffer.exit_code);
        buffer.observe(|terminal| terminal.display(request, cursor, eof, exit_code))
    }
    pub fn terminate(&self, id: &str) -> Result<()> {
        let session = self.session(id)?;
        session.terminate()?;
        let mut reg = self.registry.lock().unwrap();
        if reg.sessions.remove(id).is_some() {
            reg.revision += 1;
            self.registry_changed.notify_all();
        }
        Ok(())
    }
}

#[cfg(unix)]
pub mod client;
#[cfg(unix)]
pub mod launcher;
#[cfg(unix)]
pub mod unix;

#[cfg(all(test, target_os = "linux"))]
mod cleanup_tests {
    use super::*;

    #[test]
    fn unavailable_handles_do_not_claim_success_or_erase_the_session() {
        let host = Host::default();
        let info = host
            .create(Launch {
                program: "/bin/sh".into(),
                args: vec!["-c".into(), "read -r go".into()],
                env: None,
                workspace: None,
                profile_id: None,
                name: None,
                agent_name: None,
                agent_name_custom: false,
                is_agent: false,
                coordination: None,
                cwd: std::env::temp_dir(),
                rows: 8,
                cols: 40,
            })
            .unwrap();
        let session = host.session(&info.id).unwrap();
        session.process.lock().unwrap().cleanup = process_cleanup::Cleanup::Unverified;
        assert!(host
            .terminate(&info.id)
            .unwrap_err()
            .to_string()
            .contains("unverified"));
        assert_eq!(host.list()[0].id, info.id);
        assert!(host.request_shutdown().is_err());
        assert!(host.terminate(&info.id).is_err());
    }
}
