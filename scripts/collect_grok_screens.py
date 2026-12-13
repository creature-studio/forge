"""Collect isolated Grok UI frames. The local proxy never forwards a request."""
import argparse
import json
import os
import socketserver
import subprocess
import tempfile
import threading
import time
from pathlib import Path


class Offline(socketserver.StreamRequestHandler):
    def handle(self):
        self.connection.settimeout(3)
        if self.rfile.readline(512).startswith(b"CONNECT ") and self.server.hold.is_set():
            self.server.pending.set()
            self.server.release.wait(20)


def collect(width, height, prompt, sequence=False, composer=False):
    with tempfile.TemporaryDirectory(prefix="forge-grok-") as home, \
            socketserver.ThreadingTCPServer(("127.0.0.1", 0), Offline) as proxy:
        proxy.hold = threading.Event()
        proxy.pending = threading.Event()
        proxy.release = threading.Event()
        threading.Thread(target=proxy.serve_forever, daemon=True).start()
        url = f"http://127.0.0.1:{proxy.server_address[1]}"
        env = dict(PATH=os.environ["PATH"], HOME=home, TERM="xterm-256color",
                   XAI_API_KEY="fixture-only", HTTPS_PROXY=url, HTTP_PROXY=url, LANG="C.UTF-8")

        def tmux(*args):
            return subprocess.check_output(["tmux", "-f", "/dev/null", "-S", home+"/sock", *args],
                                           cwd=home, env=env, text=True)

        def screen():
            return tmux("capture-pane", "-p").splitlines()

        frames = []

        def record(label, phase):
            y, x, visible = map(int, tmux("display-message", "-p",
                "#{cursor_y} #{cursor_x} #{cursor_flag}").split())
            frames.append(dict(profile="agent:grok", width=width, label=label, phase=phase,
                               frame=dict(lines=screen(), terminal=dict(cursor=[y, x],
                                          cursor_hidden=not visible))))

        try:
            tmux("new-session", "-d", "-x", str(width), "-y", str(height),
                 "exec grok --no-memory --no-subagents --fullscreen --disable-web-search")
            for _ in range(80):
                if "❯" in "".join(screen()):
                    break
                time.sleep(.1)
            else:
                raise RuntimeError("Grok did not open a composer")
            time.sleep(.4)
            record("idle", "startup")
            if composer:
                for key, phase in [("a", "single"), ("中文", "wide"), ("C-u", "clear"),
                                   (prompt, "sentence"), ("C-a", "home"), ("C-e", "end")]:
                    tmux("send-keys", key)
                    time.sleep(.45)
                    record("idle", phase)
                return frames
            tmux("send-keys", "-l", prompt)
            time.sleep(.3)
            proxy.hold.set()
            tmux("send-keys", "Enter")
            if not proxy.pending.wait(8):
                raise RuntimeError("No pending connection")
            if sequence:
                time.sleep(1.3)
                record("working", "request_open")
            time.sleep(.7 if sequence else 2)
            record("working", "offline_pending")
            tmux("send-keys", "C-c")
            time.sleep(.5)
            proxy.release.set()
            time.sleep(1)
            record("idle", "after_cancel")
            # Reject incomplete fixture sequences before exporting any labels.
            # These checks belong to the test harness and never enter inference.
            pending = ["\n".join(f["frame"]["lines"]) for f in frames[1:-1]]
            cancelled = "\n".join(frames[-1]["frame"]["lines"])
            if (any(prompt not in s or "Ctrl+c:cancel" not in s for s in pending)
                    or prompt not in cancelled or "Enter:send" not in cancelled
                    or "Ctrl+c:cancel" in cancelled):
                raise RuntimeError("Review Grok fixture: missing request or cancellation")
            return frames
        finally:
            proxy.release.set()
            tmux("kill-server")
            proxy.shutdown()
            time.sleep(.4)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("widths", type=int, nargs="+")
    parser.add_argument("--sequence", action="store_true")
    args = parser.parse_args()
    frames = []
    for width in args.widths:
        frames.extend(collect(width, 24 + width % 15, f"List {width} colors", args.sequence))
    with args.out.open("x") as out:
        json.dump(frames, out, ensure_ascii=False)
