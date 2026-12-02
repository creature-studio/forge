#!/usr/bin/env python3
"""Real PTY, deterministic CLI fixture: explicit agent launch, session list, Git review."""
from pathlib import Path
import os
import subprocess
import tempfile
import time

helper = Path(__file__).with_name("smoke-blame.py").resolve()
scope = {"__file__": str(helper)}
exec(compile(helper.read_text().split("\nwith tempfile.TemporaryDirectory", 1)[0], str(helper), "exec"), scope)
Terminal = scope["Terminal"]

with tempfile.TemporaryDirectory(prefix="forge-agent-sidebar-") as tmp:
    root = Path(tmp, "repo")
    root.mkdir()
    bindir = Path(tmp, "bin")
    bindir.mkdir()
    agent = bindir / "codex"
    agent.write_text("#!/bin/sh\nprintf 'FIXTURE_AGENT_READY\\n'\nexec /bin/bash --noprofile --norc -i\n")
    agent.chmod(0o755)
    def git(*args):
        return subprocess.run(["git", *args], cwd=root, check=True, capture_output=True).stdout
    git("init", "-qb", "main")
    (root / "alpha.txt").write_text("BASE_ALPHA\n")
    git("add", ".")
    git("-c", "user.name=Forge Test", "-c", "user.email=forge@example.invalid", "commit", "-qm", "base")
    (root / "alpha.txt").write_text("CHANGED_ALPHA\n")
    before = git("diff"), git("diff", "--cached")
    terminal = Terminal(root, {**os.environ, "PATH": str(bindir) + os.pathsep + os.environ["PATH"],
        "FORGE_HOME": str(Path(tmp, "config", "forge")), "FORGE_ICONS": "builtin", "DISPLAY": "", "WAYLAND_DISPLAY": ""})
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
    def hit(label, sidebar=False):
        screen = wait(lambda s: any(label in (r[:24] if sidebar else r) for r in s.splitlines()), label)
        for y, row in enumerate(screen.splitlines()):
            if label in (row[:24] if sidebar else row):
                click(row.index(label) + 1, y)
                return
    try:
        terminal.send(b"\x1b[1;4C")
        wait(lambda s: "AGENT SESSIONS" in s and "No sessions in this project" in s, "agent empty view")
        hit("New shell", True)
        wait(lambda s: "bash" in s and "SHELLS" in s, "shell session")
        hit("New agent", True)
        hit("Agent · Codex")
        wait(lambda s: "FIXTURE_AGENT_READY" in s and any("Codex" in r[:24] for r in s.splitlines()), "agent session launched")
        terminal.send(b"export FORGE_AGENT_TEST=retained\r")
        hit("Review changes", True)
        wait(lambda s: "CHANGES" in s and "EXPLORER" not in s and "alpha.txt" in s, "Git review desktop")
        terminal.send(b"\x1b[1;4C")
        wait(lambda s: "AGENT SESSIONS" in s and "Codex" in s, "agent desktop restored")
        terminal.send(("printf '%s' \"$FORGE_AGENT_TEST\" > " + str(Path(tmp,"retained")) + "\r").encode())
        wait(lambda _: Path(tmp,"retained").exists() and Path(tmp,"retained").read_text()=="retained", "same agent fixture process")
        assert (git("diff"),git("diff","--cached")) == before
        print("PASS: explicit discovered agent profile; shell/agent sidebar; review routing; retained session; no Git writes")
    finally:
        terminal.close()
