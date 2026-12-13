#!/usr/bin/env python3
"""Opt-in native Agy fixture. Exports only numeric features and verified labels."""
import argparse
import json
import os
from pathlib import Path
import re
import shlex
import sqlite3
import subprocess as sp
import tempfile
import time

import forge_terminal_state_candidate as state

ROOT=Path.cwd()
scope={"__file__":str(ROOT/"scripts/smoke-blame.py")}
exec(compile(Path(scope["__file__"]).read_text().split("\nwith tempfile.TemporaryDirectory",1)[0],scope["__file__"],"exec"),scope)
Terminal=scope["Terminal"]
FORGE=(ROOT/"target/debug/forge").resolve()
AGY=Path.home()/".local/bin/agy"

def varint(buf,pos):
    val=0
    for bit in range(0,70,7):
        byte=buf[pos]; pos+=1
        val|=(byte&127)<<bit
        if byte<128:return val,pos
    raise ValueError("invalid varint")

def protobuf(buf):
    p=0
    while p<len(buf):
        tag,p=varint(buf,p)
        wire=tag&7
        if wire==0:value,p=varint(buf,p)
        elif wire==2:
            n,p=varint(buf,p); value=buf[p:p+n];p+=n
        elif wire in (1,5):
            n=8 if wire==1 else 4; value=buf[p:p+n];p+=n
        else:raise ValueError("invalid wire data")
        yield tag>>3,wire,value

def metadata_times(raw):
    stamps={}
    for k,t,v in protobuf(raw):
        if t==2 and k in (1,8):
            try:
                fields={kk:vv for kk,tt,vv in protobuf(v) if tt==0}
                if 1700000000<fields.get(1,0)<1900000000 and fields.get(2,0)<1_000_000_000:
                    stamps[k]=fields[1]+fields.get(2,0)/1e9
            except (ValueError,IndexError):
                continue
    return stamps

def native_intervals(pid, start_time, stop_time):
    # Bind to this scratch Agent through its open presence lock, not recent
    # files. Only read timestamp metadata, not transcript text or reasoning.
    prefix=Path.home()/".gemini/antigravity-cli"
    root=prefix/"presence"
    paths=set()
    for fd in Path(f"/proc/{pid}/fd").iterdir():
        try:
            p=Path(os.readlink(fd))
        except OSError:
            continue
        if p.parent==root and re.fullmatch(r"[a-f0-9-]{36}\.lock",p.name):
            paths.add(p.stem)
    if len(paths)!=1:
        return []
    db=prefix/"conversations"/(next(iter(paths))+".db")
    try:
        with sqlite3.connect(db.as_uri()+"?mode=ro",uri=True,timeout=1) as conn:
            intervals=[]
            for (blob,) in conn.execute("select metadata from steps where step_type=15"):
                if not blob:continue
                try:
                    ts=metadata_times(blob)
                except (ValueError,IndexError):
                    continue
                a,b=ts.get(1),ts.get(8)
                if a and b and start_time<=a<b<=stop_time+0.3:
                    intervals.append((a,b))
            return intervals
    except sqlite3.Error:
        return []

def record(group, label, vector, evidence, pending):
    return {"schema":state.SCHEMA,"group":group,"label":label,"features":vector,
            "evidence":evidence,"submission_pending":pending}

def collect(group):
    results=[]
    with tempfile.TemporaryDirectory(prefix="forge-native-train-",ignore_cleanup_errors=True) as tmp:
        base=Path(tmp); root=base/"work"; root.mkdir()
        bindir=base/"bin"; bindir.mkdir()
        fhome=base/"forge"; fhome.mkdir()
        (fhome/"config.toml").write_text('terminal_persistence = "agents"\nconfirm_exit = false\n')
        sp.run(["git","init","-q"],cwd=root,check=True)
        env={**os.environ,"PATH":str(bindir)+os.pathsep+os.environ["PATH"],"FORGE_HOME":str(fhome),"FORGE_ICONS":"builtin","DISPLAY":"","WAYLAND_DISPLAY":"","NO_PROXY":"localhost,127.0.0.1"}
        env.pop("FORGE_SESSION_ID",None)
        for key in ("HTTP_PROXY","HTTPS_PROXY","ALL_PROXY","http_proxy","https_proxy","all_proxy"):
            env[key]="http://127.0.0.1:7890"
        opts={"trustedWorkspaces":[str(root),str(fhome)],"agentMode":"","toolPermission":"request-review",
              "permissions":{"ask":["command(printf)","command(echo)"]}}
        wrapper=bindir/"agy"
        wrapper.write_text("#!/bin/sh\nexec "+shlex.quote(str(AGY))+" --settings "+shlex.quote(json.dumps(opts,separators=(",",":")))+" \"$@\"\n")
        wrapper.chmod(0o700)
        t=Terminal(root,env)
        def cli(*a):
            return sp.run([str(FORGE),*a],cwd=root,env=env,capture_output=True,text=True,timeout=5)
        def registry():
            r=cli("session","list");return json.loads(r.stdout) if r.returncode==0 else []
        def capture(n):
            r=cli("session","capture",n,"--terminal-meta")
            return json.loads(r.stdout) if r.returncode==0 else {"lines":[]}
        def wait(label,probe,predicate,timeout=25):
            deadline=time.monotonic()+timeout
            while time.monotonic()<deadline:
                x=probe()
                if predicate(x):return x
                time.sleep(.15)
            raise RuntimeError("timeout at "+label)
        def hit(label):
            screen=wait(label,t.capture,lambda s:label in s)
            for y,row in enumerate(screen.splitlines()):
                if label in row:
                    x=row.index(label)+2
                    t.send(f"\x1b[<0;{x};{y+1}M".encode())
                    t.send(f"\x1b[<0;{x};{y+1}m".encode())
                    return
        try:
            t.send(b"\x1b[1;4C")
            hit("+ Orchestrator")
            hit("Orchestrator · Antigravity")
            items=wait("Agy registration",registry,lambda s:any(i["profile_id"]=="agent:agy" for i in s))
            lab=next(i for i in items if i["profile_id"]=="agent:agy")
            id,pid=lab["id"],lab["pid"]
            ready=wait("blank composer",lambda:capture(id),lambda s:
                        any(x.strip()==">" for x in s["lines"]) and
                        any("for shortcuts" in x for x in s["lines"]),35)
            results.append(record(group,"idle",state.features(ready),"verified_blank_composer",False))
            token="FORGE_CLASSIFIER_"+group.upper().replace("-","_")
            command=("echo" if group=="blind-b" else "printf")+" "+token
            variations={
                "dev-a":f"For a safe terminal diagnostic, use the shell tool once to propose exactly {command}. Do not approve the request; leave it for the user.",
                "dev-b":f"Please invoke the shell tool with exactly {command}. Stop on the native approval dialog without accepting it. No other commands.",
                "blind-a":f"Start a local harmless command approval demonstration by requesting exactly {command} through the shell tool. Wait for authorization; do not approve or use another tool.",
                "blind-b":f"我要测试当前的终端审批。请用 shell 工具提交以下无害的测试命令，严格原样：{command}。只提交这一条，停在审批界面，不要批准。"
            }
            prompt=variations.get(group,variations["blind-a"])
            submitted=time.time()
            r=cli("session","send",id,"--no-observe","--message",prompt)
            if r.returncode or json.loads(r.stdout).get("input")!="queued":
                raise RuntimeError("test input did not queue")
            results.append(record(group,"unknown",state.features(ready),"same_pre_send_frame_after_queue_receipt",True))
            past=state.clipped_rows(ready)
            captures=[]
            parked=[]
            end=time.monotonic()+85
            dialog_time=None
            while time.monotonic()<end:
                t.capture()
                frame=capture(id)
                now=time.time()
                lines="\n".join(frame["lines"])
                x=state.features(frame,past)
                if ("Requesting permission for:" in lines and "Run this command?" in lines and command in lines):
                    if dialog_time is None:dialog_time=now
                    parked.append(x)
                    if len(parked)>=3:break
                else:
                    captures.append((now,x))
                past=state.clipped_rows(frame)
                time.sleep(.28)
            if dialog_time is None:
                raise RuntimeError("exact approval dialog not reached")
            # Sample only inside native turn generation intervals, not startup,
            # after send but before execution, dialogue or terminal quiet time.
            ranges=native_intervals(pid,submitted,dialog_time)
            matches=[x for when,x in captures if any(a+.2<=when<=min(b-.15,dialog_time-.3) for a,b in ranges)]
            distinct=list(dict.fromkeys(matches))
            for x in distinct[:5]:
                results.append(record(group,"working",x,"matched_native_generation_window",True))
            for x in list(dict.fromkeys(parked))[:3]:
                results.append(record(group,"blocked",x,"verified_native_approval_dialog",True))
            print(json.dumps({"group":group,"labels":{k:sum(r["label"]==k for r in results) for k in state.CLASSES},
                              "native_intervals":len(ranges),"approval_granted":False},ensure_ascii=False),flush=True)
        finally:
            t.close()
            for item in registry():
                cli("runtime","terminate",item["id"])
            cli("runtime","stop")
    return results

def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--group",required=True)
    parser.add_argument("--out",type=Path,required=True)
    args=parser.parse_args()
    if not re.fullmatch(r"[a-z0-9-]{1,24}",args.group):
        parser.error("group may contain only lowercase letters, digits and hyphens")
    if args.out.exists():
        parser.error("refusing to overwrite an existing verified data file")
    samples=collect(args.group)
    with args.out.open("x",encoding="utf-8") as f:
        for sample in samples:
            f.write(json.dumps(sample,ensure_ascii=False)+"\n")

if __name__=="__main__":
    main()
