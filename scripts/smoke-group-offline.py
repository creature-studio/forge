
#!/usr/bin/env python3
"""Real Forge PTY: Group offline members and explicit replacement."""
import json, os, re, subprocess as sp, tempfile, time, unicodedata
from pathlib import Path
helper=Path(__file__).with_name("smoke-blame.py").resolve()
scope={"__file__":str(helper)}
exec(compile(helper.read_text().split("\nwith tempfile.TemporaryDirectory",1)[0],str(helper),"exec"),scope)
Terminal=scope["Terminal"]; binary=scope["BINARY"]
with tempfile.TemporaryDirectory(prefix="forge-offline-test-",ignore_cleanup_errors=True) as tmp:
    root=Path(tmp,"repo");root.mkdir()
    home=Path(tmp,"forge");home.mkdir()
    user=Path(tmp,"user");user.mkdir()
    bindir=Path(tmp,"bin");bindir.mkdir()
    agent=bindir/"codex"
    agent.write_text("""#!/usr/bin/env python3
import os,sys,json
if sys.argv[1:2]==["app-server"]:
    for line in sys.stdin:
        r=json.loads(line)
        if r.get("method")=="initialize": print(json.dumps({"id":r["id"],"result":{}}),flush=True)
        elif r.get("method")=="config/read": print(json.dumps({"id":r["id"],"result":{"config":{"developer_instructions":None}}}),flush=True)
    sys.exit(0)
print("FIXTURE_OFFLINE_READY",flush=True)
os.execv("/bin/bash",["/bin/bash","--noprofile","--norc","-i"])
""");agent.chmod(0o755)
    (home/"config.toml").write_text('terminal_persistence = "agents"\nconfirm_exit = false\n')
    env={**os.environ,"HOME":str(user),"CODEX_HOME":str(user/".codex"),"FORGE_HOME":str(home),"PATH":str(bindir)+os.pathsep+str(binary.parent)+os.pathsep+os.environ["PATH"],"FORGE_ICONS":"builtin","DISPLAY":"","WAYLAND_DISPLAY":""}
    sp.run(["git","init","-qb","main"],cwd=root,check=True)
    term=None
    def cli(*args): return sp.run([str(binary),*args],cwd=root,env=env,capture_output=True,text=True,timeout=10,check=True)
    def sessions(): return json.loads(cli("session","list").stdout)
    def snapshot_path():
        paths=list(home.glob("workspaces/*/terminals.json"))
        assert len(paths)==1,paths
        return paths[0]
    def raw(): return json.loads(snapshot_path().read_text())
    def tabs():
        data=raw()
        return data.get("tabs",data.get("group",{}).get("tabs",[]))
    def messages():
        paths=list(root.glob(".forge/contexts/*/log.jsonl"))
        assert len(paths)==1,paths
        return paths[0].read_bytes()
    def wait(pred,label,seconds=15):
        end=time.monotonic()+seconds
        while time.monotonic()<end:
            screen=term.capture()
            if pred(screen): return screen
            time.sleep(.1)
        raise AssertionError(f"Missing {label}:\n{term.capture()}")
    def hit(label,sidebar=False,button=0):
        screen=wait(lambda s:any(label in (r[:28] if sidebar else r) for r in s.splitlines()),label)
        y,row=next((y,row) for y,row in enumerate(screen.splitlines()) if label in (row[:28] if sidebar else row))
        x=sum(2 if unicodedata.east_asian_width(c) in "WF" else 0 if unicodedata.combining(c) else 1 for c in row[:row.index(label)])+1
        term.send(f"\x1b[<{button};{x+1};{y+1}M".encode());term.send(f"\x1b[<{button};{x+1};{y+1}m".encode())
        return x,y
    def start():
        global term
        term=Terminal(root,env)
        # Desktop may be restored already; switch only if needed.
        if "AGENT SESSIONS" not in term.capture():
            term.send(b"\x1b[1;4C")
        wait(lambda s:"AGENT SESSIONS" in s,"Agent desktop")
    try:
        start()
        hit("+ Group",True);wait(lambda s:"New group" in s,"create group")
        term.send(b"Team\r")
        for count in (1,2):
            hit("Team",True,2);hit("New agent in group");hit("Agent · Codex")
            wait(lambda s:"FIXTURE_OFFLINE_READY" in s,"new Agent")
            hit("Team",True);wait(lambda s:f"{count} connected" in s,"live count")
        members=sessions();assert len(members)==2,members
        ids={s["agent_name"]:s["id"] for s in members}
        old={t["agent_name"]:t for t in tabs() if t.get("agent_name") in ids}
        assert len(old)==2,old
        term.send(b"@")
        wait(lambda s:"Mention an Agent" in s,"mentions")
        term.send(b"\r")
        term.send(b" pending-before-restart\r")
        wait(lambda s:"pending-before-restart" in s,"old directed task")
        records=messages();assert b'"wake":true' in records and any(i.encode() in records for i in ids.values()),records
        term.close();term=None
        for session in sessions(): cli("runtime","terminate",session["id"])
        cli("runtime","stop")
        assert not sessions()
        # Add a deliberately unbound stale fixture and a profile failure
        # within isolated state, retaining the actual two old Group members.
        data=raw()
        container=data if "tabs" in data else data["group"]
        unbound={**next(iter(old.values())),"runtime_id":"fixture-stale-unbound","context_binding":"unbound","sidebar_group":None,"agent_name":"Vanished","sidebar_rank":90}
        container["tabs"].append(unbound)
        one,two=ids
        for tab in container["tabs"]:
            if tab.get("agent_name")==two:
                tab["process_cwd"]=str(root/"missing-directory")
        snapshot_path().write_text(json.dumps(data))
        start()
        screen=wait(lambda s:s.count("Offline")>=2,"both old slots offline")
        print("OFFLINE SCREEN:\n"+screen,flush=True)
        assert all(n in screen for n in ids) and "Vanished" not in screen
        hit("Team",True);wait(lambda s:"2 offline" in s,"offline count")
        term.send(b"@")
        wait(lambda s:"No matching Agent" in s,"offline cannot be mentioned")
        term.send(b"\x1b");term.send(b"\x15")
        hit(two,True)
        failure_screen=term.capture()
        print("FAILED START SCREEN:\n"+failure_screen,flush=True)
        assert "Offline · Start new" in failure_screen,failure_screen
        assert not sessions() and any(t.get("runtime_id")==ids[two] for t in tabs())
        term.close();term=None
        data=raw()
        container=data if "tabs" in data else data["group"]
        for tab in container["tabs"]:
            if tab.get("agent_name")==two:
                tab.pop("process_cwd",None)
                if old[two].get("process_cwd"):
                    tab["process_cwd"]=old[two]["process_cwd"]
        snapshot_path().write_text(json.dumps(data))
        start()
        wait(lambda s:s.count("Offline")>=2,"offline slot survives failed start")
        hit(one,True)
        wait(lambda s:"FIXTURE_OFFLINE_READY" in s,"first explicit restart")
        got=sessions();assert len(got)==1,got
        assert got[0]["agent_name"]==one and got[0]["id"]!=ids[one],got
        new=tabs();assert len([t for t in new if t.get("agent_name")==one])==1,new
        first=next(t for t in new if t.get("agent_name")==one)
        for field in ("sidebar_rank","sidebar_group","context_binding","profile_id"):
            assert first[field]==old[one][field],(field,first,old[one])
        hit(one,True);assert len(sessions())==1,"duplicate click created another process"
        hit("Team",True);wait(lambda s:"1 connected" in s and "1 offline" in s,"mixed membership")
        term.send(b"@")
        screen=wait(lambda s:"Mention an Agent" in s,"one live @ candidate")
        assert "@"+one in screen and "@"+two not in screen,screen
        term.send(b"\x1b");term.send(b"\x15")
        hit(two,True)
        wait(lambda s:"FIXTURE_OFFLINE_READY" in s,"second replacement")
        got=sessions();assert len(got)==2 and {s["agent_name"] for s in got}==set(ids),got
        assert all(s["id"]!=ids[s["agent_name"]] for s in got)
        for t in tabs():
            if t.get("agent_name") in ids:
                for field in ("sidebar_rank","sidebar_group","context_binding","profile_id"):
                    assert t[field]==old[t["agent_name"]][field],(field,t)
        assert messages()==records,"replacement wrote/replayed old Group message"
        time.sleep(2.4)
        for s in got:
            assert "pending-before-restart" not in cli("session","capture",s["id"]).stdout
        hit("Team",True);wait(lambda s:"2 connected" in s and "Offline · Start" not in s,"both online")
        print("PASS: actual runtime stop; two same-profile offline members restored by click with exact names/ranks/new IDs; mentions live-only; no old message replay; unbound stale hidden",flush=True)
    finally:
        if term: term.close()
        for session in sessions(): cli("runtime","terminate",session["id"])
        cli("runtime","stop")
