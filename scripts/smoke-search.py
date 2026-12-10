#!/usr/bin/env python3
"""Search-only PTY smoke in a disposable workspace. Run after cargo build -p forge."""
import os
from pathlib import Path
import subprocess
import tempfile
import time

BINARY = Path(os.environ.get("FORGE_SMOKE_BINARY", Path(__file__).resolve().parents[1] / "target/debug/forge")).resolve()


def smoke():
    with tempfile.TemporaryDirectory(prefix="forge-search-") as directory:
        root = Path(directory)
        (root / "src").mkdir()
        (root / "src/deep.rs").write_text("line one\nneedle42\nline three\n")
        for folder in ["node_modules", "target", "dist", "build", ".next", "coverage", ".git"]:
            (root / folder).mkdir()
            (root / folder / "excluded.rs").write_text("needle42\n")
        socket = f"forge-search-{os.getpid()}"
        env = {**os.environ, "FORGE_HOME": str(root.parent / (root.name + "-cfg")), "FORGE_ICONS": "builtin", "LC_ALL": "C.UTF-8"}
        # Keep test configuration outside the searched workspace.
        with tempfile.TemporaryDirectory(prefix="forge-search-config-") as config:
            env["FORGE_HOME"] = config
            def tm(*args):
                return subprocess.check_output(["tmux", "-u", "-L", socket, *args], env=env, text=True)
            def drain(seconds=.3):
                time.sleep(seconds)
                data = tm("capture-pane", "-pt", "ui").encode()
                assert b"panicked at" not in data
                return data
            def key(*keys):
                tm("send-keys", "-t", "ui", *keys)
            def raw(text):
                tm("send-keys", "-t", "ui", "-l", text)
            def send(keys, seconds=.4):
                # Translate the original test's explicit control sequences to
                # tmux input; ordinary query characters are sent literally.
                keys = keys.decode()
                while keys:
                    if keys.startswith("\x1b[102;6u") or keys.startswith("\x06"):
                        key("C-k")
                        time.sleep(.15)
                        raw("file contents")
                        key("Enter")
                        keys = keys[8:] if keys.startswith("\x1b[102;6u") else keys[1:]
                        time.sleep(.15)
                    elif keys.startswith("\x1br"):
                        key("M-r")
                        keys = keys[2:]
                    elif keys[0] in "\x10\x7f\x1b\r\x03":
                        key({"\x10":"C-p","\x7f":"BSpace","\x1b":"Escape","\r":"Enter","\x03":"C-c"}[keys[0]])
                        keys = keys[1:]
                    else:
                        raw(keys[0])
                        keys = keys[1:]
                return drain(seconds)
            def expect(data, text):
                assert text in data, repr(text) + " absent:\n" + data.decode(errors="replace")[-6000:]

            try:
                tm("-f", "/dev/null", "new-session", "-d", "-s", "ui", "-x", "130", "-y", "32", "-c", str(root), str(BINARY))
                drain(1)
                expect(send(b"\x10deeprs"), b"deep.rs")
                expect(send(b"x"), b"No results")
                expect(send(b"\x7f"), b"deep.rs")
                send(b"\x1b")
                results = send(b"\x06needle")
                expect(results, b"deep.rs:2")
                expect(results, b"1 results")
                expect(results, b"line one")
                expect(results, b"line three")
                expect(results, b"1 matches")
                assert b"excluded.rs" not in results
                send(b"\r")
                # Reopening workspace content search restores its query and regex mode.
                content_open = b"\x1b[102;6u"
                expect(send(content_open), b"> needle")
                expect(send(b"\x7f" * 32 + b"needle\\d+\x1br", 1.4), b"1 results")
                send(b"\x1b")
                expect(send(content_open), b"Search contents")
                expect(send(b"\x7f" * 32 + b"[", 1.2), b"Failed:")
                expect(send(b"\x1br"), b"No results")
                send(b"\x1b")
                # Cancel during the debounce and immediately open the other mode.
                send(content_open + b"\x7f" * 32 + b"needle", 0.02)
                send(b"\x1b", 0.05)
                expect(send(b"\x10" + b"\x7f" * 32 + b"deep"), b"deep.rs")
                send(b"\x1b")
                (root / "freshly-created.rs").write_text("fresh\n")
                drain(1)
                expect(send(b"\x10" + b"\x7f" * 32 + b"freshly"), b"freshly-created.rs")
                send(b"\x1b")
                send(b"\x03")
                print("PASS: filename cache, no results, live content context/line numbers, regex/errors, Esc/races, watcher refresh")
            finally:
                subprocess.run(["tmux", "-L", socket, "kill-server"], env=env, capture_output=True)

if __name__ == "__main__":
    smoke()
