"""Learn a two-frame classifier on top of Forge's frozen screen network."""
import argparse
import json
from pathlib import Path

import numpy as np
from train_screen_mlp import augment, encode, screen_window

ROOT = Path(__file__).resolve().parents[1] / "crates/forge-app/src/agent_shadow"
MODEL = json.loads((ROOT / "screen_mlp.json").read_text())
FIRST = np.array(MODEL["first"])
SECOND = np.array(MODEL["second"])
LABELS = {"idle": 0, "working": 1, "question": 2, "approval": 2, "blocked": 2}


def softmax(z):
    p = np.exp(z - z.max(axis=-1, keepdims=True))
    return p / p.sum(axis=-1, keepdims=True)


def scores(rows):
    x = encode(rows)
    if not x.any():
        return np.zeros(3)
    z = np.maximum(0, x @ FIRST) @ SECOND
    return softmax(z * MODEL["scale"] / np.linalg.norm(x))


def features(previous, current):
    added = [s for s in current if s.strip(" \t\r\n") and s not in previous]
    return np.concatenate([scores(current), scores(previous), scores(added), encode(added)[:4096]])


def sessions(files):
    for path in files:
        session = []
        for f in json.loads(path.read_text()):
            if f["phase"] in ("startup", "idle"):
                if session:
                    yield session
                session = []
            elif not session:
                raise ValueError(f"{path}: missing session start")
            session.append((f["frame"]["lines"], LABELS[f["label"]]))
        if session:
            yield session


def examples(files):
    rng = np.random.default_rng(413)
    frames = [(screen_window(lines), y) for lines, y in augment(rng)]
    for _ in range(120):
        seconds = rng.integers(180)
        busy = [f"• Working ({seconds}s • esc to interrupt)"]
        end = rng.choice(["Worked for", "Completed in", "Finished in", "Ran for"])
        prompt = rng.choice(["❯", "› Ask anything", "Enter a command", "Type here", ""])
        yield features(busy, busy + [f"• {end} {seconds}s", prompt]), 0
        yield features(busy, [f"• Working ({seconds+1}s • esc to interrupt)"]), 1
    for current, y in frames:
        prev, _ = frames[rng.integers(len(frames))]
        # Old output may remain on screen after a transition.
        if rng.random() < .5:
            current = screen_window(prev + current)
        yield features(prev, current), y
    for sequence in sessions(files):
        prev = []
        for lines, y in sequence:
            current = screen_window(lines)
            if prev and current != prev:
                pair = features(prev, current)
                for _ in range(10):
                    yield pair, y
            prev = current


def fit(files):
    rng = np.random.default_rng(82)
    x, y = zip(*examples(files))
    x, y = np.array(x), np.eye(3)[list(y)]
    a = rng.normal(0, .35, (9, 8))
    b = rng.normal(0, .35, (8, 3))
    delta = np.zeros((4096, 3))
    for _ in range(1400):
        ids = rng.integers(len(x), size=64)
        context, changed = x[ids, :9], x[ids, 9:]
        h = np.tanh(context @ a)
        error = (softmax(h @ b + changed @ delta) - y[ids]) / len(ids)
        a -= .12 * (context.T @ ((error @ b.T) * (1 - h*h)))
        b -= .12 * (h.T @ error)
        delta -= .04 * changed.T @ error
    scale = np.abs(delta).max() / 127
    return dict(first=a.tolist(), second=b.tolist(),
                delta=np.rint(delta / scale).astype(int).tolist(), scale=scale)


def evaluate(model, files, stale=False):
    def predict(p):
        return p.argmax() if p.max() >= .65 else 3

    matrices = np.zeros((3, 3, 4), dtype=int)
    for sequence in sessions(files):
        previous = []
        prior_label = None
        for lines, y in sequence:
            transition = prior_label is not None and prior_label != y
            prior_label = y
            if stale and transition:
                # Synthetic stress test: retain the previous footer as a transcript
                # immediately above the active controls. No text-specific rules.
                active = [s for s in lines if s.strip()][-8:]
                lines = previous[-8:] + active
            current = screen_window(lines)
            x = features(previous, current)
            if not previous or not current:
                temporal = x[:3]
            elif current != previous:
                temporal = softmax(np.tanh(x[:9] @ model["first"]) @ model["second"]
                                   + x[9:] @ model["delta"] * model["scale"])
            if not stale or transition:
                for m, p in zip(matrices, [scores(lines), x[:3], temporal]):
                    m[y, predict(p)] += 1
            previous = current
    for name, m in zip(["baseline", "layout", "temporal"], matrices):
        print(name, f"{m.trace()}/{m.sum()}", m.tolist())


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--train", nargs="+", type=Path)
    parser.add_argument("--model", type=Path, default=ROOT / "temporal_mlp.json")
    parser.add_argument("--test", nargs="+", type=Path)
    args = parser.parse_args()
    if args.train:
        if {p.resolve() for p in args.train} & {p.resolve() for p in args.test or []}:
            parser.error("Use separate sessions")
        weights = fit(args.train)
        with args.model.open("x") as out:
            json.dump(weights, out, separators=(",", ":"))
            out.write("\n")
    if args.test:
        model = json.loads(args.model.read_text())
        print("Original replay")
        evaluate(model, args.test)
        print("Synthetic prior footer retained, transitions only")
        evaluate(model, args.test, stale=True)
