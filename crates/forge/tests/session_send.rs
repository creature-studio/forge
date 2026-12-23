#![cfg(unix)]
use forge_runtime::{
    launcher::Endpoint,
    unix::{bind, serve, Client, Request, Response},
    Host, Launch, SessionInfo,
};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    os::unix::fs::DirBuilderExt,
    path::Path,
    process::Command,
    sync::Arc,
    time::{Duration, Instant},
};

const BIN: &str = env!("CARGO_BIN_EXE_forge");

fn launch(host: &Host, cwd: &Path, record: &Path, native_id: &str) -> SessionInfo {
    let line = json!({"type":"user","isSidechain":false,"sessionId":native_id,
        "cwd":cwd,"message":{"role":"user","content":"normal prompt"}});
    host.create(Launch {
        program: "/bin/sh".into(),
        args: vec!["-c".into(),
            "printf 'ready\\n'; IFS= read -r line; [ \"$line\" = 'normal prompt' ] || exit 3; printf '%s\\n' \"$FIXTURE_RECORD\" >> \"$FIXTURE_PATH\"; printf 'accepted\\n'".into()],
        env: Some(BTreeMap::from([
            ("FIXTURE_RECORD".into(), line.to_string()),
            ("FIXTURE_PATH".into(), record.to_str().unwrap().into()),
        ])),
        workspace: Some(cwd.into()), profile_id: Some("agent:claude".into()),
        name: Some("Fixture Claude".into()), agent_name: None, agent_name_custom: false, is_agent: true,
        coordination: None,
        cwd: cwd.into(), rows: 24, cols: 80,
    }).unwrap()
}

fn wait_output(host: &Host, session: &SessionInfo, expected: &str) {
    let mut offset = 0;
    let mut output = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let (info, bytes) = host.read(&session.id, offset, 100).unwrap();
        offset = info.next;
        output.extend(bytes);
        if String::from_utf8_lossy(&output).contains(expected) {
            return;
        }
        assert!(
            !info.eof && Instant::now() < deadline,
            "missing expected fixture output"
        );
    }
}

fn send(home: &Path, config: &Path, id: &str, extra: &[&str]) -> Value {
    let result = Command::new(BIN)
        .env("FORGE_HOME", home)
        .env("CLAUDE_CONFIG_DIR", config)
        .args([
            "session",
            "send",
            id,
            "--message",
            "normal prompt",
            "--seconds",
            "1",
        ])
        .args(extra)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    serde_json::from_slice(&result.stdout).unwrap()
}

#[test]
fn send_discovers_native_id_and_keeps_terminal_only_paths_independent() {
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
    let config = home.path().join("claude");
    let records = config.join("projects");
    std::fs::create_dir_all(&records).unwrap();

    let record = records.join("native-a.jsonl");
    let a = launch(&host, home.path(), &record, "native-a");
    wait_output(&host, &a, "ready");
    let result = send(home.path(), &config, &a.id, &[]);
    assert_eq!(result["input"], "queued");
    assert_eq!(result["native_evidence"]["state"], "candidate");
    assert_eq!(
        result["native_evidence"]["candidates"][0]["native_id"],
        "native-a"
    );
    assert_eq!(std::fs::read_to_string(&record).unwrap().lines().count(), 1);
    let result = Command::new(BIN)
        .env("FORGE_HOME", home.path())
        .args(["session", "info", &a.id])
        .output()
        .unwrap();
    assert!(result.status.success());
    let info: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(info["binding_confirmed"], false);
    assert_eq!(
        info["native_evidence"]["candidates"][0]["native_id"],
        "native-a"
    );

    let missing = home.path().join("missing-config");
    let record = records.join("native-b.jsonl");
    let b = launch(&host, home.path(), &record, "native-b");
    wait_output(&host, &b, "ready");
    let result = send(home.path(), &missing, &b.id, &[]);
    assert_eq!(result["input"], "queued");
    assert!(result["observation_error"].is_string());
    wait_output(&host, &b, "accepted");
    assert_eq!(std::fs::read_to_string(&record).unwrap().lines().count(), 1);

    let record = records.join("native-c.jsonl");
    let c = launch(&host, home.path(), &record, "native-c");
    wait_output(&host, &c, "ready");
    let result = send(home.path(), &missing, &c.id, &["--no-observe"]);
    assert_eq!(result["input"], "queued");
    assert!(result["native_evidence"].is_null());
    assert!(result["observation_error"].is_null());
    wait_output(&host, &c, "accepted");
    assert_eq!(std::fs::read_to_string(&record).unwrap().lines().count(), 1);

    for session in [&a, &b, &c] {
        host.terminate(&session.id).unwrap();
    }
    let mut client = Client::connect(&socket).unwrap();
    assert!(matches!(
        client.call(Request::Shutdown, &[]).unwrap().0,
        Response::Ok
    ));
    server.join().unwrap();
}
