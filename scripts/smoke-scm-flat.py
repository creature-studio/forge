#!/usr/bin/env python3
"""Real PTY: shared SCM Tree/Flat and selected file identity across views."""
from pathlib import Path
import os
import subprocess
import tempfile
import time

helper = Path(__file__).with_name("smoke-blame.py").resolve()
scope = {"__file__": str(helper)}
exec(compile(helper.read_text().split("\nwith tempfile.TemporaryDirectory", 1)[0], str(helper), "exec"), scope)
Terminal = scope["Terminal"]

with tempfile.TemporaryDirectory(prefix="forge-scm-flat-") as tmp:
    root = Path(tmp, "repo")
    root.mkdir()
    cfg = Path(tmp, "cfg", "forge")
    def git(*args):
        return subprocess.run(["git", *args], cwd=root, check=True, capture_output=True).stdout
    git("init", "-qb", "main")
    paths = ["crates/deep/alpha.rs", "docs/deep/beta.md", "web/deep/gamma.js"]
    for path in paths:
        f = root / path
        f.parent.mkdir(parents=True, exist_ok=True)
        f.write_text("before\n")
    git("add", ".")
    git("-c", "user.name=Forge Test", "-c", "user.email=forge@example.invalid", "commit", "-qm", "base")
    (root / paths[0]).write_text("staged alpha content\n")
    git("add", paths[0])
    (root / paths[0]).write_text("unstaged alpha content\n")
    (root / paths[1]).write_text("unstaged beta content\n")
    (root / paths[2]).write_text("staged gamma content\n")
    git("add", paths[2])
    before = git("status", "--porcelain")
    terminal = Terminal(root, {**os.environ, "FORGE_HOME": str(cfg), "FORGE_ICONS": "builtin", "DISPLAY": "", "WAYLAND_DISPLAY": ""})
    def wait(predicate, label):
        end = time.monotonic() + 8
        while time.monotonic() < end:
            screen = terminal.capture()
            if predicate(screen):
                return screen
            time.sleep(.1)
        raise AssertionError(f"Missing {label}:\n{terminal.capture()}")
    def left(s):
        return "\n".join(r[:35] for r in s.splitlines())
    def has(text):
        return wait(lambda s: text in left(s), text)
    def click(text):
        rows = has(text).splitlines()
        y = next(i for i, row in enumerate(rows) if text in row[:35])
        x = rows[y].index(text)
        terminal.send(f"\x1b[<0;{x+1};{y+1}M".encode())
        terminal.send(f"\x1b[<0;{x+1};{y+1}m".encode())
    try:
        terminal.send(b"\x1bOQ")
        has("CHANGES (2)")
        has("STAGED (2)")
        click("Tree")
        flat = has("gamma.js")
        assert "beta.md" in left(flat)
        assert left(flat).count("M · alpha.rs") == 2, flat
        click("beta.md")
        wait(lambda s: "unstaged beta content" in s, "beta diff")
        click("Flat")
        has("beta.md")
        wait(lambda s: "unstaged beta content" in s, "same beta diff in tree")
        assert "history_flat_files = false" in (cfg / "config.toml").read_text()
        click("Tree")
        click("gamma.js")
        wait(lambda s: "staged gamma content" in s, "staged gamma diff")
        click("Flat")
        has("gamma.js")
        wait(lambda s: "staged gamma content" in s, "same staged diff in tree")
        assert git("status", "--porcelain") == before
        print("PASS: Changes and Staged flat lists, duplicate-side identity, selected diff preserved, no Git writes")
    finally:
        terminal.close()
