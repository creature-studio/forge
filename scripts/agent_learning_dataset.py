"""Quality gates for Forge learning logs. No model or runtime dependencies."""
from collections import Counter, defaultdict
from hashlib import sha256
import random

LABELS = ("idle", "working", "waiting", "done", "failed")
DIM = 8192


def fingerprint(row):
    return sha256(str(row["features"]).encode()).hexdigest()


def review_item(row, reason):
    return {key: row.get(key) for key in
            ("sample_id", "session_id", "prediction", "label")} | {"reason": reason}


def partition(rows):
    """Choose a reproducible, class-covered split using only label counts."""
    sessions = defaultdict(Counter)
    for row in rows:
        sessions[row["session_id"]][row["label"]] += 1
    ids = sorted(sessions)
    n = max(1, round(len(ids) * .15))
    rng = random.Random(42)
    best = None
    cost = float("inf")
    totals = Counter(r["label"] for r in rows)
    for _ in range(256):
        rng.shuffle(ids)
        groups = [ids[2*n:], ids[:n], ids[n:2*n]]
        score = 0
        for group, fraction in zip(groups, (.7, .15, .15)):
            counts = Counter()
            for session in group:
                counts.update(sessions[session])
            if any(not counts[label] for label in LABELS):
                break
            score += sum(abs(counts[k] / totals[k] - fraction) for k in LABELS)
        else:
            if score < cost:
                cost = score
                best = dict(zip(("train", "validation", "test"), groups))
    return best


def prepare(frames, consumed):
    rejected = Counter()
    unique = {}
    conflicts = set()
    unlabeled = {}
    review = []
    for frame in frames:
        x = frame.get("features")
        session = frame.get("session_id")
        if (frame.get("schema") != 1 or not frame.get("sample_id")
                or not isinstance(session, str) or not session.strip()
                or not isinstance(x, list) or not x
                or any(type(i) is not int or not 0 <= i < DIM for i in x)):
            rejected["invalid"] += 1
            continue
        key = tuple(sorted(set(x)))
        row = dict(frame, features=key)
        if row.get("label") is None:
            unlabeled.setdefault(key, row)
            rejected["unlabeled"] += 1
            continue
        if row["label"] not in LABELS or row.get("label_source") not in ("native_osc", "user"):
            rejected["invalid"] += 1
            continue
        if key in conflicts:
            rejected["conflict"] += 1
            continue
        old = unique.get(key)
        if old:
            if old["label"] != row["label"]:
                conflicts.add(key)
                del unique[key]
                rejected["conflict"] += 2
                review.extend(review_item(r, "conflict") for r in (old, row))
                continue
            rejected["duplicate"] += 1
            if old["label_source"] == "user" or row["label_source"] != "user":
                continue
        unique[key] = row

    rows = []
    last = {}
    for row in unique.values():
        group = row["session_id"], row["label"]
        features = set(row["features"])
        if group in last and row["label_source"] != "user":
            previous = last[group]
            if len(previous & features) >= .95 * len(previous | features):
                rejected["similar"] += 1
                continue
        last[group] = features
        rows.append(row)
        if (row["label_source"] == "native_osc" and row.get("prediction") in LABELS
                and row["prediction"] != row["label"]):
            review.append(review_item(row, "native_disagreement"))

    counts = Counter(r["label"] for r in rows)
    sessions = Counter(r["session_id"] for r in rows)
    new = sum(fingerprint(r) not in consumed for r in rows)
    blockers = []
    if new < 300:
        blockers.append("need_300_new")
    if len(sessions) < 10:
        blockers.append("need_10_sessions")
    if max(sessions.values(), default=0) > .3 * len(rows):
        blockers.append("session_over_30_percent")
    for label in LABELS:
        if counts[label] < 20:
            blockers.append("need_20_" + label)
    split = None
    if not blockers:
        split = partition(rows)
        if not split:
            blockers.append("no_class_covered_split_found")
    pending = [r for k, r in unlabeled.items() if k not in unique and k not in conflicts]
    for row in pending:
        if row.get("prediction") in ("waiting", "failed"):
            review.append(review_item(row, "unlabeled_priority_state"))
    report = dict(effective=len(rows), new=new, sessions=len(sessions),
                  labels={k: counts[k] for k in LABELS}, excluded=dict(rejected),
                  sources=dict(Counter(r["label_source"] for r in rows)),
                  blockers=blockers, split=split, review=review[:20])
    return rows, pending, report
