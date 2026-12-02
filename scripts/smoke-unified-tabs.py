#!/usr/bin/env python3
"""Real PTY: shared main tabs, live shells, document/diff selection and docking."""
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

with tempfile.TemporaryDirectory(prefix="forge-unified-tabs-") as tmp:
    root = Path(tmp, "repo")
    root.mkdir()

    def git(*args):
        return subprocess.run(["git", *args], cwd=root, check=True, capture_output=True).stdout

    git("init", "-qb", "main")
    git("config", "core.autocrlf", "false")
    (root / "alpha.txt").write_text("BASE_ALPHA\n")
    (root / "beta.txt").write_text("BETA_SOURCE\n")
    git("add", ".")
    git("-c", "user.name=Forge Test", "-c", "user.email=forge@example.invalid", "commit", "-qm", "base")
    (root / "alpha.txt").write_text("WORKTREE_ALPHA\n")
    before = (git("diff"), git("diff", "--cached"))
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

    def click(x, y, button=0):
        terminal.send(f"\x1b[<{button};{x+1};{y+1}M".encode())
        terminal.send(f"\x1b[<{button};{x+1};{y+1}m".encode())

    def has(fragment):
        return wait(lambda s: fragment in s, fragment)

    def main_row():
        return terminal.capture().splitlines()[1]

    def header(label):
        row = has("Terminal:").splitlines()[0]
        click(row.index(label) + 1, 0)

    def select_file(name):
        rows = has(name).splitlines()
        for y, row in enumerate(rows):
            x = row.find(name)
            if 0 <= x < 30:
                click(x + 1, y)
                return
        raise AssertionError("Missing sidebar row: " + name)

    def pin():
        rows = has("[Pin]").splitlines()
        y = next(i for i, row in enumerate(rows) if "[Pin]" in row)
        click(rows[y].index("[Pin]") + 2, y)

    def tab(label):
        screen = wait(lambda s: label in s.splitlines()[1][35:], "tab " + label)
        row = screen.splitlines()[1]
        click(row.index(label, 35), 1)

    def shell_tab(number):
        def positions(s):
            row = s.splitlines()[1]
            return [i for i in range(35, len(row)) if row.startswith(">_", i)]
        screen = wait(lambda s: len(positions(s)) >= number, "terminal tab " + str(number))
        click(positions(screen)[number - 1], 1)

    def new():
        screen = wait(lambda s: s.splitlines()[1].rstrip().endswith("+"), "unified new button")
        click(screen.splitlines()[1].rindex("+"), 1)

    def shell(command):
        terminal.send(command.encode() + b"\r")

    def marker(name, value):
        p = root / name
        wait(lambda _: p.exists() and p.read_text() == value, name + " = " + value)

    try:
        select_file("alpha.txt")
        has("WORKTREE_ALPHA")
        pin()
        # A fresh workspace must already use the unified group.
        wait(lambda s: "alpha.txt" in s.splitlines()[1][35:] and s.splitlines()[1].rstrip().endswith("+"), "main tab group")
        new()
        time.sleep(.5)
        shell("export FORGE_TAB_MARKER=first; printf '%s' \"$FORGE_TAB_MARKER\" > one")
        marker("one", "first")
        new()
        time.sleep(.5)
        shell("export FORGE_TAB_MARKER=second; printf '%s' \"$FORGE_TAB_MARKER\" > two")
        marker("two", "second")
        tab("alpha.txt")
        wait(lambda s: "WORKTREE_ALPHA" in s and "export FORGE_TAB_MARKER" not in s, "document replaces terminal")
        # A Git diff is another tab in the very same main group.
        terminal.send(b"\x1bOQ")
        has("CHANGES")
        select_file("alpha.txt")
        has("BASE_ALPHA")
        pin()
        wait(lambda s: "U · alpha.txt" in s.splitlines()[1][35:], "diff tab")
        shell_tab(1)
        shell("printf '%s' \"$FORGE_TAB_MARKER\" > one-again")
        marker("one-again", "first")
        shell_tab(2)
        shell("printf '%s' \"$FORGE_TAB_MARKER\" > two-again")
        marker("two-again", "second")
        tab("U · alpha.txt")
        wait(lambda s: "BASE_ALPHA" in s and "WORKTREE_ALPHA" in s, "diff after shell")
        tab("alpha.txt")
        wait(lambda s: "WORKTREE_ALPHA" in s and "BASE_ALPHA" not in s, "source after diff")
        shell_tab(1)
        header("Right")
        shell("printf '%s' \"$FORGE_TAB_MARKER\" > moved-right")
        marker("moved-right", "first")
        header("Bottom")
        shell("printf '%s' \"$FORGE_TAB_MARKER\" > moved-bottom")
        marker("moved-bottom", "first")
        header("Tabs")
        shell("printf '%s' \"$FORGE_TAB_MARKER\" > moved-main")
        marker("moved-main", "first")
        tab("alpha.txt")
        # Closing a background session must not steal the document.
        row = main_row()
        first = row.index(">_", 35)
        click(row.index("×", first), 1)
        wait(lambda s: s.splitlines()[1].count(">_") == 1 and "WORKTREE_ALPHA" in s, "background close keeps source active")
        shell_tab(1)
        shell("printf '%s' \"$FORGE_TAB_MARKER\" > remaining")
        marker("remaining", "second")
        assert (git("diff"), git("diff", "--cached")) == before
        print("PASS: file, Diff and two live Shells share main Tab group; dock moves retain process; background close safe; no Git writes")
        print("\nACTUAL PTY SCREEN (first 8 rows):")
        print("\n".join(terminal.capture().splitlines()[:8]))
    finally:
        terminal.close()
