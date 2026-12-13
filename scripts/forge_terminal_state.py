#!/usr/bin/env python3
"""Local advisory terminal-state classifier. No terminal input, network, or approvals."""
import argparse
import collections
import json
import math
import os
from pathlib import Path
import random
import re
import subprocess
import sys
import tempfile
import time

LABELS = ("idle", "working", "blocked")
FEATURES = ("bias", "empty_prompt", "draft", "ready_hint", "spinner", "active_footer",
            "stream", "approval", "auth", "choices", "blocked_footer")
VERSION = 1
HERE = Path(__file__).resolve().parent
DEFAULT_MODEL = HERE / "forge-terminal-model.json"
MAX_CAPTURE = 512 * 1024
ALLOWED_SESSION = re.compile(r"[A-Za-z0-9_-]{1,128}\Z")
EMPTY_PROMPT = re.compile(r"^(?:›|❯|>)\s*$")
PROMPT_DRAFT = re.compile(r"^(?:›|❯|>)\s+\S")
READY = re.compile(r"\b(?:ask codex to do anything|type a message|ask anything|send a message)\b|输入消息|输入你的问题", re.I)
SPINNER = re.compile(r"(?:^[\u2801-\u28ff]|^(?:●|○|◐|◒)\s+(?:running|working|generating))")
ACTIVE = re.compile(r"(?:working|thinking|generating|running)(?:\s+for\b|\s*\.\.\.|…|\s*\([0-9]|$)|(?:esc|ctrl\+c)\s+to\s+(?:cancel|interrupt|stop)|正在(?:生成|运行|思考)", re.I)
APPROVAL = re.compile(r"requesting permission for|run this command\?|approve this action|allow once|trust and continue|是否(?:允许|运行)|需(?:要)?审批", re.I)
AUTH = re.compile(r"sign in to continue|login required|authenticate to continue|enter device code|trust this folder|请先登录|需要登录|信任此文件夹", re.I)
CHOICES = re.compile(r"^\s*(?:[›❯>]\s*)?\d+[.)]\s+(?:yes|no|allow|deny|trust|cancel|是|否|允许|拒绝)", re.I)
BLOCKED_FOOTER = re.compile(r"(?:navigate\s*[·|/]\s*(?:tab|enter)|enter\s+(?:select|confirm)|y/n|等待(?:审批|授权|用户))", re.I)

def digest_rows(lines):
    # Raw terminal text never leaves this process, is not logged, and is not
    # serialized to the model. Only the current/previous clipped window exists.
    return tuple(s.strip()[:360] for s in lines[-14:])

def feature_vector(lines, prior=None):
    rows = digest_rows(lines)
    significant = [s for s in rows if s and not re.fullmatch(r"[─━—=\- ]{4,}", s)]
    composer = significant[-5:]
    action = significant[-9:]
    stream = 0.0
    if prior and rows != prior:
        # The same bottom row changing while a spinner is present is weaker
        # than multiple visible rows moving. Resizes do not imply readiness.
        overlap = collections.Counter(rows) & collections.Counter(prior)
        stream = min(1.0, max(0, len(rows) - sum(overlap.values())) / 4.0)
    return (
        1.0,
        float(any(EMPTY_PROMPT.search(x) for x in composer)),
        float(any(PROMPT_DRAFT.search(x) and not READY.search(x) and not CHOICES.search(x) for x in composer)),
        float(any(READY.search(x) for x in composer)),
        float(any(SPINNER.search(x) for x in action)),
        float(any(ACTIVE.search(x) for x in composer)),
        stream,
        float(any(APPROVAL.search(x) for x in action)),
        float(any(AUTH.search(x) for x in action)),
        min(1.0, sum(bool(CHOICES.search(x)) for x in action) / 2.0),
        float(any(BLOCKED_FOOTER.search(x) for x in composer)),
    )

class Model:
    def __init__(self, weights=None, count=0, source_counts=None):
        self.weights = weights if weights is not None else [[0.0] * len(FEATURES) for _ in LABELS]
        self.count = count
        self.source_counts = source_counts or {}

    def probabilities(self, x):
        raw = [sum(w * v for w, v in zip(weights, x)) for weights in self.weights]
        shift = max(raw)
        scores = [math.exp(v - shift) for v in raw]
        return [v / sum(scores) for v in scores]

    def predict(self, x):
        p = self.probabilities(x)
        best = max(range(len(p)), key=p.__getitem__)
        other = max(p[i] for i in range(len(p)) if i != best)
        kind = LABELS[best]
        # Abstain if cues conflict or there is no evidence for readiness.
        # Idle is never a statement about draft safety or actual completion.
        if self.count == 0:
            return "unknown", p[best], "no_training"
        if kind == "idle" and (not (x[1] or x[3]) or any(x[j] for j in (2, 4, 5, 7, 8, 9, 10))):
            return "unknown", p[best], "no_clear_idle_evidence"
        if kind == "working" and not (x[4] or x[5]):
            return "unknown", p[best], "no_clear_activity_evidence"
        if kind == "blocked" and not (x[7] or x[8] or x[9] or x[10]):
            return "unknown", p[best], "no_clear_blocker_evidence"
        if p[best] < 0.72 or p[best] - other < 0.22:
            return "unknown", p[best], "uncertain"
        return kind, p[best], "classifier"

    def update(self, x, label, source):
        index = LABELS.index(label)
        probabilities = self.probabilities(x)
        step = 0.2 / math.sqrt(1 + self.count / 100.0)
        for k, weights in enumerate(self.weights):
            error = float(k == index) - probabilities[k]
            for j, v in enumerate(x):
                weights[j] += step * (error * v - .002 * weights[j])
        self.count += 1
        self.source_counts[source] = self.source_counts.get(source, 0) + 1

    def save(self, path):
        target = Path(path)
        doc = {"schema": VERSION, "labels": LABELS, "features": FEATURES, "weights": self.weights,
               "training_updates": self.count, "sources": self.source_counts}
        with tempfile.NamedTemporaryFile(mode="w", dir=target.parent, prefix=".forge-model-", delete=False) as f:
            temp = Path(f.name)
            try:
                json.dump(doc, f, indent=2, allow_nan=False)
                f.write("\n")
                f.flush()
                os.fsync(f.fileno())
                f.close()
                temp.replace(target)
            finally:
                temp.unlink(missing_ok=True)

    @classmethod
    def load(cls, path):
        with Path(path).open("rb") as f:
            data = f.read(65537)
        if len(data) > 65536:
            raise ValueError("model exceeds size limit")
        m = json.loads(data)
        if m["schema"] != VERSION or tuple(m["labels"]) != LABELS or tuple(m["features"]) != FEATURES:
            raise ValueError("unsupported model schema")
        ws, count, sources = m["weights"], m["training_updates"], m["sources"]
        if len(ws) != len(LABELS) or any(
            len(w) != len(FEATURES) or not all(isinstance(v, (int, float)) and math.isfinite(v) for v in w)
            for w in ws
        ) or type(count) is not int or count < 0 or not isinstance(sources, dict):
            raise ValueError("invalid model")
        return cls(ws, count, sources)

def read_capture(raw):
    if len(raw) > MAX_CAPTURE:
        raise ValueError("capture exceeds size limit")
    snapshot = json.loads(raw)
    if not isinstance(snapshot, dict) or not isinstance(snapshot.get("lines"), list) or not all(
        isinstance(s, str) for s in snapshot["lines"]
    ):
        raise ValueError("expected a Forge session capture JSON object")
    return snapshot

def capture(binary, session):
    if not ALLOWED_SESSION.fullmatch(session):
        raise ValueError("invalid session ID")
    p = subprocess.run([binary, "session", "capture", session], stdout=subprocess.PIPE,
                       stderr=subprocess.DEVNULL, timeout=4, check=False)
    if p.returncode:
        raise RuntimeError("session unavailable; did not read or write terminal input")
    return read_capture(p.stdout)

def render(model, snapshot, prior=None):
    if snapshot.get("eof"):
        return {"state": "unknown", "confidence": None, "reason": "session_ended", "advisory_only": True}
    kind, confidence, reason = model.predict(feature_vector(snapshot["lines"], prior))
    return {"state": kind, "confidence": round(confidence, 3), "reason": reason, "advisory_only": True}

def watch(args):
    model = Model.load(args.model)
    prev, observed, count, current = None, None, 0, None
    for _ in range(args.count):
        try:
            snap = capture(args.forge, args.session)
            result = render(model, snap, prev)
            prev = digest_rows(snap["lines"])
        except (RuntimeError, ValueError, subprocess.TimeoutExpired):
            result = {"state": "unknown", "confidence": None, "reason": "capture_unavailable", "advisory_only": True}
            prev = None
        kind = result["state"]
        count = count + 1 if kind == observed else 1
        observed = kind
        if kind != "unknown" and kind != current and count < 2:
            shown = {"state": "unknown", "confidence": None, "reason": "awaiting_second_sample", "advisory_only": True}
        else:
            shown = result
        if shown["state"] != current or args.all_samples:
            print(json.dumps(shown, ensure_ascii=False), flush=True)
            current = shown["state"]
        if _ + 1 < args.count:
            time.sleep(args.interval)

def learn_stream(model, stream, target, every=32):
    """Update only a staged model from externally verified numeric evidence."""
    counts = collections.Counter()
    while raw := stream.readline(4097):
        if len(raw) > 4096:
            raise ValueError("label record exceeds size limit")
        item = json.loads(raw)
        x, label, source = item["features"], item["label"], item["source"]
        if item.get("schema") != VERSION or not isinstance(x, list) or len(x) != len(FEATURES) or not all(
            type(v) in (float, int) and math.isfinite(v) and 0 <= v <= 1 for v in x
        ):
            raise ValueError("invalid version or features")
        if label not in LABELS or source not in ("manual_verified", "native_verified"):
            raise ValueError("a verified native or manual label is required")
        predicted = model.predict(x)[0]
        counts["samples"] += 1
        counts["correct_before_update"] += predicted == label
        counts["abstained_before_update"] += predicted == "unknown"
        counts["false_idle_before_update"] += predicted == "idle" and label != "idle"
        model.update(x, label, source)
        if counts["samples"] % every == 0:
            model.save(target)
    if counts["samples"]:
        model.save(target)
    return {**counts, "auto_promoted": False}


def make_parser():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--model", default=str(DEFAULT_MODEL))
    sub = p.add_subparsers(dest="command", required=True)
    sub.add_parser("predict", help="Read one capture JSON object from standard input")
    sub.add_parser("features", help="Read one capture and emit only a numeric feature vector")
    l = sub.add_parser("learn-stream", help="Update a staged model from verified feature-and-label JSON lines")
    l.add_argument("--candidate", required=True)
    w = sub.add_parser("watch", help="Watch a live Forge session read-only")
    w.add_argument("session")
    w.add_argument("--forge", default=str(HERE.parent / "target/debug/forge"))
    w.add_argument("--interval", type=float, default=1.0)
    w.add_argument("--count", type=int, default=30)
    w.add_argument("--all-samples", action="store_true")
    u = sub.add_parser("update", help="Apply one explicitly verified label to a separate candidate model")
    u.add_argument("--label", choices=LABELS, required=True)
    u.add_argument("--source", choices=("manual_verified", "native_verified"), required=True)
    u.add_argument("--candidate", required=True)
    return p

def main():
    parser = make_parser()
    args = parser.parse_args()
    if args.command == "watch":
        if not (math.isfinite(args.interval) and .25 <= args.interval <= 60 and 1 <= args.count <= 3600):
            parser.error("interval must be 0.25–60 s and count must be 1–3600")
        watch(args)
        return
    m = Model.load(args.model)
    if args.command == "learn-stream":
        if Path(args.candidate).resolve() == Path(args.model).resolve():
            parser.error("candidate must be separate from the active model")
        print(json.dumps(learn_stream(m, sys.stdin.buffer, args.candidate), ensure_ascii=False))
        return
    snapshot = read_capture(sys.stdin.buffer.read(MAX_CAPTURE + 1))
    if args.command == "features":
        if snapshot.get("eof"):
            parser.error("cannot export a live feature vector for an ended session")
        print(json.dumps({"schema": VERSION, "features": feature_vector(snapshot["lines"])}))
        return
    if args.command == "predict":
        print(json.dumps(render(m, snapshot)))
        return
    if snapshot.get("eof"):
        parser.error("cannot label an ended session with one of the live classes")
    candidate = Path(args.candidate)
    if candidate.resolve() == Path(args.model).resolve():
        parser.error("candidate must be separate from the active model")
    x = feature_vector(snapshot["lines"])
    before = m.predict(x)[0]
    m.update(x, args.label, args.source)
    m.save(candidate)
    print(json.dumps({"prior_prediction": before, "verified_label": args.label,
                      "candidate_saved": True, "auto_promoted": False}))

if __name__ == "__main__":
    try:
        main()
    except (OSError, RuntimeError, ValueError, TypeError, KeyError) as error:
        print(f"forge terminal classifier: {type(error).__name__}: {error}", file=sys.stderr)
        raise SystemExit(1)
