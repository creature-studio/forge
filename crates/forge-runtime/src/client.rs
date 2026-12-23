//! Typed frontend adapter. Mutating requests are never silently retried.
use crate::{
    unix::{Client, Request, Response},
    Display, Launch, SessionInfo,
};
use anyhow::{bail, Result};
use std::path::Path;

pub struct SessionClient {
    connection: Client,
    id: String,
}

impl SessionClient {
    pub fn connect(socket: &Path, id: impl Into<String>) -> Result<Self> {
        Ok(Self {
            connection: Client::connect(socket)?,
            id: id.into(),
        })
    }

    pub fn create(socket: &Path, launch: Launch) -> Result<SessionInfo> {
        match Client::connect(socket)?
            .call(Request::Create(launch), &[])?
            .0
        {
            Response::Created(info) => Ok(info),
            _ => bail!("invalid create response"),
        }
    }

    pub fn list(socket: &Path) -> Result<Vec<SessionInfo>> {
        match Client::connect(socket)?.call(Request::List, &[])?.0 {
            Response::Sessions(sessions) => Ok(sessions),
            _ => bail!("invalid list response"),
        }
    }

    pub fn rename(socket: &Path, id: &str, name: Option<String>, custom: bool) -> Result<()> {
        match Client::connect(socket)?
            .call(
                Request::Rename {
                    id: id.to_owned(),
                    name,
                    custom,
                },
                &[],
            )?
            .0
        {
            Response::Ok => Ok(()),
            _ => bail!("invalid rename response"),
        }
    }

    pub fn checkpoint(&mut self) -> Result<(crate::CheckpointInfo, Vec<u8>)> {
        match self.connection.call(
            Request::Checkpoint {
                id: self.id.clone(),
            },
            &[],
        )? {
            (Response::Checkpoint(info), bytes) => Ok((info, bytes)),
            _ => bail!("invalid checkpoint response"),
        }
    }
    pub fn follow(socket: &Path, id: String, after: u64) -> Result<Client> {
        let mut client = Client::connect(socket)?;
        client.follow(id, after)?;
        Ok(client)
    }
    pub fn display(&mut self, previous: Option<&Display>, wait_ms: u64) -> Result<Display> {
        let request = Display::request(previous, wait_ms);
        let (response, data) = self.connection.call(
            Request::Display {
                id: self.id.clone(),
                request,
            },
            &[],
        )?;
        match response {
            Response::Display(info) => Display::apply(previous, info, &data),
            _ => bail!("invalid display response"),
        }
    }

    pub fn input(&mut self, data: &[u8]) -> Result<()> {
        // Chunk large pastes so they never exceed a single bounded message.
        for chunk in data.chunks(crate::MAX_DATA) {
            if !matches!(
                self.connection
                    .call(
                        Request::Input {
                            id: self.id.clone()
                        },
                        chunk
                    )?
                    .0,
                Response::Ok
            ) {
                bail!("invalid input response");
            }
        }
        Ok(())
    }

    pub fn image_path(
        &mut self,
        owner: crate::image_attachment::ImageOwner,
        path: &Path,
    ) -> Result<bool> {
        match self
            .connection
            .call(
                Request::ImagePath {
                    id: self.id.clone(),
                    owner,
                    path: path.to_path_buf(),
                },
                &[],
            )?
            .0
        {
            Response::InputQueued(ok) => Ok(ok),
            _ => bail!("runtime does not support guarded image attachments"),
        }
    }

    pub fn mouse_input(&mut self, owner: i32, data: &[u8]) -> Result<()> {
        if !matches!(
            self.connection
                .call(
                    Request::MouseInput {
                        id: self.id.clone(),
                        owner
                    },
                    data
                )?
                .0,
            Response::Ok
        ) {
            bail!("invalid mouse input response");
        }
        Ok(())
    }
    pub fn resize(&mut self, rows: u16, cols: u16) -> Result<()> {
        if !matches!(
            self.connection
                .call(
                    Request::Resize {
                        id: self.id.clone(),
                        rows,
                        cols
                    },
                    &[]
                )?
                .0,
            Response::Ok
        ) {
            bail!("invalid resize response");
        }
        Ok(())
    }

    pub fn terminate(&mut self) -> Result<()> {
        if !matches!(
            self.connection
                .call(
                    Request::Terminate {
                        id: self.id.clone()
                    },
                    &[]
                )?
                .0,
            Response::Ok
        ) {
            bail!("invalid terminate response");
        }
        Ok(())
    }
}

/// The Forge frontend owns this lease for as long as it is attached.
/// Kernel release on crash permits another frontend to take over.
pub struct Attachment {
    _lock: std::fs::File,
}
impl Attachment {
    pub fn claim(socket: &Path, id: &str) -> Result<Self> {
        use std::{
            fs::OpenOptions,
            os::{
                fd::AsRawFd,
                unix::fs::{MetadataExt, OpenOptionsExt},
            },
        };
        anyhow::ensure!(
            !id.is_empty()
                && id.len() <= 128
                && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'),
            "invalid session id"
        );
        let parent = socket
            .parent()
            .ok_or_else(|| anyhow::anyhow!("invalid runtime socket"))?;
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(parent.join(format!("session-{id}.lock")))?;
        let meta = file.metadata()?;
        anyhow::ensure!(
            meta.is_file() && meta.uid() == unsafe { libc::geteuid() } && meta.mode() & 0o077 == 0,
            "invalid session attachment lock"
        );
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            let error = std::io::Error::last_os_error();
            if error.kind() == std::io::ErrorKind::WouldBlock {
                bail!("session is attached in another Forge");
            }
            return Err(error.into());
        }
        Ok(Self { _lock: file })
    }
    pub fn release(self) {
        drop(self);
    }
}
