#!/usr/bin/env python3
"""Actual Forge sidebar status with a Grok 1.0.116-shaped, no-model PTY fixture."""
import os, json, subprocess as sp, tempfile, time, unicodedata
from pathlib import Path
helper=Path(__file__).with_name("smoke-blame.py").resolve()
scope={"__file__":str(helper)}
exec(compile(helper.read_text().split("\nwith tempfile.TemporaryDirectory",1)[0],str(helper),"exec"),scope)
Terminal=scope["Terminal"]; binary=scope["BINARY"]
with tempfile.TemporaryDirectory(prefix="forge-grok-ui-",ignore_cleanup_errors=True) as tmp:
    root=Path(tmp,"repo");root.mkdir()
    home=Path(tmp,"forge");home.mkdir()
    user=Path(tmp,"user");user.mkdir()
    bindir=Path(tmp,"bin");bindir.mkdir()
    agent=bindir/"grok"
    agent.write_text("""#!/usr/bin/env python3
import os,sys,signal,select,termios,pathlib,time
if "--version" in sys.argv:
    print("grok 1.0.116");sys.exit()
state=pathlib.Path(".fixture-state");dirty=True;last=None
def changed(*_):
    global dirty
    dirty=True
signal.signal(signal.SIGWINCH,changed)
attrs=termios.tcgetattr(0);attrs[3]&=~termios.ECHO;termios.tcsetattr(0,termios.TCSANOW,attrs)
while True:
    mode=state.read_text().strip() if state.exists() else "idle"
    if dirty or mode!=last:
        cols,rows=os.get_terminal_size()
        width=cols-4;inside=width-4
        label=" Grok 4.6 (high) · always-approve ─"
        if inside>len(label)+20 and rows>8:
            top="  ╭"+"─"*(width-2)+"╮"
            body="typed text" if mode=="draft" else ""
            mid="  │ ❯ "+body.ljust(width-5)+"│"
            foot="  ╰"+"─"*(width-2-len(label))+label+"╯"
            cue="⠋ Waiting for response… 0.7s [stop]" if mode=="busy" else ("Permission required · allow once · always allow · reject" if mode=="permission" else "")
            print(f"\\x1b[?1049h\\x1b[2J\\x1b[?2004h\\x1b[3;1HFIXTURE_GROK\\x1b[{rows-7};1H{cue}\\x1b[{rows-5};1H{top}\\x1b[{rows-4};1H{mid}\\x1b[{rows-3};1H{foot}\\x1b[{rows-4};7H\\x1b[?25h",end="",flush=True)
        dirty=False;last=mode
    if select.select([sys.stdin],[],[],.1)[0]:
        line=sys.stdin.readline()
        if not line:break
        pathlib.Path(".unexpected-input").write_text(line)
""")
    agent.chmod(0o755)
    (home/"config.toml").write_text('terminal_persistence = "agents"\nconfirm_exit = false\n')
    sp.run(["git","init","-qb","main"],cwd=root,check=True)
    env={**os.environ,"HOME":str(user),"FORGE_HOME":str(home),"PATH":str(bindir)+os.pathsep+str(binary.parent)+os.pathsep+os.environ["PATH"],"FORGE_ICONS":"builtin","DISPLAY":"","WAYLAND_DISPLAY":""}
    term=Terminal(root,env)
    def wait(pred,label,seconds=12):
        deadline=time.monotonic()+seconds
        while time.monotonic()<deadline:
            s=term.capture()
            if pred(s): return s
            time.sleep(.1)
        raise AssertionError(f"Missing {label}:\n{term.capture()}")
    def hit(label,sidebar=False):
        s=wait(lambda s:any(label in (row[:28] if sidebar else row) for row in s.splitlines()),label)
        y,row=next((y,row) for y,row in enumerate(s.splitlines()) if label in (row[:28] if sidebar else row))
        x=sum(2 if unicodedata.east_asian_width(c) in "WF" else 0 if unicodedata.combining(c) else 1 for c in row[:row.index(label)])+1
        term.send(f"\x1b[<0;{x+1};{y+1}M".encode());term.send(f"\x1b[<0;{x+1};{y+1}m".encode())
    def side(screen):
        return "\n".join(row[:28] for row in screen.splitlines())
    try:
        term.send(b"\x1b[1;4C");wait(lambda s:"AGENT SESSIONS" in s,"Agent desktop")
        hit("+ Agent",True);hit("Agent · Grok")
        wait(lambda s:"FIXTURE_GROK" in s,"Grok fixture terminal")
        def check(mode,want):
            (root/".fixture-state").write_text(mode)
            result=wait(lambda s:want in side(s),f"sidebar {want} for {mode}")
            print(f"PASS {mode} => {want}\n"+side(result))
        check("idle","Idle")
        check("busy","Working")
        check("draft","Unknown")
        check("permission","Unknown")
        check("idle","Idle")
        assert not (root/".unexpected-input").exists(),"status display injected into a PTY"
        print("PASS: real UI shows inferred Idle, Working, Unknown without injecting a message")
    finally:
        term.close()
        r=sp.run([str(binary),"session","list"],cwd=root,env=env,capture_output=True,text=True,timeout=5)
        if r.returncode==0:
            for item in json.loads(r.stdout):
                assert item["workspace"]==str(root),item
                sp.run([str(binary),"runtime","terminate",item["id"]],cwd=root,env=env,capture_output=True,text=True,timeout=5,check=True)
        sp.run([str(binary),"runtime","stop"],cwd=root,env=env,capture_output=True,text=True,timeout=5,check=True)
