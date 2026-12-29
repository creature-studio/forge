#!/usr/bin/env python3
"""Real PTY Group chat smoke; temporary repository and runtime only."""
import json, os, re, subprocess as sp, tempfile, time
from pathlib import Path
helper = Path(__file__).with_name("smoke-blame.py").resolve()
scope = {"__file__": str(helper)}
exec(compile(helper.read_text().split("\nwith tempfile.TemporaryDirectory",1)[0], str(helper),"exec"),scope)
Terminal=scope["Terminal"]
binary=scope["BINARY"]

# Optional PNGs are rasterized from the actual ANSI color/cell stream captured
# by this PTY test. No drawing model or mocked screen is used; the regular
# UTF-8 dump remains the authoritative interaction proof. Pillow is optional.
class ColorCaptureTerminal(Terminal):
    default_fg=(220,230,225)
    default_bg=(18,22,25)
    colors16=[(0,0,0),(170,0,0),(0,170,0),(170,85,0),(0,0,170),(170,0,170),(0,170,170),(170,170,170),
              (85,85,85),(255,85,85),(85,255,85),(255,255,85),(85,85,255),(255,85,255),(85,255,255),(255,255,255)]
    def __init__(self,*args):
        super().__init__(*args)
        self.styled_pending=""
        self.fg,self.bg,self.bold,self.reverse=self.default_fg,self.default_bg,False,False
        self.reset_style_grid()
    def reset_style_grid(self):
        self.styles=[[(self.default_fg,self.default_bg,False)]*self.width for _ in range(self.height)]
    def style(self):
        return (self.bg,self.fg,self.bold) if self.reverse else (self.fg,self.bg,self.bold)
    def indexed(self,n):
        n=max(0,min(n,255))
        if n<16:return self.colors16[n]
        if n<232:
            n-=16
            levels=(0,95,135,175,215,255)
            return levels[n//36],levels[(n//6)%6],levels[n%6]
        return (8+(n-232)*10,)*3
    def sgr(self,params):
        v=[int(x or "0") for x in params.split(";")] if params else [0]
        i=0
        while i<len(v):
            n=v[i];i+=1
            if n==0:self.fg,self.bg,self.bold,self.reverse=self.default_fg,self.default_bg,False,False
            elif n==1:self.bold=True
            elif n==22:self.bold=False
            elif n==7:self.reverse=True
            elif n==27:self.reverse=False
            elif 30<=n<=37:self.fg=self.indexed(n-30)
            elif 40<=n<=47:self.bg=self.indexed(n-40)
            elif 90<=n<=97:self.fg=self.indexed(n-90+8)
            elif 100<=n<=107:self.bg=self.indexed(n-100+8)
            elif n==39:self.fg=self.default_fg
            elif n==49:self.bg=self.default_bg
            elif n in (38,48) and i<len(v):
                mode=v[i];i+=1;color=None
                if mode==2 and i+2<len(v):
                    color=tuple(max(0,min(x,255)) for x in v[i:i+3]);i+=3
                elif mode==5 and i<len(v):color=self.indexed(v[i]);i+=1
                if color is not None:
                    if n==38:self.fg=color
                    else:self.bg=color
    def feed(self,data):
        # The common terminal helper handles cursor addressing and erasure.
        # Preserve SGR values for those same painted cells without changing
        # its tested text-screen semantics.
        import unicodedata
        self.styled_pending+=data
        while self.styled_pending:
            s=self.styled_pending
            if s.startswith("\x1b["):
                match=re.match(r"\x1b\[([0-?]*)([ -/]*)([@-~])",s)
                if not match:return
                token=match.group(0);params,_,final=match.groups()
                self.styled_pending=s[len(token):]
                if final=="m" and all(c.isdigit() or c==";" for c in params):
                    self.sgr(params)
                elif final=="J" and params in ("2","3"):
                    self.styles=[[self.style()]*self.width for _ in range(self.height)]
                elif final=="K" and 0<=self.y<self.height:
                    mode=int(params or "0")
                    a,b=(0,self.x+1) if mode==1 else (0,self.width) if mode==2 else (self.x,self.width)
                    self.styles[self.y][a:b]=[self.style()]*(b-a)
                super().feed(token);continue
            if s.startswith("\x1b]"):
                end=re.search(r"\x07|\x1b\\",s)
                if not end:return
                token=s[:end.end()];self.styled_pending=s[end.end():]
                super().feed(token);continue
            if s.startswith("\x1b"):
                if len(s)<2:return
                self.styled_pending=s[2:];super().feed(s[:2]);continue
            ch=s[0];self.styled_pending=s[1:]
            x,y=self.x,self.y
            if not unicodedata.category(ch).startswith("C") and not unicodedata.combining(ch) and x<self.width and y<self.height:
                w=2 if unicodedata.east_asian_width(ch) in "WF" else 1
                for c in range(x,min(self.width,x+w)):self.styles[y][c]=self.style()
            super().feed(ch)
    def save_png(self,path):
        try:from PIL import Image,ImageDraw,ImageFont
        except ImportError:return
        import unicodedata
        def font(pattern,size):
            filename=sp.check_output(["fc-match","-f","%{file}",pattern],text=True).strip()
            return ImageFont.truetype(filename,size)
        mono=font("monospace",14);bold=font("monospace:style=Bold",14);cjk=font(":lang=zh-cn",14)
        cw,ch=9,18
        img=Image.new("RGB",(self.width*cw,self.height*ch),self.default_bg)
        draw=ImageDraw.Draw(img)
        for y,rows in enumerate(self.styles):
            for x,(_,bg,_) in enumerate(rows):
                draw.rectangle((x*cw,y*ch,(x+1)*cw-1,(y+1)*ch-1),fill=bg)
        for y,rows in enumerate(self.rows):
            for x,g in enumerate(rows):
                if not g or g==" ":continue
                fg,_,strong=self.styles[y][x]
                face=cjk if unicodedata.east_asian_width(g[0]) in "WF" else bold if strong else mono
                draw.text((x*cw,y*ch+1),g,font=face,fill=fg,anchor="lt")
        img.save(path)

with tempfile.TemporaryDirectory(prefix="forge-group-chat-", ignore_cleanup_errors=True) as tmp:
    root=Path(tmp,"repo");root.mkdir()
    home=Path(tmp,"forge");home.mkdir()
    bindir=Path(tmp,"bin");bindir.mkdir()
    agent=bindir/"codex"
    agent.write_text("""#!/usr/bin/env python3
import os, sys, json
if sys.argv[1:2] == ["app-server"]:
    for line in sys.stdin:
        request=json.loads(line)
        if request.get("method")=="initialize":
            print(json.dumps({"id":request["id"],"result":{}}),flush=True)
        elif request.get("method")=="config/read":
            print(json.dumps({"id":request["id"],"result":{"config":{"developer_instructions":None}}}),flush=True)
    sys.exit(0)
print("FIXTURE_GROUP_AGENT_READY",flush=True)
os.execv("/bin/bash",["/bin/bash","--noprofile","--norc","-i"])
""")
    agent.chmod(0o755)
    (home/"config.toml").write_text('terminal_persistence = "agents"\nconfirm_exit = false\n')
    sp.run(["git","init","-qb","main"],cwd=root,check=True)
    (root/"file.txt").write_text("fixture\n")
    user_home=Path(tmp,"user");user_home.mkdir()
    env={**os.environ,"HOME":str(user_home),"CODEX_HOME":str(user_home/".codex"),"FORGE_HOME":str(home),"PATH":str(bindir)+os.pathsep+str(binary.parent)+os.pathsep+os.environ["PATH"],"FORGE_ICONS":"builtin","DISPLAY":"","WAYLAND_DISPLAY":""}
    term=(ColorCaptureTerminal if os.environ.get("FORGE_GROUP_CHAT_PNG")=="1" else Terminal)(root,env)
    import fcntl, termios, struct, signal, unicodedata
    def resize(w,h):
        term.width,term.height=w,h
        term.rows=[[" "]*w for _ in range(h)]
        term.x=term.y=0
        if isinstance(term,ColorCaptureTerminal):term.reset_style_grid()
        fcntl.ioctl(term.master,termios.TIOCSWINSZ,struct.pack("HHHH",h,w,0,0))
        os.kill(term.pid,signal.SIGWINCH)
        time.sleep(.3)
    resize(120,38)
    def wait(pred,label):
        deadline=time.monotonic()+12
        while time.monotonic()<deadline:
            s=term.capture()
            if pred(s): return s
            time.sleep(.1)
        raise AssertionError(f"Missing {label}:\n{term.capture()}")
    def hit(label, sidebar=False, button=0):
        s=wait(lambda s:any(label in (r[:28] if sidebar else r) for r in s.splitlines()),label)
        for y,row in enumerate(s.splitlines()):
            if label in (row[:28] if sidebar else row):
                # Mouse coordinates are terminal cells, not string codepoints.
                x=sum(2 if unicodedata.east_asian_width(c) in "WF" else 0 if unicodedata.combining(c) else 1 for c in row[:row.index(label)])+1
                term.send(f"\x1b[<{button};{x+1};{y+1}M".encode())
                term.send(f"\x1b[<{button};{x+1};{y+1}m".encode())
                return
        raise AssertionError(label)
    def messages():
        paths=list(root.glob(".forge/contexts/*/log.jsonl"))
        assert len(paths)==1,paths
        return [json.loads(x) for x in paths[0].read_text().splitlines() if x]
    try:
        term.send(b"\x1b[1;4C")
        wait(lambda s:"AGENT SESSIONS" in s,"Agent desktop")
        hit("+ Group", True)
        wait(lambda s:"New group" in s,"group creation")
        term.send(b"Team\r")
        hit("Team",True)
        wait(lambda s:"Team   ·   Group chat" in s and ("No connected Agents" in s or "Members unavailable" in s),"empty group chat")
        term.send("hello 群聊".encode()+b"\r")
        wait(lambda s:"You" in s and "hello 群聊" in s,"normal chat send")
        log=messages();assert len(log)==1 and log[0]["text"]=="hello 群聊" and not log[0].get("wake") and not log[0].get("to"),log
        print("PASS: real human message via chat composer; no wake")
        term.send(b"@unknown")
        wait(lambda s:"No matching Agent" in s and "@unknown" in s,"empty mention candidates")
        term.send(b"\r")
        assert len(messages())==1 # Enter on an empty popup never sends.
        term.send(b"\x1b")
        wait(lambda s:"Group chat" in s and "No matching Agent" not in s,"Escape dismisses popup only")
        term.send(b"\x15")
        # Start two real persistent fixture sessions; the Agent binary itself
        # is a safe deterministic shell, no external model/account invoked.
        for count in (1,2):
            hit("Team",True,button=2)
            hit("New agent in group")
            hit("Agent · Codex")
            wait(lambda s:"FIXTURE_GROUP_AGENT_READY" in s,"Agent terminal")
            time.sleep(.5)
            hit("Team",True)
            if "Group chat" not in term.capture():
                time.sleep(.6)
                hit("Team",True)
            wait(lambda s:f"{count} connected" in s,f"{count} live members")
        # @ appears for CJK adjacency immediately, no Tab required to reveal.
        term.send("请@".encode())
        initial=wait(lambda s:"Mention an Agent" in s and "› @" in s,"automatic mention popup")
        initial_target=re.search(r"› @([^\s]+)",initial).group(1)
        term.send(b"\x1b[B")
        selected=wait(lambda s:(m:=re.search(r"› @([^\s]+)",s)) and m.group(1)!=initial_target,"keyboard candidate selection")
        handle=re.search(r"› @([^\s]+)",selected).group(1)
        term.send(b"\r") # Select from popup, do not send.
        wait(lambda s:"请@"+handle in s and "Mention an Agent" not in s,"mention inserted, popup dismissed")
        assert len(messages())==1
        term.send(b" inspect\r")
        wait(lambda s:"inspect" in s and "You" in s,"targeted message")
        log=messages()
        assert len(log)==2 and log[1]["wake"] and len(log[1]["to"])==1 and handle.lower() in log[1]["text"].lower(),log
        # Candidate mouse picking uses the exact painted row; still not a send.
        term.send(b"@")
        mouse_screen=wait(lambda s:"Mention an Agent" in s and "› @" in s,"mouse candidates")
        mouse_target=re.search(r"› @([^\s]+)",mouse_screen).group(1)
        hit("› @"+mouse_target)
        wait(lambda s:"Mention an Agent" not in s,"mouse selection")
        assert len(messages())==2
        term.send(b"\x15")
        # CSI-u is the terminal's explicit modified Enter key encoding.
        term.send(b"common target\x1b[13;2u"+"第二行".encode())
        wait(lambda s:"common target" in s and "第二行" in s,"multi-line composer")
        term.send(b"\x1b[A\x1b[H"+"请".encode()+b"\x1b[1;5F")
        wait(lambda s:"请common target" in s and "第二行" in s,"vertical cursor insertion")
        term.send(b"\x07")
        wait(lambda s:"common target" in s and "Goal" in s,"goal send")
        log=messages()
        assert len(log)==3 and log[2]["tag"]=="goal" and log[2]["wake"] and len(log[2]["to"])==2,log
        assert log[2]["text"]=="请common target\n第二行",log
        print("PASS: auto @, keyboard/Enter and mouse select only; Chinese multi-line goal sent to both real runtime identities")
        term.send(b"draft preserved")
        wait(lambda s:"draft preserved" in s,"draft composer")
        term.send(b"\x1b1") # Alt+1 restores the terminal, not the Group.
        wait(lambda s:"FIXTURE_GROUP_AGENT_READY" in s and "Group chat" not in s,"PTY restored")
        term.send(("sleep 2; "+str(binary)+" group send 'AGENT-FROM-PTY'\r").encode())
        hit("Team",True)
        # The post is appended after returning to the Group; no user action
        # should be required for the visible chat to refresh.
        result=wait(lambda s:"AGENT-FROM-PTY" in s and "draft preserved" in s,"background Agent post refresh and retained human draft")
        print("PASS: independent PTY and shared Group log; draft retained")
        print("GROUP CHAT SCREEN:\n"+result)
        if os.environ.get("FORGE_GROUP_CHAT_CAPTURE"):
            Path(os.environ["FORGE_GROUP_CHAT_CAPTURE"]).write_text(result+"\n")
        log=messages();assert len(log)==4 and log[-1]["text"]=="AGENT-FROM-PTY" and log[-1]["from"]!=log[0]["from"],log
        # A long real Agent post must not consume the complete viewport.
        term.send(b"\x1b1")
        cmd=("for i in $(seq -w 1 36); do printf 'TRACE-LINE-%s: diagnostic detail 中文\\n' \"$i\"; done | "+str(binary)+" group send\r")
        term.send(cmd.encode())
        hit("Team",True)
        folded=wait(lambda s:"Show all" in s and "TRACE-LINE-01" in s,"long output folded")
        assert "TRACE-LINE-36" not in folded,folded
        assert "TRACE-LINE-36" in messages()[-1]["text"],messages()[-1]
        hit("Show all")
        expanded=wait(lambda s:"Collapse" in s and "TRACE-LINE-01" in s,"long output expanded")
        hit("TRACE-LINE-01")
        wait(lambda s:"Copy ^C" in s and "Quote ^R" in s,"message actions")
        term.send(b"\x1b")
        wait(lambda s:"Quote ^R" not in s and "draft preserved" in s,"clear selection")
        y,line=next((i,r) for i,r in enumerate(expanded.splitlines(),1) if "TRACE-LINE-01" in r)
        x=line.index("TRACE-LINE-01")+1
        term.send(f"\x1b[<0;{x};{y}M\x1b[<32;{x+4};{y}M\x1b[<0;{x+4};{y}m".encode())
        # With no desktop clipboard the PTY receives an OSC 52 payload.
        output=[]
        feed=term.feed
        def capture_copy(chunk):
            output.append(chunk)
            feed(chunk)
        term.feed=capture_copy
        term.send(b"\x03")
        wait(lambda s:"Copy sent to terminal" in s,"Ctrl+C copied the selection")
        term.feed=feed
        assert re.search(r"\x1b\]52;[^;]*;VFJBQ0U=", "".join(output)), output
        hit("Quote ^R")
        quoted=wait(lambda s:"Quote #5" in s and "draft preserved" in s,"quote dragged text")
        preview=next(row for row in quoted.splitlines() if "Quote #5" in row)
        assert "· TRACE " in preview and " × " in preview and "> TRACE" not in quoted,quoted
        assert quoted.index("Quote #5") < quoted.index("draft preserved"),quoted
        if os.environ.get("FORGE_GROUP_CHAT_CAPTURE"):
            path=Path(os.environ["FORGE_GROUP_CHAT_CAPTURE"])
            capture_path=path.with_name(path.stem+"-quote"+path.suffix)
            capture_path.write_text(quoted+"\n")
            if isinstance(term,ColorCaptureTerminal):term.save_png(capture_path.with_suffix(".png"))
        hit(" × ")
        wait(lambda s:"Quote #5" not in s and "draft preserved" in s,"remove quote without editing draft")
        assert len(messages())==5
        print("PASS: expanded selection, Esc, preview outside the draft and removal")
        term.send(b"\x1b[6~\x1b[6~")
        wait(lambda s:"TRACE-LINE-36" in s and "Collapse" in s,"expanded complete output scrolls")
        hit("Collapse")
        wait(lambda s:"Show all" in s and "TRACE-LINE-36" not in s,"long output collapsed again")
        print("PASS: long Agent output defaults folded, click expands complete stored body, collapse preserves record")
        # Capture the actual wide and compact layouts with a visible popup,
        # not a design mock or a programmatically constructed example screen.
        term.send(b"\x15")
        term.send(b"\x1b[200~"+ "请帮我确认日志里的测试结果。\n请@".encode()+b"\x1b[201~")
        for w,h,tag in ((200,46,"wide"),(84,24,"narrow")):
            resize(w,h)
            capture=wait(lambda s:"Group chat" in s and "Mention an Agent" in s and "请帮我确认" in s,f"{tag} Group chat capture")
            # The composer/action bar must track the pane, not a fixed 92-cell
            # centered column. Check actual terminal cells at each resize.
            action_line=next(line for line in capture.splitlines() if "Goal to all" in line and "Send" in line)
            assert w-action_line.rfind("Send") <= 12, (tag, action_line)
            composer_line=next(line for line in capture.splitlines() if "请帮我确认" in line and "▏" in line)
            separator=composer_line.index("│")
            assert 0 < composer_line.index("▏", separator)-separator <= 4, (tag, composer_line)
            print(f"PASS: {tag} layout spans pane, composer margin and send anchor follow resize")
            if os.environ.get("FORGE_GROUP_CHAT_CAPTURE"):
                path=Path(os.environ["FORGE_GROUP_CHAT_CAPTURE"])
                capture_path=path.with_name(path.stem+"-"+tag+path.suffix)
                capture_path.write_text(capture+"\n")
                if isinstance(term,ColorCaptureTerminal):term.save_png(capture_path.with_suffix(".png"))
            print(f"GROUP CHAT {tag.upper()} {w}x{h}:\n"+capture)
        resize(120,38)
        term.send(b"\x1b") # Close popup; do not leave the composer.
        term.send(b"\x15")
        # Generate rows via actual Agent CLI, then inspect real scrolling.
        term.send(b"\x1b1")
        for i in range(20):
            term.send((str(binary)+f" group send 'MESSAGE-{i:02}'\r").encode())
        hit("Team",True)
        wait(lambda s:"Browsing history" in s and "TRACE-LINE-01" in s,"old history anchor retained after incoming messages")
        assert messages()[-1]["text"]=="MESSAGE-19",messages()[-1]
        term.send(b"\x1b[6~"*5)
        wait(lambda s:"MESSAGE-19" in s,"new messages reachable after PageDown")
        term.send(b"\x1b[5~"*5)
        wait(lambda s:"Browsing history" in s and "hello 群聊" in s,"history scrolling")
        term.send(b"\x1b[6~"*5)
        wait(lambda s:"MESSAGE-19" in s,"latest after PageDown")
        print("PASS: scroll history and jump to latest")
        # The history indicator used to steal a row from the composer. Check
        # the actual painted draft coordinates, not just that text survives.
        term.send(b"FIXED-DRAFT")
        latest=wait(lambda s:"FIXED-DRAFT" in s and "Browsing history" not in s,"composer at live edge")
        def draft_rows(screen):
            return tuple(i for i,line in enumerate(screen.splitlines())
                         if "FIXED-DRAFT" in line or "SECOND-DRAFT" in line)
        original=draft_rows(latest)
        assert len(original)==1,original
        for _ in range(3):
            term.send(b"\x1b[<64;45;12M") # SGR mouse wheel up over history.
            browsing=wait(lambda s:"Browsing history" in s and "FIXED-DRAFT" in s,"wheel scroll history")
            assert draft_rows(browsing)==original,(original,draft_rows(browsing))
            term.send(b"\x1b[<65;45;12M") # Mouse wheel down returns live.
            latest=wait(lambda s:"Browsing history" not in s and "FIXED-DRAFT" in s,"wheel scroll live")
            assert draft_rows(latest)==original,(original,draft_rows(latest))
        term.send(b"\x1b[13;2uSECOND-DRAFT")
        latest=wait(lambda s:"SECOND-DRAFT" in s,"multiline draft grows")
        multiline=draft_rows(latest)
        assert len(multiline)==2 and multiline[-1]==original[-1],(original,multiline)
        term.send(b"\x1b[5~")
        browsing=wait(lambda s:"Browsing history" in s and "SECOND-DRAFT" in s,"keyboard scroll multiline draft")
        assert draft_rows(browsing)==multiline,(multiline,draft_rows(browsing))
        term.send(b"\x1b[6~"*5)
        latest=wait(lambda s:"Browsing history" not in s and "SECOND-DRAFT" in s,"keyboard live multiline draft")
        assert draft_rows(latest)==multiline,(multiline,draft_rows(latest))
        print(f"PASS: composer rows fixed through three mouse wheel round trips and multiline keyboard scroll: {original}, {multiline}")
        source=messages()[-1]
        hit("MESSAGE-19")
        term.send(b"\x12")
        quote_label=f"Quote #{source['seq']}"
        wait(lambda s:quote_label in s and "SECOND-DRAFT" in s,"quote shortcut")
        term.send(b"\r")
        wait(lambda s:"Write a message" in s and "You · "+quote_label in s,"quote sent")
        sent=messages()[-1]
        assert sent["re"]==source["seq"] and sent["text"]=="FIXED-DRAFT\nSECOND-DRAFT",sent
        assert not sent.get("wake") and not sent.get("to"),sent
        print("PASS: only the source ID and typed reply were sent, no extra recipients")
        # A user broadcast is an ordinary addressed post, not a new Goal.
        before=len(messages())
        term.send(b"@all")
        wait(lambda s:"Mention" in s and "› @all" in s,"broadcast candidate")
        term.send(b"\r")
        wait(lambda s:"Mention · @all" not in s and "@all" in s,"broadcast selection")
        assert len(messages())==before
        term.send(b"independent review\r")
        wait(lambda s:"independent review" in s and "Write a message" in s,"broadcast send")
        all_post=messages()[-1]
        expected={t["id"] for t in log[2]["to"]}
        assert len(messages())==before+1 and all_post["kind"]=="post" and all_post.get("wake"),all_post
        assert all_post.get("tag")=="coordinate" and {t["id"] for t in all_post["to"]}==expected,all_post
        assert len(all_post["to"])==2 and all_post["text"]=="@all independent review",all_post
        wait(lambda s:"0/2 responses" in s and "Awaiting" in s,"broadcast coordination progress")
        print("PASS: @all freezes recipients, starts coordination and shows progress without changing Goal")
        # Use both real fixture PTYs to exercise existing directed handoff.
        # The deterministic shells stand in for model-authored commands;
        # this verifies routing/linking, not autonomous model judgment.
        a=log[3]["from"]
        b=next(iter(expected-{a}))
        term.send(b"\x1b1")
        wait(lambda s:"Group chat" not in s and "bash-" in s,"analysis fixture")
        term.send((str(binary)+f" group send 'ANALYSIS-FINDING' --to {b} --ref file.txt\r").encode())
        hit("Team",True)
        wait(lambda s:"ANALYSIS-FINDING" in s,"analysis handoff")
        analysis=messages()[-1]
        assert analysis["from"]==a and analysis["kind"]=="ask" and {t["id"] for t in analysis["to"]}=={b},analysis
        assert analysis.get("wake") and analysis["refs"]==["file.txt"],analysis
        term.send(b"\x1b2")
        wait(lambda s:"Group chat" not in s and "bash-" in s,"implementation fixture")
        term.send((str(binary)+f" group send 'IMPLEMENTATION-RESULT' --reply {analysis['seq']} --ref file.txt\r").encode())
        hit("Team",True)
        wait(lambda s:"IMPLEMENTATION-RESULT" in s,"implementation returned")
        result=messages()[-1]
        assert result["from"]==b and result["kind"]=="reply" and result["re"]==analysis["seq"],result
        assert result.get("wake") and {t["id"] for t in result["to"]}=={a},result
        term.send(b"\x1b1")
        wait(lambda s:"Group chat" not in s and "bash-" in s,"review fixture")
        term.send((str(binary)+f" group send 'REVIEW-RESULT' --reply {result['seq']}\r").encode())
        hit("Team",True)
        wait(lambda s:"REVIEW-RESULT" in s,"review returned")
        review=messages()[-1]
        assert review["from"]==a and review["re"]==result["seq"] and not review.get("wake"),review
        print("PASS: real fixture PTYs analysis -> implementation -> review, only intended peer wake requests")
        # The same ordinary message surface receives a quiet header marker
        # only when the actual Agent CLI writes an explicit intent tag.
        term.send(b"\x1b1")
        wait(lambda s:"Group chat" not in s and "bash-" in s,"intent fixture")
        term.send((str(binary)+" group send 'ORDINARY-PLAN 中文'\r").encode())
        hit("Team",True)
        ordinary=wait(lambda s:"ORDINARY-PLAN 中文" in s,"ordinary plan visible")
        assert " · Intent" not in ordinary,ordinary
        term.send(b"\x1b1")
        wait(lambda s:"Group chat" not in s and "bash-" in s,"tagged intent fixture")
        term.send((str(binary)+" group send 'TAGGED-PLAN 中文' --intent --ref '#"+str(all_post["seq"])+"'\r").encode())
        hit("Team",True)
        wait(lambda s:"TAGGED-PLAN 中文" in s and " · Intent" in s,"tagged message visible")
        tagged=messages()[-1]
        assert tagged["text"]=="TAGGED-PLAN 中文" and tagged["kind"]=="post" and tagged["tag"]=="intent" and not tagged.get("wake"),tagged
        for w,h in ((200,46),(84,24)):
            resize(w,h)
            screen=wait(lambda s:"TAGGED-PLAN 中文" in s and " · Intent" in s,"intent at resized pane")
            lines=screen.splitlines()
            line=next(i for i,r in enumerate(lines) if "TAGGED-PLAN 中文" in r)
            assert " · Intent" in lines[line-1],screen
            print("INTENT HEADER/BODY:\n"+lines[line-1]+"\n"+lines[line])
            print(f"PASS: dim intent header on ordinary tagged message at {w}x{h}")
        resize(120,38)

    finally:
        term.close()
        # Terminate only IDs from this dedicated temporary runtime and repo.
        listed=sp.run([str(binary),"session","list"],cwd=root,env=env,capture_output=True,text=True,timeout=5)
        if listed.returncode==0:
            for item in json.loads(listed.stdout):
                assert item["workspace"]==str(root),item
                sp.run([str(binary),"runtime","terminate",item["id"]],cwd=root,env=env,capture_output=True,timeout=5,check=True)
        sp.run([str(binary),"runtime","stop"],cwd=root,env=env,capture_output=True,timeout=5,check=True)
