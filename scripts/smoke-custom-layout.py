#!/usr/bin/env python3
"""Real PTY: custom split direction, swap, divider drag, preset roundtrip."""
from pathlib import Path
import os
import shlex
import tempfile
import time

helper = Path(__file__).with_name("smoke-blame.py").resolve()
scope = {"__file__": str(helper)}
exec(compile(helper.read_text().split("\nwith tempfile.TemporaryDirectory", 1)[0],
             str(helper), "exec"), scope)
Terminal = scope["Terminal"]

with tempfile.TemporaryDirectory(prefix="forge-custom-layout-") as tmp:
    root = Path(tmp, "repo")
    root.mkdir()
    (root / "alpha.txt").write_text("CUSTOM_DOC_BODY\n")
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
        mouse(0, x, y)
        mouse(0, x, y, True)

    def mouse(code, x, y, up=False):
        terminal.send(f"\x1b[<{code};{x+1};{y+1}{'m' if up else 'M'}".encode())

    def has(fragment):
        return wait(lambda s: fragment in s, fragment)

    def header(label):
        row = has("Terminal:").splitlines()[0]
        click(row.index(label) + 1, 0)

    def shell(command):
        terminal.send(command.encode() + b"\r")

    def dimensions(name):
        p = Path(tmp, name)
        q = shlex.quote(str(p))
        shell(f"stty size > {q}; printf '%s' \"$FORGE_CUSTOM\" >> {q}")
        def valid(_):
            return p.exists() and len(p.read_text().split()) == 3 and p.read_text().split()[-1] == "retained"
        wait(valid, name + " dimensions and same shell")
        return tuple(map(int, p.read_text().split()[:2]))

    def geometry():
        screen = wait(lambda s: "CUSTOM_DOC_BODY" in s and "1 bash" in s, "both visible groups")
        rows = screen.splitlines()
        doc = next((r.index("CUSTOM_DOC_BODY"), y) for y, r in enumerate(rows) if "CUSTOM_DOC_BODY" in r)
        term = next((r.index("1 bash"), y) for y, r in enumerate(rows) if "1 bash" in r)
        return doc, term, screen

    def vertical_divider(screen, doc, term):
        row = screen.splitlines()[1]
        left, right = sorted((doc[0], term[0]))
        return next(x for x in range(left, right) if row[x] in "│┃")

    try:
        has("CUSTOM_DOC_BODY")
        header("Custom")
        time.sleep(.5)
        shell("export FORGE_CUSTOM=retained")
        right = dimensions("right")
        doc, term, screen = geometry()
        assert doc[0] < term[0], screen
        # The divider sits immediately before the terminal group when right.
        x = vertical_divider(screen, doc, term)
        mouse(0, x, 12)
        mouse(32, x - 5, 12)
        mouse(0, x - 5, 12, True)
        resized = dimensions("resized")
        assert resized[1] > right[1] and resized[0] == right[0], (right, resized)
        header("Swap")
        left = dimensions("left")
        doc, term, screen = geometry()
        assert term[0] < doc[0] and left == resized, (left, resized, screen)
        header("Cols")
        top = dimensions("top")
        doc, term, screen = geometry()
        assert term[1] < doc[1] and top[1] > left[1] and top[0] < left[0], (top, left, screen)
        # Horizontal divider lies below terminal and above source body.
        rows = screen.splitlines()
        y = next(y for y in range(term[1]+1, doc[1]) if "─" * 10 in rows[y] or "━" * 10 in rows[y])
        x = 70
        mouse(0, x, y)
        mouse(32, x, y + 3)
        mouse(0, x, y + 3, True)
        top_resized = dimensions("top-resized")
        assert top_resized[0] > top[0], (top, top_resized)
        header("Swap")
        bottom = dimensions("bottom")
        doc, term, screen = geometry()
        assert doc[1] < term[1] and bottom == top_resized, (bottom, top_resized, screen)
        header("Rows")
        again = dimensions("columns-again")
        assert again == resized, (again, resized)
        header("Tabs")
        main = dimensions("main")
        assert main[1] > again[1], (main, again)
        header("Custom")
        restored = dimensions("restored")
        assert restored == resized, (restored, resized)
        header("Reset")
        reset = dimensions("reset")
        assert reset == right, (reset, right)
        print(f"PASS: custom right={right}, resized={resized}, left={left}, top={top}, top-resized={top_resized}, bottom={bottom}, restored={restored}, reset={reset}; same live shell")
        print("\nACTUAL PTY SCREEN (first 8 rows):")
        print("\n".join(terminal.capture().splitlines()[:8]))
    finally:
        terminal.close()
