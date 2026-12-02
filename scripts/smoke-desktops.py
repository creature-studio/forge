#!/usr/bin/env python3
"""Real PTY: desktop switching retains file navigation, shell and project identity."""
from pathlib import Path
import os
import shlex
import tempfile
import time

helper = Path(__file__).with_name("smoke-blame.py").resolve()
scope = {"__file__": str(helper)}
exec(compile(helper.read_text().split("\nwith tempfile.TemporaryDirectory", 1)[0], str(helper), "exec"), scope)
Terminal = scope["Terminal"]

with tempfile.TemporaryDirectory(prefix="forge-desktops-") as tmp:
    root = Path(tmp, "repo")
    root.mkdir()
    external = Path(tmp, "outside")
    external.mkdir()
    (root / "alpha.txt").write_text("".join(f"ALPHA_LINE_{i:03d}\n" for i in range(1, 150)))
    (root / "beta.txt").write_text("BETA_BODY\n")
    terminal = Terminal(root, {**os.environ, "FORGE_HOME": str(Path(tmp, "config", "forge")), "FORGE_ICONS": "builtin", "DISPLAY": "", "WAYLAND_DISPLAY": ""})

    def wait(predicate, label):
        deadline = time.monotonic() + 8
        while time.monotonic() < deadline:
            screen = terminal.capture()
            if predicate(screen):
                return screen
            time.sleep(.1)
        raise AssertionError(f"Missing {label}:\n{terminal.capture()}")

    def click(x, y):
        terminal.send(f"\x1b[<0;{x+1};{y+1}M".encode())
        terminal.send(f"\x1b[<0;{x+1};{y+1}m".encode())

    def has(fragment):
        return wait(lambda s: fragment in s, fragment)

    def header(label):
        row = has(" Files ").splitlines()[0]
        click(row.rindex(label) + 1, 0)

    def shell(command):
        terminal.send(command.encode() + b"\r")

    def marker(name, value):
        p = Path(tmp, name)
        wait(lambda _: p.exists() and p.read_text() == value, name + " = " + value)

    def target(name):
        screen = wait(lambda s: any(name in r[:35] for r in s.splitlines()), name)
        return next((r.index(name) + 1, y) for y, r in enumerate(screen.splitlines()) if name in r[:35])

    def pin():
        rows = has("[Pin]").splitlines()
        y = next(i for i, row in enumerate(rows) if "[Pin]" in row)
        click(rows[y].index("[Pin]") + 2, y)

    try:
        click(*target("alpha.txt"))
        has("ALPHA_LINE_001")
        pin()
        wait(lambda s: "alpha.txt ×" in s.splitlines()[1], "pinned source")
        for _ in range(4):
            terminal.send(b"\x1b[<65;75;13M")
        import re
        def first_line(s):
            m = re.search(r"ALPHA_LINE_(\d+)", s)
            return int(m.group(1)) if m else 0
        scrolled = first_line(wait(lambda s: first_line(s) > 5, "scrolled source"))
        # Alt+Shift+Right in xterm: switch without clicking a layout preset.
        terminal.send(b"\x1b[1;4C")
        has("No sessions in this project")
        assert "EXPLORER" not in terminal.capture()
        terminal.send(b"\x1b[19~")
        time.sleep(.6)
        shell("export DESKTOP_TOKEN=alive; cd " + shlex.quote(str(external)))
        shell("printf '%s' \"$DESKTOP_TOKEN\" > " + shlex.quote(str(Path(tmp,"alive"))))
        marker("alive", "alive")
        shell("(sleep 2; printf '%s' complete > " + shlex.quote(str(Path(tmp,"background"))) + ") &")
        # Alt+Shift+Left returns to Files and restores the same visible row.
        terminal.send(b"\x1b[1;4D")
        wait(lambda s: "EXPLORER" in s and first_line(s) == scrolled and "alpha.txt ×" in s.splitlines()[1], "restored files desktop")
        marker("background", "complete")
        header(" Agent ")
        shell("printf '%s' \"$DESKTOP_TOKEN\" > " + shlex.quote(str(Path(tmp,"retained"))))
        shell("printf '%s' \"$PWD\" > " + shlex.quote(str(Path(tmp,"cwd"))))
        marker("retained", "alive")
        marker("cwd", str(external))
        assert "EXPLORER" not in terminal.capture()
        header(" Files ")
        wait(lambda s: "EXPLORER" in s and first_line(s) == scrolled and "Terminal:" not in s.splitlines()[0] and ">_" not in s.splitlines()[1] and "AGENT SESSIONS" not in s, "files after mouse switch")
        assert "beta.txt" in terminal.capture()
        # F8 returns to the same Agent session, then back to the file desktop.
        terminal.send(b"\x1b[19~")
        has("AGENT SESSIONS")
        shell("printf '%s' \"$DESKTOP_TOKEN\" > " + shlex.quote(str(Path(tmp,"f8-retained"))))
        marker("f8-retained", "alive")
        terminal.send(b"\x1b[19~")
        wait(lambda s: "EXPLORER" in s and first_line(s) == scrolled and "Terminal:" not in s.splitlines()[0] and ">_" not in s.splitlines()[1], "F8 files without terminal")
        # Hidden session shortcuts cannot close the background shell.
        terminal.send(b"\x1b[119;6u")
        header(" Agent ")
        shell("printf '%s' \"$DESKTOP_TOKEN\" > " + shlex.quote(str(Path(tmp,"not-closed"))))
        marker("not-closed", "alive")
        print(f"PASS: keyboard + mouse desktop switching; pinned file row {scrolled} retained; shell token and external cwd retained; background work completed")
    finally:
        terminal.close()
