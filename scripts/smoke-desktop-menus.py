#!/usr/bin/env python3
"""Real PTY: shared command menus and nonduplicated Agent session navigation."""
from pathlib import Path
import os
import tempfile
import time

helper = Path(__file__).with_name("smoke-blame.py").resolve()
scope = {"__file__": str(helper)}
exec(compile(helper.read_text().split("\nwith tempfile.TemporaryDirectory", 1)[0], str(helper), "exec"), scope)
Terminal = scope["Terminal"]

with tempfile.TemporaryDirectory(prefix="forge-menus-") as tmp:
    root = Path(tmp, "repo")
    root.mkdir()
    (root / "alpha.txt").write_text("ALPHA_SOURCE\n")
    terminal = Terminal(root, {**os.environ, "FORGE_HOME": str(Path(tmp, "config", "forge")), "FORGE_ICONS": "builtin", "DISPLAY": "", "WAYLAND_DISPLAY": ""})

    def wait(predicate, label):
        deadline = time.monotonic() + 8
        while time.monotonic() < deadline:
            screen = terminal.capture()
            if predicate(screen):
                return screen
            time.sleep(.1)
        raise AssertionError(f"Missing {label}:\n{terminal.capture()}")

    def click(x, y):
        terminal.send(f"\x1b[<0;{x+1};{y+1}M".encode())
        terminal.send(f"\x1b[<0;{x+1};{y+1}m".encode())

    def header(label):
        screen = wait(lambda s: label in s.splitlines()[0], label)
        click(screen.splitlines()[0].index(label) + 1, 0)

    def hit(label, sidebar=False):
        screen = wait(lambda s: any(label in (r[:24] if sidebar else r) for r in s.splitlines()), label)
        for y, row in enumerate(screen.splitlines()):
            if label in (row[:24] if sidebar else row):
                click(row.index(label) + 1, y)
                return

    def esc():
        terminal.send(b"\x1b")

    try:
        header(" File ")
        screen = wait(lambda s: "New file" in s and "New directory" in s, "File menu commands")
        assert "Find file by fuzzy name" not in screen, screen
        esc()
        header(" Go ")
        screen = wait(lambda s: "Find file by fuzzy name" in s, "Go menu commands")
        assert "New directory" not in screen, screen
        terminal.send(b"\r")
        wait(lambda s: "Find file" in s and "fuzzy name" in s, "existing file picker")
        esc()
        header(" Agent ")
        wait(lambda s: "AGENT SESSIONS" in s and "No sessions in this project" in s, "Agent desktop")
        hit("New shell", True)
        wait(lambda s: "bash" in s.splitlines()[1][25:], "first session title")
        terminal.send(b"export FORGE_MENU_TOKEN=first\r")
        hit("New shell", True)
        wait(lambda s: sum("bash" in r[:24] for r in s.splitlines()) >= 2, "two session entries")
        terminal.send(b"export FORGE_MENU_TOKEN=second\r")
        screen = terminal.capture()
        assert screen.splitlines()[1][25:].count("bash") == 1, screen
        rows = screen.splitlines()
        y = next(i for i,r in enumerate(rows) if "bash" in r[:24])
        click(rows[y].index("bash")+1, y)
        marker = Path(tmp,"first")
        terminal.send(("printf '%s' \"$FORGE_MENU_TOKEN\" > " + str(marker) + "\r").encode())
        wait(lambda _: marker.exists() and marker.read_text() == "first", "sidebar switches original shell")
        header(" Go ")
        wait(lambda s: "Find file by fuzzy name" in s, "menu from Agent")
        terminal.send(b"\r")
        wait(lambda s: "EXPLORER" in s and "Find file" in s, "file action routes to Files")
        esc()
        header(" Agent ")
        marker2 = Path(tmp,"retained")
        terminal.send(("printf '%s' \"$FORGE_MENU_TOKEN\" > " + str(marker2) + "\r").encode())
        wait(lambda _: marker2.exists() and marker2.read_text() == "first", "session retained through menu")
        print("PASS: File/Go categories, existing command execution, one Agent header, sidebar session selection, shared menu routing and retained PTY")
    finally:
        terminal.close()
