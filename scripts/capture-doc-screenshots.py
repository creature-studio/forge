#!/usr/bin/env python3
"""Capture real Forge screens in a disposable project (Linux, no AI account).
Run after cargo build --locked -p forge:
  python3 scripts/capture-doc-screenshots.py --binary target/debug/forge
Requires tmux, git, Python 3 and the fonts/Pillow used by render-terminal-capture.py.
Neither the real Forge runtime, shell environment nor the default tmux socket is used.
"""
import argparse
from pathlib import Path
import os
import re
import runpy
import shutil
import subprocess
import tempfile
import time

HERE = Path(__file__).resolve().parent
RENDER = runpy.run_path(str(HERE / "render-terminal-capture.py"))["render"]
WIDTH, HEIGHT = 116, 29

RECIPE = '''"""Paint a readable 24-hour activity strip in the terminal."""

from dataclasses import dataclass


@dataclass(frozen=True)
class Band:
    title: str
    shade: str


BANDS = (
    Band("Dawn",    "apricot"),
    Band("Midday",  "butter"),
    Band("Dusk",    "lavender"),
    Band("Night",   "indigo"),
)


def band_for(hour: int) -> Band:
    """Choose a band for a 24-hour clock."""
    if not 0 <= hour < 24:
        raise ValueError("hour must be in 0..23")
    return BANDS[hour // 6]
'''
TESTS = '''from unittest import TestCase
from palette import band_for


class TestPalette(TestCase):
    def test_first_light(self):
        self.assertEqual(band_for(0).title, "Dawn")

    def test_change_of_shift(self):
        self.assertEqual(band_for(12).title, "Dusk")

    def test_hour_boundaries(self):
        with self.assertRaises(ValueError):
            band_for(24)
'''


def run(argv, **kwargs):
    return subprocess.run([str(a) for a in argv], text=True, capture_output=True,
                          timeout=12, check=kwargs.pop("check", True), **kwargs)


def build_fixture(repo, env):
    def write(path, text):
        p = repo / path
        p.parent.mkdir(exist_ok=True, parents=True)
        p.write_text(text, encoding="utf8")
    def git(*args):
        return run(["git", *args], env=env, cwd=repo)
    git("init", "-qb", "main")
    git("config", "user.name", "Daylight Studio")
    git("config", "user.email", "demo@example.invalid")
    write(".gitignore", "__pycache__/\n.forge/\n")
    write("README.md", "# Daylight Studio\n\nA tiny terminal palette for the 24-hour clock.\n\n"
          "## Try the sample\n\n- Inspect the palette and its tests.\n"
          "- Compare the proposed shade names in Git.\n- Run the local test suite.\n")
    write("palette.py", RECIPE.replace('"apricot"', '"amber"').replace('"lavender"', '"mauve"'))
    write("museum.toml", '[display]\nname = "Daylight Studio"\nformat = "24h"\n')
    write("docs/design-notes.md", "# Field notes\n\nFour bands make the day readable at a glance.\n")
    write("samples/day.csv", "hour,band\n00,Dawn\n06,Midday\n12,Dusk\n18,Night\n")
    write("tests/test_palette.py", TESTS.replace("test_first_light", "test_dawn"))
    git("add", ".")
    git("commit", "-qm", "Introduce the daylight palette")
    git("switch", "-qc", "feature/palette")
    write("tests/test_palette.py", TESTS)
    git("add", "tests/test_palette.py")
    write("palette.py", RECIPE)
    return git("status", "--short").stdout


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--binary", type=Path, default=HERE.parent / "target/debug/forge")
    p.add_argument("--output", type=Path, default=HERE.parent / "web/public/assets/current")
    p.add_argument("--frames", type=Path, help="Optional QA directory for real ANSI recordings")
    args = p.parse_args()
    binary, destination = args.binary.resolve(strict=True), args.output.resolve()
    with tempfile.TemporaryDirectory(prefix="forge-gallery-") as folder:
        top = Path(folder)
        home, cfg, runtime = top / "home", top / "settings", top / "run"
        for path in (home, cfg, runtime):
            path.mkdir(mode=0o700)
        repo = home / "examples" / "daylight-studio"
        repo.mkdir(parents=True)
        (home / ".bashrc").write_text("PS1='studio \\$ '\nHISTFILE=/dev/null\n")
        env = {"PATH": "/usr/bin:/bin", "HOME": str(home), "SHELL": "/bin/bash",
               "USER": "studio", "LOGNAME": "studio", "LANG": "C.UTF-8",
               "TERM": "xterm-256color", "COLORTERM": "truecolor", "FORGE_ICONS": "builtin",
               "FORGE_HOME": str(cfg), "XDG_CONFIG_HOME": str(top / "cfg"),
               "XDG_DATA_HOME": str(top / "data"), "XDG_CACHE_HOME": str(top / "cache"),
               "XDG_RUNTIME_DIR": str(runtime), "GIT_CONFIG_NOSYSTEM": "1",
               "GIT_CONFIG_GLOBAL": "/dev/null", "TMPDIR": str(top),
               "GIT_AUTHOR_DATE": "2026-01-12T10:00:00Z", "GIT_COMMITTER_DATE": "2026-01-12T10:00:00Z",
               "PYTHONDONTWRITEBYTECODE": "1", "HISTFILE": "/dev/null"}
        before = build_fixture(repo, env)
        socket = top / "capture.sock"
        def tm(*cmd, check=True):
            return run(["tmux", "-S", socket, *cmd], cwd=repo, env=env, check=check).stdout
        def screen(colour=False):
            return tm("capture-pane", "-pNet" if colour else "-pt", "gallery:0.0")
        def wait(predicate, label):
            until = time.monotonic() + 9
            while time.monotonic() < until:
                s = screen()
                if predicate(s): return s
                time.sleep(.09)
            raise RuntimeError("Not observed: " + label + "\n" + screen())
        def raw(s):
            tm("send-keys", "-t", "gallery:0.0", "-l", "--", s)
            time.sleep(.11)
        def click(label, side=None):
            end = (36 if side == "left" else WIDTH)
            s = wait(lambda x: any(label in row[:end] for row in x.splitlines()), label)
            rows = s.splitlines()
            y = next(i for i, row in enumerate(rows) if label in row[:end])
            x = rows[y].index(label) + min(1, len(label) - 1)
            for suffix in ("M", "m"):
                raw(f"\x1b[<0;{x+1};{y+1}{suffix}")
        captures = []
        def snapshot(name, title, markers):
            s = wait(lambda x: all(t in x for t in markers), name)
            private = [literal for literal in (str(Path.home()), os.environ.get("HOSTNAME", ""),
                       os.environ.get("USER", "")) if len(literal) > 2]
            if any(re.search(re.escape(literal), s, re.I) for literal in private):
                raise RuntimeError("Real user or host information detected in " + name)
            if re.search(r"(?i)(api[_ -]?key|access[_ -]?token|ssh-rsa|@[^ ]+\.com|/home/[^ ]+/tools/)", s):
                raise RuntimeError("Unexpected private-looking content")
            frame = top / (name + ".ansi")
            frame.write_text(screen(True), encoding="utf8")
            if "\x1b[" not in frame.read_text() or len(frame.read_text().splitlines()) != HEIGHT:
                raise RuntimeError("Incomplete or colourless capture")
            output = top / (name + ".webp")
            RENDER(frame, output, title=title)
            captures.append((frame, output))
        try:
            version = run([binary, "--version"], cwd=repo, env=env).stdout.strip()
            print(version)
            tm("-f", "/dev/null", "new-session", "-d", "-s", "gallery",
               "-x", str(WIDTH), "-y", str(HEIGHT), "-c", str(repo), str(binary), "--force-truecolor", ".")
            click("palette.py", side="left")
            snapshot("workspace", "Daylight Studio  /  Workspace",
                     ("palette.py", 'Band("Dawn"', "def band_for"))
            tm("send-keys", "-t", "gallery:0.0", "F2")
            click("palette.py", side="left")
            snapshot("source-control", "Daylight Studio  /  Source Control",
                     ("STAGED", "CHANGES", '"amber"', '"apricot"'))
            raw("\x1b[1;4C")
            wait(lambda x: "AGENT SESSIONS" in x, "Sessions workspace")
            click("+ Shell", side="left")
            wait(lambda x: "bash" in x and ("studio $" in x or "$ " in x), "local shell ready")
            for command in ("clear", "git status --short --branch", "python3 -m unittest discover -s tests -v"):
                raw(command)
                tm("send-keys", "-t", "gallery:0.0", "Enter")
            snapshot("sessions", "Daylight Studio  /  Local shell",
                     ("AGENT SESSIONS", "feature/palette", "test_hour_boundaries", "Ran 3 tests", "OK"))
            assert run(["git", "status", "--short"], env=env, cwd=repo).stdout == before, "Fixture Git state changed"
        finally:
            tm("kill-server", check=False)
            # Terminate only this run's shell(s) under the isolated home. No access to real sessions.
            sq = run([binary, "runtime", "list"], cwd=repo, env=env, check=False)
            for row in sq.stdout.splitlines():
                parts = row.split("\t")
                if len(parts) == 4 and Path(parts[3]) == repo:
                    run([binary, "runtime", "terminate", parts[0]], cwd=repo, env=env, check=False)
            run([binary, "runtime", "stop"], cwd=repo, env=env)
            deadline = time.monotonic() + 3
            while run([binary, "runtime", "status"], cwd=repo, env=env).stdout.strip() != "Not running":
                if time.monotonic() >= deadline:
                    raise RuntimeError("Isolated capture runtime did not stop")
                time.sleep(.1)
        destination.mkdir(parents=True, exist_ok=True)
        for frame, img in captures:
            shutil.copyfile(img, destination / img.name)
            if args.frames:
                args.frames.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(frame, args.frames / frame.name)
        print("Three isolated, colour-preserving real terminal frames written to", destination)

if __name__ == "__main__":
    main()
