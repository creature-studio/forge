#!/usr/bin/env python3
"""Train a candidate with verified numeric Agy features; holdout is scored after saving."""
import argparse
from collections import Counter, defaultdict
from pathlib import Path
import json
import math
import random

import forge_terminal_state_candidate as candidate
from train_forge_terminal_state_candidate import attach_simulated_geometry, fixture_examples, metrics
from benchmark_forge_terminal_state import snapshots

LABEL_EVIDENCE={
    "idle":"verified_blank_composer",
    "working":"matched_native_generation_window",
    "blocked":"verified_native_approval_dialog",
    "unknown":"same_pre_send_frame_after_queue_receipt",
}

def load(files):
    records=[]
    for path in files:
        with Path(path).open("rb") as f:
            while line:=f.readline(4097):
                if len(line)>4096 or len(records)>=4096:
                    raise ValueError("native sample bound exceeded")
                row=json.loads(line)
                label=row["label"]
                group=row["group"]
                if not isinstance(group,str) or not group or len(group)>24:
                    raise ValueError("invalid native sample group")
                if row["schema"]!=candidate.SCHEMA or LABEL_EVIDENCE.get(label)!=row["evidence"]:
                    raise ValueError("invalid label evidence")
                x=row["features"]
                if len(x)!=len(candidate.FEATURES) or not all(type(v) in (float,int) and math.isfinite(v) and 0<=v<=1 for v in x):
                    raise ValueError("invalid feature vector")
                if type(row["submission_pending"]) is not bool:
                    raise ValueError("invalid pending-submit value")
                records.append(row)
    if not records:
        raise ValueError("empty native input")
    return records

def extract_groups(records):
    return {r["group"] for r in records}

def train(base,development):
    model=candidate.Model([w[:] for w in base.weights],base.count)
    units=defaultdict(list)
    for r in development:
        if r["label"]=="unknown" and r["submission_pending"]:
            # The same stale picture can be either valid idle or no longer idle.
            # Do not train the image model to guess a fact supplied by the dispatcher.
            continue
        x=tuple(r["features"])
        bucket=units[r["group"],r["label"]]
        if x not in bucket:
            bucket.append(x)
    synth=list(fixture_examples())
    rng=random.Random(2772)
    for _ in range(72):
        # Rehearse all source labels while giving every native group/class equal
        # weight; a spinner producing more frames cannot overrule other sessions.
        rehearsal=rng.sample(synth,10)
        replay=rehearsal+[(rng.choice(xs),key[1]) for key,xs in units.items()]
        rng.shuffle(replay)
        for x,label in replay:
            model.update(x,label)
    return model

def classify(model, record):
    state,score,reason=model.predict(record["features"])
    if state=="idle" and record["submission_pending"]:
        return "unknown",score,"submitted_waiting_for_evidence"
    return state,score,reason

def score_real(model,records):
    seen=Counter()
    rows=[]
    for r in records:
        seen[(r["group"],r["label"])]+=1
        predicted,_,_=classify(model,r)
        rows.append((f'{r["group"]}:{r["label"]}:{seen[(r["group"],r["label"])]}',r["label"],predicted))
    return metrics(rows)

def score_synthetic(model):
    return metrics((n+":"+v,l,candidate.render(model,attach_simulated_geometry(n,s))["state"])
                   for n,l,v,s in snapshots())

def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base",required=True)
    parser.add_argument("--train",nargs="+",required=True)
    parser.add_argument("--test",nargs="+",required=True)
    parser.add_argument("--out",required=True)
    parser.add_argument("--report",required=True)
    args=parser.parse_args()
    train_paths={Path(s).resolve() for s in args.train}
    test_paths={Path(s).resolve() for s in args.test}
    if train_paths & test_paths:
        parser.error("train/test files overlap")
    if len(train_paths)<2 or len(test_paths)<1:
        parser.error("need at least two development sessions and one separate holdout")
    base=candidate.Model.load(args.base)
    development=load(sorted(train_paths))
    # Read only provenance before fitting to verify disjoint groups; test
    # feature vectors are only accessed for scoring after weights are written.
    test_groups=set()
    for path in test_paths:
        with path.open("rb") as f:
            while line:=f.readline(4097):
                if len(line)>4096:raise ValueError("oversized holdout record")
                test_groups.add(json.loads(line)["group"])
    if extract_groups(development)&test_groups:
        parser.error("train/test session groups overlap")
    if len(extract_groups(development))<2:
        parser.error("two independent training groups are required")
    model=train(base,development)
    model.save(args.out,training_source="synthetic rehearsal plus verified native development session groups")
    test=load(sorted(test_paths))
    report={"native_train_groups":sorted(extract_groups(development)),"native_test_groups":sorted(extract_groups(test)),
            "training_label_rows":dict(Counter(r["label"] for r in development)),
            "test_label_rows":dict(Counter(r["label"] for r in test)),
            "v2_blind":score_real(base,test),"v3_blind":score_real(model,test),
            "v2_synthetic_regression":score_synthetic(base),"v3_synthetic_regression":score_synthetic(model),
            "warning":"correlated frames within each Agent session, not a population accuracy estimate",
            "model_auto_promoted":False}
    with Path(args.report).open("x",encoding="utf-8") as f:
        json.dump(report,f,indent=2,ensure_ascii=False);f.write("\n")
    print(json.dumps({k:({a:b for a,b in v.items() if a!="errors"} if isinstance(v,dict) and "errors" in v else v)
                      for k,v in report.items()},indent=2,ensure_ascii=False))

if __name__=="__main__":
    main()
