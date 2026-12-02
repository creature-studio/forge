#!/usr/bin/env python3
"""Real PTY: default transient tab and visible header docking controls."""
from pathlib import Path
import os
import tempfile
import time

helper = Path(__file__).with_name("smoke-blame.py").resolve()
scope = {"__file__": str(helper)}
exec(compile(helper.read_text().split("\nwith tempfile.TemporaryDirectory", 1)[0],
             str(helper), "exec"), scope)
Terminal = scope["Terminal"]

with tempfile.TemporaryDirectory(prefix="forge-visible-layout-") as tmp:
    root = Path(tmp, "repo")
    root.mkdir()
    (root / "alpha.txt").write_text("ALPHA-SOURCE\n")
    (root / "beta.txt").write_text("BETA-SOURCE\n")
    terminal = Terminal(root, {**os.environ, "FORGE_HOME": str(Path(tmp, "config", "forge")),
                              "FORGE_ICONS": "builtin", "DISPLAY": "", "WAYLAND_DISPLAY": ""})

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

    def has(fragment):
        return wait(lambda s: fragment in s, fragment)

    def select_file(name):
        rows = has(name).splitlines()
        for y, row in enumerate(rows):
            x = row.find(name)
            if 0 <= x < 30:
                click(x + 1, y)
                return
        raise AssertionError("Missing sidebar row: " + name)

    def header_button(label):
        row = has("Terminal:").splitlines()[0]
        click(row.index(label) + 1, 0)

    def transient(name, marker):
        screen = wait(lambda s: marker in s and any(name in r[35:] and "Preview" not in r and "×" not in r for r in s.splitlines()[1:4]), "visible transient " + name)
        return screen

    def dimensions(filename):
        p = root / filename
        wait(lambda _: p.exists() and len(p.read_text().split()) == 2, filename)
        return tuple(map(int, p.read_text().split()))

    try:
        select_file("alpha.txt")
        transient("alpha.txt", "ALPHA-SOURCE")
        select_file("beta.txt")
        screen = transient("beta.txt", "BETA-SOURCE")
        assert "alpha.txt" not in screen.splitlines()[1][35:], screen
        header_button("Right")
        time.sleep(.5)
        terminal.send(b"export FORGE_VISIBLE=alive; stty size > right-size\r")
        right = dimensions("right-size")
        header_button("Bottom")
        terminal.send(b"stty size > bottom-size; printf '%s' \"$FORGE_VISIBLE\" > retained\r")
        bottom = dimensions("bottom-size")
        wait(lambda _: (root / "retained").exists() and (root / "retained").read_text() == "alive", "same shell")
        assert right[0] > bottom[0] and right[1] < bottom[1], (right, bottom)
        print(f"PASS: transient tabs visible before Pin; header Right={right}, Bottom={bottom}; live shell retained")
        header_button("Right")
        screen = wait(lambda s: "Terminal:" in s and "BETA-SOURCE" in s, "right-docked view")
        print("\nACTUAL PTY SCREEN (first 12 rows):")
        print("\n".join(screen.splitlines()[:12]))
    finally:
        terminal.close()
