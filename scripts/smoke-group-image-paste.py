#!/usr/bin/env python3
"""Real PTY Group image paste: OSC 5522 replay into the exact Group draft.

Run after cargo build -p forge. Temporary repo, FORGE_HOME, HOME and TMPDIR only;
the image is a harmless synthetic PNG. No Agent model is started.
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
    try:
        term.send(b"\x1b[1;4C")
        wait(lambda s: "AGENT SESSIONS" in s, "Agent desktop")
        for name in ("Team", "Other"):
            hit("+ Group", True); wait(lambda s: "New group" in s, "group creation")
            term.send(name.encode() + b"\r")
        hit("Team", True)
        wait(lambda s: "Team   ·   Group chat" in s, "Team chat")
        hit("Team", True, button=2); hit("New agent in group"); hit("Agent · Codex")
        wait(lambda s: "FIXTURE_GROUP_AGENT_READY" in s, "Agent terminal"); time.sleep(.5)
        hit("Team", True)
        if "Group chat" not in term.capture(): time.sleep(.6); hit("Team", True)
        wait(lambda s: "1 connected" in s, "live member")
        # Outer transport must be enabled by Forge itself.
        assert "\x1b[?5522h" in term.raw, "Forge did not enable outer 5522"

        # 1. Offer text-only: never inserted, never queried.
        term.send(b"before ")
        assert offer("text/plain") is None
        assert "before" in wait(lambda s: "before" in s, "draft")
        # 2. Image offer: query names an image mime; data becomes only a path.
        q = offer("text/plain image/png")
        assert q and q[1] == "image/png", q
        reply(q[0], "image/png", data)
        wait(lambda s: "forge-group-images-" in s and ".png" in s.replace(" ", ""), "path in draft")
        store = next(tmpdir.glob("forge-group-images-*"))
        files = list(store.glob("group-*.png"))
        assert len(files) == 1 and files[0].read_bytes() == data, files
        path = files[0]
        assert stat.S_IMODE(store.stat().st_mode) == 0o700 and stat.S_IMODE(path.stat().st_mode) == 0o600
        assert not path.is_symlink() and path.is_absolute()
        assert sum(len(v) for v in messages().values()) == 0, "paste must not send"
        print("PASS: OSC5522 image became one 0600 file in a 0700 store; draft only; nothing sent")
        # 3. Stale: a click (group switch) cancels the pending request; late data is ignored.
        q = offer("image/png")
        assert q
        hit("Other", True)
        reply(q[0], "image/png", data)
        time.sleep(.5)
        assert len(list(store.glob("group-*.png"))) == 1, "late data after switching Group wrote a file"
        hit("Team", True)
        wait(lambda s: "Team   ·   Group chat" in s and "before" in s, "back to Team draft")
        # 4. Expired request: 8s TTL, no key/mouse in between.
        q = offer("image/png"); assert q
        time.sleep(9.5)
        reply(q[0], "image/png", data)
        time.sleep(.5)
        assert len(list(store.glob("group-*.png"))) == 1, "expired request wrote a file"
        # 5. A non-image body under an image mime is rejected without a file.
        q = offer("image/png"); assert q
        reply(q[0], "image/png", b"not a png at all")
        time.sleep(.5)
        assert len(list(store.glob("group-*.png"))) == 1
        print("PASS: switch-away, expiry and invalid bytes do not paste or save")
        # 6. Text bracketed paste is unchanged.
        term.send(b"\x1b[200~ plain text\x1b[201~")
        wait(lambda s: "plain text" in s, "text paste")
        # 7. Explicit send; the log text carries the absolute path, readable from the Agent PTY.
        term.send(b"\r")
        log = next(v for v in messages().values() if v)
        assert len(log) == 1 and str(path) in log[0]["text"] and "before" in log[0]["text"] and "plain text" in log[0]["text"], log
        term.send(b"\x1b1")
        wait(lambda s: "FIXTURE_GROUP_AGENT_READY" in s and "Group chat" not in s, "Agent PTY")
        term.send(f"stat -c 'MODE=%a SIZE=%s' {path}; head -c 4 {path} | od -An -c | tr -d ' '\r".encode())
        wait(lambda s: f"MODE=600 SIZE={len(data)}" in s and "PNG" in s.split("MODE=600", 1)[1], "agent view of file")
        print("PASS: Agent PTY reads", path.name, "mode 600 size", len(data))
        # 8. The file outlives the message and the Forge session.
        assert path.exists()
        print("ALL PASS", path)
    finally:
        print(term.capture())
        term.close()
