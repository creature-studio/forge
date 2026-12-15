#!/usr/bin/env python3
"""Restart a real Forge UI; verify workspace, terminal configuration and retained output."""
import json
import os
from pathlib import Path
import subprocess as sp
import tempfile
import time

binary = Path(__file__).resolve().parents[1] / "target/debug/forge"
with tempfile.TemporaryDirectory(prefix="forge-restore-") as tmp:
    base = Path(tmp)
    a, b = base / "a", base / "b"
    (a / "nested").mkdir(parents=True)
    b.mkdir()
    (a / "nested" / "source.rs").write_text("unique_source_marker\n")
    (a / "nested" / "second.rs").write_text("second_marker\n")
    (b / "other.txt").write_text("other_project_marker\n")
    env = {**os.environ, "FORGE_HOME": (str(base / "config") + "/forge"), "FORGE_ICONS": "builtin"}
    config = base / "config" / "forge" / "config.toml"
    config.parent.mkdir(parents=True)
    config.write_text('terminal_restore = "ask"\n')
    sock = f"forge-restore-{os.getpid()}"
    def tm(*args, check=True):
        return sp.run(["tmux", "-L", sock, *args], env=env, text=True, capture_output=True, check=check)
    def start(root):
        tm("-f", "/dev/null", "new-session", "-d", "-s", "ui", "-x", "120", "-y", "30", "-c", str(root), str(binary))
    def screen():
        return tm("capture-pane", "-pt", "ui").stdout
    def wait(predicate, message):
        end = time.monotonic() + 8
        while time.monotonic() < end:
            if predicate():
                return
            time.sleep(.15)
        raise AssertionError(message)
    def send(*keys):
        tm("send-keys", "-t", "ui", *keys)
        time.sleep(.3)
    def quit():
        send("C-q", "Enter")
        wait(lambda: tm("has-session", "-t", "ui", check=False).returncode != 0, "Forge did not exit")
    def state(root):
        files = list((base / "config" / "forge" / "workspaces").glob("*/workspace.json"))
        for p in files:
            value = json.loads(p.read_text())
            if Path(value["root"]) == root.resolve():
                return value
        raise AssertionError(f"missing state for {root}")
    try:
        start(a)
        wait(lambda: "nested" in screen(), "project A listing")
        send("Enter")
        wait(lambda: "source.rs" in screen(), "nested listing")
        send("j")
        for _ in range(4):
            send("C-M-Right")
        quit()
        first = state(a)
        assert first["layout"]["sidebar_width"] > 30, first
        assert str(a / "nested") in first["files"]["expanded"], first
        selected = Path(first["files"]["selected_path"])
        assert selected.parent == a / "nested", first
        start(b)
        wait(lambda: "other.txt" in screen(), "project B listing")
        quit()
        assert state(b)["layout"]["sidebar_width"] == 30
        start(a)
        wait(lambda: "source.rs" in screen() and "second.rs" in screen(), "restored tree expansion")
        quit()
        restored = state(a)
        assert restored["layout"] == first["layout"], restored
        assert restored["files"]["selected_path"] == str(selected), restored
        print("PASS: process restart restores project layout, expansion and selection; independent projects")
        start(a)
        wait(lambda: "source.rs" in screen(), "restored listing")
        send("F8")
        tm("send-keys", "-t", "ui", "-l", r"cd nested; printf '\nRESTORE_READY_%s\n' yes")
        send("Enter")
        wait(lambda: "RESTORE_READY_yes" in screen(), "terminal reported directory")
        # Old marker must be beyond the visible screen; no literal echo of
        # the marker occurs in the command (printf uses two arguments).
        tm("send-keys", "-t", "ui", "-l", "printf 'OLD_HISTORY_%s\\n' alpha; seq 1 45; printf 'TAIL_HISTORY_%s\\n' omega")
        send("Enter")
        wait(lambda: "TAIL_HISTORY_omega" in screen(), "history tail")
        send("F8")
        quit()
        start(b)
        wait(lambda: "other.txt" in screen(), "project B independent listing")
        assert "Restore " not in screen()
        quit()
        start(a)
        wait(lambda: "source.rs" in screen(), "project A listing")
        assert "RESTORE_READY_yes" not in screen()
        send("F8")
        wait(lambda: "Relaunch " in screen() and "process cwd" in screen(), "saved tab menu")
        send("Escape")
        assert "Restore " not in screen()
        send("F8")
        send("Enter")
        wait(lambda: "TAIL_HISTORY_omega" in screen(), "restored visible output")
        # Find the old retained output through the same existing history
        # search UI, not through a separate history viewer.
        matches = [(i,row.index(" / ")) for i,row in enumerate(screen().splitlines()) if " / " in row and row.rstrip().endswith(" ?")]
        assert matches, screen()
        y,x = matches[-1]
        for suffix in ("M","m"):
            tm("send-keys","-t","ui","-l",f"\x1b[<0;{x+2};{y+1}{suffix}")
            time.sleep(.1)
        wait(lambda: "Find:" in screen(), "history search opened")
        tm("send-keys","-t","ui","-l","OLD_HISTORY_alpha")
        wait(lambda: "1/1" in screen() and screen().count("OLD_HISTORY_alpha") >= 2, "old restored history searchable")
        send("Escape")
        print("PASS: previous process output visible after restart; old scrollback searchable")
        tm("send-keys", "-t", "ui", "-l", r"printf 'RESTORED_CWD=%s\n' \"$PWD\"".replace(r'\"', '"'))
        send("Enter")
        wait(lambda: f"RESTORED_CWD={a}/nested" in screen(), "restored shell cwd")
        send("F8")
        quit()
        print("PASS: saved terminal is dormant until chosen, cancel is safe, shell directory restored")
        # Auto is the default; explicit F8 starts the saved shell without a menu.
        config.write_text("")
        start(a)
        wait(lambda: "source.rs" in screen(), "project A listing")
        send("F8")
        assert "Restore " not in screen()
        tm("send-keys", "-t", "ui", "-l", r"printf 'AUTO_CWD=%s\n' \"$PWD\"".replace(r'\"', '"'))
        send("Enter")
        wait(lambda: f"AUTO_CWD={a}/nested" in screen(), "automatic restored directory")
        send("F8")
        quit()
        config.write_text('terminal_restore = "manual"\n')
        start(a)
        wait(lambda: "source.rs" in screen(), "project A listing")
        send("F8")
        tm("send-keys", "-t", "ui", "-l", r"printf 'MANUAL_CWD=%s\n' \"$PWD\"".replace(r'\"', '"'))
        send("Enter")
        wait(lambda: f"MANUAL_CWD={a}\n" in screen() or f"MANUAL_CWD={a} " in screen(), "manual fresh shell directory")
        send("F8")
        quit()
        print("PASS: default Auto restores on F8, Manual opens a fresh shell")
        start(a)
        wait(lambda: "source.rs" in screen(), "project A listing")
        send("F9")
        wait(lambda: "Terminal restore" in screen(), "restore settings visible")
        for _ in range(30):
            if "› Terminal restore" in screen():
                break
            send("Down")
        assert "› Terminal restore" in screen(), screen()
        send("Enter")
        wait(lambda: 'terminal_restore = "auto"' in config.read_text(), "Manual to Auto saved")
        send("Space")
        wait(lambda: 'terminal_restore = "ask"' in config.read_text(), "Auto to Ask saved")
        send("Enter")
        wait(lambda: 'terminal_restore = "manual"' in config.read_text(), "Ask to Manual saved")
        send("Escape")
        quit()
        print("PASS: Settings cycles and persists Auto, Ask and Manual")
        config.write_text('terminal_restore = "auto"\nterminal_history = false\n')
        start(a)
        wait(lambda: "source.rs" in screen(), "history-disabled project listing")
        send("F8")
        time.sleep(.6)
        assert "Restored terminal history" not in screen(), screen()
        assert "TAIL_HISTORY_omega" not in screen(), screen()
        send("F8")
        quit()
        for p in (base / "config" / "forge" / "workspaces").glob("*/terminals.json"):
            data = json.loads(p.read_text())
            if Path(data["root"]) == a.resolve():
                assert all("history" not in t for t in data["tabs"]), data
        print("PASS: history Off skips import and removes saved output on normal save")



    finally:
        tm("kill-server", check=False)
