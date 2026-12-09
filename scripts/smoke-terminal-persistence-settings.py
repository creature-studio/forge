#!/usr/bin/env python3
"""Real Forge settings, process retention and reattachment, without env opt-in."""
import os
from pathlib import Path
import runpy
import subprocess
import tempfile
import time

helper = Path(__file__).with_name("smoke-blame.py").resolve()
scope = {"__file__": str(helper)}
exec(compile(helper.read_text().split("\nwith tempfile.TemporaryDirectory", 1)[0], str(helper), "exec"), scope)
Terminal = scope["Terminal"]
request = runpy.run_path(str(Path(__file__).with_name("smoke-terminal-runtime.py")))["request"]
binary = Path(__file__).resolve().parents[1] / "target/debug/forge"

with tempfile.TemporaryDirectory(prefix="forge-persistence-settings-") as tmp:
    root = Path(tmp, "repo")
    root.mkdir()
    subprocess.run(["git", "init", "-q", str(root)], check=True)
    home = Path(tmp, "home")
    home.mkdir()
    config = home / "config.toml"
    config.write_text('other_option = "preserved"\nterminal_restore = "auto"\n')
    env = dict(os.environ, FORGE_HOME=str(home), FORGE_ICONS="builtin",
               DISPLAY="", WAYLAND_DISPLAY="", SHELL="/bin/sh")
    env.pop("FORGE_PERSISTENT_TERMINALS", None)
    sock = home / "runtime" / "host.sock"
    terminal = None
    sid = None
    def wait(predicate, label):
        end = time.monotonic() + 8
        while time.monotonic() < end:
            screen = terminal.capture()
            if predicate(screen):
                return screen
            time.sleep(.05)
        raise AssertionError(f"Missing {label}:\n{terminal.capture()}")
    def cli(*args):
        return subprocess.run([str(binary), "runtime", *args], env=env, capture_output=True, text=True, timeout=10)
    def select_setting(label):
        terminal.send(b"\x1b[H")
        for _ in range(35):
            if "› " + label in terminal.capture():
                return
            terminal.send(b"\x1b[B")
        raise AssertionError(terminal.capture())
    try:
        terminal = Terminal(root, env)
        terminal.send(b"\x1b[20~") # F9
        wait(lambda s: "Settings" in s, "settings")
        select_setting("Keep sessions in background")
        assert "[ Off ]" in terminal.capture()
        terminal.send(b"\r")
        wait(lambda s: 'terminal_persistence = "agents"' in config.read_text(), "agents saved")
        terminal.send(b"\r")
        wait(lambda s: 'terminal_persistence = "all"' in config.read_text(), "all saved")
        assert 'other_option = "preserved"' in config.read_text()
        terminal.send(b"\x1b")
        terminal.send(b"\x1b[1;4C")
        wait(lambda s: "AGENT SESSIONS" in s, "agent desktop")
        rows = wait(lambda s: any("+ Shell" in r[:24] for r in s.splitlines()), "shell launch action").splitlines()
        y = next(i for i, row in enumerate(rows) if "+ Shell" in row[:24])
        x = rows[y].index("+ Shell")
        terminal.send(f"\x1b[<0;{x+1};{y+1}M".encode())
        terminal.send(f"\x1b[<0;{x+1};{y+1}m".encode())
        wait(lambda s: sock.exists(), "runtime started")
        terminal.send(b"printf 'persistence-%s\\n' ready\r")
        wait(lambda s: "persistence-ready" in s, "live shell")
        result, _ = request(sock, "List")
        assert len(result["Sessions"]) == 1, result
        session = result["Sessions"][0]
        sid, pid = session["id"], session["pid"]
        terminal.send(b"\x11")
        wait(lambda s: "keep running" in s, "accurate exit confirmation")
        terminal.send(b"\r")
        end = time.monotonic() + 5
        while True:
            result = os.waitpid(terminal.pid, os.WNOHANG)
            if result[0]:
                assert os.waitstatus_to_exitcode(result[1]) == 0
                break
            assert time.monotonic() < end, "Forge did not exit"
            time.sleep(.05)
        os.close(terminal.master)
        terminal = None
        result, _ = request(sock, "List")
        assert result["Sessions"][0]["pid"] == pid
        terminal = Terminal(root, env)
        terminal.send(b"\x1b[1;4C")
        wait(lambda s: "persistence-ready" in s, "reattached original screen")
        result, _ = request(sock, "List")
        assert len(result["Sessions"]) == 1
        assert result["Sessions"][0]["id"] == sid
        assert result["Sessions"][0]["pid"] == pid
        terminal.send(b"\x1b[20~")
        wait(lambda s: "Settings" in s, "settings reopened")
        select_setting("Keep sessions in background")
        terminal.send(b"\r")
        wait(lambda s: 'terminal_persistence = "off"' in config.read_text(), "off saved")
        result, _ = request(sock, "List")
        assert result["Sessions"][0]["pid"] == pid, "changing preference terminated existing session"
        print("PASS: Settings Off -> Agents -> All -> Off; saved preference drives runtime without env opt-in; exit confirms retention; same PID reattaches; changing settings preserves existing PTY", flush=True)
    finally:
        if terminal:
            terminal.close()
        if sid:
            cli("terminate", sid)
        cli("stop")
