#!/usr/bin/env python3
"""Exercise the development PTY host with genuinely independent client processes."""
import json
import os
from pathlib import Path
import socket
import struct
import subprocess
import sys
import tempfile
import time

VERSION = 2

def receive(sock, size):
    parts = bytearray()
    while len(parts) < size:
        chunk = sock.recv(size - len(parts))
        if not chunk:
            raise RuntimeError("unexpected EOF")
        parts.extend(chunk)
    return bytes(parts)

def request(path, message, body=b""):
    header = json.dumps({"version": VERSION, "body_len": len(body), "message": message}).encode()
    with socket.socket(socket.AF_UNIX) as sock:
        sock.settimeout(5)
        sock.connect(str(path))
        sock.sendall(struct.pack(">I", len(header)) + header + body)
        frame = json.loads(receive(sock, struct.unpack(">I", receive(sock, 4))[0]))
        data = receive(sock, frame["body_len"])
    assert frame["version"] == VERSION
    assert not (isinstance(frame["message"], dict) and "Error" in frame["message"]), frame
    return frame["message"], data

def client(path, message, body=""):
    # A new OS process on each call, not just another socket in this process.
    raw = subprocess.check_output(
        [sys.executable, __file__, "--client", str(path), json.dumps(message), body],
        text=True, timeout=8,
    )
    reply, data = json.loads(raw)
    return reply, bytes.fromhex(data)

def smoke(host_bin):
    with tempfile.TemporaryDirectory(prefix="forge-rt-") as directory:
        path = Path(directory) / "host.sock"
        host = subprocess.Popen([host_bin, str(path)], start_new_session=True)
        session_id = None
        try:
            until = time.monotonic() + 5
            while not path.exists():
                assert host.poll() is None, "host exited"
                assert time.monotonic() < until, "host startup timeout"
                time.sleep(0.02)
            shell = (
                'printf "READY:%s\\n" "$$"; sleep 1; printf "BACKGROUND:%s\\n" "$$"; '
                'while IFS= read -r value; do '
                'case "$value" in SIZE) stty size;; *) printf "REPLY:%s:%s\\n" "$$" "$value";; esac; done'
            )
            reply, _ = client(path, {"Create": {
                "program": "/bin/sh", "args": ["-c", shell], "cwd": directory,
                "rows": 24, "cols": 80,
            }})
            original = reply["Created"]
            session_id = original["id"]
            pid = original["pid"]
            # The creating process has already exited. No client is attached.
            time.sleep(1.25)
            reply, _ = client(path, "List")
            assert reply["Sessions"][0]["id"] == session_id
            assert reply["Sessions"][0]["pid"] == pid
            assert reply["Sessions"][0]["exit_code"] is None
            cursor = 0

            def read_until(expected):
                nonlocal cursor
                data = bytearray()
                until = time.monotonic() + 5
                while expected not in data:
                    assert time.monotonic() < until, (expected, data)
                    reply, chunk = client(path, {"Read": {
                        "id": session_id, "after": cursor, "wait_ms": 250,
                    }})
                    info = reply["Output"]
                    assert info["start"] == cursor, "unexpected output loss"
                    cursor = info["next"]
                    data.extend(chunk)
                return data

            initial = read_until(f"BACKGROUND:{pid}".encode())
            assert f"READY:{pid}".encode() in initial
            print(f"PASS: detached process PID {pid} survived client exit and emitted background output")
            client(path, {"Input": {"id": session_id}}, "hello-runtime\n")
            read_until(f"REPLY:{pid}:hello-runtime".encode())
            print("PASS: new client writes to the original PTY")
            client(path, {"Resize": {"id": session_id, "rows": 31, "cols": 97}})
            client(path, {"Input": {"id": session_id}}, "SIZE\n")
            read_until(b"31 97")
            print("PASS: native PTY resize")
            client(path, {"Terminate": {"id": session_id}})
            session_id = None
            reply, _ = client(path, "List")
            assert reply["Sessions"] == []
            until = time.monotonic() + 5
            while True:
                try:
                    os.kill(pid, 0)
                except ProcessLookupError:
                    break
                assert time.monotonic() < until, "child was not reaped"
                time.sleep(0.05)
            print("PASS: explicit termination and child reaping")
        finally:
            if session_id is not None and host.poll() is None:
                try:
                    client(path, {"Terminate": {"id": session_id}})
                except Exception:
                    pass
            if host.poll() is None:
                host.terminate()
            try:
                host.wait(timeout=3)
            except subprocess.TimeoutExpired:
                host.kill()
                host.wait()

if __name__ == "__main__":
    if len(sys.argv) > 1 and sys.argv[1] == "--client":
        reply, data = request(sys.argv[2], json.loads(sys.argv[3]), sys.argv[4].encode())
        print(json.dumps([reply, data.hex()]))
    else:
        smoke(sys.argv[1] if len(sys.argv) > 1 else "target/debug/examples/host")
