#![cfg(unix)]
use forge_runtime::{Host, Launch};
use std::time::{Duration, Instant};

#[test]
fn completed_archives_do_not_consume_live_session_capacity() {
    let host = Host::default();
    let dir = std::env::temp_dir();
    let launch = |command: &str| Launch {
        program: "/bin/sh".into(),
        args: vec!["-c".into(), command.into()],
        env: None,
        workspace: Some(dir.clone()),
        profile_id: None,
        name: None,
        is_agent: false,
        cwd: dir.clone(),
        rows: 12,
        cols: 40,
    };
    let mut ids = Vec::new();
    for _ in 0..17 {
        let session = host.create(launch("printf archive-marker")).unwrap();
        let until = Instant::now() + Duration::from_secs(5);
        loop {
            let info = host
                .list()
                .into_iter()
                .find(|info| info.id == session.id)
                .unwrap();
            if info.exit_code == Some(0) && info.archive_bytes.is_some() {
                break;
            }
            assert!(Instant::now() < until, "fixture failed to finish");
            std::thread::sleep(Duration::from_millis(10));
        }
        ids.push(session.id);
    }
    assert_eq!(host.list().len(), 17);
    assert!(host.checkpoint(&ids[0]).is_ok());
    let live = host.create(launch("read -r ignored")).unwrap();
    assert!(live.exit_code.is_none());
    host.terminate(&live.id).unwrap();
    for id in ids {
        host.terminate(&id).unwrap();
    }
    assert!(host.list().is_empty());
}
