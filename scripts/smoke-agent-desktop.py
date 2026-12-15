#!/usr/bin/env python3
"""Real PTY, deterministic CLI fixture: explicit agent launch, session list, Git review."""
from pathlib import Path
import json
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
    for command in ("codex", "agy", "gemini", "grok", "grok-build"):
        agent = bindir / command
        agent.write_text("#!/bin/sh\nprintf 'FIXTURE_AGENT_READY\\n'\nexec /bin/bash --noprofile --norc -i\n")
        agent.chmod(0o755)
    custom = bindir / "custom-cli"
    custom.write_text(agent.read_text())
    custom.chmod(0o755)
    cfg = Path(tmp, "config", "forge")
    cfg.mkdir(parents=True)
    (cfg / "config.toml").write_text(
        '[terminal.profiles.custom]\n'
        'title = "Custom Agent"\n'
        'command = "custom-cli"\n'
        'agent = true\n'
    )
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
        hit("+ Shell", True)
        wait(lambda s: any("bash" in r[:24] for r in s.splitlines()), "shell session")
        hit("+ Agent", True)
        menu = wait(lambda s: all("Agent · " + name in s for name in ("Codex", "Antigravity", "Gemini CLI", "Grok")), "discovered agent profiles")
        assert next(row.index("Agent · Codex") for row in menu.splitlines() if "Agent · Codex" in row) < 24, menu
        assert "Select Default Profile" not in menu and "Restore saved terminals" not in menu, menu
        print("PASS: agent-only dropdown anchored to left sidebar")
        hit("Agent · Custom Agent")
        wait(lambda s: "FIXTURE_AGENT_READY" in s and any("Custom Agent" in r[:24] for r in s.splitlines()), "agent session launched")
        terminal.send(b"printf '\\033]2;Live-%s\\007' Title\r")
        s = wait(lambda s: any("Custom Agent" in r[:24] for r in s.splitlines()) and any("Live-Title" in r[:24] for r in s.splitlines()) and any("Live-Title" in r[24:] for r in s.splitlines()), "identity and OSC title in sidebar, OSC title in session header")
        print("AGENT SIDEBAR:\n" + "\n".join(r[:24] for r in s.splitlines()[:14]))
        terminal.send(b"printf '\\033]0;Second-%s\\007' Title\r")
        wait(lambda s: any("Second-Title" in r[:24] for r in s.splitlines()) and any("Second-Title" in r[24:] for r in s.splitlines()), "OSC 0 replaces title")
        terminal.send(b"printf '\\033]2;\\007'\r")
        wait(lambda s: any("Custom Agent" in r[:24] for r in s.splitlines()) and any("Custom Agent" in r[24:] for r in s.splitlines()) and not any("Second-Title" in r[:24] for r in s.splitlines()), "empty OSC restores profile title")
        print("PASS: OSC 0/2 update sidebar and header; empty OSC restores launch title")
        screen = terminal.capture()
        y = next(y for y, row in enumerate(screen.splitlines()) if "Custom Agent" in row[:24])
        terminal.send(f"\x1b[<2;5;{y+1}M".encode())
        terminal.send(f"\x1b[<2;5;{y+1}m".encode())
        hit("Rename session")
        wait(lambda s: "Rename session" in s, "rename dialog")
        terminal.send(b"\x15Runtime review\r")
        wait(lambda s: any("Runtime review" in r[:24] for r in s.splitlines()), "manual session title")
        terminal.send(b"printf '\\033]2;Hidden-%s\\007' Title\r")
        wait(lambda s: any("Runtime review" in r[:24] for r in s.splitlines()), "manual title retained")
        screen = terminal.capture()
        y = next(y for y, row in enumerate(screen.splitlines()) if "Runtime review" in row[:24])
        terminal.send(f"\x1b[<2;5;{y+1}M".encode())
        terminal.send(f"\x1b[<2;5;{y+1}m".encode())
        hit("Use automatic title")
        wait(lambda s: any("Hidden-Title" in r[:24] for r in s.splitlines()), "automatic title restored")
        terminal.send(b"printf '\\033]2;\\007'\r")
        wait(lambda s: any("Custom Agent" in r[:24] for r in s.splitlines()), "profile title restored")
        print("PASS: session alias survives OSC; reset reveals latest child title")
        def right_sidebar(label):
            screen = wait(lambda s: any(label in r[:24] for r in s.splitlines()), label)
            y = next(y for y, row in enumerate(screen.splitlines()) if label in row[:24])
            terminal.send(f"\x1b[<2;5;{y+1}M".encode())
            terminal.send(f"\x1b[<2;5;{y+1}m".encode())
        right_sidebar("Custom Agent")
        hit("Model training")
        wait(lambda s: "No samples yet" in s and "Ready alerts (all)   Off" in s, "manual defaults")
        hit("Ready alerts (all)")
        learning = cfg / "learning"
        wait(lambda s: "Ready alerts (all)   On" in s, "opt-in reminders")
        assert (learning / "ready-alerts").read_text() == "on"
        assert not (learning / "config.json").exists()
        if os.environ.get("FORGE_SMOKE_TRAIN") == "1":
            with (learning / "observations.jsonl").open("w") as log:
                for i in range(300):
                    print(json.dumps(dict(schema=1, type="frame", profile="custom",
                        sample_id=str(i), session_id=str(i // 30), features=[i, 1000+i%5],
                        label=["idle","working","waiting","done","failed"][i%5],
                        label_source="native_osc")), file=log)
            wait(lambda s: "No samples yet" in s or "Ready for manual training" in s, "audit done")
            hit("Refresh progress")
            wait(lambda s: "Ready for manual training" in s and "Training ready · custom" in s, "manual eligibility and footer alert")
            assert not (learning / "candidates").exists()
            hit("Train candidate")
            wait(lambda s: "Last candidate F1" in s, "manual training completion")
            assert len(list(learning.glob("candidates/*/*/weights.npz"))) == 1
            print("PASS: eligible audit did not fit until manual click")
        hit("Ready alerts (all)")
        wait(lambda s: "Ready alerts (all)   Off" in s, "disable reminders")
        terminal.send(b"\x1b")
        wait(lambda s: "Ready alerts (all)" not in s, "close training menu")
        print("PASS: manual training menu and persistent reminders independent of collection")
        right_sidebar("Custom Agent")
        hit("Move to group")
        wait(lambda s: "New group" in s, "create group")
        terminal.send(b"Review\r")
        wait(lambda s: any("Review (1)" in r[:24] for r in s.splitlines()), "group header count")
        right_sidebar("bash")
        hit("Move to group")
        screen = wait(lambda s: "New group" in s and "Remove from group" in s, "existing group picker")
        # Menu item is to the right of the sidebar; don't click the group header.
        for y, row in enumerate(screen.splitlines()):
            x = row.find("Review", 5)
            if x >= 5 and "Review (1)" not in row:
                click(x + 1, y)
                break
        wait(lambda s: any("Review (2)" in r[:24] for r in s.splitlines()), "session moved by menu")
        right_sidebar("Review (2)")
        menu = wait(lambda s: all(label in s for label in ("New shell in group","Rename group","Collapse group","Move group up","Move group down","Ungroup all sessions")), "complete group menu")
        print("GROUP MENU:\n" + menu)
        hit("Collapse group")
        wait(lambda s: any("Review (2)" in r[:24] for r in s.splitlines()) and not any("Custom Agent" in r[:24] for r in s.splitlines()), "collapsed group")
        right_sidebar("Review (2)")
        hit("Expand group")
        wait(lambda s: any("Custom Agent" in r[:24] for r in s.splitlines()), "expanded group")
        right_sidebar("Review (2)")
        hit("Ungroup all sessions")
        wait(lambda s: not any("Review (2)" in r[:24] for r in s.splitlines()) and any("Custom Agent" in r[:24] for r in s.splitlines()), "ungrouped live sessions")
        hit("Custom Agent", True)
        print("PASS: group context menu, existing group selection, collapse/expand, non-destructive ungroup")
        terminal.send(b"export FORGE_AGENT_TEST=retained\r")
        # A narrow sidebar clips the beginning of the review label.
        hit("changes (1/0)", True)
        wait(lambda s: "CHANGES" in s and "EXPLORER" not in s and "alpha.txt" in s, "Git review desktop")
        terminal.send(b"\x1b[1;4C")
        wait(lambda s: "AGENT SESSIONS" in s and "Custom Agent" in s, "agent desktop restored")
        terminal.send(("printf '%s' \"$FORGE_AGENT_TEST\" > " + str(Path(tmp,"retained")) + "\r").encode())
        wait(lambda _: Path(tmp,"retained").exists() and Path(tmp,"retained").read_text()=="retained", "same agent fixture process")
        assert (git("diff"),git("diff","--cached")) == before
        print("PASS: explicit discovered agent profile; shell/agent sidebar; review routing; retained session; no Git writes")
    finally:
        terminal.close()
