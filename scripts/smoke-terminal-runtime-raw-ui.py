#!/usr/bin/env python3
"""Real Forge UI reattaches a live daemon session after SIGKILL, without saved tabs."""
import os
from pathlib import Path
import runpy
import signal
import subprocess
import tempfile
import time

helper = Path(__file__).with_name("smoke-blame.py").resolve()
scope = {"__file__": str(helper)}
exec(compile(helper.read_text().split("\nwith tempfile.TemporaryDirectory", 1)[0], str(helper), "exec"), scope)
Terminal = scope["Terminal"]
request = runpy.run_path(str(Path(__file__).with_name("smoke-terminal-runtime.py")))["request"]
binary = Path(__file__).resolve().parents[1] / "target/debug/forge"

with tempfile.TemporaryDirectory(prefix="forge-raw-ui-") as tmp:
    root = Path(tmp, "repo")
    root.mkdir()
    subprocess.run(["git", "init", "-q", str(root)], check=True)
    home = Path(tmp, "home")
    home.mkdir()
    env = dict(os.environ, FORGE_HOME=str(home), FORGE_PERSISTENT_TERMINALS="1",
               FORGE_ICONS="builtin", DISPLAY="", WAYLAND_DISPLAY="", SHELL="/bin/sh")
    sock = home / "runtime" / "host.sock"
    def cli(*args):
        return subprocess.run([str(binary), "runtime", *args], env=env, capture_output=True, text=True, timeout=10)
    terminal = None
    sid = None
    def wait(predicate, label):
        end = time.monotonic() + 8
        while time.monotonic() < end:
            screen = terminal.capture()
            if predicate(screen):
                return
            time.sleep(.05)
        raise AssertionError(f"Missing {label}:\n{terminal.capture()}")
    def enter():
        terminal.send(b"\x1b[1;4C")
        wait(lambda s: "AGENT SESSIONS" in s and "RAW-KEEP" in s, "reattached session")
    try:
        assert cli("start").returncode == 0
        result, _ = request(sock, {"Create": {"program": "/bin/sh", "args": ["-i"],
            "cwd": str(root), "workspace": str(root.resolve()), "name": "RAW-KEEP",
            "rows": 24, "cols": 80}})
        sid = result["Created"]["id"]
        pid = result["Created"]["pid"]
        request(sock, {"Input": {"id": sid}}, b"export FORGE_KEEP=raw-retained\n")
        terminal = Terminal(root, env)
        enter()
        terminal.send(b"printf 'first-%s\\n' \"$FORGE_KEEP\"\r")
        wait(lambda s: "first-raw-retained" in s, "first shell output")
        os.kill(terminal.pid, signal.SIGKILL)
        os.waitpid(terminal.pid, 0)
        os.close(terminal.master)
        terminal = None
        for saved in home.rglob("terminals.json"):
            saved.unlink()
        terminal = Terminal(root, env)
        enter()
        proof = Path(tmp, "proof")
        terminal.send(f"printf '%s' \"$FORGE_KEEP\" > {proof}\r".encode())
        wait(lambda _: proof.exists() and proof.read_text() == "raw-retained", "retained environment")
        sessions, _ = request(sock, "List")
        assert len(sessions["Sessions"]) == 1, sessions
        assert sessions["Sessions"][0]["id"] == sid
        assert sessions["Sessions"][0]["pid"] == pid
        print("PASS: real Forge UI reconnects the original PID and shell environment after SIGKILL and removal of saved tabs", flush=True)
    finally:
        if terminal:
            terminal.close()
        if sid:
            cli("terminate", sid)
        cli("stop")
