"""Record an authenticated agy CLI in an empty scratch workspace.

Each invocation sends one greeting to the configured provider. Review the
local output before sharing it. Screen markers synchronize recording only.
"""
import argparse
import json
from pathlib import Path
import subprocess
import tempfile
import time


def collect(cols, rows, greeting, during=False):
    with tempfile.TemporaryDirectory(prefix="forge-agy-") as directory:
        def tm(*args):
            return subprocess.check_output(
                ["tmux", "-S", directory + "/socket", *args], text=True, timeout=6)

        def wait(marker):
            for _ in range(250):
                if marker in tm("capture-pane", "-p"):
                    return
                time.sleep(.12)
            raise RuntimeError(f"agy did not show {marker!r}")

        frames = []
        start = time.monotonic()

        def record(phase, label="idle", draft=False):
            fmt = "#{cursor_y} #{cursor_x} #{cursor_flag} #{alternate_on}"
            for _ in range(10):
                pos = tm("display-message", "-p", fmt)
                lines = tm("capture-pane", "-e", "-p").splitlines()
                if pos == tm("display-message", "-p", fmt):
                    break
            else:
                raise RuntimeError("unstable cursor")
            y, x, visible, alt = map(int, pos.split())
            packet = "\033[?1049h" if alt else ""
            packet += "".join(f"\033[{i};1H{s}" for i, s in enumerate(lines, 1))
            packet += f"\033[0m\033[{y+1};{x+1}H" + ("\033[?25h" if visible else "\033[?25l")
            frames.append(dict(phase=phase, label=label, draft=draft, rows=rows, cols=cols,
                               ms=round((time.monotonic()-start)*1000), packet=packet))

        work = Path(directory, "work")
        work.mkdir()
        tm("new-session", "-d", "-x", str(cols), "-y", str(rows), "-c", str(work), "agy")
        try:
            wait("Yes, I trust this folder")
            record("trust", "approval", None)
            tm("send-keys", "Enter")
            wait("? for shortcuts")
            record("welcome")
            tm("send-keys", "-l", greeting)
            wait(greeting)
            record("draft", draft=True)
            tm("send-keys", "Enter")
            wait("Generating...")
            if during:
                record("start", "working")
                tm("send-keys", "/")
                time.sleep(.45)
                screen = tm("capture-pane", "-p")
                if "Generating..." not in screen or "tab Complete" not in screen:
                    raise RuntimeError("no overlapping generation and completion menu")
                record("during", "working", True)
                tm("send-keys", "C-u")
                time.sleep(.45)
            for _ in range(6):
                if "Generating..." not in tm("capture-pane", "-p"):
                    break
                record("request", "working")
                time.sleep(.4)
            wait("? for shortcuts")
            record("completed")
            tm("send-keys", "/")
            wait("tab Complete")
            record("menu", draft=True)
            tm("send-keys", "Down")
            time.sleep(.3)
            record("move", draft=True)
            tm("send-keys", "Escape")
            time.sleep(.4)
            tm("send-keys", "C-u")
            time.sleep(.4)
            record("closed")
            return [{"agent": "agy", "frames": frames}]
        finally:
            tm("kill-server")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("--cols", type=int, required=True)
    parser.add_argument("--rows", type=int, required=True)
    parser.add_argument("--english", action="store_true")
    parser.add_argument("--during", action="store_true")
    args = parser.parse_args()
    prompt = ("Reply with one short greeting. No tools." if args.english
              else "你好，请只回复一句问候，不调用工具。")
    with args.out.open("x") as stream:
        json.dump(collect(args.cols, args.rows, prompt, args.during), stream, ensure_ascii=False)
