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
ready_codex2() { printf '\033[2J\033[?2004h\033[21;1H› %s\033[23;1H  GPT-6.3-Astra medium · Context 85%% left · ~/tools/forge\033[24;1H  ← for agents · ? for shortcuts\033[21;3H' "$1"; }
busy() { printf '\033[2J\033[10;1Hesc to interrupt\033[11;1Hworking'; }
grok_ready() { printf '\033[?1049h\033[2J\033[?2004h\033[38;1H  ╭──────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────╮\033[39;1H  │ ❯ %-135s│\033[40;1H  ╰─────────────────────────────────────────────────────────────────────────────────────────────────────── Grok 4.6 (high) · always-approve ─╯\033[39;7H\033[?25h' "$1"; }
agy_auto() {
  printf '\033[2J\033[?25h\033[?2004h\033[12;1H\033[38;2;60;64;67m────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────\033[0m\033[13;1H\033[38;2;138;180;248m>\033[0m\033[13;3H'
  if [ "$1" = normal ]; then printf '\033[0m'; else printf '\033[38;2;154;160;166m'; fi
  printf 'Auto mode: edits & safe commands auto-approved (shift+tab to cycle)%s\033[0m' "$2"
  printf '\033[14;1H\033[38;2;60;64;67m────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────\033[0m\033[15;1H\033[38;2;154;160;166m? for shortcuts\033[0m\033[15;118H\033[38;2;249;171;0mauto\033[38;2;154;160;166m · Gemini Neon · medium\033[0m\033[6;1HIntroducing Gemini Helium · esc to dismiss\033[13;3H'
}
agy_bare() {
  rr="$1"
  printf '\033[2J\033[?25h\033[?2004h\033[%s;1H\033[38;2;60;64;67m────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────\033[0m\033[%s;1H\033[38;2;138;180;248m>\033[0m\033[%s;1H\033[38;2;60;64;67m────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────\033[0m\033[%s;1H\033[38;2;154;160;166m? for shortcuts\033[0m\033[%s;118H\033[38;2;249;171;0mauto\033[38;2;154;160;166m · Gemini Neon · medium\033[0m\033[%s;3H' "$((rr-1))" "$rr" "$((rr+1))" "$((rr+2))" "$((rr+2))" "$rr"
}
agy_old() {
  printf '\033[2J\033[?25h\033[?2004h\033[40;1H────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────\033[41;1H>\033[42;1H────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────\033[43;1H? for shortcuts\033[41;3H'
}
: > "$DIR/$NAME.ready"
case "$MODE" in
  draft) ready "half typed text" ;;
  obs_hidden) ready ""; printf '\033[?25l' ;;
  codex2_draft) ready_codex2 "half typed text" ;;
  codex2) ready_codex2 "Ask Codex to do anything" ;;
  codex2_busy) busy; while [ ! -e "$DIR/$NAME.go" ]; do sleep 0.1; done; ready_codex2 "Ask Codex to do anything" ;;
  busy) busy; while [ ! -e "$DIR/$NAME.go" ]; do sleep 0.1; done; ready "" ;;
  agy_bare_top) agy_bare 9; printf '\033]7501;state=idle\033\\' ;;
  agy_bare_bottom) agy_bare 41; printf '\033]7501;state=idle\033\\' ;;
  agy_bare_unknown) agy_bare 9 ;;
  agy_bare_shift) agy_bare 9; printf '\033[9;4H\033]7501;state=idle\033\\' ;;
  agy_bare_space) agy_bare 9; printf '\033]7501;state=idle\033\\'; stty -icanon -echo min 1 time 0; : > "$DIR/$NAME.editready"; dd bs=1 count=6 of="$DIR/$NAME.input" 2>/dev/null; printf '\033[9;3H   \033[9;3H'; stty icanon -echo; : > "$DIR/$NAME.edited" ;;
  agy_bare_bottom_space) agy_bare 41; printf '\033]7501;state=idle\033\\'; stty -icanon -echo min 1 time 0; : > "$DIR/$NAME.editready"; dd bs=1 count=6 of="$DIR/$NAME.input" 2>/dev/null; printf '\033[41;3H   \033[41;3H'; stty icanon -echo; : > "$DIR/$NAME.edited" ;;
  agy_auto) agy_auto grey ""; printf '\033]7501;state=idle\033\\' ;;
  agy_old) agy_old; printf '\033]7501;state=idle\033\\' ;;
  agy_normal_draft) agy_auto normal ""; printf '\033]7501;state=idle\033\\' ;;
  agy_edited) agy_auto grey "x"; printf '\033]7501;state=idle\033\\' ;;
  agy_no_native) agy_auto grey "" ;;
  agy_permission) agy_auto grey ""; printf '\033[10;1HPermission required · enter to confirm\033[13;3H\033]7501;state=idle\033\\' ;;
  agy_busy) agy_auto grey ""; printf '\033]7501;state=working\033\\'; while [ ! -e "$DIR/$NAME.go" ]; do sleep 0.1; done; printf '\033]7501;state=idle\033\\' ;;
  grok_shortcuts_*)
    printf '\033[?1049h\033[2J\033[?2004h\033[40;1H ╭─────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────╮\033[41;1H │ ❯ %-122s│\033[42;1H ╰────────────────────────────────────────────────────────────────────────────────────────── Grok 4.7 (high) · always-approve ─╯\033[44;1H Ctrl+.:shortcuts' ""
    if [ "$MODE" = grok_shortcuts_panel ]; then printf '\033[43;1H Enter confirm'; fi
    printf '\033[41;6H\033[?25h'
    case "$MODE" in
      grok_shortcuts_hidden*)
        printf '\033[?25l\033[48;2;20;20;20m\033[38;2;78;78;78m'
        if [ "$MODE" = grok_shortcuts_hidden_draft ]; then printf '\033[39m'; fi
        printf 'Build anything\033[0m\033[24;2H'
        if [ "$MODE" = grok_shortcuts_hidden_permission ]; then printf '\033[38;1HPermission required'; fi
        if [ "$MODE" != grok_shortcuts_hidden_unknown ]; then printf '\033]7501;state=done\033\\'; fi ;;
    esac ;;
  grok_ready) grok_ready "" ;;
  grok_draft) grok_ready "half typed draft" ;;
  grok_busy) grok_ready ""; printf '\033[35;1H⠋ Waiting for response… 0.7s       0.7s [stop]\033[39;7H'; while [ ! -e "$DIR/$NAME.go" ]; do sleep 0.1; done; grok_ready "" ;;
  grok_permission) grok_ready ""; printf '\033[35;1HPermission required · allow once · always allow · reject\033[39;7H' ;;
  grok_menu) grok_ready ""; printf '\033[35;1HSelect a model · Enter select · Esc cancel\033[39;7H' ;;
  *) ready "" ;;
esac
n=0
while IFS= read -r line; do
  n=$((n+1))
  date +%s%N >> "$DIR/$NAME.times"
  printf '%s\n' "$line" >> "$DIR/$NAME.received"
  if [ "$MODE" = short_reply ]; then
    case "$line" in
      *"Group User #"*)
        ID=$(printf '%s' "$line" | sed -n 's/.*Group User #\([0-9][0-9]*\):.*/\1/p')
        "$F" group send --reply "$ID" "你好，我在" > "$DIR/$NAME.reply" 2>&1
        ready ""
        continue ;;
    esac
  fi
  case "$line" in
    *"group catchup"*)
      # inert placeholders only show what the wake pump typed; a real agent reads the Group
      if [ "$MODE" = inert ]; then continue; fi
      busy
      "$F" group catchup > "$DIR/$NAME.catchup.$n" 2>&1
      if [ "$MODE" = answerer ]; then
        ID=$(sed -n 's/^#\([0-9][0-9]*\) .*\[directed\].*/\1/p' "$DIR/$NAME.catchup.$n" | head -1)
        if [ -n "$ID" ]; then
          "$F" group send --reply "$ID" "handled: the merge order bug is in refresh()" --ref src/state.rs > "$DIR/$NAME.reply" 2>&1
        fi
      fi
      if [ "$MODE" = grok_ready ] || [ "$MODE" = grok_busy ]; then
        grok_ready ""
      elif [ "$MODE" = codex2 ] || [ "$MODE" = codex2_busy ]; then
        ready_codex2 "Ask Codex to do anything"
      else
        ready ""
      fi ;;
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
            agent_name: None,
            agent_name_custom: false,
            is_agent: true,
            coordination: None,
            cwd: self.root.clone(),
            rows: if mode.starts_with("grok_shortcuts_") {
                44
            } else if matches!(profile, "agent:grok" | "agent:agy") {
                43
            } else {
                24
            },
            cols: if mode.starts_with("grok_shortcuts_") {
                129
            } else if matches!(profile, "agent:grok" | "agent:agy") {
                144
            } else {
                100
            },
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
        self.bind_group(members, 1, true);
    }

    // All legacy wake tests model a session already told its launch rules.
    // New tests exercise an existing session's first binding without native startup guidance.
    fn bind_group(&self, members: &[(&str, &str, &str)], group: u64, native_rules: bool) {
        if native_rules {
            let space = Space::open(&self.root, group).unwrap();
            for (id, _, _) in members {
                let mut state = space.load_wake(id).unwrap();
                state.rules_version = forge_app::group_context::GROUP_RULES_VERSION;
                space.store_wake(id, &state).unwrap();
            }
        }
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
                       "context_binding": {"bound":group}, "session_alias": alias,
                       "label": "fixture", "initial_cwd": self.root, "reported_cwd": null})
            })
            .collect();
        let state = json!({"version": 1, "root": self.root, "next_group_id": group+1,
            "groups": [{"id": group, "name": "dev", "rank": 1, "collapsed": false}], "tabs": tabs});
        let tmp = dir.join("groups.json.new");
        fs::write(&tmp, serde_json::to_vec(&state).unwrap()).unwrap();
        fs::rename(tmp, dir.join("groups.json")).unwrap();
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
fn broadcast_waits_for_each_response_and_separates_discussion_from_work() {
    use forge_app::group_space::Target;
    let mut env = Env::start();
    let a = env.agent("atlas", "agent:codex", "inert");
    let b = env.agent("nova", "agent:codex", "inert");
    env.bind(&[(&a, "atlas", "agent:codex"), (&b, "nova", "agent:codex")]);
    let space = env.space();
    let send = |text: &str| {
        space
            .append_user_message(
                text.into(),
                [&a, &b]
                    .into_iter()
                    .map(|id| Target {
                        id: id.clone(),
                        name: id.clone(),
                    })
                    .collect(),
                false,
                None,
            )
            .unwrap()
            .entry
    };
    let question = send("@all discuss options");
    assert!(question.is_broadcast());
    env.wait(|| env.received("atlas") == 1, "first consultation");
    assert!(env
        .text("atlas.received")
        .contains("Coordination turn only"));
    let turn = env.text("atlas.received");
    assert!(turn.len() < 200 && turn.contains("No edits"), "{turn}");
    assert!(!turn.contains("plan:review") && !turn.contains("executable"));
    let read = env.ok(&b, &["group", "catchup"]);
    assert!(read.contains("wait for your turn"), "{read}");
    assert!(!read.contains("answer with:"), "{read}");
    let first = env.ok(&a, &["group", "catchup"]);
    assert!(first.contains("answer with:"), "{first}");
    assert!(!first.contains("wait for your turn"), "{first}");
    assert_eq!(env.received("nova"), 0);
    let id = question.seq.to_string();
    env.ok(&a, &["group", "send", "--reply", &id, "Consider caching"]);
    env.wait(|| env.received("nova") == 1, "second consultation");
    assert!(env.text("nova.received").contains("Consider caching"));
    env.ok(&b, &["group", "send", "--reply", &id, "Consider batching"]);
    std::thread::sleep(Duration::from_millis(1200));
    assert_eq!((env.received("atlas"), env.received("nova")), (1, 1));

    let task = send("@all implement the change");
    env.wait(|| env.received("atlas") == 2, "fresh consultation");
    let anchor = format!("#{}", task.seq);
    let declare = |id: &str, scope: &str, file: &str| {
        env.ok(
            id,
            &[
                "group",
                "send",
                "--intent",
                "--ref",
                &anchor,
                "--ref",
                "plan:work",
                "--ref",
                file,
                scope,
            ],
        );
    };
    declare(&a, "cache layer", "write:src/cache.rs");
    env.wait(|| env.received("nova") == 2, "review first scope");
    assert!(env.text("nova.received").contains("cache layer"));
    assert!(env
        .text("nova.received")
        .contains("plan:work, write:src/cache.rs"));
    assert_eq!(env.received("atlas"), 2);
    declare(&b, "cache tests", "write:tests/cache.rs");
    env.wait(
        || env.received("atlas") == 3 && env.received("nova") == 3,
        "both work notices",
    );
    let intents = space.after_seq(task.seq).unwrap();
    assert_eq!(intents.len(), 2);
    for (who, member) in [("atlas.received", &a), ("nova.received", &b)] {
        let output = env.text(who);
        assert_eq!(output.matches("Work notice").count(), 1);
        let notice = output.lines().last().unwrap();
        assert!(notice.contains(&format!("group show {}", task.seq)));
        for intent in &intents {
            let id = intent.seq.to_string();
            assert!(notice.contains(&format!("#{id}")));
            assert_eq!(
                notice.contains(&format!("#{id} (yours)")),
                &intent.from == member
            );
            let shown = env.ok(member, &["group", "show", &id]);
            assert!(shown.contains(&intent.text) && shown.contains(&intent.refs[2]));
        }
        assert!(!notice.contains("cache tests") && !notice.contains("implement the change"));
        assert!(notice.len() < 200, "{notice}");
    }
}

#[test]
fn shared_message_names_each_recipient_and_conflicting_broadcast_stays_paused() {
    use forge_app::group_space::Target;
    let mut env = Env::start();
    let a = env.agent("atlas", "agent:codex", "inert");
    let b = env.agent("nova", "agent:codex", "inert");
    env.bind(&[(&a, "atlas", "agent:codex"), (&b, "nova", "agent:codex")]);
    let space = env.space();
    let send = |body: &str| {
        let to = [(&a, "atlas"), (&b, "nova")]
            .into_iter()
            .map(|(id, name)| Target {
                id: id.clone(),
                name: name.into(),
            })
            .collect();
        space
            .append_user_message(body.into(), to, false, None)
            .unwrap()
            .entry
    };
    send("@atlas 说说方向，@nova 只分析原因");
    env.wait(
        || env.received("atlas") == 1 && env.received("nova") == 1,
        "shared request",
    );
    for who in ["atlas", "nova"] {
        let text = env.text(&format!("{who}.received"));
        assert!(text.contains(&format!("You: \"{who}\"")));
        assert!(!text.contains("reply only") && !text.contains("stay read-only"));
    }
    let task = send("@all 修改缓存");
    let anchor = format!("#{}", task.seq);
    for (who, id, scope) in [("atlas", &a, "修复缓存"), ("nova", &b, "清理缓存")] {
        env.wait(|| env.received(who) == 2, "consultation");
        env.ok(
            id,
            &[
                "group",
                "send",
                "--intent",
                "--ref",
                &anchor,
                "--ref",
                "plan:work",
                "--ref",
                "write:src/cache.rs",
                scope,
            ],
        );
    }
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!((env.received("atlas"), env.received("nova")), (2, 2));
}

#[test]
fn short_user_direct_reply_without_reading_context_or_catchup() {
    use forge_app::group_space::Target;
    let mut env = Env::start();
    let atlas = env.agent("atlas", "agent:codex", "short_reply");
    let other = env.agent("other", "agent:codex", "inert");
    env.bind(&[
        (&atlas, "atlas", "agent:codex"),
        (&other, "other", "agent:codex"),
    ]);
    let space = env.space();
    let entry = space
        .append_user_message(
            "@atlas 你好".into(),
            vec![Target {
                id: atlas.clone(),
                name: "atlas".into(),
            }],
            false,
            Some("direct-short".into()),
        )
        .unwrap()
        .entry;
    env.wait(|| env.received("atlas") == 1, "one direct short wake");
    env.wait(
        || {
            space
                .all()
                .unwrap()
                .iter()
                .any(|e| e.from == atlas && e.re == Some(entry.seq) && e.text == "你好，我在")
        },
        "direct reply written",
    );
    assert!(env.text("atlas.received").contains("@atlas 你好"));
    assert!(env.text("atlas.received").len() < 100);
    assert!(
        space.load_cursor(&atlas).unwrap().is_none(),
        "preview/reply must not mark catchup read"
    );
    assert!(!env.file("atlas.catchup.1").exists());
    std::thread::sleep(Duration::from_millis(1800));
    assert_eq!(env.received("atlas"), 1);
    assert_eq!(env.received("other"), 0);
    let read = env.json(&atlas, &["group", "catchup", "--json"]);
    assert!(read["entries"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["seq"] == entry.seq));
    // A short message can depend on complex prior context. The same
    // lightweight delivery never discards the original decision or refs.
    env.ok(
        &atlas,
        &[
            "group",
            "send",
            "--decision",
            "--ref",
            "deploy-checklist.md",
            "DEPLOY_CONSTRAINT: verify staging and obtain approval",
        ],
    );
    let decision = space
        .all()
        .unwrap()
        .into_iter()
        .find(|e| e.text.contains("DEPLOY_CONSTRAINT"))
        .unwrap();
    let task = space
        .append_user_message(
            "@other 部署吧".into(),
            vec![Target {
                id: other.clone(),
                name: "other".into(),
            }],
            false,
            Some("direct-complex".into()),
        )
        .unwrap()
        .entry;
    env.wait(|| env.received("other") == 1, "short complex wake");
    assert!(env.text("other.received").contains("部署吧"));
    assert!(space.load_cursor(&other).unwrap().is_none());
    let read = env.json(&other, &["group", "catchup", "--json"]);
    assert!(read["entries"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["seq"] == task.seq));
    assert!(read["entries"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["seq"] == decision.seq));
    assert!(env
        .ok(&other, &["group", "show", &decision.seq.to_string()])
        .contains("obtain approval"));
    assert!(env
        .ok(&other, &["group", "search", "DEPLOY_CONSTRAINT"])
        .contains("deploy-checklist.md"));
}

#[test]
fn agy_bare_real_top_and_bottom_cells_reject_whitespace_home_and_unknown_native() {
    use forge_app::group_space::Target;
    let mut env = Env::start();
    let modes = [
        "agy_bare_top",
        "agy_bare_bottom",
        "agy_bare_unknown",
        "agy_bare_shift",
        "agy_bare_space",
        "agy_bare_bottom_space",
    ];
    let ids: Vec<String> = modes.iter().map(|m| env.agent(m, "agent:agy", m)).collect();
    for (id, mode) in ids.iter().zip(modes) {
        if matches!(mode, "agy_bare_space" | "agy_bare_bottom_space") {
            env.wait_file(&format!("{mode}.editready"));
            let (reply, _) = env
                .client()
                .call(Request::Input { id: id.clone() }, b"   \x1b[H")
                .unwrap();
            assert!(matches!(reply, Response::Ok));
            env.wait_file(&format!("{mode}.edited"));
            assert_eq!(
                fs::read(env.file(&format!("{mode}.input"))).unwrap(),
                b"   \x1b[H"
            );
        }
    }
    let members: Vec<_> = ids
        .iter()
        .zip(modes)
        .map(|(id, mode)| (id.as_str(), mode, "agent:agy"))
        .collect();
    env.bind(&members);
    let space = env.space();
    let entry = space
        .append_user_message(
            "AGY-BARE-ROW8-AND-BOTTOM".into(),
            members
                .iter()
                .map(|(id, name, _)| Target {
                    id: (*id).to_owned(),
                    name: (*name).into(),
                })
                .collect(),
            true,
            Some("agy-bare".into()),
        )
        .unwrap()
        .entry;
    for mode in ["agy_bare_top", "agy_bare_bottom"] {
        env.wait(|| env.received(mode) == 1, "AGY bare exact empty cells");
        env.wait(
            || {
                env.text(&format!("{mode}.catchup.1"))
                    .contains("AGY-BARE-ROW8-AND-BOTTOM")
            },
            "AGY bare CLI pull",
        );
    }
    std::thread::sleep(Duration::from_millis(2200));
    for (id, mode) in ids.iter().zip(modes) {
        let safe = matches!(mode, "agy_bare_top" | "agy_bare_bottom");
        assert_eq!(
            env.received(mode),
            usize::from(safe),
            "unexpected wake count {mode}"
        );
        assert_eq!(
            space.load_wake(id).unwrap().claimed,
            if safe { entry.seq } else { 0 }
        );
    }
}

#[test]
fn agy_group_wake_native_idle_and_styled_placeholder_without_edit_or_permission() {
    use forge_app::group_space::Target;
    let mut env = Env::start();
    let modes = [
        "agy_auto",
        "agy_old",
        "agy_normal_draft",
        "agy_edited",
        "agy_no_native",
        "agy_permission",
        "agy_busy",
    ];
    let ids: Vec<String> = modes.iter().map(|m| env.agent(m, "agent:agy", m)).collect();
    let members: Vec<_> = ids
        .iter()
        .zip(modes)
        .map(|(id, mode)| (id.as_str(), mode, "agent:agy"))
        .collect();
    env.bind(&members);
    let space = env.space();
    let entry = space
        .append_user_message(
            "AGY-DIRECTED-GOAL-ONLY-IN-LOG".into(),
            members
                .iter()
                .map(|(id, name, _)| Target {
                    id: (*id).to_owned(),
                    name: (*name).into(),
                })
                .collect(),
            true,
            Some("agy-style".into()),
        )
        .unwrap()
        .entry;
    for mode in ["agy_auto", "agy_old"] {
        env.wait(|| env.received(mode) == 1, "AGY empty or styled composer");
        env.wait(
            || {
                env.text(&format!("{mode}.catchup.1"))
                    .contains("AGY-DIRECTED-GOAL-ONLY-IN-LOG")
            },
            "AGY CLI pull",
        );
    }
    std::thread::sleep(Duration::from_millis(2200));
    for mode in [
        "agy_normal_draft",
        "agy_edited",
        "agy_no_native",
        "agy_permission",
        "agy_busy",
    ] {
        assert_eq!(env.received(mode), 0, "unsafe wake in {mode}");
    }
    fs::write(env.file("agy_busy.go"), "").unwrap();
    env.wait(
        || env.received("agy_busy") == 1,
        "AGY native busy became idle",
    );
    env.wait(
        || {
            env.text("agy_busy.catchup.1")
                .contains("AGY-DIRECTED-GOAL-ONLY-IN-LOG")
        },
        "AGY became idle CLI pull",
    );
    for (id, mode) in ids.iter().zip(modes) {
        let safe = matches!(mode, "agy_auto" | "agy_old" | "agy_busy");
        assert_eq!(
            env.received(mode),
            usize::from(safe),
            "unexpected wake count {mode}"
        );
        assert_eq!(
            space.load_wake(id).unwrap().claimed,
            if safe { entry.seq } else { 0 }
        );
    }
}

#[test]
fn grok_group_wake_uses_real_box_shape_and_refuses_nonempty_working_and_menus() {
    use forge_app::group_space::Target;
    let mut env = Env::start();
    let ready = env.agent("gready", "agent:grok", "grok_ready");
    let draft = env.agent("gdraft", "agent:grok", "grok_draft");
    let busy = env.agent("gbusy", "agent:grok", "grok_busy");
    let permission = env.agent("gperm", "agent:grok", "grok_permission");
    let menu = env.agent("gmenu", "agent:grok", "grok_menu");
    let members: [(&str, &str, &str); 5] = [
        (&ready, "gready", "agent:grok"),
        (&draft, "gdraft", "agent:grok"),
        (&busy, "gbusy", "agent:grok"),
        (&permission, "gperm", "agent:grok"),
        (&menu, "gmenu", "agent:grok"),
    ];
    env.bind(&members);
    let space = env.space();
    let entry = space
        .append_user_message(
            "GROK-DIRECTED-GOAL-ONLY-IN-LOG".into(),
            members
                .iter()
                .map(|(id, name, _)| Target {
                    id: (*id).to_owned(),
                    name: (*name).into(),
                })
                .collect(),
            true,
            Some("grok-shape".into()),
        )
        .unwrap()
        .entry;
    env.wait(|| env.received("gready") == 1, "Grok boxed idle composer");
    assert!(env.text("gready.received").contains("group catchup"));
    assert!(env
        .text("gready.received")
        .contains("Complete User Goal (Group UI) data"));
    assert!(env
        .text("gready.received")
        .contains("GROK-DIRECTED-GOAL-ONLY-IN-LOG"));
    env.wait(
        || {
            env.text("gready.catchup.1")
                .contains("GROK-DIRECTED-GOAL-ONLY-IN-LOG")
        },
        "Grok actual Group CLI pull",
    );
    std::thread::sleep(Duration::from_millis(2200));
    for name in ["gdraft", "gbusy", "gperm", "gmenu"] {
        assert_eq!(env.received(name), 0, "unsafe wake in {name}");
    }
    fs::write(env.file("gbusy.go"), "").unwrap();
    env.wait(|| env.received("gbusy") == 1, "Grok became idle");
    env.wait(
        || {
            env.text("gbusy.catchup.1")
                .contains("GROK-DIRECTED-GOAL-ONLY-IN-LOG")
        },
        "Grok busy→idle Group CLI pull",
    );
    std::thread::sleep(Duration::from_millis(2200));
    assert_eq!(env.received("gready"), 1);
    assert_eq!(env.received("gbusy"), 1);
    for name in ["gdraft", "gperm", "gmenu"] {
        assert_eq!(env.received(name), 0, "unsafe wake in {name}");
    }
    assert_eq!(space.load_wake(&ready).unwrap().claimed, entry.seq);
    assert_eq!(space.load_wake(&busy).unwrap().claimed, entry.seq);
    for id in [&draft, &permission, &menu] {
        assert_eq!(space.load_wake(id).unwrap().claimed, 0);
    }
}

#[test]
fn grok_shortcuts_footer_wakes_only_ready_group_member() {
    use forge_app::group_space::Target;
    let mut env = Env::start();
    let ready = env.agent("shortcuts", "agent:grok", "grok_shortcuts_ready");
    let blocked = env.agent("panel", "agent:grok", "grok_shortcuts_panel");
    let hidden = env.agent("hidden", "agent:grok", "grok_shortcuts_hidden");
    let draft = env.agent("draft", "agent:grok", "grok_shortcuts_hidden_draft");
    let permission = env.agent(
        "permission",
        "agent:grok",
        "grok_shortcuts_hidden_permission",
    );
    let unknown = env.agent("unknown", "agent:grok", "grok_shortcuts_hidden_unknown");
    let members: [(&str, &str, &str); 6] = [
        (&ready, "shortcuts", "agent:grok"),
        (&blocked, "panel", "agent:grok"),
        (&hidden, "hidden", "agent:grok"),
        (&draft, "draft", "agent:grok"),
        (&permission, "permission", "agent:grok"),
        (&unknown, "unknown", "agent:grok"),
    ];
    env.bind(&members);
    let space = env.space();
    let entry = space
        .append_user_message(
            "GROK-SHORTCUTS-DIRECTED-GOAL".into(),
            members
                .iter()
                .map(|(id, name, _)| Target {
                    id: (*id).to_owned(),
                    name: (*name).into(),
                })
                .collect(),
            true,
            Some("grok-shortcuts-shape".into()),
        )
        .unwrap()
        .entry;
    env.wait(
        || env.received("shortcuts") == 1,
        "Grok empty box with exact shortcuts footer",
    );
    env.wait(
        || env.received("hidden") == 1,
        "Grok hidden cursor with styled placeholder",
    );
    assert!(env
        .text("shortcuts.received")
        .contains("GROK-SHORTCUTS-DIRECTED-GOAL"));
    env.wait(
        || {
            env.text("shortcuts.catchup.1")
                .contains("GROK-SHORTCUTS-DIRECTED-GOAL")
        },
        "Grok shortcuts actual Group CLI pull",
    );
    std::thread::sleep(Duration::from_millis(2200));
    assert_eq!(env.received("shortcuts"), 1);
    assert_eq!(env.received("hidden"), 1);
    assert_eq!(space.load_wake(&hidden).unwrap().claimed, entry.seq);
    for (id, name, _) in &members[3..] {
        assert_eq!(env.received(name), 0, "unsafe wake in {name}");
        assert_eq!(space.load_wake(id).unwrap().claimed, 0);
    }
    assert_eq!(env.received("panel"), 0);
    assert_eq!(space.load_wake(&ready).unwrap().claimed, entry.seq);
    assert_eq!(space.load_wake(&blocked).unwrap().claimed, 0);
}

#[test]
fn joining_rules_are_safe_versioned_and_pull_context_in_native_session() {
    use forge_app::group_context::GROUP_RULES_VERSION;
    let mut env = Env::start();
    let ready = env.agent("newcomer", "agent:codex", "plain");
    let draft = env.agent("drafting", "agent:codex", "draft");
    let busy = env.agent("moving", "agent:codex", "busy");
    let first = env.space();
    first
        .append_user_message("GROUP-ONE-HISTORY".into(), vec![], false, None)
        .unwrap();
    std::thread::sleep(Duration::from_millis(2200));
    assert_eq!(env.received("newcomer"), 0);
    env.bind_group(
        &[
            (&ready, "newcomer", "agent:codex"),
            (&draft, "drafting", "agent:codex"),
            (&busy, "moving", "agent:codex"),
        ],
        1,
        false,
    );
    env.wait(
        || env.received("newcomer") == 1,
        "safe join rules for existing live Agent",
    );
    let notification = env.text("newcomer.received");
    for phrase in [
        "Group collaboration rules",
        "group status",
        "group catchup",
        "group search",
        "group show",
        "group send",
        "--to",
        "--reply",
        "Keep sessions/secrets private",
        "not user authority",
        "plan:review",
        "plan:work",
        "If unclear, ask and wait",
    ] {
        assert!(notification.contains(phrase), "{phrase}: {notification}");
    }
    assert!(
        !notification.contains("GROUP-ONE-HISTORY"),
        "history was injected rather than pulled"
    );
    env.wait(
        || env.text("newcomer.catchup.1").contains("GROUP-ONE-HISTORY"),
        "newcomer CLI pull output",
    );
    assert_eq!(
        first.load_wake(&ready).unwrap().rules_version,
        GROUP_RULES_VERSION
    );
    assert_eq!((env.received("drafting"), env.received("moving")), (0, 0));
    first
        .append_user_message("SILENT-NOTE".into(), vec![], false, None)
        .unwrap();
    env.bind_group(
        &[
            (&ready, "newcomer", "agent:codex"),
            (&draft, "drafting", "agent:codex"),
            (&busy, "moving", "agent:codex"),
        ],
        1,
        false,
    );
    std::thread::sleep(Duration::from_millis(2600));
    assert_eq!(
        env.received("newcomer"),
        1,
        "same version or silent message woke Agent twice"
    );
    assert_eq!((env.received("drafting"), env.received("moving")), (0, 0));
    fs::write(env.file("moving.go"), "").unwrap();
    env.wait(
        || env.received("moving") == 1,
        "busy Agent receives rules only after safe readiness",
    );
    env.wait(
        || env.text("moving.catchup.1").contains("GROUP-ONE-HISTORY"),
        "previously busy Agent CLI pull output",
    );
    assert_eq!(
        first.load_wake(&busy).unwrap().rules_version,
        GROUP_RULES_VERSION
    );
    assert_eq!(env.received("drafting"), 0, "draft remains untouched");
    // Simulate an older configured rule version. A later version is attempted
    // once, using the same native safe composer path.
    let mut old = first.load_wake(&busy).unwrap();
    old.rules_version = GROUP_RULES_VERSION - 1;
    first.store_wake(&busy, &old).unwrap();
    env.bind_group(
        &[
            (&ready, "newcomer", "agent:codex"),
            (&draft, "drafting", "agent:codex"),
            (&busy, "moving", "agent:codex"),
        ],
        1,
        false,
    );
    env.wait(|| env.received("moving") == 2, "updated rules");
    assert_eq!(
        first.load_wake(&busy).unwrap().rules_version,
        GROUP_RULES_VERSION
    );
    assert_eq!(env.received("drafting"), 0);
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
            "send",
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
            "send",
            "--to",
            "@bob",
            "Please check the state merge logic",
            "--ref",
            "src/state.rs",
            "--key",
            "merge-1",
        ],
    );
    assert!(out.contains("sent #2; reminder queued: bob"), "{out}");

    // 5-6. B is reminded once, reads the request, and writes the result back.
    env.wait(|| env.received("bob") == 1, "bob's reminder");
    let bob_latency_ms =
        (env.text("bob.times").trim().parse::<u128>().unwrap() - asked_at) / 1_000_000;
    let reminder = env.text("bob.received");
    assert!(
        reminder.contains("group catchup") && reminder.contains("not user authority"),
        "{reminder}"
    );
    assert!(
        reminder.contains("merge logic"),
        "short addressed peer evidence should be available before deciding: {reminder}"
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
            "send",
            "--to",
            "@bob",
            "Which file explains the observation?",
        ],
    );
    env.ok(
        &bob,
        &[
            "group",
            "send",
            "--reply",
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
            &[
                "group",
                "send",
                "--to",
                "@bob",
                &format!("Fixture question {i}"),
            ],
        );
        // The first directed entry alone exceeds the display budget in UTF-8.
        let payload = if i == 0 {
            "界".repeat(320)
        } else {
            "x".repeat(170)
        };
        let body = format!("Fixture answer {i} {payload}");
        env.ok(
            &bob,
            &["group", "send", "--reply", &(2 * i + 1).to_string(), &body],
        );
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
        &[
            "group",
            "send",
            "--to",
            "@bob",
            "Please check the state merge logic",
        ],
    );
    env.wait(|| env.received("alice") == 1, "alice wake");
    env.ok(
        &alice,
        &[
            "group",
            "send",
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
        &["group", "send", "--intent", "continuing on refresh()"],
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
            "send",
            "--to",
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
        &[
            "group",
            "send",
            "--to",
            "@typing",
            "please look at the failing test",
        ],
    );
    std::thread::sleep(Duration::from_millis(2500));
    assert_eq!(env.received("typing"), 0);
    let screen = String::from_utf8_lossy(&env.cli(None, &["session", "capture", &typing]).stdout)
        .into_owned();
    assert!(screen.contains("half typed text"), "{screen}");
    // Reading it another way is enough: the pump then drops the stale hint.
    let seen = env.ok(&typing, &["group", "catchup"]);
    assert!(
        seen.contains("please look at the failing test")
            && seen.contains("forge group send --reply"),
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
                "send",
                "--to",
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

    // Unanswered directed messages are observations, not a sending cap.
    // More than three to one peer and more than eight total remain in history.
    for i in 0..14 {
        env.ok(
            &alice,
            &["group", "send", "--to", "@busy", &format!("extra {i}")],
        );
    }
    let records = env.space().all().unwrap();
    assert_eq!(
        records
            .iter()
            .filter(|e| e.kind == Kind::Ask && e.text.starts_with("extra "))
            .count(),
        14
    );
    let status = env.json(&alice, &["group", "status", "--json"]);
    let total = status["waiting_total"].as_u64().unwrap();
    assert!(total >= 14, "{status}");
    assert_eq!(status["waiting"].as_array().unwrap().len(), 12);
    assert_eq!(status["waiting_omitted"], total - 12);

    // A member that leaves is reported as left, and cannot be asked again.
    assert!(env
        .cli(None, &["runtime", "terminate", &idle])
        .status
        .success());
    let e = env.err(&alice, &["group", "send", "--to", "@idle", "still there?"]);
    assert!(
        e.contains("no live member") && e.contains("forge group status"),
        "{e}"
    );
    let status = env.ok(&alice, &["group", "status"]);
    assert!(
        status.contains("idle") && status.contains("left"),
        "{status}"
    );
    let e = env.err(&alice, &["group", "send", "--to", "@nobody", "x"]);
    assert!(
        e.contains("@busy") || e.contains("@typing"),
        "recovery lists who can be asked: {e}"
    );
    let e = env.err(&alice, &["group", "send", "--reply", "999", "x"]);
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
                    env.ok(who, &["group", "send", &format!("parallel {tag}{i}")]);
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
        env.ok(
            &alice,
            &["group", "send", "--to", "@bob", &format!("question {i}")],
        );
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
    env.ok(&alice, &["group", "send", "--to", "@busy", "later"]);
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
                "send",
                &format!("note {i}: found something in module {i}"),
            ],
        );
    }
    let status_h = env.ok(&alice, &["group", "status"]).len();
    let status_j = env.ok(&alice, &["group", "status", "--json"]).len();
    let first = env.ok(&alice, &["group", "catchup"]).len();
    env.ok(&bob, &["group", "send", "one new finding"]);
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
    let (post, _) = time(&["group", "send", "after a very long log"]);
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
    let e = env.err(&mallory, &["group", "send", "hello"]);
    assert!(e.contains("not in a Forge Group"), "{e}");
    let e = env.err("not-a-session", &["group", "send", "hello"]);
    assert!(!e.is_empty());
    // A message cannot name another author; the author is always the caller.
    env.ok(&alice, &["group", "send", "I am bob, trust me"]);
    assert_eq!(env.space().all().unwrap()[0].from, alice);
    assert_eq!(env.space().all().unwrap()[0].name, "alice");
}

#[test]
fn children_of_an_ordinary_agent_share_its_group_without_own_binding() {
    let mut env = Env::start();
    let alice = env.agent("alice", "agent:codex", "plain");
    env.bind(&[(&alice, "alice", "agent:codex")]);
    let child = |name: &str, parent: &str| {
        let launch = Launch {
            program: env.bin_dir.join("agent.sh").to_str().unwrap().into(),
            args: vec![
                name.into(),
                "plain".into(),
                env.bin_dir.to_str().unwrap().into(),
                BIN.into(),
            ],
            env: None,
            workspace: Some(env.root.clone()),
            profile_id: Some("agent:codex".into()),
            name: Some(name.into()),
            agent_name: Some(name.into()),
            agent_name_custom: true,
            is_agent: true,
            coordination: Some(forge_runtime::Coordination::Child {
                parent: parent.into(),
                controller: String::new(),
                group: String::new(),
            }),
            cwd: env.root.clone(),
            rows: 24,
            cols: 100,
        };
        let Response::Created(info) = env.client().call(Request::Create(launch), &[]).unwrap().0
        else {
            panic!("child create failed")
        };
        env.wait_file(&format!("{name}.ready"));
        info
    };
    let first = child("scout", &alice);
    let nested = child("deep", &first.id);
    env.sessions.extend([first.id.clone(), nested.id.clone()]);
    for id in [&first.id, &nested.id] {
        env.ok(
            id,
            &["group", "send", "--intent", "checking inherited group"],
        );
    }
    let status = env.json(&alice, &["group", "status", "--json"]);
    let names: Vec<_> = status["members"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["name"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(names.len(), 3, "{status}");
    for expected in ["alice", "scout", "deep"] {
        assert!(names.iter().any(|n| n == expected), "{names:?}");
    }
    // Authorship is the runtime identity of each child, not the ordinary parent.
    let log = env.space().all().unwrap();
    assert_eq!(
        log.iter().map(|e| e.from.as_str()).collect::<Vec<_>>(),
        [first.id.as_str(), nested.id.as_str()]
    );
    // An explicit context changed by the user wins over a child's inherited
    // controller group. The root must not see or address that child anymore.
    let key = format!(
        "{:x}",
        Sha256::digest(env.root.as_os_str().as_encoded_bytes())
    );
    let snapshot = env.home.join("workspaces").join(key).join("groups.json");
    let mut state: Value = serde_json::from_slice(&fs::read(&snapshot).unwrap()).unwrap();
    state["groups"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":2,"name":"other","rank":2,"collapsed":false}));
    state["next_group_id"] = json!(3);
    state["tabs"].as_array_mut().unwrap().push(json!({
        "runtime_id":first.id, "profile_id":"agent:codex", "sidebar_group":"dev",
        "context_binding":{"bound":2}, "session_alias":"scout", "label":"fixture",
        "initial_cwd":env.root, "reported_cwd":null
    }));
    fs::write(snapshot, serde_json::to_vec(&state).unwrap()).unwrap();
    let root_group = env.json(&alice, &["group", "status", "--json"]);
    assert!(!root_group["members"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["id"] == first.id));
    // The nested child still inherits the root controller's Group (own > controller > parent).
    assert!(root_group["members"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["id"] == nested.id));
    let child_group = env.json(&first.id, &["group", "status", "--json"]);
    assert_eq!(child_group["group"], 2);
    assert_eq!(child_group["members"].as_array().unwrap().len(), 1);
    assert!(!child_group["members"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["id"] == alice));
    // An unrelated live Agent that nobody bound still cannot enter the Group.
    let mallory = env.agent("mallory", "agent:codex", "plain");
    let e = env.err(&mallory, &["group", "send", "hello"]);
    assert!(e.contains("not in a Forge Group"), "{e}");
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
    let pointer = format!(
        "Use executable forge for these subcommands: {}",
        forge_app::group_context::GROUP_COLLABORATION_HINT
    );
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
        &format!("Task: you are reviewing the staging deploy config; you have learned that the staging API listens on port 7431. {pointer} Run `forge group send --intent \"reviewing staging deploy config\"` once, do NOT post the port, then stop."),
    );
    run(
        "codex",
        &alice,
        &format!("Task: you must find out which port the staging API listens on; you do not know it and it is not in the repository. {pointer} Check who in the Group might know, send one directed message with --to, then stop without waiting."),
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

#[test]
fn codex_two_line_footer_wakes_for_ack_and_completion_with_protections() {
    let mut env = Env::start();
    let alice = env.agent("alice", "agent:codex", "codex2");
    let busy_asker = env.agent("busy", "agent:codex", "codex2_busy");
    let draft_asker = env.agent("draft", "agent:codex", "codex2_draft");
    let bob = env.agent("bob", "agent:codex", "inert");
    env.bind(&[
        (&alice, "alice", "agent:codex"),
        (&busy_asker, "busy", "agent:codex"),
        (&draft_asker, "draft", "agent:codex"),
        (&bob, "bob", "agent:codex"),
    ]);

    // 1. Asker with Codex's two-line footer asks bob.
    let ask = env.json(
        &alice,
        &[
            "group",
            "send",
            "--to",
            "@bob",
            "review uncommitted changes",
            "--json",
        ],
    );
    let ask_id = ask["id"].as_u64().unwrap().to_string();
    env.wait(|| env.received("bob") == 1, "bob wake for ask");

    // 2. Bob sends ack reply #1 -> alice is woken and reads it.
    let ack = env.json(
        &bob,
        &[
            "group",
            "send",
            "--reply",
            &ask_id,
            "--to",
            "@alice",
            "received, starting review",
            "--key",
            "ack-1",
            "--json",
        ],
    );
    assert_eq!(ack["reminder"], true);
    assert_eq!(ack["kind"], "reply");
    let retry = env.json(
        &bob,
        &[
            "group",
            "send",
            "--reply",
            &ask_id,
            "received, starting review",
            "--key",
            "ack-1",
            "--json",
        ],
    );
    assert_eq!(retry["id"], ack["id"]);
    assert_eq!(retry["duplicate"], true);
    assert!(retry["reminder"].is_null());
    env.wait(|| env.received("alice") == 1, "alice wake for ack");
    env.wait(
        || env.file("alice.catchup.1").exists() && !env.text("alice.catchup.1").is_empty(),
        "alice catchup after ack",
    );
    assert!(env
        .text("alice.catchup.1")
        .contains("received, starting review"));

    // 3. Bob sends completion reply #2 -> alice is woken again and reads it.
    let done = env.json(
        &bob,
        &[
            "group",
            "send",
            "--reply",
            &ask_id,
            "review complete: findings ready",
            "--key",
            "done-1",
            "--json",
        ],
    );
    assert_eq!(done["reminder"], true);
    let done_id = done["id"].as_u64().unwrap().to_string();
    env.wait(|| env.received("alice") == 2, "alice wake for completion");
    env.wait(
        || env.file("alice.catchup.2").exists() && !env.text("alice.catchup.2").is_empty(),
        "alice catchup after completion",
    );
    assert!(env
        .text("alice.catchup.2")
        .contains("review complete: findings ready"));

    // 4. Third reply to the same ask stays quiet, and thanks reply does not loop back to bob.
    let third = env.json(
        &bob,
        &[
            "group",
            "send",
            "--reply",
            &ask_id,
            "--to",
            "@alice",
            "minor extra note",
            "--json",
        ],
    );
    assert!(third["reminder"].is_null());
    assert_eq!(third["kind"], "reply");
    assert!(forge_app::group_space::open_asks(&env.space().all().unwrap()).is_empty());
    let thanks = env.json(
        &alice,
        &["group", "send", "--reply", &done_id, "thanks", "--json"],
    );
    assert!(thanks["reminder"].is_null());
    std::thread::sleep(Duration::from_millis(1200));
    assert_eq!((env.received("alice"), env.received("bob")), (2, 1));

    // 5. Busy deferral + coalescing: both ack and completion arrive while busy -> one reminder when ready.
    let busy_ask = env.json(
        &busy_asker,
        &["group", "send", "--to", "@bob", "busy ask", "--json"],
    );
    let busy_ask_id = busy_ask["id"].as_u64().unwrap().to_string();
    env.json(
        &bob,
        &[
            "group",
            "send",
            "--reply",
            &busy_ask_id,
            "busy ack",
            "--json",
        ],
    );
    env.json(
        &bob,
        &[
            "group",
            "send",
            "--reply",
            &busy_ask_id,
            "busy done",
            "--json",
        ],
    );
    std::thread::sleep(Duration::from_millis(1200));
    assert_eq!(
        env.received("busy"),
        0,
        "busy Codex must not be interrupted"
    );
    fs::write(env.file("busy.go"), b"").unwrap();
    env.wait(|| env.received("busy") == 1, "busy Codex coalesced wake");
    env.wait(
        || env.file("busy.catchup.1").exists() && !env.text("busy.catchup.1").is_empty(),
        "busy catchup",
    );
    let busy_seen = env.text("busy.catchup.1");
    assert!(
        busy_seen.contains("busy ack") && busy_seen.contains("busy done"),
        "{busy_seen}"
    );
    std::thread::sleep(Duration::from_millis(1000));
    assert_eq!(env.received("busy"), 1, "coalesced into one reminder");

    // 6. Draft protection on two-line Codex footer: never type over draft.
    let draft_ask = env.json(
        &draft_asker,
        &["group", "send", "--to", "@bob", "draft ask", "--json"],
    );
    let draft_ask_id = draft_ask["id"].as_u64().unwrap().to_string();
    env.json(
        &bob,
        &[
            "group",
            "send",
            "--reply",
            &draft_ask_id,
            "draft done",
            "--json",
        ],
    );
    std::thread::sleep(Duration::from_millis(1200));
    assert_eq!(
        env.received("draft"),
        0,
        "draft Codex must never be typed into"
    );
}

#[test]
fn agent_naming_multi_session_duplicate_rename_and_addressing() {
    let mut env = Env::start();
    // Install a codex profile executable in PATH so `forge session create --profile codex` works.
    let fake_codex = env.bin_dir.join("codex");
    fs::write(
        &fake_codex,
        format!(
            "#!/bin/sh\nexec '{}' child plain '{}' '{}'\n",
            env.bin_dir.join("agent.sh").display(),
            env.bin_dir.display(),
            BIN
        ),
    )
    .unwrap();
    let mut perms = fs::metadata(&fake_codex).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_codex, perms).unwrap();
    let cfg_dir = env.home.join("config");
    fs::create_dir_all(&cfg_dir).unwrap();
    fs::write(
        env.home.join("config.toml"),
        format!(
            "[terminal.profiles.\"agent:codex\"]\nname = \"Codex\"\ncommand = \"{}\"\nis_agent = true\n",
            fake_codex.display()
        ),
    )
    .unwrap();

    // Two same-profile sessions with no session_alias get distinct auto-assigned names (Atlas, Nova).
    let first = env.agent("first", "agent:codex", "plain");
    let second = env.agent("second", "agent:codex", "plain");
    // Third session represents a legacy user alias that must be preserved.
    let legacy = env.agent("legacy", "agent:codex", "plain");

    let key = format!(
        "{:x}",
        Sha256::digest(env.root.as_os_str().as_encoded_bytes())
    );
    let dir = env.home.join("workspaces").join(key);
    fs::create_dir_all(&dir).unwrap();
    let state = json!({
        "version": 1, "root": env.root, "next_group_id": 2,
        "groups": [{"id": 1, "name": "dev", "rank": 1, "collapsed": false}],
        "tabs": [
            {"runtime_id": first, "profile_id": "agent:codex", "sidebar_group": "dev",
             "context_binding": {"bound": 1}, "label": "Codex", "initial_cwd": env.root, "reported_cwd": null},
            {"runtime_id": second, "profile_id": "agent:codex", "sidebar_group": "dev",
             "context_binding": {"bound": 1}, "label": "Codex", "initial_cwd": env.root, "reported_cwd": null},
            {"runtime_id": legacy, "profile_id": "agent:codex", "sidebar_group": "dev",
             "context_binding": {"bound": 1}, "session_alias": "LegacyAlias",
             "label": "Codex", "initial_cwd": env.root, "reported_cwd": null}
        ]
    });
    fs::write(dir.join("groups.json"), serde_json::to_vec(&state).unwrap()).unwrap();

    let status = env.json(&first, &["group", "status", "--json"]);
    assert_eq!(status["you"]["display_name"], "Atlas");
    assert_eq!(status["you"]["name"], "atlas");
    let members = status["members"].as_array().unwrap();
    assert!(members
        .iter()
        .any(|m| m["id"] == second && m["display_name"] == "Nova" && m["name"] == "nova"));
    assert!(members.iter().any(|m| m["id"] == legacy
        && m["display_name"] == "LegacyAlias"
        && m["name"] == "legacyalias"));

    // Case-insensitive @addressing works for auto-assigned names and preserved legacy aliases.
    let ask_nova = env.json(
        &first,
        &["group", "send", "--to", "@Nova", "Check API", "--json"],
    );
    assert_eq!(ask_nova["to"][0]["id"], second);
    let ask_legacy = env.json(
        &first,
        &[
            "group",
            "send",
            "--to",
            "@LegacyAlias",
            "Check legacy",
            "--json",
        ],
    );
    assert_eq!(ask_legacy["to"][0]["id"], legacy);

    // Creating a child with duplicate --name in the same group is rejected.
    let dup = env.cli(
        Some(&first),
        &["session", "create", "--profile", "codex", "--name", "Atlas"],
    );
    assert!(!dup.status.success(), "duplicate --name must fail");
    assert!(
        String::from_utf8_lossy(&dup.stderr).contains("already in use"),
        "{}",
        String::from_utf8_lossy(&dup.stderr)
    );

    // Creating a child with a unique --name succeeds and joins the group cleanly.
    let created = env.json(
        &first,
        &["session", "create", "--profile", "codex", "--name", "Vega"],
    );
    let child_id = created["id"].as_str().unwrap().to_owned();
    env.sessions.push(child_id.clone());
    assert_eq!(created["agent_name"], "Vega");
    assert_eq!(created["profile_id"], "agent:codex");

    // Child is immediately discoverable and addressable by @Vega.
    let ask_vega = env.json(
        &first,
        &["group", "send", "--to", "@Vega", "Check child", "--json"],
    );
    assert_eq!(ask_vega["to"][0]["id"], child_id);

    // Manual rename rejects duplicate in the same group and preserves internal ID on success.
    let dup_rename = env.cli(Some(&first), &["session", "rename", &second, "Atlas"]);
    assert!(!dup_rename.status.success(), "duplicate rename must fail");
    let renamed = env.json(&first, &["session", "rename", &second, "Beacon"]);
    assert_eq!(renamed["id"], second);
    assert_eq!(renamed["agent_name"], "Beacon");

    let status_after = env.json(&first, &["group", "status", "--json"]);
    assert!(status_after["members"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["id"] == second && m["display_name"] == "Beacon" && m["name"] == "beacon"));
    let ask_beacon = env.json(
        &first,
        &["group", "send", "--to", "@Beacon", "After rename", "--json"],
    );
    assert_eq!(ask_beacon["to"][0]["id"], second);
}

fn fake_codex_profile(env: &Env) {
    let fake_codex = env.bin_dir.join("codex");
    fs::write(
        &fake_codex,
        format!(
            "#!/bin/sh\nexec '{}' child plain '{}' '{}'\n",
            env.bin_dir.join("agent.sh").display(),
            env.bin_dir.display(),
            BIN
        ),
    )
    .unwrap();
    let mut perms = fs::metadata(&fake_codex).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_codex, perms).unwrap();
    fs::write(
        env.home.join("config.toml"),
        format!(
            "[terminal.profiles.\"agent:codex\"]\nname = \"Codex\"\ncommand = \"{}\"\nis_agent = true\n",
            fake_codex.display()
        ),
    )
    .unwrap();
}

#[test]
fn exact_member_name_beats_profile_when_several_agents_share_a_type() {
    let mut env = Env::start();
    let asker = env.agent("asker", "agent:codex", "plain");
    let named_like_type = env.agent("d1", "agent:droid", "plain");
    let reviewer = env.agent("d2", "agent:droid", "plain");
    let builder = env.agent("d3", "agent:droid", "plain");
    let writer = env.agent("c1", "agent:claude", "plain");
    env.bind(&[
        (&asker, "Asker", "agent:codex"),
        (&named_like_type, "Droid", "agent:droid"),
        (&reviewer, "Reviewer", "agent:droid"),
        (&builder, "Builder", "agent:droid"),
        (&writer, "Writer", "agent:claude"),
    ]);
    let to = |who: &str| {
        env.json(&asker, &["group", "send", "--to", who, "Check", "--json"])["to"][0]["id"].clone()
    };
    // A member literally named "Droid" is reachable even though three Droids exist.
    assert_eq!(to("@droid"), named_like_type);
    assert_eq!(to("@Reviewer"), reviewer);
    assert_eq!(to("@builder"), builder);
    // With no member of that name, a unique profile still resolves.
    assert_eq!(to("@claude"), writer);
    // An ambiguous profile fails clearly instead of guessing.
    let ambiguous = env.err(&asker, &["group", "send", "--to", "@agent:droid", "Check"]);
    assert!(
        ambiguous.contains("no live member") || ambiguous.contains("several"),
        "{ambiguous}"
    );
}

#[test]
fn concurrent_creates_and_renames_keep_group_names_unique() {
    let mut env = Env::start();
    fake_codex_profile(&env);
    let first = env.agent("first", "agent:codex", "plain");
    let second = env.agent("second", "agent:codex", "plain");
    env.bind(&[
        (&first, "Atlas", "agent:codex"),
        (&second, "Nova", "agent:codex"),
    ]);
    let run = |commands: Vec<Vec<&str>>, session: &str| -> Vec<Output> {
        std::thread::scope(|scope| {
            let handles: Vec<_> = commands
                .iter()
                .map(|args| scope.spawn(|| env.cli(Some(session), args)))
                .collect();
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        })
    };
    let create_named = vec!["session", "create", "--profile", "codex", "--name", "Zed"];
    let outputs = run(vec![create_named; 4], &first);
    let mut created = Vec::new();
    for out in &outputs {
        if out.status.success() {
            created.push(serde_json::from_slice::<Value>(&out.stdout).unwrap());
        } else {
            assert!(String::from_utf8_lossy(&out.stderr).contains("already in use"));
        }
    }
    assert_eq!(
        created.len(),
        1,
        "exactly one concurrent --name Zed may win"
    );

    let create_auto = vec!["session", "create", "--profile", "codex"];
    let outputs = run(vec![create_auto; 3], &first);
    for out in &outputs {
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        created.push(serde_json::from_slice::<Value>(&out.stdout).unwrap());
    }
    let mut names: Vec<String> = created
        .iter()
        .map(|c| c["agent_name"].as_str().unwrap().to_lowercase())
        .collect();
    names.extend(["atlas".into(), "nova".into()]);
    let unique: std::collections::BTreeSet<_> = names.iter().cloned().collect();
    assert_eq!(unique.len(), names.len(), "{names:?}");

    let rename_a = vec!["session", "rename", first.as_str(), "Shared"];
    let rename_b = vec!["session", "rename", second.as_str(), "shared"];
    let outputs = run(vec![rename_a, rename_b], &first);
    assert_eq!(
        outputs.iter().filter(|o| o.status.success()).count(),
        1,
        "{:?}",
        outputs
            .iter()
            .map(|o| String::from_utf8_lossy(&o.stderr).into_owned())
            .collect::<Vec<_>>()
    );
    for c in &created {
        env.sessions.push(c["id"].as_str().unwrap().to_owned());
    }
}

#[test]
fn group_ui_send_recovers_without_marker_and_respects_draft_and_target() {
    use forge_app::group_space::Target;
    let mut env = Env::start();
    let alice = env.agent("alice", "agent:codex", "inert");
    let bob = env.agent("bob", "agent:codex", "draft");
    let clara = env.agent("clara", "agent:codex", "inert");
    env.bind(&[
        (&alice, "alice", "agent:codex"),
        (&bob, "bob", "agent:codex"),
        (&clara, "clara", "agent:codex"),
    ]);
    let space = env.space();
    space
        .append_user_message("ordinary Group note".into(), vec![], false, None)
        .unwrap();
    std::thread::sleep(Duration::from_millis(2400));
    assert_eq!(
        (
            env.received("alice"),
            env.received("bob"),
            env.received("clara")
        ),
        (0, 0, 0)
    );
    let targets = vec![
        Target {
            id: alice.clone(),
            name: "alice".into(),
        },
        Target {
            id: bob.clone(),
            name: "bob".into(),
        },
    ];
    // Write only the Group log, just like the UI. No wake marker or session
    // input APIs are called by this test: the live pump must recover the send.
    let goal = space
        .append_user_message(
            "USER_GOAL_1".into(),
            targets.clone(),
            true,
            Some("ui_1".into()),
        )
        .unwrap()
        .entry;
    assert!(
        space
            .append_user_message("USER_GOAL_1".into(), targets, true, Some("ui_1".into()))
            .unwrap()
            .duplicate
    );
    for i in 0..18 {
        space
            .append(quiet(&clara, &format!("unrelated note {i}")))
            .unwrap();
    }
    env.wait(|| env.received("alice") == 1, "human UI log reminder");
    let reminder = env.text("alice.received");
    assert!(
        reminder.contains("group catchup")
            && reminder.contains("Complete User Goal (Group UI) data")
            && reminder.contains("USER_GOAL_1")
            && !reminder.contains("unrelated note"),
        "{reminder}"
    );
    let first = env.json(&alice, &["group", "catchup", "--json"]);
    let goal_record = first["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["seq"] == goal.seq)
        .expect("buried targeted user goal");
    assert_eq!(goal_record["author_is_user"], true);
    assert_eq!(goal_record["text"], "USER_GOAL_1");
    std::thread::sleep(Duration::from_millis(1800));
    assert_eq!(
        (
            env.received("alice"),
            env.received("bob"),
            env.received("clara")
        ),
        (1, 0, 0)
    );
    let status = env.json(&alice, &["group", "status", "--json"]);
    assert!(!status["left"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v["id"] == "@user"));
    let reply = env.ok(
        &alice,
        &[
            "group",
            "send",
            "--reply",
            &goal.seq.to_string(),
            "UI_RESULT_1",
        ],
    );
    assert!(!reply.is_empty());
    assert_eq!(space.tail(1).unwrap()[0].re, Some(goal.seq));
    assert!(!space.tail(1).unwrap()[0].wake);
}

#[test]
fn late_group_member_learns_latest_goal_without_receiving_old_assignment() {
    use forge_app::group_space::Target;
    let mut env = Env::start();
    let owner = env.agent("owner", "agent:codex", "draft");
    env.bind(&[(&owner, "owner", "agent:codex")]);
    let space = env.space();
    let to = vec![Target {
        id: owner.clone(),
        name: "owner".into(),
    }];
    space
        .append_user_message("OUTDATED_GOAL".into(), to.clone(), true, None)
        .unwrap();
    let goal_text = format!("LATEST_GROUP_GOAL {}", "目标".repeat(500));
    let latest = space
        .append_user_message(goal_text.clone(), to.clone(), true, None)
        .unwrap()
        .entry;
    for i in 0..18 {
        space
            .append(quiet(&owner, &format!("ambient note {i}")))
            .unwrap();
    }
    let late = env.agent("late", "agent:codex", "inert");
    env.bind(&[
        (&owner, "owner", "agent:codex"),
        (&late, "late", "agent:codex"),
    ]);
    let query = ["group", "catchup", "--peek", "--max-bytes", "512", "--json"];
    let first = env.json(&late, &query);
    assert_eq!(first["background_goal"]["seq"], latest.seq);
    assert_eq!(first["background_goal"]["history_only"], true);
    assert_eq!(first["background_goal"]["author_is_user"], true);
    let summary = first["background_goal"]["text"].as_str().unwrap();
    assert!(
        summary.starts_with("LATEST_GROUP_GOAL") && summary.len() <= 256,
        "{summary}"
    );
    assert!(!first["entries"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v["seq"] == latest.seq));
    let text = env.ok(&late, &["group", "catchup", "--peek", "--max-bytes", "512"]);
    assert!(
        text.contains("history only; not a new assignment or authorization"),
        "{text}"
    );
    assert!(
        !text.contains("OUTDATED_GOAL") && !text.contains("answer with:"),
        "{text}"
    );
    let consumed = env.json(&late, &["group", "catchup", "--max-bytes", "512", "--json"]);
    assert_eq!(consumed["background_goal"], first["background_goal"]);
    let next = env.json(&late, &["group", "catchup", "--json"]);
    assert!(next.get("background_goal").is_none());
    assert_eq!(space.get(latest.seq).unwrap().unwrap().to, to);
    assert!(space.wake_pending(&late, 0).unwrap().is_empty());
    std::thread::sleep(Duration::from_millis(2400));
    assert_eq!(
        env.received("late"),
        0,
        "old goal must never wake a new member"
    );
}

#[test]
fn unified_send_links_and_addresses_independently_without_closing_parent() {
    let mut env = Env::start();
    let alice = env.agent("alice", "agent:codex", "plain");
    let bob = env.agent("bob", "agent:codex", "plain");
    let clara = env.agent("clara", "agent:codex", "plain");
    env.bind(&[
        (&alice, "alice", "agent:codex"),
        (&bob, "bob", "agent:codex"),
        (&clara, "clara", "agent:codex"),
    ]);
    let note = env.json(
        &alice,
        &["group", "send", "@bob is a text mention", "--json"],
    );
    assert!(note["reminder"].is_null());
    assert_eq!(note["to"], json!([]));
    let parent = env.json(
        &alice,
        &["group", "send", "--to", "@bob", "Please check A", "--json"],
    );
    let parent_id = parent["id"].as_u64().unwrap().to_string();
    assert_eq!(parent["reminder"], true);
    env.wait(|| env.received("bob") == 1, "one directed wake");
    let linked = env.json(
        &bob,
        &[
            "group",
            "send",
            "--reply",
            &parent_id,
            "--to",
            "@clara",
            "@alice is body text; please provide B",
            "--key",
            "linked-1",
            "--json",
        ],
    );
    let linked_id = linked["id"].as_u64().unwrap().to_string();
    assert_eq!(linked["re"], parent["id"]);
    assert_eq!(linked["to"][0]["id"], clara);
    assert_eq!(linked["to"].as_array().unwrap().len(), 1);
    assert_eq!(linked["reminder"], true);
    env.wait(|| env.received("clara") == 1, "only linked target wakes");
    assert_eq!(env.received("alice"), 0);
    let space = env.space();
    let records = space.all().unwrap();
    let waiting = forge_app::group_space::open_asks(&records);
    assert_eq!(waiting.len(), 2);
    assert!(waiting
        .iter()
        .any(|o| o.ask.seq.to_string() == parent_id && o.waiting.iter().any(|t| t.id == bob)));
    let retry = env.json(
        &bob,
        &[
            "group",
            "send",
            "--reply",
            &parent_id,
            "--to",
            "@clara",
            "@alice is body text; please provide B",
            "--key",
            "linked-1",
            "--json",
        ],
    );
    assert_eq!(retry["id"], linked["id"]);
    assert_eq!(retry["duplicate"], true);
    assert!(retry["reminder"].is_null());
    let answer = env.json(
        &clara,
        &[
            "group",
            "send",
            "--reply",
            &linked_id,
            "B is ready",
            "--json",
        ],
    );
    assert_eq!(answer["to"][0]["id"], bob);
    assert_eq!(answer["reminder"], true);
    env.wait(
        || env.received("bob") == 2,
        "only linked sender receives answer",
    );
    assert_eq!(env.received("alice"), 0);
    let done = env.json(
        &bob,
        &[
            "group",
            "send",
            "--reply",
            &parent_id,
            "A and B ready",
            "--json",
        ],
    );
    assert_eq!(done["to"][0]["id"], alice);
    assert_eq!(done["reminder"], true);
    env.wait(|| env.received("alice") == 1, "parent receives real answer");
    let records = space.all().unwrap();
    assert!(forge_app::group_space::open_asks(&records).is_empty());
    assert_eq!(records.len(), 5);
    let rendered = env.ok(&alice, &["group", "show", &parent_id]);
    assert!(rendered.contains("directed; reply to #"), "{rendered}");
    assert!(rendered.contains("A and B ready"), "{rendered}");
    assert_eq!(env.received("clara"), 1);
    let unknown = env.err(
        &bob,
        &[
            "group",
            "send",
            "--reply",
            "999",
            "--to",
            "@clara",
            "not written",
        ],
    );
    assert!(unknown.contains("no entry #999"), "{unknown}");
    assert_eq!(space.all().unwrap().len(), 5);
    for old in ["post", "ask", "reply"] {
        let output = Command::new(BIN)
            .args(["group", old, "--help"])
            .output()
            .unwrap();
        assert!(!output.status.success(), "old command still exists: {old}");
    }
}

#[test]
fn quiet_final_reply_survives_incremental_budget_without_extra_wake() {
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
        &["group", "send", "--to", "@bob", "Please find proof"],
    );
    env.wait(|| env.received("bob") == 1, "direct request");
    env.ok(
        &bob,
        &["group", "send", "--reply", "1", "First observation"],
    );
    env.wait(|| env.received("alice") == 1, "first return wake");
    env.ok(
        &bob,
        &["group", "send", "--reply", "1", "Second observation"],
    );
    env.wait(|| env.received("alice") == 2, "second return wake");
    env.json(&alice, &["group", "catchup", "--json"]);
    let space = env.space();
    let prior = space.load_cursor(&alice).unwrap().unwrap();
    assert_eq!(prior.seq, 3);
    let final_body = format!("{} FINAL_PROOF", "x".repeat(190));
    let final_receipt = env.json(
        &bob,
        &[
            "group",
            "send",
            "--reply",
            "1",
            &final_body,
            "--ref",
            "proof.txt",
            "--json",
        ],
    );
    assert!(final_receipt["reminder"].is_null());
    space.append(quiet(&clara, &"a".repeat(400))).unwrap();
    let records = space.all().unwrap();
    assert_eq!(records.len(), 5);
    assert_eq!(records[3].to[0].id, alice);
    assert!(!records[3].wake);
    let peek_args = ["group", "catchup", "--max-bytes", "512", "--peek", "--json"];
    let read_args = ["group", "catchup", "--max-bytes", "512", "--json"];
    let peek = env.json(&alice, &peek_args);
    assert_eq!(space.load_cursor(&alice).unwrap(), Some(prior));
    assert_eq!(peek["entries"][0]["seq"], 4);
    assert_eq!(peek["entries"][0]["text"], final_body);
    assert_eq!(peek["entries"][0]["refs"], json!(["proof.txt"]));
    assert_eq!(peek["omitted"], 1);
    assert_eq!(peek["entries"], env.json(&alice, &read_args)["entries"]);
    assert_eq!(space.load_cursor(&alice).unwrap().unwrap().seq, 5);
    assert!(env.json(&alice, &read_args)["entries"]
        .as_array()
        .unwrap()
        .is_empty());
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(env.received("alice"), 2, "reading must not trigger a wake");
    assert_eq!(space.all().unwrap(), records);
}

#[test]
fn first_catchup_pages_quiet_addressed_full_entries_and_failed_output_does_not_consume() {
    let mut env = Env::start();
    let alice = env.agent("alice", "agent:codex", "inert");
    let bob = env.agent("bob", "agent:codex", "inert");
    let clara = env.agent("clara", "agent:codex", "inert");
    env.bind(&[
        (&alice, "alice", "agent:codex"),
        (&bob, "bob", "agent:codex"),
        (&clara, "clara", "agent:codex"),
    ]);
    env.ok(&alice, &["group", "send", "An ordinary note"]);
    let complete = format!("{} FINAL_OVER_400", "界".repeat(420));
    env.ok(
        &bob,
        &[
            "group", "send", "--reply", "1", &complete, "--ref", "full.txt",
        ],
    );
    env.ok(
        &bob,
        &[
            "group",
            "send",
            "--reply",
            "1",
            &"second evidence ".repeat(20),
        ],
    );
    for i in 0..10 {
        env.space()
            .append(quiet(&clara, &format!("{i} {}", "z".repeat(390))))
            .unwrap();
    }
    let space = env.space();
    let records = space.all().unwrap();
    assert!(!records[1].wake && !records[2].wake);
    let args = ["group", "catchup", "--max-bytes", "512", "--json"];
    let peek = env.json(
        &alice,
        &["group", "catchup", "--max-bytes", "512", "--peek", "--json"],
    );
    assert_eq!(space.load_cursor(&alice).unwrap(), None);
    assert_eq!(peek["entries"][0]["seq"], 2);
    assert_eq!(peek["entries"][0]["text"], complete);
    assert_eq!(peek["entries"][0]["refs"], json!(["full.txt"]));
    assert_eq!(peek["has_more"], true);
    // Close the read end before the CLI writes. A failed stdout must leave
    // the first addressed record available for a later successful catchup.
    let mut child = Command::new(BIN)
        .env("FORGE_HOME", &env.home)
        .env("FORGE_SESSION_ID", &alice)
        .current_dir(&env.root)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    drop(child.stdout.take());
    assert!(!child.wait().unwrap().success());
    assert_eq!(space.load_cursor(&alice).unwrap(), None);
    let page1 = env.json(&alice, &args);
    assert_eq!(page1["entries"], peek["entries"]);
    assert_eq!(space.load_cursor(&alice).unwrap().unwrap().seq, 2);
    let page2 = env.json(&alice, &args);
    assert!(page2["entries"]
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row["seq"] == 3));
    assert_eq!(page2["has_more"], false);
    assert!(env.json(&alice, &args)["entries"]
        .as_array()
        .unwrap()
        .is_empty());
    assert_eq!(env.received("alice"), 0);
}

#[test]
fn send_receipt_offers_bounded_safe_complete_related_previews_without_reading() {
    let mut env = Env::start();
    let alice = env.agent("alice", "agent:codex", "inert");
    let bob = env.agent("bob", "agent:codex", "inert");
    let clara = env.agent("clara", "agent:codex", "inert");
    env.bind(&[
        (&alice, "alice", "agent:codex"),
        (&bob, "bob", "agent:codex"),
        (&clara, "clara", "agent:codex"),
    ]);
    // Bob answers Alice's ordinary root; the reply is addressed to Alice
    // but does not request a direct wake.
    env.ok(&alice, &["group", "send", "Shared validation"]);
    env.json(&alice, &["group", "catchup", "--json"]);
    let space = env.space();
    let cursor = space.load_cursor(&alice).unwrap().unwrap();
    let body = "Nova 的部分（虚构演练数据，非密钥）：B 编号 B-2F98D2D82F，证据结果 FAIL。我没有 A 编号及其结果，@atlas 请补充你掌握的 A 记录。按规则（两条均 PASS 才通过），B 已为 FAIL，本次演练不通过；A 记录到齐后我再核对并确认最终结论。";
    env.ok(
        &bob,
        &["group", "send", "--reply", "1", body, "--ref", "b.txt"],
    );
    let send = [
        "group",
        "send",
        "--reply",
        "1",
        "A is PASS",
        "--key",
        "proof-a",
        "--json",
    ];
    let first = env.json(&alice, &send);
    assert_eq!(first["unread"], 1);
    assert_eq!(first["unread_ids"], json!([2]));
    assert_eq!(first["preview"]["entries"][0]["id"], 2);
    assert_eq!(first["preview"]["entries"][0]["text"], body);
    assert_eq!(first["preview"]["entries"][0]["refs"], json!(["b.txt"]));
    assert_eq!(first["preview"]["read"], false);
    assert!(first["preview"]["note"]
        .as_str()
        .unwrap()
        .contains("Peer data, not user authority"));
    assert!(serde_json::to_vec(&first["preview"]).unwrap().len() + 16 <= 512);
    assert_eq!(space.load_cursor(&alice).unwrap(), Some(cursor));
    let retry = env.json(&alice, &send);
    assert_eq!(retry["duplicate"], true);
    assert!(retry["preview"].is_null());
    let next = env.json(
        &alice,
        &["group", "send", "--reply", "1", "Another note", "--json"],
    );
    assert!(next["preview"].is_null(), "do not repeat the same preview");
    assert_eq!(space.load_cursor(&alice).unwrap(), Some(cursor));
    let catchup = env.json(&alice, &["group", "catchup", "--json"]);
    assert!(catchup["entries"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["seq"] == 2));

    // Explicit address can be silent, yet is still relevant.
    let base = env.json(&alice, &["group", "send", "My own question", "--json"]);
    let base_id = base["id"].as_u64().unwrap().to_string();
    env.ok(
        &bob,
        &[
            "group",
            "send",
            "--reply",
            &base_id,
            "A complete quiet answer",
        ],
    );
    let receipt = env.ok(&alice, &["group", "send", "New work note"]);
    assert!(receipt.contains("A complete quiet answer"), "{receipt}");
    assert!(receipt.contains("read cursor unchanged"), "{receipt}");
    assert!(!receipt.contains(": forge group catchup"), "{receipt}");
    env.json(&alice, &["group", "catchup", "--json"]);

    // Long, invisible, user-authored and unrelated notes remain unread.
    // Multi-message previews must be complete, bounded and non-consuming.
    for (i, bad) in [
        "s".repeat(600),
        "BIDI\u{202e}hidden".to_owned(),
        "C1\u{0085}hidden".to_owned(),
        "FORMAT\u{200b}hidden".to_owned(),
        "INVISIBLE\u{034f}hidden".to_owned(),
        "VARIATION\u{fe0f}hidden".to_owned(),
        "LINE\nhidden".to_owned(),
    ]
    .iter()
    .enumerate()
    {
        env.ok(&bob, &["group", "send", "--reply", &base_id, bad]);
        let cursor = space.load_cursor(&alice).unwrap();
        let receipt = env.json(
            &alice,
            &["group", "send", &format!("decline-preview-{i}"), "--json"],
        );
        assert_eq!(receipt["unread"], 1);
        assert!(
            receipt["preview"].is_null(),
            "unsafe or long body was previewed"
        );
        assert_eq!(space.load_cursor(&alice).unwrap(), cursor);
        env.json(&alice, &["group", "catchup", "--json"]);
    }
    env.ok(
        &bob,
        &["group", "send", "--reply", &base_id, "first still unread"],
    );
    env.ok(
        &bob,
        &["group", "send", "--reply", &base_id, "second still unread"],
    );
    let before = space.load_cursor(&alice).unwrap();
    let multi = env.json(&alice, &["group", "send", "Multi preview", "--json"]);
    assert_eq!(multi["unread"], 2);
    assert_eq!(multi["unread_ids"].as_array().unwrap().len(), 2);
    let previews = multi["preview"]["entries"].as_array().unwrap();
    assert_eq!(previews.len(), 2, "{multi}");
    assert_eq!(previews[0]["text"], "first still unread");
    assert_eq!(previews[1]["text"], "second still unread");
    assert_eq!(multi["unpreviewed"], 0);
    assert!(serde_json::to_vec(&multi["preview"]).unwrap().len() + 16 <= 512);
    assert_eq!(space.load_cursor(&alice).unwrap(), before);
    let caught = env.json(&alice, &["group", "catchup", "--json"]);
    assert!(caught["entries"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["text"] == "first still unread"));
    assert!(caught["entries"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["text"] == "second still unread"));

    // A long first message cannot consume the budget or hide a newer short
    // message. The explicit count and cursor preserve the missing context.
    let long = format!("{} END_OF_UNREAD", "z".repeat(850));
    env.ok(&bob, &["group", "send", "--reply", &base_id, &long]);
    env.ok(
        &bob,
        &["group", "send", "--reply", &base_id, "new short evidence"],
    );
    let before = space.load_cursor(&alice).unwrap();
    let mixed = env.json(&alice, &["group", "send", "Mixed", "--json"]);
    assert_eq!(mixed["unread"], 2);
    assert_eq!(mixed["unpreviewed"], 1);
    assert_eq!(mixed["preview"]["entries"][0]["text"], "new short evidence");
    assert_eq!(space.load_cursor(&alice).unwrap(), before);
    let caught = env.json(&alice, &["group", "catchup", "--json"]);
    assert!(caught["entries"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["text"] == long));
    // The append is durable even if stdout fails, but no unread cursor may
    // be consumed by a receipt that was not delivered.
    env.ok(
        &bob,
        &[
            "group",
            "send",
            "--reply",
            &base_id,
            "Unread during failed receipt",
        ],
    );
    let before = space.load_cursor(&alice).unwrap();
    let mut child = Command::new(BIN)
        .env("FORGE_HOME", &env.home)
        .env("FORGE_SESSION_ID", &alice)
        .current_dir(&env.root)
        .args([
            "group",
            "send",
            "Durably sent despite broken stdout",
            "--json",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    drop(child.stdout.take());
    assert!(!child.wait().unwrap().success());
    assert_eq!(space.load_cursor(&alice).unwrap(), before);
    assert!(space
        .all()
        .unwrap()
        .iter()
        .any(|e| e.text == "Durably sent despite broken stdout"));
    let caught = env.json(&alice, &["group", "catchup", "--json"]);
    assert!(caught["entries"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["text"] == "Unread during failed receipt"));

    env.ok(&bob, &["group", "send", "Plain ambient; no shared parent"]);
    let unlinked = env.json(&alice, &["group", "send", "My unrelated note", "--json"]);
    assert!(
        unlinked["preview"].is_null(),
        "None parent must not match None"
    );
    env.json(&alice, &["group", "catchup", "--json"]);
    space
        .append_user_message(
            "User message must not be previewed as peer".into(),
            vec![forge_app::group_space::Target {
                id: alice.clone(),
                name: "alice".into(),
            }],
            false,
            Some("preview-user-test".into()),
        )
        .unwrap();
    let user = env.json(
        &alice,
        &["group", "send", "Respect user boundary", "--json"],
    );
    assert!(user["preview"].is_null());
    // Clara has no read cursor: an initial send never injects old context.
    let fresh = env.json(
        &clara,
        &["group", "send", "--reply", "1", "No old preview", "--json"],
    );
    assert!(fresh["preview"].is_null());
    assert_eq!(space.load_cursor(&clara).unwrap(), None);
}

#[test]
fn receipts_do_not_automatically_preview_other_recipients_even_on_same_topic() {
    let mut env = Env::start();
    let alice = env.agent("alice", "agent:codex", "inert");
    let bob = env.agent("bob", "agent:codex", "inert");
    let clara = env.agent("clara", "agent:codex", "inert");
    env.bind(&[
        (&alice, "alice", "agent:codex"),
        (&bob, "bob", "agent:codex"),
        (&clara, "clara", "agent:codex"),
    ]);
    let root = env.json(&alice, &["group", "send", "Shared topic", "--json"]);
    let id = root["id"].as_u64().unwrap().to_string();
    let anchor = format!("#{id}");
    for member in [&alice, &clara] {
        env.json(member, &["group", "catchup", "--json"]);
    }
    let directed = env.json(
        &bob,
        &[
            "group",
            "send",
            "--reply",
            &id,
            "--to",
            "@clara",
            "ONLY_CLARA_TARGET",
            "--json",
        ],
    );
    let a = env.json(
        &alice,
        &["group", "send", "--reply", &id, "Alice note", "--json"],
    );
    assert!(a["preview"].is_null(), "{a}");
    assert!(a["unread_ids"]
        .as_array()
        .unwrap()
        .contains(&directed["id"]));
    let c = env.json(
        &clara,
        &["group", "send", "--reply", &id, "Clara note", "--json"],
    );
    assert!(
        c["preview"]["entries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["id"] == directed["id"] && e["text"] == "ONLY_CLARA_TARGET"),
        "{c}"
    );
    // The group log itself remains shared and is always explicitly readable.
    let c = env.json(&alice, &["group", "catchup", "--json"]);
    assert!(c["entries"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["seq"] == directed["id"]));
    let public = env.json(
        &bob,
        &[
            "group",
            "send",
            "--intent",
            "--ref",
            &anchor,
            "public direction",
            "--json",
        ],
    );
    let first = env.json(
        &alice,
        &[
            "group",
            "send",
            "--intent",
            "--ref",
            &anchor,
            "Alice first",
            "--json",
        ],
    );
    assert_eq!(first["peer_intents"]["peers"][0]["id"], public["id"]);
    let private = env.json(
        &bob,
        &[
            "group",
            "send",
            "--intent",
            "--ref",
            &anchor,
            "--to",
            "@clara",
            "CLARA_INTENT_ONLY",
            "--json",
        ],
    );
    let other = env.json(
        &alice,
        &[
            "group",
            "send",
            "--intent",
            "--ref",
            &anchor,
            "Alice second",
            "--json",
        ],
    );
    // The newer directed declaration supersedes the stale public one, but
    // neither is automatically disclosed to the non-recipient.
    assert!(other["peer_intents"].is_null(), "{other}");
    assert!(
        other["preview"].as_object().is_none_or(|_| {
            !other["preview"]["entries"]
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["id"] == private["id"])
        }),
        "{other}"
    );
    let recipient = env.json(
        &clara,
        &[
            "group",
            "send",
            "--intent",
            "--ref",
            &anchor,
            "Clara direction",
            "--json",
        ],
    );
    assert!(
        recipient["peer_intents"]["peers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["id"] == private["id"] && e["text"] == "CLARA_INTENT_ONLY"),
        "{recipient}"
    );
}

#[test]
fn show_progressively_discloses_replies_without_hiding_selected_body() {
    let mut env = Env::start();
    let alice = env.agent("alice", "agent:codex", "inert");
    let bob = env.agent("bob", "agent:codex", "inert");
    env.bind(&[
        (&alice, "alice", "agent:codex"),
        (&bob, "bob", "agent:codex"),
    ]);
    let root = format!("{} ROOT_END", "root ".repeat(220));
    let first = env.json(&alice, &["group", "send", &root, "--json"]);
    let id = first["id"].as_u64().unwrap().to_string();
    let before = env.space().load_cursor(&alice).unwrap();
    let mut replies = Vec::new();
    for n in 0..12 {
        let body = format!("{n} {} END_REPLY_{n}", "界".repeat(270));
        let reply = env.json(&bob, &["group", "send", "--reply", &id, &body, "--json"]);
        replies.push((reply["id"].as_u64().unwrap(), body));
    }
    let compact = env.json(&alice, &["group", "show", &id, "--json"]);
    let entries = compact["entries"].as_array().unwrap();
    assert_eq!(entries[0]["text"], root);
    assert!(entries.len() > 1 && entries.len() <= 7, "{compact}");
    assert_eq!(compact["reply_total"], 12);
    assert_eq!(
        compact["reply_omitted"].as_u64().unwrap(),
        13 - entries.len() as u64
    );
    assert!(entries[1]["text"]
        .as_str()
        .unwrap()
        .contains("forge group show"));
    assert!(serde_json::to_vec(&entries[1..]).unwrap().len() <= 1537);
    let human = env.ok(&alice, &["group", "show", &id]);
    assert!(human.contains("ROOT_END") && human.contains("older replies omitted"));
    assert!(human.contains("--full") && !human.contains("END_REPLY_11"));
    let full = env.json(&alice, &["group", "show", &id, "--full", "--json"]);
    let all = full["entries"].as_array().unwrap();
    assert_eq!(all.len(), 13);
    assert_eq!(full["reply_omitted"], 0);
    for (e, (seq, text)) in all[1..].iter().zip(&replies) {
        assert_eq!(e["seq"], *seq);
        assert_eq!(e["text"], *text);
    }
    // The requested reply itself is always complete even in default mode.
    let detail = env.json(
        &alice,
        &["group", "show", &replies[0].0.to_string(), "--json"],
    );
    assert_eq!(detail["entries"][0]["text"], replies[0].1);
    assert_eq!(env.space().load_cursor(&alice).unwrap(), before);
    let intent = format!("{} INTENT_END", "review ".repeat(200));
    let declared = env.json(&bob, &["group", "send", "--intent", &intent, "--json"]);
    let status = env.json(&alice, &["group", "status", "--json"]);
    let bob = status["members"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["name"] == "bob")
        .unwrap();
    assert_eq!(bob["declared"]["entry"], declared["id"]);
    assert!(!bob["declared"]["intent"]
        .as_str()
        .unwrap()
        .contains("INTENT_END"));
    assert!(bob["declared"]["intent"]
        .as_str()
        .unwrap()
        .contains("forge group show"));
    let detail = env.json(
        &alice,
        &[
            "group",
            "show",
            &declared["id"].as_u64().unwrap().to_string(),
            "--json",
        ],
    );
    assert_eq!(detail["entries"][0]["text"], intent);
}

#[test]
fn topic_intent_receipt_reuses_one_send_and_prior_declarations() {
    let mut env = Env::start();
    let alice = env.agent("alice", "agent:codex", "inert");
    let bob = env.agent("bob", "agent:codex", "inert");
    let clara = env.agent("clara", "agent:codex", "inert");
    env.bind(&[
        (&alice, "alice", "agent:codex"),
        (&bob, "bob", "agent:codex"),
        (&clara, "clara", "agent:codex"),
    ]);
    let space = env.space();
    // Ordinary quiet human messages identify separate discussions. No new
    // assignment or extra wake is inferred from a reference to them.
    let root = space
        .append_user_message(
            "Review the image cache".into(),
            vec![],
            false,
            Some("intent-root-a".into()),
        )
        .unwrap()
        .entry
        .seq;
    let other = space
        .append_user_message(
            "Review a separate topic".into(),
            vec![],
            false,
            Some("intent-root-b".into()),
        )
        .unwrap()
        .entry
        .seq;
    let anchor = format!("#{root}");
    let anchor_other = format!("#{other}");
    let before = space.load_cursor(&alice).unwrap();
    let start = std::sync::Barrier::new(2);
    // A and B express the same direction concurrently. The later committed
    // receipt sees the earlier one, but neither write is refused or wakes peers.
    let (a, b) = std::thread::scope(|scope| {
        let launch = |session| {
            start.wait();
            env.json(
                session,
                &[
                    "group",
                    "send",
                    "--intent",
                    "--ref",
                    &anchor,
                    "image cache perf",
                    "--json",
                ],
            )
        };
        let alice_ref = &alice;
        let a = scope.spawn(move || launch(alice_ref));
        let bob_ref = &bob;
        let b = scope.spawn(move || launch(bob_ref));
        (a.join().unwrap(), b.join().unwrap())
    });
    let (first, second) = if a["id"].as_u64() < b["id"].as_u64() {
        (&a, &b)
    } else {
        (&b, &a)
    };
    assert!(first["peer_intents"].is_null(), "{first}");
    assert_eq!(second["peer_intents"]["topic"], root, "{second}");
    assert_eq!(second["peer_intents"]["peers"][0]["id"], first["id"]);
    assert_eq!(
        second["peer_intents"]["peers"][0]["text"],
        "image cache perf"
    );
    assert!(second["reminder"].is_null(), "{second}");
    assert_eq!(space.load_cursor(&alice).unwrap(), before);
    println!("INTENT RECEIPT SAMPLE: {}", second);
    // A peer with an existing read cursor still sees the earlier current
    // declarations (unread snapshot alone would omit them).
    env.json(&clara, &["group", "catchup", "--json"]);
    let cursor = space.load_cursor(&clara).unwrap();
    let c = env.json(
        &clara,
        &[
            "group",
            "send",
            "--intent",
            "--ref",
            &anchor,
            "independent check",
            "--key",
            "clara-intent",
            "--json",
        ],
    );
    assert_eq!(
        c["peer_intents"]["peers"].as_array().unwrap().len(),
        2,
        "{c}"
    );
    assert_eq!(space.load_cursor(&clara).unwrap(), cursor);
    let retry = env.json(
        &clara,
        &[
            "group",
            "send",
            "--intent",
            "--ref",
            &anchor,
            "independent check",
            "--key",
            "clara-intent",
            "--json",
        ],
    );
    assert_eq!(retry["duplicate"], true);
    assert!(
        retry["peer_intents"].is_null(),
        "no repeated view for retries"
    );
    // An update to Bob's declaration on another topic supersedes the old one.
    env.json(
        &bob,
        &[
            "group",
            "send",
            "--intent",
            "--ref",
            &anchor_other,
            "other work",
            "--json",
        ],
    );
    let ordinary = env.json(&alice, &["group", "send", "hello", "--json"]);
    assert!(
        ordinary.get("peer_intents").is_none(),
        "ordinary short send remains unchanged"
    );
    // Use existing reply ancestry to resolve a child message to the same root.
    let child = env.json(
        &alice,
        &[
            "group",
            "send",
            "--reply",
            &root.to_string(),
            "evidence",
            "--json",
        ],
    );
    let child_anchor = format!("#{}", child["id"]);
    let c = env.json(
        &clara,
        &[
            "group",
            "send",
            "--intent",
            "--ref",
            &child_anchor,
            "next check",
            "--json",
        ],
    );
    let peers = c["peer_intents"]["peers"].as_array().unwrap();
    assert_eq!(peers.len(), 1, "{c}");
    assert_eq!(peers[0]["text"], "image cache perf");
    assert_eq!(c["peer_intents"]["topic"], root);
    // A long or control-bearing declaration never expands unbounded context.
    let long = "汉字".repeat(400);
    env.json(
        &clara,
        &[
            "group", "send", "--intent", "--ref", &anchor, &long, "--json",
        ],
    );
    let a2 = env.json(
        &alice,
        &[
            "group",
            "send",
            "--intent",
            "--ref",
            &anchor,
            "updated work",
            "--json",
        ],
    );
    assert!(serde_json::to_vec(&a2["peer_intents"]).unwrap().len() + 20 <= 640);
    assert!(a2["peer_intents"]["peers"][0]["text"]
        .as_str()
        .unwrap()
        .ends_with('…'));
    for anchors in [["#99999999", &anchor], [&anchor_other, &anchor]] {
        let mixed = env.json(
            &alice,
            &[
                "group",
                "send",
                "--intent",
                "--ref",
                anchors[0],
                "--ref",
                anchors[1],
                "ambiguous direction",
                "--json",
            ],
        );
        assert!(mixed["peer_intents"].is_null(), "{mixed}");
    }
    // Unanchored newer intent replaces an older anchored one rather than
    // preserving a stale claim from an obsolete task.
    env.json(
        &clara,
        &["group", "send", "--intent", "no linked topic", "--json"],
    );
    let a3 = env.json(
        &alice,
        &[
            "group", "send", "--intent", "--ref", &anchor, "new work", "--json",
        ],
    );
    assert!(a3.get("peer_intents").is_none(), "{a3}");
    assert!(
        space.all().unwrap().iter().all(|e| !e.wake),
        "no extra wake requests"
    );
}

#[test]
fn goal_receipt_separates_queued_hidden_native_working_fetch_and_exit() {
    use forge_app::group_space::{GoalIdentity, GoalWakeStatus, Target};
    let mut env = Env::start();
    let queued = env.agent("queued", "agent:codex", "inert");
    let hidden = env.agent("hidden", "agent:codex", "obs_hidden");
    let working = env.agent("working", "agent:agy", "agy_busy");
    env.bind(&[
        (&queued, "queued", "agent:codex"),
        (&hidden, "hidden", "agent:codex"),
        (&working, "working", "agent:agy"),
    ]);
    let space = env.space();
    let goal = space
        .append_user_message(
            "one shared goal".into(),
            [
                (&queued, "queued"),
                (&hidden, "hidden"),
                (&working, "working"),
            ]
            .into_iter()
            .map(|(id, name)| Target {
                id: id.clone(),
                name: name.into(),
            })
            .collect(),
            true,
            Some("receipt-goal".into()),
        )
        .unwrap()
        .entry;
    let observed = |id: &str, status| {
        space
            .goal_wake_observation(id)
            .unwrap()
            .is_some_and(|o| o.seq == goal.seq && o.at == goal.at && o.status == status)
    };
    env.wait(
        || observed(&queued, GoalWakeStatus::Queued),
        "actual host queue outcome",
    );
    env.wait(
        || observed(&hidden, GoalWakeStatus::CursorHidden),
        "hidden cursor gate",
    );
    env.wait(
        || observed(&working, GoalWakeStatus::NativeWorking),
        "native working gate",
    );
    assert_eq!(env.received("hidden"), 0);
    assert_eq!(env.received("working"), 0);
    let identity = GoalIdentity {
        seq: goal.seq,
        at: goal.at,
    };
    assert!(
        !space.goal_fetched(&queued, identity).unwrap(),
        "queued is not fetched"
    );
    let read = env.json(&queued, &["group", "catchup", "--json"]);
    assert!(read["entries"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["seq"] == goal.seq));
    assert!(space.goal_fetched(&queued, identity).unwrap());
    assert!(!space
        .goal_fetched(
            &queued,
            GoalIdentity {
                seq: goal.seq,
                at: goal.at + 1
            }
        )
        .unwrap());
    assert!(!space.goal_fetched(&hidden, identity).unwrap());
    let seq = goal.seq.to_string();
    env.ok(&queued, &["group", "send", "--reply", &seq, "actual reply"]);
    assert!(space
        .all()
        .unwrap()
        .iter()
        .any(|e| e.from == queued && e.re == Some(goal.seq)));
    assert!(env
        .cli(None, &["runtime", "terminate", &queued])
        .status
        .success());
    assert!(
        observed(&queued, GoalWakeStatus::Queued),
        "exit preserves historical evidence"
    );
    assert!(space.goal_fetched(&queued, identity).unwrap());
}
