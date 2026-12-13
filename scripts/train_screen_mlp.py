"""Train the sidebar screen MLP on reviewed, isolated replay JSON (NumPy only)."""
import argparse
import json
from pathlib import Path

import numpy as np


def screen_window(rows):
    """Select the same visible content window as the Rust screen classifier."""
    end = len(rows)
    while end and not rows[end - 1].strip(" \t\n\x0c\r"):
        end -= 1
    return rows[max(0, end - 16):end]


def encode(lines):
    # Same byte hashing and bottom-relative buckets as screen_mlp.rs.
    x = np.zeros(8192)
    for row, line in enumerate(reversed(lines[-16:])):
        data = b"\x02" + line.encode()[:512].lower().strip(b" \t\r\n") + b"\x03"
        if len(data) == 2:
            continue
        for i in range(len(data) - 2):
            a, b, c = data[i:i+3]
            h = ((a * 257 + b) * 257 + c) * 2654435761
            x[(h >> 20) & 4095] = 1
            x[4096 + (((h ^ ((row // 4 + 1) * 2246822519)) >> 20) & 4095)] = 1
    return x


def transcript_examples(rng):
    """Keep prior turn text fixed while varying what the user can do now."""
    prose = [
        "你好，我在。", "接下来要怎么处理？", "需要我帮你确认哪些改动？",
        "上一次的操作已经取消，可以重新选择。", "可以检查一下变更和当前分支。",
        "这份报告包含几个测试结果，需要的话我可以继续整理。",
        "I can look through the changed files if you want.",
        "Should I review the current changes or start a new task?",
        "The previous command was cancelled. The following items are options.",
        "Here are the results. Which item would you like to work on next?",
        "変更内容とテスト結果を確認しました。次の作業を選べます。",
        "続行しますか？必要なら再度テストを実行できます。",
    ]
    items = ["运行现有测试", "比较当前分支", "按文件查看改动", "检查构建过程",
             "git diff --stat", "cargo check", "pytest -q", "compare the latest results"]
    models = ["Flash Lite", "Search Pro", "Local Model 8B", "Assistant Preview", "Swift 4", "Chat V3"]
    working = ["esc interrupt", "Working…  Esc to stop", "Ctrl+C to cancel", "正在生成… 按 Esc 停止"]
    waiting = ["↑↓ select enter submit esc dismiss", "Allow once | Reject",
               "1. Allow   2. Deny · Enter to confirm", "↑↓ 选择  Enter 确认  Esc 取消"]
    for _ in range(260):
        body = []
        for line in rng.choice(prose, size=int(rng.integers(3, 10))):
            body.extend([f"   {line}", ""])
        start = int(rng.integers(len(body) + 1))
        body[start:start] = ["   - " + line for line in rng.choice(items, size=int(rng.integers(3, 8)))]
        mode = rng.choice(["Build", "Edit", "Plan", "Chat", "Auto"])
        model = rng.choice(models)
        elapsed = rng.choice([f"{rng.integers(1, 50)}s", f"{rng.integers(1, 20)}h {rng.integers(60)}m",
                              f"{rng.integers(1, 25)}m {rng.integers(60)}s"])
        rate = f"{rng.integers(18, 180)}.{rng.integers(10)} tok/s"
        summary = rng.choice([f"{mode} · {model} · {elapsed} · {rate}",
                              f"{model} | {elapsed} | {rate}", ""])
        border = rng.choice(["┃", "│", "▏", ""])
        draft = rng.choice(["", "", "比较一下", "Review the report"])
        editor = [border, f"{border}   {draft}", border, f"{border}   {mode} · {model} · high", border]
        footer = rng.choice(["ctrl+p commands", "tab modes  ? for shortcuts", "Ctrl+K menu",
                             " Commands  ·  296 tokens", ""])
        padding = [""] * int(rng.integers(4))
        rest = ["", "   " + summary, "", *editor, "", footer]
        for label, control in enumerate(["", rng.choice(working), rng.choice(waiting)]):
            yield body + rest + [control] + padding, label


def history_shortcut_examples(rng):
    """Keep history shortcuts present across idle, running and waiting screens."""
    shortcuts = ["Esc again: rewind", "Hit Esc a second time to rewind",
                 "Esc twice to restore a turn", "Press Escape again to revert",
                 "Esc: rewind   Ctrl+R: retry", "undo last turn (Esc)",
                 "按两次 Esc 回退", "Esc で前のターンに戻る", "Undo · History · Help"]
    working = ["⠋ Generating… Esc to interrupt", "Running tools · Ctrl+C to cancel",
               "Waiting for response [stop]", "正在执行… Esc 取消"]
    waiting = ["↑↓ choose   Enter confirm   Esc dismiss", "Permission requested · Allow / Deny",
               "Pick an option · 1. Continue  2. Reject", "↑↓ 选择  Enter 确认"]
    summaries = ["Would you like me to run the tests?", "还需要我检查哪些文件？",
                 "確認したい箇所はありますか？", "The previous task is complete.", ""]
    parts = ["backend", "parser", "tests", "scripts", "docs", "app", "runtime", "src"]
    files = ["config.toml", "workflow.py", "index.ts", "command.rs", "guide.md", "cache.go"]
    for _ in range(180):
        width = int(rng.integers(40, 155))
        body = []
        for i in range(int(rng.integers(5))):
            paths = ["/".join([*rng.choice(parts, size=int(rng.integers(2, 5))), rng.choice(files)])
                     for _ in range(int(rng.integers(1, 5)))]
            line = f"   {i + 1}. " + ", ".join(paths)
            body.extend(line[j:j + width] for j in range(0, len(line), width))
        if rng.random() < .15:
            body[:0] = [rng.choice(working + waiting), ""]
        body.extend(["", rng.choice(summaries), ""])
        prompt = rng.choice([">", "❯", "›", "│ >", "┃", "$"])
        draft = rng.choice(["", "", "检查测试", "show the diff"])
        edge = rng.choice(["─" * width, "━" * width, ""])
        editor = [edge, f"{prompt} {draft}", edge]
        footer = [rng.choice(shortcuts), rng.choice(["? for shortcuts", "Ctrl+K menu", "help · model v2", ""])]
        before_editor = rng.random() < .6
        padding = [""] * int(rng.integers(4))
        for label, control in enumerate(["", rng.choice(working), rng.choice(waiting)]):
            screen = body + ([control] + editor if before_editor else editor + [control])
            yield screen + footer + padding, label


def augment(rng):
    """Vary surrounding text and layout independently of the labelled example."""
    examples = [
        ["Ready", "Enter a command", "New chat", "What can I help with?",
         "Task completed", "Start typing", "Type your message", "Ask a question",
         "Finished", "Command cancelled", "Input", "Done", "How can I help?", ""],
        ["Processing...", "Waiting for server response", "Running tests", "Working",
         "Thinking", "Connecting", "Generating", "Retrying", "Executing command",
         "Loading", "Starting", "Building project", "In progress"],
        ["Allow file edits?", "Permission requested", "Confirm execution",
         "Select an option", "Do you want to proceed?", "Choose an action",
         "Approve this operation?", "Would you like to continue?", "Trust workspace?"],
    ]
    controls = [
        ["", "Help", "Enter to send", "Press ? for shortcuts", "New line", "History"],
        ["Stop", "Ctrl+C to cancel", "Interrupt", "Esc: stop", "Cancel", "Press escape to interrupt"],
        ["Yes / No", "Allow | Reject", "Accept or deny", "Enter to confirm",
         "1. Yes  2. No", "Select    Enter: accept   Esc: reject"],
    ]
    for _ in range(480):
        prefix = rng.choice(["❯ ", "│ ", "> ", "┃ ", "$ ", ""])
        header = rng.choice(["Console", "v2.0", "Tips", "Welcome", "▔"*30, ""])
        footer = rng.choice(["Settings", "Help", "Workspace", "Menu", "git main", "Ctrl+p", ""])
        noise = "".join(rng.choice(list("abcdefghijklmnopqrstuvwxyz /0123456789"), 48))
        for y in range(3):
            body = rng.choice(examples[y])
            if y == 1:
                body = f"{rng.choice(['⠇', '◉', '•', ''])} {body} {rng.integers(30)}s"
            rows = [header, noise, prefix + body, prefix, rng.choice(controls[y]), footer]
            if rng.random() < .5:
                rows[3:4] = ["╭" + "─"*32 + "╮", "│ " + prefix + " "*26 + "│", "╰" + "─"*32 + "╯"]
            if rng.random() < .5:
                rows.append("Ctrl+K:keys   Tab:menu   Enter:send")
            yield rows + [""] * int(rng.integers(4)), y

    # Long menus can push their title out of view. Pair the same numbered
    # transcript with different controls so lists alone don't imply waiting.
    words = "选择 颜色 编译 文件 项目 报告 结果 分析 任务 更新 操作 继续 环境 服务 依赖 配置".split()
    words += "check run build server changes tasks files review help test docs command".split()
    for _ in range(120):
        prefix = rng.choice(["┃  ", "│ ", "  ", "", "▏ "])
        rows = ["Choose a response", ""]
        count = int(rng.integers(2, 8))
        for i in range(count):
            rows.append(f"{i+1}. " + " ".join(rng.choice(words, 4)))
            rows.append("   " + " ".join(rng.choice(words, 12)))
        if rng.random() < .6:
            rows.append(f"{count+1}. Type your own answer")
        controls = [
            rng.choice(["Enter to send", "Ask anything", "Task completed", "Start typing"]),
            rng.choice(["Working... Esc: stop", "Ctrl+C to cancel", "Thinking... interrupt"]),
            rng.choice(["↑↓ select  enter submit  esc dismiss", "enter submit  esc dismiss",
                        "↑↓ navigate   enter choose   esc cancel", "Select   Enter to confirm"]),
        ]
        padding = [""] * int(rng.integers(4))
        for y, control in enumerate(controls):
            yield [prefix + s for s in rows + ["", control, ""]] + padding, y

    # Localized onboarding, and a persistent editor below different turn states.
    for _ in range(90):
        width = int(rng.integers(45, 154))
        top, bottom = "╭" + "─"*width + "╮", "╰" + "─"*width + "╯"
        notice = rng.choice(["Welcome to the CLI", "请在信任之前检查其中的文件以及配置",
                             "Welcome", "Check this directory before continuing"])
        dialog = rng.choice([
            "Please login with your account to continue.\n\n> Login\n  Sign in to a custom deployment\n  Exit",
            "Sign in to continue\n> Sign in\n  Cancel",
            "> 1. 信任此文件夹\n  2. 不信任并退出\n\nEnter 确认 · Esc 退出",
            "> 1. Trust this folder\n  2. Exit\nEnter to confirm · Esc to exit",
            "允许执行此命令吗？\n> 1. 允许\n  2. 拒绝\nEnter 确认 · Esc 取消",
        ])
        padding = [""] * int(rng.integers(4))
        yield [top, "│ " + notice + " │", bottom, ""] + dialog.splitlines() + padding, 2
        draft = rng.choice(["", "a", "问一下", "Review documents", "Working"])
        editor = [rng.choice(["Auto (高) · 允许所有命令", "Auto (High)", ""]), top,
                  "│ > " + draft.ljust(width-3) + "│", bottom,
                  rng.choice(["? 查看帮助", "? for help", "[⏱ 0秒] ? 查看帮助    TMUX"]),
                  "user@host:/project --/-- tokens"]
        yield ["", *editor] + padding, 0
        yield [rng.choice(["Thinking…", "思考中…", "Running command", "Working..."]),
               rng.choice(["Esc to interrupt", "按 Esc 中断", "Esc to cancel"]),
               *editor] + padding, 1

    # Keep hooks, timers and the boxed editor in both phases. A real request
    # can also have a draft instead of the queue shortcut placeholder.
    for _ in range(100):
        width = int(rng.integers(60, 170))
        meta = rng.choice(["Auto (关) · 所有操作需要批准", "Auto (高) · 允许所有命令", "Auto (Low)"])
        context = ["  Hooks UserPromptSubmit · 1 个钩子 · 1 已完成",
                   " ".join(rng.choice(words, 20)), ""]
        tail = ["", meta.ljust(width-12) + "Model (动态)", "╭" + "─"*width + "╮",
                "", "╰" + "─"*width + "╯", f"[⏱ {rng.integers(90)}秒] ? 查看帮助    TMUX ⧉",
                "user@host:/project --/-- tokens"] + [""] * int(rng.integers(3))
        draft = rng.choice(["", "继续", "check status", "a"])
        tail[3] = "│ > " + draft.ljust(width-3) + "│"
        yield context + [rng.choice(["Hello there", "Hooks Stop · 1 已完成", ""])] + tail, 0
        hint = rng.choice(["Enter 引导 · Ctrl+Enter 加入队列", "Enter steer · Ctrl+Enter queue", draft])
        tail[3] = "│ > " + hint.ljust(width-3) + "│"
        phase = rng.choice(["Thinking...", "Streaming...", "Running...", "Generating..."])
        yield context + [f"{chr(rng.integers(0x2801, 0x28ff))} {phase}  (Press ESC to stop)"] + tail, 1


def completion_examples(rng):
    """Keep menu content identical across editing, streaming and selection."""
    commands = ["help", "login", "agent", "model", "init", "clear", "session", "theme"]
    for _ in range(160):
        width = int(rng.integers(55, 166))
        prefix = rng.choice(["/", "/", "@", ":"])
        prompt = rng.choice(["> ", "❯ ", "› "]) + prefix
        editor = (["╭" + "─"*width + "╮", "│ " + prompt.ljust(width-1) + "│",
                   "╰" + "─"*width + "╯"] if rng.random() < .7 else [prompt])
        menu = [rng.choice(["── Commands ──", "Suggestions", "", "可用命令"])]
        for cmd in rng.permutation(commands)[:rng.integers(3, 9)]:
            menu.append((prefix + cmd).ljust(int(rng.integers(12, 32))) +
                        rng.choice(["Open settings in browser", "Change project", "选择模型",
                                    "Manage current session", "View available actions"]))
        if rng.random() < .6:
            editor.insert(0, rng.choice(["Auto (Low) · allow all commands", "Plan mode",
                                         "Auto (高) · 允许所有命令"]).ljust(width-12) + "Model (High)")
        history = [rng.choice(["Done.", "处理完成", "Exit code 0", ""]), ""]
        yield history + editor + menu, 0
        yield history + [rng.choice(["Thinking… Esc to stop", "Working... Ctrl+C to cancel",
                                      "Streaming... (Press ESC to stop)"])] + editor + menu, 1
        yield history + [rng.choice(["Choose an option", "Allow action?", "请选择"])] + menu + [
            rng.choice(["↑↓ select enter submit esc dismiss", "Enter to confirm", "Confirm? [y/n]"])], 2


def train(records):
    rng = np.random.default_rng(42)
    labels = {"idle": 0, "working": 1, "approval": 2, "question": 2, "blocked": 2}
    samples = {}
    for record in records:
        x = encode(record["frame"]["lines"])
        y = labels[record["label"]]
        if not x.any() or samples.setdefault(x.tobytes(), y) != y:
            raise ValueError("Empty frame or conflicting labels")
    x = np.stack([np.frombuffer(k) for k in samples])
    y = np.array(list(samples.values()))
    counts = np.bincount(y, minlength=3)
    if not counts.all():
        raise ValueError("Need examples of all three phases")
    print("Distinct inputs (idle, working, waiting):", counts)
    w = rng.normal(0, .025, (8192, 16))
    v = rng.normal(0, .2, (16, 3))
    # Balanced minibatches, feature dropout and cross-entropy SGD.
    groups = [np.flatnonzero(y == i) for i in range(3)]
    examples = [*augment(rng), *transcript_examples(rng)]
    extra = np.stack([encode(lines) for lines, _ in examples])
    start = len(y)
    x = np.concatenate([x, extra])
    y = np.concatenate([y, [label for _, label in examples]])

    def step(ids, rate):
        batch = x[ids] * (rng.random((len(ids), 8192)) >= .2)
        batch /= np.maximum(1, np.linalg.norm(batch, axis=1, keepdims=True))
        hidden = np.maximum(0, batch @ w)
        logits = hidden @ v
        p = np.exp(logits - logits.max(axis=1, keepdims=True))
        err = (p / p.sum(axis=1, keepdims=True) - np.eye(3)[y[ids]]) / len(ids)
        w[:] -= rate * (batch.T @ ((err @ v.T) * (hidden > 0)))
        v[:] -= rate * (hidden.T @ err)

    for _ in range(1800):
        step(np.concatenate([*(rng.choice(g, 2) for g in groups),
                             rng.integers(start, len(y), 18)]), .35)

    # Fine-tune with the original training frames in every batch. This keeps
    # the new shortcut examples from dominating the earlier layout signal.
    history_start = len(y)
    history = list(history_shortcut_examples(rng))
    x = np.concatenate([x, np.stack([encode(lines) for lines, _ in history])])
    y = np.concatenate([y, [label for _, label in history]])
    for _ in range(120):
        step(np.concatenate([*(rng.choice(g, 2) for g in groups),
                             rng.integers(start, history_start, 12),
                             rng.integers(history_start, len(y), 6)]), .12)

    menu_start = len(y)
    menus = list(completion_examples(rng))
    x = np.concatenate([x, np.stack([encode(lines) for lines, _ in menus])])
    y = np.concatenate([y, [label for _, label in menus]])
    for _ in range(180):
        step(np.concatenate([*(rng.choice(g, 2) for g in groups),
                             rng.integers(start, menu_start, 12),
                             rng.integers(menu_start, len(y), 6)]), .12)

    def quantize(m):
        scale = np.abs(m).max() / 127
        return np.rint(m / scale).astype(int).tolist(), scale

    first, a = quantize(w)
    second, b = quantize(v)
    return dict(first=first, second=second, scale=a*b)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("train", nargs="+", type=Path)
    args = parser.parse_args()
    model = train([r for p in args.train for r in json.loads(p.read_text())])
    with args.out.open("x") as out:
        json.dump(model, out, separators=(",", ":"))
        out.write("\n")
