#!/usr/bin/env python3
"""Real restart preserves unreadable state, and ended PTY history stays searchable."""
import json
import os
from pathlib import Path
import subprocess as sp
import tempfile
import time

binary = Path(__file__).resolve().parents[1] / "target/debug/forge"
with tempfile.TemporaryDirectory(prefix="forge-recovery-edges-") as tmp:
    base = Path(tmp)
    project = base / "project"
    project.mkdir()
    (project / "marker.txt").write_text("fixture\n")
    home = base / "state"
    env = {**os.environ, "FORGE_HOME": str(home), "FORGE_ICONS": "builtin"}
    sock = f"forge-recovery-edges-{os.getpid()}"

    def tm(*args, check=True):
        return sp.run(["tmux", "-L", sock, *args], env=env, capture_output=True, text=True, check=check)

    def screen():
        return tm("capture-pane", "-pt", "ui").stdout

    def wait(predicate, message):
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline:
            if predicate():
                return
            time.sleep(.1)
        raise AssertionError(message + "\n" + screen())

    def key(*args):
        tm("send-keys", "-t", "ui", *args)
        time.sleep(.2)

    def literal(value):
        tm("send-keys", "-t", "ui", "-l", value)

    def click(x, y):
        for suffix in ("M", "m"):
            literal(f"\x1b[<0;{x+1};{y+1}{suffix}")
            time.sleep(.08)

    def start():
        tm("-f", "/dev/null", "new-session", "-d", "-s", "ui", "-x", "120", "-y", "36",
           "-c", str(project), str(binary))
        wait(lambda: "marker.txt" in screen(), "workspace")

    def quit():
        key("C-q", "Enter")
        deadline = time.monotonic() + 8
        while time.monotonic() < deadline:
            if tm("has-session", "-t", "ui", check=False).returncode:
                return
            time.sleep(.1)
        raise AssertionError("Forge did not exit\n" + screen())

    try:
        start()
        key("F8")
        literal("printf 'EXITED_HISTORY_%s\\n' marker; exit")
        key("Enter")
        wait(lambda: "EXITED_HISTORY_marker" in screen() and any("×" in row[:24] for row in screen().splitlines()), "ended PTY with retained output")
        rows = [(i, row.index(" / ")) for i, row in enumerate(screen().splitlines()) if " / " in row and row.rstrip().endswith(" ?")]
        assert rows, screen()
        y, x = rows[-1]
        click(x+1, y)
        wait(lambda: "Find:" in screen(), "ended terminal search open")
        literal("EXITED_HISTORY_marker")
        wait(lambda: "Find: EXITED_HISTORY_marker" in screen() and "1/1" in screen(), "ended terminal search result")
        key("Escape")
        wait(lambda: "Find:" not in screen(), "ended terminal search dismissed")
        key("F8")
        quit()
        print("PASS: actual ended PTY remains searchable; Escape returns host focus", flush=True)

        path = next(home.glob("workspaces/*/workspace.json"))
        value = json.loads(path.read_text())
        value["version"] = 999
        original = json.dumps(value).encode()
        path.write_bytes(original)
        terminals = path.with_name("terminals.json")
        terminals.write_bytes(b"{broken terminal history")
        start()
        key("F8")
        literal("printf 'NEW_SHELL_%s\\n' works")
        key("Enter")
        wait(lambda: "NEW_SHELL_works" in screen(), "new shell usable")
        key("F8")
        quit()
        assert path.read_bytes() == original
        assert terminals.read_bytes() == b"{broken terminal history"
        print("PASS: incompatible layout and corrupt terminal state retained byte-for-byte after normal exit", flush=True)
    finally:
        tm("kill-server", check=False)
