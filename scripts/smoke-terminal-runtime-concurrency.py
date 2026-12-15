#!/usr/bin/env python3
"""Linux/WSL: eight independent PTYs, ordered raw data, retained archive resource cleanup."""
import concurrent.futures
import json
import os
from pathlib import Path
import runpy
import socket
import statistics
import struct
import subprocess
import sys
import tempfile
import time

helpers = runpy.run_path(str(Path(__file__).with_name("smoke-terminal-runtime.py")))
request, receive = helpers["request"], helpers["receive"]
N = 8
PAYLOAD = (b"0123456789abcdef" * 7 + b"\r\n") * 2300
CODE = r"""
import os, tty
tty.setraw(0)
os.write(1,b'READY\n')
assert os.read(0,1)==b'x'
data=(b'0123456789abcdef'*7+b'\r\n')*2300
while data:
    n=os.write(1,data)
    data=data[n:]
os.write(1,b'BURST-DONE\n')
assert os.read(0,1)==b'p'
os.write(1,b'PONG\n')
assert os.read(0,1)==b'q'
os.write(1,b'FINAL-ARCHIVE\n')
"""

def follow(path, sid):
    sock = socket.socket(socket.AF_UNIX)
    sock.settimeout(10)
    sock.connect(str(path))
    hdr = json.dumps({"version":helpers["VERSION"],"body_len":0,"message":{"Follow":{"id":sid,"after":0}}}).encode()
    sock.sendall(struct.pack(">I",len(hdr))+hdr)
    return sock

def until(sock, expected, cursor=0):
    data = bytearray()
    end = time.monotonic() + 15
    while expected not in data:
        assert time.monotonic() < end, (expected, len(data))
        frame = json.loads(receive(sock,struct.unpack(">I",receive(sock,4))[0]))
        assert frame["version"] == helpers["VERSION"]
        part = receive(sock, frame["body_len"])
        info = frame["message"]["Raw"]
        assert info["kind"] not in ("Gap","Eof"), info
        assert info["next"] >= cursor
        cursor = info["next"]
        data.extend(part)
    return cursor, bytes(data)

def metrics(pid):
    proc = Path("/proc")/str(pid)
    status = dict(line.split(":",1) for line in (proc/"status").read_text().splitlines() if ":" in line)
    return {"fds":len(list((proc/"fd").iterdir())), "threads":int(status["Threads"]),
            "rss_kib":int(status["VmRSS"].split()[0])}

def main(binary):
    with tempfile.TemporaryDirectory(prefix="forge-rt-load-") as directory:
        path=Path(directory)/"host.sock"
        host=subprocess.Popen([binary,str(path)],start_new_session=True)
        ids=[]
        try:
            end=time.monotonic()+5
            while not path.exists():
                assert host.poll() is None and time.monotonic()<end
                time.sleep(.025)
            baseline=metrics(host.pid)
            def create(i):
                response,_=request(path,{"Create":{"program":sys.executable,"args":["-u","-c",CODE],
                    "cwd":directory,"rows":24,"cols":120,"name":f"stress-{i}","is_agent":True}})
                return response["Created"]["id"]
            with concurrent.futures.ThreadPoolExecutor(max_workers=N) as pool:
                ids=list(pool.map(create,range(N)))
                def exercise(sid):
                    with follow(path,sid) as sock:
                        cur,_=until(sock,b"READY\n")
                        request(path,{"Input":{"id":sid}},b"x")
                        cur,data=until(sock,b"BURST-DONE\n",cur)
                        assert data==PAYLOAD+b"BURST-DONE\n", (len(data),len(PAYLOAD))
                        # Full checkpoint while other sessions are producing output.
                        info,snapshot=request(path,{"Checkpoint":{"id":sid}})
                        assert snapshot and info["Checkpoint"]["next"]>0
                        start=time.perf_counter()
                        request(path,{"Input":{"id":sid}},b"p")
                        cur,_=until(sock,b"PONG\n",cur)
                        latency=(time.perf_counter()-start)*1000
                        return latency
                start=time.perf_counter()
                latencies=list(pool.map(exercise,ids))
                elapsed=time.perf_counter()-start
            active=metrics(host.pid)
            print(f"PASS: {N} sessions, {N*len(PAYLOAD):,} exact raw bytes, concurrent checkpoints, {elapsed:.3f}s; ping median {statistics.median(latencies):.2f}ms max {max(latencies):.2f}ms",flush=True)
            for sid in ids:
                request(path,{"Input":{"id":sid}},b"q")
            end=time.monotonic()+8
            while True:
                sessions=request(path,"List")[0]["Sessions"]
                archived=metrics(host.pid)
                if (all(s["exit_code"]==0 and s.get("archive_bytes") is not None for s in sessions) and
                    archived["fds"]<=baseline["fds"] and archived["threads"]<=baseline["threads"]):
                    break
                assert time.monotonic()<end, (baseline,active,archived,sessions)
                time.sleep(.05)
            assert len(sessions)==N
            packed=sum(s["archive_bytes"] for s in sessions)
            original=sum(s["checkpoint_bytes"] for s in sessions)
            assert packed < original // 10, (packed,original)
            print(f"PASS: exact archived checkpoints {original:,} -> {packed:,} bytes ({100*packed/original:.2f}%)",flush=True)
            for sid in ids:
                info,snapshot=request(path,{"Checkpoint":{"id":sid}})
                assert info["Checkpoint"]["eof"] and len(snapshot)>0
            print(f"PASS: all {N} archives remain readable; daemon resources baseline={baseline}, active={active}, archived={archived}",flush=True)
            for sid in ids:
                request(path,{"Terminate":{"id":sid}})
            ids.clear()
            request(path,"Shutdown")
            host.wait(timeout=5)
        finally:
            if host.poll() is None:
                for sid in ids:
                    try: request(path,{"Terminate":{"id":sid}})
                    except Exception: pass
                host.terminate()
                try: host.wait(timeout=3)
                except subprocess.TimeoutExpired: host.kill();host.wait()

if __name__=="__main__":
    main(sys.argv[1] if len(sys.argv)>1 else "target/debug/examples/host")
