use super::*;
use forge_runtime::Launch;

fn launch(host: &Host, root: &Path, profile: &str, screen: &str) -> SessionInfo {
    host.create(Launch {
        program:"/bin/sh".into(),
        args:vec!["-c".into(),format!(r#"stty -echo; printf '{screen}'; while IFS= read -r line; do printf '%s\n' "$line" >> {profile}.log; done"#)],
        env:None, workspace:Some(root.into()), profile_id:Some(format!("agent:{profile}")),
        name:None,agent_name:None,agent_name_custom:false,is_agent:true,coordination:None,cwd:root.into(),rows:8,cols:80,
    }).unwrap()
}

fn wait_until(mut condition: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(4);
    while !condition() {
        assert!(Instant::now() < end, "timed out waiting for fixture");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn blocked(store: &Store, me: &SessionInfo, worker: &SessionInfo, id: &str, file: bool) -> Task {
    let mut task = make_task(me, worker, id.into(), "research".into()).unwrap();
    task.tracked = true;
    task.wake = true;
    task.file_report = file;
    let mut state = store.get_or_register(&task, Phase::Queued).unwrap();
    state.attempt = 1;
    if file {
        state.file_report_dir = Some(allocate_file_report(&task).unwrap());
    }
    state.advance(Phase::Queued, "queued").unwrap();
    Store::advance_report(
        &mut state,
        &Report {
            status: Outcome::Blocked,
            summary: "Which source?".into(),
        },
        file,
    )
    .unwrap();
    state
        .advance(state.phase, "late_pty_queue_receipt")
        .unwrap();
    store.save(&task, &state).unwrap();
    task
}

#[test]
fn coalesced_wake_and_decision_reach_only_the_original_ptys() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let store = Store::new(root).unwrap();
    let host = Host::default();
    let leader = launch(
        &host,
        root,
        "agy",
        r"\033[2J\033[4;1H────────────────\033[5;1H> \033[6;1H────────────────\033[7;1H? for shortcuts\033[5;3H",
    );
    let worker = launch(
        &host,
        root,
        "opencode",
        r"\033[?1049h\033[2J\033[2;1H┃\033[3;1H┃  \033[4;1H┃\033[5;1H┃  Build\033[6;1H╹▀▀▀\033[7;1Hctrl+p commands\033[3;4H",
    );
    let other = launch(&host, root, "fixture", "waiting");
    let task = blocked(&store, &leader, &worker, "a", false);
    let second = blocked(&store, &leader, &other, "b", true);
    let mut pump = Pump::default();
    let log = |name: &str| fs::read_to_string(root.join(format!("{name}.log"))).unwrap_or_default();
    wait_until(|| {
        pump.tick(&store, &host);
        log("agy").contains("agent results")
    });
    assert_eq!(store.collect_pending(Some(&leader)).unwrap().len(), 2);
    assert!(store.reply("a", &worker, 2, "bad").is_err());
    assert!(store.reply("a", &leader, 1, "bad").is_err());
    store.reply("a", &leader, 2, "use both").unwrap();
    store.reply("a", &leader, 2, "use both").unwrap();
    assert!(store.reply("a", &leader, 2, "conflict").is_err());
    assert!(store.answer("a", &other).is_err());
    assert_eq!(store.answer("a", &worker).unwrap()["answer"], "use both");
    store.reply("b", &leader, 2, "file answer").unwrap();
    let state = store.state(&second).unwrap();
    let path = publish_decision(&second, &state).unwrap().unwrap();
    assert!(fs::read_to_string(root.join(&path))
        .unwrap()
        .contains("file answer"));
    let decision = root.join(path);
    let bytes = fs::read(&decision).unwrap();
    fs::write(&decision, b"unrelated").unwrap();
    assert!(publish_decision(&second, &state).is_err());
    assert_eq!(fs::read(&decision).unwrap(), b"unrelated");
    fs::write(&decision, bytes).unwrap();
    assert!(!fs::read_dir(decision.parent().unwrap())
        .unwrap()
        .any(|entry| {
            entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".decision-")
        }));
    wait_until(|| {
        pump.tick(&store, &host);
        log("opencode").contains("agent answer a")
    });
    let mut restarted = Pump::default();
    for _ in 0..3 {
        restarted.tick(&store, &host);
    }
    assert_eq!(log("agy").lines().count(), 1);
    assert_eq!(log("opencode").lines().count(), 1);
    assert!(!log("opencode").contains("use both"));
    assert!(pending(&task, &store.state(&task).unwrap()).is_none());
    store
        .report(
            "a",
            &worker,
            &Report {
                status: Outcome::ReadyForReview,
                summary: "done".into(),
            },
            Some(1),
        )
        .unwrap();
    assert!(store.answer("a", &worker).is_err());
    assert!(store.reply("a", &leader, 2, "late").is_err());
    let seq = store.collect_pending(Some(&leader)).unwrap()[0].sequence;
    store.ack_result("a", &leader, seq).unwrap();
    assert!(pending(&task, &store.state(&task).unwrap()).is_none());
    for id in [&leader.id, &worker.id, &other.id] {
        host.terminate(id).unwrap();
    }
}

#[test]
fn no_input_after_typing_or_cancellation() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let host = Host::default();
    let store = Store::new(root).unwrap();
    let leader = launch(&host, root, "agy", "ready");
    let worker = launch(&host, root, "opencode", "waiting");
    let task = blocked(&store, &leader, &worker, "q", false);
    let (frame, _) = host
        .frame(
            &leader.id,
            FrameRequest {
                after_revision: None,
                wait_ms: 0,
                scrollback: 0,
                known_rows: vec![],
            },
        )
        .unwrap();
    let epoch = host.input_epoch(&leader.id).unwrap();
    host.input(&leader.id, b"draft").unwrap();
    assert!(!host
        .input_if_unchanged(&leader.id, epoch, frame.view.revision, b"wake\r")
        .unwrap());
    let state = store.cancel("q", &leader).unwrap();
    assert!(pending(&task, &state).is_none());
    assert!(store.reply("q", &leader, 2, "late").is_err());
    host.terminate(&leader.id).unwrap();
    host.terminate(&worker.id).unwrap();
}

#[test]
fn requires_positive_empty_prompt_evidence() {
    let rows = |s: &str| s.lines().map(str::to_owned).collect::<Vec<_>>();
    for text in [
        "────────────────\n> draft\n────────────────\n? for shortcuts",
        "esc to interrupt\n>\n────────────────\n? for shortcuts",
        "────────────────\n>\n  second line\n────────────────\n? for shortcuts",
        "────────────────\n>\n────────────────\nConfirm?",
    ] {
        assert!(!forge_app::wake_prompt(
            "agent:agy",
            &rows(text),
            (1, 2),
            false
        ));
    }
    assert!(!forge_app::wake_prompt(
        "agent:opencode",
        &rows("┃\n┃  text\n┃\n┃ Build\n╹▀▀\nctrl+p commands"),
        (1, 3),
        true
    ));
}
