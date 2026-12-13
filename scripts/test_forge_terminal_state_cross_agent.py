#!/usr/bin/env python3
"""Read-only classifier comparison on isolated real Codex/OpenCode terminal UIs.
Only scratch processes get input, and only draft bytes (never Enter).
"""
import argparse
from collections import Counter
import json
import os
from pathlib import Path
import re
import socket
import struct
import subprocess as sp
import tempfile
import time

import forge_terminal_state_candidate as v
import forge_terminal_state as base

ROOT=Path.cwd()
FORGE=(ROOT/"target/debug/forge").resolve()
CODEX=(Path.home()/".local/bin/codex").resolve()
OPENCODE=(Path.home()/".local/bin/opencode").resolve()
READY_CODEX=re.compile(r"ask codex to do anything", re.I)
READY_OPEN=re.compile(r"ask anything|ask a question|what would you like to do|type a message|start typing", re.I)
TRUST_CODEX=re.compile(r"trust this folder|trust and continue|folder access", re.I)
MARKER="FORGE_CLASSIFIER_UNSENT_CROSS"
def load_models():
    return {key:v.Model.load(ROOT/f"target/forge-terminal-model-candidate-{key}.json") for key in ("v2","v3")}

class Fixture:
    def __init__(self,tmp,initial_rows,initial_cols):
        self.rows,self.cols=initial_rows,initial_cols
        self.base=Path(tmp).resolve()
        assert self.base.parent==Path("/tmp") and self.base.name.startswith("forge-classifier-cross-")
        self.cwd=self.base/"work"; self.cwd.mkdir()
        self.home=self.base/"forge";self.home.mkdir()
        self.env={**os.environ,"FORGE_HOME":str(self.home),"TERM":"xterm-256color",
                  "DISPLAY":"","WAYLAND_DISPLAY":""}
        self.env.pop("FORGE_SESSION_ID",None)
        self.env.pop("FORGE_ROLE",None)
        sp.run(["git","init","-q"],cwd=self.cwd,check=True)
        self.sessions={}
        self.cli("runtime","start",check=True)
        (self.sock,)=list((self.home/"runtime").glob("*.sock"))
        assert self.sock.is_relative_to(self.base)
    def cli(self,*args,check=False):
        return sp.run([str(FORGE),*args],cwd=self.cwd,env=self.env,stdout=sp.PIPE,stderr=sp.PIPE,
                      timeout=9,check=check)
    def rpc(self,msg,body=b""):
        assert self.sock.is_relative_to(self.base)
        header=json.dumps({"version":2,"body_len":len(body),"message":msg}).encode()
        with socket.socket(socket.AF_UNIX) as s:
            s.settimeout(4)
            s.connect(str(self.sock))
            s.sendall(struct.pack(">I",len(header))+header+body)
            f=s.makefile("rb")
            n=struct.unpack(">I",f.read(4))[0]
            assert n<131072
            answer=json.loads(f.read(n))["message"]
            if isinstance(answer,dict) and "Error" in answer:
                raise RuntimeError("runtime rejected scratch request")
            return answer
    def open(self,profile,label,program,args,env):
        ret=self.rpc({"Create":{"program":str(program),"args":args,"env":env,
             "workspace":str(self.cwd),"profile_id":profile,"name":label,"is_agent":True,
             "coordination":None,"cwd":str(self.cwd),"rows":self.rows,"cols":self.cols}})
        info=ret["Created"]
        self.sessions[info["id"]]=profile
        return info["id"]
    def snap(self,id):
        assert id in self.sessions
        r=self.cli("session","capture",id,"--terminal-meta",check=True)
        return json.loads(r.stdout)
    def wait(self,id,condition,timeout=22):
        deadline=time.monotonic()+timeout
        last={"lines":[]}
        while time.monotonic()<deadline:
            last=self.snap(id)
            if condition(last):return last,True
            if last.get("eof"):break
            time.sleep(.16)
        return last,False
    def resize(self,id,rows,cols):
        assert id in self.sessions
        self.rpc({"Resize":{"id":id,"rows":rows,"cols":cols}})
        time.sleep(.35)
        return self.snap(id)
    def draft(self,id):
        assert id in self.sessions
        self.rpc({"Input":{"id":id}},MARKER.encode())
        return self.wait(id,lambda s:any(MARKER in x for x in s["lines"]),8)
    def close(self):
        for id in self.sessions:
            self.cli("runtime","terminate",id)
        self.cli("runtime","stop")

def codex_env(f,label,trusted):
    c=f.base/label
    c.mkdir(mode=0o700)
    auth=Path.home()/".codex/auth.json"
    if auth.is_file():
        (c/"auth.json").symlink_to(auth)
    cfg='cli_auth_credentials_store = "file"\n'
    if trusted:
        cfg+="[projects."+json.dumps(str(f.cwd))+']\ntrust_level = "trusted"\n'
    (c/"config.toml").write_text(cfg)
    return {**f.env,"CODEX_HOME":str(c)}

def opencode_env(f):
    home=f.base/"opencode-home"; home.mkdir()
    return {**f.env,"HOME":str(home),"XDG_CONFIG_HOME":str(home/"config"),
            "XDG_DATA_HOME":str(home/"data"),"XDG_CACHE_HOME":str(home/"cache"),
            "OPENCODE_CONFIG_CONTENT":'{"autoupdate":false}',
            "OPENCODE_DISABLE_MODELS_FETCH":"true"}

def has(s,pattern):
    return any(pattern.search(line) for line in s["lines"])

def run(initial_rows,initial_cols):
    results=[]
    models=load_models()
    v1=base.Model.load(base.DEFAULT_MODEL)
    def record(agent,case,expected,s,source):
        row={"agent":agent,"case":case,"expected":expected,"evidence":source,
             "geometry":{"rows":s.get("terminal",{}).get("rows"),"cols":s.get("terminal",{}).get("cols"),
                         "cursor_visible":not s.get("terminal",{}).get("cursor_hidden",True)},
             "v1":base.render(v1,s)["state"],**{k:v.render(m,s)["state"] for k,m in models.items()},
             "v3_adapted":v.render(models["v3"],s,profile="agent:"+agent)["state"]}
        results.append(row)
        print(json.dumps(row,ensure_ascii=False),flush=True)
    with tempfile.TemporaryDirectory(prefix="forge-classifier-cross-",ignore_cleanup_errors=True) as tmp:
        f=Fixture(tmp,initial_rows,initial_cols)
        try:
            a=f.open("agent:codex","Codex",CODEX,[],codex_env(f,"codex-trusted",True))
            b=f.open("agent:codex","Codex trust prompt",CODEX,[],codex_env(f,"codex-untrusted",False))
            c=f.open("agent:opencode","OpenCode",OPENCODE,[],opencode_env(f))
            s,ok=f.wait(a,lambda x:has(x,READY_CODEX))
            record("codex","empty_composer","idle" if ok else None,s,"native_idle_composer" if ok else "unverified")
            if ok:
                s=f.resize(a,40,130)
                record("codex","empty_after_expand","idle" if has(s,READY_CODEX) else None,s,"resize_no_input")
                s,seen=f.draft(a)
                record("codex","draft","unknown" if seen else None,s,"typed_without_enter")
                if seen:
                    s=f.resize(a,24,58)
                    record("codex","draft_after_shrink","unknown" if any(MARKER in x for x in s["lines"]) else None,s,
                           "resize_existing_draft")
            s,ok=f.wait(b,lambda x:has(x,TRUST_CODEX),timeout=14)
            record("codex","workspace_trust","blocked" if ok else None,s,"native_trust_dialog" if ok else "unverified")
            if ok:
                s=f.resize(b,38,124)
                record("codex","workspace_trust_after_resize","blocked" if has(s,TRUST_CODEX) else None,s,"resize_native_dialog")
            s,ok=f.wait(c,lambda x:has(x,READY_OPEN),timeout=18)
            record("opencode","startup_composer","idle" if ok else None,s,"native_idle_composer" if ok else "unverified")
            if ok:
                s=f.resize(c,38,126)
                record("opencode","empty_after_expand","idle" if has(s,READY_OPEN) else None,s,"resize_no_input")
                s,seen=f.draft(c)
                record("opencode","draft","unknown" if seen else None,s,"typed_without_enter")
                if seen:
                    s=f.resize(c,24,62)
                    record("opencode","draft_after_shrink","unknown" if any(MARKER in x for x in s["lines"]) else None,s,
                           "resize_existing_draft")
        finally:
            f.close()
    totals={}
    for agent in ("codex","opencode"):
        rows=[r for r in results if r["agent"]==agent and r["expected"] is not None]
        totals[agent]={"verified_cases":len(rows)}
        for key in ("v1","v2","v3","v3_adapted"):
            stats=Counter()
            for row in rows:
                actual,exp=row[key],row["expected"]
                stats["exact"]+=actual==exp
                stats["false_idle"]+=actual=="idle" and exp!="idle"
                stats["known_abstention"]+=actual=="unknown" and exp!="unknown"
            totals[agent][key]=dict(stats)
    return {"scope":"native cold start and terminal interaction; no model tasks sent",
            "results":results,"totals":totals}

if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--rows",type=int,default=28)
    parser.add_argument("--cols",type=int,default=104)
    parser.add_argument("--report",type=Path,default=Path("target/forge-state-cross-agent-report.json"))
    args=parser.parse_args()
    if not (20<=args.rows<=70 and 60<=args.cols<=180):
        parser.error("initial terminal dimensions out of test bounds")
    report=run(args.rows,args.cols)
    print(json.dumps({"totals":report["totals"]},indent=2))
    args.report.write_text(json.dumps(report,indent=2)+"\n")
