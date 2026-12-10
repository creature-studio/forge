#!/usr/bin/env python3
"""Compare outer backend ANSI output and write syscalls using an isolated raw PTY.

Build and save the benchmark-terminal-output Release example before/after
the backend patch, then pass both binaries. No real Agent or terminal
session is touched. Requires Linux and strace.
"""
import argparse
import errno
import hashlib
import os
from pathlib import Path
import pty
import re
import subprocess
import tempfile
import tty

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("baseline", type=Path)
parser.add_argument("candidate", type=Path)
parser.add_argument("--rounds", type=int, default=100)
args = parser.parse_args()
assert 1 <= args.rounds <= 1000

def run(binary, workload, trace):
    master, slave = pty.openpty()
    tty.setraw(slave)
    command = ["strace", "-qq", "-e", "trace=write,writev", "-s", "0", "-o", str(trace),
               str(binary.resolve()), "direct", workload, str(args.rounds)]
    digest = hashlib.sha256()
    size = 0
    try:
        process = subprocess.Popen(command, stdout=slave, stderr=subprocess.PIPE)
        os.close(slave)
        slave = None
        try:
            while True:
                try:
                    data = os.read(master, 65536)
                except OSError as error:
                    if error.errno == errno.EIO:
                        break
                    raise
                if not data:
                    break
                digest.update(data)
                size += len(data)
            _, stderr = process.communicate(timeout=10)
            assert process.returncode == 0, stderr.decode(errors="replace")
        finally:
            if process.poll() is None:
                process.kill()
                process.wait()
    finally:
        os.close(master)
        if slave is not None:
            os.close(slave)
    writes = sum(bool(re.match(r"^(write|writev)\(1,", line)) for line in trace.read_text().splitlines())
    print(f"{binary.name} {workload}: {size} bytes, stdout writes={writes}, {digest.hexdigest()}", flush=True)
    return size, digest.hexdigest(), writes

with tempfile.TemporaryDirectory(prefix="forge-output-bench-") as directory:
    trace = Path(directory) / "writes.txt"
    for workload in ("sparse", "row", "dense"):
        old = run(args.baseline, workload, trace)
        new = run(args.candidate, workload, trace)
        assert old[:2] == new[:2], f"ANSI stream mismatch: {workload}"
        assert new[2] <= old[2], f"more stdout syscalls: {workload}"
        print(f"PASS: {workload}, exact byte stream; {old[2]} -> {new[2]} writes", flush=True)
