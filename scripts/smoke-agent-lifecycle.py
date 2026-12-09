#!/usr/bin/env python3
"""Real Agent UI lifecycle, isolated runtime, no user sessions or credentials."""
import os
from pathlib import Path
import runpy
import subprocess
import tempfile
import time

scripts = Path(__file__).resolve().parent
helper = scripts / "smoke-blame.py"
scope = {"__file__": str(helper)}
exec(compile(helper.read_text().split("\nwith tempfile.TemporaryDirectory", 1)[0], str(helper), "exec"), scope)
Terminal = scope["Terminal"]
request = runpy.run_path(str(scripts / "smoke-terminal-runtime.py"))["request"]
binary = scripts.parent / "target/debug/forge"

with tempfile.TemporaryDirectory(prefix="forge-agent-life-") as tmp:
    base = Path(tmp)
    root, home = base / "repo", base / "home"
    root.mkdir()
    home.mkdir()
    (home / "config.toml").write_text(
        'terminal_persistence = "all"\nterminal_restore = "manual"\n'
        '[terminal.profiles.life]\ntitle = "Life fixture"\ncommand = "/bin/bash"\n'
        'args = ["--noprofile", "--norc", "-i"]\nagent = true\n'
    )
    env = dict(os.environ, FORGE_HOME=str(home), FORGE_PERSISTENT_TERMINALS="0",
               FORGE_ICONS="builtin", DISPLAY="", WAYLAND_DISPLAY="")
    sock = home / "runtime" / "host.sock"
    terminal = None

    def cli(*args):
        return subprocess.run([str(binary), "runtime", *args], env=env, capture_output=True, text=True, timeout=10, check=True)

    def sessions():
        return request(sock, "List")[0]["Sessions"]

    def wait(predicate, label):
        end = time.monotonic() + 10
        while time.monotonic() < end:
            screen = terminal.capture()
            if predicate(screen):
                return screen
            time.sleep(.08)
        raise AssertionError(f"Missing {label}:\n{terminal.capture()}")

    def click(x, y, button=0):
        terminal.send(f"\x1b[<{button};{x+1};{y+1}M".encode())
        terminal.send(f"\x1b[<{button};{x+1};{y+1}m".encode())

    def hit(label, sidebar=False, button=0):
        screen = wait(lambda s: any(label in (r[:24] if sidebar else r) for r in s.splitlines()), label)
        for y, row in enumerate(screen.splitlines()):
            if label in (row[:24] if sidebar else row):
                click(row.index(label) + min(1,len(label)-1), y, button)
                return

    def enter():
        terminal.send(b"\x1b[1;4C")
        wait(lambda s: "AGENT SESSIONS" in s, "Agent desktop")

    try:
        terminal = Terminal(root, env)
        enter()
        hit("+ Group", True)
        wait(lambda s: "New group" in s, "group prompt")
        terminal.send(b"Build\r")
        hit("Build (0)", True)
        hit("New agent in group")
        hit("Agent · Life fixture")
        wait(lambda s: any("Build (1)" in r[:24] for r in s.splitlines()) and any("Life fixture" in r[:24] for r in s.splitlines()), "grouped agent")
        assert len(sessions()) == 1
        original = sessions()[0]
        terminal.send(b"export FORGE_LIFE=retained\r")
        terminal.send(b"printf 'life-%s\\n' \"$FORGE_LIFE\"\r")
        wait(lambda s: "life-retained" in s, "fixture state")
        hit("Life fixture", True, 2)
        hit("Detach (keep running)")
        wait(lambda s: "SAVED (1)" in s and "Reattach" in s and "Session detached" in s, "detached sidebar")
        assert sessions()[0]["id"] == original["id"] and sessions()[0]["pid"] == original["pid"]
        terminal.close()
        config = home / "config.toml"
        initial_config = config.read_text()
        config.write_text('max_live_sessions = 1\n' + initial_config)
        terminal = Terminal(root, env)
        enter()
        wait(lambda s: "SAVED (1)" in s and "Reattach" in s and "No sessions in this project" in s, "manual detach survives frontend restart")
        hit("+ Shell", True)
        wait(lambda s: "Global live session limit: 1" in s, "detached session counted in capacity")
        assert len(sessions()) == 1
        # Existing sessions can be reattached at the limit.
        hit("Reattach", True)
        wait(lambda s: "Reattached original terminal" in s, "reattach at capacity")
        assert sessions()[0]["pid"] == original["pid"]
        hit("Life fixture", True, 2)
        hit("Detach (keep running)")
        wait(lambda s: "Session detached" in s, "detached again")
        terminal.close()
        config.write_text(initial_config)
        terminal = Terminal(root, env)
        enter()
        hit("Reattach", True)
        proof = base / "proof"
        terminal.send(f"printf '%s' \"$FORGE_LIFE\" > {proof}\r".encode())
        wait(lambda _: proof.exists() and proof.read_text() == "retained", "original shell state")
        assert sessions()[0]["id"] == original["id"] and sessions()[0]["pid"] == original["pid"]
        hit("Life fixture", True, 2)
        hit("Duplicate session")
        wait(lambda s: any("Build (2)" in r[:24] for r in s.splitlines()), "duplicated grouped agent")
        live = sessions()
        assert len(live) == 2 and len({s["pid"] for s in live}) == 2
        assert original["id"] in {s["id"] for s in live}
        assert all(s["profile_id"] == "life" for s in live)
        duplicate = next(s for s in live if s["id"] != original["id"])
        # The original is still first in the group. Restart must confirm,
        # preserve the other session, and create a distinct process.
        hit("Life fixture", True, 2)
        hit("Restart session")
        dialog = wait(lambda s: "Restart session" in s and "confirm replacement" in s, "restart confirmation")
        assert {s["id"] for s in sessions()} == {original["id"], duplicate["id"]}
        terminal.send(b"\r")
        wait(lambda s: "Confirm replacement" in s, "replacement approval")
        assert original["id"] in {s["id"] for s in sessions()}
        assert len(sessions()) == 3
        terminal.send(b"\r")
        wait(lambda s: "Session restarted" in s, "confirmed restart")
        final = sessions()
        assert len(final) == 2
        assert original["id"] not in {s["id"] for s in final}
        assert duplicate["id"] in {s["id"] for s in final}
        assert all(s["profile_id"] == "life" for s in final)
        print("PASS: empty group, group profile launch, manual detach across frontend restart, original PID and environment, independent duplicate, confirmed restart", flush=True)
    finally:
        if terminal:
            terminal.close()
        if sock.exists():
            for session in sessions():
                cli("terminate", session["id"])
            cli("stop")
