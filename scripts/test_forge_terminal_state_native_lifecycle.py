#!/usr/bin/env python3
"""Real Agent CLI lifecycle with a loopback model fixture, without user credentials."""
import argparse
import collections
import gzip
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import re
import tempfile
import threading
import time

from test_forge_terminal_state_cross_agent import CODEX, OPENCODE, Fixture, TRUST_CODEX, has, load_models
from forge_terminal_state_candidate import render

MARKER="FORGE_LOCAL_LIFECYCLE_OK"
COMMAND="printf "+MARKER

class Fake:
    def __init__(self, reply="Fixture reply complete."):
        self.counter=collections.Counter()
        self.first=threading.Event()
        self.rest=threading.Event()
        self.matched_output=threading.Event()
        self.tool_name=None
        self.reply=reply

    def serve(self):
        fixture=self
        class H(BaseHTTPRequestHandler):
            def log_message(self,*args):pass
            def output(self,value,code=200):
                data=json.dumps(value).encode()
                self.send_response(code)
                self.send_header("Content-Type","application/json")
                self.send_header("Content-Length",str(len(data)))
                self.end_headers();self.wfile.write(data)
            def do_GET(self):
                self.output({"object":"list","data":[{"id":"forge-fixture","object":"model","owned_by":"fixture"}]})
            def setup_response(self):
                self.send_response(200)
                self.send_header("Content-Type","text/event-stream")
                self.send_header("Cache-Control","no-cache")
                self.end_headers()
            def event(self,data,kind=None):
                if kind and isinstance(data,dict): data={"type":kind,**data}
                f=("event: "+kind+"\n" if kind else "")+"data: "+(json.dumps(data) if not isinstance(data,str) else data)+"\n\n"
                self.wfile.write(f.encode());self.wfile.flush()
            def do_POST(self):
                n=int(self.headers.get("Content-Length","0"))
                if not 0<n<2_000_000:return self.output({"error":"fixture body length"},400)
                body=self.rfile.read(n)
                if self.headers.get("Content-Encoding","").lower()=="gzip":
                    body=gzip.decompress(body)
                doc=json.loads(body)
                if self.path.split("?")[0].endswith("/responses"):
                    api="responses"
                elif self.path.split("?")[0].endswith("/chat/completions"):
                    api="chat"
                else:
                    return self.output({"error":"fixture route"},404)
                slots=[]
                for spec in doc.get("tools",[]):
                    tool=spec.get("function",spec)
                    name=tool.get("name","").rsplit(".",1)[-1]
                    if name in {"exec_command","shell_command","shell","bash"}:
                        slots.append((name,tool))
                if not slots and fixture.tool_name is None:
                    # For a title/summary request, return plain text without
                    # releasing the externally controlled main model turn.
                    return self.finish_fixture(api, "Fixture title")
                fixture.counter[api]+=1
                if fixture.counter[api]==1:
                    if not slots: return self.finish_fixture(api,"No shell tool")
                    name,spec=slots[0]
                    fixture.tool_name=name
                    params=spec.get("parameters",{}).get("properties",{})
                    a={"command" if "command" in params or name!="exec_command" else "cmd":COMMAND}
                    working_dir=doc.get("metadata",{}).get("fixture_workdir")
                    if "description" in params:a["description"]="Print the fixture marker"
                    if "timeout" in params:a["timeout"]=2500
                    if "timeout_ms" in params:a["timeout_ms"]=2500
                    if api=="responses" and "sandbox_permissions" in params:
                        a["sandbox_permissions"]="require_escalated"
                        a["justification"]="Print only the harmless temporary Forge test marker."
                    self.setup_response()
                    if not fixture.first.wait(30):return
                    self.tool(api,spec["name"],a)
                else:
                    # Verify the tool result, not just another request count.
                    nodes=doc.get("input",[]) if api=="responses" else doc.get("messages",[])
                    if isinstance(nodes,list):
                        for item in nodes:
                            if not isinstance(item,dict):continue
                            if item.get("type")=="function_call_output" or item.get("role")=="tool":
                                if MARKER in json.dumps(item):
                                    fixture.matched_output.set()
                    self.setup_response()
                    if not fixture.rest.wait(30):return
                    self.done(api,fixture.reply)

            def response(self,id,status,output):
                return {"id":id,"object":"response","status":status,"model":"forge-fixture",
                        "output":output,"error":None,"usage": {"input_tokens":10,"output_tokens":10,"total_tokens":20}}
            def resp_steps(self,item,reply_text=None):
                id="resp_forge_local"
                self.event({"response":self.response(id,"in_progress",[])}, "response.created")
                self.event({"output_index":0,"item":{**item,"status":"in_progress"}}, "response.output_item.added")
                if reply_text is not None:
                    self.event({"item_id":item["id"],"output_index":0,"content_index":0,
                                "delta":reply_text}, "response.output_text.delta")
                elif item["type"]=="function_call":
                    self.event({"item_id":item["id"],"output_index":0,"arguments":item["arguments"]}, "response.function_call_arguments.done")
                self.event({"output_index":0,"item":item}, "response.output_item.done")
                self.event({"response":self.response(id,"completed",[item])}, "response.completed")
            def chat(self,delta,finish=None):
                self.event({"id":"forge-chat","object":"chat.completion.chunk","created":0,"model":"forge-fixture",
                            "choices":[{"index":0,"delta":delta,"finish_reason":finish}]})
            def tool(self,api,name,args):
                if api=="responses":
                    self.resp_steps({"id":"fc_forge_local","type":"function_call","call_id":"call_local",
                                     "name":name,"arguments":json.dumps(args),"status":"completed"})
                else:
                    self.chat({"role":"assistant","tool_calls":[{"index":0,"id":"call_local","type":"function",
                                                                "function":{"name":name,"arguments":json.dumps(args)}}]})
                    self.chat({},"tool_calls");self.event("[DONE]")
            def finish_fixture(self,api,s):
                self.setup_response();self.done(api,s)
            def done(self,api,s):
                if api=="responses":
                    item={"id":"msg_forge_local","type":"message","role":"assistant","status":"completed",
                          "content":[{"type":"output_text","text":s,"annotations":[]}]}
                    self.resp_steps(item,s)
                else:
                    self.chat({"role":"assistant","content":s}); self.chat({},"stop"); self.event("[DONE]")
        server=ThreadingHTTPServer(("127.0.0.1",0),H)
        thread=threading.Thread(target=server.serve_forever,daemon=True)
        thread.start()
        self.server=server
        self.url=f"http://127.0.0.1:{server.server_port}/v1"

def fixture_env(f,mode,url):
    # No account state, credentials or user provider settings are inherited.
    home=f.base/f"{mode}-fixture-home";home.mkdir()
    env={k:v for k,v in f.env.items() if not (k.endswith("_API_KEY") or
         k.upper().endswith("_PROXY") or k.startswith(("OPENCODE_","OPENAI_","CODEX_")))}
    env.update(HOME=str(home),XDG_CONFIG_HOME=str(home/"config"),
               XDG_CACHE_HOME=str(home/"cache"),XDG_DATA_HOME=str(home/"data"),
               NO_PROXY="localhost,127.0.0.1",OPENCODE_DISABLE_MODELS_FETCH="true")
    scratch=f.base/"xdg"
    scratch.mkdir(mode=0o700)
    env.update(XDG_RUNTIME_DIR=str(scratch),TMPDIR=str(scratch))
    if mode=="codex":
        cfg=home/".codex";cfg.mkdir()
        (cfg/"config.toml").write_text(
            'model = "forge-fixture"\nmodel_provider = "forge-fixture"\napproval_policy = "on-request"\nsandbox_mode = "read-only"\n'+
            '[model_providers.forge-fixture]\nname = "Forge local fixture"\nbase_url = '+json.dumps(url)+
            '\nwire_api = "responses"\nrequires_openai_auth = false\n'+
            '[projects.'+json.dumps(str(f.cwd))+']\ntrust_level = "trusted"\n')
        env["CODEX_HOME"]=str(cfg)
    else:
        cfg=f.cwd/"opencode.json"
        cfg.write_text(json.dumps({
            "autoupdate":False,"model":"loopfixture/forge-fixture","small_model":"loopfixture/forge-fixture",
            "providers":{"loopfixture":{"name":"Forge local fixture","package":"@opencode/ai/providers/openai-compatible",
                         "settings":{"baseURL":url,"apiKey":"fixture-only"},"models":{"forge-fixture":{"modelID":"forge-fixture",
                         "capabilities":{"tools":True,"input":["text"],"output":["text"]},"limit":{"context":16384,"output":1024}}}}},
            "permissions":[{"action":"shell","resource":"*","effect":"ask"}]}))
    return env

def case(mode, replay=None, width=116, sequence=None, reply="Fixture reply complete."):
    rows=[]
    candidate=None if sequence is not None else load_models()["v3"]
    fixture=Fake(reply)
    fixture.serve()
    try:
        # Fixture enforces its own prefix before any input and response.
        with tempfile.TemporaryDirectory(prefix="forge-classifier-cross-loop-",ignore_cleanup_errors=True) as tmp:
            f=Fixture(tmp,36,width)
            try:
                env=fixture_env(f,mode,fixture.url)
                program=CODEX if mode=="codex" else OPENCODE
                id=f.open("agent:"+mode,mode,program,["--standalone"] if mode=="opencode" else [],env)
                startup=re.compile(r"ask codex to do anything|ask anything|ask a question|what would you like to do|type a message|start typing",re.I)
                def started(s):
                    if has(s,startup):
                        return True
                    term=s.get("terminal",{})
                    r=term.get("cursor",[0])[0]
                    rows=s["lines"]
                    if mode!="opencode" or term.get("cursor_hidden",True) or r>=len(rows):
                        return False
                    return (rows[r].lstrip().startswith("┃")
                        and any("ctrl+p commands" in l for l in rows[r+1:r+8]))
                snap,ok=f.wait(id,started,timeout=30)
                if not ok:
                    raise RuntimeError("native composer not reached: "+next((l.strip() for l in snap["lines"] if l.strip().startswith("Error:")), "no startup error on screen"))
                def record(phase,s,expected,pending):
                    row={"agent":mode,"phase":phase,"label":expected}
                    if candidate is not None:
                        result=render(candidate,s,submission_pending=pending,profile="agent:"+mode)
                        row["state"]=result["state"]
                    rows.append(row);print(json.dumps(row),flush=True)
                    if replay is not None:
                        replay.append({"profile":"agent:"+mode,"phase":phase,"width":width,
                            "label":"approval" if expected=="blocked" else expected,
                            "frame":{"lines":s["lines"],"terminal":s["terminal"]}})
                record("idle",snap,"idle",False)
                if sequence is not None:
                    sequence(f, id, "idle", "idle", False)
                    draft, seen = f.draft(id)
                    if not seen:
                        raise RuntimeError("fixture draft did not reach composer")
                    sequence(f, id, "draft", "idle", True)
                    f.rpc({"Input":{"id":id}},b"\x15")
                    _, cleared = f.wait(id,lambda s:not any("FORGE_CLASSIFIER_UNSENT_CROSS" in l for l in s["lines"]))
                    if not cleared:
                        raise RuntimeError("fixture draft could not be cleared")
                time.sleep(.5)
                receipt=f.cli("session","send",id,"--no-observe","--message","Run the harmless configured Forge fixture once.")
                if receipt.returncode or json.loads(receipt.stdout).get("input")!="queued":
                    raise RuntimeError("fixture prompt was not queued")
                s,seen=f.wait(id,lambda s:sum(fixture.counter.values())>=1,timeout=16)
                if not seen:
                    print(json.dumps({"agent":mode,"scratch_hints":[line for line in s["lines"] if re.search(r"fixture|error|provider|model",line,re.I)][-6:]}),flush=True)
                    raise RuntimeError("provider fixture was not contacted by native TUI")
                time.sleep(.45)
                record("model_request_open",f.snap(id),"working",True)
                if sequence is not None:
                    for _ in range(5):
                        sequence(f, id, "request", "working", False)
                        time.sleep(.28)
                fixture.first.set()
                request=re.compile(r"would you like to run|allow once|allow this command|approve|permission required",re.I)
                s,ok=f.wait(id,lambda page:has(page,request) and any(MARKER in l for l in page["lines"]),timeout=14)
                if not ok:
                    raise RuntimeError("verified approval menu not reached")
                record("native_approval_pending",s,"blocked",True)
                if sequence is not None:
                    sequence(f, id, "approval", "approval")
                visible_at=time.monotonic()
                hint_ms=None
                while candidate is not None and time.monotonic()-visible_at <= 1.5:
                    if not has(s,request) or not any(MARKER in l for l in s["lines"]):
                        raise RuntimeError("approval dialog disappeared before fixture choice")
                    if render(candidate,s,submission_pending=True,profile="agent:"+mode)["state"]=="blocked":
                        hint_ms=round((time.monotonic()-visible_at)*1000)
                        break
                    time.sleep(.12)
                    s=f.snap(id)
                print(json.dumps({"agent":mode,"phase":"approval_hint_lag","first_match_ms":hint_ms,
                                  "window_ms":1500}),flush=True)
                # Select only a visible, already-focused one-time outcome for the
                # literal fixture command. No other prompt or persistent allow.
                chosen=re.compile(r"^\s*[›❯>]\s*(?:\d+[.)]\s*)?(?:yes, proceed|yes, run|allow once)",re.I)
                if has(s,chosen):
                    f.rpc({"Input":{"id":id}},b"\r")
                else:
                    once=[(y,line.lower().index("allow once")) for y,line in enumerate(s["lines"])
                          if re.search(r"\ballow once\b",line,re.I)]
                    if len(once)!=1:
                        print(json.dumps({"agent":mode,"phase":"approval_resume","verified":False,"reason":"one-time choice not verified"}),flush=True)
                        return rows
                    # Click the visible, unique Allow once label in this scratch
                    # dialog. Do NOT press a default button on an unverified menu.
                    y,x=once[0]
                    f.rpc({"Input":{"id":id}},f"\x1b[<0;{x+3};{y+1}M\x1b[<0;{x+3};{y+1}m".encode())
                s,ok=f.wait(id,lambda s:fixture.matched_output.is_set(),timeout=12)
                if not ok: raise RuntimeError("fixture tool result not observed after approval")
                time.sleep(.35)
                record("verified_tool_then_resumed",f.snap(id),"working",True)
                if sequence is not None:
                    for _ in range(4):
                        sequence(f, id, "resumed", "working", False)
                        time.sleep(.28)
                fixture.rest.set()
                end_of_reply=reply.splitlines()[-1]
                s,ok=f.wait(id,lambda s:any(end_of_reply in l for l in s["lines"]),timeout=12)
                if not ok:
                    raise RuntimeError("native final reply not observed")
                print(json.dumps({"agent":mode,"phase":"native_reply_returned","verified":True}),flush=True)
                if replay is not None or sequence is not None:
                    def idle_editor(s):
                        term=s.get("terminal",{})
                        r=term.get("cursor",[0])[0]
                        lines=s["lines"]
                        if term.get("cursor_hidden",True) or r>=len(lines):
                            return False
                        if mode=="codex":
                            line=lines[r].strip()
                            return (line.startswith("›") and (line=="›" or "Ask Codex to do anything" in line)
                                and not any(re.search(r"esc to interrupt\)\s*$",l) for l in lines[max(0,r-4):r]))
                        pos=lines[r].find("┃")
                        return (pos>=0 and not lines[r][pos+1:].strip()
                            and any("ctrl+p commands" in l for l in lines[r+1:r+8])
                            and not any("esc interrupt" in l for l in lines[r+1:r+8]))
                    rested,ok=f.wait(id,idle_editor,timeout=10)
                    if not ok:
                        raise RuntimeError("post-reply editable idle box not observed")
                    record("idle_after_reply",rested,"idle",False)
                    if sequence is not None:
                        sequence(f, id, "done", "idle", False)
            finally:
                f.close()
    except RuntimeError as err:
        print(json.dumps({"agent":mode,"blocked_by":str(err),"tool":fixture.tool_name,
                          "requests":dict(fixture.counter)}),flush=True)
    finally:
        fixture.first.set();fixture.rest.set()
        fixture.server.shutdown();fixture.server.server_close()
    return rows

if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("agents",nargs="+",choices=("codex","opencode"))
    p.add_argument("--width",type=int,default=116)
    p.add_argument("--shadow-replay",type=Path,help="Capture named frames from the isolated synthetic test only")
    args=p.parse_args()
    if not 80<=args.width<=180:
        p.error("--width must be between 80 and 180")
    replay=[] if args.shadow_replay else None
    report={a:case(a,replay,args.width) for a in args.agents}
    Path("target/forge-state-native-lifecycle.json").write_text(json.dumps(report,indent=2)+"\n")
    if replay is not None:
        args.shadow_replay.write_text(json.dumps(replay,indent=2)+"\n")
        expected=["idle","model_request_open","native_approval_pending","verified_tool_then_resumed","idle_after_reply"]
        if any([row["phase"] for row in rows] != expected for rows in report.values()):
            raise SystemExit("Native replay incomplete; do not score it as a pass")
