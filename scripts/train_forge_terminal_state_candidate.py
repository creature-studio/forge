#!/usr/bin/env python3
"""Train a versioned candidate; never promote from synthetic scores."""
import argparse
from collections import Counter
import json
from pathlib import Path
import random
import re

import benchmark_forge_terminal_state as heldout
import forge_terminal_state as baseline
import forge_terminal_state_candidate as candidate

# Training-only families: independent emitters with known state, no benchmark
# rows or native holdout vectors are fed into this trainer.
FAMILIES = (
    {
        "idle": (("›", "GPT model · context full"), 0, 2, False),
        "working": (("Starting workspace scan", "⠋ Working...", "Esc to interrupt"), 1, 0, True),
        "blocked": (("Confirm executing test command", "› 1. Yes, execute once", "2. No, keep editing", "Enter confirm"), 1, 0, True),
        "unknown": (("Reviewed an old prompt", "› Ask anything", "log records are over"), 2, 0, False),
    },
    {
        "idle": (("────", "   >", "────", "Keyboard shortcuts"), 1, 5, False),
        "working": (("Model turn is active", "○ Thinking for 9s", "Press Esc to cancel"), 1, 0, True),
        "blocked": (("authenticate to continue", "Please enter your code in the browser"), 1, 0, True),
        "unknown": (("> do not send this draft yet", "keyboard shortcuts"), 0, 13, False),
    },
    {
        "idle": (("❯ Send a message", "request mode: review"), 0, 2, False),
        "working": (("Node active", "● Running (inspection)", "ctrl+c to stop"), 2, 0, True),
        "blocked": (("访问权限", "1. 允许一次", "2. 拒绝此操作"), 1, 0, True),
        "unknown": (("Example of using a shell tool", "The documentation says you may approve an action.", "last example"), 2, 3, False),
    },
    {
        "idle": (("  > 输入你的问题", "模型就绪"), 0, 4, False),
        "working": (("正在思考项目布局", "按 Esc 停止"), 1, 0, True),
        "blocked": (("请输入设备验证码", "打开浏览器完成授权"), 0, 0, True),
        "unknown": (("❯ very long editable", "continued draft", "context"), 1, 10, False),
    },
    {
        "idle": (("› Type a message",), 0, 2, False),
        "working": (("Working...", "Stop generation"), 1, 0, True),
        "blocked": (("运行此命令？", "1. 是", "2. 否", "等待用户确认"), 1, 0, True),
        "unknown": (("log: terminal menu example", "⠹ spinner from manual", "sample output only"), 2, 0, False),
    },
)

def snapshot(lines, cursor_row, col, hidden=False, width=100):
    return {"lines":lines,"eof":False,"terminal":{"rows":len(lines),"cols":width,
           "cursor":[cursor_row,col],"cursor_hidden":hidden}}

def fixture_examples():
    rng=random.Random(9261)
    for family in FAMILIES:
        for label,(base,row,col,hidden) in family.items():
            for _ in range(60):
                head=[f"fixture history line {rng.randrange(500)}"]*rng.randrange(8)
                lines=head+list(base)+[""]*rng.choice((0,2,7,18,24))
                if rng.random()<.15:
                    lines=["example text: previous output"]+lines
                    caret=row+len(head)+1
                else:
                    caret=row+len(head)
                yield candidate.features(snapshot(lines,caret,col,hidden)),label

def attach_simulated_geometry(name, snap):
    # These are explicit cursor placements in the scripted holdout scenarios.
    # This is simulated metadata, not recovered native metadata.
    lines=snap["lines"]
    renderable=[i for i,line in enumerate(lines) if line.strip()]
    idx=renderable[-1] if renderable else 0
    col=1
    hidden=False
    live_composers={
        "codex_empty_composer","agy_empty_composer","localized_empty_composer",
        "codex_unsent_draft","agy_unsent_draft","pasted_multiline_draft","draft_with_word_working",
    }
    if name in live_composers:
        visible_prompts=[i for i,l in enumerate(lines) if re.match(r"^\s*[›❯>]\s*(?!.*Earlier user message)",l) and "Earlier user message" not in l]
        if visible_prompts:
            idx=visible_prompts[-1]
            col=len(lines[idx])-len(lines[idx].lstrip())+2
    if name=="pasted_multiline_draft" and idx+1<len(lines):
        idx+=1
        col=9
    # OpenCode-like screen has a different composer shape, not anchored by this adapter.
    if name=="opencode_like_empty_composer":
        idx=next((i for i,l in enumerate(lines) if l.startswith("Ask anything")),idx)
    if name in ("model_thinking","agy_streaming","tool_running_no_spinner","localized_working","working_with_old_prompt_visible",
                "permission_prompt_unfamiliar_words","command_approval","approval_with_spinner_remnant","workspace_trust","device_login","localized_permission"):
        hidden=True
    result=snapshot(lines,idx,col,hidden)
    result["eof"]=snap.get("eof",False)
    return result

def metrics(records):
    stats=Counter()
    errors=[]
    for name,expected,actual in records:
        stats["n"]+=1
        stats["known"]+=expected!="unknown"
        stats["exact"]+=expected==actual
        stats["emitted"]+=actual!="unknown"
        stats["correct_emitted"]+=actual!="unknown" and actual==expected
        stats["known_emitted"]+=expected!="unknown" and actual!="unknown"
        stats["false_idle"]+=actual=="idle" and expected!="idle"
        stats["missed_blocker"]+=expected=="blocked" and actual!="blocked"
        if expected!=actual:errors.append({"case":name,"expected":expected,"actual":actual})
    return {"counts":dict(stats),
            "exact":round(stats["exact"]/max(1,stats["n"]),4),
            "precision_when_emitting":round(stats["correct_emitted"]/max(1,stats["emitted"]),4),
            "known_coverage":round(stats["known_emitted"]/max(1,stats["known"]),4),
            "errors":errors}

def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out",required=True)
    parser.add_argument("--report",required=True)
    args=parser.parse_args()
    pool=list(fixture_examples())
    m=candidate.Model()
    rng=random.Random(2903)
    for epoch in range(5):
        rng.shuffle(pool)
        for x,y in pool:
            m.update(x,y)
    m.save(args.out)
    v1=baseline.Model.load(baseline.DEFAULT_MODEL)
    original=[]; revised=[]
    for name,expected,variant,snap in heldout.snapshots():
        bound=attach_simulated_geometry(name,snap)
        original.append((name+":"+variant,expected,baseline.render(v1,snap)["state"]))
        revised.append((name+":"+variant,expected,candidate.render(m,bound)["state"]))
    report={"scope":"synthetic holdout; cursor positions simulated by scenario driver; not field accuracy",
            "generated_training_frames":len(pool),"training_updates":m.count,
            "train_families":len(FAMILIES),"weights":len(candidate.CLASSES)*len(candidate.FEATURES),
            "baseline":metrics(original),"candidate":metrics(revised)}
    Path(args.report).write_text(json.dumps(report,indent=2,ensure_ascii=False)+"\n")
    print(json.dumps({**report, "baseline":{k:v for k,v in report["baseline"].items() if k!="errors"},
                      "candidate":{k:v for k,v in report["candidate"].items() if k!="errors"}},indent=2))

if __name__=="__main__":
    main()
