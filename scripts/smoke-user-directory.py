#!/usr/bin/env python3
"""Legacy migration is automatic, non-overwriting, and isolated from real HOME."""
import os
from pathlib import Path
import subprocess as sp
import tempfile
import time

binary = Path(__file__).resolve().parents[1] / "target/debug/forge"
with tempfile.TemporaryDirectory(prefix="forge-home-") as temp:
    base = Path(temp)
    home = base / "home"
    legacy = home / ".config" / "forge"
    legacy.mkdir(parents=True)
    project = base / "project"
    project.mkdir()
    (project / "marker.txt").write_text("migration fixture\n")
    (legacy / "config.toml").write_text('terminal_restore = "ask"\nother_option = "preserve"\n')
    (legacy / "keybindings.conf").write_text("# user keys\n")
    (legacy / "syntaxes").mkdir()
    (legacy / "workspaces" / "example").mkdir(parents=True)
    marker = legacy / "workspaces" / "example" / "terminals.json"
    marker.write_bytes(b'{"legacy":"history fixture"}')
    env = {**os.environ, "HOME": str(home), "FORGE_ICONS": "builtin"}
    for key in ("FORGE_HOME", "XDG_CONFIG_HOME"):
        env.pop(key, None)
    sock = "forge-home-" + str(os.getpid())
    def tm(*args, check=True):
        return sp.run(["tmux", "-L", sock, *args], env=env, check=check, capture_output=True, text=True)
    def launch():
        tm("-f", "/dev/null", "new-session", "-d", "-s", "ui", "-x", "120", "-y", "30", "-c", str(project), str(binary))
        for _ in range(100):
            if "marker.txt" in tm("capture-pane", "-pt", "ui").stdout:
                break
            time.sleep(.08)
        else:
            raise AssertionError("Forge startup")
        tm("send-keys", "-t", "ui", "C-q", "Enter")
        for _ in range(100):
            if tm("has-session", "-t", "ui", check=False).returncode:
                return
            time.sleep(.08)
        raise AssertionError("Forge exit")
    try:
        launch()
        new = home / ".forge"
        assert not legacy.exists()
        assert 'other_option = "preserve"' in (new / "config.toml").read_text()
        assert (new / "keybindings.conf").read_text() == "# user keys\n"
        assert (new / "syntaxes").is_dir()
        assert (new / "workspaces" / "example" / "terminals.json").read_bytes() == b'{"legacy":"history fixture"}'
        legacy.mkdir(parents=True)
        (legacy / "config.toml").write_text('other_option = "stale"\n')
        launch()
        assert 'other_option = "preserve"' in (new / "config.toml").read_text()
        assert (legacy / "config.toml").exists()
        env["FORGE_HOME"] = str(base / "override")
        launch()
        assert (base / "override" / "workspaces").is_dir()
        print("PASS: ~/.forge migration preserves config, keys, syntax and history; existing root wins; FORGE_HOME isolated")
    finally:
        tm("kill-server", check=False)
