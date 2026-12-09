#!/usr/bin/env python3
"""Exercise the actual Forge executable and daemon ownership."""
import concurrent.futures
import json
import os
from pathlib import Path
import re
import runpy
import signal
import subprocess
import sys
import tempfile
import time

request = runpy.run_path(str(Path(__file__).with_name("smoke-terminal-runtime.py")))["request"]

def main(binary):
    binary = str(Path(binary).resolve())
    with tempfile.TemporaryDirectory(prefix="forge-launch-") as directory:
        home = Path(directory) / "home"
        env = dict(os.environ, FORGE_HOME=str(home))
        path = home / "runtime" / "host.sock"

        def cli(*args, check=True):
            return subprocess.run([binary, "runtime", *args], env=env, text=True,
                capture_output=True, timeout=12, check=check)

        def start():
            result = cli("start")
            return int(re.search(r"PID (\d+)", result.stdout).group(1))

        def wait_absent():
            end = time.monotonic() + 5
            while path.exists():
                assert time.monotonic() < end, "socket was not removed"
                time.sleep(.025)

        pids = set()
        try:
            assert "Not running" in cli("status").stdout
            assert not home.exists(), "status created runtime directory"
            with concurrent.futures.ThreadPoolExecutor(max_workers=8) as pool:
                pids.update(pool.map(lambda _: start(), range(8)))
            assert len(pids) == 1, pids
            first = next(iter(pids))
            status, _ = request(path, "Ping")
            generation = status["Host"]["generation"]
            assert status["Host"]["pid"] == first
            assert (home / "runtime").stat().st_mode & 0o777 == 0o700
            assert path.stat().st_mode & 0o777 == 0o600
            print(f"PASS: eight simultaneous Forge clients share one daemon PID {first}", flush=True)

            reply, _ = request(path, {"Create": {
                "program": "/bin/sh", "args": ["-c", "printf 'PERSISTENT\\n'; cat"],
                "cwd": directory, "rows": 24, "cols": 80,
            }})
            session = reply["Created"]
            session_id = session["id"]
            assert cli("stop", check=False).returncode != 0
            assert session_id in cli("list").stdout
            print("PASS: daemon persists after launcher exits; stop refuses retained sessions", flush=True)

            # A client is killed with an open socket. Its PTY must not be killed.
            client = subprocess.Popen([sys.executable, "-c",
                "import socket,sys,time; s=socket.socket(socket.AF_UNIX); s.connect(sys.argv[1]); print('ready',flush=True); time.sleep(60)",
                str(path)], stdout=subprocess.PIPE, text=True)
            try:
                assert client.stdout.readline().strip() == "ready"
                client.kill()
                client.wait(timeout=3)
            finally:
                if client.poll() is None:
                    client.kill()
                    client.wait()
            assert start() == first
            reply, _ = request(path, "List")
            assert reply["Sessions"][0]["pid"] == session["pid"]
            request(path, {"Input": {"id": session_id}}, b"still-alive\n")
            cursor = 0
            output = b""
            end = time.monotonic() + 5
            while b"still-alive" not in output:
                assert time.monotonic() < end, output
                reply, chunk = request(path, {"Read": {"id": session_id, "after": cursor, "wait_ms": 250}})
                cursor = reply["Output"]["next"]
                output += chunk
            print("PASS: killed client does not kill its PTY; reconnect keeps PID and input", flush=True)

            cli("terminate", session_id)
            cli("stop")
            wait_absent()
            print("PASS: explicit termination and clean daemon shutdown", flush=True)

            second = start()
            pids.add(second)
            os.kill(second, signal.SIGKILL)
            end = time.monotonic() + 5
            while True:
                result = cli("status", check=False)
                if result.returncode == 0 and "Not running" in result.stdout:
                    break
                assert time.monotonic() < end, result.stderr
                time.sleep(.05)
            assert path.exists(), "expected stale Unix socket"
            third = start()
            pids.add(third)
            assert third != second
            status, _ = request(path, "Ping")
            assert status["Host"]["generation"] != generation
            assert status["Host"]["sessions"] == 0
            cli("stop")
            wait_absent()
            print("PASS: killed daemon releases kernel lock; stale socket recovered with new generation", flush=True)
        finally:
            # Never touch the real Forge home or any unrelated processes.
            try:
                if path.exists():
                    reply, _ = request(path, "List")
                    for session in reply["Sessions"]:
                        cli("terminate", session["id"], check=False)
                    cli("stop", check=False)
            except Exception:
                pass

if __name__ == "__main__":
    main(sys.argv[1] if len(sys.argv) > 1 else "target/debug/forge")
