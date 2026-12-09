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

mod display;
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
pub use state::{decode_frame, Cell, FrameInfo, FrameRequest, Row, ViewInfo, ViewRequest};

// Active parsers/PTYs and compressed archives have different costs.
const MAX_LIVE_SESSIONS: usize = 16;
const MAX_RETAINED_SESSIONS: usize = 80;
pub const MAX_DATA: usize = 64 * 1024;
// (1000 retained + 512 visible) x 512 cells, up to 32 bytes per cell.
pub const MAX_FRAME: usize = 32 * 1024 * 1024;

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
    #[serde(default)]
    pub is_agent: bool,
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
    #[serde(default)]
    pub is_agent: bool,
    pub pid: Option<u32>,
    pub cwd: PathBuf,
    pub rows: u16,
    pub cols: u16,
    pub exit_code: Option<u32>,
    #[serde(default)]
    pub archive_bytes: Option<usize>,
    #[serde(default)]
    pub checkpoint_bytes: Option<usize>,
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
type Process = Arc<Mutex<Box<dyn Child + Send + Sync>>>;
pub(crate) enum InputPacket {
    Bytes(Vec<u8>),
    Mouse { bytes: Vec<u8>, owner: i32 },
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
    pid: Option<u32>,
    master: Arc<Mutex<Option<Box<dyn MasterPty + Send>>>>,
    io_closed: Arc<AtomicBool>,
    writer: SyncSender<InputPacket>,
    process: Process,
    output: Output,
    stream: Arc<raw::Stream>,
    producer: Arc<Mutex<raw::Producer>>,
    size: Mutex<(u16, u16)>,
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
    fn start(mut launch: Launch, active: Arc<AtomicUsize>) -> Result<Self> {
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
        if let Some(env) = launch.env.take() {
            command.env_clear();
            for (key, value) in env {
                command.env(key, value);
            }
        }
        command.env("TERM", "xterm-256color");
        let child = pair.slave.spawn_command(command)?;
        drop(pair.slave);
        let pid = child.process_id();
        let process = Arc::new(Mutex::new(child));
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
        thread::spawn(move || {
            while let Ok(packet) = pending.recv() {
                if write_closed.load(Ordering::Acquire) {
                    break;
                }
                let bytes = match packet {
                    InputPacket::Shutdown => break,
                    InputPacket::Bytes(bytes) => bytes,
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
                    let result = wait_process.lock().unwrap().try_wait();
                    if let Ok(Some(status)) = result {
                        wait_output.0.lock().unwrap().exit_code = Some(status.exit_code());
                        wait_output.1.notify_all();
                        return;
                    }
                }
            }
            loop {
                let result = wait_process.lock().unwrap().try_wait();
                match result {
                    Ok(Some(status)) => {
                        wait_output.0.lock().unwrap().exit_code = Some(status.exit_code());
                        wait_output.1.notify_all();
                        break;
                    }
                    Ok(None) => thread::sleep(Duration::from_millis(250)),
                    Err(_) => break,
                }
            }
        });
        let dims = (launch.rows, launch.cols);
        Ok(Self {
            launch,
            pid,
            master,
            io_closed,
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
        let buffer = self.output.0.lock().unwrap();
        let sizes = buffer.archive.as_ref().map(|a| a.sizes());
        SessionInfo {
            id,
            workspace: self.launch.workspace.clone(),
            profile_id: self.launch.profile_id.clone(),
            name: self.launch.name.clone(),
            is_agent: self.launch.is_agent,
            pid: self.pid,
            cwd: self.launch.cwd.clone(),
            rows,
            cols,
            exit_code: buffer.exit_code,
            archive_bytes: sizes.map(|s| s.0),
            checkpoint_bytes: sizes.map(|s| s.1),
        }
    }
    fn terminate(&self) -> Result<()> {
        let mut child = self.process.lock().unwrap();
        if child.try_wait()?.is_none() {
            #[cfg(target_os = "linux")]
            if let Some(pid) = self.pid.and_then(|pid| i32::try_from(pid).ok()) {
                // The wait lock pins the unreaped session leader throughout
                // the scan; never use its numeric session ID after reaping.
                process_cleanup::terminate(pid)?;
            }
            if child.try_wait()?.is_none() {
                child.kill()?;
            }
        }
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
}
struct Registry {
    shutting_down: bool,
    next: u64,
    sessions: BTreeMap<String, Arc<Session>>,
}

/// One host can own sessions for many workspaces. Dropping clients has no effect.
pub struct Host {
    generation: String,
    registry: Mutex<Registry>,
    active_parsers: Arc<AtomicUsize>,
}
impl Default for Host {
    fn default() -> Self {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        Self {
            generation: format!("{:x}-{:x}", std::process::id(), stamp),
            active_parsers: Arc::new(AtomicUsize::new(0)),
            registry: Mutex::new(Registry {
                shutting_down: false,
                next: 0,
                sessions: BTreeMap::new(),
            }),
        }
    }
}
impl Host {
    pub fn status(&self) -> HostInfo {
        let reg = self.registry.lock().unwrap();
        HostInfo {
            pid: std::process::id(),
            generation: self.generation.clone(),
            sessions: reg.sessions.len(),
            shutting_down: reg.shutting_down,
            raw_protocol: 1,
        }
    }
    pub fn request_shutdown(&self) -> Result<()> {
        let mut reg = self.registry.lock().unwrap();
        ensure!(
            reg.sessions.is_empty(),
            "runtime has retained sessions; terminate them explicitly first"
        );
        reg.shutting_down = true;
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
    pub fn create(&self, launch: Launch) -> Result<SessionInfo> {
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
        ensure!(
            live < MAX_LIVE_SESSIONS,
            "runtime live session limit reached (16)"
        );
        ensure!(reg.sessions.len() < MAX_RETAINED_SESSIONS, "runtime retained session limit reached (80); close exited session archives to free space");
        let session = Arc::new(Session::start(launch, self.active_parsers.clone())?);
        reg.next += 1;
        let id = format!("{}-{}", self.generation, reg.next);
        let info = session.info(id.clone());
        reg.sessions.insert(id, session);
        Ok(info)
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
    pub fn input(&self, id: &str, data: &[u8]) -> Result<()> {
        ensure!(data.len() <= MAX_DATA, "input too large");
        let session = self.session(id)?;
        ensure!(
            !session.io_closed.load(Ordering::Acquire),
            "PTY output closed"
        );
        session
            .writer
            .try_send(InputPacket::Bytes(data.to_vec()))
            .map_err(|e| anyhow!("PTY input queue: {e}"))?;
        Ok(())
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
            session
                .writer
                .try_send(InputPacket::Mouse {
                    bytes: data.to_vec(),
                    owner,
                })
                .map_err(|e| anyhow!("PTY mouse input queue: {e}"))?;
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
        let (info, snapshot) = buffer
            .terminal
            .as_ref()
            .ok_or_else(|| anyhow!("terminal state unavailable"))?
            .capture_checkpoint(buffer.parsed, buffer.eof);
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
        self.registry.lock().unwrap().sessions.remove(id);
        Ok(())
    }
}

#[cfg(unix)]
pub mod client;
#[cfg(unix)]
pub mod launcher;
#[cfg(unix)]
pub mod unix;
