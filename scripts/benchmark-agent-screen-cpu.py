#!/usr/bin/env python3
"""Compare Forge CPU on four synthetic hidden Codex-like PTYs (Linux only).

No agent binaries, credentials, or user workspaces are used. Only the Forge
frontend process CPU is counted; the fixture children are excluded.
"""
import argparse
import json
import os
from pathlib import Path
import statistics
import sys
import tempfile
import time

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("baseline", type=Path)
parser.add_argument("candidate", type=Path)
parser.add_argument("--runs", type=int, default=3)
parser.add_argument("--agents", type=int, default=4)
parser.add_argument("--events", type=int, default=1500)
args = parser.parse_args()
assert 1 <= args.agents <= 8 and args.runs > 0 and args.events > 0
helper = Path(__file__).with_name("smoke-blame.py").resolve()
scope = {"__file__": str(helper)}
exec(compile(helper.read_text().split("\nwith tempfile.TemporaryDirectory", 1)[0], str(helper), "exec"), scope)
Terminal = scope["Terminal"]
fixture_source = r'''
import fcntl, os, pathlib, struct, sys, termios, time
root = pathlib.Path(sys.argv[1])
pid = os.getpid()
# The parent's native PTY sets the geometry before launch.
rows, cols, _, _ = struct.unpack("HHHH", fcntl.ioctl(1, termios.TIOCGWINSZ, b"\0"*8))
rows, cols = max(3, rows), max(35, cols)
out = bytearray(b"\x1b[2J\x1b[H")
for i in range(1, rows):
    content = ("PERF_FIXTURE_READY" if i == 1 else "ordinary streamed output " * 20)[:cols-1]
    out.extend(f"\x1b[{i};1H{content}".encode())
out.extend(f"\x1b[{rows};1H› Ask Codex to do anything".encode())
os.write(1, out)
(root / f"ready-{pid}").touch()
deadline = time.monotonic() + 40
while not (root / "go").exists() and time.monotonic() < deadline:
    if (root / "stop").exists(): sys.exit(0)
    time.sleep(.01)
if not (root / "go").exists(): sys.exit(0)
for i in range(int(sys.argv[2])):
    if (root / "stop").exists(): sys.exit(0)
    os.write(1, f"\x1b[2;{2+i%20}H".encode())
    time.sleep(.003)
(root / f"done-{pid}").touch()
while not (root / "stop").exists() and time.monotonic() < deadline:
    time.sleep(.02)
'''

def cpu(pid):
    fields = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()
    return (int(fields[11]) + int(fields[12])) / os.sysconf("SC_CLK_TCK")

def switches(pid):
    total = 0
    for task in Path(f"/proc/{pid}/task").iterdir():
        try:
            status = (task / "status").read_text()
        except FileNotFoundError:
            continue
        total += sum(int(line.split()[-1]) for line in status.splitlines()
                     if line.startswith(("voluntary_ctxt_switches:", "nonvoluntary_ctxt_switches:")))
    return total

def run(binary, directory):
    base = Path(directory)
    root, home, control = base / "repo", base / "home", base / "control"
    for path in (root, home, control):
        path.mkdir()
    (root / "sample.txt").write_text("fixture only\n")
    fixture = base / "fixture.py"
    fixture.write_text(fixture_source)
    (home / "config.toml").write_text(
        'terminal_persistence = "off"\nmax_live_sessions = 8\n'
        '[terminal.profiles."agent:codex"]\n'
        'title = "Perf Fixture"\nagent = true\n'
        f'command = {json.dumps(sys.executable)}\n'
        f'args = {json.dumps([str(fixture), str(control), str(args.events)])}\n'
    )
    env = {**os.environ, "FORGE_HOME": str(home), "FORGE_ICONS": "builtin",
           "DISPLAY": "", "WAYLAND_DISPLAY": ""}
    for key in ("FORGE_PTY_TRACE", "FORGE_PERSISTENT_TERMINALS"):
        env.pop(key, None)
    scope["BINARY"] = binary.resolve()
    term = Terminal(root, env)
    def wait(predicate, label):
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline:
            screen = term.capture()
            if predicate(screen):
                return screen
            time.sleep(.02)
        raise AssertionError(f"{label} missing:\n{term.capture()}")
    def click(label):
        screen = wait(lambda s: label in s, label)
        for y, row in enumerate(screen.splitlines()):
            if label in row:
                x = row.index(label)+1
                term.send(f"\x1b[<0;{x+1};{y+1}M".encode())
                term.send(f"\x1b[<0;{x+1};{y+1}m".encode())
                return
    try:
        wait(lambda s: "sample.txt" in s, "workspace")
        term.send(b"\x1b[1;4C")
        wait(lambda s: "+ Agent" in s, "Agent view")
        for i in range(args.agents):
            click("+ Agent")
            click("Agent · Perf Fixture")
            wait(lambda s: len(list(control.glob("ready-*"))) == i+1 and "PERF_FIXTURE_READY" in s,
                 f"fixture {i+1}")
        term.send(b"\x1b[1;4D")
        wait(lambda s: "EXPLORER" in s and "PERF_FIXTURE_READY" not in s, "hidden sessions")
        time.sleep(.3)
        a, c = cpu(term.pid), switches(term.pid)
        end = time.monotonic() + 2
        while time.monotonic() < end:
            term.capture()
            time.sleep(.02)
        idle, idle_switches = cpu(term.pid)-a, switches(term.pid)-c
        a, c = cpu(term.pid), switches(term.pid)
        start = time.monotonic()
        (control / "go").touch()
        wait(lambda s: len(list(control.glob("done-*"))) == args.agents, "completed cursor updates")
        wall = time.monotonic()-start
        active, active_switches = cpu(term.pid)-a, switches(term.pid)-c
        term.send(b"\x1b[1;4C")
        wait(lambda s: "PERF_FIXTURE_READY" in s and "Ask Codex to do anything" in s, "session still intact")
        print(f"{binary.name}: {args.agents} sessions, {args.agents*args.events} updates; idle CPU {idle*1000:.0f} ms / 2s ({idle_switches} switches); active CPU {active*1000:.0f} ms / {wall:.2f}s ({active_switches} switches)", flush=True)
        return idle, active, wall
    finally:
        (control / "stop").touch()
        term.close()

samples = [[], []]
for n in range(args.runs):
    for i in ([0, 1] if n % 2 == 0 else [1, 0]):
        with tempfile.TemporaryDirectory(prefix="forge-agent-perf-") as directory:
            samples[i].append(run([args.baseline,args.candidate][i], directory))
for i, measurements in enumerate(samples):
    print(f"{['baseline','candidate'][i]} median: idle {statistics.median(m[0] for m in measurements)*1000:.0f} ms; active {statistics.median(m[1] for m in measurements)*1000:.0f} ms; wall {statistics.median(m[2] for m in measurements):.2f}s", flush=True)
