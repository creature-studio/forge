//! Opt-in actual Grok startup in a new isolated PTY. No model prompt or account
//! credentials are provided. A blocked authentication root report is proof
//! that native OSC 7501 support negotiated through the real Forge Host.
#![cfg(unix)]
use forge_runtime::{program_status::Phase, FrameRequest, Host, Launch};
use std::{
    collections::BTreeMap,
    fs,
    path::PathBuf,
    time::{Duration, Instant},
};

#[test]
#[ignore = "requires locally installed real Grok CLI; isolated launch, no model prompt"]
fn real_grok_startup_negotiates_native_status_without_outer_windows_identity() {
    let bin = PathBuf::from(
        std::env::var_os("FORGE_REAL_GROK_BIN").expect("point to installed Grok executable"),
    );
    assert!(bin.is_absolute() && bin.is_file());
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let state = temp.path().join("state");
    let repo = temp.path().join("repo");
    for p in [&home, &state, &repo] {
        fs::create_dir(p).unwrap();
    }
    let env = BTreeMap::from([
        ("HOME".into(), home.to_str().unwrap().into()),
        ("GROK_HOME".into(), state.to_str().unwrap().into()),
        (
            "XDG_CONFIG_HOME".into(),
            home.join("config").to_str().unwrap().into(),
        ),
        (
            "XDG_STATE_HOME".into(),
            home.join("state").to_str().unwrap().into(),
        ),
        (
            "XDG_CACHE_HOME".into(),
            home.join("cache").to_str().unwrap().into(),
        ),
        (
            "PATH".into(),
            std::env::var("PATH").unwrap_or("/usr/bin:/bin".into()),
        ),
        ("LANG".into(), "C.UTF-8".into()),
        ("TERM_PROGRAM".into(), "".into()),
        ("WT_SESSION".into(), "outer-windows-terminal-proof".into()),
    ]);
    let host = Host::default();
    let info = host
        .create(Launch {
            program: bin.to_string_lossy().into_owned(),
            args: vec![
                "--cwd".into(),
                repo.to_string_lossy().into_owned(),
                "--leader-socket".into(),
                state.join("isolated.sock").to_string_lossy().into_owned(),
            ],
            env: Some(env),
            workspace: Some(repo.clone()),
            profile_id: Some("agent:grok".into()),
            name: None,
            agent_name: None,
            agent_name_custom: false,
            is_agent: true,
            coordination: None,
            cwd: repo,
            rows: 43,
            cols: 144,
        })
        .unwrap();
    let until = Instant::now() + Duration::from_secs(12);
    let observed = loop {
        let (frame, _) = host
            .frame(
                &info.id,
                FrameRequest {
                    after_revision: None,
                    wait_ms: 0,
                    scrollback: 0,
                    known_rows: vec![],
                },
            )
            .unwrap();
        if frame.program_status.phase == Some(Phase::Blocked)
            || frame.eof
            || Instant::now() >= until
        {
            break (frame.program_status, frame.eof);
        }
        std::thread::sleep(Duration::from_millis(80));
    };
    // Terminate only the newly created isolated test PTY, never a user's Grok.
    host.terminate(&info.id).unwrap();
    assert_eq!(
        observed.0.phase,
        Some(Phase::Blocked),
        "expected native root authentication report: {observed:?}"
    );
    assert!(observed.0.generation > 0 && !observed.1, "{observed:?}");
    println!(
        "Actual isolated Grok native OSC root phase={:?}, generation={}",
        observed.0.phase, observed.0.generation
    );
}
