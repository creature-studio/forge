#![cfg(unix)]
use forge_runtime::{
    launcher::Endpoint,
    unix::{bind, serve, Client, Request},
    Host, Launch,
};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    fs,
    os::unix::fs::DirBuilderExt,
    process::{Command, Output},
    sync::Arc,
};

const BIN: &str = env!("CARGO_BIN_EXE_forge");

fn successful(out: Output) -> String {
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn shared_context_cli_tracks_fixed_binding_and_changes() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let root = temp.path().join("project");
    fs::create_dir(&home).unwrap();
    fs::create_dir(&root).unwrap();
    let root = root.canonicalize().unwrap();
    let socket = Endpoint::new(&home).unwrap().socket();
    fs::DirBuilder::new()
        .mode(0o700)
        .create(socket.parent().unwrap())
        .unwrap();
    let listener = bind(&socket).unwrap();
    let host = Arc::new(Host::default());
    let serving = host.clone();
    let server = std::thread::spawn(move || serve(listener, serving).unwrap());
    let launch = || {
        host.create(Launch {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), "exec cat".into()],
            env: None,
            workspace: Some(root.clone()),
            profile_id: Some("agent:fixture".into()),
            name: None,
            agent_name: None,
            agent_name_custom: false,
            is_agent: true,
            coordination: None,
            cwd: root.clone(),
            rows: 24,
            cols: 80,
        })
        .unwrap()
    };
    let a = launch();
    let b = launch();
    let key = format!("{:x}", Sha256::digest(root.as_os_str().as_encoded_bytes()));
    let dir = home.join("workspaces").join(key);
    fs::create_dir_all(&dir).unwrap();
    let tab = |id: &str, group: Option<&str>| {
        json!({
            "runtime_id": id, "profile_id": "agent:fixture", "sidebar_group": group, "context_binding":{"bound":1},
            "label": "fixture", "initial_cwd": root, "reported_cwd": null
        })
    };
    let save = |group_a: &str, group_b: Option<&str>| {
        let state = json!({
            "version": 1, "root": root, "next_group_id": 3,
            "groups": [
                {"id": 1, "name": group_a, "rank": 1, "collapsed": false},
                {"id": 2, "name": "other", "rank": 2, "collapsed": false}
            ],
            "tabs": [tab(&a.id, Some(group_a)), tab(&b.id, group_b)]
        });
        fs::write(
            dir.join("terminals.json"),
            serde_json::to_vec(&state).unwrap(),
        )
        .unwrap();
    };
    let run = |id: &str, args: &[&str]| {
        Command::new(BIN)
            .env("FORGE_HOME", &home)
            .env("FORGE_SESSION_ID", id)
            .env("FORGE_GROUP_DIR", root.join(".forge/groups/1"))
            .current_dir(temp.path())
            .args(args)
            .output()
            .unwrap()
    };
    save("dev", Some("dev"));
    let path = root.join(".forge/contexts/1/context.md");
    assert_eq!(
        successful(run(&a.id, &["context", "--path"])).trim(),
        path.to_str().unwrap()
    );
    fs::write(&path, "use tmux, not Docker\n").unwrap();
    for id in [&a.id, &b.id] {
        assert_eq!(successful(run(id, &["context"])), "use tmux, not Docker\n");
    }
    fs::write(&path, "new decision\n").unwrap();
    assert_eq!(successful(run(&b.id, &["context"])), "new decision\n");
    save("renamed", Some("renamed"));
    assert_eq!(successful(run(&a.id, &["context"])), "new decision\n");
    save("renamed", Some("other"));
    assert_eq!(successful(run(&b.id, &["context"])), "new decision\n");
    save("renamed", None);
    assert_eq!(successful(run(&b.id, &["context"])), "new decision\n");
    assert_eq!(successful(run(&a.id, &["context"])), "new decision\n");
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
fn install_once_for_shared_native_skill_roots() {
    let temp = tempfile::tempdir().unwrap();
    let run = || {
        Command::new(BIN)
            .env("HOME", temp.path())
            .env_remove("CLAUDE_CONFIG_DIR")
            .args(["skill", "install", "context", "--agent", "all"])
            .output()
            .unwrap()
    };
    successful(run());
    let universal = temp.path().join(".agents/skills/forge-context/SKILL.md");
    let claude = temp.path().join(".claude/skills/forge-context/SKILL.md");
    let contents = fs::read_to_string(&universal).unwrap();
    assert!(contents.contains("Use the exact Forge executable"));
    assert!(contents.contains("Read `context`"));
    assert!(contents.contains("`group send"));
    assert_eq!(fs::read_to_string(&claude).unwrap(), contents);
    successful(run());
    fs::write(&universal, "user-owned").unwrap();
    assert!(!run().status.success());
    assert_eq!(fs::read_to_string(universal).unwrap(), "user-owned");
}
