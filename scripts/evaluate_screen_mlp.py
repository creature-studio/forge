"""Count abstentions as misses. Separately test whole-CLI holdouts."""
import argparse
import json
from pathlib import Path

import numpy as np
from train_screen_mlp import encode, screen_window, train


def score(model, training, tests):
    seen = {encode(r["frame"]["lines"]).tobytes() for r in training}
    matrix = np.zeros((3, 4), dtype=int)
    novel = np.zeros_like(matrix)
    labels = {"idle": 0, "working": 1, "approval": 2, "blocked": 2, "question": 2}
    first, second = np.array(model["first"]), np.array(model["second"])
    for r in tests:
        y = labels[r["label"]]
        x = encode(screen_window(r["frame"]["lines"]))
        z = np.maximum(0, x @ first) @ second * model["scale"] / max(1, np.linalg.norm(x))
        p = np.exp(z - z.max())
        pred = p.argmax() if p.max() / p.sum() >= .65 else 3
        matrix[y, pred] += 1
        if x.tobytes() not in seen:
            novel[y, pred] += 1
            seen.add(x.tobytes())
    for name, m in [("all", matrix), ("distinct unseen", novel)]:
        print(name, f"{m.trace()}/{m.sum()}", "idle/run/wait x idle/run/wait/?", m.tolist())


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--model", type=Path, default=Path(__file__).resolve().parents[1] /
                        "crates/forge-app/src/agent_shadow/screen_mlp.json")
    parser.add_argument("--train", type=Path, nargs="+", required=True)
    parser.add_argument("--test", type=Path, nargs="+", required=True)
    args = parser.parse_args()
    if set(p.resolve() for p in args.train) & set(p.resolve() for p in args.test):
        parser.error("Use separate sessions")
    training = [r for p in args.train for r in json.loads(p.read_text())]
    tests = [r for p in args.test for r in json.loads(p.read_text())]
    model = json.loads(args.model.read_text())
    score(model, training, tests)
    for profile in sorted({r["profile"] for r in tests}):
        print("Excluded from training:", profile)
        rest = [r for r in training if r["profile"] != profile]
        score(train(rest), rest, [r for r in tests if r["profile"] == profile])
