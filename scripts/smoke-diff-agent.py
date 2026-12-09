#!/usr/bin/env python3
"""Real PTY smoke: discoverable Diff → Agent actions and localized reply prompt."""
import os
from pathlib import Path
import subprocess as sp
import tempfile
import time
import re
import tomllib

BIN = Path(__file__).resolve().parents[1] / "target/debug/forge"
with tempfile.TemporaryDirectory(prefix="forge-explain-ui-") as tmp:
    root = Path(tmp, "repo")
    root.mkdir()
    config = Path(tmp, "forge")
    config.mkdir()
    received = Path(tmp, "prompt")
    helper = Path(tmp, "fixture.sh")
    helper.write_text('printf "%s" "$1" > "$FORGE_RECEIVED"\nprintf "\\nEXPLAIN_FIXTURE_READY\\n"\nsleep 8\n')
    (config / "config.toml").write_text(
        'ui_language = "en"\n[terminal]\nagent_response_language = "zh"\n'
        '[terminal.profiles.fixture]\nname = "Fixture Agent"\nagent = true\n'
        'command = "/bin/sh"\nargs = ["' + str(helper) + '"]\nprompt_args = ["{prompt}"]\n'
        '[terminal.profiles.fixture.env]\nFORGE_RECEIVED = "' + str(received) + '"\n'
    )
    env = {**os.environ, "FORGE_HOME": str(config), "FORGE_ICONS": "builtin",
           "DISPLAY": "", "WAYLAND_DISPLAY": "", "TERM": "xterm-256color",
           "LC_ALL": "C.UTF-8", "LANG": "C.UTF-8"}
    def git(*args):
        return sp.check_output(["git", *args], cwd=root, env=env, text=True)
    git("init", "-qb", "main")
    git("config", "user.name", "Forge Smoke")
    git("config", "user.email", "smoke@example.invalid")
    path = root / "example.txt"
    lines = ["original line %02d" % i for i in range(24)]
    path.write_text("\n".join(lines)+"\n")
    git("add", "example.txt")
    git("commit", "-qm", "base")
    lines[2] = "changed first"
    lines[17] = "changed second"
    path.write_text("\n".join(lines)+"\n")
    before = git("diff"), git("diff", "--cached")
    sock = "forge-explain-" + str(os.getpid())
    def tm(*args):
        return sp.check_output(["tmux", "-u", "-L", sock, *args], env=env, text=True, stderr=sp.STDOUT)
    def screen():
        return tm("capture-pane", "-pt", "ui")
    def send(text):
        tm("send-keys", "-t", "ui", "-l", text)
    def mouse(x,y,button,suffix="M"):
        send(f"\x1b[<{button};{x+1};{y+1}{suffix}")
    def click(x,y):
        mouse(x,y,0)
        time.sleep(.07)
        mouse(x,y,0,"m")
    def wait(pred, what):
        end = time.monotonic()+8
        while time.monotonic()<end:
            s = screen()
            if pred(s):
                return s
            time.sleep(.07)
        raise AssertionError(f"Missing {what}:\n{screen()}")
    def locate(s, text, rows=None):
        for y, row in enumerate(s.splitlines()):
            if (rows is None or y in rows) and text in row:
                return row.index(text), y
        raise AssertionError(f"Missing {text!r}:\n{s}")
    try:
        tm("-f","/dev/null","new-session","-d","-s","ui","-x","140","-y","46","-c",str(root),str(BIN))
        time.sleep(.5)
        send("\x1bOQ")
        s=wait(lambda s:"CHANGES" in s and "example.txt" in s,"Git changes")
        x,y=locate(s,"example.txt")
        click(x,y)
        s=wait(lambda s:"Explain" in s and "changed second" in s,"visible Explain and both hunks")
        heading=next(y for y,row in enumerate(s.splitlines()) if "Explain" in row)
        assert any("hunk" in row.lower() for row in s.splitlines()[:heading+2]), s
        print("PASS: fixed Explain action visible without hover",flush=True)
        x,y=locate(s,"changed second")
        mouse(x,y,35)
        s=wait(lambda s:sum("Explain" in row for row in s.splitlines())>=2,"hover Explain")
        hover_y=next(y for y,row in enumerate(s.splitlines()) if "Explain" in row and y!=heading)
        assert "@@" in s.splitlines()[hover_y],s
        x,y=locate(s,"Explain",{hover_y})
        mouse(x,y,35)
        click(x,y)
        s=wait(lambda s:"Fixture Agent" in s and "Set & explain" in s,"first-use agent picker")
        x,y=locate(s,"Fixture Agent")
        click(x,y)
        wait(lambda s:"AGENT SESSIONS" in s and "EXPLAIN_FIXTURE_READY" in s,"agent launched from picker")
        prompt=received.read_text()
        assert "Hunk 2 of 2" in prompt,prompt
        assert "Respond in Simplified Chinese." in prompt,prompt
        assert "changed second" not in prompt,prompt
        assert tomllib.loads((config/"config.toml").read_text())["terminal"]["default_agent_profile"]=="fixture"
        assert (git("diff"),git("diff","--cached"))==before
        print("PASS: hovered Hunk 2 selected, default saved, reply Chinese, repo unchanged",flush=True)
        # Switch back to Files, update both language preferences via the actual
        # Settings UI, then verify the visible top action sends a new prompt.
        send("\x1b[1;4D")
        wait(lambda s:"AGENT SESSIONS" not in s and "Explain" in s,"return to diff")
        tm("send-keys","-t","ui","F9")
        wait(lambda s:"Settings" in s and "Tree Sticky Scroll" in s,"settings")
        def key(name):
            tm("send-keys","-t","ui",name)
            time.sleep(.10)
        def select(label):
            key("Home")
            for _ in range(35):
                if "› "+label in screen(): return
                key("Down")
            raise AssertionError(f"Missing settings row {label!r}:\n{screen()}")
        select("Agent UI language")
        key("Enter")
        wait(lambda s:"Agent 界面语言" in s,"localized settings")
        select("Agent 回答语言")
        key("Enter")
        key("Enter")
        persisted=tomllib.loads((config/"config.toml").read_text())
        assert persisted["ui_language"]=="zh",persisted
        assert persisted["terminal"]["agent_response_language"]=="fr",persisted
        assert persisted["terminal"]["default_agent_profile"]=="fixture"
        key("Escape")
        mouse(1,0,35)
        s=wait(lambda s:"解释改动" in s and "CHANGES" in s,"Chinese heading")
        received.unlink()
        x,y=locate(s,"解释改动")
        click(x,y)
        wait(lambda s:"AGENT SESSIONS" in s and received.exists(),"top action")
        assert "Hunk 2 of 2" in received.read_text()
        assert "Respond in French." in received.read_text()
        assert (git("diff"),git("diff","--cached"))==before
        print("PASS: independent language settings persisted; localized top action launches with French reply",flush=True)
    finally:
        try:tm("kill-server")
        except sp.CalledProcessError:pass
