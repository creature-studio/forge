#!/usr/bin/env python3
"""The runtime's display is authoritative even after its raw-byte ring wraps."""
import os
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile
import time

helpers = runpy.run_path(str(Path(__file__).with_name("smoke-terminal-runtime.py")))
client = helpers["client"]

def main(host_bin):
    with tempfile.TemporaryDirectory(prefix="forge-view-") as directory:
        path = Path(directory) / "host.sock"
        host = subprocess.Popen([host_bin, str(path)], start_new_session=True)
        session_id = None
        try:
            until = time.monotonic() + 5
            while not path.exists():
                assert host.poll() is None
                assert time.monotonic() < until
                time.sleep(.02)
            child = r'''
import os, tty, time
tty.setraw(0)
def write(data):
    while data:
        data = data[os.write(1, data):]
write(b"ORIGINAL\r\n" + b"history-row\r\n" * 32 + b"NORMAL-TAIL")
write(b"\x1b[?1049h\x1b[2J\x1b[H\x1b[31m")
# More bytes than the raw ring, without scrolling or changing the display.
for _ in range(160):
    write(b"\x1b[31m" * 1600)
write(b"ALT-LIVE\x1b[0m\x1b[4;6H\x1b[6n")
expected = b"\x1b[4;6R"
reply = b""
while len(reply) < len(expected):
    reply += os.read(0, len(expected) - len(reply))
assert reply == expected, reply
write(b"\x1b[?25l\x1b[?2004h\x1b]2;DETACHED-READY\x07")
assert os.read(0, 1) == b"q"
write(b"\x1b[?1049l\x1b[?25h\x1b[?2004l\x1b]2;NORMAL-READY\x07")
os.read(0, 1)
'''
            reply, _ = client(path, {"Create": {
                "program": sys.executable, "args": ["-u", "-c", child], "cwd": directory,
                "rows": 12, "cols": 40,
            }})
            original = reply["Created"]
            session_id = original["id"]
            # There is no attached UI during output, including the terminal query.
            time.sleep(1.0)

            def view(scrollback=0, revision=None, start=0, count=16):
                import json
                reply, body = client(path, {"View": {"id": session_id, "request": {
                    "revision": revision, "scrollback": scrollback, "start_row": start,
                    "count": count,
                }}})
                return reply["View"], json.loads(body)

            def wait_title(title):
                until = time.monotonic() + 8
                while True:
                    meta, rows = view()
                    if meta["title"] == title:
                        return meta, rows
                    assert time.monotonic() < until, meta
                    time.sleep(.1)

            def text(rows):
                return "\n".join("".join(c[0] for c in r["cells"]) for r in rows)

            meta, rows = wait_title("DETACHED-READY")
            assert meta["alternate_screen"] and meta["hide_cursor"] and meta["bracketed_paste"]
            assert not meta["reply_overflow"]
            assert meta["cursor"] == [3, 5]
            assert meta["next_row"] == meta["rows"]
            assert "ALT-LIVE" in text(rows)
            assert rows[0]["cells"][0][1] == 2, rows[0]
            print("PASS: alternate screen, color, cursor, bracketed paste, title, and DSR while detached")
            raw, _ = client(path, {"Read": {"id": session_id, "after": 0, "wait_ms": 0}})
            assert raw["Output"]["start"] > 0
            assert meta["output_cursor"] == raw["Output"]["latest"]
            print("PASS: complete visible state after >1 MiB of raw output was evicted")
            a, page1 = view(start=0, count=4)
            b, page2 = view(revision=a["revision"], start=a["next_row"], count=8)
            assert a["revision"] == b["revision"] and page1 + page2 == rows
            print("PASS: paged snapshots use a consistent revision")
            def frame(hashes=None, revision=None, wait=0):
                reply, body = client(path, {"Screen": {"id": session_id, "request": {
                    "after_revision": revision, "wait_ms": wait, "scrollback": 0,
                    "known_rows": hashes or [],
                }}})
                return reply["Screen"], body

            initial, full = frame()
            assert initial["view"]["revision"] == a["revision"]
            assert len(full) > 0 and len(initial["row_hashes"]) == 12
            start = time.monotonic()
            idle, empty = frame(initial["row_hashes"], initial["view"]["revision"], 200)
            assert idle["view"]["revision"] == initial["view"]["revision"]
            assert not empty and time.monotonic() - start >= .19
            print(f"PASS: binary frame {len(full)} bytes; unchanged frame 0 body bytes; event wait")
            client(path, {"Input": {"id": session_id}}, "q")
            meta, rows = wait_title("NORMAL-READY")
            changed, delta = frame(initial["row_hashes"], initial["view"]["revision"], 1000)
            assert changed["view"]["revision"] == meta["revision"] and len(delta) > 0
            assert not changed["view"]["alternate_screen"]
            assert not meta["alternate_screen"] and not meta["hide_cursor"]
            assert "NORMAL-TAIL" in text(rows) and "ALT-LIVE" not in text(rows)
            assert meta["scrollback_len"] > 0
            history, rows = view(scrollback=meta["scrollback_len"])
            assert history["hide_cursor"] and "ORIGINAL" in text(rows)
            live, rows = view()
            assert live["scrollback"] == 0 and "NORMAL-TAIL" in text(rows)
            reply, _ = client(path, "List")
            assert reply["Sessions"][0]["pid"] == original["pid"]
            print("PASS: primary screen and history survive alternate-screen exit and reconnect")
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
    main(sys.argv[1] if len(sys.argv) > 1 else "target/debug/examples/host")
