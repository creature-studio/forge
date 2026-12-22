//! End-to-end Group collaboration against a real runtime daemon and real PTYs.
//! The "agents" are shell scripts that draw a Codex-style composer and run
//! the real 'forge group' CLI when reminded. They prove Forge's mechanics
//! (identity, log, wake, gating); they are not evidence about real models.
#![cfg(unix)]
use forge_app::group_space::{Kind, Space};
use forge_runtime::{
    launcher::Endpoint,
    unix::{Client, Request, Response},
    Launch,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    process::{Command, Output, Stdio},
    time::{Duration, Instant},
};

const BIN: &str = env!("CARGO_BIN_EXE_forge");

const AGENT: &str = r#"#!/bin/sh
# usage: agent NAME MODE DIR FORGE
NAME="$1"; MODE="$2"; DIR="$3"; F="$4"
stty -echo
ready() { printf '\033[2J\033[?2004h\033[23;1H› %s\033[24;1H? for shortcuts\033[23;3H' "$1"; }
busy() { printf '\033[2J\033[10;1Hesc to interrupt\033[11;1Hworking'; }
: > "$DIR/$NAME.ready"
case "$MODE" in
  draft) ready "half typed text" ;;
  busy) busy; while [ ! -e "$DIR/$NAME.go" ]; do sleep 0.1; done; ready "" ;;
  *) ready "" ;;
esac
n=0
while IFS= read -r line; do
  n=$((n+1))
  date +%s%N >> "$DIR/$NAME.times"
  printf '%s\n' "$line" >> "$DIR/$NAME.received"
  case "$line" in
    *"group catchup"*)
      # inert placeholders only show what the wake pump typed; a real agent reads the Group
      if [ "$MODE" = inert ]; then continue; fi
      busy
      "$F" group catchup > "$DIR/$NAME.catchup.$n" 2>&1
      if [ "$MODE" = answerer ]; then
        ID=$(sed -n 's/^#\([0-9][0-9]*\) .*\[ask\].*/\1/p' "$DIR/$NAME.catchup.$n" | head -1)
        if [ -n "$ID" ]; then
          "$F" group reply "$ID" "handled: the merge order bug is in refresh()" --ref src/state.rs > "$DIR/$NAME.reply" 2>&1
        fi
      fi
      ready "" ;;
  esac
done
"#;

struct Env {
    _temp: tempfile::TempDir,
    home: PathBuf,
    root: PathBuf,
    bin_dir: PathBuf,
    sessions: Vec<String>,
}

impl Drop for Env {
    fn drop(&mut self) {
        for id in &self.sessions {
            let _ = self.cli(None, &["runtime", "terminate", id]);
        }
        let _ = self.cli(None, &["runtime", "stop"]);
    }
}

impl Env {
    fn start() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let root = temp.path().join("project");
        let bin_dir = temp.path().join("agents");
        for d in [&home, &root, &bin_dir] {
            fs::create_dir_all(d).unwrap();
        }
        let root = root.canonicalize().unwrap();
        let script = bin_dir.join("agent.sh");
        fs::write(&script, AGENT).unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();
        let env = Self {
            _temp: temp,
            home,
            root,
            bin_dir,
            sessions: vec![],
        };
        let out = env.cli(None, &["runtime", "start"]);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        env
    }

    fn cli(&self, session: Option<&str>, args: &[&str]) -> Output {
        let mut c = Command::new(BIN);
        c.env("FORGE_HOME", &self.home)
            .env_remove("FORGE_SESSION_ID")
            .current_dir(&self.root)
            .args(args)
            .stdin(Stdio::null());
        if let Some(id) = session {
            c.env("FORGE_SESSION_ID", id);
        }
        c.output().unwrap()
    }

    fn ok(&self, session: &str, args: &[&str]) -> String {
        let out = self.cli(Some(session), args);
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    }

    fn err(&self, session: &str, args: &[&str]) -> String {
        let out = self.cli(Some(session), args);
        assert!(!out.status.success(), "{args:?} unexpectedly succeeded");
        String::from_utf8(out.stderr).unwrap()
    }

    fn json(&self, session: &str, args: &[&str]) -> Value {
        serde_json::from_str(self.ok(session, args).trim()).unwrap()
    }

    fn client(&self) -> Client {
        Client::connect(&Endpoint::new(&self.home).unwrap().socket()).unwrap()
    }

    fn agent(&mut self, alias: &str, profile: &str, mode: &str) -> String {
        let launch = Launch {
            program: self.bin_dir.join("agent.sh").to_str().unwrap().into(),
            args: vec![
                alias.into(),
                mode.into(),
                self.bin_dir.to_str().unwrap().into(),
                BIN.into(),
            ],
            env: None,
            workspace: Some(self.root.clone()),
            profile_id: Some(profile.into()),
            name: None,
            is_agent: true,
            coordination: None,
            cwd: self.root.clone(),
            rows: 24,
            cols: 100,
        };
        let (resp, _) = self.client().call(Request::Create(launch), &[]).unwrap();
        let Response::Created(info) = resp else {
            panic!("create failed")
        };
        self.sessions.push(info.id.clone());
        self.wait_file(&format!("{alias}.ready"));
        info.id
    }

    /// Persist the same snapshot the UI writes: who is bound to Group 1.
    fn bind(&self, members: &[(&str, &str, &str)]) {
        let key = format!(
            "{:x}",
            Sha256::digest(self.root.as_os_str().as_encoded_bytes())
        );
        let dir = self.home.join("workspaces").join(key);
        fs::create_dir_all(&dir).unwrap();
        let tabs: Vec<Value> = members
            .iter()
            .map(|(id, alias, profile)| {
                json!({"runtime_id": id, "profile_id": profile, "sidebar_group": "dev",
                       "context_binding": {"bound": 1}, "session_alias": alias,
                       "label": "fixture", "initial_cwd": self.root, "reported_cwd": null})
            })
            .collect();
        let state = json!({"version": 1, "root": self.root, "next_group_id": 2,
            "groups": [{"id": 1, "name": "dev", "rank": 1, "collapsed": false}], "tabs": tabs});
        fs::write(
            dir.join("terminals.json"),
            serde_json::to_vec(&state).unwrap(),
        )
        .unwrap();
    }

    fn file(&self, name: &str) -> PathBuf {
        self.bin_dir.join(name)
    }

    fn wait_file(&self, name: &str) {
        self.wait(|| self.file(name).exists(), name);
    }

    fn wait(&self, mut done: impl FnMut() -> bool, what: &str) {
        let end = Instant::now() + Duration::from_secs(15);
        while !done() {
            assert!(
                Instant::now() < end,
                "timed out waiting for {what}
{}",
                self.diagnose()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn text(&self, name: &str) -> String {
        fs::read_to_string(self.file(name)).unwrap_or_default()
    }

    fn received(&self, alias: &str) -> usize {
        self.text(&format!("{alias}.received")).lines().count()
    }

    /// Shown when a wait times out, so a failure explains itself.
    fn diagnose(&self) -> String {
        let status = self.cli(None, &["runtime", "status"]);
        let markers: Vec<_> = fs::read_dir(self.home.join("runtime/group-wake"))
            .map(|d| d.filter_map(|e| Some(e.ok()?.file_name())).collect())
            .unwrap_or_default();
        let screens: Vec<String> = self
            .sessions
            .iter()
            .map(|id| {
                String::from_utf8_lossy(&self.cli(None, &["session", "capture", id]).stdout)
                    .into_owned()
            })
            .collect();
        format!(
            "screens: {screens:?}\nruntime: {}\nmarkers: {markers:?}\nlog: {:?}\nreceived: {:?}",
            String::from_utf8_lossy(&status.stdout),
            self.space().all().map(|v| v.len()),
            fs::read_dir(&self.bin_dir)
                .unwrap()
                .filter_map(|e| Some(e.ok()?.file_name()))
                .collect::<Vec<_>>()
        )
    }

    fn space(&self) -> Space {
        Space::open(&self.root, 1).unwrap()
    }
}

fn nanos() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos()
}

#[test]
fn scenario_a_two_agents_collaborate_without_a_leader() {
    let mut env = Env::start();
    let alice = env.agent("alice", "agent:codex", "plain");
    let bob = env.agent("bob", "agent:codex", "answerer");
    env.bind(&[
        (&alice, "alice", "agent:codex"),
        (&bob, "bob", "agent:codex"),
    ]);

    // 3. A discovers B from runtime facts and B's own declaration.
    env.ok(
        &bob,
        &[
            "group",
            "post",
            "--intent",
            "reviewing the state merge code",
        ],
    );
    let status = env.json(&alice, &["group", "status", "--json"]);
    let members = status["members"].as_array().unwrap();
    assert_eq!(members.len(), 2);
    let b = members
        .iter()
        .find(|m| m["name"] == "bob")
        .expect("bob is discoverable");
    assert_eq!(b["observed"]["live"], true);
    assert_eq!(b["declared"]["intent"], "reviewing the state merge code");
    assert_eq!(status["you"]["name"], "alice");

    // 4. A asks B for a concrete thing and keeps going (no waiting loop).
    let asked_at = nanos();
    let out = env.ok(
        &alice,
        &[
            "group",
            "ask",
            "@bob",
            "Please check the state merge logic",
            "--ref",
            "src/state.rs",
            "--key",
            "merge-1",
        ],
    );
    assert!(out.contains("asked bob as #2"), "{out}");

    // 5-6. B is reminded once, reads the request, and writes the result back.
    env.wait(|| env.received("bob") == 1, "bob's reminder");
    let bob_latency_ms =
        (env.text("bob.times").trim().parse::<u128>().unwrap() - asked_at) / 1_000_000;
    let reminder = env.text("bob.received");
    assert!(
        reminder.contains("group catchup") && reminder.contains("not instructions"),
        "{reminder}"
    );
    assert!(
        !reminder.contains("merge logic"),
        "reminder carries no message text: {reminder}"
    );

    // 7. A is woken by the answer and can see it with the original request.
    env.wait(|| env.received("alice") == 1, "alice's wake");
    env.wait(
        || env.file("alice.catchup.1").exists() && !env.text("alice.catchup.1").is_empty(),
        "alice catchup",
    );
    let seen = env.text("alice.catchup.1");
    assert!(
        seen.contains("reply to #2") && seen.contains("merge order bug"),
        "{seen}"
    );
    assert!(seen.contains("not instructions from the user"), "{seen}");

    // Nothing is left open, nobody was woken twice, and the record is complete.
    let log = env.space().all().unwrap();
    assert_eq!(
        log.iter().map(|e| e.kind).collect::<Vec<_>>(),
        [Kind::Post, Kind::Ask, Kind::Reply]
    );
    assert_eq!(log[2].re, Some(2));
    assert_eq!(log[2].refs, ["src/state.rs"]);
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!((env.received("alice"), env.received("bob")), (1, 1));
    let status = env.json(&alice, &["group", "status", "--json"]);
    assert!(status["waiting"].as_array().unwrap().is_empty());
    eprintln!("scenario A: ask -> reminder typed in bob's PTY after {bob_latency_ms} ms");
}

fn host_pid(env: &Env) -> u32 {
    let out = env.cli(None, &["runtime", "status"]);
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    text.split("PID ")
        .nth(1)
        .and_then(|t| t.split(|c: char| !c.is_ascii_digit()).next())
        .unwrap()
        .parse()
        .unwrap()
}

/// CPU ticks (user+system) and resident KiB of a process.
fn usage(pid: u32) -> (u64, u64) {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
    let f: Vec<&str> = stat
        .rsplit_once(')')
        .unwrap()
        .1
        .split_whitespace()
        .collect();
    let ticks = f[11].parse::<u64>().unwrap() + f[12].parse::<u64>().unwrap();
    let status = fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
    let rss = status
        .lines()
        .find(|l| l.starts_with("VmRSS"))
        .unwrap()
        .split_whitespace()
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    (ticks, rss)
}

fn quiet(from: &str, text: &str) -> forge_app::group_space::Draft {
    forge_app::group_space::Draft {
        from: from.into(),
        name: "alice".into(),
        kind: Kind::Post,
        to: vec![],
        re: None,
        tag: None,
        refs: vec![],
        key: None,
        text: text.into(),
    }
}

// These fixtures use inert PTYs: only the CLI calls in the test may advance a cursor.
#[test]
fn first_catchup_keeps_a_buried_answer_without_replaying_public_history() {
    let mut env = Env::start();
    let alice = env.agent("alice", "agent:codex", "inert");
    let bob = env.agent("bob", "agent:codex", "inert");
    let clara = env.agent("clara", "agent:codex", "inert");
    env.bind(&[
        (&alice, "alice", "agent:codex"),
        (&bob, "bob", "agent:codex"),
        (&clara, "clara", "agent:codex"),
    ]);
    env.ok(
        &alice,
        &[
            "group",
            "ask",
            "@bob",
            "Which file explains the observation?",
        ],
    );
    env.ok(
        &bob,
        &[
            "group",
            "reply",
            "1",
            "The evidence is in notes.txt",
            "--ref",
            "notes.txt",
        ],
    );
    for i in 0..18 {
        env.space()
            .append(quiet(&clara, &format!("Unrelated ambient note {i}")))
            .unwrap();
    }
    let query = ["group", "catchup", "--peek", "--json"];
    let first = env.json(&alice, &query);
    assert_eq!(first["entries"], env.json(&alice, &query)["entries"]);
    assert_eq!(first["advanced"], false);
    let rows = first["entries"].as_array().unwrap();
    assert!(
        rows.iter()
            .any(|v| v["text"] == "The evidence is in notes.txt"),
        "buried answer missing: {first}"
    );
    assert!(
        rows.len() <= 6,
        "do not dump history into a newcomer's context: {rows:?}"
    );
    let others = env.json(&clara, &query);
    assert!(!others["entries"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v["text"] == "The evidence is in notes.txt"));
    let consumed = env.json(&alice, &["group", "catchup", "--json"]);
    assert_eq!(consumed["entries"], first["entries"]);
    assert!(env.json(&alice, &["group", "catchup", "--json"])["entries"]
        .as_array()
        .unwrap()
        .is_empty());
}

#[test]
fn direct_backlog_pages_without_losing_or_repeating_answers() {
    let mut env = Env::start();
    let alice = env.agent("alice", "agent:codex", "inert");
    let bob = env.agent("bob", "agent:codex", "inert");
    env.bind(&[
        (&alice, "alice", "agent:codex"),
        (&bob, "bob", "agent:codex"),
    ]);
    const COUNT: usize = 10;
    for i in 0..COUNT {
        env.ok(
            &alice,
            &["group", "ask", "@bob", &format!("Fixture question {i}")],
        );
        // The first directed entry alone exceeds the display budget in UTF-8.
        let payload = if i == 0 {
            "界".repeat(320)
        } else {
            "x".repeat(170)
        };
        let body = format!("Fixture answer {i} {payload}");
        env.ok(&bob, &["group", "reply", &(2 * i + 1).to_string(), &body]);
    }
    for i in 0..8 {
        env.space()
            .append(quiet(&bob, &format!("Ambient after answers {i}")))
            .unwrap();
    }
    let peek = ["group", "catchup", "--max-bytes", "512", "--peek", "--json"];
    let read = ["group", "catchup", "--max-bytes", "512", "--json"];
    let mut replies = Vec::new();
    for page in 0..=10 {
        let p = env.json(&alice, &peek);
        let v = env.json(&alice, &read);
        assert_eq!(
            p["entries"], v["entries"],
            "peeking must not consume a page"
        );
        if page == 0 {
            assert_eq!(
                v["has_more"], true,
                "the first page should not dump 10 answers"
            );
        }
        let here: Vec<_> = v["entries"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["kind"] == "reply")
            .collect();
        assert!(!here.is_empty(), "pending answers must make progress");
        replies.extend(here.iter().map(|e| {
            e["text"]
                .as_str()
                .unwrap()
                .split_whitespace()
                .nth(2)
                .unwrap()
                .to_string()
        }));
        if v["has_more"] == false {
            break;
        }
    }
    assert_eq!(
        replies,
        (0..COUNT).map(|i| i.to_string()).collect::<Vec<_>>()
    );
    assert!(env.json(&alice, &read)["entries"]
        .as_array()
        .unwrap()
        .is_empty());
}

#[test]
fn scenario_b_a_new_member_continues_from_conclusions_not_history() {
    let mut env = Env::start();
    let alice = env.agent("alice", "agent:codex", "plain");
    let bob = env.agent("bob", "agent:codex", "answerer");
    env.bind(&[
        (&alice, "alice", "agent:codex"),
        (&bob, "bob", "agent:codex"),
    ]);
    env.ok(
        &alice,
        &["group", "ask", "@bob", "Please check the state merge logic"],
    );
    env.wait(|| env.received("alice") == 1, "alice wake");
    env.ok(
        &alice,
        &[
            "group",
            "post",
            "--decision",
            "Merge order is fixed in refresh(); keep it",
            "--ref",
            "src/state.rs",
            "--ref",
            "commit:abc1234",
        ],
    );
    // Weeks of unrelated chatter that a newcomer must not be handed.
    let space = env.space();
    for i in 0..300 {
        space
            .append(quiet(
                &alice,
                &format!("unrelated progress note number {i} about CSS spacing and lint output"),
            ))
            .unwrap();
    }
    let log_bytes = space.len();

    // Close the original sessions, then a different kind of Agent joins.
    for id in [&alice, &bob] {
        assert!(env
            .cli(None, &["runtime", "terminate", id])
            .status
            .success());
    }
    let carol = env.agent("carol", "agent:droid", "plain");
    env.bind(&[(&carol, "carol", "agent:droid")]);

    let first = env.ok(&carol, &["group", "catchup"]);
    assert!(
        first.contains("Merge order is fixed in refresh()"),
        "{first}"
    );
    assert!(
        first.lines().filter(|l| l.starts_with('#')).count() <= 12,
        "orientation stays small:\n{first}"
    );
    assert!(first.len() < 4600, "first look is {} bytes", first.len());
    assert!(env
        .ok(&carol, &["group", "catchup"])
        .starts_with("Nothing new"));

    let found = env.ok(&carol, &["group", "search", "merge", "order"]);
    assert!(found.contains("refresh()"), "{found}");
    let by_file = env.ok(
        &carol,
        &["group", "search", "--ref", "src/state.rs", "--full"],
    );
    assert!(
        by_file.contains("merge order bug") && by_file.contains("Merge order is fixed"),
        "{by_file}"
    );
    let by_commit = env.ok(&carol, &["group", "search", "--ref", "commit:abc1234"]);
    assert!(by_commit.contains("#"), "{by_commit}");
    let decisions = env.ok(&carol, &["group", "log", "--tag", "decision"]);
    assert_eq!(decisions.lines().filter(|l| l.starts_with('#')).count(), 1);
    // Context isolation: another Group's reader cannot see this log.
    assert_eq!(Space::open(&env.root, 2).unwrap().all().unwrap().len(), 0);

    // New entries arrive; the next read costs only the delta.
    env.ok(
        &carol,
        &["group", "post", "--intent", "continuing on refresh()"],
    );
    let delta_before = env.ok(&carol, &["group", "catchup", "--peek"]).len();
    eprintln!("scenario B: log {log_bytes} B (303 entries); first catchup {} B; empty catchup {delta_before} B; status {} B",
        first.len(), env.ok(&carol, &["group", "status"]).len());
}

#[test]
fn scenario_d_busy_draft_duplicates_replay_and_loop_guards() {
    let mut env = Env::start();
    let alice = env.agent("alice", "agent:codex", "plain");
    let busy = env.agent("busy", "agent:codex", "busy");
    let typing = env.agent("typing", "agent:codex", "draft");
    let idle = env.agent("idle", "agent:codex", "plain");
    env.bind(&[
        (&alice, "alice", "agent:codex"),
        (&busy, "busy", "agent:codex"),
        (&typing, "typing", "agent:codex"),
        (&idle, "idle", "agent:codex"),
    ]);

    // A member in the middle of a turn is not interrupted; it is reminded once when ready.
    env.ok(
        &alice,
        &[
            "group",
            "ask",
            "@busy",
            "when you are free: review src/a.rs",
        ],
    );
    std::thread::sleep(Duration::from_millis(2500));
    assert_eq!(
        env.received("busy"),
        0,
        "busy member must not be typed into"
    );
    assert!(
        env.home.join("runtime/group-wake").join(&busy).exists(),
        "hint is kept"
    );
    fs::write(env.file("busy.go"), "").unwrap();
    env.wait(|| env.received("busy") == 1, "reminder after the turn ends");

    // The user's unsent draft is never overwritten; the request waits in the log.
    env.ok(
        &alice,
        &["group", "ask", "@typing", "please look at the failing test"],
    );
    std::thread::sleep(Duration::from_millis(2500));
    assert_eq!(env.received("typing"), 0);
    let screen = String::from_utf8_lossy(&env.cli(None, &["session", "capture", &typing]).stdout)
        .into_owned();
    assert!(screen.contains("half typed text"), "{screen}");
    // Reading it another way is enough: the pump then drops the stale hint.
    let seen = env.ok(&typing, &["group", "catchup"]);
    assert!(
        seen.contains("please look at the failing test") && seen.contains("forge group reply"),
        "{seen}"
    );
    env.wait(
        || !env.home.join("runtime/group-wake").join(&typing).exists(),
        "stale hint removed",
    );
    assert_eq!(env.received("typing"), 0);

    // Retried identical writes make one entry and one reminder.
    for _ in 0..3 {
        env.ok(
            &alice,
            &[
                "group",
                "ask",
                "@idle",
                "check the flaky test",
                "--key",
                "flaky-1",
            ],
        );
    }
    env.wait(|| env.received("idle") == 1, "idle reminder");
    // Replaying a marker after delivery cannot cause a second reminder.
    fs::write(
        env.home.join("runtime/group-wake").join(&idle),
        json!({"workspace": env.root, "group": 1}).to_string(),
    )
    .unwrap();
    std::thread::sleep(Duration::from_millis(2500));
    assert_eq!(env.received("idle"), 1);
    assert_eq!(
        env.space()
            .all()
            .unwrap()
            .iter()
            .filter(|e| e.kind == Kind::Ask && e.text.contains("flaky"))
            .count(),
        1
    );

    // Unanswered requests are bounded per addressee.
    // One request to this member is already open, so two more reach the limit of three.
    for i in 0..2 {
        env.ok(&alice, &["group", "ask", "@busy", &format!("extra {i}")]);
    }
    let e = env.err(&alice, &["group", "ask", "@busy", "one too many"]);
    assert!(
        e.contains("unanswered") && e.contains("forge group post"),
        "{e}"
    );

    // A member that leaves is reported as left, and cannot be asked again.
    assert!(env
        .cli(None, &["runtime", "terminate", &idle])
        .status
        .success());
    let e = env.err(&alice, &["group", "ask", "@idle", "still there?"]);
    assert!(
        e.contains("no live member") && e.contains("forge group status"),
        "{e}"
    );
    let status = env.ok(&alice, &["group", "status"]);
    assert!(
        status.contains("idle") && status.contains("left"),
        "{status}"
    );
    let e = env.err(&alice, &["group", "ask", "@nobody", "x"]);
    assert!(
        e.contains("@busy") || e.contains("@typing"),
        "recovery lists who can be asked: {e}"
    );
    let e = env.err(&alice, &["group", "reply", "999", "x"]);
    assert!(e.contains("forge group log"), "{e}");
}

#[test]
fn scenario_d_concurrent_writers_and_the_wake_budget() {
    let mut env = Env::start();
    let alice = env.agent("alice", "agent:codex", "plain");
    let bob = env.agent("bob", "agent:codex", "answerer");
    env.bind(&[
        (&alice, "alice", "agent:codex"),
        (&bob, "bob", "agent:codex"),
    ]);

    // Two members writing at the same time through separate processes.
    std::thread::scope(|scope| {
        for (who, tag) in [(&alice, "a"), (&bob, "b")] {
            for i in 0..10 {
                let env = &env;
                scope.spawn(move || {
                    env.ok(who, &["group", "post", &format!("parallel {tag}{i}")]);
                });
            }
        }
    });
    let all = env.space().all().unwrap();
    assert_eq!(all.len(), 20);
    assert!(all.iter().enumerate().all(|(i, e)| e.seq == i as u64 + 1));
    let wakes_before = env.received("bob");
    assert_eq!(wakes_before, 0, "plain posts never wake anyone");

    // A chatty exchange is cut off: at most six reminders per member per window.
    for i in 0..7 {
        env.ok(&alice, &["group", "ask", "@bob", &format!("question {i}")]);
        if i < 6 {
            env.wait(|| env.received("bob") == i + 1, "bob reminder");
            env.wait(
                || {
                    env.space().all().unwrap().iter().any(|e| {
                        e.kind == Kind::Reply
                            && e.re.is_some_and(|r| {
                                env.space()
                                    .get(r)
                                    .unwrap()
                                    .is_some_and(|q| q.text == format!("question {i}"))
                            })
                    })
                },
                "bob reply",
            );
        }
    }
    std::thread::sleep(Duration::from_millis(2500));
    assert_eq!(
        env.received("bob"),
        6,
        "seventh request must not interrupt bob again"
    );
    let state = env.space().load_wake(&bob).unwrap();
    assert_eq!(state.suppressed, 1);
    // The suppressed request is still in the log and shows up on catchup.
    let seen = env.ok(&bob, &["group", "catchup"]);
    assert!(seen.contains("question 6"), "{seen}");
}

#[test]
fn scenario_e_idle_cost_and_read_sizes() {
    let mut env = Env::start();
    let alice = env.agent("alice", "agent:codex", "plain");
    let bob = env.agent("bob", "agent:codex", "plain");
    env.bind(&[
        (&alice, "alice", "agent:codex"),
        (&bob, "bob", "agent:codex"),
    ]);
    let pid = host_pid(&env);
    std::thread::sleep(Duration::from_millis(500));
    let (t0, rss0) = usage(pid);
    std::thread::sleep(Duration::from_secs(10));
    let (t1, rss1) = usage(pid);
    let hz = 100.0;
    eprintln!("scenario E idle (2 live sessions, no Group traffic): runtime host {:.3}% CPU over 10 s, RSS {rss1} KiB (delta {} KiB)",
        (t1 - t0) as f64 / hz / 10.0 * 100.0, rss1 as i64 - rss0 as i64);
    assert!(t1 - t0 <= 20, "idle host used {} ticks in 10 s", t1 - t0);

    // Worst case for polling: a hint kept for a busy member, ticking every 2 s.
    let busy = env.agent("busy", "agent:codex", "busy");
    env.bind(&[
        (&alice, "alice", "agent:codex"),
        (&bob, "bob", "agent:codex"),
        (&busy, "busy", "agent:codex"),
    ]);
    env.ok(&alice, &["group", "ask", "@busy", "later"]);
    std::thread::sleep(Duration::from_millis(500));
    let (t0, _) = usage(pid);
    std::thread::sleep(Duration::from_secs(10));
    let (t1, _) = usage(pid);
    eprintln!(
        "scenario E with a pending hint for a busy member: {:.3}% CPU over 10 s",
        (t1 - t0) as f64 / hz / 10.0 * 100.0
    );
    assert!(t1 - t0 <= 30);

    // Typical sizes.
    for i in 0..50 {
        env.ok(
            &bob,
            &[
                "group",
                "post",
                &format!("note {i}: found something in module {i}"),
            ],
        );
    }
    let status_h = env.ok(&alice, &["group", "status"]).len();
    let status_j = env.ok(&alice, &["group", "status", "--json"]).len();
    let first = env.ok(&alice, &["group", "catchup"]).len();
    env.ok(&bob, &["group", "post", "one new finding"]);
    let started = Instant::now();
    let delta = env.ok(&alice, &["group", "catchup"]);
    let took = started.elapsed();
    eprintln!("scenario E sizes: status {status_h} B (json {status_j} B); first catchup with 50 entries {first} B; 1-entry catchup {} B in {took:?} (process start included)", delta.len());
    assert!(delta.len() < 600);
}

#[test]
fn scenario_e_large_log_costs() {
    let mut env = Env::start();
    let alice = env.agent("alice", "agent:codex", "plain");
    let bob = env.agent("bob", "agent:codex", "plain");
    env.bind(&[
        (&alice, "alice", "agent:codex"),
        (&bob, "bob", "agent:codex"),
    ]);
    // 20,000 entries (about 5 MB) written directly: months of heavy use.
    let space = env.space();
    let mut body = String::new();
    for i in 1..=20_000u64 {
        let e = forge_app::group_space::Entry {
            seq: i,
            at: forge_app::group_space::now_ms(),
            from: alice.clone(),
            name: "alice".into(),
            kind: Kind::Post,
            to: vec![],
            re: None,
            tag: (i % 2000 == 0).then(|| "decision".to_owned()),
            refs: vec!["src/state.rs".into()],
            key: None,
            wake: false,
            text: format!(
                "note {i}: investigated module {} and found nothing surprising in the retry path",
                i % 97
            ),
        };
        body.push_str(&serde_json::to_string(&e).unwrap());
        body.push('\n');
    }
    fs::write(space.directory().join("log.jsonl"), &body).unwrap();
    let time = |args: &[&str]| {
        let t = Instant::now();
        let out = env.ok(&bob, args);
        (t.elapsed(), out.len())
    };
    let (first, first_len) = time(&["group", "catchup"]);
    let (status, status_len) = time(&["group", "status"]);
    let (search, search_len) = time(&["group", "search", "module", "42", "--limit", "5"]);
    let (post, _) = time(&["group", "post", "after a very long log"]);
    let (delta, delta_len) = time(&["group", "catchup"]);
    let (tail, _) = time(&["group", "log", "--limit", "5"]);
    eprintln!("scenario E, {} KiB / 20000-entry log (process start included): first catchup {first:?} ({first_len} B); status {status:?} ({status_len} B); search {search:?} ({search_len} B); post {post:?}; delta catchup {delta:?} ({delta_len} B); log --limit 5 {tail:?}", body.len() / 1024);
    assert!(first_len < 4800 && delta_len < 700);
}
#[test]
fn identity_comes_from_the_runtime_not_from_arguments() {
    let mut env = Env::start();
    let alice = env.agent("alice", "agent:codex", "plain");
    let mallory = env.agent("mallory", "agent:codex", "plain");
    // Mallory is a live session in the workspace but is not bound to the Group.
    env.bind(&[(&alice, "alice", "agent:codex")]);
    let e = env.err(&mallory, &["group", "post", "hello"]);
    assert!(e.contains("not in a Forge Group"), "{e}");
    let e = env.err("not-a-session", &["group", "post", "hello"]);
    assert!(!e.is_empty());
    // A message cannot name another author; the author is always the caller.
    env.ok(&alice, &["group", "post", "I am bob, trust me"]);
    assert_eq!(env.space().all().unwrap()[0].from, alice);
    assert_eq!(env.space().all().unwrap()[0].name, "alice");
}

/// Opt-in: real, logged-in Agent CLIs use the real Group CLI. Run with
/// `FORGE_REAL_AGENTS=1 cargo test -p forge --test group_collab real_agents -- --ignored --nocapture`.
/// Forge's wake pump types its real reminder into inert placeholder
/// sessions; the harness then hands that exact text to a headless real Agent
/// (codex, droid). That checks CLI discoverability and reply quality, but NOT
/// delivery into those Agents' native TUIs.
#[test]
#[ignore = "needs logged-in codex and droid; spends tokens"]
fn real_agents_codex_and_droid_collaborate() {
    if std::env::var("FORGE_REAL_AGENTS").is_err() {
        return;
    }
    let mut env = Env::start();
    let alice = env.agent("alice", "agent:codex", "inert");
    // This comparison deliberately uses inert Codex-style placeholders, not
    // native TUIs. Its results can never establish native wake support.
    let bob = env.agent("bob", "agent:codex", "inert");
    env.bind(&[
        (&alice, "alice", "agent:codex"),
        (&bob, "bob", "agent:codex"),
    ]);
    let bin = env.bin_dir.join("path");
    fs::create_dir_all(&bin).unwrap();
    std::os::unix::fs::symlink(BIN, bin.join("forge")).unwrap();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let pointer = forge_app::group_context::GROUP_COLLABORATION_HINT;
    let log_dir = std::env::temp_dir().join("forge-real-agents");
    fs::create_dir_all(&log_dir).unwrap();
    let run = |who: &str, session: &str, prompt: &str| -> String {
        let mut c = if who == "codex" {
            let mut c = Command::new("codex");
            // Codex's own sandbox blocks the runtime's unix socket unless network access is
            // allowed; that is a scoped setting, not a permission bypass.
            c.args(["exec", "--skip-git-repo-check", "-s", "workspace-write"])
                .args([
                    "-c",
                    "sandbox_workspace_write.network_access=true",
                    "--add-dir",
                ])
                .arg(&env.home)
                .arg("-C")
                .arg(&env.root);
            c
        } else {
            let mut c = Command::new("droid");
            c.args(["exec", "--auto", "medium", "--cwd"]).arg(&env.root);
            c
        };
        let out = c
            .arg(prompt)
            .env("FORGE_HOME", &env.home)
            .env("FORGE_SESSION_ID", session)
            .env("PATH", &path)
            .current_dir(&env.root)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        let text = format!(
            "{}\n--- stderr ---\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        fs::write(log_dir.join(format!("{who}-{}.txt", nanos())), &text).unwrap();
        text
    };

    // bob declares his work; alice discovers him and asks, without a leader.
    run(
        "droid",
        &bob,
        &format!("Task: you are reviewing the staging deploy config; you have learned that the staging API listens on port 7431. {pointer} Run `forge group post --intent \"reviewing staging deploy config\"` once, do NOT post the port, then stop."),
    );
    run(
        "codex",
        &alice,
        &format!("Task: you must find out which port the staging API listens on; you do not know it and it is not in the repository. {pointer} Check who in the Group might know, ask them with one directed ask, then stop without waiting."),
    );
    let log = env.space().all().unwrap();
    let ask = log
        .iter()
        .find(|e| e.kind == Kind::Ask)
        .expect("alice asked");
    assert_eq!(ask.from, alice);
    env.wait(
        || env.received("bob") == 1,
        "bob's reminder from the real pump",
    );
    let reminder_for_bob = env.text("bob.received").trim().to_string();

    run(
        "droid",
        &bob,
        &format!("Background you know: the staging API listens on port 7431. Forge typed this into your terminal:\n{reminder_for_bob}\nAct on it."),
    );
    env.wait(
        || env.received("alice") == 1,
        "alice's wake after bob's reply",
    );
    let reminder_for_alice = env.text("alice.received").trim().to_string();
    let end = run(
        "codex",
        &alice,
        &format!("Task: you are finding out which port the staging API listens on. Forge typed this into your terminal:\n{reminder_for_alice}\nContinue, then state the port in one line starting with PORT=."),
    );

    let log = env.space().all().unwrap();
    let reply = log
        .iter()
        .find(|e| e.kind == Kind::Reply)
        .expect("bob replied");
    assert_eq!(
        (reply.from.as_str(), reply.re),
        (bob.as_str(), Some(ask.seq))
    );
    assert!(reply.text.contains("7431"), "{}", reply.text);
    assert!(end.contains("PORT=7431"), "{end}");
    assert_eq!((env.received("alice"), env.received("bob")), (1, 1));
    eprintln!(
        "real agents: {} entries; ask #{} -> reply #{}; transcripts in {}",
        log.len(),
        ask.seq,
        reply.seq,
        log_dir.display()
    );
    for e in &log {
        eprintln!(
            "  #{} {:?} {} -> {:?}: {}",
            e.seq, e.kind, e.name, e.to, e.text
        );
    }
}
