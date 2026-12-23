#!/usr/bin/env python3
"""Real Forge UI move-to-group -> safe wake -> Agent's real CLI pull.
Uses an inert local Codex-style terminal fixture, never a paid model."""
import json, os, re, subprocess as sp, tempfile, time, unicodedata
from pathlib import Path
helper = Path(__file__).with_name("smoke-blame.py").resolve()
scope = {"__file__": str(helper)}
exec(compile(helper.read_text().split("\nwith tempfile.TemporaryDirectory",1)[0], str(helper),"exec"),scope)
Terminal=scope["Terminal"]; binary=scope["BINARY"]
with tempfile.TemporaryDirectory(prefix="forge-onboard-ui-", ignore_cleanup_errors=True) as tmp:
    root=Path(tmp,"repo");root.mkdir()
    home=Path(tmp,"forge");home.mkdir()
    user=Path(tmp,"user");user.mkdir()
    bindir=Path(tmp,"bin");bindir.mkdir()
    agent=bindir/"codex"
    agent.write_text("""#!/usr/bin/env python3
import sys, os, subprocess as sp, pathlib, termios, signal
if sys.argv[1:2]==["app-server"]:
    import json
    for line in sys.stdin:
        r=json.loads(line)
        if r.get("method")=="initialize": print(json.dumps({"id":r["id"],"result":{}}),flush=True)
        elif r.get("method")=="config/read": print(json.dumps({"id":r["id"],"result":{"config":{"developer_instructions":None}}}),flush=True)
    sys.exit(0)
def ready():
    rows=os.get_terminal_size().lines
    print(f"\\x1b[2J\\x1b[?2004h\\x1b[3;1HFIXTURE_ONBOARD_READY\\x1b[{rows-1};1H› \\x1b[{rows};1H? for shortcuts\\x1b[{rows-1};3H",end="",flush=True)
attrs=termios.tcgetattr(sys.stdin.fileno());attrs[3]&=~termios.ECHO;termios.tcsetattr(sys.stdin.fileno(),termios.TCSANOW,attrs)
signal.signal(signal.SIGWINCH,lambda *_:ready())
ready()
for line in sys.stdin:
    with open(".fixture-rules","a") as f: f.write(line)
    if "Group collaboration rules" in line:
        for cmd in ["status","catchup"]:
            r=sp.run(["forge","group",cmd],text=True,capture_output=True)
            pathlib.Path(".fixture-"+cmd).write_text(r.stdout+r.stderr)
    ready()
""")
    agent.chmod(0o755)
    (home/"config.toml").write_text('terminal_persistence = "agents"\nconfirm_exit = false\n')
    env={**os.environ,"HOME":str(user),"CODEX_HOME":str(user/".codex"),"FORGE_HOME":str(home),"PATH":str(bindir)+os.pathsep+str(binary.parent)+os.pathsep+os.environ["PATH"],"FORGE_ICONS":"builtin","DISPLAY":"","WAYLAND_DISPLAY":""}
    sp.run(["git","init","-qb","main"],cwd=root,check=True)
    term=Terminal(root,env)
    def wait(pred,label,seconds=15):
        deadline=time.monotonic()+seconds
        while time.monotonic()<deadline:
            s=term.capture()
            if pred(s): return s
            time.sleep(.1)
        raise AssertionError(f"Missing {label}:\n{term.capture()}")
    def hit(label, sidebar=False, button=0, last=False):
        screen=wait(lambda s:any(label in (r[:28] if sidebar else r) for r in s.splitlines()),label)
        hits=[(y,row) for y,row in enumerate(screen.splitlines()) if label in (row[:28] if sidebar else row)]
        y,row=hits[-1 if last else 0]
        x=sum(2 if unicodedata.east_asian_width(c) in "WF" else 0 if unicodedata.combining(c) else 1 for c in row[:row.index(label)])+1
        term.send(f"\x1b[<{button};{x+1};{y+1}M".encode())
        term.send(f"\x1b[<{button};{x+1};{y+1}m".encode())
    def sessions():
        r=sp.run([str(binary),"session","list"],cwd=root,env=env,capture_output=True,text=True,timeout=5,check=True)
        return json.loads(r.stdout)
    def snapshot():
        paths=list(home.glob("workspaces/*/terminals.json"))
        return json.loads(paths[0].read_text()) if paths else {}
    try:
        term.send(b"\x1b[1;4C")
        wait(lambda s:"AGENT SESSIONS" in s,"Agent desktop")
        hit("+ Group",True);wait(lambda s:"New group" in s,"create group entry");term.send(b"Team\r")
        hit("Team",True);wait(lambda s:"Group chat" in s,"group chat")
        term.send(b"GUI-ONLY-HISTORY\r")
        wait(lambda s:"GUI-ONLY-HISTORY" in s,"existing Group note")
        hit("+ Agent",True);hit("Agent · Codex")
        wait(lambda s:"FIXTURE_ONBOARD_READY" in s,"standalone Agent terminal")
        items=sessions();assert len(items)==1,items
        runtime=items[0]["id"]
        title=items[0].get("agent_name") or items[0].get("name")
        assert title,items
        time.sleep(2.3);assert not (root/".fixture-rules").exists(),"unbound Agent received input"
        hit(title,True,2);hit("Move to group")
        # The picker shows destination Team in addition to the sidebar title.
        print("GROUP PICKER BEFORE:\n"+term.capture())
        hit("Team",last=True)
        wait(lambda s:any(t.get("runtime_id")==runtime and isinstance(t.get("context_binding"),dict) and "bound" in t["context_binding"] for t in snapshot().get("tabs",[])),"GUI membership persisted")
        wait(lambda s:(root/".fixture-catchup").exists(),"Agent performed CLI pull")
        rules=(root/".fixture-rules").read_text()
        assert "Group collaboration rules" in rules and "GUI-ONLY-HISTORY" not in rules,rules
        assert "GUI-ONLY-HISTORY" in (root/".fixture-catchup").read_text()
        assert "Members" in (root/".fixture-status").read_text()
        time.sleep(2.3);assert (root/".fixture-rules").read_text()==rules,"duplicate reminder"
        hit("Team",True);wait(lambda s:"1 connected" in s,"Group connected UI")
        screen=term.capture();print("JOINED GROUP SCREEN:\n"+screen)
        print("PASS: real UI first binding, actual safe rule injection and explicit CLI pull")
    finally:
        term.close()
        for item in sessions():
            assert item["workspace"]==str(root)
            sp.run([str(binary),"runtime","terminate",item["id"]],cwd=root,env=env,capture_output=True,text=True,timeout=5,check=True)
        sp.run([str(binary),"runtime","stop"],cwd=root,env=env,capture_output=True,text=True,timeout=5,check=True)
