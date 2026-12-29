//! Persistent backend: exact checkpoint then original PTY bytes; local VT parser renders.
use super::*;
use anyhow::{Context, Result};
use forge_runtime::{
    client::{Attachment, SessionClient},
    launcher::Endpoint,
    CheckpointInfo, Launch, SessionInfo, StreamKind,
};
use std::collections::VecDeque;

fn endpoint() -> Result<Endpoint> {
    Endpoint::new(&forge_config::user_directory().context("Forge home unavailable")?)
}

pub(super) fn list() -> Result<Vec<SessionInfo>> {
    let endpoint = endpoint()?;
    if endpoint.connect_existing()?.is_none() {
        return Ok(Vec::new());
    }
    SessionClient::list(&endpoint.socket())
        .context("Runtime communication failed; run forge runtime status or forge runtime restart")
}

pub(super) fn terminate_retained(id: &str) -> Result<()> {
    SessionClient::connect(&endpoint()?.socket(), id)?.terminate()
}

pub(super) fn rename(id: &str, name: Option<String>, custom: bool) -> Result<()> {
    let endpoint = endpoint()?;
    if endpoint.connect_existing()?.is_none() {
        return Ok(());
    }
    SessionClient::rename(&endpoint.socket(), id, name, custom)
}

#[derive(Clone)]
pub(super) struct Handle {
    shared: Arc<Shared>,
}
struct Shared {
    socket: PathBuf,
    id: String,
    pid: Option<u32>,
    _attachment: Attachment,
    stopped: AtomicBool,
    disconnected: AtomicBool,
    control: (Mutex<Queue>, Condvar),
}
enum Control {
    Input(Vec<u8>),
    Mouse(i32, Vec<u8>),
    Image {
        owner: forge_runtime::image_attachment::ImageOwner,
        staged: forge_runtime::image_attachment::StagedImage,
        focus: Arc<AtomicU64>,
        epoch: u64,
        deadline: std::time::Instant,
        ack: std::sync::mpsc::SyncSender<std::io::Result<()>>,
    },
    Resize(u16, u16),
}
impl Control {
    fn bytes(&self) -> usize {
        match self {
            Self::Input(b) | Self::Mouse(_, b) => b.len(),
            Self::Resize(..) | Self::Image { .. } => 0,
        }
    }
}
#[derive(Default)]
struct Queue {
    events: VecDeque<Control>,
    bytes: usize,
}
impl Handle {
    pub fn id(&self) -> &str {
        &self.shared.id
    }
    pub fn pid(&self) -> Option<u32> {
        self.shared.pid
    }
    pub fn disconnected(&self) -> bool {
        self.shared.disconnected.load(Ordering::Acquire)
    }
    pub fn detach(&self) {
        // Pair the state transition with the condition variable's mutex:
        // a worker cannot miss the stop notification between check and wait.
        let _queue = self.shared.control.0.lock().unwrap();
        self.shared.stopped.store(true, Ordering::Release);
        self.shared.control.1.notify_all();
    }
    fn enqueue(&self, event: Control) -> std::io::Result<()> {
        let mut queue = self
            .shared
            .control
            .0
            .lock()
            .map_err(|_| std::io::Error::other("runtime queue poisoned"))?;
        if self.shared.stopped.load(Ordering::Acquire) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "terminal detached",
            ));
        }
        if matches!(event, Control::Resize(..))
            && matches!(queue.events.back(), Some(Control::Resize(..)))
        {
            queue.events.pop_back();
        }
        if queue.events.len() >= 256 || queue.bytes.saturating_add(event.bytes()) > 8 * 1024 * 1024
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WouldBlock,
                "runtime input queue full",
            ));
        }
        queue.bytes += event.bytes();
        queue.events.push_back(event);
        self.shared.control.1.notify_one();
        Ok(())
    }
    pub fn input(&self, data: &[u8]) -> std::io::Result<()> {
        self.enqueue(Control::Input(data.to_vec()))
    }
    pub fn image(
        &self,
        owner: forge_runtime::image_attachment::ImageOwner,
        staged: forge_runtime::image_attachment::StagedImage,
        focus: Arc<AtomicU64>,
        epoch: u64,
    ) -> std::io::Result<()> {
        let (ack, rx) = std::sync::mpsc::sync_channel(1);
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(700);
        self.enqueue(Control::Image {
            owner,
            staged,
            focus,
            epoch,
            deadline,
            ack,
        })?;
        rx.recv_timeout(std::time::Duration::from_secs(2))
            .map_err(|_| {
                std::io::Error::other(
                    "Attachment acknowledgement unavailable; do not retry automatically",
                )
            })?
    }
    pub fn mouse(&self, owner: i32, data: &[u8]) -> std::io::Result<()> {
        self.enqueue(Control::Mouse(owner, data.to_vec()))
    }
    pub fn resize(&self, size: PtySize) -> Result<()> {
        anyhow::ensure!(
            (1..=512).contains(&size.rows) && (1..=512).contains(&size.cols),
            "unsupported terminal size"
        );
        self.enqueue(Control::Resize(size.rows, size.cols))?;
        Ok(())
    }
    pub fn terminate(&self, ended: bool) -> Result<()> {
        // An external runtime terminate can remove the registry entry before
        // the user closes the remaining tab. Never stop a still-live process
        // solely because its output stream reached EOF.
        if ended {
            let sessions = SessionClient::list(&self.shared.socket)?;
            let Some(info) = sessions.iter().find(|info| info.id == self.id()) else {
                self.detach();
                return Ok(());
            };
            anyhow::ensure!(info.exit_code.is_some(), "session has not exited yet");
        }
        SessionClient::connect(&self.shared.socket, self.id())?.terminate()?;
        self.detach();
        Ok(())
    }
}
fn restore_parser(
    info: &CheckpointInfo,
    bytes: &[u8],
    pending: Arc<Mutex<Option<Vec<u8>>>>,
    title: Arc<Mutex<TabTitle>>,
) -> Result<TerminalParser> {
    let callbacks = TerminalCallbacks {
        // Only the daemon answers terminal queries. Live OSC clipboard
        // notifications belong to the attached frontend, never the checkpoint.
        reply_writer: std::sync::Weak::new(),
        pending,
        title: title.clone(),
        discarded_rows: i64::try_from(info.discarded_rows)?,
        reported_cwd: info.cwd_report.as_deref().and_then(cwd::parse_local_report),
        program_status: info.program_status,
        clipboard: Default::default(),
        colors: info.colors.clone(),
        inline_images: Default::default(),
    };
    let parser = vt100::Parser::import_snapshot(bytes, callbacks)?;
    let mut tab = title
        .lock()
        .map_err(|_| anyhow::anyhow!("terminal title poisoned"))?;
    tab.value = info.title.clone();
    tab.dirty = true;
    Ok(parser)
}
fn mark_disconnected(
    handle: &Handle,
    revision: &Arc<AtomicU64>,
    notify: &Arc<tokio::sync::Notify>,
) {
    if !handle.shared.stopped.load(Ordering::Acquire) {
        handle.shared.disconnected.store(true, Ordering::Release);
        handle.detach();
        revision.fetch_add(1, Ordering::Release);
        notify.notify_one();
    }
}

// Pass through the existing persistent-terminal launch boundary without bundling unrelated fields.
#[allow(clippy::too_many_arguments)]
pub(super) fn start(
    cwd: &Path,
    width: u16,
    height: u16,
    notify: Arc<tokio::sync::Notify>,
    profile: Option<&shell::ShellProfile>,
    workspace: &Path,
    agent_name: Option<String>,
    agent_name_custom: bool,
) -> Result<EmbeddedTerminal> {
    let endpoint = endpoint()?;
    let mut connection = endpoint.connect_or_start(&std::env::current_exe()?)?;
    anyhow::ensure!(
        forge_runtime::launcher::ping(&mut connection)?.raw_protocol == 1,
        "running Forge runtime does not support raw checkpoints; stop it when its sessions are closed"
    );
    drop(connection);
    let socket = endpoint.socket();
    let mut cmd = if let Some(profile) = profile {
        profile.builder(cwd)
    } else {
        let mut cmd = interactive_shell();
        cmd.cwd(cwd);
        cmd
    };
    cmd.env("TERM", "xterm-256color");
    let argv = cmd.get_argv();
    let program = if argv.is_empty() {
        cmd.get_shell()
    } else {
        argv[0]
            .to_str()
            .context("non-UTF8 terminal executable")?
            .to_owned()
    };
    let args = argv
        .iter()
        .skip(1)
        .map(|a| {
            a.to_str()
                .context("non-UTF8 terminal argument")
                .map(str::to_owned)
        })
        .collect::<Result<Vec<_>>>()?;
    let directory = cmd
        .get_cwd()
        .map(PathBuf::from)
        .unwrap_or_else(|| cwd.to_path_buf());
    let name = profile.map(|p| p.name.clone()).unwrap_or_else(|| {
        directory
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Shell".into())
    });
    let info = SessionClient::create(
        &socket,
        Launch {
            program,
            args,
            env: Some(
                cmd.iter_full_env_as_str()
                    .map(|(k, v)| (k.to_owned(), v.to_owned()))
                    .collect(),
            ),
            cwd: directory,
            workspace: Some(workspace.to_path_buf()),
            profile_id: profile.map(|p| p.id.clone()),
            name: Some(name),
            agent_name,
            agent_name_custom,
            is_agent: profile.is_some_and(|p| p.is_agent),
            coordination: profile
                .and_then(|p| p.env.get("FORGE_GROUP_NAME"))
                .map(|group| forge_runtime::Coordination::Controller {
                    group: group.clone(),
                }),
            rows: height.max(1),
            cols: width.max(1),
        },
    )?;
    match attach_at(&socket, info.clone(), notify) {
        Ok(term) => Ok(term),
        Err(error) => {
            // The session has a stable ID and can be found through the registry.
            // Do not automatically repeat or kill a successful launch.
            Err(error.context(format!(
                "created runtime session {}; attachment failed",
                info.id
            )))
        }
    }
}

pub(super) fn attach(
    info: SessionInfo,
    notify: Arc<tokio::sync::Notify>,
) -> Result<EmbeddedTerminal> {
    attach_at(&endpoint()?.socket(), info, notify)
}

fn attach_at(
    socket: &Path,
    info: SessionInfo,
    notify: Arc<tokio::sync::Notify>,
) -> Result<EmbeddedTerminal> {
    let attachment = Attachment::claim(socket, &info.id)?;
    let mut client = SessionClient::connect(socket, &info.id)?;
    let (checkpoint, bytes) = client.checkpoint()?;
    let pending_clipboard = Arc::new(Mutex::new(None));
    let tab_title = Arc::new(Mutex::new(TabTitle::default()));
    let initial = restore_parser(
        &checkpoint,
        &bytes,
        pending_clipboard.clone(),
        tab_title.clone(),
    )?;
    let (rows, cols) = initial.screen().size();
    let (rows, cols) = (rows.get(), cols.get());
    let protocol = Arc::new(Mutex::new(checkpoint.protocol.clone()));
    let gate = FrameGate::restore(checkpoint.gate);
    let sync_update = Arc::new(AtomicBool::new(gate.active));
    let sync_state = Arc::new((
        Mutex::new(SyncMonitor {
            gate,
            closed: false,
        }),
        Condvar::new(),
    ));
    let ended = Arc::new(AtomicBool::new(checkpoint.eof));
    let revision = Arc::new(AtomicU64::new(1));
    let parser_revision = Arc::new(AtomicU64::new(1));
    let parser = Arc::new(Mutex::new(initial));
    let handle = Handle {
        shared: Arc::new(Shared {
            socket: socket.to_path_buf(),
            id: info.id.clone(),
            pid: info.pid,
            _attachment: attachment,
            stopped: AtomicBool::new(false),
            disconnected: AtomicBool::new(false),
            control: (Mutex::new(Queue::default()), Condvar::new()),
        }),
    };
    // One persistent ordered control connection, independent of output.
    let ctl = handle.clone();
    let ctl_revision = revision.clone();
    let ctl_notify = notify.clone();
    std::thread::Builder::new()
        .name("forge-runtime-control".into())
        .spawn(move || {
            loop {
                let event = {
                    let (lock, ready) = &ctl.shared.control;
                    let queue = lock.lock().unwrap();
                    let mut queue = ready
                        .wait_while(queue, |q| {
                            q.events.is_empty() && !ctl.shared.stopped.load(Ordering::Acquire)
                        })
                        .unwrap();
                    if ctl.shared.stopped.load(Ordering::Acquire) {
                        break;
                    }
                    let event = queue.events.pop_front().unwrap();
                    queue.bytes -= event.bytes();
                    event
                };
                let result = match event {
                    Control::Image {
                        owner,
                        staged,
                        focus,
                        epoch,
                        deadline,
                        ack,
                    } => {
                        let result = if std::time::Instant::now() >= deadline
                            || focus.load(Ordering::Acquire) != epoch
                        {
                            Err(std::io::Error::other("Attachment target changed"))
                        } else {
                            // A dedicated connection lets an older daemon reject this optional
                            // operation without disconnecting the ordinary keyboard stream.
                            let delivered = SessionClient::connect(&ctl.shared.socket, ctl.id())
                                .and_then(|mut c| c.image_path(owner, staged.path()));
                            if matches!(delivered, Ok(true)) {
                                let _ = staged.keep();
                                Ok(())
                            } else {
                                Err(std::io::Error::other(
                                    "Active runtime did not accept the image path",
                                ))
                            }
                        };
                        let _ = ack.send(result);
                        continue;
                    }
                    Control::Input(bytes) => client.input(&bytes),
                    Control::Mouse(owner, bytes) => client.mouse_input(owner, &bytes),
                    Control::Resize(rows, cols) => client.resize(rows, cols),
                };
                if result.is_err() {
                    mark_disconnected(&ctl, &ctl_revision, &ctl_notify);
                    break;
                }
            }
        })?;
    let read_parser = parser.clone();
    let read_protocol = protocol.clone();
    let read_title = tab_title.clone();
    let read_revision = revision.clone();
    let read_parser_revision = parser_revision.clone();
    let read_ended = ended.clone();
    let read_handle = handle.clone();
    let read_notify = notify.clone();
    let read_sync_update = sync_update.clone();
    let read_sync_state = sync_state.clone();
    let read_clipboard = pending_clipboard.clone();
    let trace =
        trace::Trace::open_for(info.profile_id.as_deref(), info.name.as_deref(), cols, rows);
    let read_trace = trace.clone();
    if sync_update.load(Ordering::Acquire) {
        spawn_sync_watchdog(
            sync_state.clone(),
            sync_update.clone(),
            revision.clone(),
            notify.clone(),
        );
    }
    let initial_watchdog = sync_update.load(Ordering::Acquire);
    std::thread::Builder::new()
        .name("forge-runtime-raw".into())
        .spawn(move || {
            let mut after = checkpoint.next;
            let mut eof = checkpoint.eof;
            let mut watchdog = initial_watchdog;
            let result = (|| -> Result<()> {
                let mut stream = SessionClient::follow(
                    &read_handle.shared.socket,
                    read_handle.id().to_owned(),
                    after,
                )?;
                while !read_handle.shared.stopped.load(Ordering::Acquire) && !eof {
                    let (packet, bytes) = stream.next_raw()?;
                    if read_handle.shared.stopped.load(Ordering::Acquire) {
                        break;
                    }
                    if packet.kind == StreamKind::Gap {
                        // A slow consumer cannot silently skip data. Restore a
                        // fresh exact checkpoint and follow from its applied cursor.
                        let (checkpoint, bytes) =
                            SessionClient::connect(&read_handle.shared.socket, read_handle.id())?
                                .checkpoint()?;
                        let mut protocol = read_protocol.lock().unwrap();
                        let mut parser = read_parser.lock().unwrap();
                        let restored = restore_parser(
                            &checkpoint,
                            &bytes,
                            read_clipboard.clone(),
                            read_title.clone(),
                        )?;
                        *parser = restored;
                        *protocol = checkpoint.protocol;
                        let mut sync = read_sync_state.0.lock().unwrap();
                        sync.gate = FrameGate::restore(checkpoint.gate);
                        read_sync_update.store(sync.gate.active, Ordering::Release);
                        if sync.gate.active && !watchdog {
                            watchdog = true;
                            spawn_sync_watchdog(
                                read_sync_state.clone(),
                                read_sync_update.clone(),
                                read_revision.clone(),
                                read_notify.clone(),
                            );
                        }
                        read_sync_state.1.notify_one();
                        drop(sync);
                        drop(parser);
                        drop(protocol);
                        read_parser_revision.fetch_add(1, Ordering::Release);
                        read_revision.fetch_add(1, Ordering::Release);
                        read_notify.notify_one();
                        after = checkpoint.next;
                        eof = checkpoint.eof;
                        stream = SessionClient::follow(
                            &read_handle.shared.socket,
                            read_handle.id().to_owned(),
                            after,
                        )?;
                        continue;
                    }
                    anyhow::ensure!(
                        packet.next >= after && packet.next <= packet.latest,
                        "invalid raw cursor"
                    );
                    if packet.kind == StreamKind::Idle {
                        anyhow::ensure!(
                            packet.next == after && bytes.is_empty(),
                            "invalid idle event"
                        );
                        continue;
                    }
                    let mut protocol = read_protocol.lock().unwrap();
                    let mut parser = read_parser.lock().unwrap();
                    let mut sync = read_sync_state.0.lock().unwrap();
                    let mut commit = true;
                    let mut raw_chunks: Vec<(usize, usize)> = Vec::new();
                    let mut resized: Option<(u16, u16)> = None;
                    match packet.kind {
                        StreamKind::Data => {
                            anyhow::ensure!(
                                packet.next - after == packet.chunks.len() as u64
                                    && packet.chunks.iter().all(|n| *n > 0)
                                    && packet.chunks.iter().map(|n| *n as usize).sum::<usize>()
                                        == bytes.len(),
                                "invalid raw chunk boundaries"
                            );
                            let mut offset = 0;
                            let owner = protocol.foreground();
                            for len in packet.chunks {
                                let end = offset + len as usize;
                                commit = sync.gate.accept(&bytes[offset..end]);
                                if bytes[offset..end].windows(4).any(|w| w == b"\x1b[2J") {
                                    let alt = parser.screen().alternate_screen();
                                    if let Ok(mut imgs) = parser.callbacks().inline_images.lock() {
                                        imgs.clear_screen(alt);
                                    }
                                }
                                protocol.output(&mut parser, owner, &bytes[offset..end]);
                                if read_trace.is_some() {
                                    raw_chunks.push((offset, end));
                                }
                                offset = end;
                            }
                        }
                        StreamKind::Foreground(owner) => {
                            anyhow::ensure!(
                                packet.next == after + 1 && bytes.is_empty(),
                                "invalid owner event"
                            );
                            protocol.sync(&mut parser, owner);
                            sync.gate = FrameGate::default();
                        }
                        StreamKind::Resize { rows, cols } => {
                            anyhow::ensure!(
                                packet.next == after + 1 && bytes.is_empty(),
                                "invalid resize event"
                            );
                            parser.set_size(
                                NonZeroU16::new(rows).context("zero rows")?,
                                NonZeroU16::new(cols).context("zero cols")?,
                            );
                            resized = Some((cols, rows));
                        }
                        StreamKind::Eof => {
                            parser.callbacks_mut().program_status.end_activity();
                            eof = true;
                            sync.gate = FrameGate::default();
                        }
                        StreamKind::Idle | StreamKind::Gap => unreachable!(),
                    }
                    after = packet.next;
                    let parsed_revision = read_parser_revision.fetch_add(1, Ordering::Release) + 1;
                    if let Some(trace) = &read_trace {
                        for (start, end) in raw_chunks {
                            trace.raw(&bytes[start..end], parsed_revision);
                        }
                        if let Some((cols, rows)) = resized {
                            trace.resize(cols, rows, parsed_revision);
                        }
                    }
                    read_sync_update.store(sync.gate.active, Ordering::Release);
                    if sync.gate.active && !watchdog {
                        watchdog = true;
                        spawn_sync_watchdog(
                            read_sync_state.clone(),
                            read_sync_update.clone(),
                            read_revision.clone(),
                            read_notify.clone(),
                        );
                    }
                    read_sync_state.1.notify_one();
                    drop(sync);
                    let clipboard_read = parser.callbacks().clipboard.pending();
                    drop(parser);
                    drop(protocol);
                    if commit || clipboard_read || read_clipboard.lock().is_ok_and(|p| p.is_some())
                    {
                        read_revision.fetch_add(1, Ordering::Release);
                        read_notify.notify_one();
                    }
                }
                Ok(())
            })();
            if result.is_err() {
                mark_disconnected(&read_handle, &read_revision, &read_notify);
            }
            if eof {
                read_ended.store(true, Ordering::Release);
                read_handle.detach();
            }
            if let Ok(mut sync) = read_sync_state.0.lock() {
                sync.closed = true;
                sync.gate = FrameGate::default();
            }
            read_sync_state.1.notify_all();
            read_sync_update.store(false, Ordering::Release);
            read_revision.fetch_add(1, Ordering::Release);
            read_notify.notify_one();
        })?;
    let mut term = EmbeddedTerminal {
        trace,
        id: NEXT_TERMINAL_ID.fetch_add(1, Ordering::Relaxed),
        visible: true,
        focused: true,
        image_focus_epoch: Arc::new(AtomicU64::new(1)),
        native_images: Default::default(),
        maximized: false,
        revision,
        drawn_revision: 0,
        ended,
        sync_update,
        sync_state,
        last_complete_frame: None,
        pending_clipboard,
        parser,
        parser_revision,
        protocol,
        master: Arc::new(Mutex::new(TerminalMaster::Remote(handle.clone()))),
        writer: None,
        child: TerminalChild::Remote(handle),
        size: (cols, rows),
        area: Rect::default(),
        selection: None,
        selection_edge: None,
        selection_gesture: selection::Gesture::default(),
        shift_click_anchor: None,
        selection_view: None,
        selection_frame: None,
        selection_copy: None,
        native_highlight: None,
        native_press: None,
        left_gesture: None,
        mouse_routing: MouseRouting::Native,
        name: info.name.unwrap_or_else(|| "Shell".into()),
        tab_title,
        search: search::Search::default(),
        workspace_origin: info.workspace,
        launch_directory: info.cwd,
        launch_profile: info.profile_id,
        sidebar_rank: None,
        sidebar_group: None,
        context_binding: crate::group_context::Binding::Unbound,
        session_alias: None,
        agent_name: None,
        is_controller: matches!(
            info.coordination,
            Some(forge_runtime::Coordination::Controller { .. })
        ),
        is_agent: info.is_agent,
        agent_observation: Mutex::default(),
    };
    term.adopt_runtime_name(info.agent_name.as_deref(), info.agent_name_custom);
    Ok(term)
}

#[cfg(test)]
mod tests {
    use super::*;
    use forge_runtime::{
        unix::{self, Client, Request},
        Host,
    };
    struct Fixture {
        host: Arc<Host>,
        socket: PathBuf,
        id: String,
        thread: Option<std::thread::JoinHandle<()>>,
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = self.host.terminate(&self.id);
            if let Ok(mut c) = Client::connect(&self.socket) {
                let _ = c.call(Request::Shutdown, &[]);
            }
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }
    fn wait(mut ready: impl FnMut() -> bool) {
        let until = Instant::now() + Duration::from_secs(8);
        while !ready() {
            assert!(
                Instant::now() < until,
                "timed out waiting for real PTY state"
            );
            std::thread::sleep(Duration::from_millis(15));
        }
    }
    #[test]
    fn persistent_pty_image_clipboard_is_gesture_scoped() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let socket = dir.path().join("runtime.sock");
        let listener = unix::bind(&socket).unwrap();
        let host = Arc::new(Host::default());
        let h = host.clone();
        let thread = std::thread::spawn(move || unix::serve(listener, h).unwrap());
        // Construct a small valid image rather than reading a real clipboard.
        let image = dir.path().join("fixture.png");
        image::save_buffer_with_format(
            &image,
            &[0, 128, 255, 255],
            1,
            1,
            image::ColorType::Rgba8,
            image::ImageFormat::Png,
        )
        .unwrap();
        let code = r#"
import os, tty, base64, sys
tty.setraw(0)
def reply():
    buf=b''
    while not (buf.endswith(b'\x1b\\') and (b'status=DONE' in buf or b'status=EPERM' in buf)):
        c=os.read(0,1)
        if not c: raise RuntimeError('eof')
        buf+=c
    return buf
def query(types, ident):
    os.write(1,b'\x1b]5522;type=read:id='+ident+b';'+base64.b64encode(types)+b'\x07')
    return reply()
os.write(1,b'\x1b]2;CLIP-READY\x07')
assert os.read(0,1)==b'\x16'
listing=query(b'.',b'list')
assert b'mime=Lg==;aW1hZ2UvcG5n' in listing and b'id=list' in listing,listing
response=query(b'image/png',b'image')
parts=[]
for packet in response.split(b'\x1b\\'):
    if b'status=DATA' in packet:
        parts.append(base64.b64decode(packet.rsplit(b';',1)[1]))
assert b''.join(parts)==open(sys.argv[1],'rb').read()
assert b'status=EPERM:id=again' in query(b'image/png',b'again')
os.write(1,b'\x1b]2;CLIP-VERIFIED\x07')
os.read(0,1)
"#;
        let info = SessionClient::create(
            &socket,
            Launch {
                program: "python3".into(),
                args: vec![
                    "-u".into(),
                    "-c".into(),
                    code.into(),
                    image.to_string_lossy().into_owned(),
                ],
                cwd: dir.path().to_path_buf(),
                rows: 12,
                cols: 40,
                env: None,
                workspace: Some(dir.path().to_path_buf()),
                profile_id: Some("agent:droid".into()),
                name: Some("clipboard fixture".into()),
                agent_name: None,
                agent_name_custom: false,
                is_agent: true,
                coordination: None,
            },
        )
        .unwrap();
        let fixture = Fixture {
            host: host.clone(),
            socket: socket.clone(),
            id: info.id.clone(),
            thread: Some(thread),
        };
        wait(|| {
            host.checkpoint(&info.id)
                .is_ok_and(|(m, _)| m.title.as_deref() == Some("CLIP-READY"))
        });
        let mut term =
            attach_at(&socket, info.clone(), Arc::new(tokio::sync::Notify::new())).unwrap();
        term.activate();
        term.paste_image_file(&image).unwrap();
        wait(|| {
            term.service_clipboard_reads(true);
            term.tab_title.lock().unwrap().value.as_deref() == Some("CLIP-VERIFIED")
        });
        term.terminate_persistent().unwrap();
        drop(term);
        drop(fixture);
    }

    #[test]
    fn raw_embedded_terminal_detach_attach_and_render() {
        let dir = tempfile::tempdir().unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let socket = dir.path().join("runtime.sock");
        let listener = unix::bind(&socket).unwrap();
        let host = Arc::new(Host::default());
        let h = host.clone();
        let thread = std::thread::spawn(move || unix::serve(listener, h).unwrap());
        // The child deliberately pauses inside an unfinished CSI while
        // detached. It also checks that the daemon sends exactly one DSR.
        let code = r#"
import os,tty,select
tty.setraw(0)
os.write(1,b'primary\r\n'+b'history\r\n'*30+b'NORMAL-TAIL')
os.write(1,b'\x1b]4;1;#c18740\x07\x1b]10;#eeeeee\x07\x1b]11;#300a25\x07')
os.write(1,b'\x1b]7501;state=working:app=antigravity\x07')
os.write(1,b'\x1b[?1049h\x1b[2J\x1b[H\x1b]2;RAW-READY\x07\x1b[3')
assert os.read(0,1)==b'a'
os.write(1,b'1mCOLOR\x1b[0m\x1b[4;6H\x1b[6n')
reply=b''
while len(reply)<6: reply+=os.read(0,6-len(reply))
assert reply==b'\x1b[4;6R',reply
assert not select.select([0],[],[],0.1)[0], 'duplicate DSR'
os.write(1,b'\x1b]7501;?\x07')
expected=b'\x1b]7501;?:states=idle,working,done,blocked,error:kinds=permission,question,auth\x1b\\'
reply=b''
while len(reply)<len(expected): reply+=os.read(0,len(expected)-len(reply))
assert reply==expected,reply
assert not select.select([0],[],[],0.1)[0], 'duplicate OSC reply'
os.write(1,b'\x1b]11;?\x07')
expected=b'\x1b]11;rgb:3030/0a0a/2525\x1b\\'
reply=b''
while len(reply)<len(expected): reply+=os.read(0,len(expected)-len(reply))
assert reply==expected,reply
assert not select.select([0],[],[],0.1)[0], 'duplicate OSC color reply'
os.write(1,b'\x1b]7501;state=blocked:kind=permission\x07\x1b]2;RAW-COLOR\x07')
assert os.read(0,1)==b'b'
os.write(1,b'\x1b[?1049l\x1b]7501;state=done\x07\x1b]2;RAW-NORMAL\x07')
os.read(0,1)
"#;
        let info = SessionClient::create(
            &socket,
            Launch {
                program: "python3".into(),
                args: vec!["-u".into(), "-c".into(), code.into()],
                cwd: dir.path().to_path_buf(),
                rows: 12,
                cols: 40,
                env: None,
                workspace: Some(dir.path().to_path_buf()),
                profile_id: Some("agent:agy".into()),
                name: Some("raw fixture".into()),
                agent_name: None,
                agent_name_custom: false,
                is_agent: true,
                coordination: None,
            },
        )
        .unwrap();
        let fixture = Fixture {
            host: host.clone(),
            socket: socket.clone(),
            id: info.id.clone(),
            thread: Some(thread),
        };
        let notify = Arc::new(tokio::sync::Notify::new());
        wait(|| {
            host.checkpoint(&info.id)
                .is_ok_and(|(m, _)| m.title.as_deref() == Some("RAW-READY"))
        });
        let mut first = attach_at(&socket, info.clone(), notify.clone()).unwrap();
        assert!(first.on_alternate_screen());
        assert_eq!(
            first.agent_status(),
            crate::agent_awareness::Status::Working
        );
        assert_eq!(first.child.process_id(), info.pid);
        // Exercise the same session owner as the sidebar Detach action.
        let root = crate::terminal_sessions::TerminalSessions::root_key(dir.path());
        let mut sessions = crate::terminal_sessions::TerminalSessions::default();
        let first_id = first.id;
        first.set_session_alias("Retained title");
        let TerminalChild::Remote(handle) = &first.child else {
            panic!("expected runtime")
        };
        mark_disconnected(handle, &first.revision, &notify);
        assert!(first.disconnected());
        assert_eq!(first.display_title(), "Retained title");
        assert_eq!(
            first.agent_status(),
            crate::agent_awareness::Status::Unknown
        );
        assert!(!first.is_focused());
        assert!(handle.input(b"must not reach PTY").is_err());
        assert_eq!(sessions.live_process_count(&host.list()), 1);
        sessions.install(first);
        assert!(sessions.detach_by_id(&root, first_id));
        assert!(sessions.active.is_none());
        assert_eq!(sessions.saved_tabs(&root).len(), 1);
        assert_eq!(
            sessions.saved_tabs(&root)[0].runtime_id.as_deref(),
            Some(info.id.as_str())
        );
        let snapshot = sessions.snapshot_groups(false).remove(&root).unwrap();
        let encoded = serde_json::to_string(&snapshot).unwrap();
        let decoded = serde_json::from_str(&encoded).unwrap();
        let mut restored = crate::terminal_sessions::TerminalSessions::default();
        restored.restore_descriptors(&root, decoded);
        assert!(restored.manually_detached(&root, &info.id));
        let mut reattached = None;
        wait(|| match attach_at(&socket, info.clone(), notify.clone()) {
            Ok(term) => {
                reattached = Some(term);
                true
            }
            Err(error) if error.to_string().contains("attached in another Forge") => false,
            Err(error) => panic!("{error:#}"),
        });
        let mut term = reattached.unwrap();
        restored.take_saved(&root, 0).unwrap();
        restored.mark_reattached(&root, &info.id);
        assert!(!restored.manually_detached(&root, &info.id));
        assert_eq!(term.child.process_id(), info.pid);
        assert!(!term.disconnected());
        assert_eq!(term.agent_status(), crate::agent_awareness::Status::Working);
        assert_eq!(
            term.parser.lock().unwrap().callbacks().colors.index(1),
            Some([193, 135, 64])
        );
        term.paste("a").unwrap();
        wait(|| term.tab_title.lock().unwrap().value.as_deref() == Some("RAW-COLOR"));
        assert_eq!(term.agent_status(), crate::agent_awareness::Status::Blocked);
        {
            let parser = term.parser.lock().unwrap();
            assert!(parser.screen().contents().contains("COLOR"));
            assert_eq!(
                parser.screen().cell(0, 0).unwrap().fgcolor(),
                vt100::Color::Idx(1)
            );
        }
        let mut ui = ratatui::Terminal::new(ratatui::backend::TestBackend::new(40, 12)).unwrap();
        ui.draw(|f| term.render(f, Rect::new(0, 0, 40, 12), Color::Black, Color::White, true))
            .unwrap();
        assert_eq!(ui.backend().buffer()[(0, 0)].symbol(), "C");
        assert_eq!(ui.backend().buffer()[(0, 0)].fg, Color::Rgb(193, 135, 64));
        assert_eq!(ui.backend().buffer()[(0, 0)].bg, Color::Rgb(48, 10, 37));
        term.resize(43, 13);
        wait(|| {
            term.parser.lock().unwrap().screen().size()
                == (13.try_into().unwrap(), 43.try_into().unwrap())
        });
        term.set_visible(false);
        term.paste("b").unwrap();
        wait(|| term.tab_title.lock().unwrap().value.as_deref() == Some("RAW-NORMAL"));
        assert_eq!(term.agent_status(), crate::agent_awareness::Status::Done);
        assert!(!term.on_alternate_screen());
        assert!(term
            .parser
            .lock()
            .unwrap()
            .screen()
            .contents()
            .contains("NORMAL-TAIL"));
        assert!(term.parser.lock().unwrap().screen().scrollback_len() > 0);
        // Simulate an orchestrator terminating the worker before tab cleanup.
        fixture.host.terminate(&info.id).unwrap();
        wait(|| term.ended.load(Ordering::Acquire));
        term.terminate_persistent().unwrap();
        drop(term);
        drop(fixture);
    }

    #[test]
    fn runtime_rename_replaces_stale_alias_on_attach_and_live_sync() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let socket = dir.path().join("runtime.sock");
        let listener = unix::bind(&socket).unwrap();
        let host = Arc::new(Host::default());
        let h = host.clone();
        let thread = std::thread::spawn(move || unix::serve(listener, h).unwrap());
        let info = SessionClient::create(
            &socket,
            Launch {
                program: "sleep".into(),
                args: vec!["30".into()],
                cwd: dir.path().to_path_buf(),
                rows: 12,
                cols: 40,
                env: None,
                workspace: Some(dir.path().to_path_buf()),
                profile_id: Some("agent:codex".into()),
                name: Some("Codex".into()),
                agent_name: Some("Atlas".into()),
                agent_name_custom: false,
                is_agent: true,
                coordination: None,
            },
        )
        .unwrap();
        let fixture = Fixture {
            host: host.clone(),
            socket: socket.clone(),
            id: info.id.clone(),
            thread: Some(thread),
        };
        let notify = Arc::new(tokio::sync::Notify::new());

        // The CLI renamed the session while the sidebar was closed; the tab
        // snapshot still carries the old alias and the original assigned name.
        host.rename(&info.id, Some("Beacon".into()), true).unwrap();
        let current = host.list().into_iter().find(|s| s.id == info.id).unwrap();
        let mut term = attach_at(&socket, current, notify.clone()).unwrap();
        term.restore_saved_names(Some("Old alias"), Some("Atlas"));
        assert_eq!(term.display_title(), "Beacon");
        assert_eq!(term.effective_agent_name(), Some("Beacon"));
        assert_eq!(term.agent_name.as_deref(), Some("Atlas"));

        // A rename made while the tab is open reaches it through the registry.
        let mut sessions = crate::terminal_sessions::TerminalSessions::default();
        sessions.install(term);
        host.rename(&info.id, Some("Cinder".into()), true).unwrap();
        assert!(sessions.sync_runtime_names(&host.list()));
        let term = sessions.active.as_ref().unwrap();
        assert_eq!(term.display_title(), "Cinder");
        assert_eq!(term.agent_name.as_deref(), Some("Atlas"));
        assert!(!sessions.sync_runtime_names(&host.list()), "idempotent");
        drop(fixture);
    }
}
