#![cfg(unix)]
use forge_runtime::{
    launcher::Endpoint,
    unix::{Request, Response, VERSION},
    Launch,
};
use serde_json::{json, Value};
use std::{
    fs,
    io::{Read, Write},
    os::unix::{fs::PermissionsExt, net::UnixListener},
    path::Path,
    process::{Command, Output, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
    time::Duration,
};

fn cli(home: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_forge"))
        .env("FORGE_HOME", home)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .unwrap()
}
fn success(home: &Path, args: &[&str]) -> String {
    let output = cli(home, args);
    assert!(
        output.status.success(),
        "args={args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

struct Cleanup<'a>(&'a Path);
impl Drop for Cleanup<'_> {
    fn drop(&mut self) {
        let _ = cli(self.0, &["runtime", "stop"]);
    }
}

#[test]
fn compatible_runtime_is_retained_and_restart_requires_consent() {
    let home = tempfile::tempdir().unwrap();
    let _cleanup = Cleanup(home.path());
    assert_eq!(
        success(home.path(), &["__runtime-protocol"]).trim(),
        VERSION.to_string()
    );
    success(home.path(), &["runtime", "start"]);
    let endpoint = Endpoint::new(home.path()).unwrap();
    let (mut manager, info) = endpoint.management().unwrap().unwrap();
    assert_eq!(manager.version(), VERSION);
    let mut client = endpoint.connect_existing().unwrap().unwrap();
    let (response, _) = client
        .call(
            Request::Create(Launch {
                program: "/bin/sh".into(),
                args: vec!["-c".into(), "read -r ignored".into()],
                env: None,
                workspace: Some(home.path().to_owned()),
                profile_id: None,
                name: None,
                agent_name: None,
                agent_name_custom: false,
                is_agent: false,
                coordination: None,
                cwd: home.path().to_owned(),
                rows: 8,
                cols: 40,
            }),
            &[],
        )
        .unwrap();
    let Response::Created(session) = response else {
        panic!("invalid create");
    };
    drop(client);
    success(home.path(), &["runtime", "start"]);
    assert_eq!(manager.status().unwrap().generation, info.generation);
    let denied = cli(home.path(), &["runtime", "restart"]);
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("Confirmation required"));
    assert_eq!(manager.list().unwrap()[0].id, session.id);
    drop(manager);
    success(home.path(), &["runtime", "restart", "--yes"]);
    let (mut manager, restarted) = endpoint.management().unwrap().unwrap();
    assert_ne!(info.generation, restarted.generation);
    assert!(manager.list().unwrap().is_empty());
}

#[test]
fn legacy_protocol_can_be_inspected_and_restarted_without_pid_signals() {
    let home = tempfile::tempdir().unwrap();
    let runtime = home.path().join("runtime");
    fs::create_dir(&runtime).unwrap();
    fs::set_permissions(&runtime, fs::Permissions::from_mode(0o700)).unwrap();
    let sock = runtime.join("host.sock");
    let listener = UnixListener::bind(&sock).unwrap();
    listener.set_nonblocking(true).unwrap();
    let done = Arc::new(AtomicBool::new(false));
    let terminated = Arc::new(AtomicBool::new(false));
    let (end, removed) = (done.clone(), terminated.clone());
    let old = thread::spawn(move || {
        while !end.load(Ordering::Acquire) {
            let (mut stream, _) = match listener.accept() {
                Ok(pair) => pair,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(5));
                    continue;
                }
                Err(e) => panic!("{e}"),
            };
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            loop {
                let mut prefix = [0; 4];
                if stream.read_exact(&mut prefix).is_err() {
                    break;
                }
                let mut data = vec![0; u32::from_be_bytes(prefix) as usize];
                stream.read_exact(&mut data).unwrap();
                let req: Value = serde_json::from_slice(&data).unwrap();
                // v0.7.0 closes the connection on a newer frame version.
                if req["version"] != 1 {
                    break;
                }
                let message = &req["message"];
                let response = if message == "Ping" {
                    json!({"Host":{"pid":123,"generation":"legacy-fixture","sessions":if removed.load(Ordering::Acquire) {0} else {1},"shutting_down":false,"raw_protocol":1}})
                } else if message == "List" {
                    if removed.load(Ordering::Acquire) {
                        json!({"Sessions":[]})
                    } else {
                        json!({"Sessions":[{"id":"legacy-session","pid":null,"cwd":"/tmp","rows":8,"cols":40,"exit_code":null}]})
                    }
                } else if message == &json!({"Terminate":{"id":"legacy-session"}}) {
                    removed.store(true, Ordering::Release);
                    json!("Ok")
                } else if message == "Shutdown" {
                    assert!(removed.load(Ordering::Acquire));
                    end.store(true, Ordering::Release);
                    json!("Ok")
                } else {
                    panic!("unexpected legacy request {message}");
                };
                let bytes =
                    serde_json::to_vec(&json!({"version":1,"body_len":0,"message":response}))
                        .unwrap();
                stream
                    .write_all(&(bytes.len() as u32).to_be_bytes())
                    .unwrap();
                stream.write_all(&bytes).unwrap();
                if end.load(Ordering::Acquire) {
                    break;
                }
            }
        }
        drop(listener);
        fs::remove_file(sock).unwrap();
    });
    let _cleanup = Cleanup(home.path());
    let status = success(home.path(), &["runtime", "status"]);
    assert!(status.contains("Runtime protocol: 1"));
    assert!(status.contains("Incompatible runtime"));
    let denied = cli(home.path(), &["runtime", "start"]);
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("Confirmation required"));
    assert!(!terminated.load(Ordering::Acquire));
    success(home.path(), &["runtime", "restart", "--yes"]);
    old.join().unwrap();
    assert!(terminated.load(Ordering::Acquire));
    let status = success(home.path(), &["runtime", "status"]);
    assert!(status.contains(&format!("Runtime protocol: {VERSION} (client: {VERSION})")));
}
