#!/usr/bin/env python3
"""Real PTY: history Tree/Flat menu, historical Diff identity, and persistence."""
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

with tempfile.TemporaryDirectory(prefix="forge-history-flat-") as tmp:
    root = Path(tmp, "repo")
    root.mkdir()
    cfg = Path(tmp, "cfg", "forge")
    paths = ["manager/frontend/src/auth/login.vue", "manager/frontend/src/util/login.vue", "server/src/deep/settings.rs"]
    def git(*args):
        return subprocess.run(["git", *args], cwd=root, check=True, capture_output=True).stdout
    git("init", "-qb", "main")
    for path in paths:
        file = root / path
        file.parent.mkdir(parents=True, exist_ok=True)
        file.write_text("before\n")
    git("add", ".")
    git("-c", "user.name=Forge Test", "-c", "user.email=forge@example.invalid", "commit", "-qm", "base")
    for i, path in enumerate(paths):
        (root / path).write_text(f"history change {i}\n")
    git("-c", "user.name=Forge Test", "-c", "user.email=forge@example.invalid", "commit", "-qam", "nested files")
    env = {**os.environ, "FORGE_HOME": str(cfg), "FORGE_ICONS": "builtin", "DISPLAY": "", "WAYLAND_DISPLAY": ""}
    terminal = Terminal(root, env)

    def wait(predicate, label):
        end = time.monotonic() + 8
        while time.monotonic() < end:
            screen = terminal.capture()
            if predicate(screen):
                return screen
            time.sleep(.1)
        raise AssertionError(f"Missing {label}:\n{terminal.capture()}")

    def has(text):
        return wait(lambda s: text in s, text)

    def click(x, y, button=0):
        terminal.send(f"\x1b[<{button};{x+1};{y+1}M".encode())
        terminal.send(f"\x1b[<{button};{x+1};{y+1}m".encode())

    def click_text(text, button=0):
        rows = has(text).splitlines()
        y = next(i for i, row in enumerate(rows) if text in row)
        click(rows[y].index(text), y, button)

    def sidebar(screen):
        return "\n".join(r[:35] for r in screen.splitlines())

    def has_sidebar(text):
        return wait(lambda s: text in sidebar(s), "sidebar " + text)

    def click_sidebar(text):
        rows = has_sidebar(text).splitlines()
        y = next(i for i, row in enumerate(rows) if text in row[:35])
        click(rows[y].index(text), y)

    def expand():
        terminal.send(b"\x1bg")
        has_sidebar("nested files")
        # Show History selects the newest commit. Use its actual sidebar
        # row, not Tab/Enter, which can activate a detail-file link.
        if not any(t in sidebar(terminal.capture()) for t in ("manager", "login.vue", "settings.rs")):
            click_sidebar("nested files")
        wait(lambda s: any(t in sidebar(s) for t in ("manager", "login.vue", "settings.rs")), "expanded commit")

    try:
        expand()
        has_sidebar("manager")
        click_sidebar("Tree")
        has_sidebar("HISTORY (2) Flat")
        has_sidebar("settings.rs")
        screen = wait(lambda s: sum("login.vue" in r[:35] for r in s.splitlines()) >= 2, "both flat login.vue rows")
        assert "history_flat_files = true" in (cfg / "config.toml").read_text()
        assert "manager (2)" not in sidebar(screen)
        click_sidebar("login.vue")
        has("history change 0")
        assert not git("status", "--porcelain")
        # The heading button is the first Flat, not the HISTORY mode badge.
        click_sidebar("Flat")
        has_sidebar("manager")
        has("history change 0")
        assert "history_flat_files = false" in (cfg / "config.toml").read_text()
        click_sidebar("Tree")
        has_sidebar("HISTORY (2) Flat")
        print("PASS: header Tree/Flat toggle, exact historical diff, config save")
    finally:
        terminal.close()

    terminal = Terminal(root, env)
    try:
        expand()
        has_sidebar("HISTORY (2) Flat")
        has_sidebar("settings.rs")
        print("PASS: Flat mode survives restarting Forge")
    finally:
        terminal.close()
