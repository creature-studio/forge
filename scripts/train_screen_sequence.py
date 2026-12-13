#!/usr/bin/env python3
"""Fit the optional sequence model to Rust-extracted layout and motion vectors."""
import argparse
from collections import Counter
import json
from pathlib import Path

import numpy as np

from train_screen_mlp import augment


CLASSES = {"idle": 0, "working": 1, "approval": 2}
LABELS = tuple(CLASSES)
NAMES = ["ML Quiet", "ML Run", "ML Wait"]


def synthetic(rng):
    """Vary static wording, placement, styling, and activity independently."""
    pool = [[] for _ in CLASSES]
    for lines, label in augment(rng):
        pool[label].append([s for s in lines if s.strip()])
    words = "review tests configuration file entries helper summary output files".split()
    for run in range(220):
        height = int(rng.integers(26, 45))
        width = int(rng.integers(85, 151))
        alternate = bool(rng.integers(2))
        cursor_visible = bool(rng.integers(2))
        ms = 0
        frames = []
        prior = []
        trajectory = rng.choice([(0, 1, 2, 1, 0), (0, 1, 1, 1, 0), (2, 1, 0, 1, 2)])
        for phase, label in enumerate(trajectory):
            lines = list(pool[label][rng.integers(len(pool[label]))])
            if rng.random() < .32:
                # Insert old UI text inside the new screen.
                lines = prior[-6:] + lines
            cursor = min(height, max(1, height - int(rng.integers(0, 7))))
            place = min(cursor, height - len(lines) + 1)
            place = max(1, place - int(rng.integers(0, min(9, max(1, place)))))
            style = rng.choice(["0", "1", "2", "7"], len(lines), p=[.75, .1, .1, .05])
            count = int(rng.integers(1, 5))
            for step in range(count):
                position = max(1, place - int(label == 1 and step > 0 and rng.random() < .3))
                packet = ["\033[?1049h" if alternate else ""]
                for i, line in enumerate(lines[:height - position + 1]):
                    # The same repeated/repainted text can occur during any state.
                    variation = step and rng.random() < (.48 if label == 1 else .27)
                    extra = " " + str(rng.integers(60)) if variation else ""
                    packet.append(f"\033[{position+i};1H\033[{style[i]}m" + line[:width-6] + extra)
                for i in range(int(rng.integers(3))):
                    if position > 4:
                        packet.append(f"\033[{position-i-2};1H\033[0m" +
                                      " ".join(rng.choice(words, 5)))
                packet.append(f"\033[0m\033[{cursor};4H")
                packet.append("\033[?25h" if cursor_visible else "\033[?25l")
                ms += int(rng.integers(100, 1100))
                frames.append(dict(rows=height, cols=width, ms=ms, phase=str(phase),
                                   label=LABELS[label],
                                   packet="".join(packet)))
            prior = lines
        yield dict(agent=f"synthetic-{run}", frames=frames)


    yield from menu_transitions(rng)
    yield from question_transitions(rng)


def question_transitions(rng):
    """Keep stop hints and interaction instructions across different states."""
    for run in range(180):
        width = int(rng.integers(65, 155))
        height = int(rng.integers(23, 45))
        stop = rng.choice(["Esc stop", "Esc to interrupt", "Ctrl+C to cancel"])
        footer = rng.choice(["Enter choose · Space/1–4", "↑↓ Navigate · Enter confirm",
                             "选择后按 Enter"]) + " · " + stop
        choices = rng.choice(["Review changes", "检查结果", "Run tests", "解释代码",
                              "Update files", "继续执行"], size=4, replace=False)
        details = rng.choice(["Inspect the current workspace", "检查修改并报告问题",
                              "运行测试并汇总结果", "Show the relevant details"], size=4, replace=False)
        lines = [rng.choice(["What would you like to do?", "你希望我怎么继续？", "Select an action"]),
                 ""]
        for i, (choice, detail) in enumerate(zip(choices, details), 1):
            lines.extend([f"\033[1m{i}. {choice}\033[0m" if i == 1 else f"{i}. {choice}",
                          f"   {detail}"])
        lines += [rng.choice(["Or type your own answer...", "输入其他选项", ""]), "", footer]
        for state in (1, 2):
            frames = []
            for step in range(2):
                waiting = state == 2 and step == 1
                log = ["Tool notification → request_input", "  └─ Exit code 0", ""]
                body = log + (lines if waiting else ["Working… " + stop, "", "> "])
                start = height - len(body)
                packet = "\033[?1049h" if run % 2 else ""
                packet += "".join(f"\033[{start+i};1H{s}" for i, s in enumerate(body))
                packet += "\033[?25l" if waiting else f"\033[{start+len(body)-1};3H"
                frames.append(dict(rows=height, cols=width, ms=step*430, phase=str(step),
                                   label=LABELS[2 if waiting else 1], packet=packet))
            yield dict(agent=f"synthetic-question-{run}-{state}", frames=frames[run % 3 == 0:])


def menu_transitions(rng):
    """Replay the same choices after editing, streaming, or a request for input."""
    for run in range(140):
        width = int(rng.integers(76, 158))
        height = int(rng.integers(25, 45))
        prompt = rng.choice(["> ", "❯ ", "│ > ", "┃ "])
        prefix = rng.choice(["/", "/", "@", ":"])
        line = rng.choice(["─", "━", " "]) * (width - 1)
        busy = rng.choice(["Working... Esc to stop", "Thinking… Ctrl+C to cancel",
                           "Streaming... (Press ESC to stop)", "⠴ Running… Esc to interrupt"])
        reply = rng.choice(["Done.", "你好，有什么可以帮忙的？", "Task completed", ""])
        menu = [("› " if i == 0 else "  ") + prefix + name.ljust(24) +
                rng.choice(["Open current project", "Manage settings", "切换目录", "View recent files"])
                for i, name in enumerate(rng.permutation(
                    ["open", "edit", "save", "session", "theme", "model", "tools", "help"]
                )[:rng.integers(3, 9)])]
        menu += ["", rng.choice(["↑↓ navigate · enter select", "Tab complete · Enter select",
                                  "↑/↓ Move · enter Choose · tab Complete"]), "esc to cancel"]
        for label in range(3):
            frames = []
            for step in range(3):
                waiting = label == 2 and step > 0
                status = reply if label == 0 else busy
                if waiting:
                    status = rng.choice(["Choose an option", "Allow action?", "请选择", ""])
                text = prompt + (prefix if step else "")
                lines = [reply, "", status, line, text, line]
                if waiting:
                    lines = lines[:4]
                if step:
                    lines += menu.copy()
                    if step == 2:
                        lines[-len(menu)] = "  " + menu[0][2:]
                        lines[1-len(menu)] = "› " + menu[1][2:]
                start = height - len(lines)
                packet = "".join(f"\033[{start+i};1H{s}" for i, s in enumerate(lines))
                # Balance both screen buffers, including cold-start samples.
                if (run + run // 4) % 2:
                    packet = "\033[?1049h" + packet
                packet += ("\033[?25l" if waiting else f"\033[{start+4};{len(text)+1}H")
                frames.append(dict(rows=height, cols=width, ms=step*320, phase=str(int(step > 0)),
                                   label=LABELS[1 if label == 2 and not step else label], packet=packet))
            yield dict(agent=f"synthetic-menu-{run}-{label}", frames=frames)
            # A restored pane or a pause longer than the history window
            # can leave the popup as the very first observed frame.
            if run % 4 == 0:
                yield dict(agent=f"synthetic-cold-{run}-{label}", frames=frames[1:])


def read(paths):
    rows = []
    for path in paths:
        rows.extend(json.loads(line) for line in path.read_text().splitlines() if line.startswith("{"))
    if not rows:
        raise ValueError("no Rust replay records")
    return rows


def fit(rows, hidden_units=16, seed=44):
    rng = np.random.default_rng(seed)
    real = [r for r in rows if not r["agent"].startswith("synthetic-")]
    simulated = [r for r in rows if r["agent"].startswith("synthetic-")]
    x_real, y_real = arrays(real)
    x_sim, y_sim = arrays(simulated)
    # Equal contribution per real phase rather than per repeated spinner frame.
    counts = Counter((r["file"], r["agent"], r["phase"]) for r in real)
    probabilities = np.array([1 / counts[r["file"], r["agent"], r["phase"]] for r in real])
    probabilities /= probabilities.sum()
    first = rng.normal(0, .13, (x_real.shape[1], hidden_units))
    bias = np.zeros(hidden_units)
    second = np.zeros((hidden_units, 3))
    output = np.zeros(3)
    base = .8
    for _ in range(900):
        a = rng.choice(len(real), 24, p=probabilities)
        b = rng.integers(len(simulated), size=72)
        x = np.concatenate((x_real[a], x_sim[b]))
        y = np.concatenate((y_real[a], y_sim[b]))
        hidden = np.tanh(x @ first + bias)
        logits = base * np.log(x[:, :3].clip(.001)) + hidden @ second + output
        p = np.exp(logits - logits.max(axis=1, keepdims=True))
        error = p / p.sum(axis=1, keepdims=True) - y
        grad = error @ second.T * (1 - hidden**2)
        lr = .075 / len(x)
        first -= lr * (x.T @ grad + .15 * first)
        bias -= lr * grad.sum(axis=0)
        second -= lr * (hidden.T @ error + .15 * second)
        output -= lr * error.sum(axis=0)
    return {k: v.round(6).tolist() for k, v in
            dict(first=first, bias=bias, second=second, output=output).items()} | {"base": base}


def arrays(rows):
    return np.array([r["features"] for r in rows]), np.eye(3)[[CLASSES[r["label"]] for r in rows]]


def report(rows, model=None):
    groups = {}
    if model is not None:
        x, _ = arrays(rows)
        logits = (model["base"] * np.log(x[:, :3].clip(.001)) +
                  np.tanh(x @ model["first"] + model["bias"]) @ model["second"] + model["output"])
        p = np.exp(logits - logits.max(axis=1, keepdims=True))
        p /= p.sum(axis=1, keepdims=True)
        for row, scores in zip(rows, p):
            row["sequence"] = NAMES[scores.argmax()] if scores.max() >= .65 else "ML ?"
            row["combined"] = row["baseline"] if row["sequence"] == "ML ?" else row["sequence"]
    for row in rows:
        key = (row["file"], row["agent"], row["phase"])
        groups.setdefault(key, []).append(row)
    for label in CLASSES:
        phases = [frames for frames in groups.values() if frames[0]["label"] == label]
        if not phases:
            continue
        expected = NAMES[CLASSES[label]]
        for field in ("single", "baseline", "sequence", "combined"):
            if all(frames[0].get(field) is None for frames in phases):
                continue
            correct = sum(frames[0][field] == expected for frames in phases)
            stable = sum(all(frame[field] == expected for frame in frames) for frames in phases)
            print(f"{label} {field}: first={correct}/{len(phases)}, throughout={stable}/{len(phases)}")
    draft = [frames[0] for frames in groups.values() if frames[0]["draft"] is not None]
    print(f"composer (unchanged): {sum(r['composer'] == r['draft'] for r in draft)}/{len(draft)}")
    for key, frames in groups.items():
        pairs = {(r["baseline"], r["sequence"]) for r in frames}
        if len(pairs) > 1 or any(baseline is not None and baseline != sequence
                                 for baseline, sequence in pairs):
            print(Path(key[0]).name, *key[1:], frames[0]["label"],
                  " / ".join(sorted(set(str(r["baseline"]) + " → " + r["sequence"] for r in frames))))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    cmd = parser.add_subparsers(dest="command", required=True)
    synth = cmd.add_parser("synthetic")
    synth.add_argument("out", type=Path)
    train = cmd.add_parser("train")
    train.add_argument("out", type=Path)
    train.add_argument("features", nargs="+", type=Path)
    train.add_argument("--hidden", type=int, choices=(16, 32, 64), default=16)
    train.add_argument("--seed", type=int, default=44)
    evaluate = cmd.add_parser("report")
    evaluate.add_argument("replay", nargs="+", type=Path)
    evaluate.add_argument("--model", type=Path)
    args = parser.parse_args()
    if args.command == "synthetic":
        with args.out.open("x") as stream:
            json.dump(list(synthetic(np.random.default_rng(73))), stream, ensure_ascii=False)
    elif args.command == "train":
        model = fit(read(args.features), args.hidden, args.seed)
        with args.out.open("x") as stream:
            json.dump(model, stream, separators=(",", ":"))
            stream.write("\n")
    else:
        report(read(args.replay), json.loads(args.model.read_text()) if args.model else None)


if __name__ == "__main__":
    main()
