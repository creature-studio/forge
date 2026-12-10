#!/usr/bin/env python3
"""Compare real TUI Git-status filtering on a disposable wide repository.

Usage: python3 scripts/benchmark-status-filter-ui.py OLD_BINARY NEW_BINARY
Requires Git and tmux. Times Enter to the first correctly filtered screen,
including tmux IPC and capture overhead; does not measure isolated algorithm time.
"""
import argparse
import os
from pathlib import Path
import statistics
import subprocess
import tempfile
import time

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("baseline", type=Path)
parser.add_argument("candidate", type=Path)
parser.add_argument("--files", type=int, default=4000, help="tracked and untracked files each")
parser.add_argument("--runs", type=int, default=3)
args = parser.parse_args()
assert args.files > 10 and args.runs > 0
binaries = [args.baseline.resolve(), args.candidate.resolve()]

def git(root, *args):
    return subprocess.check_output(["git", "-C", str(root), *args], text=True)

def bench(root, home, binary, socket):
    env = {**os.environ, "FORGE_HOME": str(home), "TERM": "xterm-256color",
           "FORGE_ICONS": "builtin", "DISPLAY": "", "WAYLAND_DISPLAY": ""}
    env.pop("FORGE_PTY_TRACE", None)
    env.pop("FORGE_PERSISTENT_TERMINALS", None)
    def tm(*args):
        return subprocess.check_output(["tmux", "-u", "-L", socket, *args], env=env, text=True)
    def capture():
        return tm("capture-pane", "-pt", "app")
    def wait(predicate, label):
        deadline = time.monotonic() + 25
        while time.monotonic() < deadline:
            screen = capture()
            if predicate(screen):
                return screen
            time.sleep(.005)
        raise AssertionError(f"{label} missing:\n{capture()}")
    try:
        tm("-f", "/dev/null", "new-session", "-d", "-s", "app", "-x", "140", "-y", "35",
           "-c", str(root), str(binary))
        wait(lambda s: "a-clean-00000.txt" in s and "main" in s, "ready Git root")
        # Give initial background Git scan and selected preview time to settle.
        time.sleep(.7)
        tm("send-keys", "-t", "app", "C-k")
        wait(lambda s: "Commands" in s, "command palette")
        tm("send-keys", "-t", "app", "-l", "filter: untracked files")
        wait(lambda s: "Filter: untracked files" in s, "filter action")
        start = time.perf_counter()
        tm("send-keys", "-t", "app", "Enter")
        screen = wait(lambda s: "z-new-00000.txt" in s and "a-clean-00000.txt" not in s
                      and "Filter: untracked files" not in s, "filtered tree")
        elapsed = (time.perf_counter() - start) * 1000
        assert "z-new-00001.txt" in screen
        tm("send-keys", "-t", "app", "C-k")
        wait(lambda s: "Commands" in s, "command palette")
        tm("send-keys", "-t", "app", "-l", "filter: all files")
        wait(lambda s: "Filter: all files" in s, "reset action")
        tm("send-keys", "-t", "app", "Enter")
        # The selection may remain at the untracked path after clearing filter.
        tm("send-keys", "-t", "app", "Home")
        wait(lambda s: "a-clean-00000.txt" in s and "Filter: all files" not in s, "all files restored")
        return elapsed
    finally:
        subprocess.run(["tmux", "-L", socket, "kill-server"], env=env, capture_output=True)

with tempfile.TemporaryDirectory(prefix="forge-filter-ui-") as directory:
    base = Path(directory)
    root = base / "repo"
    root.mkdir()
    git(root, "init", "-qb", "main")
    for i in range(args.files):
        (root / f"a-clean-{i:05}.txt").write_text("tracked\n")
    git(root, "add", ".")
    git(root, "-c", "user.name=Benchmark", "-c", "user.email=bench@example.invalid", "commit", "-qm", "base")
    for i in range(args.files):
        (root / f"z-new-{i:05}.txt").write_text("untracked\n")
    expected = git(root, "status", "--porcelain", "--untracked-files=all")
    assert len(expected.splitlines()) == args.files
    measurements = [[], []]
    for run in range(args.runs):
        # Alternate order to reduce systematic warm-cache bias.
        for index in ([0, 1] if run % 2 == 0 else [1, 0]):
            value = bench(root, base / f"cfg-{run}-{index}", binaries[index],
                          f"forge-filter-ui-{os.getpid()}-{run}-{index}")
            measurements[index].append(value)
            print(f"{['baseline','candidate'][index]} run {run+1}: {value:.2f} ms", flush=True)
    assert git(root, "status", "--porcelain", "--untracked-files=all") == expected
    a, b = [statistics.median(values) for values in measurements]
    print(f"PASS: {args.files*2} root files, {args.files} untracked; median {a:.2f} -> {b:.2f} ms ({a/b:.2f}x); repository unchanged")
