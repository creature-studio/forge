#!/usr/bin/env python3
"""Actual direct and tmux PTYs, synthetic OSC bytes only."""
import os, pty, tempfile, select, subprocess as sp, signal, time, shlex, sys
from pathlib import Path
BIN = Path(sys.argv[1]).resolve()
MODE = b"\x1b[?5522h"
QUERY = b"\x1b]5522;type=read:id=fixture:pw=cHc=;aW1hZ2UvcG5n\x1b\\"
OFF = b"\x1b[?5522l"
def collect(fd, until, timeout):
    buf = bytearray()
    deadline = time.monotonic()+timeout
    while time.monotonic() < deadline:
        if until in buf and (until != b"test result: ok" or OFF in buf or b"test result: ok" in buf): break
        if select.select([fd], [], [], .1)[0]:
            try: b=os.read(fd, 65536)
            except OSError: break
            if not b: break
            buf += b
    return bytes(buf)
def launch(argv, env):
    pid, fd=pty.fork()
    if pid==0: os.execvpe(argv[0],argv,env)
    return pid,fd
def base(tmp):
    e={k:v for k,v in os.environ.items() if k in ("PATH","LANG","LC_ALL","SHELL")}
    e.update(HOME=tmp, TERM="xterm-256color", XDG_RUNTIME_DIR=tmp)
    return e
def test_direct():
    with tempfile.TemporaryDirectory(prefix="forge-outer-direct-") as tmp:
        env=base(tmp); env["FORGE_TEST_OUTER_TRANSPORT"]="Direct"
        pid,fd=launch([str(BIN),"--ignored","--exact","tests::actual_transport","--nocapture"],env)
        try:
            out=collect(fd,b"test result: ok",5)
            assert all(i in out for i in (MODE,QUERY,OFF,b"test result: ok")),repr(out[-1200:])
            print("direct: raw mode, request, disable PASS")
        finally:
            os.close(fd);os.waitpid(pid,0)
def test_tmux(setting,override=None):
    with tempfile.TemporaryDirectory(prefix="forge-outer-tmux-") as tmp:
        root=Path(tmp); sock=str(root/"sock"); gate=root/"go"; result=root/"status"
        env=base(tmp)
        expected="Tmux" if setting in ("on","all") and override!="off" else "Disabled"
        env["FORGE_TEST_OUTER_TRANSPORT"]=expected
        tm=["tmux","-S",sock,"-f","/dev/null"]
        def run(*args):return sp.run(tm+list(args), env=env, check=True,capture_output=True,timeout=5)
        cmd = "while [ ! -f "+shlex.quote(str(gate))+" ]; do sleep .025; done; "+shlex.quote(str(BIN))+" --ignored --exact tests::actual_transport --nocapture; r=$?; echo $r > "+shlex.quote(str(result))+"; sleep 1"
        pid=fd=None
        try:
            run("new-session","-d","-s","probe","-x","110","-y","30",cmd)
            run("set-option","-t","probe","allow-passthrough",setting)
            if override is not None: run("set-option","-p","-t","probe","allow-passthrough",override)
            pid, fd = launch(tm+["attach-session","-t","probe"],env)
            # Wait until the client is attached before opening the child gate.
            deadline=time.monotonic()+4
            while time.monotonic()<deadline:
                if run("list-clients","-F","#{client_tty}").stdout.strip(): break
                time.sleep(.025)
            else: raise RuntimeError("client did not attach")
            gate.touch()
            out=collect(fd,b"test result:",5)
            deadline=time.monotonic()+3
            while not result.exists() and time.monotonic()<deadline: time.sleep(.025)
            assert result.read_text().strip()=="0",repr(out[-1400:])
            assert (MODE in out)==(expected=="Tmux"),repr(out[-1400:])
            assert (QUERY in out)==(expected=="Tmux"),repr(out[-1400:])
            assert (OFF in out)==(expected=="Tmux"),repr(out[-1400:])
            print("tmux",setting,override,"=>",expected,"PASS")
        finally:
            sp.run(tm+["kill-server"],env=env,capture_output=True,timeout=5)
            if fd is not None:os.close(fd)
            if pid:os.waitpid(pid,0)
test_direct()
test_tmux("on")
test_tmux("off")
test_tmux("on","off")
test_tmux("all")
