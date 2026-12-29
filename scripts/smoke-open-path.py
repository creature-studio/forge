#!/usr/bin/env python3
"""Real PTY checks for explicit directory and standalone-file startup."""
import fcntl
import os
from pathlib import Path
import pty
import select
import signal
import struct
import subprocess
import tempfile
import termios
import time

BINARY = (Path(__file__).resolve().parents[1] / "target/debug/forge").resolve()

class Session:
    def __init__(self, cwd, target, home):
        self.pid, self.fd = pty.fork()
        self.output = bytearray()
        if self.pid == 0:
            os.chdir(cwd)
            os.execve(str(BINARY), [str(BINARY), str(target)], {
                **os.environ, "TERM": "xterm-256color", "FORGE_HOME": str(home),
                "DISPLAY": "", "WAYLAND_DISPLAY": "",
            })
        fcntl.ioctl(self.fd, termios.TIOCSWINSZ, struct.pack("HHHH", 30, 140, 0, 0))

    def drain(self, duration=.2):
        end = time.monotonic() + duration
        while time.monotonic() < end:
            if select.select([self.fd], [], [], max(0, end-time.monotonic()))[0]:
                try:
                    data = os.read(self.fd, 65536)
                except OSError:
                    break
                if not data:
                    break
                self.output.extend(data)
        assert b"panicked at" not in self.output

    def wait(self, predicate, description):
        deadline = time.monotonic() + 8
        while time.monotonic() < deadline:
            self.drain()
            if predicate():
                return
        raise AssertionError((description, bytes(self.output[-2500:])))

    def see(self, value):
        self.wait(lambda: value in self.output, value)

    def send(self, value):
        os.write(self.fd, value)
        self.drain()

    def exit(self):
        deadline = time.monotonic() + 6
        while time.monotonic() < deadline:
            self.drain()
            pid, status = os.waitpid(self.pid, os.WNOHANG)
            if pid:
                self.pid = None
                assert os.waitstatus_to_exitcode(status) == 0, status
                return
        raise AssertionError(("did not exit", bytes(self.output[-2500:])))

    def close(self):
        if self.pid:
            try:
                os.kill(self.pid, signal.SIGTERM)
                os.waitpid(self.pid, 0)
            except ProcessLookupError:
                pass
        os.close(self.fd)

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.close()

with tempfile.TemporaryDirectory(prefix="forge-open-") as directory:
    base = Path(directory)
    repo = base / "repo"
    sub = repo / "sub dir"
    sub.mkdir(parents=True)
    subprocess.run(["git", "init", "-q", str(repo)], check=True)
    (repo / "outside-only.txt").write_text("outside")
    (sub / "inside-only.txt").write_text("inside")
    home = base / "forge-home"

    with Session(base, sub.relative_to(base), home) as session:
        session.see(b"AGENT SESSIONS")
        session.send(b"\x1b[1;4D")
        session.see(b"inside-only.txt")
        assert b"outside-only.txt" not in session.output
        session.send(b"\x11")
        session.send(b"\r")
        session.exit()
    print("PASS: explicit relative directory respects nested Git workspace root")

    draft = sub / "new config.json"
    with Session(base, draft, home) as session:
        session.see(b"Ctrl+O Workspace")
        assert not draft.exists()
        assert b"inside-only.txt" not in session.output
        session.send(b"hello")
        session.send(b"\x11")
        session.see(b"Discard")
        assert not draft.exists()
        session.send(b"\x13") # save and close
        session.exit()
        assert draft.read_text() == "hello"
    print("PASS: standalone new file stays absent until save; dirty close saves and exits")

    empty = sub / "empty.txt"
    with Session(base, empty, home) as session:
        session.see(b"Ctrl+O Workspace")
        session.send(b"\x13")
        session.wait(empty.exists, "empty file created")
        assert empty.read_bytes() == b""
        session.send(b"\x11")
        session.exit()
    print("PASS: explicit save creates an empty new file")

    discard = sub / "discard.txt"
    with Session(base, discard, home) as session:
        session.see(b"Ctrl+O Workspace")
        session.send(b"not saved")
        session.send(b"\x11")
        session.see(b"Discard")
        session.send(b"d")
        session.exit()
        assert not discard.exists()
    print("PASS: discarding new draft leaves no file")

    with Session(base, draft, home) as session:
        session.see(b"Ctrl+O Workspace")
        session.send(b"prefix ")
        session.send(b"\x0f") # Ctrl+O: activate parent workspace, retain editor
        session.send(b"\x13")
        session.wait(lambda: draft.read_text() == "prefix hello", "saved draft after workspace promotion")
        session.send(b"\x1b")
        session.see(b"Ctrl-E Edit text")
        session.send(b"\x11")
        session.send(b"\r")
        session.exit()
    print("PASS: Ctrl+O activates the parent workspace without losing the editor draft")

    binary = sub / "binary.bin"
    binary.write_bytes(b"a\x00b")
    for bad in [binary, sub / "missing parent" / "new.txt"]:
        result = subprocess.run([str(BINARY), str(bad)], capture_output=True, timeout=5)
        assert result.returncode != 0, result
        assert b"\x1b[?1049h" not in result.stdout, result
    print("PASS: invalid and binary paths rejected before entering the TUI")
