#!/usr/bin/env python3
"""Real TUI: s stages a selected file, follows it to STAGED, u returns to CHANGES."""
from pathlib import Path
import os
import subprocess as sp
import tempfile
import time

BIN = Path(__file__).resolve().parents[1] / "target/debug/forge"

with tempfile.TemporaryDirectory(prefix="forge-stage-select-") as temp:
    root = Path(temp, "repo")
    root.mkdir()
    def git(*args):
        r = sp.run(["git", *args], cwd=root, capture_output=True, text=True)
        if r.returncode:
            raise AssertionError(f"git {args}: {r.stderr}")
        return r.stdout.strip()

    git("init", "-qb", "main")
    git("config", "user.name", "Forge Stage Test")
    git("config", "user.email", "stage@example.invalid")
    (root / "a.txt").write_text("base a\n")
    (root / "b.txt").write_text("base b\n")
    git("add", ".")
    git("commit", "-qm", "baseline")
    (root / "a.txt").write_text("changed a\n")
    (root / "b.txt").write_text("changed b\n")
    git("add", "b.txt")  # STAGED group must already exist.

    sock = f"forge-stage-select-{os.getpid()}"
    def tm(*args):
        r = sp.run(["tmux", "-u", "-L", sock, *args], capture_output=True, text=True,
                   env={**os.environ, "LC_ALL": "C.UTF-8",
                        "FORGE_HOME": (str(Path(temp, "cfg")) + "/forge")})
        if r.returncode:
            raise AssertionError(f"tmux {args}: {r.stderr}")
        return r.stdout
    def screen():
        return tm("capture-pane", "-pt", "ui").splitlines()
    def send(*keys):
        tm("send-keys", "-t", "ui", *keys)
        time.sleep(.2)
    def selected_file(side):
        lines = screen()
        try:
            section_y = next(i for i, s in enumerate(lines) if f"{side} (" in s)
            after_y = next(i for i, s in enumerate(lines)
                           if i > section_y and (("STAGED (" in s) if side == "CHANGES"
                                                else ("HISTORY (" in s)))
        except StopIteration:
            return False
        displayed = any("a.txt" in row for row in lines[section_y+1:after_y])
        side = "unstaged" if side == "CHANGES" else "staged"
        # The selected-row arrow is theme-dependent, and status messages
        # briefly replace the selected-row footer after a Git write. The
        # selected file's newly rendered diff is a stronger invariant.
        diff = "\n".join(lines[:9])
        return displayed and f"Diff  {side} · a.txt" in diff

    try:
        tm("-f", "/dev/null", "new-session", "-d", "-s", "ui",
           "-x", "108", "-y", "30", "-c", str(root), str(BIN), "--force-ansi16")
        deadline = time.monotonic() + 8
        while time.monotonic() < deadline and "a.txt" not in "\n".join(screen()):
            time.sleep(.2)
        send("F2")
        send("Home")
        send("j")  # CHANGES heading -> a.txt
        deadline = time.monotonic() + 8
        while time.monotonic() < deadline and not selected_file("CHANGES"):
            time.sleep(.15)
        assert selected_file("CHANGES"), "Could not select CHANGES/a.txt\n"+"\n".join(screen())
        send("Tab")
        send("C-f")
        send("base")
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline and not any("1/1" in row and "base" in row for row in screen()):
            time.sleep(.1)
        assert any("1/1" in row and "base" in row for row in screen()), "\n".join(screen())
        send("Escape")
        send("Tab")
        assert git("diff", "--cached", "--name-only") == "b.txt"
        print("PASS: Ctrl+F finds deleted text without changing staged files")
        send("M-a")
        deadline = time.monotonic() + 9
        while time.monotonic() < deadline:
            if "a.txt" in git("diff", "--cached", "--name-only") and selected_file("STAGED"):
                break
            time.sleep(.15)
        assert selected_file("STAGED"), (
            "Stage succeeded but selected file was lost when it moved to STAGED:\n"
            + "\n".join(screen()))
        print("PASS: Alt+a moves a.txt to STAGED and keeps the same file selected")

        send("M-u")
        deadline = time.monotonic() + 9
        while time.monotonic() < deadline:
            if "a.txt" not in git("diff", "--cached", "--name-only") and selected_file("CHANGES"):
                break
            time.sleep(.15)
        assert selected_file("CHANGES"), (
            "Unstage succeeded but did not return focus to CHANGES/a.txt:\n"
            + "\n".join(screen()))
        assert git("diff", "--cached", "--name-only") == "b.txt", "Other staged file changed"
        print("PASS: Alt+u restores a.txt to CHANGES without touching other staged files")
        def wait_for(marker):
            deadline = time.monotonic() + 8
            while time.monotonic() < deadline:
                if marker in "\n".join(screen()):
                    return
                time.sleep(.1)
            raise AssertionError(marker + "\n" + "\n".join(screen()))

        send("C-k", "Git change summary", "Enter")
        wait_for("Scope: a.txt")
        wait_for("Untracked (0)")
        send("Escape")
        send("M-b")
        wait_for("compare / merge / rebase")
        send("I")
        wait_for("Target only: 0")
        send("Escape")
        send("Escape")
        send("C-k", "Git Reflog", "Enter")
        wait_for("HEAD@{0}")
        send("Enter")
        wait_for("Create recovery/")
        send("Enter")
        wait_for("Confirm")
        send("Escape")
        assert git("branch", "--list", "recovery/*") == ""
        assert git("diff", "--cached", "--name-only") == "b.txt"
        print("PASS: review scope, compare branches and cancel recovery without Git writes")
        send("Escape")
        send("Escape")
        git("commit", "-qam", "current")
        (root / "b.txt").write_text("extra change\n")
        git("commit", "-qam", "extra")
        old_head = git("rev-parse", "HEAD")
        send("C-k", "Commit history", "Enter")
        wait_for("I interactive rebase")
        send("/")
        wait_for("Filter history")
        send("author:Forge sha:" + old_head[:8] + " extra", "Enter")
        wait_for("Commits 1–1")
        send("Enter")
        wait_for("Commit details")
        send("Escape")
        wait_for("Filter: author:Forge")
        assert git("rev-parse", "HEAD") == old_head
        print("PASS: filtered commit history retains the query after viewing details")
        send("Escape")
        send("C-k", "Commit history", "Enter")
        wait_for("I interactive rebase")
        send("Home", "Down", "I")
        wait_for("Oldest first")
        send("Down", "f", "Enter")
        wait_for("Backup: recovery/")
        send("Escape")
        wait_for("fixup")
        assert git("rev-parse", "HEAD") == old_head
        send("Enter", "Enter")
        deadline = time.monotonic() + 8
        while time.monotonic() < deadline and git("rev-parse", "HEAD") == old_head:
            time.sleep(.1)
        wait_for("Git operations")
        assert git("log", "-1", "--format=%s") == "current"
        assert git("rev-parse", "recovery/rebase-" + old_head[:12]) == old_head
        assert (root / "b.txt").read_text() == "extra change\n"
        print("PASS: interactive rebase restores draft, combines commits and backs up HEAD")
        send("Escape")
        git("switch", "-qc", "feature", "HEAD^")
        (root / "a.txt").write_text("feature a\n")
        git("commit", "-qam", "incoming")
        git("switch", "-q", "main")
        git("config", "merge.conflictStyle", "diff3")
        merge = sp.run(["git", "merge", "feature"], cwd=root, capture_output=True)
        assert merge.returncode == 1 and git("ls-files", "-u")
        original = (root / "a.txt").read_bytes()
        send("C-k", "Conflicts", "Enter")
        wait_for("V three-way review")
        send("V")
        wait_for("Base → Ours")
        send("Enter")
        wait_for("Conflict 1/1")
        send("M-4")
        wait_for("No complete conflicts")
        wait_for("base a")
        send("C-z")
        wait_for("Conflict 1/1")
        assert (root / "a.txt").read_bytes() == original and git("ls-files", "-u")
        print("PASS: three-way review and undo Base preserve worktree and index")
        send("Escape")
        send("q")
    finally:
        sp.run(["tmux", "-L", sock, "kill-server"], capture_output=True)
