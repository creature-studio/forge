//! Linux termination of processes that still belong to an owned PTY session.
//! The caller holds the direct child's wait lock, so the session leader's
//! PID cannot be recycled during enumeration. Signals use pidfds, not numeric
//! PIDs, to avoid accidentally signalling a replacement process.
use std::{
    fs, io,
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    time::Duration,
};

fn session_id(pid: i32) -> Option<i32> {
    let stat = fs::read(format!("/proc/{pid}/stat")).ok()?;
    // The comm field can contain spaces, parentheses, and arbitrary bytes.
    let end = stat.iter().rposition(|b| *b == b')')?;
    let fields = std::str::from_utf8(stat.get(end + 1..)?).ok()?;
    fields.split_whitespace().nth(3)?.parse().ok()
}

pub(crate) fn pidfd(pid: i32) -> io::Result<OwnedFd> {
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0u32) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: successful pidfd_open returns a fresh, owned descriptor.
    Ok(unsafe { OwnedFd::from_raw_fd(fd as i32) })
}

fn signal(fd: &OwnedFd, signal: i32) -> io::Result<()> {
    let result = unsafe {
        libc::syscall(
            libc::SYS_pidfd_send_signal,
            fd.as_raw_fd(),
            signal,
            std::ptr::null::<libc::siginfo_t>(),
            0u32,
        )
    };
    if result == 0 {
        return Ok(());
    }
    let error = io::Error::last_os_error();
    if error.raw_os_error() == Some(libc::ESRCH) {
        Ok(())
    } else {
        Err(error)
    }
}

pub(crate) struct Member {
    pid: i32,
    fd: OwnedFd,
}

fn members(leader: i32) -> io::Result<Vec<Member>> {
    let mut result = Vec::new();
    for entry in fs::read_dir("/proc")? {
        let Ok(entry) = entry else {
            continue;
        };
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|n| n.parse::<i32>().ok())
        else {
            continue;
        };
        if pid == leader || session_id(pid) != Some(leader) {
            continue;
        }
        let fd = match pidfd(pid) {
            Ok(fd) => fd,
            Err(e) if matches!(e.raw_os_error(), Some(libc::ESRCH | libc::ENOENT)) => continue,
            Err(e) => return Err(e),
        };
        // Recheck after opening the stable handle. If the original process
        // disappeared, signaling the old handle can only return ESRCH.
        if session_id(pid) == Some(leader) {
            result.push(Member { pid, fd });
        }
    }
    Ok(result)
}

/// The wait lock serializes this state with Child::try_wait. Never
/// rediscover jobs by numeric SID after reap, or signal by numeric PID.
#[derive(Default)]
pub(crate) enum Cleanup {
    #[default]
    Leader,
    Pinned(Vec<Member>),
    Unverified,
    Closed,
}

fn is_leader(leader: i32) -> bool {
    leader > 1
        && unsafe { libc::getsid(leader) } == leader
        && unsafe { libc::getsid(0) } != leader
        && session_id(leader) == Some(leader)
}

impl Cleanup {
    /// A pidfd exit notification arrives *before* try_wait reaps the
    /// leader. Retain handles, not a zombie. Detach must never signal jobs.
    pub(crate) fn pin_before_reap(&mut self, pid: Option<i32>) {
        if matches!(self, Self::Leader) {
            *self = pid
                .filter(|p| is_leader(*p))
                .and_then(|p| members(p).ok())
                .map_or(Self::Unverified, Self::Pinned);
        }
    }

    pub(crate) fn reaped(&mut self) {
        if matches!(self, Self::Leader) {
            // Portable fallback reaped without an exit notification.
            *self = Self::Unverified;
        }
    }

    pub(crate) fn close(&mut self, pid: Option<i32>) -> io::Result<bool> {
        let Some(leader) = pid else {
            return Ok(false);
        };
        let (initial, root) = match self {
            Self::Closed => return Ok(true),
            Self::Unverified => return Ok(false),
            Self::Pinned(jobs) => (&**jobs, None),
            Self::Leader => {
                if !is_leader(leader) {
                    return Ok(false);
                }
                let root = match pidfd(leader) {
                    Ok(fd) => fd,
                    Err(e)
                        if matches!(
                            e.raw_os_error(),
                            Some(libc::ENOSYS | libc::EPERM | libc::EINVAL | libc::ESRCH)
                        ) =>
                    {
                        return Ok(false)
                    }
                    Err(e) => return Err(e),
                };
                (&members(leader)?[..], Some(root))
            }
        };
        // A pinned process can leave the session (setsid) before the
        // explicit Close. Revalidate it before each signal. A recycled PID
        // cannot redirect the signal, which only targets the original pidfd.
        let owned = |m: &&Member| session_id(m.pid) == Some(leader);
        for fd in initial
            .iter()
            .filter(owned)
            .map(|m| &m.fd)
            .chain(root.iter())
        {
            signal(fd, libc::SIGHUP)?;
            signal(fd, libc::SIGCONT)?;
        }
        if !initial.is_empty() || root.is_some() {
            std::thread::sleep(Duration::from_millis(100));
        }
        // Only a still-unreaped leader can authorize a second scan.
        let late = if root.is_some() {
            members(leader)?
        } else {
            Vec::new()
        };
        let mut signalled = Vec::new();
        for fd in initial
            .iter()
            .chain(&late)
            .filter(owned)
            .map(|m| &m.fd)
            .chain(root.iter())
        {
            signal(fd, libc::SIGKILL)?;
            signalled.push(fd);
        }
        confirm_exit(signalled)?;
        *self = Self::Closed;
        Ok(true)
    }
}

fn confirm_exit(handles: Vec<&OwnedFd>) -> io::Result<()> {
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    for fd in handles {
        let mut pollfd = libc::pollfd {
            fd: fd.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        loop {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            let timeout = remaining.as_millis() as i32;
            // SAFETY: pollfd holds a live pidfd and a single writable record.
            let result = unsafe { libc::poll(&mut pollfd, 1, timeout) };
            if result > 0 && pollfd.revents & (libc::POLLIN | libc::POLLHUP) != 0 {
                break;
            }
            if result < 0
                && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted
                && timeout > 0
            {
                continue;
            }
            return Err(if result < 0 {
                io::Error::last_os_error()
            } else {
                io::Error::new(
                    io::ErrorKind::TimedOut,
                    "terminal job did not exit after termination",
                )
            });
        }
    }
    Ok(())
}

/// Wait without periodic wakeups. A pidfd remains bound to the original
/// child even when explicit termination reaps it in another thread.
pub(crate) fn wait_for_exit(fd: &OwnedFd) -> io::Result<()> {
    let mut pollfd = libc::pollfd {
        fd: fd.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    loop {
        let n = unsafe { libc::poll(&mut pollfd, 1, -1) };
        if n > 0 {
            if pollfd.revents & (libc::POLLIN | libc::POLLHUP) != 0 {
                return Ok(());
            }
            return Err(io::Error::other("unexpected pidfd poll event"));
        }
        if n < 0 {
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(error);
            }
        }
    }
}
