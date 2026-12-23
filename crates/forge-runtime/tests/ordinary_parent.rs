#![cfg(unix)]
//! An ordinary Agent may be the root of an orchestration tree without
//! becoming an Orchestrator. All hosts here are private in-process registries.
use forge_runtime::{Coordination, Host, Launch, SessionInfo};
use std::{path::Path, time::Duration};

fn agent(dir: &Path, command: &str, coordination: Option<Coordination>) -> Launch {
    Launch {
        program: "/bin/sh".into(),
        args: vec!["-c".into(), command.into()],
        env: None,
        workspace: Some(dir.into()),
        profile_id: Some("agent:codex".into()),
        name: Some("Lead".into()),
        agent_name: None,
        agent_name_custom: false,
        is_agent: true,
        coordination,
        cwd: dir.into(),
        rows: 12,
        cols: 40,
    }
}

fn child(dir: &Path, command: &str, parent: &str) -> Launch {
    agent(
        dir,
        command,
        Some(Coordination::Child {
            parent: parent.into(),
            controller: String::new(),
            group: String::new(),
        }),
    )
}

fn live(host: &Host, id: &str) -> SessionInfo {
    host.list().into_iter().find(|s| s.id == id).unwrap()
}

fn stop(host: &Host) {
    for session in host.list() {
        let _ = host.terminate(&session.id);
    }
}

fn wait_for(path: &Path) -> String {
    for _ in 0..500 {
        if let Ok(text) = std::fs::read_to_string(path) {
            if text.ends_with('\n') {
                return text;
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("timed out waiting for {}", path.display());
}

#[test]
fn ordinary_agent_roots_a_tree_and_keeps_its_ordinary_identity() {
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().canonicalize().unwrap();
    let host = Host::default();
    let parent = host.create(agent(&work, "read -r go", None)).unwrap();
    let env_file = work.join("child.env");
    let probe = format!(
        "printf '%s|%s|%s|%s\\n' \"$FORGE_ROLE\" \"$FORGE_PARENT_SESSION_ID\" \"$FORGE_GROUP_ID\" \"$FORGE_SESSION_ID\" > {0}.tmp && mv {0}.tmp {0}; read -r go",
        env_file.display()
    );
    let first = host.create(child(&work, &probe, &parent.id)).unwrap();
    let Some(Coordination::Child {
        parent: p,
        controller,
        group,
    }) = &first.coordination
    else {
        panic!("child coordination missing")
    };
    assert_eq!((p, controller), (&parent.id, &parent.id));
    assert_eq!(group, "Lead");
    // The parent stays ordinary: no Controller metadata is written back.
    assert!(live(&host, &parent.id).coordination.is_none());
    assert_eq!(
        wait_for(&env_file),
        format!("|{0}|{0}|{1}\n", parent.id, first.id)
    );

    // Nested creation joins the same root and group, not the intermediate child.
    let nested = host.create(child(&work, "read -r go", &first.id)).unwrap();
    assert!(matches!(
        &nested.coordination,
        Some(Coordination::Child { parent: p, controller, group })
            if p == &first.id && controller == &parent.id && group == "Lead"
    ));
    stop(&host);
}

#[test]
fn ordinary_parent_still_has_to_be_a_live_agent_in_the_same_workspace() {
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().canonicalize().unwrap();
    let other = tempfile::tempdir().unwrap();
    let other = other.path().canonicalize().unwrap();
    let host = Host::default();
    let plain = host
        .create(Launch {
            is_agent: false,
            profile_id: None,
            ..agent(&work, "read -r go", None)
        })
        .unwrap();
    let parent = host.create(agent(&work, "read -r go", None)).unwrap();
    let err = |launch| host.create(launch).unwrap_err().to_string();
    assert!(err(child(&work, "true", &plain.id)).contains("live Agent in the same workspace"));
    assert!(err(child(&other, "true", &parent.id)).contains("live Agent in the same workspace"));
    assert!(err(child(&work, "true", "missing")).contains("unknown parent"));
    let mut no_workspace = child(&work, "true", &parent.id);
    no_workspace.workspace = None;
    assert!(err(no_workspace).contains("requires an Agent workspace"));
    let mut not_agent = child(&work, "true", &parent.id);
    not_agent.is_agent = false;
    assert!(err(not_agent).contains("requires an Agent workspace"));

    let gone = host.create(agent(&work, "exit 0", None)).unwrap();
    for _ in 0..500 {
        if live(&host, &gone.id).exit_code.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(live(&host, &gone.id).exit_code.is_some());
    assert!(err(child(&work, "true", &gone.id)).contains("live Agent in the same workspace"));
    assert_eq!(host.list().len(), 3, "rejections must not create sessions");
    stop(&host);
}

#[test]
fn ordinary_parent_children_still_use_live_session_capacity() {
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().canonicalize().unwrap();
    let host = Host::with_live_limit(|| Ok(2));
    let parent = host.create(agent(&work, "read -r go", None)).unwrap();
    host.create(child(&work, "read -r go", &parent.id)).unwrap();
    let error = host
        .create(child(&work, "read -r go", &parent.id))
        .unwrap_err()
        .to_string();
    assert!(error.contains("live session limit reached (2)"), "{error}");
    assert_eq!(host.list().len(), 2);
    stop(&host);
}

#[test]
fn orchestrator_trees_keep_their_controller_role_and_group() {
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().canonicalize().unwrap();
    let host = Host::default();
    let env_file = work.join("controller.env");
    let probe = format!(
        "printf '%s|%s|%s\\n' \"$FORGE_ROLE\" \"$FORGE_GROUP_NAME\" \"$FORGE_GROUP_ID\" > {0}.tmp && mv {0}.tmp {0}; read -r go",
        env_file.display()
    );
    let lead = host
        .create(agent(
            &work,
            &probe,
            Some(Coordination::Controller {
                group: "Review".into(),
            }),
        ))
        .unwrap();
    assert_eq!(
        wait_for(&env_file),
        format!("orchestrator|Review|{}\n", lead.id)
    );
    let first = host.create(child(&work, "read -r go", &lead.id)).unwrap();
    let second = host.create(child(&work, "read -r go", &first.id)).unwrap();
    for (info, parent) in [(&first, &lead.id), (&second, &first.id)] {
        assert!(matches!(
            &info.coordination,
            Some(Coordination::Child { parent: p, controller, group })
                if p == parent && controller == &lead.id && group == "Review"
        ));
    }
    stop(&host);
}
