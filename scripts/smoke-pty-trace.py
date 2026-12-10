#!/usr/bin/env python3
"""Verify the opt-in terminal trace across real PTY, parser and rendered frame."""
import base64
import json
import os
from pathlib import Path
import stat
import tempfile
import time

helper = Path(__file__).with_name("smoke-blame.py").resolve()
scope = {"__file__": str(helper)}
exec(compile(helper.read_text().split("\nwith tempfile.TemporaryDirectory", 1)[0], str(helper), "exec"), scope)
Terminal = scope["Terminal"]
if os.environ.get("FORGE_TRACE_TEST_BINARY"):
    scope["BINARY"] = Path(os.environ["FORGE_TRACE_TEST_BINARY"]).resolve()

with tempfile.TemporaryDirectory(prefix="forge-trace-smoke-") as directory:
    root = Path(directory, "workspace")
    root.mkdir()
    home = Path(directory, "home")
    home.mkdir()
    logdir = Path(directory, "traces")
    logdir.mkdir()
    agent = Path(directory, "trace-fixture")
    agent.write_text("#!/bin/sh\nprintf '\\033]8;;file:///tmp/alpha.rs\\033\\\\\\033[4malpha.rs\\033[0m\\033]8;;\\033\\\\\\r\\n'\nprintf 'TRACE_MARKER_123\\r\\n'\nexec sleep 30\n")
    agent.chmod(0o700)
    (home / "config.toml").write_text(
        'terminal_persistence = "off"\n'
        '[terminal.profiles.trace-fixture]\n'
        'title = "Trace Fixture"\n'
        f'command = "{agent}"\n'
        'agent = true\n'
    )
    env = {**os.environ, "FORGE_HOME": str(home), "TMPDIR": str(logdir),
           "FORGE_ICONS": "builtin", "DISPLAY": "", "WAYLAND_DISPLAY": ""}
    env.pop("FORGE_PERSISTENT_TERMINALS", None)
    env.pop("FORGE_PTY_TRACE", None)

    def launch(selector):
        child_env = dict(env)
        if selector:
            child_env["FORGE_PTY_TRACE"] = selector
        terminal = Terminal(root, child_env)
        def wait(predicate, label):
            deadline = time.monotonic() + 8
            while time.monotonic() < deadline:
                screen = terminal.capture()
                if predicate(screen):
                    return screen
                time.sleep(.1)
            raise AssertionError(f"Missing {label}:\n{terminal.capture()}")
        def click(label):
            screen = wait(lambda s: label in s, label)
            for y, row in enumerate(screen.splitlines()):
                if label in row:
                    x = row.index(label) + 1
                    terminal.send(f"\x1b[<0;{x+1};{y+1}M".encode())
                    terminal.send(f"\x1b[<0;{x+1};{y+1}m".encode())
                    return
        try:
            terminal.send(b"\x1b[1;4C")
            wait(lambda s: "+ Agent" in s, "Agent view")
            click("+ Agent")
            click("Agent · Trace Fixture")
            wait(lambda s: "TRACE_MARKER_123" in s, "fixture output")
            time.sleep(.3)
            logs = list(logdir.glob("forge-pty-*.jsonl"))
            if selector != "trace-fixture":
                assert not logs, logs
                return
            assert len(logs) == 1, logs
            assert stat.S_IMODE(logs[0].stat().st_mode) == 0o600
            events = [json.loads(line) for line in logs[0].read_text().splitlines()]
            assert events[0]["kind"] == "start", events[:1]
            raw = b"".join(base64.b64decode(e["base64"]) for e in events if e["kind"] == "raw")
            assert b"\x1b]8;;file:///tmp/alpha.rs\x1b\\" in raw, repr(raw)
            assert b"TRACE_MARKER_123" in raw
            parsed = [e for e in events if e["kind"] == "parsed" and "TRACE_MARKER_123" in e["text"]]
            assert parsed, events
            assert "alpha.rs" in parsed[-1]["text"] and "file:///tmp/" not in parsed[-1]["text"]
            rendered = [e for e in events if e["kind"] == "render" and any("TRACE_MARKER_123" in row for row in e["rendered"])]
            assert rendered, events
            assert any("alpha.rs" in row for row in rendered[-1]["snapshot"])
            assert any("alpha.rs" in row for row in rendered[-1]["rendered"])
            assert parsed[-1]["revision"] == rendered[-1]["revision"]
            assert all(e.get("dropped", 0) == 0 for e in events)
            print(f"PASS: trace {len(events)} records, {len(raw)} raw bytes, matching parser and render revision; private mode 0600")
        finally:
            terminal.close()

    launch(None)
    print("PASS: default off")
    launch("unmatched")
    print("PASS: unrelated profiles ignored")
    launch("trace-fixture")
