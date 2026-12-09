#!/usr/bin/env python3
"""Browse to a workspace without typing its path, in an isolated real terminal."""
from pathlib import Path
import os
import subprocess as sp
import tempfile
import time

BINARY = Path(__file__).resolve().parents[1] / "target/debug/forge"

with tempfile.TemporaryDirectory(prefix="forge-picker-") as folder:
    scratch = Path(folder)
    root = scratch / "start"
    target = root / "projects" / "demo"
    target.mkdir(parents=True)
    (root / ".hidden-project").mkdir()
    (target / "unique-marker.txt").write_text("workspace selected\n")
    sock = f"forge-picker-{os.getpid()}"
    env = {
        **os.environ,
        "FORGE_HOME": str(scratch / "config" / "forge"),
        "XDG_CONFIG_HOME": str(scratch / "config"),
        "XDG_STATE_HOME": str(scratch / "state"),
        "XDG_DATA_HOME": str(scratch / "data"),
        "XDG_CACHE_HOME": str(scratch / "cache"),
        "FORGE_ICONS": "builtin",
    }

    def tm(*args, check=True):
        result = sp.run(["tmux", "-L", sock, *args], env=env, capture_output=True, text=True)
        if check and result.returncode:
            raise AssertionError(f"tmux {args}: {result.stderr}")
        return result.stdout

    def send(*keys):
        tm("send-keys", "-t", "ui", *keys)

    def screen():
        return tm("capture-pane", "-pt", "ui")

    def wait_for(*labels):
        deadline = time.monotonic() + 8
        while time.monotonic() < deadline:
            value = screen()
            if all(label in value for label in labels):
                return value
            time.sleep(.07)
        raise AssertionError(f"Missing {labels}:\n{screen()}")

    try:
        tm("-f", "/dev/null", "new-session", "-d", "-s", "ui", "-x", "110", "-y", "32",
           "-c", str(root), str(BINARY))
        time.sleep(1.0)
        send("M-o")
        wait_for("Workspaces", "Open Folder")
        send("Enter")
        picker = wait_for("Open Folder", "PLACES", "FOLDERS", "projects/")
        assert ".hidden-project/" not in picker
        print("PICKER SCREEN:\n" + picker)
        send("C-h")
        wait_for(".hidden-project/")
        send("C-h")
        send("p", "r", "o", "j")
        wait_for("projects/")
        send("Enter")
        wait_for("Current:  " + str(root / "projects"), "demo/")
        send("Escape")
        wait_for("Workspaces", "Open Folder")
        send("Enter")
        wait_for("Open Folder", "projects/")
        send("p", "r", "o", "j")
        time.sleep(.12)
        send("Enter")
        wait_for("Current:  " + str(root / "projects"), "demo/")
        send("d", "e", "m", "o")
        time.sleep(.12)
        send("Enter")
        wait_for("Current:  " + str(target), "No subfolders")
        send("Enter")
        wait_for("unique-marker.txt")
        assert "PLACES" not in screen()
        print("PASS: real-terminal workspace browse, hidden toggle, filter, cancel and confirm")
    finally:
        tm("kill-server", check=False)
