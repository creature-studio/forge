#!/usr/bin/env python3
"""Real restart: restore visible normal/maximized or hidden panel and respect policy."""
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

    def start(expected="hidden"):
        tm("-f", "/dev/null", "new-session", "-d", "-s", "ui", "-x", "120", "-y", "36",
           "-c", str(project), str(binary))
        if expected == "hidden":
            wait(lambda: "panel-marker.txt" in screen(), "workspace initially visible")
            assert "Restored terminal history" not in screen()
        elif expected == "max":
            wait(lambda: "Restored terminal history" in screen() and "panel-marker.txt" not in screen(), "auto restore maximized")
        elif expected == "normal":
            wait(lambda: "Restored terminal history" in screen() and "panel-marker.txt" in screen(), "auto restore normal")
        elif expected == "ask":
            wait(lambda: "Restore " in screen() and "panel-marker.txt" in screen(), "confirmation before PTY")
            assert "Restored terminal history" not in screen()


    def quit(visible=False):
        if visible:
            # Existing host shortcut: release PTY focus without hiding panel.
            tm("send-keys", "-t", "ui", "-l", "\x1b[9;6u")
            time.sleep(.2)
        key("q")
        deadline = time.monotonic() + 8
        while time.monotonic() < deadline:
            if tm("has-session", "-t", "ui", check=False).returncode:
                return
            time.sleep(.1)
        raise AssertionError("Forge did not exit\n"+screen())

    def state():
        p = next(home.glob("workspaces/*/terminals.json"))
        return json.loads(p.read_text())

    def shell_marker():
        tm("send-keys", "-t", "ui", "-l", r"printf 'PANEL_%s\n' ready")
        key("Enter")
        wait(lambda: "PANEL_ready" in screen(), "live shell")

    try:
        start()
        key("F8")
        shell_marker()
        key("F11")
        wait(lambda: "panel-marker.txt" not in screen(), "maximized hides workspace")
        key("S-F8")
        shell_marker()
        assert "panel-marker.txt" not in screen()
        quit(visible=True)
        assert state()["maximized"] is True and state()["visible"] is True
        assert len(state()["tabs"]) == 2

        start("max")
        key("F12")
        assert "panel-marker.txt" not in screen()
        key("F11")
        wait(lambda: "panel-marker.txt" in screen(), "normal panel")
        quit(visible=True)
        assert state()["maximized"] is False and state()["visible"] is True

        start("normal")
        key("F8")
        quit()
        assert state()["visible"] is False
        start("hidden")
        key("F8")
        wait(lambda: "Restored terminal history" in screen() and "panel-marker.txt" in screen(), "hidden panel can reopen")
        quit(visible=True)

        config = home / "config.toml"
        config.write_text('terminal_restore = "ask"\n')
        start("ask")
        key("Escape")
        assert "Restored terminal history" not in screen()
        quit()

        # Simulate last visible state for Manual policy without launching.
        path = next(home.glob("workspaces/*/terminals.json"))
        saved = state()
        saved["visible"] = True
        path.write_text(json.dumps(saved))
        config.write_text('terminal_restore = "manual"\n')
        start("hidden")
        quit()
        print("PASS: hidden, normal and maximized states persist; Auto restores visible panels; Ask and Manual do not execute automatically")
    finally:
        tm("kill-server", check=False)
