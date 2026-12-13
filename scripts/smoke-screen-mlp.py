"""Verify independent native and neural indicators in a disposable terminal."""
import os
from pathlib import Path
import subprocess
import tempfile
import time

helper = Path(__file__).with_name("smoke-blame.py")
scope = {"__file__": str(helper)}
exec(compile(helper.read_text().split("\nwith tempfile.TemporaryDirectory", 1)[0],
             str(helper), "exec"), scope)
binary = helper.resolve().parents[1] / "target/debug/forge"

with tempfile.TemporaryDirectory(prefix="forge-neural-") as tmp:
    home = Path(tmp)
    root = home / "repo"
    root.mkdir()
    question = (helper.parent / "fixtures/long-question.txt").read_text()
    (root / "question.txt").write_text(
        "".join("┃  " + s + "\n" for s in question.splitlines()) + "┃\n┃\n")
    (root / "reply.txt").write_text((helper.parent / "fixtures/open-composer-after-reply.txt").read_text())
    welcome = (helper.parent / "fixtures/antigravity-welcome.txt").read_text()
    (root / "welcome.txt").write_text("\n".join(line[:72] for line in welcome.splitlines()) + "\n")
    rewind = (helper.parent / "fixtures/antigravity-after-reply.txt").read_text()
    (root / "rewind.txt").write_text("\n".join(line[:72] for line in rewind.splitlines()) + "\n")
    (home / "config.toml").write_text(
        '[terminal.profiles.probe]\ntitle = "Probe"\ncommand = "/bin/bash"\n'
        'args = ["--noprofile", "--norc", "-i"]\nagent = true\n'
    )
    mode = os.environ.get("FORGE_AGENT_SHADOW", "neural")
    assert mode in ("neural", "temporal", "sequence")
    env = dict(os.environ, FORGE_HOME=tmp, FORGE_PERSISTENT_TERMINALS="0",
               FORGE_AGENT_SHADOW=mode, FORGE_ICONS="builtin", DISPLAY="", WAYLAND_DISPLAY="")
    term = scope["Terminal"](root, env)

    def locate(label):
        end = time.monotonic() + 8
        while time.monotonic() < end:
            rows = term.capture().splitlines()
            for y, line in enumerate(rows):
                if label in line:
                    return line.index(label), y
            time.sleep(.1)
        raise AssertionError((label, "\n".join(r[:48] for r in rows)))

    def click(label):
        x, y = locate(label)
        term.send(f"\x1b[<0;{x+2};{y+1}M\x1b[<0;{x+2};{y+1}m".encode())

    try:
        term.send(b"\x1b[1;4C")
        click("+ Agent")
        click("Agent · Probe")
        locate("Probe")
        time.sleep(.6)
        term.send("printf '\\033]7501;state=blocked\\007\\033[2J\\033[999;1HWorking... 12s\\nEsc: stop'; "
                  "printf '\\n┃  hello'; sleep 2; printf '\\nTask completed\\nEnter a command'; "
                  "sleep 2; printf '\\033[?25l\\033[2J\\033[999;1H'; cat question.txt; sleep 2; "
                  "printf '\\033[?25h\\033[2J\\033[999;1H'; cat reply.txt; "
                  "printf '\\033[6A\\033[4G'; sleep 3; "
                  "printf '\\033[2J\\033[H'; cat welcome.txt; "
                  "printf '\\033[9;3H'; sleep 2; printf '检查状态'; sleep 3; "
                  "printf '\\033[2J\\033[H'; cat rewind.txt; "
                  "printf '\\033[13;3H'; sleep 6\r".encode())
        locate("ML Run · Draft")
        locate("Waiting")
        assert "ML Run · Draft" in term.capture()
        print("PASS: native Waiting and ML Run · Draft visible together")
        if mode == "temporal":
            locate("ML Quiet")
            assert "Waiting" in term.capture() and "Esc: stop" in term.capture()
            print("PASS: stale running control remains while temporal hint changes to Quiet")
        locate("ML Wait")
        assert "Waiting" in term.capture() and "enter submit" in term.capture()
        print("PASS: long question menu shows ML Wait alongside Waiting")
        locate("ML Quiet · Empty")
        assert "47.3 tok/s" in term.capture()
        print("PASS: completed reply and empty composer show ML Quiet · Empty")
        locate("Antigravity CLI 1.5.30")
        locate("ML Quiet · Empty")
        locate("ML Quiet · Draft")
        assert "检查状态" in term.capture()
        print("PASS: welcome screen in the upper viewport shows ML Quiet with empty composer and draft")
        locate("rewind")
        locate("ML Quiet · Empty")
        print("PASS: completed reply and rewind shortcut show ML Quiet · Empty")
    finally:
        term.close()
        if (home / "runtime/host.sock").exists():
            subprocess.run([binary, "runtime", "stop"], env=env, timeout=10)
