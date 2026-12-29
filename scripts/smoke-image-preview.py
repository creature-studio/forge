#!/usr/bin/env python3
"""Real isolated tmux PTY: cold large preview, quick selections, resize, modal, refreshed data."""
import argparse, os, struct, zlib, random, pathlib, subprocess as sp, tempfile, time, shlex
parser = argparse.ArgumentParser()
parser.add_argument("binary", nargs="?", default=str(pathlib.Path(__file__).resolve().parents[1] / "target/debug/forge"))
parser.add_argument("--native", action="store_true")
parser.add_argument("--baseline", action="store_true")
a = parser.parse_args()
binary = str(pathlib.Path(a.binary).resolve())
def write_png(path, w, h, color=None):
    def chunk(t,b): return struct.pack(">I",len(b))+t+b+struct.pack(">I",zlib.crc32(t+b))
    if color is None:
        rand = random.Random(123456)
        pixels = b"".join(b"\0"+rand.randbytes(w*3) for _ in range(h))
    else:
        pixels = (b"\0"+bytes(color)*w)*h
    data = b"\x89PNG\r\n\x1a\n"+chunk(b"IHDR",struct.pack(">IIBBBBB",w,h,8,2,0,0,0))+chunk(b"IDAT",zlib.compress(pixels,3))+chunk(b"IEND",b"")
    path.write_bytes(data)
with tempfile.TemporaryDirectory(prefix="forge-image-worker-") as td:
    root=pathlib.Path(td,"repo"); root.mkdir()
    # A random ~10MB file makes synchronous decode/resize expensive. Other files
    # have distinct dimensions; the final selected one must win.
    write_png(root/"a-large.png",1600,1600)
    write_png(root/"b.png",800,480,(220,20,35))
    write_png(root/"c.png",64,64,(20,130,210))
    (root/"d.txt").write_text("TEXT-FINAL-SENTINEL\n")
    (root/"e-broken.png").write_bytes(b"\x89PNG\r\n\x1a\ninvalid")
    write_png(root/"f-refresh.png",80,80,(210,50,100))
    sock=f"forge-img-worker-{os.getpid()}"
    rawlog=pathlib.Path(td,"raw.log")
    env={**os.environ,"FORGE_HOME":str(pathlib.Path(td,"forge")),
         "DISPLAY":"","WAYLAND_DISPLAY":"","FORGE_DESKTOP":"files",
         "FORGE_ICONS":"builtin", "FORGE_IMAGE_PROTOCOL":"iterm2-tmux" if a.native else "halfblocks"}
    def tm(*args):
        p=sp.run(["tmux","-L",sock,*args],env=env,text=True,capture_output=True)
        if p.returncode: raise AssertionError((args,p.stderr))
        return p.stdout
    def screen(): return tm("capture-pane","-p","-t","ui")
    def wait_for(token, timeout=8):
        start=time.monotonic(); deadline=start+timeout
        while time.monotonic()<deadline:
            s=screen()
            if token in s: return (time.monotonic()-start)*1000
            time.sleep(.012)
        raise AssertionError(f"missing {token!r}:\n{screen()}")
    def click_coords(name):
        rows=screen().splitlines()
        y=next(i for i,row in enumerate(rows) if name in row)
        x=rows[y].index(name)+2
        return (x+1,y+1)
    def click(name):
        x,y=click_coords(name)
        tm("send-keys","-l","-t","ui",f"\x1b[<0;{x};{y}M\x1b[<0;{x};{y}m")
    def data(): return rawlog.read_bytes() if rawlog.exists() else b""
    def count_native(raw): return raw.count(b"]1337;File=inline=1")
    try:
        tm("-f","/dev/null","new-session","-d","-s","ui","-x","114","-y","30","-c",str(root),binary)
        tm("set-option","-g","allow-passthrough","on")
        tm("pipe-pane","-o","-t","ui","cat > "+shlex.quote(str(rawlog)))
        wait_for("a-large.png")
        # Establish text baseline and exact click targets before timing.
        click("d.txt"); wait_for("TEXT-FINAL-SENTINEL")
        for index in range(3):
            start=time.monotonic()
            click("a-large.png")
            # Check response with text selection, one deliberate in-flight image.
            # Native workers may begin decoding after 35 ms.
            time.sleep(.065)
            click("b.png"); click("c.png")
            completion=wait_for("64 × 64")
            elapsed=(time.monotonic()-start)*1000
            print(f"trial={index+1} native={a.native} last-C {elapsed:.1f}ms (from A click; final wait {completion:.1f}ms)")
            click("d.txt"); wait_for("TEXT-FINAL-SENTINEL")
        start=time.monotonic()
        click("a-large.png"); time.sleep(.065); click("d.txt")
        wait_for("TEXT-FINAL-SENTINEL")
        print(f"input-to-text during large preview {(time.monotonic()-start)*1000:.1f}ms")
        if a.baseline:
            print("PASS baseline measured")
        else:
            click("a-large.png"); wait_for("1600 × 1600",12)
            print("PASS large preview")
            click("c.png"); wait_for("64 × 64")
            tm("resize-window","-t","ui","-x","90","-y","22")
            wait_for("64 × 64")
            print("PASS resized preview")
            if a.native:
                time.sleep(.4)
                previous=count_native(data())
                assert previous>=1, "no native OSC in PTY log"
                tm("send-keys","-t","ui","F4")
                time.sleep(.2)
                assert count_native(data())==previous, "native payload emitted over keybindings modal"
                tm("send-keys","-t","ui","Escape")
                wait_for("64 × 64")
                time.sleep(.3)
                assert count_native(data())>previous, "native image did not restore after modal"
                print(f"PASS modal suppresses native OSC and closing restores it; prior count={previous}")
            click("d.txt"); wait_for("TEXT-FINAL-SENTINEL")
            count=count_native(data()); time.sleep(.25)
            assert count_native(data())==count, "stale native payload after leaving image"
            click("e-broken.png"); wait_for("Invalid image header")
            click("f-refresh.png"); wait_for("80 × 80")
            old_size=(root/"f-refresh.png").stat().st_size
            before=data() if a.native else tm("capture-pane","-p","-e","-t","ui")
            time.sleep(.08)
            write_png(root/"f-refresh.png",80,80,(100,50,210))
            assert (root/"f-refresh.png").stat().st_size==old_size
            # Watcher refresh can be brief: collect native output evidence when
            # supported; halfblock color changed via capture-pane -e.
            deadline=time.monotonic()+6
            while time.monotonic()<deadline:
                cur=data() if a.native else tm("capture-pane","-p","-e","-t","ui")
                if (count_native(cur)>count_native(before) if a.native else "80 × 80" in cur and cur!=before): break
                time.sleep(.04)
            else: raise AssertionError("no refresh of same-size image content")
            print("PASS invalid preview, text transition, same-size refresh")
            if a.native:
                print("PASS native OSC output and no late OSC after text selection")
        print("PASS image preview smoke")
    finally:
        sp.run(["tmux","-L",sock,"kill-server"],env=env,capture_output=True)
