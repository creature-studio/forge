//! Run on Linux: cargo test -p forge-app --test tty_input_readiness -- --ignored
//! This is an opt-in real-PTY regression (requires python3, no other packages).
#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires Python 3 and a real PTY"]
fn unix_resize_and_first_key_survive_the_same_poll() {
    use crossterm::{
        event::{self, Event, KeyCode, KeyModifiers},
        terminal,
    };
    use std::{
        io::{self, Write},
        path::PathBuf,
        process::Command,
        time::{Duration, Instant},
    };

    if let Some(gate) = std::env::var_os("FORGE_PTY_READINESS_FIXTURE") {
        terminal::enable_raw_mode().unwrap();
        let _ = event::poll(Duration::ZERO).unwrap(); // register tty + SIGWINCH
        println!("PROBE-READY");
        io::stdout().flush().unwrap();
        let gate = PathBuf::from(gate);
        let limit = Instant::now() + Duration::from_secs(8);
        while !gate.exists() {
            assert!(Instant::now() < limit, "fixture gate timed out");
            std::thread::sleep(Duration::from_millis(2));
        }
        let mut saw = (false, false);
        for _ in 0..2 {
            if event::poll(Duration::from_secs(1)).unwrap() {
                match event::read().unwrap() {
                    Event::Resize(74, 20) => saw.0 = true,
                    Event::Key(k)
                        if k.code == KeyCode::Char('p') && k.modifiers == KeyModifiers::CONTROL =>
                    {
                        saw.1 = true
                    }
                    _ => {}
                }
            }
        }
        terminal::disable_raw_mode().unwrap();
        assert_eq!(saw, (true, true), "one readiness event was stranded");
        return;
    }

    let driver = r#"
from pathlib import Path
import fcntl, os, pty, select, signal, struct, sys, tempfile, termios, time
def size(fd, rows, cols):
    fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack('HHHH', rows, cols, 0, 0))
def until(fd, needle, deadline):
    data = b''
    while time.monotonic() < deadline:
        if not select.select([fd], [], [], max(0, deadline-time.monotonic()))[0]:
            break
        try: part = os.read(fd, 4096)
        except OSError: break
        if not part: break
        data += part
        if needle and needle in data: break
    return data
for first in ('resize', 'key'):
    with tempfile.TemporaryDirectory() as d:
        gate = str(Path(d)/'go')
        pid, fd = pty.fork()
        if pid == 0:
            size(1, 32, 100)
            env = dict(os.environ, FORGE_PTY_READINESS_FIXTURE=gate)
            os.execve(sys.argv[1], [sys.argv[1], '--ignored', '--exact', '--nocapture', 'unix_resize_and_first_key_survive_the_same_poll'], env)
        try:
            assert b'PROBE-READY' in until(fd, b'PROBE-READY', time.monotonic()+5)
            for action in (first, 'key' if first=='resize' else 'resize'):
                if action == 'key': os.write(fd, b'\x10')
                else: size(fd, 20, 74)
                time.sleep(.035)
            Path(gate).touch()
            transcript = until(fd, None, time.monotonic()+6)
            done, status = os.waitpid(pid, os.WNOHANG)
            if not done:
                # PTY EOF may race the final process exit.
                for _ in range(20):
                    time.sleep(.01)
                    done, status = os.waitpid(pid, os.WNOHANG)
                    if done: break
            if done: pid = 0
            assert done and os.waitstatus_to_exitcode(status) == 0, (first, transcript)
        finally:
            if pid:
                try: os.kill(pid, signal.SIGKILL)
                except ProcessLookupError: pass
                os.waitpid(pid, 0)
            os.close(fd)
"#;
    let status = Command::new("python3")
        .args(["-c", driver])
        .arg(std::env::current_exe().unwrap())
        .status()
        .expect("opt-in PTY test requires python3");
    assert!(status.success());
}
