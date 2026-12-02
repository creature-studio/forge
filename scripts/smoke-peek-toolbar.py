#!/usr/bin/env python3
"""Real PTY: Peek toolbar hover labels, navigation and exact hunk mouse writes."""
from pathlib import Path
import os
import subprocess
import tempfile
import time

helper = Path(__file__).with_name("smoke-blame.py").resolve()
scope = {"__file__": str(helper)}
exec(compile(helper.read_text().split("\nwith tempfile.TemporaryDirectory", 1)[0],
             str(helper), "exec"), scope)
Terminal = scope["Terminal"]

with tempfile.TemporaryDirectory(prefix="forge-peek-toolbar-") as tmp:
    root = Path(tmp, "repo")
    root.mkdir()
    source = root / "a.txt"
    base = "".join(f"source line {i:02}\n" for i in range(1, 45))
    edited = base.replace("source line 02", "first change").replace("source line 06", "second change")
    source.write_text(base)
    def git(*args):
        return subprocess.run(["git", *args], cwd=root, check=True, capture_output=True).stdout
    git("init", "-qb", "main")
    git("add", "a.txt")
    git("-c", "user.name=Forge Test", "-c", "user.email=forge@example.invalid", "commit", "-qm", "base")
    source.write_text(edited)
    terminal = Terminal(root, {**os.environ, "FORGE_HOME": str(Path(tmp, "cfg", "forge")),
                              "FORGE_ICONS": "builtin", "DISPLAY": "", "WAYLAND_DISPLAY": ""})
    def wait(predicate, label):
        end = time.monotonic() + 8
        while time.monotonic() < end:
            screen = terminal.capture()
            if predicate(screen):
                return screen
            time.sleep(.1)
        raise AssertionError(f"Missing {label}:\n{terminal.capture()}")
    def has(text):
        return wait(lambda screen: text in screen, text)
    def mouse(code, x, y, up=False):
        terminal.send(f"\x1b[<{code};{x+1};{y+1}{'m' if up else 'M'}".encode())
    def move(x, y):
        mouse(35, x, y)
    def click(x, y):
        mouse(0, x, y)
        mouse(0, x, y, True)
    def button(glyph):
        rows = wait(lambda s: any("Changes" in row and glyph in row and "×" in row for row in s.splitlines()), "Peek toolbar").splitlines()
        y = next(i for i, row in enumerate(rows) if "Changes" in row and glyph in row and "×" in row)
        return rows[y].rindex(glyph), y
    def hover(glyph, label):
        move(*button(glyph))
        has(label)
    try:
        has("F7 Peek")
        screen = has("first change")
        rows = screen.splitlines()
        y = next(i for i, row in enumerate(rows) if "2│first change" in row)
        click(rows[y].index("2│first change"), y)
        has("Change 1/2")
        before = git("diff", "--cached")
        for glyph, label in [("+", "Stage Change"), ("↶", "Discard Change"), ("↓", "Next Change"), ("↑", "Previous Change"), ("×", "Close Peek")]:
            hover(glyph, label)
            assert git("diff", "--cached") == before
            assert source.read_text() == edited
        move(0, 0)
        wait(lambda s: "Close Peek" not in s, "hover cleared")
        print("PASS: real mouse hover hints for all five buttons; no Git writes")
        click(*button("↓"))
        has("Change 2/2")
        click(*button("↑"))
        has("Change 1/2")
        click(*button("↶"))
        has("Discard this change")
        terminal.send(b"\x1b")
        assert source.read_text() == edited
        click(*button("+"))
        wait(lambda s: b"first change" in git("diff", "--cached"), "first hunk staged")
        staged = git("diff", "--cached")
        assert b"second change" not in staged
        assert source.read_text() == edited
        print("PASS: real mouse next/previous, discard confirmation and exact hunk Stage")
    finally:
        terminal.close()
