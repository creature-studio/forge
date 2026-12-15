#!/usr/bin/env python3
"""Read-only ACP smoke probe. Does not connect to a live terminal or grant permissions."""
import argparse
import json
import os
import secrets
import selectors
import shutil
import signal
import subprocess
import tempfile
import time
from pathlib import Path

MAX_LINE = 1024 * 1024


class AcpProbe:
    def __init__(self, process):
        self.process = process
        self.responses = selectors.DefaultSelector()
        self.responses.register(process.stdout, selectors.EVENT_READ)
        self.pending = b""
        self.next_id = 0
        self.messages = []
        self.permissions_requested = 0

    def send(self, message):
        self.process.stdin.write(json.dumps({"jsonrpc": "2.0", **message}).encode() + b"\n")
        self.process.stdin.flush()

    def receive(self, deadline):
        while b"\n" not in self.pending:
            delay = deadline - time.monotonic()
            if delay <= 0 or not self.responses.select(delay):
                raise TimeoutError("no response before deadline")
            chunk = os.read(self.process.stdout.fileno(), 65536)
            if not chunk:
                raise EOFError("agent closed stdout")
            self.pending += chunk
            if len(self.pending) > MAX_LINE:
                raise ValueError("ACP response exceeds smoke probe bound")
        line, self.pending = self.pending.split(b"\n", 1)
        return json.loads(line)

    def call(self, method, params, timeout):
        self.next_id += 1
        id = self.next_id
        self.send({"id": id, "method": method, "params": params})
        deadline = time.monotonic() + timeout
        while True:
            msg = self.receive(deadline)
            if "method" in msg:
                if msg["method"] == "session/request_permission":
                    self.permissions_requested += 1
                    self.send({"id": msg["id"], "result": {"outcome": {"outcome": "cancelled"}}})
                elif "id" in msg:
                    self.send({"id": msg["id"], "error": {"code": -32601, "message": "Probe does not implement that client method"}})
                elif msg["method"] == "session/update":
                    update = msg.get("params", {}).get("update", {})
                    if update.get("sessionUpdate") == "agent_message_chunk" and len(self.messages) < 128:
                        self.messages.append(update.get("content", {}).get("text", "")[:4096])
                continue
            if msg.get("id") != id:
                continue
            if "error" in msg:
                e = msg["error"]
                code = e.get("code")
                message = e.get("message", "").lower()
                category = next((name for name, tokens in {
                    "auth": ("auth", "sign in", "login", "api key"),
                    "quota": ("quota", "usage limit", "rate limit"),
                    "network": ("connect", "network", "fetch"),
                    "configuration": ("provider", "model", "config"),
                }.items() if any(token in message for token in tokens)), "unclassified")
                raise RuntimeError(f"ACP error {code} ({category})")
            return msg["result"]

    def close(self):
        self.responses.close()


def run(binary, do_prompt):
    phase = "launch"
    with tempfile.TemporaryDirectory(prefix="forge-acp-probe-") as directory:
        process = subprocess.Popen(
            [binary, "acp"], cwd=directory, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL, start_new_session=True,
        )
        probe = AcpProbe(process)
        try:
            phase = "initialize"
            info = probe.call("initialize", {
                "protocolVersion": 1,
                "clientCapabilities": {"fs": {"readTextFile": False, "writeTextFile": False}, "terminal": False},
                "clientInfo": {"name": "forge-acp-probe", "version": "0.1.0"},
            }, 15)
            assert info.get("protocolVersion") == 1, "unexpected negotiated version"
            print(f"{Path(binary).name}: ACP v1 initialized", flush=True)
            phase = "new session"
            session = probe.call("session/new", {"cwd": directory, "mcpServers": []}, 25)
            print(f"{Path(binary).name}: isolated session created", flush=True)
            if do_prompt:
                phase = "prompt"
                token = "ACP_" + secrets.token_hex(4)
                result = probe.call("session/prompt", {
                    "sessionId": session["sessionId"],
                    "prompt": [{"type": "text", "text": f"Reply with exactly {token}. Do not use any tools."}],
                }, 75)
                stop = result.get("stopReason")
                matched = token in "".join(probe.messages)
                print(f"{Path(binary).name}: stop={stop}; reply_verified={matched}; permissions_cancelled={probe.permissions_requested}", flush=True)
                return stop == "end_turn" and matched
            return True
        except (RuntimeError, ValueError, TimeoutError, EOFError, BrokenPipeError, AssertionError, KeyError) as error:
            print(f"{Path(binary).name}: {phase}: {type(error).__name__}: {error}", flush=True)
            return False
        finally:
            probe.close()
            try:
                os.killpg(process.pid, signal.SIGTERM)
            except ProcessLookupError:
                pass
            try:
                process.wait(timeout=3)
            except subprocess.TimeoutExpired:
                os.killpg(process.pid, signal.SIGKILL)
                process.wait(timeout=3)
            process.stdin.close()
            process.stdout.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("agents", nargs="+", help="Agent executable names or paths with an 'acp' subcommand")
    parser.add_argument("--prompt", action="store_true", help="Also make one model request per client using the native account")
    args = parser.parse_args()
    outcomes = []
    for name in args.agents:
        binary = shutil.which(name)
        if not binary:
            print(f"{name}: executable unavailable", flush=True)
            outcomes.append(False)
        else:
            outcomes.append(run(binary, args.prompt))
    raise SystemExit(0 if all(outcomes) else 1)


if __name__ == "__main__":
    main()
