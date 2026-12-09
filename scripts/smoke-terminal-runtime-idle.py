#!/usr/bin/env python3
"""Measure detached idle wakeups and compare exact checkpoint bytes across builds.

Usage: python3 scripts/smoke-terminal-runtime-idle.py OLD_HOST NEW_HOST
Both hosts are disposable; no user's runtime is contacted.
"""
import hashlib
import os
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile
import time

request = runpy.run_path(str(Path(__file__).with_name("smoke-terminal-runtime.py")))["request"]
N=8
SAMPLE_SECONDS=2
CODE=r"""
import os,tty
tty.setraw(0)
payload=b"history-0123456789\r\n"*1200+b"\x1b[?1049h\x1b[2J\x1b[H\x1b[31mREADY\x1b]2;idle-fixture\x07\x1b[3"
while payload:
    n=os.write(1,payload)
    payload=payload[n:]
assert os.read(0,1)==b'q'
"""
def counts(pid):
    result={}
    for task in (Path("/proc")/str(pid)/"task").iterdir():
        try:
            fields=dict(line.split(":",1) for line in (task/"status").read_text().splitlines() if ":" in line)
            result[task.name]=int(fields["voluntary_ctxt_switches"])
        except FileNotFoundError:
            pass
    return result

def run(binary):
    with tempfile.TemporaryDirectory(prefix="forge-idle-test-") as directory:
        path=Path(directory)/"host.sock"
        host=subprocess.Popen([binary,str(path)],start_new_session=True)
        ids=[]
        try:
            end=time.monotonic()+10
            while not path.exists():
                assert host.poll() is None and time.monotonic()<end
                time.sleep(.025)
            for _ in range(N):
                response,_=request(path,{"Create":{"program":sys.executable,"args":["-u","-c",CODE],
                    "cwd":directory,"rows":24,"cols":100}})
                ids.append(response["Created"]["id"])
            hashes=[]
            for sid in ids:
                end=time.monotonic()+10
                while True:
                    response,body=request(path,{"Checkpoint":{"id":sid}})
                    if response["Checkpoint"]["title"]=="idle-fixture":
                        # Checkpoint metadata/title is set immediately before
                        # the final partial CSI; wait for stable parser state.
                        time.sleep(.05)
                        response,body=request(path,{"Checkpoint":{"id":sid}})
                        hashes.append(hashlib.sha256(body).hexdigest())
                        break
                    assert time.monotonic()<end
                    time.sleep(.025)
            time.sleep(.3)
            before=counts(host.pid)
            time.sleep(SAMPLE_SECONDS)
            after=counts(host.pid)
            assert before.keys()==after.keys(),(before,after)
            switches=sum(after[k]-before[k] for k in before)
            for sid in ids:request(path,{"Input":{"id":sid}},b"q")
            end=time.monotonic()+10
            while True:
                sessions=request(path,"List")[0]["Sessions"]
                if all(s["exit_code"]==0 and s.get("archive_bytes") is not None for s in sessions):break
                assert time.monotonic()<end,sessions
                time.sleep(.05)
            print(f"{binary}: {N} idle sessions, {len(after)} daemon threads, {switches} voluntary context switches / {SAMPLE_SECONDS}s",flush=True)
            return hashes,switches
        finally:
            if host.poll() is None:
                for sid in ids:
                    try:request(path,{"Terminate":{"id":sid}})
                    except Exception:pass
                try:request(path,"Shutdown");host.wait(timeout=5)
                except Exception:
                    host.terminate()
                    try:host.wait(timeout=3)
                    except subprocess.TimeoutExpired:host.kill();host.wait()

if __name__=="__main__":
    old,new=sys.argv[1:]
    a,x=run(old)
    b,y=run(new)
    assert a==b, (a,b)
    assert y <= max(4,x//4), (x,y)
    print(f"PASS: {N} exact checkpoint SHA-256 matches; idle voluntary context switches {x} -> {y}",flush=True)
