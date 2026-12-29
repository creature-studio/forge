#!/usr/bin/env python3
"""Real PTY Group image labels: paste shows [Image #n], text/log keep the real path.

Run after cargo build -p forge. Temporary repo, FORGE_HOME, HOME and TMPDIR only;
images are harmless synthetic PNGs. No Agent model is started.
"""
import base64, json, os, re, stat, struct, tempfile, time, zlib
from pathlib import Path
helper = Path(__file__).with_name("smoke-blame.py").resolve()
scope = {"__file__": str(helper)}
exec(compile(helper.read_text().split("\nwith tempfile.TemporaryDirectory", 1)[0], str(helper), "exec"), scope)
Terminal, binary = scope["Terminal"], scope["BINARY"]
import fcntl, signal, termios, unicodedata

def png():
    def chunk(t, b): return struct.pack(">I", len(b)) + t + b + struct.pack(">I", zlib.crc32(t + b))
    raw = b"\0" + bytes([30, 160, 90, 255]) * 8
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", 8, 1, 8, 6, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b""))

class Raw(Terminal):
    raw = ""
    def feed(self, text):
        self.raw += text
        super().feed(text)

b64 = lambda b: base64.b64encode(b).decode()
OSC = lambda meta, data="": f"\x1b]5522;{meta};{data}\x1b\\".encode()

with tempfile.TemporaryDirectory(prefix="forge-group-image-", ignore_cleanup_errors=True) as tmp:
    root = Path(tmp, "repo"); root.mkdir()
    home = Path(tmp, "forge"); home.mkdir()
    tmpdir = Path(tmp, "tmp"); tmpdir.mkdir()
    user = Path(tmp, "user"); user.mkdir()
    bindir = Path(tmp, "bin"); bindir.mkdir()
    agent = bindir / "codex"
    agent.write_text('#!/usr/bin/env python3\nimport os,sys,json\nif sys.argv[1:2]==["app-server"]:\n    for l in sys.stdin:\n        r=json.loads(l)\n        if r.get("method")=="initialize": print(json.dumps({"id":r["id"],"result":{}}),flush=True)\n        elif r.get("method")=="config/read": print(json.dumps({"id":r["id"],"result":{"config":{"developer_instructions":None}}}),flush=True)\n    sys.exit(0)\nprint("FIXTURE_GROUP_AGENT_READY",flush=True)\nos.execv("/bin/bash",["/bin/bash","--noprofile","--norc","-i"])\n')
    agent.chmod(0o755)
    (home / "config.toml").write_text('terminal_persistence = "agents"\nconfirm_exit = false\n')
    os.system(f"git init -qb main {root} >/dev/null")
    (root / "file.txt").write_text("fixture\n")
    env = {**os.environ, "HOME": str(user), "CODEX_HOME": str(user / ".codex"), "FORGE_HOME": str(home),
           "TMPDIR": str(tmpdir), "PATH": f"{bindir}{os.pathsep}{binary.parent}{os.pathsep}{os.environ['PATH']}",
           "FORGE_ICONS": "builtin", "DISPLAY": "", "WAYLAND_DISPLAY": ""}
    term = Raw(root, env)
    def resize(w, h):
        term.width, term.height = w, h
        term.rows = [[" "] * w for _ in range(h)]; term.x = term.y = 0
        fcntl.ioctl(term.master, termios.TIOCSWINSZ, struct.pack("HHHH", h, w, 0, 0))
        os.kill(term.pid, signal.SIGWINCH); time.sleep(.3)
    resize(120, 38)
    def wait(pred, label, timeout=12):
        end = time.monotonic() + timeout
        while time.monotonic() < end:
            s = term.capture()
            if pred(s): return s
            time.sleep(.1)
        raise AssertionError(f"Missing {label}:\n{term.capture()}")
    def hit(label, sidebar=False, button=0):
        s = wait(lambda s: any(label in (r[:28] if sidebar else r) for r in s.splitlines()), label)
        for y, row in enumerate(s.splitlines()):
            if label in (row[:28] if sidebar else row):
                x = sum(2 if unicodedata.east_asian_width(c) in "WF" else 0 if unicodedata.combining(c) else 1 for c in row[:row.index(label)]) + 1
                term.send(f"\x1b[<{button};{x+1};{y+1}M".encode()); term.send(f"\x1b[<{button};{x+1};{y+1}m".encode())
                return
        raise AssertionError(label)
    def messages(group=None):
        out = {}
        for p in root.glob(".forge/contexts/*/log.jsonl"):
            out[p.parent.name] = [json.loads(x) for x in p.read_text().splitlines() if x]
        return out
    def offer(types, slow=False):
        """Outer terminal's unsolicited offer; returns the id of Forge's query."""
        mark = len(term.raw)
        term.send(OSC("type=read:status=OK:pw=" + b64(b"pw")))
        term.send(OSC("type=read:status=DATA:mime=Lg==", b64(types.encode())))
        term.send(OSC("type=read:status=DONE"))
        m = re.search(r"\x1b\]5522;type=read:id=(forge-[0-9]+-[0-9]+):pw=cHc=:name=[^;]*;([^\x1b]*)\x1b\\", term.raw[mark:])
        return m and (m.group(1), base64.b64decode(m.group(2)).decode())
    def reply(rid, mime, data):
        term.send(OSC(f"type=read:status=OK:id={rid}"))
        for i in range(0, len(data), 3072):
            term.send(OSC(f"type=read:status=DATA:id={rid}:mime={b64(mime.encode())}", b64(data[i:i+3072])))
        term.send(OSC(f"type=read:status=DONE:id={rid}"))
    data = png()
    def paste(label_count):
        q = offer("image/png"); assert q and q[1] == "image/png", q
        reply(q[0], "image/png", data)
        return wait(lambda s: s.count("[Image #") == label_count, f"{label_count} labels")
    try:
        term.send(b"\x1b[1;4C")
        wait(lambda s: "AGENT SESSIONS" in s, "Agent desktop")
        hit("+ Group", True); wait(lambda s: "New group" in s, "group creation")
        term.send(b"Team\r")
        hit("Team", True)
        wait(lambda s: "Team   ·   Group chat" in s, "Team chat")
        hit("Team", True, button=2); hit("New agent in group"); hit("Agent · Codex")
        wait(lambda s: "FIXTURE_GROUP_AGENT_READY" in s, "Agent terminal"); time.sleep(.5)
        hit("Team", True)
        if "Group chat" not in term.capture(): time.sleep(.6); hit("Team", True)
        wait(lambda s: "1 connected" in s, "live member")

        # a. text, image, text, image: labels in order, never the real path.
        term.send(b"before "); wait(lambda s: "before" in s, "draft")
        s = paste(1)
        term.send(b" after "); wait(lambda s: "after" in s, "after text")
        s = paste(2)
        assert "forge-group-images" not in s, s
        assert s.index("[Image #1]") < s.index("after") < s.index("[Image #2]"), s
        print("PASS a: screen shows before [Image #1] after [Image #2], no real path")

        # b. One Backspace removes the whole last image.
        term.send(b"\x7f"); wait(lambda s: s.count("[Image #") == 1, "one label after Backspace")
        s = paste(2)
        # c. Home, step over 'before ', one Delete removes the whole first image.
        term.send(b"\x1b[H"); time.sleep(.2)
        for _ in range(7): term.send(b"\x1b[C"); time.sleep(.03)
        term.send(b"\x1b[3~")
        s = wait(lambda s: s.count("[Image #") == 1 and "after" in s and "before" in s, "one label after Delete")
        print("PASS b/c: Backspace/Delete each removed one whole image (one key)")

        # d. Click the label, then remove it as a block; text stays.
        hit("[Image #1]")
        term.send(b"\x1b[3~"); time.sleep(.3)
        if "[Image #" in term.capture(): term.send(b"\x7f")
        wait(lambda s: "[Image #" not in s and "before" in s and "after" in s, "label removed after click")
        print("PASS d: mouse click + key removed the label as one block, ordinary text kept")

        # e. Narrow window: no crash, real path shown when a label cannot fit, label back when wide.
        term.send(b"\x1b[F"); s = paste(1)
        resize(48, 38); time.sleep(.5)
        print(term.capture())
        resize(120, 38); wait(lambda s: s.count("[Image #") == 1, "label after widening")
        term.send(b" "); s = paste(2)

        # f. Send: history shows labels; the log and the Agent get the real paths.
        term.send(b"\r")
        s = wait(lambda s: s.count("[Image #1]") >= 1 and s.count("[Image #2]") >= 1 and "Send" in s, "history labels")
        assert "forge-group-images" not in s, s
        log = next(v for v in messages().values() if v)
        assert len(log) == 1, log
        text = log[0]["text"]
        paths = re.findall(r"/\S+/forge-group-images-\d+/group-[A-Za-z0-9_-]+\.png", text)
        assert len(paths) == 2 and "[Image" not in text, text
        assert text.startswith("before after") or "before" in text and "after" in text, text
        for p in paths: assert Path(p).read_bytes() == data
        print("PASS f: history shows [Image #1]/[Image #2]; log text keeps", [Path(p).name for p in paths])
        term.send(b"\x1b1")
        wait(lambda s: "FIXTURE_GROUP_AGENT_READY" in s and "Group chat" not in s, "Agent PTY")
        term.send(f"stat -c 'MODE=%a SIZE=%s' {paths[0]} {paths[1]}\r".encode())
        wait(lambda s: s.count(f"MODE=600 SIZE={len(data)}") >= 2, "agent reads both real paths")
        print("ALL PASS")
    finally:
        print(term.capture())
        term.close()
