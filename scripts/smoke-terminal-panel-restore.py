#!/usr/bin/env python3
"""Exercise saved terminal layouts and restore policies across Agent desktop restarts."""
import json
import os
from pathlib import Path
import subprocess as sp
import tempfile
import time

binary = Path(__file__).resolve().parents[1] / "target/debug/forge"
with tempfile.TemporaryDirectory(prefix="forge-panel-restore-") as tmp:
    base = Path(tmp)
    project = base / "project"
    project.mkdir()
    (project / "panel-marker.txt").write_text("panel fixture\n")
    home = base / "state"
    env = {**os.environ, "FORGE_HOME": str(home), "FORGE_ICONS": "builtin"}
    sock = f"forge-panel-restore-{os.getpid()}"

    def tm(*args, check=True):
        return sp.run(["tmux", "-L", sock, *args], env=env, capture_output=True, text=True, check=check)

    def screen():
        return tm("capture-pane", "-pt", "ui").stdout

    def wait(predicate, description):
        deadline = time.monotonic() + 8
        while time.monotonic() < deadline:
            if predicate():
                return
            time.sleep(.1)
        raise AssertionError(description + "\n" + screen())

    def key(*keys):
        tm("send-keys", "-t", "ui", *keys)
        time.sleep(.2)

    def start():
        tm("-f", "/dev/null", "new-session", "-d", "-s", "ui", "-x", "120", "-y", "36",
           "-c", str(project), str(binary))
        wait(lambda: "panel-marker.txt" in screen(), "restart opens Files")
        assert "PANEL_ready" not in screen()

    def quit():
        key("C-q", "Enter")
        wait(lambda: tm("has-session", "-t", "ui", check=False).returncode != 0, "Forge exit")

    def state():
        return json.loads(next(home.glob("workspaces/*/terminals.json")).read_text())

    def shell_marker(name):
        tm("send-keys", "-t", "ui", "-l", rf"printf 'PANEL_%s\n' {name}")
        key("Enter")
        wait(lambda: f"PANEL_{name}" in screen(), "live shell")

    try:
        start()
        key("F8")
        shell_marker("ready")
        key("F11")
        wait(lambda: "PANEL_ready" in screen() and "panel-marker.txt" not in screen(), "Agent owns viewport")
        key("S-F8")
        shell_marker("second")
        quit()
        assert state()["maximized"] is False and state()["visible"] is True
        assert len(state()["tabs"]) == 2

        # F11 is inert in Agent. Import a legacy maximized layout and ensure
        # switching sessions in the full desktop preserves the saved flag.
        path = next(home.glob("workspaces/*/terminals.json"))
        saved = state()
        saved["maximized"] = True
        path.write_text(json.dumps(saved))
        start()
        key("F8")
        wait(lambda: "PANEL_second" in screen(), "auto restore active session")
        key("F12")
        wait(lambda: "PANEL_ready" in screen(), "restore other session")
        key("F11")
        assert "panel-marker.txt" not in screen()
        quit()
        assert state()["maximized"] is True and state()["visible"] is True

        start()
        key("F8")
        wait(lambda: "PANEL_ready" in screen(), "persist switched session")
        key("F8")
        wait(lambda: "panel-marker.txt" in screen(), "return to Files")
        quit()
        assert state()["visible"] is False
        start()
        key("F8")
        wait(lambda: "PANEL_ready" in screen(), "hidden sessions reopen on demand")
        quit()

        config = home / "config.toml"
        config.write_text('terminal_restore = "ask"\n')
        start()
        key("F8")
        wait(lambda: "Relaunch " in screen() and "process cwd" in screen(), "confirmation before PTY")
        key("Escape")
        assert "PANEL_ready" not in screen()
        quit()

        saved = state()
        saved["visible"] = True
        path.write_text(json.dumps(saved))
        config.write_text('terminal_restore = "manual"\n')
        start()
        key("F8")
        shell_marker("fresh")
        assert "PANEL_ready" not in screen() and "PANEL_second" not in screen()
        quit()
        print("PASS: Agent restores two tabs on entry, preserves legacy maximize and visibility, respects Ask and Manual")
    finally:
        tm("kill-server", check=False)
