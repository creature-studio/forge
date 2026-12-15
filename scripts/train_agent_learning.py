"""Audit local Forge observations or train one isolated, offline candidate."""
import argparse
from collections import defaultdict
from hashlib import sha256
import json
import os
from pathlib import Path
import tempfile

from agent_learning_dataset import DIM, LABELS, fingerprint, prepare, review_item
from export_agent_learning import default_log, merged_frames


def batches(rows, indices):
    import numpy as np

    for start in range(0, len(indices), 64):
        ids = indices[start:start + 64]
        x = np.zeros((len(ids), DIM), dtype=np.float32)
        for i, index in enumerate(ids):
            features = rows[index]["features"]
            x[i, list(features)] = len(features) ** -.5
        yield ids, x


def forward(x, model):
    import numpy as np

    w, b, v, c = model
    hidden = np.maximum(0, x @ w + b)
    logits = hidden @ v + c
    p = np.exp(logits - logits.max(axis=1, keepdims=True))
    return hidden, p / p.sum(axis=1, keepdims=True)


def predict(rows, model):
    import numpy as np

    return np.vstack([forward(x, model)[1] for _, x in batches(rows, range(len(rows)))])


def metrics(rows, predictions):
    # The last column counts absent predictions as misses.
    matrix = [[0] * (len(LABELS) + 1) for _ in LABELS]
    for row, label in zip(rows, predictions, strict=True):
        j = LABELS.index(label) if label in LABELS else len(LABELS)
        matrix[LABELS.index(row["label"])][j] += 1
    per_class = {}
    for i, name in enumerate(LABELS):
        support = sum(matrix[i])
        predicted = sum(row[i] for row in matrix)
        tp = matrix[i][i]
        per_class[name] = dict(support=support, recall=tp / max(1, support),
                               precision=tp / max(1, predicted),
                               f1=2 * tp / max(1, support + predicted))
    return dict(confusion=matrix, per_class=per_class,
                accuracy=sum(matrix[i][i] for i in range(len(LABELS))) / len(rows),
                macro_f1=sum(m["f1"] for m in per_class.values()) / len(LABELS))


def evaluate(rows, model):
    labels = [LABELS[i] for i in predict(rows, model).argmax(axis=1)]
    return metrics(rows, labels)


def fit(train, validation):
    import numpy as np

    rng = np.random.default_rng(42)
    y = np.array([LABELS.index(row["label"]) for row in train])
    weights = len(y) / (len(LABELS) * np.bincount(y))
    w = rng.normal(0, .05, (DIM, 32)).astype("f")
    v = rng.normal(0, .2, (32, len(LABELS))).astype("f")
    model = (w, np.zeros(32, "f"), v, np.zeros(len(LABELS), "f"))
    best_score = -1
    for epoch in range(1, 41):
        for ids, x in batches(train, rng.permutation(len(y))):
            h, delta = forward(x, model)
            delta[np.arange(len(ids)), y[ids]] -= 1
            delta *= (weights[y[ids]] / len(ids))[:, None]
            dh = (delta @ v.T) * (h > 0)
            for param, grad in zip(model, (x.T @ dh, dh.sum(0), h.T @ delta, delta.sum(0))):
                param -= .25 * grad
        result = evaluate(validation, model)
        if result["macro_f1"] > best_score:
            best_score = result["macro_f1"]
            best = tuple(p.copy() for p in model), epoch, result
    return best


def prioritize(pending, model, counts):
    import numpy as np

    ranked = []
    for ids, x in batches(pending, range(len(pending))):
        for i, probs in zip(ids, forward(x, model)[1]):
            first, second = np.argsort(probs)[-2:][::-1]
            margin = float(probs[first] - probs[second])
            label = LABELS[first]
            if margin < .15 or probs[first] < .6:
                item = review_item(pending[i], "uncertain")
                item.update(candidate=label, margin=margin, score=float(probs[first]))
                ranked.append((margin, counts[label], i, item))
    return [entry[-1] for entry in sorted(ranked)[:20]]


def train_candidate(root, rows, pending, report):
    import numpy as np

    subsets = {}
    for name, sessions in report["split"].items():
        members = set(sessions)
        subsets[name] = [row for row in rows if row["session_id"] in members]
    model, epoch, validation = fit(subsets["train"], subsets["validation"])
    if not all(np.isfinite(p).all() for p in model):
        raise ValueError("Non-finite model")
    test = subsets["test"]
    report.update(epoch=epoch, validation=validation, test=evaluate(test, model),
                  recorded_reference=metrics(test, [r.get("prediction") for r in test]),
                  labels_order=LABELS, status="offline_only",
                  uncertain=prioritize(pending, model, report["labels"]))
    root.mkdir(mode=0o700, parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=root) as scratch:
        candidate = Path(scratch) / "bundle"
        candidate.mkdir(mode=0o700)
        np.savez(candidate / "weights.npz", w=model[0], b=model[1], v=model[2], c=model[3])
        (candidate / "report.json").write_text(json.dumps(report, indent=2, allow_nan=False))
        (candidate / "used.json").write_text(json.dumps(sorted(fingerprint(r) for r in rows)))
        target = root / ("candidate-" + Path(scratch).name)
        candidate.rename(target)
    return target


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--input", type=Path, default=default_log())
    parser.add_argument("--train", metavar="PROFILE", help="Train this profile if eligible")
    args = parser.parse_args()
    profiles = defaultdict(list)
    for row in merged_frames(args.input):
        name = row.get("profile")
        if isinstance(name, str) and name.strip() and args.train in (None, name):
            profiles[name].append(row)
    if not profiles:
        raise SystemExit(f"No matching observations at {args.input}")
    for profile, frames in sorted(profiles.items()):
        root = args.input.parent / "candidates" / sha256(profile.encode()).hexdigest()
        used = set()
        for path in root.glob("candidate-*/used.json"):
            used.update(json.loads(path.read_text()))
        rows, pending, report = prepare(frames, used)
        report["profile"] = profile
        if args.train and not report["blockers"]:
            report["candidate"] = str(train_candidate(root, rows, pending, report))
        print(json.dumps(report, ensure_ascii=False))
        if args.train and report["blockers"]:
            raise SystemExit(2)


if __name__ == "__main__":
    os.environ["OPENBLAS_NUM_THREADS"] = "1"
    os.environ["MKL_NUM_THREADS"] = "1"
    main()
