use super::*;
use forge_app::group_space::{Draft, Kind, Target};

fn fixture() -> (tempfile::TempDir, PathBuf, PathBuf, Space) {
    let t = tempfile::tempdir().unwrap();
    let runtime = t.path().join("runtime");
    let root = t.path().join("workspace");
    fs::create_dir(&runtime).unwrap();
    fs::create_dir(&root).unwrap();
    let space = Space::open(&root, 1).unwrap();
    (t, runtime, root, space)
}
fn bindings(space: &Space, root: &Path, ids: &[&str]) -> Bindings {
    BTreeMap::from([(
        space.directory().to_owned(),
        (
            root.to_owned(),
            1,
            ids.iter().map(|id| id.to_string()).collect(),
        ),
    )])
}
fn ask(s: &Space, to: &str, text: &str) -> u64 {
    s.append(Draft {
        from: "origin".into(),
        name: "origin".into(),
        kind: Kind::Ask,
        to: vec![Target {
            id: to.into(),
            name: to.into(),
        }],
        re: None,
        tag: None,
        refs: vec![],
        key: None,
        text: text.into(),
    })
    .unwrap()
    .entry
    .seq
}
fn note(s: &Space, text: &str) {
    s.append(Draft {
        from: "origin".into(),
        name: "origin".into(),
        kind: Kind::Post,
        to: vec![],
        re: None,
        tag: None,
        refs: vec![],
        key: None,
        text: text.into(),
    })
    .unwrap();
}
fn consume(s: &Space, id: &str, seq: u64) {
    s.store_wake(
        id,
        &space::WakeState {
            claimed: seq,
            sent_ms: vec![space::now_ms()],
            suppressed: 0,
            ..Default::default()
        },
    )
    .unwrap();
}

#[test]
fn startup_recovers_durable_only_entries_but_not_claimed_seen_bad_or_unbound() {
    let (_t, runtime, root, s) = fixture();
    let pending = ask(&s, "b", "pending");
    let unknown = ask(&s, "c", "claimed, transport outcome unknown");
    ask(&s, "d", "already read");
    ask(&s, "e", "no current binding");
    ask(&s, "f", "broken claim checkpoint");
    note(&s, "ordinary notes never wake");
    consume(&s, "c", unknown);
    s.store_cursor("d", s.end().unwrap()).unwrap();
    fs::write(s.directory().join("wake/f.json"), b"broken").unwrap();
    let dir = crate::group::wake_marker_directory(&runtime);
    let mut watcher = GroupWake::new(&runtime);
    watcher.set_bindings(&runtime, bindings(&s, &root, &["b", "c", "d", "f"]));
    let marker: Marker = serde_json::from_slice(&fs::read(dir.join("b")).unwrap()).unwrap();
    assert_eq!(marker.workspace, root);
    assert_eq!(marker.group, 1);
    for id in ["c", "d", "e", "f", "origin"] {
        assert!(!dir.join(id).exists(), "{id} was rearmed");
    }
    // Recreating the worker must not re-send an unknown already-attempted delivery.
    consume(&s, "b", pending);
    fs::remove_file(dir.join("b")).unwrap();
    drop(watcher);
    let mut restarted = GroupWake::new(&runtime);
    restarted.set_bindings(&runtime, bindings(&s, &root, &["b", "c", "d", "f"]));
    assert_eq!(fs::read_dir(dir).unwrap().count(), 0);
}

#[test]
fn real_log_event_repairs_append_without_marker_while_worker_stays_alive() {
    let (_t, runtime, root, s) = fixture();
    let dir = crate::group::wake_marker_directory(&runtime);
    let mut watcher = GroupWake::new(&runtime);
    assert!(
        watcher.watcher.is_some(),
        "test requires native filesystem notifications"
    );
    watcher.set_bindings(&runtime, bindings(&s, &root, &["b"]));
    assert!(!dir.join("b").exists());
    // Bypass CLI marker creation: exact state left by a writer dying after durable append.
    for i in 0..12 {
        note(&s, &format!("ambient-{i}"));
    }
    let id = ask(&s, "b", "independent recovery");
    ask(&s, "not-bound", "does not belong");
    let deadline = Instant::now() + Duration::from_secs(4);
    while !dir.join("b").exists() && Instant::now() < deadline {
        watcher.wait(Duration::from_millis(100));
        watcher.scan_changes(&runtime);
    }
    assert!(
        dir.join("b").is_file(),
        "native log notification did not reconstruct the missing hint"
    );
    assert!(!dir.join("not-bound").exists());
    assert!(!dir.join("origin").exists());
    assert!(watcher.logs[s.directory()].cursor.seq >= id);
    consume(&s, "b", id);
    fs::remove_file(dir.join("b")).unwrap();
    // Force a genuine watcher overflow/recheck; the saved cursor/claim blocks re-delivery.
    watcher.changed.lock().unwrap().overflow = true;
    watcher.scan_changes(&runtime);
    assert!(!dir.join("b").exists());
    ask(&s, "b", "new and distinct");
    let limit = Instant::now() + Duration::from_secs(4);
    while !dir.join("b").exists() && Instant::now() < limit {
        watcher.wait(Duration::from_millis(100));
        watcher.scan_changes(&runtime);
    }
    assert!(
        dir.join("b").is_file(),
        "subsequent new input not recovered"
    );
}

#[test]
fn joining_and_departing_members_only_restore_their_authorized_group() {
    let (_t, runtime, root, s) = fixture();
    let dir = crate::group::wake_marker_directory(&runtime);
    let mut w = GroupWake::new(&runtime);
    let other = Space::open(&root, 2).unwrap();
    ask(&other, "z", "other group");
    ask(&s, "new", "pending before live membership discovery");
    w.set_bindings(&runtime, bindings(&s, &root, &["old"]));
    assert!(!dir.join("new").exists());
    assert!(!dir.join("z").exists());
    w.set_bindings(&runtime, bindings(&s, &root, &["new"]));
    assert!(dir.join("new").exists());
    assert!(!dir.join("z").exists());
    ask(&s, "old", "no longer live");
    w.changed.lock().unwrap().overflow = true;
    w.scan_changes(&runtime);
    assert!(!dir.join("old").exists());
    w.set_bindings(&runtime, Bindings::new());
    assert!(w.logs.is_empty());
    ask(&s, "departed", "past binding");
    w.changed.lock().unwrap().overflow = true;
    w.scan_changes(&runtime);
    assert!(!dir.join("departed").exists());
}

#[test]
fn an_existing_normal_marker_does_not_override_a_corrupt_claim_or_cursor() {
    let (_t, runtime, root, s) = fixture();
    let _w = GroupWake::new(&runtime);
    let seq = ask(&s, "b", "durable existing request");
    make_marker(
        &crate::group::wake_marker_directory(&runtime).join("b"),
        &root,
        1,
    )
    .unwrap();
    // The recipient may have already been interrupted before its checkpoint was damaged.
    consume(&s, "b", seq);
    fs::write(s.directory().join("wake/b.json"), b"{").unwrap();
    assert!(matches!(
        delivery_progress(s.directory(), "b"),
        Err(Step::Done)
    ));
    assert!(recovery_floor(s.directory(), "b").is_err());
    // Reading state is just as important as the delivery claim.
    consume(&s, "b", seq);
    fs::create_dir_all(s.directory().join("cursors")).unwrap();
    fs::write(s.directory().join("cursors/b.json"), b"invalid").unwrap();
    assert!(matches!(
        delivery_progress(s.directory(), "b"),
        Err(Step::Done)
    ));
    assert!(recovery_floor(s.directory(), "b").is_err());
    // A temporary path I/O failure instead preserves the existing hint and retries.
    fs::remove_file(s.directory().join("cursors/b.json")).unwrap();
    fs::create_dir(s.directory().join("cursors/b.json")).unwrap();
    assert!(matches!(
        delivery_progress(s.directory(), "b"),
        Err(Step::Busy)
    ));
    assert!(s.get(seq).unwrap().is_some());
}

#[test]
fn rules_claim_survives_worker_recreation_and_departure() {
    let (_t, runtime, root, s) = fixture();
    let state = space::WakeState {
        rules_version: GROUP_RULES_VERSION,
        ..Default::default()
    };
    s.store_wake("configured", &state).unwrap();
    let members = || bindings(&s, &root, &["configured", "new"]);
    let mut first = GroupWake::new(&runtime);
    first.set_bindings(&runtime, members());
    assert_eq!(first.onboarding, BTreeSet::from(["new".to_owned()]));
    first.set_bindings(&runtime, Bindings::new());
    assert!(first.onboarding.is_empty());
    drop(first);
    let mut restored = GroupWake::new(&runtime);
    restored.set_bindings(&runtime, members());
    assert_eq!(restored.onboarding, BTreeSet::from(["new".to_owned()]));
}
