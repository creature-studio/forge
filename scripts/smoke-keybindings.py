#!/usr/bin/env python3
"""Real terminal: Ctrl-E, F4 rebind UI, persisted binding after process restart."""
import os
from pathlib import Path
import subprocess as sp
import tempfile
import time

binary = Path(__file__).resolve().parents[1] / "target/debug/forge"
with tempfile.TemporaryDirectory(prefix="forge-keys-") as folder:
    base = Path(folder)
    root = base / "workspace"
    root.mkdir()
    (root / "a.txt").write_text("original")
    config = base / "forge"
    env = {**os.environ, "FORGE_HOME": str(config), "FORGE_ICONS": "builtin"}
    sock = "forge-keys-" + str(os.getpid())

    def tm(*args, check=True):
        return sp.run(["tmux", "-L", sock, *args], env=env, text=True,
                      capture_output=True, check=check)

    def key(*args):
        tm("send-keys", "-t", "ui", *args)
        time.sleep(.25)

    def screen():
        return tm("capture-pane", "-pt", "ui").stdout

    def wait(marker, *additional):
        for _ in range(80):
            current = screen()
            if marker in current and all(text in current for text in additional):
                return
            time.sleep(.1)
        raise AssertionError(marker + "\n" + screen())

    def start():
        tm("-f", "/dev/null", "new-session", "-d", "-s", "ui", "-x", "120",
           "-y", "35", "-c", str(root), str(binary))
        wait("original")

    def quit():
        key("C-q", "Enter")
        for _ in range(80):
            if tm("has-session", "-t", "ui", check=False).returncode:
                return
            time.sleep(.1)
        raise AssertionError("Forge did not exit")

    try:
        start()
        key("C-e")
        wait("Editor · Ctrl+S save", "a.txt", "original")
        key("F4")
        wait("CONTEXT")
        key("Escape")
        key("Escape")
        key("F4")
        wait("CONTEXT")
        tm("send-keys", "-t", "ui", "-l", "Edit file")
        time.sleep(.3)
        key("Enter")
        key("C-p")
        wait("Already bound")
        key("F6")
        assert "edit=F6" in (config / "keybindings.conf").read_text()
        key("Escape")
        key("F6")
        wait("Editor · Ctrl+S save", "a.txt", "original")
        key("Escape")
        quit()

        start()
        key("F6")
        wait("Editor · Ctrl+S save", "a.txt", "original")
        key("Escape")
        quit()
        assert (root / "a.txt").read_text() == "original"
        print("PASS: Ctrl-E edit, F4 settings, conflict rejection, live rebind, and binding reload after restart")
    finally:
        tm("kill-server", check=False)
