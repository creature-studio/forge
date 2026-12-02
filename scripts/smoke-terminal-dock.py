#!/usr/bin/env python3
"""Real PTY: docking, live shell identity, horizontal resize and returning to bottom."""
import os
from pathlib import Path
import tempfile
import time

helper = Path(__file__).with_name("smoke-blame.py").resolve()
scope = {"__file__": str(helper)}
exec(compile(helper.read_text().split("\nwith tempfile.TemporaryDirectory", 1)[0],
             str(helper), "exec"), scope)
Terminal = scope["Terminal"]

with tempfile.TemporaryDirectory(prefix="forge-terminal-dock-") as tmp:
    root = Path(tmp, "repo")
    root.mkdir()
    (root / "workspace.txt").write_text("dock-workspace-marker\n")
    env = {**os.environ, "FORGE_HOME": str(Path(tmp, "config", "forge")),
           "FORGE_ICONS": "builtin", "DISPLAY": "", "WAYLAND_DISPLAY": ""}
    terminal = Terminal(root, env)

    def wait(predicate, label):
        deadline = time.monotonic() + 8
        while time.monotonic() < deadline:
            screen = terminal.capture()
            if predicate(screen):
                return screen
            time.sleep(.1)
        raise AssertionError(f"Missing {label}:\n{terminal.capture()}")

    def mouse(code, x, y, up=False):
        terminal.send(f"\x1b[<{code};{x+1};{y+1}{'m' if up else 'M'}".encode())

    def click_button(glyph):
        rows = wait(lambda s: any(glyph in row and "×" in row for row in s.splitlines()),
                    f"dock button {glyph}").splitlines()
        y = next(i for i, row in enumerate(rows) if glyph in row and "×" in row)
        x = rows[y].rindex(glyph)
        mouse(0, x, y)
        mouse(0, x, y, True)

    def shell(command):
        terminal.send(command.encode() + b"\r")

    def dimensions(filename):
        p = root / filename
        wait(lambda _: p.exists() and len(p.read_text().split()) == 2, filename)
        return tuple(map(int, p.read_text().split()))

    try:
        wait(lambda s: "workspace.txt" in s, "workspace")
        row = terminal.capture().splitlines()[0]
        x = row.index("Bottom") + 1
        mouse(0, x, 0)
        mouse(0, x, 0, True)
        time.sleep(.5)
        shell("PS1='DOCK_TEST> '; export FORGE_DOCK_TOKEN=retained; stty size > bottom-size")
        bottom = dimensions("bottom-size")
        click_button("▥")
        shell("stty size > right-size; printf '%s' \"$FORGE_DOCK_TOKEN\" > retained")
        right = dimensions("right-size")
        wait(lambda _: (root / "retained").exists() and (root / "retained").read_text() == "retained",
             "live shell retained")
        assert right[0] > bottom[0] and right[1] < bottom[1], (bottom, right)
        x = terminal.width - right[1] - 1
        mouse(0, x, 12)
        mouse(32, x + 4, 12)
        mouse(0, x + 4, 12, True)
        shell("stty size > resized-size")
        resized = dimensions("resized-size")
        assert resized[1] < right[1] and resized[0] == right[0], (right, resized)
        click_button("▤")
        shell("stty size > returned-size; printf '%s' \"$FORGE_DOCK_TOKEN\" > retained-again")
        returned = dimensions("returned-size")
        assert returned == bottom, (bottom, returned)
        wait(lambda _: (root / "retained-again").exists() and (root / "retained-again").read_text() == "retained",
             "shell retained after returning")
        print(f"PASS: bottom={bottom}, right={right}, resized={resized}, returned={returned}; same shell")
    finally:
        terminal.close()
