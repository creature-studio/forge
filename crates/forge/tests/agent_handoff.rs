#![cfg(unix)]
use forge_runtime::{
    launcher::Endpoint,
    unix::{bind, serve, Client, Request, Response},
    Host, Launch, SessionInfo,
};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    os::unix::fs::DirBuilderExt,
    path::Path,
    process::{Command, Output},
    sync::Arc,
    time::{Duration, Instant},
};

const BIN: &str = env!("CARGO_BIN_EXE_forge");

#[test]
fn guarded_worker_launch_waits_for_empty_prompt_and_never_replays() {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path();
    let socket = Endpoint::new(home).unwrap().socket();
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(socket.parent().unwrap())
        .unwrap();
    let listener = bind(&socket).unwrap();
    let host = Arc::new(Host::default());
    let serving = host.clone();
    let server = std::thread::spawn(move || serve(listener, serving).unwrap());
    let leader = host
        .create(Launch {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), "exec cat".into()],
            env: None,
            workspace: Some(home.into()),
            profile_id: Some("agent:codex".into()),
            name: None,
            agent_name: None,
            agent_name_custom: false,
            is_agent: true,
            coordination: Some(forge_runtime::Coordination::Controller {
                group: "test".into(),
            }),
            cwd: home.into(),
            rows: 24,
            cols: 100,
        })
        .unwrap();
    let fixture = home.join("codex");
    std::fs::write(
        &fixture,
        r#"#!/bin/sh
stty -echo
if [ "$DRAFT" = login ]; then
    printf '\033]7501;state=blocked:kind=auth\007\033[23;1H› \033[24;1H? for shortcuts\033[23;3H'
    IFS= read -r answer
    [ "$answer" = finished ] || exit 1
    printf '\033]7501;state=idle\007'
    DRAFT=
fi
printf '\033[?2004h\033[23;1H› %s\033[24;1H? for shortcuts\033[23;3H' "$DRAFT"
while IFS= read -r line; do printf '%s\n' "$line" >> received; done
"#,
    )
    .unwrap();
    std::fs::set_permissions(&fixture, std::fs::Permissions::from_mode(0o700)).unwrap();
    let run = |id: &str, draft: &str| {
        Command::new(BIN)
            .current_dir(home)
            .env("FORGE_HOME", home)
            .env("FORGE_SESSION_ID", &leader.id)
            .env("PATH", format!("{}:/usr/bin:/bin", home.display()))
            .env("DRAFT", draft)
            .args([
                "agent",
                "run",
                "--profile",
                "codex",
                "--task-id",
                id,
                "--team",
                "demo",
                "--message",
                "review",
                "--seconds",
                "2",
            ])
            .output()
            .unwrap()
    };
    host.set_agent_wake(true);
    assert!(!run("missing", "").status.success());
    ok(cli(
        home,
        Some(&leader.id),
        &["init-task", "demo", "--brief", "test context"],
    ));
    host.set_agent_wake(false);
    assert!(!run("disabled", "").status.success());
    assert_eq!(host.list().len(), 1);
    host.set_agent_wake(true);
    let (a, b) = std::thread::scope(|s| {
        let a = s.spawn(|| run("once", ""));
        let b = run("once", "");
        (a.join().unwrap(), b)
    });
    let (good, bad) = if a.status.success() { (a, b) } else { (b, a) };
    let receipt = ok(good);
    assert!(!bad.status.success());
    assert_eq!(receipt["input"], "queued", "{receipt}");
    assert_eq!(receipt["wake"], true);
    assert_eq!(
        host.input_epoch(receipt["worker_id"].as_str().unwrap())
            .unwrap(),
        1
    );
    assert!(!run("once", "").status.success());
    assert_eq!(host.list().len(), 2);
    let draft = ok(run("draft", "my unsent text"));
    assert_eq!(draft["reason"], "ready_timeout");
    assert_eq!(draft["input"], "not_sent");
    assert_eq!(draft["attempt_id"], 0);
    let worker = draft["worker_id"].as_str().unwrap();
    assert_eq!(host.input_epoch(worker).unwrap(), 0);
    let mut client = Client::connect(&socket).unwrap();
    let Response::PromptScreen { epoch, frame } = client
        .call(Request::PromptScreen { id: worker.into() }, &[])
        .unwrap()
        .0
    else {
        panic!()
    };
    host.input(worker, b"x").unwrap();
    assert!(matches!(
        client
            .call(
                Request::InputIfUnchanged {
                    id: worker.into(),
                    epoch,
                    revision: frame.view.revision
                },
                b"oops\r"
            )
            .unwrap()
            .0,
        Response::InputQueued(false)
    ));
    assert_eq!(host.input_epoch(worker).unwrap(), 1);
    let sent = std::fs::read_to_string(home.join("received")).unwrap();
    assert_eq!(sent.lines().count(), 1);
    assert!(sent.starts_with("\x1b[200~review [Forge Worker task once"));
    assert!(sent.contains(receipt["report_file"].as_str().unwrap()));
    assert!(sent.contains("context.json"));
    let c = Some(leader.id.as_str());
    let start = ok(Command::new(BIN)
        .current_dir(home)
        .env("FORGE_HOME", home)
        .env("FORGE_SESSION_ID", &leader.id)
        .env("PATH", format!("{}:/usr/bin:/bin", home.display()))
        .env("DRAFT", "")
        .args(["agent", "start", "--profile", "codex", "--seconds", "3"])
        .output()
        .unwrap());
    assert_eq!(start["ready"], true);
    assert_eq!(
        host.input_epoch(start["worker_id"].as_str().unwrap())
            .unwrap(),
        0
    );
    assert!(!cli(home, c, &["resume", "once"]).status.success());
    let paused = ok(run("paused", "login"));
    assert_eq!(paused["input"], "not_sent");
    assert_eq!(paused["reason"], "agent_blocked");
    let original = paused["worker_id"].as_str().unwrap();
    let count = host.list().len();
    assert_eq!(
        ok(cli(home, c, &["result", "paused"]))["state"]["blocked_reason"],
        "agent_blocked"
    );
    assert!(!cli(home, Some(worker), &["resume", "paused"])
        .status
        .success());
    assert_eq!(
        ok(cli(home, c, &["resume", "paused"]))["reason"],
        "agent_blocked"
    );
    assert_eq!(host.input_epoch(original).unwrap(), 0);
    ok(cli(home, c, &["block", "paused", "--reason", "login"]));
    assert!(!cli(home, c, &["resume", "paused"]).status.success());
    ok(cli(home, c, &["unblock", "paused"]));
    host.input(original, b"finished\r").unwrap();
    let until = Instant::now() + Duration::from_secs(3);
    loop {
        let Response::PromptScreen { frame, .. } = client
            .call(
                Request::PromptScreen {
                    id: original.into(),
                },
                &[],
            )
            .unwrap()
            .0
        else {
            panic!()
        };
        if frame.program_status.phase == Some(forge_runtime::program_status::Phase::Idle)
            && frame.view.bracketed_paste
        {
            break;
        }
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(20));
    }
    let resumed = ok(cli(home, c, &["resume", "paused", "--seconds", "3"]));
    assert_eq!(resumed["input"], "queued", "{resumed}");
    assert_eq!(resumed["worker_id"], original);
    assert_eq!(resumed["attempt_id"], 1);
    assert!(resumed["blocked_reason"].is_null());
    assert!(!cli(home, c, &["resume", "paused"]).status.success());
    assert_eq!(host.input_epoch(original).unwrap(), 2);
    assert_eq!(host.list().len(), count);
    let unchanged = ok(cli(home, c, &["resume", "draft", "--seconds", "1"]));
    assert_eq!(unchanged["input"], "not_sent");
    assert_eq!(host.input_epoch(worker).unwrap(), 1);
    ok(cli(home, c, &["cancel", "draft"]));
    assert!(!cli(home, c, &["resume", "draft"]).status.success());
    for session in host.list() {
        host.terminate(&session.id).unwrap();
    }
    client.call(Request::Shutdown, &[]).unwrap();
    server.join().unwrap();
}

fn launch(host: &Host, home: &Path) -> SessionInfo {
    let env = BTreeMap::from([
        ("FORGE_HOME".into(), home.to_str().unwrap().into()),
        ("FORGE_TEST_BIN".into(), BIN.into()),
        ("FORGE_SESSION_ID".into(), "stale-inherited-id".into()),
    ]);
    host.create(Launch {
        program: "/bin/sh".into(),
        args: vec![
            "-c".into(),
            r#""$FORGE_TEST_BIN" agent self; stty -echo; while IFS= read -r input; do printf 'RECEIVED:%s\n' "$input"; done"#.into(),
        ],
        env: Some(env),
        workspace: Some(home.into()),
        profile_id: Some("fixture".into()),
        name: Some("Fixture".into()),
        agent_name: None,
        agent_name_custom: false,
        is_agent: true,
        coordination: None,
        cwd: home.into(),
        rows: 24,
        cols: 80,
    })
    .unwrap()
}

fn verify_child_identity(host: &Host, session: &SessionInfo) {
    let until = Instant::now() + Duration::from_secs(5);
    let mut offset = 0;
    let mut text = Vec::new();
    loop {
        let (info, bytes) = host.read(&session.id, offset, 100).unwrap();
        offset = info.next;
        text.extend(bytes);
        let output = String::from_utf8_lossy(&text);
        for line in output.lines() {
            if let Ok(value) = serde_json::from_str::<Value>(line.trim()) {
                assert_eq!(value["id"], session.id);
                return;
            }
        }
        assert!(
            !info.eof && Instant::now() < until,
            "child identity not reported: {output}"
        );
    }
}

fn cli(home: &Path, id: Option<&str>, args: &[&str]) -> Output {
    let mut command = Command::new(BIN);
    command
        .env("FORGE_HOME", home)
        .env_remove("FORGE_SESSION_ID");
    if let Some(id) = id {
        command.env("FORGE_SESSION_ID", id);
    }
    command.args(["agent"]).args(args).output().unwrap()
}

fn ok(output: Output) -> Value {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn isolated_runtime_skill_handoff() {
    let home = tempfile::tempdir().unwrap();
    let endpoint = Endpoint::new(home.path()).unwrap();
    let socket = endpoint.socket();
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(socket.parent().unwrap())
        .unwrap();
    let listener = bind(&socket).unwrap();
    let host = Arc::new(Host::default());
    let serving = host.clone();
    let server = std::thread::spawn(move || serve(listener, serving).unwrap());

    let controller = launch(&host, home.path());
    let worker = launch(&host, home.path());
    verify_child_identity(&host, &controller);
    verify_child_identity(&host, &worker);
    // This host has no reminder pump. Neither drafts nor confirmed sends
    // may silently fall back to manual delivery.
    let epoch = host.input_epoch(&worker.id).unwrap();
    for ready in [false, true] {
        let mut command = Command::new(BIN);
        command
            .env("FORGE_HOME", home.path())
            .env("FORGE_SESSION_ID", &controller.id)
            .args([
                "session",
                "send",
                &worker.id,
                "--task-id",
                "needs-wake",
                "--wake",
                "--file-report",
                "--message",
                "Inspect README",
            ]);
        if ready {
            command.arg("--confirm-ready");
        }
        let rejected = command.output().unwrap();
        assert!(!rejected.status.success());
        assert!(String::from_utf8_lossy(&rejected.stderr).contains("Agent wake is unavailable"));
        assert_eq!(host.input_epoch(&worker.id).unwrap(), epoch);
        assert!(!home.path().join("runtime/agent-mailbox").exists());
        assert!(!home.path().join(".forge/dispatch-outbox").exists());
    }
    let c = Some(controller.id.as_str());
    let w = Some(worker.id.as_str());
    assert_eq!(
        ok(cli(home.path(), c, &["list"])).as_array().unwrap().len(),
        2
    );

    let task = [
        "delegate",
        "--id",
        "docs-1",
        "--worker",
        &worker.id,
        "--prompt",
        "Review documentation only",
    ];
    assert_eq!(ok(cli(home.path(), c, &task))["worker"], worker.id);
    assert!(!cli(home.path(), c, &task).status.success());
    assert!(ok(cli(home.path(), c, &["wait", "docs-1", "--seconds", "0"]))["report"].is_null());
    assert_eq!(ok(cli(home.path(), w, &["inbox"]))[0]["id"], "docs-1");
    assert!(!cli(
        home.path(),
        c,
        &[
            "report",
            "docs-1",
            "--status",
            "ready-for-review",
            "--summary",
            "wrong sender"
        ]
    )
    .status
    .success());

    ok(cli(
        home.path(),
        w,
        &[
            "report",
            "docs-1",
            "--status",
            "ready-for-review",
            "--summary",
            "Reviewed headings",
        ],
    ));
    assert_eq!(
        ok(cli(home.path(), c, &["wait", "docs-1", "--seconds", "1"]))["report"]["status"],
        "ready_for_review"
    );
    assert!(ok(cli(home.path(), w, &["inbox"]))
        .as_array()
        .unwrap()
        .is_empty());

    let run_send = |id: &str, ready: bool| {
        let mut command = Command::new(BIN);
        command
            .env("FORGE_HOME", home.path())
            .env("FORGE_SESSION_ID", controller.id.as_str())
            .args([
                "session",
                "send",
                worker.id.as_str(),
                "--task-id",
                id,
                "--message",
                "Inspect README",
            ]);
        if ready {
            command.arg("--confirm-ready");
        }
        command.output().unwrap()
    };
    let send = |id: &str| run_send(id, true);
    assert_eq!(ok(run_send("only-draft", false))["phase"], "draft");
    let draft = |id: &str| {
        cli(
            home.path(),
            c,
            &[
                "draft",
                "--id",
                id,
                "--worker",
                &worker.id,
                "--prompt",
                "Inspect README",
            ],
        )
    };
    assert_eq!(ok(draft("cancelled-draft"))["state"]["phase"], "draft");
    assert!(ok(cli(home.path(), w, &["inbox"]))
        .as_array()
        .unwrap()
        .is_empty());
    assert_eq!(
        ok(cli(home.path(), c, &["cancel", "cancelled-draft"]))["phase"],
        "cancelled"
    );
    assert_eq!(ok(send("cancelled-draft"))["input"], "not_sent");
    assert_eq!(ok(draft("tracked-1"))["state"]["phase"], "draft");
    assert_eq!(
        ok(cli(
            home.path(),
            c,
            &["block", "tracked-1", "--reason", "existing-draft"]
        ))["phase"],
        "waiting_ready"
    );
    assert_eq!(ok(send("tracked-1"))["input"], "not_sent");
    ok(cli(home.path(), c, &["unblock", "tracked-1"]));
    let (a, b) = std::thread::scope(|s| {
        let a = s.spawn(|| ok(send("tracked-1")));
        let b = s.spawn(|| ok(send("tracked-1")));
        (a.join().unwrap(), b.join().unwrap())
    });
    let queued = if a["replayed"] == false {
        assert_eq!(b["replayed"], true);
        a
    } else {
        assert_eq!(b["replayed"], false);
        b
    };
    assert_eq!(queued["task_id"], "tracked-1");
    assert_eq!(queued["input"], "queued");
    assert!(queued["report"].is_null());
    assert_eq!(queued["phase"], "queued");
    assert_eq!(queued["attempt_id"], 1);
    let replay = ok(send("tracked-1"));
    assert_eq!(replay["phase"], "queued");
    assert_eq!(replay["replayed"], true);
    assert!(
        !send("../bad").status.success(),
        "escaping the mailbox must fail"
    );
    let inbox = ok(cli(home.path(), w, &["inbox"]));
    assert_eq!(inbox.as_array().unwrap().len(), 1);
    assert_eq!(inbox[0]["id"], "tracked-1");
    assert_eq!(inbox[0]["attempt_id"], 1);
    assert_eq!(inbox[0]["prompt"], "Inspect README");
    let busy = ok(send("other-task"));
    assert_eq!(busy["phase"], "waiting_ready");
    assert_eq!(busy["blocked_reason"], "worker_busy");
    assert_eq!(busy["input"], "not_sent");
    assert_eq!(
        ok(cli(home.path(), c, &["cancel", "tracked-1"]))["cancel_requested"],
        true
    );
    assert_eq!(
        ok(cli(
            home.path(),
            w,
            &["accept", "tracked-1", "--attempt", "1", "--running"]
        ))["phase"],
        "running"
    );
    let until = Instant::now() + Duration::from_secs(2);
    let mut offset = 0;
    let mut output = Vec::new();
    while Instant::now() < until {
        let (info, chunk) = host.read(&worker.id, offset, 40).unwrap();
        offset = info.next;
        output.extend(chunk);
    }
    let output = String::from_utf8_lossy(&output);
    assert_eq!(
        output
            .matches("RECEIVED:Inspect README [Forge task tracked-1.")
            .count(),
        1,
        "{output}"
    );
    for id in ["../bad", "cancelled-draft", "only-draft", "other-task"] {
        assert!(
            !output.contains(&format!("RECEIVED:Inspect README [Forge task {id}.")),
            "{output}"
        );
    }
    ok(cli(
        home.path(),
        w,
        &[
            "report",
            "tracked-1",
            "--attempt",
            "1",
            "--status",
            "blocked",
            "--summary",
            "Needs review",
        ],
    ));
    let blocked = ok(cli(
        home.path(),
        c,
        &["wait", "tracked-1", "--seconds", "0"],
    ));
    assert_eq!(blocked["report"]["status"], "blocked");
    assert_eq!(blocked["state"]["phase"], "running");
    ok(cli(
        home.path(),
        w,
        &[
            "report",
            "tracked-1",
            "--attempt",
            "1",
            "--status",
            "ready-for-review",
            "--summary",
            "Done",
        ],
    ));
    assert_eq!(
        ok(cli(
            home.path(),
            c,
            &["wait", "tracked-1", "--seconds", "0"]
        ))["state"]["phase"],
        "ready_for_review"
    );
    assert_eq!(ok(send("other-task"))["input"], "queued");
    host.terminate(&worker.id).unwrap();
    // Batch results must work even when no pump/inspect call has run first.
    let pending = ok(cli(home.path(), c, &["results"]));
    assert_eq!(pending.as_array().unwrap().len(), 1);
    assert_eq!(pending[0]["task_id"], "other-task");
    assert_eq!(pending[0]["phase"], "interrupted");
    assert_eq!(pending[0]["reason"], "worker_lost");
    assert!(pending[0]["report"].is_null());
    assert_eq!(ok(cli(home.path(), c, &["results"])), pending);
    ok(cli(
        home.path(),
        c,
        &[
            "ack",
            "other-task",
            "--sequence",
            &pending[0]["sequence"].to_string(),
        ],
    ));
    assert_eq!(ok(cli(home.path(), c, &["results"])), serde_json::json!([]));
    assert_eq!(
        ok(cli(home.path(), c, &["result", "other-task"]))["state"]["phase"],
        "interrupted"
    );
    host.terminate(&controller.id).unwrap();
    let mut client = Client::connect(&socket).unwrap();
    assert!(matches!(
        client.call(Request::Shutdown, &[]).unwrap().0,
        Response::Ok
    ));
    server.join().unwrap();
    let retained = ok(Command::new(BIN)
        .current_dir(home.path())
        .env("FORGE_HOME", home.path())
        .env_remove("FORGE_SESSION_ID")
        .args(["agent", "inspect", "other-task"])
        .output()
        .unwrap());
    assert_eq!(retained["state"]["phase"], "interrupted");
}

const FIXTURE_AGENT: &str = r#"#!/bin/sh
stty -echo
printf '\033[?2004h\033[23;1H\342\200\272 \033[24;1H? for shortcuts\033[23;3H'
while IFS= read -r line; do printf '%s\n' "$line" >> received; done
"#;

fn forge(home: &Path, id: &str, args: &[&str]) -> Output {
    Command::new(BIN)
        .current_dir(home)
        .env("FORGE_HOME", home)
        .env("FORGE_SESSION_ID", id)
        .env("PATH", format!("{}:/usr/bin:/bin", home.display()))
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn ordinary_agent_creates_tracks_and_receives_children_in_isolation() {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().canonicalize().unwrap();
    let home = home.as_path();
    let socket = Endpoint::new(home).unwrap().socket();
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(socket.parent().unwrap())
        .unwrap();
    let listener = bind(&socket).unwrap();
    let host = Arc::new(Host::default());
    let serving = host.clone();
    let server = std::thread::spawn(move || serve(listener, serving).unwrap());
    let fixture = home.join("codex");
    std::fs::write(&fixture, FIXTURE_AGENT).unwrap();
    std::fs::set_permissions(&fixture, std::fs::Permissions::from_mode(0o700)).unwrap();
    host.set_agent_wake(true);

    let ordinary = launch(&host, home);
    let parent = ordinary.id.as_str();
    let created = |id: &str| -> SessionInfo {
        let out = forge(home, id, &["session", "create", "--profile", "codex"]);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).unwrap()
    };
    let first = created(parent);
    let nested = created(&first.id);
    assert!(
        matches!(&first.coordination, Some(forge_runtime::Coordination::Child { parent: p, controller, .. }) if p == parent && controller == parent)
    );
    assert!(
        matches!(&nested.coordination, Some(forge_runtime::Coordination::Child { parent: p, controller, .. }) if p == &first.id && controller == parent)
    );
    assert!(host
        .list()
        .iter()
        .find(|s| s.id == parent)
        .unwrap()
        .coordination
        .is_none());

    let run = |id: &str, task: &str| {
        forge(
            home,
            id,
            &[
                "agent",
                "run",
                "--profile",
                "codex",
                "--task-id",
                task,
                "--message",
                "review",
                "--seconds",
                "3",
            ],
        )
    };
    let receipt = ok(run(parent, "ordinary-task"));
    assert_eq!(receipt["input"], "queued", "{receipt}");
    let worker = receipt["worker_id"].as_str().unwrap();
    let info = host.list().into_iter().find(|s| s.id == worker).unwrap();
    assert!(
        matches!(&info.coordination, Some(forge_runtime::Coordination::Child { parent: p, controller, .. }) if p == parent && controller == parent)
    );
    let ordinary_run = Instant::now() + Duration::from_secs(5);
    while !home.join("received").exists() {
        assert!(Instant::now() < ordinary_run, "task text was not delivered");
        std::thread::sleep(Duration::from_millis(20));
    }

    // The worker publishes its result; only the creating ordinary Agent owns the task.
    let report = home.join(receipt["report_file"].as_str().unwrap());
    std::fs::create_dir_all(report.parent().unwrap()).unwrap();
    let tmp = report.with_extension("tmp");
    std::fs::write(
        &tmp,
        r#"{"task_id":"ordinary-task","attempt":1,"seq":1,"status":"ready_for_review","summary":"done"}"#,
    )
    .unwrap();
    std::fs::rename(&tmp, &report).unwrap();
    let result = ok(cli(home, Some(parent), &["result", "ordinary-task"]));
    assert_eq!(result["state"]["phase"], "ready_for_review", "{result}");
    assert_eq!(result["task"]["controller"], parent);
    assert_eq!(result["task"]["worker"], worker);
    assert!(!cli(home, Some(&first.id), &["result", "ordinary-task"])
        .status
        .success());

    // Non-Agent and exited parents are still refused.
    let plain = host
        .create(Launch {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), "read -r x".into()],
            env: None,
            workspace: Some(home.into()),
            profile_id: None,
            name: None,
            agent_name: None,
            agent_name_custom: false,
            is_agent: false,
            coordination: None,
            cwd: home.into(),
            rows: 24,
            cols: 80,
        })
        .unwrap();
    let before = host.list().len();
    let refused = forge(
        home,
        parent,
        &[
            "session",
            "create",
            "--profile",
            "codex",
            "--parent",
            &plain.id,
        ],
    );
    assert!(!refused.status.success());
    assert_eq!(host.list().len(), before);
    for session in host.list() {
        host.terminate(&session.id).unwrap();
    }
    Client::connect(&socket)
        .unwrap()
        .call(Request::Shutdown, &[])
        .unwrap();
    server.join().unwrap();
}

#[test]
fn agent_naming_in_dispatch_reports_and_rename_preserves_task_ownership() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let socket = Endpoint::new(home).unwrap().socket();
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(socket.parent().unwrap())
        .unwrap();
    let listener = bind(&socket).unwrap();
    let host = Arc::new(Host::default());
    host.set_agent_wake(true);
    let serving = host.clone();
    let server = std::thread::spawn(move || serve(listener, serving).unwrap());
    let leader = host
        .create(Launch {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), "exec cat".into()],
            env: None,
            workspace: Some(home.into()),
            profile_id: Some("agent:codex".into()),
            name: Some("Codex".into()),
            agent_name: None,
            agent_name_custom: false,
            is_agent: true,
            coordination: Some(forge_runtime::Coordination::Controller {
                group: "test".into(),
            }),
            cwd: home.into(),
            rows: 24,
            cols: 100,
        })
        .unwrap();
    let fixture = home.join("codex");
    std::fs::write(
        &fixture,
        "#!/bin/sh\nstty -echo\nprintf '\\033[?2004h\\033[23;1H› \\033[24;1H? for shortcuts\\033[23;3H'\nwhile IFS= read -r line; do printf '%s\\n' \"$line\" >> received; done\n",
    )
    .unwrap();
    std::fs::set_permissions(&fixture, std::fs::Permissions::from_mode(0o700)).unwrap();
    let run_cli = |session: &str, args: &[&str]| {
        Command::new(BIN)
            .current_dir(home)
            .env("FORGE_HOME", home)
            .env("FORGE_SESSION_ID", session)
            .env("PATH", format!("{}:/usr/bin:/bin", home.display()))
            .args(args)
            .output()
            .unwrap()
    };

    // Launch a Worker with explicit --name and verify dispatch receipt includes both ID and name.
    let receipt = ok(run_cli(
        &leader.id,
        &[
            "agent",
            "run",
            "--profile",
            "codex",
            "--name",
            "Vega",
            "--task-id",
            "named-task",
            "--message",
            "Check naming",
            "--seconds",
            "5",
        ],
    ));
    let worker_id = receipt["worker_id"].as_str().unwrap().to_owned();
    assert_eq!(receipt["worker_name"], "Vega", "{receipt}");

    // Duplicate --name in the same controller scope is rejected.
    let dup = run_cli(
        &leader.id,
        &[
            "agent",
            "start",
            "--profile",
            "codex",
            "--name",
            "vega",
            "--seconds",
            "2",
        ],
    );
    assert!(!dup.status.success());

    // Starting another Worker without --name auto-assigns a distinct short name.
    let auto = ok(run_cli(
        &leader.id,
        &["agent", "start", "--profile", "codex", "--seconds", "5"],
    ));
    let auto_name = auto["worker_name"].as_str().unwrap();
    assert!(!auto_name.is_empty() && auto_name != "Vega", "{auto}");

    // Inbox exposes controller_name and worker_name alongside internal IDs.
    let inbox = ok(run_cli(&worker_id, &["agent", "inbox"]));
    assert_eq!(inbox[0]["id"], "named-task");
    assert_eq!(inbox[0]["worker"], worker_id);
    assert_eq!(inbox[0]["worker_name"], "Vega");
    assert_eq!(inbox[0]["controller"], leader.id);
    assert!(inbox[0]["controller_name"].as_str().is_some());

    // Renaming the Worker keeps internal ID and task ownership intact, and updates reports.
    let renamed = ok(run_cli(
        &leader.id,
        &["session", "rename", &worker_id, "Sentinel"],
    ));
    assert_eq!(renamed["id"], worker_id);
    assert_eq!(renamed["agent_name"], "Sentinel");

    let report = home.join(receipt["report_file"].as_str().unwrap());
    let tmp = report.with_extension("tmp");
    std::fs::write(
        &tmp,
        serde_json::json!({
            "task_id": "named-task",
            "attempt": 1,
            "seq": 1,
            "status": "ready_for_review",
            "summary": "Done by Sentinel"
        })
        .to_string(),
    )
    .unwrap();
    std::fs::rename(&tmp, &report).unwrap();

    let results = ok(run_cli(&leader.id, &["agent", "results"]));
    assert_eq!(results[0]["task_id"], "named-task");
    assert_eq!(results[0]["worker"], worker_id);
    assert_eq!(results[0]["worker_name"], "Sentinel");

    let view = ok(run_cli(&leader.id, &["agent", "result", "named-task"]));
    assert_eq!(view["task"]["worker"], worker_id);
    assert_eq!(view["task"]["worker_name"], "Sentinel");
    assert_eq!(view["report"]["summary"], "Done by Sentinel");

    for session in host.list() {
        host.terminate(&session.id).unwrap();
    }
    Client::connect(&socket)
        .unwrap()
        .call(Request::Shutdown, &[])
        .unwrap();
    server.join().unwrap();
}
