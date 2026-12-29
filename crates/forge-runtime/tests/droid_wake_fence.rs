//! The handshake/empty-composer UI tests are separate. Exercise the live
//! PTY input fence here: terminal pixels alone cannot prove a draft is empty.
#![cfg(unix)]
use forge_runtime::{program_status::Phase, FrameInfo, FrameRequest, Host, Launch};
use std::time::{Duration, Instant};

#[test]
fn completed_turn_can_wake_until_the_next_input_even_if_pixels_do_not_change() {
    let workspace = tempfile::tempdir().unwrap();
    let host = Host::default();
    let script = r#"
        stty -echo -icanon
        printf '\033]7501;state=idle\033\\'
        dd bs=1 count=1 2>/dev/null >/dev/null
        while [ ! -f redraw ]; do sleep 0.02; done
        printf 'redraw'
        dd bs=1 count=1 2>/dev/null >/dev/null
        printf '\033]7501;state=working\033\\\033]7501;state=done\033\\'
        exec sleep 15"#;
    let session = host
        .create(Launch {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), script.into()],
            profile_id: Some("agent:droid".into()),
            env: None,
            workspace: None,
            name: None,
            agent_name: None,
            agent_name_custom: false,
            is_agent: true,
            coordination: None,
            cwd: workspace.path().into(),
            rows: 20,
            cols: 80,
        })
        .unwrap();
    let id = &session.id;
    let observe = |phase| -> FrameInfo {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut after = None;
        loop {
            let (f, _) = host
                .frame(
                    id,
                    FrameRequest {
                        after_revision: after,
                        wait_ms: 100,
                        scrollback: 0,
                        known_rows: vec![],
                    },
                )
                .unwrap();
            if f.program_status.phase == Some(phase) {
                break f;
            }
            assert!(Instant::now() < deadline, "missing {phase:?}");
            after = Some(f.view.revision);
        }
    };
    let idle = observe(Phase::Idle);
    let epoch = host.input_epoch(id).unwrap();
    assert_eq!(epoch, 0);
    assert!(host
        .droid_input_evidence(id, epoch, idle.view.revision, true)
        .unwrap());
    assert!(!host
        .droid_input_evidence(id, epoch, idle.view.revision, false)
        .unwrap());
    // A previous input must not permanently disqualify an idle Droid.
    host.input(id, b"x").unwrap();
    let epoch = host.input_epoch(id).unwrap();
    let stale = observe(Phase::Idle);
    assert!(!host
        .droid_input_evidence(id, epoch, stale.view.revision, true)
        .unwrap());
    std::fs::write(workspace.path().join("redraw"), "").unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let idle = loop {
        let frame = observe(Phase::Idle);
        if frame.view.revision > stale.view.revision {
            break frame;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(10));
    };
    assert!(host
        .droid_input_evidence(id, epoch, idle.view.revision, true)
        .unwrap());
    assert!(!host
        .droid_input_evidence(id, epoch, idle.view.revision, false)
        .unwrap());
    // Both native transitions are emitted in one write by the child.
    assert!(host
        .input_if_unchanged(id, epoch, idle.view.revision, b"\r")
        .unwrap());
    let done = observe(Phase::Done);
    let revision = done.view.revision;
    let submitted = host.input_epoch(id).unwrap();
    assert!(host
        .droid_input_evidence(id, submitted, revision, false)
        .unwrap());
    // The child sleeps with echo disabled. No new screen pixels appear.
    host.input(id, b" ").unwrap();
    let draft = host.input_epoch(id).unwrap();
    assert!(!host
        .droid_input_evidence(id, submitted, revision, false)
        .unwrap());
    assert!(!host
        .droid_input_evidence(id, draft, revision, false)
        .unwrap());
    assert!(!host
        .input_if_unchanged(id, submitted, revision, b"wake\r")
        .unwrap());
    host.terminate(id).unwrap();
}
