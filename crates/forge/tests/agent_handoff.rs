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
