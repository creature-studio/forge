#!/usr/bin/env python3
"""Real PTY: double-click pin, mixed tab reorder, edge split and merge."""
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

with tempfile.TemporaryDirectory(prefix="forge-tab-drag-") as tmp:
    root = Path(tmp, "repo")
    root.mkdir()
    (root / "alpha.txt").write_text("ALPHA_SOURCE\n")
    (root / "beta.txt").write_text("BETA_SOURCE\n")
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

    def mouse(code, x, y, up=False):
        terminal.send(f"\x1b[<{code};{x+1};{y+1}{'m' if up else 'M'}".encode())

    def click(x, y):
        mouse(0, x, y)
        mouse(0, x, y, True)

    def drag(src, dst):
        mouse(0, *src)
        time.sleep(.2)
        mouse(32, *dst)
        mouse(0, *dst, True)

    def row_target(name):
        screen = wait(lambda s: any(name in r[:35] for r in s.splitlines()), name)
        return next((r.index(name) + 1, y) for y, r in enumerate(screen.splitlines()) if name in r[:35])

    def tab_target(name):
        screen = wait(lambda s: name in s.splitlines()[1][35:], "tab " + name)
        return (screen.splitlines()[1].index(name, 35) + 1, 1)

    def order(*names):
        def ordered(screen):
            row = screen.splitlines()[1]
            return all(name in row[35:] for name in names) and all(row.index(a, 35) < row.index(b, 35) for a,b in zip(names,names[1:]))
        return wait(ordered, "tab order " + str(names))

    def shell(command):
        terminal.send(command.encode() + b"\r")

    def marker(name):
        path = Path(tmp, name)
        wait(lambda _: path.exists() and path.read_text() == "retained", name)

    try:
        for name in ("alpha.txt", "beta.txt"):
            x,y = row_target(name)
            # The shared helper sleeps 180 ms after every individual event.
            # Send a genuine double-click within Forge's 400 ms window.
            packet = f"\x1b[<0;{x+1};{y+1}M\x1b[<0;{x+1};{y+1}m".encode()
            os.write(terminal.master, packet)
            time.sleep(.08)
            os.write(terminal.master, packet)
            wait(lambda s: name + " ×" in s.splitlines()[1][35:], "double click pinned " + name)
        order("alpha.txt", "beta.txt")
        drag(tab_target("beta.txt"), tab_target("alpha.txt"))
        order("beta.txt", "alpha.txt")
        click(*tab_target("alpha.txt"))
        wait(lambda s: "ALPHA_SOURCE" in s, "alpha active")
        terminal.send(b"\x1b[19~")
        time.sleep(.5)
        shell("export FORGE_DRAG_MARKER=retained")
        shell("printf '%s' \"$FORGE_DRAG_MARKER\" > " + shlex.quote(str(Path(tmp,"before"))))
        marker("before")
        order("beta.txt", "alpha.txt", ">_")
        drag(tab_target(">_"), tab_target("beta.txt"))
        order(">_", "beta.txt", "alpha.txt")
        drag(tab_target(">_"), (terminal.width-3, 10))
        screen = wait(lambda s: "Cols" in s.splitlines()[0] and "1 bash" in s.splitlines()[1] and "ALPHA_SOURCE" in s, "right edge split")
        assert "Custom" in screen.splitlines()[0], screen
        shell("printf '%s' \"$FORGE_DRAG_MARKER\" > " + shlex.quote(str(Path(tmp,"split"))))
        marker("split")
        drag(tab_target("1 bash"), tab_target("alpha.txt"))
        order(">_", "beta.txt", "alpha.txt")
        shell("printf '%s' \"$FORGE_DRAG_MARKER\" > " + shlex.quote(str(Path(tmp,"merged"))))
        marker("merged")
        click(*tab_target("alpha.txt"))
        wait(lambda s: "ALPHA_SOURCE" in s, "source after merge")
        # Multiple terminals cannot yet be placed in independent groups.
        # A rejected split must keep both sessions and the unified layout.
        row = terminal.capture().splitlines()[1]
        click(row.rindex("+"), 1)
        time.sleep(.5)
        shell("export FORGE_DRAG_MARKER=second")
        second = Path(tmp, "second")
        shell("printf '%s' \"$FORGE_DRAG_MARKER\" > " + shlex.quote(str(second)))
        wait(lambda _: second.exists() and second.read_text() == "second", "second shell")
        screen = wait(lambda s: s.splitlines()[1].count(">_") == 2, "two terminal tabs")
        row = screen.splitlines()[1]
        positions = [i for i in range(35, len(row)) if row.startswith(">_", i)]
        drag((positions[-1] + 1, 1), (terminal.width - 3, 10))
        wait(lambda s: s.splitlines()[1].count(">_") == 2 and "Cols" not in s.splitlines()[0], "no unintended group move")
        shell("printf '%s' \"$FORGE_DRAG_MARKER\" > " + shlex.quote(str(Path(tmp,"second-again"))))
        wait(lambda _: Path(tmp,"second-again").exists() and Path(tmp,"second-again").read_text() == "second", "second retained")
        click(*tab_target(">_"))
        shell("printf '%s' \"$FORGE_DRAG_MARKER\" > " + shlex.quote(str(Path(tmp,"first-again"))))
        marker("first-again")
        print("PASS: file double-click pins; mixed reorder; edge split/merge preserve live shell; multi-session rejected safely")
    finally:
        terminal.close()
