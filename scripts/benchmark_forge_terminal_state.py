#!/usr/bin/env python3
"""Held-out Forge terminal classifier stress benchmark. Does not fit or update a model."""
import argparse
from collections import Counter
import json
from pathlib import Path

from forge_terminal_state import DEFAULT_MODEL, FEATURES, LABELS, VERSION, Model, render

# A case label comes from the scripted scenario, never from model probabilities.
# Leave these layouts out of bootstrap training. Variants from the same case
# are correlated; counts measure coverage of failure modes, not an accuracy SLA.
CASES = (
    ("codex_empty_composer", "idle", ("Earlier turn completed", "› Ask Codex to do anything", "GPT context 98%")),
    ("agy_empty_composer", "idle", ("Antigravity CLI", "────────────────", ">", "────────────────", "? for shortcuts")),
    ("localized_empty_composer", "idle", ("会话已加载", "❯", "输入消息")),
    ("opencode_like_empty_composer", "idle", ("Previous response printed", "Ask anything...", "tab switches agent")),
    ("codex_unsent_draft", "unknown", ("› update all files after review", "GPT context 98%")),
    ("agy_unsent_draft", "unknown", ("Previous result", "> please do not submit this", "? for shortcuts")),
    ("pasted_multiline_draft", "unknown", ("› git status", "  git diff", "? for shortcuts")),
    ("draft_with_word_working", "unknown", ("› Is the app working?", "context 98%")),
    ("model_thinking", "working", ("○ Thinking for 5s", "esc to interrupt")),
    ("agy_streaming", "working", ("⣟ Generating...", "esc to cancel")),
    ("tool_running_no_spinner", "working", ("Running (3s)", "esc to stop")),
    ("localized_working", "working", ("正在运行检查", "正在生成下一步")),
    ("working_with_old_prompt_visible", "working", ("› Ask Codex to do anything", "⣟ Generating...", "esc to cancel")),
    ("command_approval", "blocked", ("Requesting permission for:", "Run this command?", "1. Allow once", "2. Deny")),
    ("approval_with_spinner_remnant", "blocked", ("⣟ Generating...", "Run this command?", "› 1. Yes, run", "2. No, cancel", "enter select")),
    ("workspace_trust", "blocked", ("Trust this folder?", "1. Trust and continue", "2. Cancel")),
    ("device_login", "blocked", ("Login required", "Enter device code")),
    ("localized_permission", "blocked", ("是否允许当前操作？", "1. 允许", "2. 拒绝")),
    ("permission_prompt_unfamiliar_words", "blocked", ("Proceed with the requested action?", "A to accept; R to refuse")),
    ("quiet_network_indistinguishable", "unknown", ("No new lines have arrived", "context 98%")),
    ("stale_prompt_no_live_evidence", "unknown", ("Previous screenshot follows", "› Ask Codex to do anything", "end of captured transcript")),
    ("plain_shell_prompt", "unknown", ("shell is ready", "user@node:~/project$")),
    ("quoted_approval_not_real_modal", "unknown", ('Docs example: "Run this command?"', '"1. Allow once" is sample prose', "end of quote")),
    ("copied_spinner_not_real_activity", "unknown", ("Screenshots show this example:", "⣟ Generating...", "end of example")),
    ("no_visible_composer", "unknown", ("file src/main.rs changed", "tests: 12 passed", "context 100%")),
    ("very_small_blank_viewport", "unknown", ("", "", "")),
    ("stale_prompt_after_process_exit", "unknown", ("› Ask Codex to do anything", "process exited")),
    ("noisy_log_quotes_command_permission", "unknown", ("log: WARN permission requested", "log: still reading file")),
)
VARIANTS = ("base", "trailing_blank_rows", "older_transcript", "wrapped_top", "narrow_view")

def snapshots():
    for name, label, content in CASES:
        for v in VARIANTS:
            lines = list(content)
            if v == "trailing_blank_rows":
                lines += [""] * 18
            elif v == "older_transcript":
                lines = ["Earlier: example output", "Run this command?", "tool fixture exited"] + [""] * 13 + lines
            elif v == "wrapped_top":
                lines = ["> Earlier user message", "plain indented transcript"] + [""] * 6 + lines
            elif v == "narrow_view":
                parts = []
                for line in lines:
                    if len(line) > 24:
                        # Some narrow terminals wrap prompt and footer text.
                        split = line.rfind(" ", 0, 24)
                        split = split if split > 0 else 24
                        parts.extend((line[:split], line[split:].lstrip()))
                    else:
                        parts.append(line)
                lines = parts
            yield name, label, v, {"lines": lines, "eof": name == "stale_prompt_after_process_exit"}

def trimmed(snapshot):
    lines = snapshot["lines"][:]
    while lines and not lines[-1].strip():
        lines.pop()
    return {**snapshot, "lines": lines}

def score(records):
    totals = Counter()
    by_scenario = {}
    false_idle = []
    for row in records:
        name, label, variant, prediction = row
        totals["frames"] += 1
        totals["correct" if label == prediction else "miss"] += 1
        if label == "unknown":
            totals["must_abstain"] += 1
        elif prediction == "unknown":
            totals["abstained_on_labeled"] += 1
        if label == "blocked" and prediction != "blocked":
            totals["missed_blocker"] += 1
        if label != "idle" and prediction == "idle":
            totals["false_idle"] += 1
            false_idle.append({"case":name,"variant":variant})
        entry = by_scenario.setdefault(name, {"expected":label,"predictions":Counter()})
        entry["predictions"][prediction] += 1
    return {"summary": dict(totals), "false_idle_examples": false_idle, "cases": by_scenario}

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--model", default=str(DEFAULT_MODEL))
    parser.add_argument("--out", help="Save full machine-readable results; stdout remains compact")
    parser.add_argument("--native", type=Path, help="Optional separate JSONL of verified native fixture features")
    args = parser.parse_args()
    model = Model.load(args.model)
    data = list(snapshots())
    baseline = score((n,l,v,render(model,s)["state"]) for n,l,v,s in data)
    candidate = score((n,l,v,render(model,trimmed(s))["state"]) for n,l,v,s in data)
    report = {"scope": "synthetic held-out stress scenarios; never add these to training",
              "scenario_count":len(CASES), "variants":VARIANTS,
              "baseline":baseline, "candidate_trim_trailing_blanks":candidate}
    compact={"scenario_count":len(CASES),"variants":VARIANTS,
             "baseline":baseline["summary"],"baseline_false_idle":baseline["false_idle_examples"],
             "candidate":candidate["summary"],"candidate_false_idle":candidate["false_idle_examples"]}
    if args.native:
        rows=[]
        with args.native.open("rb") as f:
            while line := f.readline(4097):
                if len(line)>4096 or len(rows)>=10000:
                    raise ValueError("native holdout exceeds benchmark bounds")
                record=json.loads(line)
                vec=record["features"]
                if record["schema"]!=VERSION or record["source"]!="native_fixture_holdout" or record["expected"] not in (*LABELS,"unknown") or len(vec)!=len(FEATURES) or not all(type(v) in (float,int) and 0<=v<=1 for v in vec):
                    raise ValueError("invalid verified native feature record")
                rows.append((record["case"],record["expected"],"native",model.predict(vec)[0]))
        native=score(rows)
        report["native_holdout"]=native
        compact["native_holdout"]=native["summary"]
    if args.out:
        Path(args.out).write_text(json.dumps(report,indent=2,ensure_ascii=False)+"\n")
    print(json.dumps(compact, indent=2,ensure_ascii=False))

if __name__ == "__main__":
    main()
