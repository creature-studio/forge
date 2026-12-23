//! Local Unix socket transport. No TCP listener and no external multiplexer.
//! Each message has a bounded JSON control header and a separate binary body.
use super::*;
use std::{
    fs,
    os::unix::{
        fs::{MetadataExt, PermissionsExt},
        net::{UnixListener, UnixStream},
    },
    path::Path,
    sync::atomic::{AtomicUsize, Ordering},
};

pub const VERSION: u16 = 2;
const MAX_HEADER: usize = 128 * 1024;
const MAX_CLIENTS: usize = 64;

#[derive(Debug, Serialize, Deserialize)]
pub enum Request {
    Ping,
    Shutdown,
    Create(Launch),
    List,
    Registry {
        after: Option<RegistryCursor>,
        wait_ms: u64,
    },
    Input {
        id: String,
    },
    InputIfUnchanged {
        id: String,
        epoch: u64,
        revision: u64,
    },
    PromptScreen {
        id: String,
    },
    ImagePath {
        id: String,
        owner: crate::image_attachment::ImageOwner,
        path: std::path::PathBuf,
    },
    MouseInput {
        id: String,
        owner: i32,
    },
    Resize {
        id: String,
        rows: u16,
        cols: u16,
    },
    Rename {
        id: String,
        name: Option<String>,
        #[serde(default)]
        custom: bool,
    },
    Checkpoint {
        id: String,
    },
    Follow {
        id: String,
        after: u64,
    },
    Read {
        id: String,
        after: u64,
        wait_ms: u64,
    },
    View {
        id: String,
        request: ViewRequest,
    },
    Screen {
        id: String,
        request: FrameRequest,
    },
    Display {
        id: String,
        request: DisplayRequest,
    },
    Terminate {
        id: String,
    },
}
#[derive(Debug, Serialize, Deserialize)]
pub enum Response {
    Host(HostInfo),
    Created(SessionInfo),
    Sessions(Vec<SessionInfo>),
    Registry(RegistrySnapshot),
    Output(OutputInfo),
    Checkpoint(CheckpointInfo),
    Raw(StreamInfo),
    View(ViewInfo),
    Screen(FrameInfo),
    PromptScreen { epoch: u64, frame: FrameInfo },
    InputQueued(bool),
    Display(DisplayInfo),
    Ok,
    Error(String),
}
#[derive(Serialize, Deserialize)]
struct Frame<T> {
    version: u16,
    body_len: usize,
    message: T,
}

fn write_frame<T: Serialize>(stream: &mut UnixStream, message: T, body: &[u8]) -> Result<()> {
    write_versioned_frame(stream, VERSION, message, body)
}

fn write_versioned_frame<T: Serialize>(
    stream: &mut UnixStream,
    version: u16,
    message: T,
    body: &[u8],
) -> Result<()> {
    ensure!(body.len() <= MAX_FRAME, "body too large");
    let header = serde_json::to_vec(&Frame {
        version,
        body_len: body.len(),
        message,
    })?;
    ensure!(header.len() <= MAX_HEADER, "header too large");
    let prefix = (header.len() as u32).to_be_bytes();
    let mut parts = [
        std::io::IoSlice::new(&prefix),
        std::io::IoSlice::new(&header),
        std::io::IoSlice::new(body),
    ];
    let mut remaining = &mut parts[..];
    while !remaining.is_empty() && remaining.iter().any(|part| !part.is_empty()) {
        match stream.write_vectored(remaining) {
            Ok(0) => return Err(std::io::Error::from(std::io::ErrorKind::WriteZero).into()),
            Ok(n) => std::io::IoSlice::advance_slices(&mut remaining, n),
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}
fn read_frame<T: serde::de::DeserializeOwned>(
    stream: &mut UnixStream,
    max_body: usize,
) -> Result<(T, Vec<u8>)> {
    read_versioned_frame(stream, VERSION, max_body)
}

fn read_versioned_frame<T: serde::de::DeserializeOwned>(
    stream: &mut UnixStream,
    version: u16,
    max_body: usize,
) -> Result<(T, Vec<u8>)> {
    let mut prefix = [0; 4];
    stream.read_exact(&mut prefix)?;
    let len = u32::from_be_bytes(prefix) as usize;
    ensure!(len <= MAX_HEADER, "header too large");
    let mut header = vec![0; len];
    stream.read_exact(&mut header)?;
    let frame: Frame<T> = serde_json::from_slice(&header)?;
    ensure!(frame.version == version, "incompatible terminal protocol");
    ensure!(frame.body_len <= max_body, "body too large");
    let mut body = vec![0; frame.body_len];
    stream.read_exact(&mut body)?;
    Ok((frame.message, body))
}
fn dispatch(host: &Host, req: Request, body: Vec<u8>) -> Result<(Response, Vec<u8>)> {
    ensure!(
        body.is_empty()
            || matches!(
                &req,
                Request::Input { .. }
                    | Request::MouseInput { .. }
                    | Request::InputIfUnchanged { .. }
            ),
        "unexpected body"
    );
    let response = match req {
        Request::Ping => Response::Host(host.status()),
        Request::Shutdown => {
            host.request_shutdown()?;
            Response::Ok
        }
        Request::Create(launch) => Response::Created(host.create(launch)?),
        Request::List => Response::Sessions(host.list()),
        Request::Registry { after, wait_ms } => {
            Response::Registry(host.registry_snapshot(after, wait_ms))
        }
        Request::Input { id } => {
            host.input(&id, &body)?;
            Response::Ok
        }
        Request::PromptScreen { id } => {
            // Sample input first so typing during the frame read invalidates enqueue.
            let epoch = host.input_epoch(&id)?;
            let (frame, bytes) = host.frame(
                &id,
                FrameRequest {
                    after_revision: None,
                    wait_ms: 0,
                    scrollback: 0,
                    known_rows: vec![],
                },
            )?;
            return Ok((Response::PromptScreen { epoch, frame }, bytes));
        }
        Request::InputIfUnchanged {
            id,
            epoch,
            revision,
        } => Response::InputQueued(host.input_if_unchanged(&id, epoch, revision, &body)?),
        Request::ImagePath { id, owner, path } => {
            Response::InputQueued(host.image_path(&id, owner, path)?)
        }
        Request::MouseInput { id, owner } => {
            host.mouse_input(&id, owner, &body)?;
            Response::Ok
        }
        Request::Resize { id, rows, cols } => {
            host.resize(&id, rows, cols)?;
            Response::Ok
        }
        Request::Rename { id, name, custom } => {
            host.rename(&id, name, custom)?;
            Response::Ok
        }
        Request::View { id, request } => {
            let (info, rows) = host.view(&id, request)?;
            return Ok((Response::View(info), rows));
        }
        Request::Screen { id, request } => {
            let (info, rows) = host.frame(&id, request)?;
            return Ok((Response::Screen(info), rows));
        }
        Request::Display { id, request } => {
            let (info, rows) = host.display(&id, request)?;
            return Ok((Response::Display(info), rows));
        }
        Request::Terminate { id } => {
            host.terminate(&id)?;
            Response::Ok
        }
        Request::Checkpoint { id } => {
            let (info, data) = host.checkpoint(&id)?;
            return Ok((Response::Checkpoint(info), data));
        }
        Request::Follow { .. } => anyhow::bail!("Follow requires a dedicated connection"),
        Request::Read { id, after, wait_ms } => {
            let (info, output) = host.read(&id, after, wait_ms)?;
            return Ok((Response::Output(info), output));
        }
    };
    Ok((response, Vec::new()))
}
fn handle(host: &Host, mut stream: UnixStream) -> Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(30)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    // Separate data and control connections can proceed independently.
    loop {
        let (request, body) = read_frame(&mut stream, MAX_DATA)?;
        stream.set_read_timeout(None)?;
        if let Request::Follow { id, mut after } = request {
            ensure!(body.is_empty(), "unexpected follow body");
            loop {
                match host.raw_read(&id, after, 1000) {
                    Ok((info, data)) => {
                        after = info.next;
                        let done = matches!(info.kind, StreamKind::Gap | StreamKind::Eof);
                        write_frame(&mut stream, Response::Raw(info), &data)?;
                        if done {
                            return Ok(());
                        }
                    }
                    Err(error) => {
                        write_frame(&mut stream, Response::Error(error.to_string()), &[])?;
                        return Ok(());
                    }
                }
            }
        }
        match dispatch(host, request, body) {
            Ok((reply, data)) => write_frame(&mut stream, reply, &data)?,
            Err(error) => write_frame(&mut stream, Response::Error(error.to_string()), &[])?,
        }
        if host.shutting_down() {
            return Ok(());
        }
    }
}

/// A caller supplies a private, existing directory. Never unlink another host's socket.
pub fn bind(path: &Path) -> Result<UnixListener> {
    let parent = path
        .parent()
        .ok_or_else(|| anyhow!("socket has no parent"))?;
    let meta = fs::symlink_metadata(parent)?;
    ensure!(
        meta.is_dir() && meta.uid() == unsafe { libc::geteuid() } && meta.mode() & 0o077 == 0,
        "terminal socket requires a private user-owned directory"
    );
    let listener = UnixListener::bind(path)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    Ok(listener)
}

pub fn serve(listener: UnixListener, host: Arc<Host>) -> Result<()> {
    let clients = Arc::new(AtomicUsize::new(0));
    let wake_path = listener
        .local_addr()?
        .as_pathname()
        .map(Path::to_path_buf)
        .ok_or_else(|| anyhow!("runtime listener needs a filesystem socket"))?;
    for connection in listener.incoming() {
        let stream = match connection {
            Ok(s) => s,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.into()),
        };
        if host.shutting_down() {
            break;
        }
        if clients.fetch_add(1, Ordering::AcqRel) >= MAX_CLIENTS {
            clients.fetch_sub(1, Ordering::AcqRel);
            drop(stream);
            continue;
        }
        let count = clients.clone();
        let host = host.clone();
        let wake = wake_path.clone();
        thread::spawn(move || {
            struct Slot(Arc<AtomicUsize>);
            impl Drop for Slot {
                fn drop(&mut self) {
                    self.0.fetch_sub(1, Ordering::AcqRel);
                }
            }
            let _slot = Slot(count);
            let _ = handle(&host, stream);
            // Wake the blocking accept only after the shutdown reply has been written.
            if host.shutting_down() {
                let _ = UnixStream::connect(wake);
            }
        });
    }
    Ok(())
}

/// Only the stable management subset is permitted across protocol versions.
pub struct ManagementClient {
    client: Client,
    version: u16,
}

impl ManagementClient {
    pub(crate) fn new(client: Client, version: u16) -> Self {
        Self { client, version }
    }

    pub fn version(&self) -> u16 {
        self.version
    }

    fn call(&mut self, request: Request) -> Result<Response> {
        write_versioned_frame(&mut self.client.0, self.version, request, &[])?;
        let (response, body): (Response, Vec<u8>) =
            read_versioned_frame(&mut self.client.0, self.version, MAX_FRAME)?;
        ensure!(body.is_empty(), "unexpected management response body");
        if let Response::Error(message) = response {
            anyhow::bail!("{message}");
        }
        Ok(response)
    }

    pub fn status(&mut self) -> Result<HostInfo> {
        match self.call(Request::Ping)? {
            Response::Host(info) => Ok(info),
            _ => anyhow::bail!("invalid runtime handshake"),
        }
    }

    pub fn list(&mut self) -> Result<Vec<SessionInfo>> {
        match self.call(Request::List)? {
            Response::Sessions(sessions) => Ok(sessions),
            _ => anyhow::bail!("invalid runtime session list"),
        }
    }

    pub fn terminate(&mut self, id: String) -> Result<()> {
        ensure!(
            matches!(self.call(Request::Terminate { id })?, Response::Ok),
            "invalid terminate response"
        );
        Ok(())
    }

    pub fn shutdown(&mut self) -> Result<()> {
        ensure!(
            matches!(self.call(Request::Shutdown)?, Response::Ok),
            "invalid shutdown response"
        );
        Ok(())
    }
}

pub struct Client(UnixStream);
impl Client {
    pub fn connect(path: &Path) -> Result<Self> {
        let stream = UnixStream::connect(path)?;
        stream.set_read_timeout(Some(Duration::from_secs(5)))?;
        stream.set_write_timeout(Some(Duration::from_secs(5)))?;
        Ok(Self(stream))
    }
    /// Dedicated registry subscriber: allow the server's bounded long wait.
    pub fn registry(
        &mut self,
        after: Option<RegistryCursor>,
        wait_ms: u64,
    ) -> Result<RegistrySnapshot> {
        let timeout = Duration::from_millis(wait_ms.min(20_000) + 5_000);
        let old = self.0.read_timeout()?;
        self.0.set_read_timeout(Some(timeout))?;
        let response = self.call(Request::Registry { after, wait_ms }, &[]);
        self.0.set_read_timeout(old)?;
        match response?.0 {
            Response::Registry(snapshot) => Ok(snapshot),
            _ => anyhow::bail!("invalid registry response"),
        }
    }

    pub fn follow(&mut self, id: String, after: u64) -> Result<()> {
        write_frame(&mut self.0, Request::Follow { id, after }, &[])
    }
    pub fn next_raw(&mut self) -> Result<(StreamInfo, Vec<u8>)> {
        match read_frame(&mut self.0, MAX_DATA)? {
            (Response::Raw(info), data) => Ok((info, data)),
            (Response::Error(error), _) => anyhow::bail!("{error}"),
            _ => anyhow::bail!("unexpected raw stream response"),
        }
    }
    pub fn call(&mut self, request: Request, body: &[u8]) -> Result<(Response, Vec<u8>)> {
        ensure!(body.len() <= MAX_DATA, "request too large");
        write_frame(&mut self.0, request, body)?;
        let (response, data) = read_frame(&mut self.0, MAX_FRAME)?;
        if let Response::Error(message) = response {
            anyhow::bail!("{message}");
        }
        Ok((response, data))
    }
}
