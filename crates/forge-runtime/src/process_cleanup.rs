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

fn members(leader: i32) -> io::Result<Vec<OwnedFd>> {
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
            result.push(fd);
        }
    }
    Ok(result)
}

/// Returns false when this kernel/sandbox does not support safe session-wide
/// cleanup. The caller still terminates its direct Child with portable-pty.
/// Never scan a session after its direct leader has already been reaped.
pub(crate) fn terminate(leader: i32) -> io::Result<bool> {
    if leader <= 1
        || unsafe { libc::getsid(leader) } != leader
        || unsafe { libc::getsid(0) } == leader
        || session_id(leader) != Some(leader)
    {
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
    let initial = members(leader)?;
    // Give shells and their foreground/background jobs a chance to exit
    // cleanly, including jobs currently stopped by job control.
    for fd in initial.iter().chain(std::iter::once(&root)) {
        signal(fd, libc::SIGHUP)?;
        signal(fd, libc::SIGCONT)?;
    }
    std::thread::sleep(Duration::from_millis(100));
    // Include jobs forked during the grace period. The root is deliberately
    // still unreaped under the caller's lock, even if it is now a zombie.
    let late = members(leader)?;
    for fd in initial.iter().chain(late.iter()) {
        signal(fd, libc::SIGKILL)?;
    }
    signal(&root, libc::SIGKILL)?;
    Ok(true)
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
