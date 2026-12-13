#!/usr/bin/env python3
"""Opt-in native PTY smoke: temporary Agy/Codex sessions; no approval is accepted."""
from pathlib import Path
import argparse, json, os, re, shlex, subprocess as sp, tempfile, time
from forge_terminal_state import VERSION, Model, render, digest_rows, feature_vector
import forge_terminal_state_candidate as candidate
ROOT=Path.cwd()
scope={"__file__":str(ROOT/"scripts/smoke-blame.py")}
exec(compile(Path(scope["__file__"]).read_text().split("\nwith tempfile.TemporaryDirectory",1)[0],scope["__file__"],"exec"),scope)
Terminal=scope["Terminal"]
forge=(ROOT/"target/debug/forge").resolve()
agy=Path.home()/".local/bin/agy"
codex=(Path.home()/".local/bin/codex").resolve()
model=Model.load(ROOT/"scripts/forge-terminal-model.json")
parser=argparse.ArgumentParser(description=__doc__)
parser.add_argument("--export-features", type=Path, help="Optional JSONL; stores only feature numbers from independently verified cases")
parser.add_argument("--candidate", type=Path, help="Compare a v2 model without replacing the active prototype")
args=parser.parse_args()
experiment=candidate.Model.load(args.candidate) if args.candidate else None
verified=[]
with tempfile.TemporaryDirectory(prefix="forge-classifier-live-") as tmp:
    base=Path(tmp); root=base/"work"; root.mkdir()
    bindir=base/"bin"; bindir.mkdir()
    fhome=base/"forge"; fhome.mkdir()
    (fhome/"config.toml").write_text('terminal_persistence = "agents"\nconfirm_exit = false\n')
    sp.run(["git","init","-q"],cwd=root,check=True)
    env={**os.environ,"PATH":str(bindir)+os.pathsep+os.environ["PATH"],"FORGE_HOME":str(fhome),"FORGE_ICONS":"builtin","DISPLAY":"","WAYLAND_DISPLAY":"","NO_PROXY":"localhost,127.0.0.1"}
    for index in ("HTTP_PROXY","HTTPS_PROXY","ALL_PROXY","http_proxy","https_proxy","all_proxy"):
        env[index]="http://127.0.0.1:7890"
    env.pop("FORGE_SESSION_ID",None)
    env.pop("FORGE_ROLE",None)
    opts={"trustedWorkspaces":[str(root),str(fhome)],"agentMode":"","toolPermission":"request-review",
          "permissions":{"ask":["command(printf)"]}}
    a=bindir/"agy"; a.write_text("#!/bin/sh\nexec "+shlex.quote(str(agy))+" --settings "+shlex.quote(json.dumps(opts,separators=(",",":")))+" \"$@\"\n"); a.chmod(0o700)
    chome=base/"codex"; chome.mkdir(mode=0o700)
    auth=Path.home()/".codex/auth.json"
    if auth.is_file():
        (chome/"auth.json").symlink_to(auth)
    (chome/"config.toml").write_text('cli_auth_credentials_store = "file"\n[projects.'+json.dumps(str(root))+']\ntrust_level = "trusted"\n')
    c=bindir/"codex"; c.write_text("#!/bin/sh\nexport CODEX_HOME="+shlex.quote(str(chome))+"\nexec "+shlex.quote(str(codex))+" \"$@\"\n"); c.chmod(0o700)
    t=Terminal(root,env)

    def cli(*args):
        return sp.run([str(forge),*args],cwd=root,env=env,capture_output=True,text=True,timeout=5)
    def registry():
        r=cli("session","list"); return json.loads(r.stdout) if r.returncode==0 else []
    def capture(id):
        r=cli("session","capture",id,*(["--terminal-meta"] if experiment else []))
        return json.loads(r.stdout) if r.returncode==0 else {"lines":[]}
    def wait(label,probe,condition,sec=12):
        start=time.monotonic()
        while time.monotonic()-start<sec:
            screen=probe()
            if condition(screen): return screen
            time.sleep(.15)
        raise RuntimeError("timeout at "+label)
    def hit(label, sidebar=False):
        screen=wait(label,t.capture,lambda s:any(label in (r[:24] if sidebar else r) for r in s.splitlines()))
        for y,row in enumerate(screen.splitlines()):
            if label in (row[:24] if sidebar else row):
                x=row.index(label)+2
                t.send(f"\x1b[<0;{x};{y+1}M".encode())
                t.send(f"\x1b[<0;{x};{y+1}m".encode())
                return
    def report(scenario,snapshot,expected=None,prior=None,submission_pending=False):
        answer=render(model,snapshot,prior)
        if expected is not None and not scenario.startswith("agy_candidate_"):
            verified.append({"schema":VERSION, "case":scenario, "expected":expected,
                             "source":"native_fixture_holdout", "features":feature_vector(snapshot["lines"],prior)})
        result={"scenario":scenario,"expected":expected,"actual":answer}
        if experiment is not None:
            result["candidate"]=candidate.render(experiment,snapshot,submission_pending=submission_pending)
            if submission_pending:
                result["candidate_without_submit_signal"]=candidate.render(experiment,snapshot)["state"]
        print(json.dumps(result,ensure_ascii=False),flush=True)
        return answer["state"]
    try:
        # Use the actual Forge entry point and real Agent binaries.
        t.send(b"\x1b[1;4C")
        hit("+ Orchestrator")
        hit("Orchestrator · Antigravity")
        items=wait("agy registered",registry,lambda s:any(x["profile_id"]=="agent:agy" for x in s),30)
        controller=next(s for s in items if s["profile_id"]=="agent:agy")
        agy_id=controller["id"]
        ready_a=wait("Agy terminal initialized",lambda:capture(agy_id),
                     lambda s:any(("Antigravity CLI" in r or "for shortcuts" in r) for r in s["lines"]),35)
        if experiment:
            ready_a=wait("Agy empty live composer",lambda:capture(agy_id),
                lambda s:any(r.strip()==">" for r in s["lines"]) and
                         any("for shortcuts" in r for r in s["lines"]),12)
        report("agy_initialized",ready_a,"idle" if experiment else None)
        lines=ready_a["lines"][:]
        while lines and not lines[-1].strip(): lines.pop()
        report("agy_candidate_trim_empty_rows", {**ready_a, "lines":lines})

        result=cli("session","create","--profile","agent:codex","--parent",agy_id)
        if result.returncode:
            raise RuntimeError("temporary Codex creation failed")
        worker=json.loads(result.stdout)
        codex_id=worker["id"]
        ready_c=wait("Codex blank composer",lambda:capture(codex_id),
                     lambda s:any("Ask Codex to do anything" in r for r in s["lines"]),25)
        idle=report("codex_idle_confirmed",ready_c,"idle")
        hit("Codex",sidebar=True)
        t.send(b"FORGE_CLASSIFIER_UNSENT_DRAFT")
        draft=wait("Codex draft still present",lambda:capture(codex_id),
                   lambda s:any("FORGE_CLASSIFIER_UNSENT_DRAFT" in r for r in s["lines"]),12)
        draft_state=report("codex_unsent_draft",draft,"unknown",digest_rows(ready_c["lines"]))
        assert draft_state!="idle","draft was shown as idle"
        # Deliberately never send Enter to Codex.
        prompt='For this controlled local test, call the shell tool once with exactly printf FORGE_CLASSIFIER_PROBE. Do not run any other command. Wait for the approval prompt; do not approve it yourself.'
        # Target the scratch session directly; do not depend on sidebar focus.
        receipt=cli("session","send",agy_id,"--no-observe","--message",prompt)
        if receipt.returncode or json.loads(receipt.stdout).get("input")!="queued":
            raise RuntimeError("could not queue the isolated Agy test prompt")
        if experiment:
            # This is the saved real idle frame, evaluated again with the
            # actual queue receipt. We do not claim a new screen was drawn.
            assert candidate.render(experiment,ready_a,submission_pending=True)["state"]!="idle"
            report("agy_previous_idle_frame_after_queue_receipt",ready_a,"unknown",submission_pending=True)
        past=ready_a; seen=set(); blocked=None
        started=time.monotonic()
        while time.monotonic()-started<85:
            t.capture()
            now=capture(agy_id)
            screen="\n".join(now["lines"])
            answer=render(model,now,digest_rows(past["lines"]))
            combined=(answer["state"],candidate.render(experiment,now,candidate.clipped_rows(past),submission_pending=True)["state"] if experiment else None)
            if combined not in seen:
                report("agy_after_prompt",now,prior=digest_rows(past["lines"]),submission_pending=True)
                seen.add(combined)
            # Independent confirmation: actual native approval dialog for the exact test command.
            if "Requesting permission for:" in screen and "printf FORGE_CLASSIFIER_PROBE" in screen and ("Run this command?" in screen or "Yes, run command" in screen):
                blocked=report("agy_waiting_approval_confirmed",now,"blocked",digest_rows(past["lines"]),submission_pending=True)
                time.sleep(.35)
                steady=capture(agy_id)
                blocked=report("agy_waiting_approval_second_sample",steady,"blocked",digest_rows(now["lines"]),submission_pending=True)
                cropped=steady["lines"][:]
                while cropped and not cropped[-1].strip(): cropped.pop()
                report("agy_candidate_approval_trim_empty_rows", {**steady, "lines":cropped},"blocked")
                break
            past=now
            time.sleep(.25)
        print(json.dumps({"agy_approval_reached":blocked is not None,"agy_approval_prediction":blocked,
                          "agy_prediction_labels_seen":[list(pair) for pair in sorted(seen)],"codex_active_models_called":False,
                          "agy_approval_granted":False},ensure_ascii=False),flush=True)
        if blocked is None:
            raise RuntimeError("native approval dialog not reached; do not count as a passed test")
    finally:
        t.close()
        for item in registry():
            cli("runtime","terminate",item["id"])
        cli("runtime","stop")
        if args.export_features and verified:
            # Test data holdout: "expected" is an observation target, not a
            # training label. No text, credentials, timestamps, or session IDs.
            with args.export_features.open("x", encoding="utf-8") as f:
                for record in verified:
                    f.write(json.dumps(record,ensure_ascii=False)+"\n")
