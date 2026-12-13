#!/usr/bin/env python3
"""Train the shipped starter weights from labeled, synthetic terminal replays."""
import argparse
import collections
import json
import random

from forge_terminal_state import DEFAULT_MODEL, LABELS, Model, feature_vector

# Ground truth is the fixture's scripted mode, not the classifier's prediction.
# Families stay separated between training and validation.
TRAIN = (
    {
        "idle": ("› Ask Codex to do anything", "context 99% left"),
        "working": ("• Working (2s)", "esc to interrupt"),
        "blocked": ("Run this command?", "› 1. Yes, run command", "2. No, cancel", "enter select"),
    },
    {
        "idle": (">", "? for shortcuts"),
        "working": ("⣟ Generating...", "esc to cancel"),
        "blocked": ("Requesting permission for:", "1. Allow once", "2. Deny"),
    },
    {
        "idle": ("❯", "Send a message"),
        "working": ("○ Running (read files)", "Ctrl+C to cancel"),
        "blocked": ("Sign in to continue", "Enter device code"),
    },
    {
        "idle": (">", "输入消息"),
        "working": ("正在生成回复", "esc to stop"),
        "blocked": ("需审批", "1. 允许", "2. 拒绝"),
    },
)
VALIDATION = (
    {
        "idle": ("›", "Type a message"),
        "working": ("⠴ Working...", "processing output"),
        "blocked": ("Approve this action?", "1. Allow once", "2. Cancel", "Enter confirm"),
    },
    {
        "idle": ("❯", "Ask anything"),
        "working": ("正在运行检查", "⣯ running tool"),
        "blocked": ("请先登录", "需要登录以继续"),
    },
)
UNKNOWN = (
    (("stdout finished printing", "last error resolved"), "quiet output"),
    (("› unfinished user draft", "context left"), "user draft"),
    (("─" * 50, "no visible prompt"), "no prompt"),
    (("⣟", "just a glyph"), "unsupported spinner without enough evidence"),
)

def fixture_groups(groups, seed, n):
    rng = random.Random(seed)
    for family, spec in enumerate(groups):
        for label in LABELS:
            for i in range(n):
                cue = list(spec[label])
                # Keep the first state signal, but sometimes remove optional footer
                # text and vary earlier output/redraws, dimensions and blank rows.
                if len(cue) > 1 and rng.random() < .22:
                    cue.pop()
                lines = [f"prior output {rng.randrange(1000)}" for _ in range(rng.randrange(5))]
                lines += [""] * rng.randrange(3)
                # History can contain quoted discussion of approvals and working panes.
                if rng.random() < .35:
                    lines = ["Earlier explanation: when a client asks for approval"] + lines
                previous = tuple(lines + [""])
                lines += [" " * rng.randrange(5) + row for row in cue]
                if rng.random() < .20:
                    lines += ["", ""]
                if label != "working" and rng.random() > .35:
                    previous = tuple(x.strip() for x in lines[-14:])
                yield (family, i, feature_vector(lines, previous), label)

def fit():
    train = list(fixture_groups(TRAIN, 117, 40))
    model = Model()
    rng = random.Random(512)
    for _ in range(6):
        rng.shuffle(train)
        for _, _, x, y in train:
            model.update(x, y, "synthetic_fixture")
    return model

def evaluate(model):
    counts = collections.Counter()
    by_label = {name: collections.Counter() for name in LABELS}
    heldout = fixture_groups(VALIDATION, 4441, 25)
    for _, _, x, actual in heldout:
        predicted, _, _ = model.predict(x)
        by_label[actual][predicted] += 1
        counts["cases"] += 1
        counts["correct" if actual == predicted else "abstained" if predicted == "unknown" else "wrong"] += 1
        if actual != "idle" and predicted == "idle":
            counts["false_idle"] += 1
    unknown = {name: model.predict(feature_vector(lines))[0] for lines, name in UNKNOWN}
    assert counts["false_idle"] == 0
    assert counts["correct"] > 0.85 * counts["cases"]
    assert unknown["user draft"] == unknown["quiet output"] == unknown["no prompt"] == "unknown"
    return {"scenario": "synthetic held-out families, not live quality estimate",
            "validation": dict(counts), "by_label": {k: dict(v) for k,v in by_label.items()},
            "boundary_cases": unknown}

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", default=str(DEFAULT_MODEL))
    args = parser.parse_args()
    model = fit()
    result = evaluate(model)
    model.save(args.output)
    result["training_updates"] = model.count
    print(json.dumps(result, indent=2))

if __name__ == "__main__":
    main()
