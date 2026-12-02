#!/usr/bin/env python3
"""Real PTY: pinned source tabs, restoring scroll, transient preview, and closing."""
from pathlib import Path
import os
import re
import tempfile
import time

helper = Path(__file__).with_name("smoke-blame.py").resolve()
scope = {"__file__": str(helper)}
exec(compile(helper.read_text().split("\nwith tempfile.TemporaryDirectory", 1)[0],
             str(helper), "exec"), scope)
Terminal = scope["Terminal"]

with tempfile.TemporaryDirectory(prefix="forge-workspace-tabs-") as tmp:
    root = Path(tmp, "repo")
    root.mkdir()
    for name in ("alpha", "beta", "gamma"):
        (root / f"{name}.txt").write_text("".join(f"{name.upper()}-LINE-{i:03d}\n" for i in range(1, 150)))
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

    def has(fragment):
        return wait(lambda s: fragment in s, fragment)

    def mouse(code, x, y, up=False):
        terminal.send(f"\x1b[<{code};{x+1};{y+1}{'m' if up else 'M'}".encode())

    def click(x, y):
        mouse(0, x, y)
        mouse(0, x, y, True)

    def pin():
        rows = has("[Pin]").splitlines()
        y = next(i for i, row in enumerate(rows) if "[Pin]" in row)
        click(rows[y].index("[Pin]") + 2, y)

    def select_file(name):
        rows = has(name).splitlines()
        for y, row in enumerate(rows):
            x = row.find(name)
            if 0 <= x < 30:
                click(x + 1, y)
                return
        raise AssertionError("Missing sidebar row: " + name)

    def tab(name, close=False):
        rows = wait(lambda s: any(name in row and "×" in row for row in s.splitlines()), "tab " + name).splitlines()
        y = next(i for i, row in enumerate(rows) if name in row and "×" in row)
        x = rows[y].rindex(name)
        if close:
            x = rows[y].index("×", x)
        click(x, y)

    def first_alpha(screen):
        return next((int(m.group(1)) for m in re.finditer(r"ALPHA-LINE-(\d+)", screen)), 0)

    try:
        select_file("alpha.txt")
        has("ALPHA-LINE-001")
        pin()
        wait(lambda s: any("alpha.txt" in row and "×" in row for row in s.splitlines()), "pinned alpha")
        for _ in range(5):
            mouse(65, 75, 12)
        scrolled = wait(lambda s: first_alpha(s) > 5, "scrolled alpha")
        first = first_alpha(scrolled)
        select_file("beta.txt")
        has("BETA-LINE-001")
        pin()
        wait(lambda s: any("alpha.txt" in row and "beta.txt" in row and "×" in row for row in s.splitlines()), "two pinned tabs")
        select_file("gamma.txt")
        has("GAMMA-LINE-001")
        tab("alpha.txt")
        wait(lambda s: first_alpha(s) == first, "restored alpha scroll")
        tab("beta.txt")
        has("BETA-LINE-001")
        tab("beta.txt", close=True)
        wait(lambda s: first_alpha(s) == first, "neighbor activated")
        tab("alpha.txt", close=True)
        wait(lambda s: not any("alpha.txt" in row and "×" in row for row in s.splitlines()), "last tab unpinned")
        has("[Pin]")
        # The previous milestone's right dock must leave the pin action usable.
        row = has("Terminal:").splitlines()[0]
        click(row.index("Bottom") + 1, 0)
        rows = has("▥").splitlines()
        y = next(i for i, row in enumerate(rows) if "▥" in row)
        click(rows[y].rindex("▥"), y)
        has("▤")
        pin()
        wait(lambda s: any("alpha.txt" in row and "×" in row for row in s.splitlines()), "pin in narrow right-docked workspace")
        print(f"PASS: pinned two files, transient third, restored source row {first}, closed tabs, pinned with right dock")
    finally:
        terminal.close()
