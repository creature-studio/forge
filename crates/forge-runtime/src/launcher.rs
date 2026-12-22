//! A single local daemon per Forge home. A kernel-owned file lock, rather
//! than a PID file, decides who may own or remove the Unix socket.
use crate::{
    unix::{self, Client, ManagementClient, Request, Response},
    Host, HostInfo,
};
use anyhow::{anyhow, bail, ensure, Context, Result};
use std::{
    fs::{self, File, OpenOptions},
    io,
    os::{
        fd::AsRawFd,
        unix::{
            fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt},
            process::CommandExt,
        },
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

const SOCKET: &str = "host.sock";
const LOCK: &str = "host.lock";
const STARTUP: Duration = Duration::from_secs(5);

#[derive(Debug, Clone)]
pub struct Endpoint {
    directory: PathBuf,
}
impl Endpoint {
    pub fn new(home: &Path) -> Result<Self> {
        ensure!(home.is_absolute(), "Forge home must be absolute");
        Ok(Self {
            directory: home.join("runtime"),
        })
    }
    pub fn socket(&self) -> PathBuf {
        self.directory.join(SOCKET)
    }
    fn prepare(&self) -> Result<()> {
        let home = self.directory.parent().expect("runtime parent");
        fs::create_dir_all(home)?;
        match fs::DirBuilder::new().mode(0o700).create(&self.directory) {
            Ok(()) => (),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
            Err(e) => return Err(e.into()),
        }
        self.validate_directory()
    }
    fn validate_directory(&self) -> Result<()> {
        let meta = fs::symlink_metadata(&self.directory)?;
        ensure!(
            meta.is_dir() && meta.uid() == unsafe { libc::geteuid() } && meta.mode() & 0o077 == 0,
            "runtime directory must be private and user-owned"
        );
        Ok(())
    }
    /// No implicit creation: callers can inspect an offline runtime without starting it.
    pub fn connect_existing(&self) -> Result<Option<Client>> {
        match self.validate_directory() {
            Ok(()) => (),
            Err(e)
                if e.downcast_ref::<io::Error>()
                    .is_some_and(|e| e.kind() == io::ErrorKind::NotFound) =>
            {
                return Ok(None)
            }
            Err(e) => return Err(e),
        }
        let path = self.socket();
        match fs::symlink_metadata(&path) {
            Ok(meta) => ensure!(
                meta.file_type().is_socket() && meta.uid() == unsafe { libc::geteuid() },
                "invalid runtime socket ownership"
            ),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        }
        match Client::connect(&path) {
            Ok(client) => Ok(Some(client)),
            Err(e)
                if e.downcast_ref::<io::Error>().is_some_and(|e| {
                    matches!(
                        e.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
                    )
                }) =>
            {
                Ok(None)
            }
            Err(e) => Err(e),
        }
    }
    /// Negotiate only the known management protocols. Unknown or unresponsive
    /// hosts are never treated as absent and are never terminated by guessing.
    pub fn management(&self) -> Result<Option<(ManagementClient, HostInfo)>> {
        let Some(client) = self.connect_existing()? else {
            return Ok(None);
        };
        let mut current = ManagementClient::new(client, unix::VERSION);
        match current.status() {
            Ok(info) => return Ok(Some((current, info))),
            Err(first) => {
                if unix::VERSION == 1 {
                    return Err(first);
                }
                let Some(client) = self.connect_existing()? else {
                    return Ok(None);
                };
                let mut legacy = ManagementClient::new(client, 1);
                match legacy.status() {
                    Ok(info) => Ok(Some((legacy, info))),
                    Err(_) => Err(first).context("Cannot negotiate runtime protocol; use a compatible Forge version to inspect it"),
                }
            }
        }
    }

    pub fn status(&self) -> Result<Option<HostInfo>> {
        self.connect_existing()?
            .map(|mut c| ping(&mut c))
            .transpose()
    }
    /// Start on demand and wait for a versioned handshake. Never fall back to
    /// another PTY implementation when the runtime exists but is incompatible.
    pub fn connect_or_start(&self, executable: &Path) -> Result<Client> {
        self.prepare()?;
        if let Some(mut client) = self.connect_existing()? {
            ping(&mut client).context(
                "Runtime handshake failed; run forge runtime status or forge runtime restart",
            )?;
            return Ok(client);
        }
        let mut command = Command::new(executable);
        command
            .arg("__runtime-host")
            .arg(&self.directory)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // setsid detaches from the original TUI's controlling terminal.
        // SAFETY: setsid is async-signal-safe and no Rust state is accessed.
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() == -1 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut child = command.spawn().context("start Forge runtime")?;
        // Reap a losing startup candidate or an eventually stopped daemon.
        thread::spawn(move || {
            let _ = child.wait();
        });
        let until = Instant::now() + STARTUP;
        loop {
            if let Some(mut client) = self.connect_existing()? {
                ping(&mut client)?;
                return Ok(client);
            }
            ensure!(
                Instant::now() < until,
                "runtime did not become ready: {}",
                self.socket().display()
            );
            thread::sleep(Duration::from_millis(25));
        }
    }
}
pub fn ping(client: &mut Client) -> Result<HostInfo> {
    match client.call(Request::Ping, &[])?.0 {
        Response::Host(info) => Ok(info),
        other => bail!("unexpected runtime handshake: {other:?}"),
    }
}

fn lock(directory: &Path) -> Result<Option<File>> {
    let path = directory.join(LOCK);
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.uid() == unsafe { libc::geteuid() } && meta.mode() & 0o077 == 0,
        "invalid runtime lock"
    );
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
        Ok(Some(file))
    } else {
        let error = io::Error::last_os_error();
        if error.kind() == io::ErrorKind::WouldBlock {
            Ok(None)
        } else {
            Err(error.into())
        }
    }
}

/// Hidden same-binary entry point. The lock remains open until the socket
/// has been removed. The lock inode itself is never unlinked.
pub fn run_host(
    directory: PathBuf,
    host: Host,
    on_listening: impl FnOnce(&Path, Arc<Host>),
) -> Result<()> {
    ensure!(
        directory.is_absolute() && directory.file_name().is_some_and(|n| n == "runtime"),
        "invalid runtime directory"
    );
    let endpoint = Endpoint { directory };
    endpoint.validate_directory()?;
    let Some(_owner) = lock(&endpoint.directory)? else {
        return Ok(()); // A concurrent startup won.
    };
    let socket = endpoint.socket();
    if endpoint.connect_existing()?.is_some() {
        return Err(anyhow!("runtime socket already has a live listener"));
    }
    // Only the lock owner may remove a stale, verified socket.
    match fs::remove_file(&socket) {
        Ok(()) => (),
        Err(e) if e.kind() == io::ErrorKind::NotFound => (),
        Err(e) => return Err(e.into()),
    }
    let listener = unix::bind(&socket)?;
    let host = Arc::new(host);
    on_listening(&endpoint.directory, host.clone());
    let result = unix::serve(listener, host);
    fs::remove_file(&socket).context("remove runtime socket")?;
    result
}
