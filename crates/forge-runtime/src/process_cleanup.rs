//! Linux termination of processes that still belong to an owned PTY session.
//! The wait lock protects an unreaped leader. After reap, only a live pinned
//! member can vouch for a rescan of the original session. All signals use
//! pidfds, never a numeric PID or process group.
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

/// The numeric SID alone is not proof of ownership after reap. If a member
/// pinned earlier is still alive in that SID *after* enumeration, it kept
/// the session alive throughout the scan (a job cannot rejoin an old SID).
/// Without such a witness, we can only certify absence, not signal new jobs.
fn refresh_after_reap(leader: i32, pinned: &[Member]) -> io::Result<Vec<Member>> {
    let current = members(leader)?;
    if current.is_empty() {
        return Ok(current);
    }
    for job in pinned {
        // Check the stable handle last, so a recycled PID cannot act as
        // witness even if /proc now reports the same numeric SID.
        if session_id(job.pid) == Some(leader) && !poll_exit(&job.fd, 0)? {
            return Ok(current);
        }
    }
    for job in &current {
        if !poll_exit(&job.fd, 0)? {
            return Err(io::Error::other(
                "session cleanup unverified: live job without ownership proof; record retained for retry",
            ));
        }
    }
    Ok(Vec::new()) // Only zombies remain.
}

/// The wait lock serializes this state with Child::try_wait.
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
            Self::Pinned(jobs) => {
                *jobs = refresh_after_reap(leader, jobs)?;
                if jobs.is_empty() {
                    *self = Self::Closed;
                    return Ok(true);
                }
                (&**jobs, None)
            }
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
        // SIGHUP handlers may have spawned new same-session jobs.
        let late = if root.is_some() {
            members(leader)?
        } else {
            refresh_after_reap(leader, initial)?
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
        // A fork racing the final scan may have no PTY handles. EOF alone
        // is not proof of exit. Never signal jobs found by this last scan.
        refresh_after_reap(leader, &[])?;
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
    poll_exit(fd, -1).map(|_| ())
}

fn poll_exit(fd: &OwnedFd, timeout_ms: i32) -> io::Result<bool> {
    let mut pollfd = libc::pollfd {
        fd: fd.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    loop {
        let n = unsafe { libc::poll(&mut pollfd, 1, timeout_ms) };
        if n == 0 {
            return Ok(false);
        }
        if n > 0 {
            if pollfd.revents & (libc::POLLIN | libc::POLLHUP) != 0 {
                return Ok(true);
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
