#!/usr/bin/env python3
"""Real PTY regression for split SGR mouse reports and modal input isolation.

Run after cargo build -p forge. Uses an isolated workspace/configuration.
"""
import os
from pathlib import Path
import tempfile
import time

helper = Path(__file__).with_name("smoke-blame.py").resolve()
scope = {"__file__": str(helper)}
exec(compile(helper.read_text().split("\nwith tempfile.TemporaryDirectory", 1)[0], str(helper), "exec"), scope)
Terminal = scope["Terminal"]

with tempfile.TemporaryDirectory(prefix="forge-modal-input-") as tmp:
    root = Path(tmp, "repo")
    root.mkdir()
    home = Path(tmp, "config")
    terminal = Terminal(root, {**os.environ, "FORGE_HOME": str(home), "FORGE_ICONS": "builtin",
                               "DISPLAY": "", "WAYLAND_DISPLAY": ""})
    def wait(predicate, label):
        deadline = time.monotonic() + 8
        screen = ""
        while time.monotonic() < deadline:
            screen = terminal.capture()
            if predicate(screen):
                return screen
            time.sleep(.06)
        raise AssertionError(label + "\n" + screen)

    try:
        wait(lambda s: "Files" in s, "workspace ready")
        terminal.send(b"\x1b[19~")
        wait(lambda s: "AGENT SESSIONS" in s and "bash" in s, "shell ready")
        terminal.send(b"PS1='MODAL_PROMPT> '\r")
        wait(lambda s: any(r.rstrip().endswith("MODAL_PROMPT>") for r in s.splitlines()), "shell prompt")
        terminal.send(b"\x11")
        wait(lambda s: "Exit Forge" in s, "exit confirmation open")

        terminal.send(b"MODAL_KEY_LEAK")
        assert "Exit Forge" in terminal.capture()
        terminal.send(b"\x1b[200~MODAL_PASTE_LEAK\x1b[201~")
        assert "Exit Forge" in terminal.capture()
        terminal.send(b"\x1b[20~")  # F9 cannot replace a confirmation.
        assert "Exit Forge" in terminal.capture()
        terminal.send(b"\x1b[<35;75;8M")  # Complete report.
        assert "Exit Forge" in terminal.capture()
        for delay in (.012, .035, .055):
            os.write(terminal.master, b"\x1b")
            time.sleep(delay)
            os.write(terminal.master, b"[<35;75;8M")
            time.sleep(.15)
            screen = terminal.capture()
            assert "Exit Forge" in screen, f"fragment {delay}s incorrectly cancelled confirmation\n" + screen

        # A regular click on the PTY backdrop is not a confirmation.
        terminal.send(b"\x1b[<0;110;27M\x1b[<0;110;27m")
        assert "Exit Forge" in terminal.capture()
        terminal.send(b"\x1b")
        screen = wait(lambda s: "Exit Forge" not in s and
                      any(r.rstrip().endswith("MODAL_PROMPT>") for r in s.splitlines()),
                      "genuine Escape cancelled popup; prompt remained clean")
        assert "MODAL_KEY_LEAK" not in screen and "MODAL_PASTE_LEAK" not in screen and "[<35;" not in screen, screen

        # Same shell accepts real input after cancellation.
        terminal.send(b"printf OK > modal-input-ok\r")
        wait(lambda s: (root / "modal-input-ok").is_file() and
             (root / "modal-input-ok").read_text() == "OK", "normal shell input after cancel")
        terminal.send(b"\x11")
        wait(lambda s: "Exit Forge" in s, "second confirmation")
        os.write(terminal.master, b"\r")
        end = time.monotonic() + 8
        while time.monotonic() < end:
            pid, status = os.waitpid(terminal.pid, os.WNOHANG)
            if pid:
                assert os.waitstatus_to_exitcode(status) == 0
                os.close(terminal.master)
                terminal = None
                break
            time.sleep(.05)
        assert terminal is None, "Enter did not exit Forge"
        print("PASS: real PTY; split mouse reports (12/35/55ms), ordinary typing, paste and backdrop clicks remain modal; Esc cancels; shell resumes; Enter exits")
    finally:
        if terminal is not None:
            terminal.close()
