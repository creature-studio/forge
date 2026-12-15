#!/usr/bin/env python3
"""Real PTY smoke for the Orchestrator entry, using a local deterministic Agent."""
from pathlib import Path
import json
import os
import re
import sys
import subprocess as sp
import tempfile
import time

helper = Path(__file__).with_name("smoke-blame.py").resolve()
scope = {"__file__": str(helper)}
exec(compile(helper.read_text().split("\nwith tempfile.TemporaryDirectory", 1)[0], str(helper), "exec"), scope)
Terminal = scope["Terminal"]
binary = scope["BINARY"]

with tempfile.TemporaryDirectory(prefix="forge-orchestrator-") as tmp:
    base = Path(tmp)
    root = base / "workspace"
    root.mkdir()
    bindir = base / "bin"
    bindir.mkdir()
    fixture = """#!/usr/bin/env python3
import json, os, subprocess, sys
from pathlib import Path
kind = Path(sys.argv[0]).name
if sys.argv[1:2] == ["app-server"]:
    for line in sys.stdin:
        request = json.loads(line)
        if request.get("method") == "initialize":
            print(json.dumps({"id": request["id"], "result": {}}), flush=True)
        if request.get("method") == "config/read":
            value = "fixture user instructions" if os.environ.get("FORGE_TEST_CODEX_HAS_ROLE") else None
            print(json.dumps({"id": request["id"], "result": {"config": {"developer_instructions": value}}}), flush=True)
    sys.exit(0)
if os.environ.get("FORGE_ROLE") == "orchestrator":
    record = Path(os.environ["FORGE_TEST_BOOTSTRAP"] + "." + kind)
    job = subprocess.Popen(["sleep", "180"]) if kind == "agy" else None
    record.write_text(json.dumps({"args": sys.argv[1:], "cwd": os.getcwd(), "job": job.pid if job else None}))
    print("ORCHESTRATOR_FIXTURE_READY_" + kind, flush=True)
    native_smoke = os.environ.get("FORGE_SHADOW_NATIVE_SMOKE")
    if kind == "codex" and not native_smoke:
        import time
        while not record.with_suffix(".idle").exists():
            time.sleep(.05)
        print("\\x1b[999;1H\\n› \\n? for shortcuts\\x1b[1A\\x1b[3G", end="", flush=True)
    if native_smoke == "waiting":
        print("• Working (2s • esc to interrupt)", flush=True)
        print("Would you like to run the following command?", flush=True)
        print("  1. Yes, proceed (y)", flush=True)
        print("› 2. No (esc)", flush=True)
        print("Press enter to confirm or esc to cancel", flush=True)
    elif native_smoke:
        print("\\x1b]7501;state=working\\x1b\\\\", end="", flush=True)
        if native_smoke == "draft":
            print("› scratch draft\\r\\n← for agents · ? for shortcuts\\x1b[1A\\x1b[9G", end="", flush=True)
else:
    print("\\x1b[?2004hWORKER_FIXTURE_READY", *sys.argv[1:], flush=True)
for line in sys.stdin:
    prefix = "CONTROLLER_UNEXPECTED_INPUT:" if os.environ.get("FORGE_ROLE") else "WORKER_RECEIVED:"
    text = line.rstrip()
    if os.environ.get("FORGE_ROLE") and kind == "codex" and text.startswith("[Forge] "):
        with record.with_suffix(".received").open("a") as log:
            print(text, file=log)
        continue
    if not os.environ.get("FORGE_ROLE"):
        if not (text.startswith("\\x1b[200~") and text.endswith("\\x1b[201~")):
            print("WORKER_EXPECTED_BRACKETED_PASTE", flush=True)
            continue
        text = text[6:-6]
    print(prefix + text, flush=True)
"""
    for kind in ("codex", "agy"):
        agent = bindir / kind
        agent.write_text(fixture)
        agent.chmod(0o755)
    home = base / "config" / "forge"
    home.mkdir(parents=True)
    (home / "config.toml").write_text('terminal_persistence = "agents"\nconfirm_exit = false\n'
        '[terminal.leader_models]\nagy = "leader-test"\n[terminal.worker_models]\ncodex = "worker-default"\n')
    bootstrap = base / "bootstrap.txt"
    user_home = base / "user"
    user_home.mkdir()
    env = {**os.environ, "PATH": str(bindir) + os.pathsep + os.environ["PATH"],
        "HOME": str(user_home), "CODEX_HOME": str(user_home / ".codex"),
        "CLAUDE_CONFIG_DIR": str(user_home / ".claude"),
        "FORGE_HOME": str(home), "FORGE_ICONS": "builtin", "FORGE_TEST_BOOTSTRAP": str(bootstrap),
        "DISPLAY": "", "WAYLAND_DISPLAY": ""}
    terminal = Terminal(root, env)

    def cli(*args):
        return sp.run([str(binary), *args], env=env, cwd=root, capture_output=True, text=True, timeout=5)

    def wait(predicate, label):
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline:
            screen = terminal.capture()
            if predicate(screen):
                return screen
            time.sleep(.1)
        raise AssertionError(f"Missing {label}:\n{terminal.capture()}")

    def hit(label, sidebar=False, button=0, exact=False):
        def matches(row):
            value = row[:24] if sidebar else row
            if exact:
                # Ignore the group guide and status glyph, retaining the exact worker title.
                return value.strip().lstrip('│•*✓▶!×▎ ').strip() == label
            return label in value
        screen = wait(lambda s: any(matches(r) for r in s.splitlines()), label)
        for y, row in enumerate(screen.splitlines()):
            if matches(row):
                x = row.index(label) + 2
                terminal.send(f"\x1b[<{button};{x};{y+1}M".encode())
                terminal.send(f"\x1b[<{button};{x};{y+1}m".encode())
                return

    # Group indentation and the guide take part of the 24-column sidebar.
    background_label = "Running in back"

    def group_row(row, name, count):
        return re.search(r"[▾▸▹]\s+" + re.escape(name) + r"\s+(?:\(" + str(count) + r"\)|" + str(count) + r"(?=\s|$))", row[:24])

    def has_group(screen, name, count):
        return any(group_row(r,name,count) for r in screen.splitlines())

    def open_group_context(name,count):
        screen=wait(lambda s:has_group(s,name,count),"group "+name)
        row=next(i for i,r in enumerate(screen.splitlines()) if group_row(r,name,count))
        col=screen.splitlines()[row].index(name)+2
        terminal.send(f"\x1b[<2;{col};{row+1}M\x1b[<2;{col};{row+1}m".encode())

    try:
        terminal.send(b"\x1b[1;4C")
        wait(lambda s: "AGENT SESSIONS" in s and "+ Orch" in s, "orchestrator entry")
        hit("+ Orch", True)
        wait(lambda s: "Orchestrator · Codex" in s, "orchestrator profile chooser")
        hit("Orchestrator · Codex")
        native_smoke = os.environ.get("FORGE_SHADOW_NATIVE_SMOKE")
        # A Working badge in the compact viewport can abbreviate the group
        # row's count. The separately tested group assertions stay exact.
        screen = wait(lambda s: "ORCHESTRATOR_FIXTURE_READY" in s and
            (has_group(s,"Orchestrator",1) or bool(native_smoke) and
             any("Orchestrator" in r[:24] and "▾" in r[:24] for r in s.splitlines())),
            "grouped native controller")
        if native_smoke:
            expected = "Waiting" if native_smoke=="waiting" else "Working"
            screen = wait(lambda s: any(expected in r[:24] for r in s.splitlines())
                and (native_smoke != "draft" or os.environ.get("FORGE_AGENT_SHADOW")=="compare"
                     or any("Draft" in r[:24] for r in s.splitlines())),
                "native Working primary badge" + (" with draft" if native_smoke=="draft" else ""))
            if os.environ.get("FORGE_AGENT_SHADOW") == "compare":
                wait(lambda s: any("Screen ?" in r[:24] for r in s.splitlines()) and
                    any("Working" in r[:24] for r in s.splitlines()),
                    "native Working alongside independent screen abstention")
            else:
                assert not any("ML " in r[:24] for r in screen.splitlines())
        elif os.environ.get("FORGE_AGENT_SHADOW") == "compare":
            wait(lambda s: any("Screen ?" in r[:24] for r in s.splitlines()), "opt-in sidebar comparison")
        else:
            assert not any("ML " in r[:24] for r in terminal.capture().splitlines())
        if os.environ.get("FORGE_SHADOW_SMOKE_ONLY") == "1":
            print("PASS: optional sidebar comparison with flag=" + os.environ.get("FORGE_AGENT_SHADOW", "unset"))
            print("\n".join(r[:24] for r in terminal.capture().splitlines()[:10]))
            raise SystemExit(0)
        record = json.loads(bootstrap.with_suffix(".txt.codex").read_text())
        assert record["cwd"] == str(root), record
        wait(lambda s: "role configured; no prompt sent" in s, "native role launch notice")
        args = record["args"]
        assert len(args) == 2 and args[0] == "-c", args
        instructions = json.loads(args[1].removeprefix("developer_instructions="))
        assert "You are the Forge orchestrator" in instructions and "skill show orchestrator" in instructions
        assert "--wake" in instructions and "agent reply" in instructions
        assert "agent preferences" in instructions
        assert "agent run --profile" in instructions
        assert "agent resume TASK" in instructions
        assert "agent init-task" in instructions and "--team NAME" in instructions
        assert str(binary) in instructions
        stub = user_home / ".agents" / "skills" / "forge-orchestrator" / "SKILL.md"
        assert not stub.exists(), "Codex role auto-installed a global skill"
        assert cli("skill", "install", "orchestrator", "--agent", "codex").returncode == 0
        assert stub.is_file() and "forge skill show orchestrator" in stub.read_text()
        before = stub.stat().st_mtime_ns
        assert cli("skill", "install", "orchestrator", "--agent", "codex").returncode == 0
        assert before == stub.stat().st_mtime_ns
        manual = cli("skill", "show", "orchestrator")
        assert manual.returncode == 0 and "forge session send" in manual.stdout
        assert cli("skill", "install", "orchestrator", "--agent", "claude").returncode == 0
        assert (user_home / ".claude" / "skills" / "forge-orchestrator" / "SKILL.md").is_file()
        sessions = cli("session", "list")
        assert sessions.returncode == 0, sessions.stderr
        items = json.loads(sessions.stdout)
        assert len(items) == 1 and items[0]["is_agent"] and items[0]["profile_id"] == "agent:codex"
        controller = items[0]
        assert controller["coordination"] == {"Controller": {"group": "Orchestrator"}}, controller
        env["FORGE_SESSION_ID"] = controller["id"]
        assert json.loads(cli("session", "self").stdout)["id"] == controller["id"]
        assert json.loads(cli("agent", "preferences").stdout) == {"user": None, "project": None}
        (home / "ORCHESTRATION.md").write_text("personal guidance")
        (root / ".forge").mkdir(exist_ok=True)
        (root / ".forge" / "ORCHESTRATION.md").write_text("project guidance")
        assert json.loads(cli("agent", "preferences").stdout) == {
            "user": "personal guidance", "project": "project guidance"}
        profiles = cli("session", "profiles")
        assert profiles.returncode == 0 and any(p[0] == "agent:codex" for p in json.loads(profiles.stdout))
        result = cli("session", "create", "--profile", "agent:codex", "--model", "worker-override")
        assert result.returncode == 0, result.stderr
        child = json.loads(result.stdout)
        assert child["id"] != controller["id"]
        assert child["coordination"] == {"Child": {"parent": controller["id"], "controller": controller["id"], "group": "Orchestrator"}}, child
        screen = wait(lambda s: has_group(s,"Orchestrator",2) and
            "ORCHESTRATOR_FIXTURE_READY" in s, "automatic child grouping and unchanged focus")
        def capture_contains(marker):
            result = cli("session", "capture", child["id"])
            return result.returncode == 0 and any(marker in line for line in json.loads(result.stdout)["lines"])
        deadline = time.monotonic() + 5
        while not capture_contains("WORKER_FIXTURE_READY --model worker-override"):
            assert time.monotonic() < deadline, "worker not ready"
            time.sleep(.05)
        sent = cli("session", "send", child["id"], "--no-observe", "--message", "inspect fixture")
        assert sent.returncode == 0, sent.stderr
        deadline = time.monotonic() + 5
        while not capture_contains("WORKER_RECEIVED:inspect fixture"):
            assert time.monotonic() < deadline, "worker did not receive normal message"
            time.sleep(.05)
        team = cli("agent", "init-task", "research", "--brief", "version one")
        assert team.returncode == 0, team.stderr
        context = root / json.loads(team.stdout)["context"]
        assert context.read_text() == "version one"
        sent = cli("session", "send", child["id"], "--task-id", "research-a",
                   "--team", "research", "--wake", "--confirm-ready", "--message", "study A")
        assert sent.returncode == 0, sent.stderr
        receipt = json.loads(sent.stdout)
        assert receipt["wake"] is True
        report = root / receipt["report_file"]
        assert report.parent.parent == context.parent / "results"
        context.write_text("version two")
        assert (report.parent / "context-01.txt").read_text() == "version one"
        if os.environ.get("FORGE_TEST_WORKER_LOST") == "1":
            # Two coexisting subordinate Agents, one immutable task snapshot per send.
            created = cli("session", "create", "--profile", "agent:agy", "--model", "worker-lifecycle")
            assert created.returncode == 0, created.stderr
            peer = json.loads(created.stdout)
            assert peer["coordination"] == child["coordination"]
            wait(lambda s: has_group(s, "Orchestrator", 3), "two distinct Worker sessions")
            receipt_b = cli("session", "send", peer["id"], "--task-id", "research-b",
                            "--team", "research", "--wake", "--confirm-ready", "--message", "study B")
            assert receipt_b.returncode == 0, receipt_b.stderr
            report_b = root / json.loads(receipt_b.stdout)["report_file"]
            assert report_b.parent != report.parent and not report_b.exists()
            assert (report_b.parent / "context-01.txt").read_text() == "version two"
            assert (report.parent / "context-01.txt").read_text() == "version one"
            accepted = sp.run([str(binary), "agent", "accept", "research-b", "--attempt", "1"],
                              env={**env, "FORGE_SESSION_ID":peer["id"]}, cwd=root,
                              capture_output=True, text=True, timeout=5)
            assert accepted.returncode == 0 and json.loads(accepted.stdout)["phase"] == "accepted", accepted
            stopped = cli("runtime", "terminate", peer["id"])
            assert stopped.returncode == 0, stopped.stderr
            # No single-task inspect/result/wait or batch read to drive detection.
            wait(lambda s: "1 pending" in s, "unreported Worker exit in Leader sidebar")
            received = bootstrap.with_suffix(".txt.received")
            assert not received.exists()
            bootstrap.with_suffix(".txt.idle").touch()
            wait(lambda _: received.exists() and "agent results" in received.read_text(),
                 "idle Leader notified about interrupted Worker")
            events = json.loads(cli("agent", "results").stdout)
            assert len(events) == 1 and events[0]["task_id"] == "research-b", events
            event = events[0]
            assert event["phase"] == "interrupted" and event["reason"] == "worker_lost"
            assert event["report"] is None and not report_b.exists()
            assert json.loads(cli("agent", "results").stdout) == events
            assert cli("agent", "ack", "research-b", "--sequence", str(event["sequence"])).returncode == 0
            assert json.loads(cli("agent", "results").stdout) == []
            wait(lambda s: "1 pending" not in s, "cleared interruption")
            assert len(received.read_text().splitlines()) == 1
            assert json.loads(cli("agent", "result", "research-a").stdout)["state"]["phase"] == "queued"
            assert {x["id"] for x in json.loads(cli("session", "list").stdout)} == {controller["id"],child["id"]}
            print("PASS: parallel Workers share versioned context; silent exit notified once, no fabricated report, peer unaffected")
            raise SystemExit(0)
        outcome = dict(task_id="research-a", attempt=1, seq=1, status="blocked", summary="source?")
        report.write_text(json.dumps(outcome))
        wait(lambda s: "1 pending" in s and "Question" in s, "unanswered question in sidebar")
        question = json.loads(cli("agent", "results").stdout)[0]
        reply = cli("agent", "reply", "research-a", "--sequence", str(question["sequence"]), "--answer", "primary")
        assert reply.returncode == 0, reply.stderr
        assert json.loads(next(report.parent.glob("decision-*.json")).read_text())["answer"] == "primary"
        (root / receipt["findings_file"]).write_text("primary evidence")
        report.write_text(json.dumps(dict(outcome, seq=2, status="ready_for_review", summary="done")))
        submission = json.loads(cli("agent", "results").stdout)[0]
        assert submission["findings"] == receipt["findings_file"]
        wait(lambda s: "1 pending" in s and "Review ·" in s, "unreviewed report in sidebar")
        if not env.get("FORGE_SHADOW_NATIVE_SMOKE"):
            received = bootstrap.with_suffix(".txt.received")
            assert not received.exists()
            bootstrap.with_suffix(".txt.idle").touch()
            wait(lambda _: received.exists() and "agent results" in received.read_text(),
                 "automatic Leader notification after returning to an empty prompt")
            assert len(received.read_text().splitlines()) == 1
            assert json.loads(cli("agent", "results").stdout)[0] == submission
            print("PASS: idle Leader received a reminder and the report stayed unread")
        ack = cli("agent", "ack", "research-a", "--sequence", str(submission["sequence"]))
        assert ack.returncode == 0, ack.stderr
        assert json.loads(cli("agent", "results").stdout) == []
        wait(lambda s: "1 pending" not in s and "Review ·" not in s, "ack clears sidebar")
        print("PASS: shared task snapshot, question, decision and findings")
        hit("+ Orch", True)
        hit("Orchestrator · Antigravity")
        wait(lambda s: "ORCHESTRATOR_FIXTURE_READY_agy" in s, "Antigravity controller")
        agy = json.loads(bootstrap.with_suffix(".txt.agy").read_text())
        assert agy["cwd"] == str(root)
        assert agy["args"][:4:2] == ["--add-dir", "--agent"] and agy["args"][4:] == ["--model", "leader-test"], agy
        overlay, role = Path(agy["args"][1]), agy["args"][3]
        assert overlay.parent == home / "orchestrator-assets", overlay
        definition = (overlay / ".agents" / "agents" / (role + ".md")).read_text()
        assert "mainAgent: true" in definition and "subagent: false" in definition
        assert "tools:\n  - view_file\n  - run_command\n" in definition
        assert "permissionMode:" not in definition and "commandExecutionPolicy:" not in definition
        assert instructions in definition
        assert not (root / ".agents").exists()
        assert not (user_home / ".gemini").exists()
        items = json.loads(cli("session", "list").stdout)
        assert len(items) == 3, items
        agy_info = next(x for x in items if x["profile_id"] == "agent:agy")
        assert agy_info["coordination"] == {"Controller": {"group": "Orchestrator 2"}}
        for session in (controller, agy_info):
            result = cli("session", "capture", session["id"])
            assert result.returncode == 0, result.stderr
            assert not any("CONTROLLER_UNEXPECTED_INPUT" in line for line in json.loads(result.stdout)["lines"])
        hit("Codex", True, button=2, exact=True)
        hit("Detach (keep running)")
        wait(lambda s: background_label in s and "Session detached" in s, "worker detached in original group")
        assert any(x["id"] == child["id"] for x in json.loads(cli("session", "list").stdout))
        open_group_context("Orchestrator",2)
        hit("Close group and sessions")
        wait(lambda s: "Close group" in s and "2 sessions" in s, "group close confirmation includes detached worker")
        terminal.send(b"\r")
        wait(lambda s: "Closed group Orchestrator" in s and background_label not in s, "group and detached worker removed")
        remaining = json.loads(cli("session", "list").stdout)
        assert [x["id"] for x in remaining] == [agy_info["id"]], remaining
        print("PASS: group close terminates attached controller and detached worker, keeps another group alive")
        if sys.platform.startswith("linux"):
            assert not Path(f"/proc/{child['pid']}").exists(), child
            assert not Path(f"/proc/{controller['pid']}").exists(), controller
        background_job = json.loads(Path(str(bootstrap) + ".agy").read_text())["job"]
        if sys.platform.startswith("linux"):
            assert Path(f"/proc/{background_job}").exists()
        hit("Lead", True, button=2)
        hit("Detach (keep running)")
        wait(lambda s: background_label in s and "Session detached" in s, "remaining agent detached")
        hit(background_label, True, button=2)
        hit("Close session")
        wait(lambda s: "A running process" in s, "detached close confirmation")
        terminal.send(b"\r")
        wait(lambda s: "Closed retained session" in s and background_label not in s, "detached agent closed directly")
        assert json.loads(cli("session", "list").stdout) == []
        if sys.platform.startswith("linux"):
            assert not Path(f"/proc/{agy_info['pid']}").exists(), agy_info
            stat = Path(f"/proc/{background_job}/stat")
            try:
                assert stat.read_text().rsplit(")", 1)[1].split()[0] in ("Z", "X")
            except FileNotFoundError:
                pass
        print("PASS: direct close of a detached session reaps the original process")
        assert not (home / "session-links").exists(), "unexpected legacy sidecar"
        print("PASS: Codex and Antigravity native roles without initial input, CLI create, group metadata, focus, capture and send")
        print("\n".join(r[:24] for r in screen.splitlines()[:12]))
    finally:
        terminal.close()
        sessions = cli("session", "list")
        if sessions.returncode == 0:
            for info in json.loads(sessions.stdout):
                cli("runtime", "terminate", info["id"])
        cli("runtime", "stop")


    # An existing private developer instruction must not become a CLI
    # argument, and a failed native launch must be visible to the user.
    guarded_home = base / "guarded"
    guarded_home.mkdir()
    (guarded_home / "config.toml").write_text('terminal_persistence = "agents"\nconfirm_exit = false\n')
    terminal = Terminal(root, {**env, "FORGE_HOME": str(guarded_home), "FORGE_TEST_CODEX_HAS_ROLE": "1"})
    try:
        terminal.send(b"\x1b[1;4C")
        hit("+ Orch", True)
        hit("Orchestrator · Codex")
        wait(lambda s: "Cannot configure Orchestrator:" in s and "already has developer instructions" in s,
             "existing Codex instructions protected")
        assert not (guarded_home / "runtime" / "host.sock").exists()
        print("PASS: existing Codex developer instructions were not overwritten or exposed")
    finally:
        terminal.close()

    custom = bindir / "demo"
    custom.write_text(fixture)
    custom.chmod(0o755)
    terminal = Terminal(root, {**env, "FORGE_HOME": str(guarded_home)})
    try:
        terminal.send(b"\x1b[1;4C")
        hit("+ Orch", True)
        hit("Add custom Agent")
        wait(lambda s: "Profile ID" in s, "profile wizard")
        terminal.send(b"demo\r")
        terminal.send(b"\r")
        terminal.send(b"demo --label 'two words'\r")
        wait(lambda s: "Leader arguments" in s, "verified executable")
        terminal.send(b"--role {prompt}\r")
        hit("+ Orch", True)
        hit("Orchestrator · demo")
        wait(lambda s: "ORCHESTRATOR_FIXTURE_READY_demo" in s, "custom Leader")
        args = json.loads(bootstrap.with_suffix(".txt.demo").read_text())["args"]
        assert args[:3] == ["--label", "two words", "--role"] and len(args) == 4
        assert "skill show orchestrator" in args[3]
        terminal.send(b"\x1b[20~")  # F9
        terminal.send(b"\x1b[F")  # End
        wait(lambda s: "Edit Agent" in s, "saved profile")
        terminal.send(b"\r")
        terminal.send(b"2\r")
        terminal.send(b"\r")
        terminal.send(b"\r")
        config_text = (guarded_home / "config.toml").read_text()
        assert 'name = "demo2"' in config_text and '"two words"' in config_text
        terminal.send(b"\x1b[20~")
        terminal.send(b"\x1b[F")
        wait(lambda s: "Edit Agent · demo2" in s, "updated profile")
        terminal.send(b"\r")
        terminal.send(b"\x7f" * 5 + b"\r")
        wait(lambda s: "Remove Agent?" in s, "removal confirmation")
        terminal.send(b"demo\r")
        assert "profiles.demo" not in (guarded_home / "config.toml").read_text()
        wait(lambda s: "ORCHESTRATOR_FIXTURE_READY_demo" in s, "surviving Leader")
        print("PASS: add, launch, edit and remove custom Leader without closing its session")
    finally:
        terminal.close()
        sp.run([str(binary), "runtime", "stop"], cwd=root,
               env={**env, "FORGE_HOME": str(guarded_home)}, capture_output=True, timeout=5)
