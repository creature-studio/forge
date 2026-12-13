#!/usr/bin/env python3
"""Candidate terminal observer using cursor+visible rows. Advisory; no input or network."""
import argparse
import collections
import json
import math
from pathlib import Path
import re
import subprocess
import sys
import time

import forge_terminal_state as v1

SCHEMA = 2
CLASSES = ("idle", "working", "blocked", "unknown")
FEATURES = ("bias","cursor_empty_composer","cursor_near_draft","visible_cursor","live_footer",
            "active_text","spinner","render_motion","native_dialog_title","approval_choice_pair",
            "login_view","dialog_footer","dialog_signals","activity_footer","historic_prompt_only",
            "unknown_active_area")
PROMPT = re.compile(r"^(\s*)([›❯>])(?:\s+(.*))?$")
PLACEHOLDER = re.compile(r"^(?:ask codex(?: to(?: do(?: anything)?)?)?|ask anything|type a message|send (?:a )?message)[.… ]*$|^(?:输入消息|输入你的问题)$",re.I)
DIALOG = re.compile(r"^(?:requesting permission(?: for)?|run this command\?|approve this action\?|trust this folder\?|confirm(?: executing| dangerous operation)|允许执行|运行此命令|是否(?:允许|运行)|访问权限)",re.I)
LOGIN = re.compile(r"^(?:sign in to continue|login required|authenticate to continue|enter device code|you are currently not signed in|请先登录|需要登录|请输入设备|请登录)",re.I)
DIALOG_FOOTER = re.compile(r"(?:navigate\s*[·|/]|enter\s+(?:select|confirm)|press y/n|等待(?:审批|授权|用户))",re.I)
ACTIVITY_FOOTER = re.compile(r"(?:esc|ctrl\+c)\s+to\s+(?:cancel|interrupt|stop)|(?:stop generation|按 Esc 停止)",re.I)
SHELL_PROMPT = re.compile(r"^([^\s]+@[^:]+:|PS [A-Z]:|[$#]\s+)")
CODEX_DECORATION = re.compile(r"^[⠀-⣿\s]{8,}$")
OPENCODE_FRAME = re.compile(r"^(\s*)┃")
OPENCODE_PLACEHOLDER = re.compile(r"^ask anything(?:…|\.{2,3})(?:\s|$)",re.I)

def clipped_rows(snap):
    source = snap["lines"]
    end = next((i+1 for i in range(len(source)-1,-1,-1) if source[i].strip()),0)
    return tuple(s.strip()[:360] for s in source[max(0,end-12):end])

def adapt_profile(snap, profile):
    """Normalize native input widgets; never assign an outcome on its own."""
    original = snap["lines"]
    if profile == "agent:codex":
        # A startup logo uses the same Braille block as real spinner glyphs,
        # but spans several cells and has no activity label on the same row.
        lines = ["" if CODEX_DECORATION.fullmatch(s) and len(s.strip()) >= 8 else s for s in original]
        return {**snap, "lines":lines}
    meta = snap.get("terminal",{})
    caret = meta.get("cursor")
    if profile != "agent:opencode" or not meta.get("alternate_screen") or meta.get("cursor_hidden",True):
        return snap
    if not isinstance(caret,(tuple,list)) or len(caret)!=2 or not all(type(v) is int for v in caret):
        return snap
    row,col=caret
    if not 0 <= row < len(original):return snap
    local=OPENCODE_FRAME.match(original[row])
    if not local:return snap
    indent=len(local[1])
    start=indent+3
    if not start<=col<meta.get("cols",400):return snap
    def border_matches(line):
        match=OPENCODE_FRAME.match(line)
        return bool(match and len(match[1])==indent)
    above=any(border_matches(line) for line in original[max(0,row-2):row])
    below=any(border_matches(line) for line in original[row+1:row+4])
    footer=any(re.search(r"(?:ctrl\+p\s+commands|shift\+tab\s+agents|[╹┗][▀━─]{5,})",line,re.I)
               for line in original[row+1:row+8])
    if not (above and below and footer):
        return snap
    content=original[row][start:].strip()
    if not content:
        return snap  # don't guess when the placeholder itself isn't drawn
    is_placeholder=bool(OPENCODE_PLACEHOLDER.search(content)) and col<=start+1
    lines=original[:]
    lines[row]=(" "*indent)+"› "+("Ask anything…" if is_placeholder else content)
    return {**snap,"lines":lines,"terminal":{**meta,"cursor":[row,col-1]}}

def features(snap, previous=None, *, profile=None):
    snap = adapt_profile(snap, profile) if profile else snap
    raw = snap["lines"]
    meta = snap.get("terminal", {})
    caret = meta.get("cursor") if isinstance(meta, dict) else None
    valid = (isinstance(caret,(tuple,list)) and len(caret)==2 and all(type(n) is int for n in caret)
             and 0 <= caret[0] < len(raw) and 0 <= caret[1] < meta.get("cols",400)
             and not meta.get("cursor_hidden", True))
    row, col = caret if valid else (-1,-1)
    here = PROMPT.fullmatch(raw[row][:600]) if valid else None
    is_draft = bool(here and (here[3] or "") and not PLACEHOLDER.fullmatch(here[3]) and not v1.CHOICES.search(raw[row]))
    nearby_prompt = bool(valid and row > 0 and not here and PROMPT.fullmatch(raw[row-1][:600]) and raw[row].strip())
    # A drawable foreground caret co-located with a recognized composer is
    # required for the idle hint. A similar-looking line elsewhere is not.
    empty = bool(here and not is_draft and not v1.CHOICES.search(raw[row]) and
                 len(here[1]) <= col <= len(here[1])+4 and not nearby_prompt)
    tail = clipped_rows(snap)
    last = [x for x in tail if x and not re.fullmatch(r"[─━—=\- ]{4,}",x)]
    focus = [x for x in last[-9:] if not SHELL_PROMPT.search(x)]
    earlier = tuple(previous) if previous is not None else ()
    motion = 0.
    if earlier and earlier != tail:
        common=collections.Counter(earlier)&collections.Counter(tail)
        motion=min(1.,max(0,len(tail)-sum(common.values()))/4.)
    dialog=any(DIALOG.search(x) for x in focus)
    count=sum(bool(v1.CHOICES.search(x)) for x in focus)
    login=any(LOGIN.search(x) for x in focus[-7:])
    d_footer=any(DIALOG_FOOTER.search(x) for x in focus[-4:])
    a_footer=any(ACTIVITY_FOOTER.search(x) for x in focus[-4:])
    active=any(v1.ACTIVE.search(x) for x in focus[-5:] if not PROMPT.fullmatch(x))
    spinner=any(v1.SPINNER.search(x) for x in focus[-5:])
    # Require more than a quote or a single menu line. Login is a visually
    # explicit blocker; other dialogs need a choice list or navigation footer.
    corroborated=login or (dialog and (count>=1 or d_footer)) or (count>=2 and d_footer)
    prompt_elsewhere=any(PROMPT.fullmatch(x) for x in focus) and not empty and not is_draft
    return tuple(map(float,(1,empty,is_draft or nearby_prompt,valid,
                    any(v1.READY.search(x) for x in focus[-4:]),active,spinner,motion,dialog,
                    count>=2,login,d_footer,corroborated,a_footer,prompt_elsewhere,not focus)))

class Model:
    def __init__(self, weights=None, count=0):
        self.weights=weights if weights is not None else [[0.]*len(FEATURES) for _ in CLASSES]
        self.count=count

    def proba(self,x):
        logits=[sum(a*b for a,b in zip(w,x)) for w in self.weights]
        shift=max(logits)
        e=[math.exp(v-shift) for v in logits]
        return [v/sum(e) for v in e]

    def predict(self,x,threshold=.72,margin=.22):
        p=self.proba(x)
        best=max(range(len(p)),key=p.__getitem__)
        nxt=max(v for i,v in enumerate(p) if i!=best)
        kind=CLASSES[best]
        if self.count==0:
            return "unknown",p[best],"untrained"
        if kind=="idle" and (not x[1] or x[2] or x[5] or x[6] or x[12] or x[13]):
            return "unknown",p[best],"no_verified_composer_location"
        if kind=="working" and (x[12] or not (x[13] or (x[6] and x[5] and x[7]))):
            return "unknown",p[best],"activity_not_corroborated"
        if kind=="blocked" and not x[12]:
            return "unknown",p[best],"dialog_not_corroborated"
        if p[best]<threshold or p[best]-nxt<margin:
            return "unknown",p[best],"uncertain"
        return kind,p[best],"classifier"

    def update(self,x,label):
        k=CLASSES.index(label)
        probs=self.proba(x)
        step=.23/math.sqrt(1+self.count/100.)
        for j,w in enumerate(self.weights):
            for i,v in enumerate(x):
                w[i]+=step*((float(j==k)-probs[j])*v-.0015*w[i])
        self.count+=1

    def save(self,path,training_source="isolated synthetic scenarios"):
        # Candidate file only: never replace the v1 active file.
        target=Path(path)
        if target.resolve()==v1.DEFAULT_MODEL.resolve():
            raise ValueError("candidate cannot overwrite the active v1 file")
        with target.open("x",encoding="utf-8") as f:
            json.dump({"schema":SCHEMA,"features":FEATURES,"classes":CLASSES,"weights":self.weights,
                       "training_updates":self.count,"training_source":training_source},
                      f,indent=2,allow_nan=False)
            f.write("\n")

    @classmethod
    def load(cls,path):
        with Path(path).open("rb") as f: data=f.read(65537)
        if len(data)>65536: raise ValueError("oversized model")
        obj=json.loads(data)
        assert obj["schema"]==SCHEMA and tuple(obj["features"])==FEATURES and tuple(obj["classes"])==CLASSES
        ws=obj["weights"]
        assert len(ws)==len(CLASSES) and all(len(w)==len(FEATURES) and all(math.isfinite(x) for x in w) for w in ws)
        return cls(ws,obj["training_updates"])

def capture(binary,session):
    if not v1.ALLOWED_SESSION.fullmatch(session): raise ValueError("invalid session")
    p=subprocess.run([binary,"session","capture",session,"--terminal-meta"],stdout=subprocess.PIPE,
                     stderr=subprocess.DEVNULL,timeout=4)
    if p.returncode: raise RuntimeError("session unavailable")
    return v1.read_capture(p.stdout)

def render(model,snap,prior=None,*,submission_pending=False,profile=None):
    if snap.get("eof"):
        return {"state":"unknown","confidence":None,"reason":"session_ended","advisory_only":True}
    state,score,reason=model.predict(features(snap,prior,profile=profile))
    # A legitimate blank composer may remain visible after input is queued.
    # This fact comes from the caller, never guessed from a clock or screen.
    if state=="idle" and submission_pending:
        return {"state":"unknown","confidence":None,"reason":"submitted_waiting_for_evidence","advisory_only":True}
    return {"state":state,"confidence":round(score,3),"reason":reason,"advisory_only":True}

def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--model",required=True)
    parser.add_argument("--session",help="Read a Forge session with no input")
    parser.add_argument("--forge",default=str(v1.HERE.parent/"target/debug/forge"))
    parser.add_argument("--count",type=int,default=3)
    parser.add_argument("--profile",choices=("agent:codex","agent:opencode"),
                        help="Opt-in native layout normalization; same weights")
    parser.add_argument("--submission-pending",action="store_true",
                        help="External evidence: input was queued but its effect is not yet confirmed")
    args=parser.parse_args()
    m=Model.load(args.model)
    if not args.session:
        print(json.dumps(render(m,v1.read_capture(sys.stdin.buffer.read(v1.MAX_CAPTURE+1)),
                                submission_pending=args.submission_pending,profile=args.profile)))
        return
    if not 1<=args.count<=60: parser.error("count must be 1–60")
    prior=None
    for i in range(args.count):
        snap=capture(args.forge,args.session)
        print(json.dumps(render(m,snap,prior,submission_pending=args.submission_pending,profile=args.profile)),flush=True)
        prior=clipped_rows(adapt_profile(snap,args.profile)) if args.profile else clipped_rows(snap)
        if i+1<args.count:time.sleep(1)

if __name__=="__main__":
    main()
