#!/usr/bin/env python3
"""Explicit close kills owned same-session jobs, even a separate process group."""
import os
from pathlib import Path
import re
import runpy
import select
import subprocess
import sys
import tempfile
import time

request=runpy.run_path(str(Path(__file__).with_name("smoke-terminal-runtime.py")))["request"]
code=r"""
import os, signal, time
signal.signal(signal.SIGHUP,signal.SIG_IGN)
r,w=os.pipe()
child=os.fork()
if child==0:
    os.close(r)
    os.setpgid(0,0)
    os.write(w,b'1')
    os.close(w)
    while True: time.sleep(1)
os.close(w)
assert os.read(r,1)==b'1'
os.close(r)
print('OWNED:%d:%d'%(os.getpid(),child),flush=True)
while True: time.sleep(1)
"""
with tempfile.TemporaryDirectory(prefix="forge-cleanup-") as directory:
    path=Path(directory)/"host.sock"
    host=subprocess.Popen([sys.argv[1] if len(sys.argv)>1 else "target/debug/examples/host",str(path)],start_new_session=True)
    sid=None
    fds=[]
    try:
        until=time.monotonic()+5
        while not path.exists():
            assert host.poll() is None and time.monotonic()<until
            time.sleep(.025)
        response,_=request(path,{"Create":{"program":sys.executable,"args":["-u","-c",code],"cwd":directory,"rows":24,"cols":80}})
        sid=response["Created"]["id"]
        data=bytearray()
        cursor=0
        while not re.search(rb"OWNED:(\d+):(\d+)\r?\n",data):
            assert time.monotonic()<until,data
            info,part=request(path,{"Read":{"id":sid,"after":cursor,"wait_ms":100}})
            cursor=info["Output"]["next"]
            data.extend(part)
        leader,job=map(int,re.search(rb"OWNED:(\d+):(\d+)\r?\n",data).groups())
        assert leader==response["Created"]["pid"]
        assert os.getsid(leader)==os.getsid(job)==leader
        assert os.getpgid(job)==job
        fds=[os.pidfd_open(pid) for pid in (leader,job)]
        request(path,{"Terminate":{"id":sid}})
        sid=None
        poll=select.poll()
        for fd in fds:poll.register(fd,select.POLLIN)
        pending=set(fds)
        until=time.monotonic()+5
        while pending:
            assert time.monotonic()<until,pending
            for fd,_ in poll.poll(100):
                pending.discard(fd)
                poll.unregister(fd)
        assert not request(path,"List")[0]["Sessions"]
        print("PASS: explicit termination exits original shell and separate-process-group job that ignores SIGHUP",flush=True)
        request(path,"Shutdown")
        host.wait(timeout=5)
    finally:
        if sid and host.poll() is None:
            try:request(path,{"Terminate":{"id":sid}})
            except Exception:pass
        # Stable descriptors pin these exact fixture processes even on failure.
        import signal
        for fd in fds:
            try:signal.pidfd_send_signal(fd,signal.SIGKILL)
            except ProcessLookupError:pass
            os.close(fd)
        if host.poll() is None:
            host.terminate()
            try:host.wait(timeout=3)
            except subprocess.TimeoutExpired:host.kill();host.wait()
