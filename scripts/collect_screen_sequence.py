#!/usr/bin/env python3
"""Capture styled terminal sequences from isolated CLI sessions using loopback providers."""
import argparse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import shutil
import socket
import struct
import tempfile
import threading
import time

from test_forge_terminal_state_cross_agent import Fixture
from test_forge_terminal_state_native_lifecycle import case


def grid(fixture, session):
    """Keep row data, attributes and cursor tied to one terminal revision."""
    for _ in range(12):
        start, revision, rows = 0, None, []
        while True:
            request = {"View": {"id": session, "request": {
                "revision": revision, "start_row": start, "count": 16, "scrollback": 0}}}
            header = json.dumps({"version": 2, "body_len": 0, "message": request}).encode()
            with socket.socket(socket.AF_UNIX) as conn:
                conn.settimeout(4)
                conn.connect(str(fixture.sock))
                conn.sendall(struct.pack(">I", len(header)) + header)
                stream = conn.makefile("rb")
                size, = struct.unpack(">I", stream.read(4))
                reply = json.loads(stream.read(size))
                body = stream.read(reply["body_len"])
            if "View" not in reply["message"]:
                break
            info = reply["message"]["View"]
            revision = info["revision"]
            rows.extend(json.loads(body))
            start = info["next_row"]
            if start == info["rows"]:
                return info, rows
    raise RuntimeError("could not capture a single terminal revision")


def sgr(flags):
    return "\033[" + ";".join(["0", *[str(code) for bit, code in enumerate((1, 2, 3, 4, 7))
                                     if flags & (1 << bit)]]) + "m"


class Recorder:
    def __init__(self):
        self.frames = []
        self.start = time.monotonic()

    def __call__(self, fixture, session, phase, label, draft=None):
        info, rows = grid(fixture, session)
        packet = ["\033[?1049h" if info["alternate_screen"] else ""]
        for index, row in enumerate(rows, 1):
            flags = -1
            packet.append(f"\033[{index};1H")
            for value, _, _, style in row["cells"]:
                if style & 64:
                    continue
                if style & 31 != flags:
                    flags = style & 31
                    packet.append(sgr(flags))
                packet.append(value or " ")
        row, col = info["cursor"]
        packet.extend(["\033[0m", f"\033[{row + 1};{col + 1}H",
                       "\033[?25l" if info["hide_cursor"] else "\033[?25h"])
        self.frames.append(dict(phase=phase, label=label, draft=draft, rows=info["rows"],
                                cols=info["cols"], ms=round((time.monotonic()-self.start)*1000),
                                packet="".join(packet)))


class LoopbackFixture:
    def __init__(self):
        self.requested = threading.Event()
        self.release = threading.Event()
        self.resumed = threading.Event()
        self.finish = threading.Event()
        fixture = self

        class Handler(BaseHTTPRequestHandler):
            def log_message(self, *_):
                pass

            def do_GET(self):
                model = {"name": "models/gemini-2.5-flash", "displayName": "Gemini Fixture",
                         "supportedGenerationMethods": ["generateContent", "countTokens"]}
                data = json.dumps({"models": [model]} if self.path.split("?")[0].endswith("/models")
                                  else model).encode()
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(data)))
                self.end_headers()
                self.wfile.write(data)

            def do_POST(self):
                size = int(self.headers.get("Content-Length", 0))
                if not 0 < size < 2_000_000:
                    self.send_error(400)
                    return
                body = json.loads(self.rfile.read(size))
                if self.path.split("?")[0].endswith("/v1/messages"):
                    self.anthropic(body)
                    return
                if ":streamGenerateContent" not in self.path:
                    self.send_error(404)
                    return
                self.send_response(200)
                self.send_header("Content-Type", "text/event-stream")
                self.end_headers()
                if not fixture.requested.is_set():
                    fixture.requested.set()
                    if not fixture.release.wait(24):
                        return
                    self.event({"functionCall": {"name": "run_shell_command",
                                                 "args": {"command": "printf FORGE_SEQUENCED_OK",
                                                          "description": "Print a fixture marker"}}},
                               finished=True)
                else:
                    fixture.resumed.set()
                    if not fixture.finish.wait(24):
                        return
                    for part in ("A short ", "local fixture ", "reply."):
                        self.event({"text": part}, finished=part == "reply.")
                        time.sleep(.15)

            def event(self, part, finished):
                candidate = {"content": {"role": "model", "parts": [part]}, "index": 0}
                if finished:
                    candidate["finishReason"] = "STOP"
                event = {"candidates": [candidate], "usageMetadata": {
                    "promptTokenCount": 10, "candidatesTokenCount": 6, "totalTokenCount": 16}}
                self.wfile.write(("data: " + json.dumps(event) + "\n\n").encode())
                self.wfile.flush()

            def anthropic(self, request):
                tool = any(spec.get("name") == "Bash" for spec in request.get("tools", []))
                if not request.get("stream"):
                    self.send_error(404)
                    return
                self.send_response(200)
                self.send_header("Content-Type", "text/event-stream")
                self.end_headers()
                if tool and not fixture.requested.is_set():
                    fixture.requested.set()
                    if not fixture.release.wait(24):
                        return
                    block = {"type": "tool_use", "id": "toolu_fixture", "name": "Bash", "input": {}}
                    delta = {"type": "input_json_delta", "partial_json": json.dumps({
                        "command": "touch FORGE_SEQUENCED_OK", "description": "Create a scratch marker"})}
                    reason = "tool_use"
                else:
                    if tool:
                        fixture.resumed.set()
                        if not fixture.finish.wait(24):
                            return
                    block = {"type": "text", "text": ""}
                    delta = {"type": "text_delta", "text": "Short local fixture reply."}
                    reason = "end_turn"
                message = {"id": "msg_fixture", "type": "message", "role": "assistant", "content": [],
                           "model": request["model"], "stop_reason": None, "stop_sequence": None,
                           "usage": {"input_tokens": 10, "output_tokens": 1}}
                for kind, data in [
                    ("message_start", {"message": message}),
                    ("content_block_start", {"index": 0, "content_block": block}),
                    ("content_block_delta", {"index": 0, "delta": delta}),
                    ("content_block_stop", {"index": 0}),
                    ("message_delta", {"delta": {"stop_reason": reason, "stop_sequence": None},
                                       "usage": {"output_tokens": 8}}),
                    ("message_stop", {}),
                ]:
                    event = json.dumps({"type": kind, **data})
                    self.wfile.write(f"event: {kind}\ndata: {event}\n\n".encode())
                    self.wfile.flush()

        self.server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

    def close(self):
        self.release.set()
        self.finish.set()
        self.server.shutdown()
        self.server.server_close()


def isolated_agent(name, width, record, guard):
    provider = LoopbackFixture()
    try:
        with tempfile.TemporaryDirectory(prefix="forge-classifier-cross-sequence-") as directory:
            f = Fixture(directory, 37, width)
            try:
                home = Path(directory) / "fixture-home"
                home.mkdir()
                # Fixture process gets no inherited credentials or provider settings.
                env = {key: os.environ[key] for key in ("PATH", "LANG", "LC_ALL") if key in os.environ}
                env.update(HOME=str(home), TERM="xterm-256color")
                url = f"http://127.0.0.1:{provider.server.server_port}"
                if name == "gemini":
                    config = home / ".gemini"
                    config.mkdir()
                    (config / "settings.json").write_text(json.dumps({
                        "security": {"auth": {"selectedType": "gemini-api-key"},
                                     "folderTrust": {"enabled": False}},
                        "general": {"enableAutoUpdate": False, "enableNotifications": False},
                        "privacy": {"usageStatisticsEnabled": False}, "telemetry": {"enabled": False},
                        "ui": {"showTips": False}}))
                    env.update(GEMINI_CLI_HOME=str(home), GEMINI_API_KEY="fixture-only",
                               GOOGLE_GEMINI_BASE_URL=url, NODE_OPTIONS=f"--require={guard}")
                    args = ["--model", "gemini-2.5-flash"]
                    ready = "Type your message"
                    approval = "● 1. Allow once"
                else:
                    (home / ".claude.json").write_text(json.dumps({
                        "hasCompletedOnboarding": True, "theme": "dark",
                        "projects": {str(f.cwd): {"hasTrustDialogAccepted": True}}}))
                    env.update(CLAUDE_CONFIG_DIR=str(home), ANTHROPIC_BASE_URL=url,
                               ANTHROPIC_AUTH_TOKEN="fixture-only",
                               CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC="1")
                    args = ["--strict-mcp-config", "--permission-mode", "default",
                            "--model", "claude-sonnet-4-6"]
                    ready = "❯"
                    approval = "❯ 1. Yes"
                program = shutil.which(name)
                if not program:
                    raise RuntimeError(f"{name} CLI is required")
                session = f.open("agent:" + name, name, program, args, env)

                def send(value):
                    f.rpc({"Input": {"id": session}}, value)

                def wait(predicate, phase):
                    result, ready = f.wait(session, predicate, timeout=18)
                    if not ready:
                        visible = [line.strip() for line in result["lines"] if line.strip()]
                        raise RuntimeError(f"{name} fixture did not reach {phase}: {visible[-24:]}")
                    return result

                def has(page, value):
                    return any(value.lower() in line.lower() for line in page["lines"])

                time.sleep(2)
                wait(lambda page: has(page, ready), "editable input")
                record(f, session, "idle", "idle", False)
                send(b"Test fixture interaction")
                wait(lambda page: has(page, "Test fixture interaction"), "draft")
                record(f, session, "draft", "idle", True)
                send(b"\r")
                wait(lambda _: provider.requested.is_set(), "loopback request")
                for _ in range(5):
                    time.sleep(.28)
                    record(f, session, "request", "working", False)
                provider.release.set()
                dialog = wait(lambda page: has(page, approval), "tool approval")
                record(f, session, "approval", "approval", None)
                if not has(dialog, "FORGE_SEQUENCED_OK"):
                    raise RuntimeError("the harmless fixture must have Allow once focused")
                send(b"\r")
                wait(lambda _: provider.resumed.is_set(), "resumed request")
                if name == "claude" and not (f.cwd / "FORGE_SEQUENCED_OK").is_file():
                    raise RuntimeError("approved scratch tool did not run")
                for _ in range(4):
                    time.sleep(.3)
                    record(f, session, "resumed", "working", False)
                provider.finish.set()
                wait(lambda page: has(page, "local fixture reply."), "completed reply")
                time.sleep(.6)
                record(f, session, "done", "idle", False)
            finally:
                f.close()
    finally:
        provider.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("agents", nargs="+", choices=("codex", "opencode", "gemini", "claude"))
    parser.add_argument("--width", type=int, default=112)
    args = parser.parse_args()
    sessions = []
    with tempfile.TemporaryDirectory(prefix="forge-gemini-loopback-") as directory:
        guard = Path(directory) / "loopback.cjs"
        # Disable outbound access before starting Gemini, including telemetry and update checks.
        guard.write_text("""
const {Socket} = require('node:net');
const connect = Socket.prototype.connect;
Socket.prototype.connect = function (...args) {
    const options = Array.isArray(args[0]) ? args[0][0] : args[0];
    if (options && typeof options === 'object' &&
        (options.host === '127.0.0.1' || options.path)) return connect.apply(this, args);
    throw new Error('Loopback-only Forge terminal fixture');
};
""")
        for name in args.agents:
            record = Recorder()
            if name in ("gemini", "claude"):
                isolated_agent(name, args.width, record, guard)
            else:
                case(name, width=args.width, sequence=record)
            if len({frame["label"] for frame in record.frames}) != 3:
                raise RuntimeError(f"{name}: incomplete labeled lifecycle")
            sessions.append(dict(agent=name, frames=record.frames))
    with args.out.open("x") as stream:
        json.dump(sessions, stream, ensure_ascii=False)
        stream.write("\n")


if __name__ == "__main__":
    main()
