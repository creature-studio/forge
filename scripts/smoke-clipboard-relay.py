#!/usr/bin/env python3
"""Real outer PTY -> Forge -> persistent child OSC 5522 paste relay."""
import base64, hashlib, os, random, re, runpy, struct, subprocess, tempfile, time, zlib
from pathlib import Path
helper = Path(__file__).with_name("smoke-blame.py").resolve()
scope = {"__file__": str(helper)}
exec(compile(helper.read_text().split("\nwith tempfile.TemporaryDirectory", 1)[0], str(helper), "exec"), scope)
class Terminal(scope["Terminal"]):
    def __init__(self, *args):
        self.raw = ""
        super().__init__(*args)
    def feed(self, text):
        self.raw += text
        super().feed(text)

request = runpy.run_path(str(Path(__file__).with_name("smoke-terminal-runtime.py")))["request"]
binary = Path(__file__).resolve().parents[1] / "target/debug/forge"
def chunk(name, data):
    return struct.pack(">I",len(data))+name+data+struct.pack(">I",zlib.crc32(name+data)&0xffffffff)
rng=random.Random(5522)
pixels=b"".join(b"\0"+rng.randbytes(64*3) for _ in range(64))
png=b"\x89PNG\r\n\x1a\n"+chunk(b"IHDR",struct.pack(">IIBBBBB",64,64,8,2,0,0,0))+chunk(b"IDAT",zlib.compress(pixels))+chunk(b"IEND",b"")
assert len(png)>4096
code=r"""
import os,tty,base64,hashlib,sys
tty.setraw(0)
def query(mime,id):
    os.write(1,b'\x1b]5522;type=read:id='+id+b';'+base64.b64encode(mime)+b'\x07')
    buf=b''
    while not (buf.endswith(b'\x1b\\') and (b'status=DONE' in buf or b'status=EPERM' in buf)):
        ch=os.read(0,1)
        if not ch: raise RuntimeError('EOF')
        buf+=ch
    return buf
os.write(1,b'CLIP-RELAY-READY\r\n')
assert os.read(0,1)==b'\x16'
listing=query(b'.',b'list')
assert b'mime=Lg==;aW1hZ2UvcG5n' in listing,listing
response=query(b'image/png',b'picture')
data=b''.join(base64.b64decode(p.rsplit(b';',1)[1]) for p in response.split(b'\x1b\\') if b'status=DATA' in p)
assert hashlib.sha256(data).hexdigest()==sys.argv[1]
assert b'status=EPERM' in query(b'image/png',b'again')
os.write(1,b'CLIP-RELAY-VERIFIED\r\n')
assert os.read(0,5)==b'hello'
os.write(1,b'TEXT-RELAY-VERIFIED\r\n')
os.read(0,1)
"""
def packet(status, ident="", pw="", mime="", data=b""):
    meta="type=read:status="+status
    if ident: meta+=":id="+ident
    if pw: meta+=":pw="+pw
    if mime: meta+=":mime="+base64.b64encode(mime.encode()).decode()
    return b"\x1b]5522;"+meta.encode()+(b";"+base64.b64encode(data) if mime else b"")+b"\x1b\\"
with tempfile.TemporaryDirectory(prefix="forge-clipboard-relay-") as tmp:
    root=Path(tmp,"repo");root.mkdir()
    subprocess.run(["git","init","-q",str(root)],check=True)
    home=Path(tmp,"home");home.mkdir()
    env=dict(os.environ,FORGE_HOME=str(home),FORGE_PERSISTENT_TERMINALS="1",FORGE_ICONS="builtin",DISPLAY="",WAYLAND_DISPLAY="",SHELL="/bin/sh")
    sock=home/"runtime"/"host.sock"
    def cli(*args):
        return subprocess.run([str(binary),"runtime",*args],env=env,capture_output=True,text=True,timeout=10)
    terminal=None;sid=None
    def wait(predicate,label):
        end=time.monotonic()+8
        while time.monotonic()<end:
            screen=terminal.capture()
            if predicate(screen):return
            time.sleep(.025)
        raise AssertionError("Missing "+label+":\n"+terminal.capture())
    def relay(mime,data,pw):
        before=len(terminal.raw)
        terminal.send(packet("OK",pw=pw)+packet("DATA",pw=pw,mime=".",data=mime.encode())+packet("DONE",pw=pw))
        query=re.compile(r"\x1b\]5522;type=read:id=([^:;]+):pw="+re.escape(pw)+r":name=[^;]+;([^\\x1b]+)\x1b\\")
        # Use a literal OSC terminator in the regex and constrain the payload.
        query=re.compile(r"\x1b\]5522;type=read:id=([a-zA-Z0-9._+-]+):pw="+re.escape(pw)+r":name=[A-Za-z0-9+/=]+;([A-Za-z0-9+/=]+)\x1b\\")
        wait(lambda _:query.search(terminal.raw[before:]) is not None,"outer query")
        m=query.search(terminal.raw[before:]);ident=m.group(1)
        assert base64.b64decode(m.group(2)).decode()==mime
        response=packet("OK",ident)+b"".join(packet("DATA",ident,mime=mime,data=data[i:i+4096]) for i in range(0,len(data),4096))+packet("DONE",ident)
        # Multiple PTY writes, including a split inside the initial escape.
        for i in range(0,len(response),1021):
            os.write(terminal.master,response[i:i+1021])
        terminal.capture()
    try:
        assert cli("start").returncode==0
        result,_=request(sock,{"Create":{"program":"python3","args":["-u","-c",code,hashlib.sha256(png).hexdigest()],"cwd":str(root),"workspace":str(root.resolve()),"name":"CLIP-RELAY","rows":24,"cols":80,"profile_id":"agent:droid","is_agent":True}})
        sid=result["Created"]["id"]
        terminal=Terminal(root,env)
        terminal.send(b"\x1b[1;4C")
        wait(lambda s:"CLIP-RELAY-READY" in s and "\x1b[?5522h" in terminal.raw,"Agent and paste mode")
        relay("image/png",png,"cHctcGljdHVyZQ==")
        wait(lambda s:"CLIP-RELAY-VERIFIED" in s,"image bytes verified by child")
        print("PASS: outer OSC 5522 offer, correlated multi-chunk PNG, inner PTY reply and one-use authorization",flush=True)
        relay("text/plain",b"hello","cHctdGV4dA==")
        wait(lambda s:"TEXT-RELAY-VERIFIED" in s,"text verified by child")
        print("PASS: text paste through MIME protocol reaches existing text path",flush=True)
    finally:
        if terminal:terminal.close()
        if sid:cli("terminate",sid)
        cli("stop")
