use super::*;
use crate::program_status::{Phase, ProgramStatus};

fn new_terminal() -> Terminal {
    let (tx, _rx) = std::sync::mpsc::sync_channel(8);
    Terminal::new(8, 40, tx)
}

fn with_state(state: &[u8]) -> ProgramStatus {
    let mut p = ProgramStatus::default();
    let _ = p.osc(&[b"7501", state]);
    p
}

fn send(t: &mut Terminal, state: &str) {
    t.process(format!("\x1b]7501;state={state}\x07").as_bytes());
}

#[test]
fn empty_id_never_addresses_the_root() {
    let before = with_state(b"state=working");
    let mut p = before;
    p.osc(&[b"7501", b"state=idle:id="]);
    assert_eq!(p, before);
}

#[test]
fn whitespace_does_not_turn_a_child_into_root() {
    let before = with_state(b"state=working");
    let mut p = before;
    p.osc(&[b"7501", b"state=idle: id =unit/part "]);
    assert_eq!(p, before);
}

#[test]
fn malformed_or_over_limit_known_metadata_does_not_apply_a_phase() {
    let cases = [
        ("msg", "AB==".to_owned()),   // nonzero trailing base64 bits
        ("msg", "wA==".to_owned()),   // invalid UTF-8
        ("title", "Cg==".to_owned()), // newline after decoding
        ("msg", "Q".repeat(2733)),
        ("title", "Q".repeat(257)),
        ("app", "a".repeat(33)),
        ("id", "a".repeat(129)),
        ("abcdefghijklmnopq", "a".to_owned()),
    ];
    for (k, v) in cases {
        let before = with_state(b"state=working");
        let mut p = before;
        p.osc(&[b"7501", format!("state=done:{k}={v}").as_bytes()]);
        assert_eq!(p, before, "invalid {k}");
    }
}

#[test]
fn duplicates_and_legal_unknown_fields_are_compatible() {
    let mut p = with_state(b"state=working");
    p.osc(&[b"7501", b" state =idle :state=done:future=7:title=SGVsbG8"]);
    assert_eq!(p.phase, Some(Phase::Done));
    let stable_generation = p.generation;
    p.osc(&[b"7501", b"state=done:title=SGVsbG8="]);
    assert_eq!(p.generation, stable_generation);
}

#[test]
fn hard_reset_drops_terminal_status_but_soft_reset_and_screen_switch_do_not() {
    let mut t = new_terminal();
    send(&mut t, "working");
    t.process(b"\x1b[?1049h\x1b[?1049l\x1b[!p");
    assert_eq!(t.wake_status().0.phase, Some(Phase::Working));
    t.process(b"\x1b");
    t.process(b"c");
    assert_eq!(t.wake_status().0.phase, None);
    assert_eq!(t.wake_status().1, None);
}

#[test]
fn shell_prompt_clears_active_but_retains_final_outcomes() {
    for (state, expected) in [
        ("working", None),
        ("blocked", None),
        ("done", Some(Phase::Done)),
        ("error", Some(Phase::Error)),
    ] {
        let mut t = new_terminal();
        send(&mut t, state);
        t.process(b"\x1b]133;");
        t.process(b"A;aid=1\x07");
        assert_eq!(t.wake_status().0.phase, expected, "{state}");
        assert_eq!(t.wake_status().1, None);
    }
}

#[test]
fn final_checkpoint_drops_active_but_retains_final_outcomes() {
    for (state, expected) in [
        ("working", None),
        ("blocked", None),
        ("done", Some(Phase::Done)),
        ("error", Some(Phase::Error)),
    ] {
        let mut t = new_terminal();
        send(&mut t, state);
        assert_eq!(
            t.checkpoint_info(7, false).program_status.phase,
            with_state(format!("state={state}").as_bytes()).phase
        );
        assert_eq!(
            t.archive(7).unwrap().info.program_status.phase,
            expected,
            "{state}"
        );
    }
}

#[test]
fn only_previously_reported_missing_native_state_blocks_the_legacy_fallback() {
    let unknown = ProgramStatus::default();
    assert!(!unknown.cleared_native_record());
    let mut p = with_state(b"state=blocked");
    p.osc(&[b"133", b"A"]);
    assert!(p.cleared_native_record());
    p.osc(&[b"7501", b"state=idle"]);
    assert!(!p.cleared_native_record());
}

#[test]
fn new_prompt_and_reset_do_not_reuse_a_previous_submission_scope() {
    let mut t = new_terminal();
    send(&mut t, "idle");
    let before = t.wake_scope();
    send(&mut t, "working");
    send(&mut t, "done");
    assert_eq!(t.wake_scope(), before);
    t.process(b"\x1b]133;A\x07");
    assert_ne!(t.wake_scope(), before);
    let prompt = t.wake_scope();
    t.process(b"\x1bc");
    assert_ne!(t.wake_scope(), prompt);
}

#[test]
fn last_valid_state_wins_but_an_explicit_child_never_falls_back_to_root() {
    let mut p = with_state(b"state=idle");
    p.osc(&[b"7501", b"state=done:state=blocked"]);
    assert_eq!(p.phase, Some(Phase::Blocked));
    let stable = p;
    for body in [
        b"state=idle:id=unit: id =".as_slice(),
        b"state=clear:id=unit/../bad:id=",
        b"state=working:id=bad value",
    ] {
        p.osc(&[b"7501", body]);
        assert_eq!(p, stable);
    }
}
