"""Train an independent cursor-row MLP. Only the screen cells enter the network."""
import argparse
import json
import random
import unicodedata
from pathlib import Path

import numpy as np


def encode(line, col):
    x = np.zeros(17 * 35 + 1)
    x[-1] = 1
    cells = line.lstrip(" ")[:5].ljust(5) + ("    " + line.ljust(col + 8))[col:col+12]
    for i, c in enumerate(cells):
        if c != " ":
            x[i*35] = 1
            x[i*35+1+int(c.isalnum())] = 1
            x[i*35+3+ord(c) % 32] = 1
    return x


def examples(path):
    for sample in json.loads(path.read_text()):
        f = sample["frame"]
        t = f["terminal"]
        row, col = t["cursor"]
        assert not t["cursor_hidden"]
        line = f["lines"][row]
        if sample["profile"] == "agent:grok":  # tmux omits wide continuation cells
            line = "".join(c + " " * (unicodedata.east_asian_width(c) in "WF") for c in line)
        phase = sample["phase"]
        label = int(phase not in ("startup", "clear"))
        prompt = sample.get("prompt", "List five colors")
        if label:
            expected = {"wide": "a中 文", "single": "a"}.get(phase, prompt)
            assert expected in line
        else:
            assert "a中 文" not in line and prompt not in line
        yield encode(line, col), label, sample["profile"], phase


def synthetic():
    rng = random.Random(72)
    for _ in range(600):
        prefix = rng.choice([">", "»", "$", "┃", "│ >", "║ »", "→", "›", "λ", "▌"])
        prefix += " " * rng.randint(1, 3)
        text = rng.choice(["Ask anything", "Type your message", "Start typing", "", ""])
        yield encode(prefix + text, len(prefix)), 0
        draft = "".join(rng.choices("abcdxyz012.?- ABCDEF", k=rng.randint(1, 28))).strip() or "z"
        yield encode(prefix + draft, len(prefix) + rng.choice([0, len(draft), rng.randrange(len(draft))])), 1
        log = rng.choice(["Working...", "Esc: stop", "Done", "building", "output ", "error "])
        log += draft
        yield encode(log, len(log)), 2
    # Pair mode placeholders with typed text sharing the same prefix.
    for prefix in ["> ", "┃  ", "› ", "❯ ", "│ > "]:
        for mode in ["Auto mode", "Plan mode", "Edit mode"]:
            yield encode(prefix + mode + ": ready", len(prefix)), 0
            yield encode(prefix + mode, len(prefix + mode)), 1
    # A queue/steer shortcut is placeholder text while a turn is active.
    for prefix in ["│ > ", "┃  ", "› ", "❯ ", "│ ❯ "]:
        for hint in ["Enter 引 导", "Enter steer", "Enter to queue", "Enter to guide"]:
            for _ in range(6):
                yield encode(prefix + hint, len(prefix)), 0
                draft = rng.choice(["Enter", "Enter data", "继 续 ", "abc", "go", "查 看 日 志 "])
                yield encode(prefix + draft, len(prefix) + len(draft)), 1


def train(path):
    data = list(synthetic()) + [v[:2] for v in examples(path)] * 12
    x = np.stack([v[0] for v in data])
    y = np.eye(3)[[v[1] for v in data]]
    rng = np.random.default_rng(42)
    a = rng.normal(0, .08, (x.shape[1], 12))
    b = rng.normal(0, .08, (12, 3))
    for _ in range(400):
        h = np.tanh(x @ a)
        p = np.exp(h @ b)
        grad = (p / p.sum(axis=1, keepdims=True) - y) / len(x)
        a -= .45 * (x.T @ ((grad @ b.T) * (1 - h*h)))
        b -= .45 * (h.T @ grad)
    return dict(first=a.round(6).tolist(), second=b.round(6).tolist())


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("model", type=Path)
    parser.add_argument("--train", type=Path)
    parser.add_argument("--test", type=Path, required=True)
    args = parser.parse_args()
    if args.train:
        if args.train.resolve() == args.test.resolve():
            parser.error("separate sessions required")
        args.model.write_text(json.dumps(train(args.train), separators=(",", ":")) + "\n")
    model = json.loads(args.model.read_text())
    results = {}
    for x, label, profile, phase in examples(args.test):
        p = np.exp(np.tanh(x @ model["first"]) @ model["second"])
        p /= p.sum()
        hit = p[label] >= .7
        results.setdefault(profile, []).append(hit)
        if not hit:
            print(profile, phase, p.round(2))
    for name, hits in results.items():
        print(name, sum(hits), "/", len(hits))
