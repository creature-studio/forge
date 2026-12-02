#!/usr/bin/env python3
"""Real PTY: mix source and both Git diff sides for one path without any Git writes."""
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

with tempfile.TemporaryDirectory(prefix="forge-diff-tabs-") as tmp:
    root = Path(tmp, "repo")
    root.mkdir()

    def git(*args):
        return subprocess.run(["git", *args], cwd=root, check=True, capture_output=True).stdout

    git("init", "-qb", "main")
    git("config", "core.autocrlf", "false")
    (root / "alpha.txt").write_text("BASE_ALPHA\n")
    (root / "beta.txt").write_text("BASE_BETA\n")
    git("add", ".")
    git("-c", "user.name=Forge Test", "-c", "user.email=forge@example.invalid", "commit", "-qm", "base")
    (root / "alpha.txt").write_text("INDEX_ALPHA\n")
    git("add", "alpha.txt")
    (root / "alpha.txt").write_text("WORKTREE_ALPHA\n")
    (root / "beta.txt").write_text("WORKTREE_BETA\n")
    before = (git("diff"), git("diff", "--cached"), git("status", "--porcelain"))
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

    def pin():
        rows = has("[Pin]").splitlines()
        y = next(i for i, row in enumerate(rows) if "[Pin]" in row)
        click(rows[y].index("[Pin]") + 2, y)

    def select_file(name, section=None):
        def target(screen):
            enabled = section is None
            for y, row in enumerate(screen.splitlines()):
                left = row[:35]
                if section is not None and section in left:
                    enabled = True
                if enabled and name in left:
                    return left.index(name), y
            return None
        screen = wait(lambda s: target(s) is not None, f"{section}: {name}")
        click(*target(screen))

    def tab(label):
        rows = wait(lambda s: any(label in row[35:] and "×" in row[35:] for row in s.splitlines()), label).splitlines()
        y = next(i for i, row in enumerate(rows) if label in row[35:] and "×" in row[35:])
        click(rows[y].index(label, 35), y)

    def diff_is(marker, absent):
        return wait(lambda s: marker in s and absent not in s, marker + " without " + absent)

    try:
        select_file("alpha.txt")
        has("WORKTREE_ALPHA")
        pin()
        terminal.send(b"\x1bOQ")
        has("CHANGES (2)")
        select_file("alpha.txt", "CHANGES")
        diff_is("WORKTREE_ALPHA", "BASE_ALPHA")
        has("INDEX_ALPHA")
        pin()
        has("U · alpha.txt")
        select_file("alpha.txt", "STAGED")
        diff_is("BASE_ALPHA", "WORKTREE_ALPHA")
        has("INDEX_ALPHA")
        pin()
        has("S · alpha.txt")
        select_file("beta.txt", "CHANGES")
        has("WORKTREE_BETA")
        tab("U · alpha.txt")
        diff_is("WORKTREE_ALPHA", "BASE_ALPHA")
        tab("S · alpha.txt")
        diff_is("BASE_ALPHA", "WORKTREE_ALPHA")
        # Source tab is the first occurrence of alpha.txt on the tab strip.
        tab("alpha.txt")
        diff_is("WORKTREE_ALPHA", "INDEX_ALPHA")
        assert (git("diff"), git("diff", "--cached"), git("status", "--porcelain")) == before
        print("PASS: file, staged and unstaged tabs for same path; exact versions; no Git writes")
    finally:
        terminal.close()
