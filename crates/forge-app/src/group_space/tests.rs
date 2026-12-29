use super::*;

#[test]
fn broadcast_projection_is_ordered_scoped_and_conservative() {
    use coordination::{Phase, Round};
    let (_dir, log) = space();
    let post = log
        .append_user_message(
            "@all @b please review".into(),
            vec![who("a"), who("b")],
            false,
            None,
        )
        .unwrap()
        .entry;
    assert!(post.is_broadcast());
    assert!(log.wake_pending("a", 0).unwrap().is_empty());
    let intent = |from: &str, mode: &str| {
        let mut d = draft(from, Kind::Post, "scope");
        d.tag = Some("intent".into());
        d.refs = vec![format!("#{}", post.seq), format!("plan:{mode}")];
        log.append(d).unwrap().entry
    };
    let mut round = None;
    Round::observe(&mut round, &post);
    let mut early = intent("b", "work");
    assert!(!Round::observe(&mut round, &early));
    assert!(!Round::observe(&mut round, &intent("other", "work")));
    assert!(!Round::observe(&mut round, &intent("a", "unknown")));
    let a = intent("a", "review");
    assert!(Round::observe(&mut round, &a));
    assert!(!Round::observe(&mut round, &a));
    assert!(round.as_ref().unwrap().phase("a", a.at).is_none());
    let b = intent("b", "review");
    assert!(Round::observe(&mut round, &b));
    let replay = round.as_ref().unwrap();
    assert_eq!(replay.phase("a", b.at).unwrap().phase, Phase::Review);
    assert!(replay.phase("a", b.at + 120_000).is_none());

    Round::observe(&mut round, &post);
    Round::observe(&mut round, &a);
    Round::observe(&mut round, &early);
    assert!(round.as_ref().unwrap().phase("b", b.at).is_none());
    Round::observe(&mut round, &post);
    early.at = post.at + 120_001;
    assert!(Round::observe(&mut round, &early));
    assert!(round.as_ref().unwrap().phase("b", early.at).is_none());
    let followup = log
        .append_user_message("stop".into(), vec![], false, None)
        .unwrap()
        .entry;
    Round::observe(&mut round, &followup);
    assert!(round.is_none());
}

fn space() -> (tempfile::TempDir, Space) {
    let dir = tempfile::tempdir().unwrap();
    let space = Space::in_directory(dir.path().to_path_buf());
    (dir, space)
}

fn who(id: &str) -> Target {
    Target {
        id: id.into(),
        name: id.into(),
    }
}

fn draft(from: &str, kind: Kind, text: &str) -> Draft {
    Draft {
        from: from.into(),
        name: from.into(),
        kind,
        to: vec![],
        re: None,
        tag: None,
        refs: vec![],
        key: None,
        text: text.into(),
    }
}

fn ask(from: &str, to: &str, text: &str) -> Draft {
    Draft {
        to: vec![who(to)],
        ..draft(from, Kind::Ask, text)
    }
}

fn reply(from: &str, re: u64, text: &str) -> Draft {
    Draft {
        re: Some(re),
        ..draft(from, Kind::Reply, text)
    }
}

#[test]
fn entries_get_dense_ordered_numbers_and_survive_reopen() {
    let (dir, s) = space();
    for i in 1..=3u64 {
        let a = s
            .append(draft("a", Kind::Post, &format!("note {i}")))
            .unwrap();
        assert_eq!(a.entry.seq, i);
        assert!(!a.entry.wake);
    }
    let again = Space::in_directory(dir.path().to_path_buf());
    assert_eq!(
        again
            .tail(2)
            .unwrap()
            .iter()
            .map(|e| e.seq)
            .collect::<Vec<_>>(),
        [2, 3]
    );
    assert_eq!(
        again
            .append(draft("b", Kind::Post, "next"))
            .unwrap()
            .entry
            .seq,
        4
    );
}

#[test]
fn concurrent_writers_never_lose_or_duplicate_a_number() {
    let (dir, _) = space();
    let path = dir.path().to_path_buf();
    std::thread::scope(|scope| {
        for w in 0..8 {
            let path = path.clone();
            scope.spawn(move || {
                let s = Space::in_directory(path);
                for i in 0..25 {
                    s.append(draft(&format!("w{w}"), Kind::Post, &format!("{w}-{i}")))
                        .unwrap();
                }
            });
        }
    });
    let all = Space::in_directory(path).all().unwrap();
    assert_eq!(all.len(), 200);
    assert!(all.iter().enumerate().all(|(i, e)| e.seq == i as u64 + 1));
}

#[test]
fn identical_retry_is_one_message_and_a_reused_key_must_match() {
    let (_d, s) = space();
    let first = s.append(draft("a", Kind::Post, "found a race")).unwrap();
    let retry = s.append(draft("a", Kind::Post, "found a race")).unwrap();
    assert!(retry.duplicate);
    assert_eq!(retry.entry.seq, first.entry.seq);
    // A different author may legitimately say the same thing.
    assert!(
        !s.append(draft("b", Kind::Post, "found a race"))
            .unwrap()
            .duplicate
    );
    let keyed = Draft {
        key: Some("k1".into()),
        ..draft("a", Kind::Post, "one")
    };
    let one = s.append(keyed.clone()).unwrap();
    assert!(s.append(keyed.clone()).unwrap().duplicate);
    let conflict = Draft {
        text: "two".into(),
        ..keyed
    };
    let err = s.append(conflict).unwrap_err().to_string();
    assert!(
        err.contains("already used") && err.contains(&format!("#{}", one.entry.seq)),
        "{err}"
    );
    assert_eq!(s.all().unwrap().len(), 3);
}

#[test]
fn torn_tail_is_repaired_without_hiding_later_entries() {
    let (_d, s) = space();
    s.append(draft("a", Kind::Post, "complete")).unwrap();
    let complete_bytes = fs::read(s.log()).unwrap();
    let mut f = OpenOptions::new().append(true).open(s.log()).unwrap();
    f.write_all(br#"{"seq":2,"at":1,"from":"a","name":"a","kind":"po"#)
        .unwrap();
    assert_eq!(s.all().unwrap().len(), 1, "torn line is ignored");
    let next = s.append(draft("b", Kind::Post, "after crash")).unwrap();
    assert_eq!(next.entry.seq, 2);
    assert!(fs::read(s.log()).unwrap().starts_with(&complete_bytes));
    assert_eq!(
        fs::read_to_string(s.log()).unwrap().lines().count(),
        2,
        "only the malformed trailing fragment was discarded"
    );
    assert_eq!(
        s.all()
            .unwrap()
            .iter()
            .map(|e| e.text.as_str())
            .collect::<Vec<_>>(),
        ["complete", "after crash"]
    );
}

#[test]
fn request_and_up_to_two_addressed_replies_wake_without_loops() {
    let (_d, s) = space();
    let post = s.append(draft("a", Kind::Post, "fyi")).unwrap();
    assert!(!post.entry.wake);
    let q = s
        .append(Draft {
            to: vec![who("b"), who("d")],
            ..draft("a", Kind::Ask, "check merge logic")
        })
        .unwrap()
        .entry;
    assert!(q.wake && q.to[0].id == "b");
    let ack = s
        .append(Draft {
            key: Some("ack-1".into()),
            ..reply("b", q.seq, "acknowledged, starting")
        })
        .unwrap()
        .entry;
    assert!(ack.wake, "the asker is woken on first reply");
    assert_eq!(ack.to[0].id, "a");
    // Retrying the same ack is deduplicated and does not consume the completion wake.
    let ack_retry = s
        .append(Draft {
            key: Some("ack-1".into()),
            ..reply("b", q.seq, "acknowledged, starting")
        })
        .unwrap();
    assert!(ack_retry.duplicate);
    assert_eq!(ack_retry.entry.seq, ack.seq);
    let done = s
        .append(reply("b", q.seq, "completed findings"))
        .unwrap()
        .entry;
    assert!(
        done.wake,
        "the asker is woken on completion reply after ack"
    );
    assert_eq!(done.to[0].id, "a");
    // Further replies from the same addressee, thanks, self-replies, unaddressed
    // replies and replies to posts stay quiet: no ping-pong or unbounded spam.
    assert!(
        !s.append(reply("b", q.seq, "one more detail"))
            .unwrap()
            .entry
            .wake,
        "third reply to the same ask stays quiet"
    );
    assert!(
        !s.append(reply("a", done.seq, "thanks")).unwrap().entry.wake,
        "reply to reply never wakes"
    );
    assert!(
        !s.append(reply("a", q.seq, "self follow-up"))
            .unwrap()
            .entry
            .wake,
        "asker replying to own ask never wakes"
    );
    assert!(
        !s.append(reply("c", q.seq, "me too")).unwrap().entry.wake,
        "unaddressed member"
    );
    assert!(
        !s.append(reply("a", post.entry.seq, "ok"))
            .unwrap()
            .entry
            .wake,
        "reply to post never wakes"
    );
    // Another addressee on the same Ask has its own independent reply-wake budget.
    assert!(s.append(reply("d", q.seq, "d ack")).unwrap().entry.wake);
    assert!(s.append(reply("d", q.seq, "d done")).unwrap().entry.wake);
    assert!(!s.append(reply("d", q.seq, "d extra")).unwrap().entry.wake);
}

#[test]
fn unanswered_directed_messages_never_block_further_sends() {
    let (_d, s) = space();
    let q = s.append(ask("a", "b", "q0")).unwrap().entry;
    let open = s.all().unwrap();
    let pending = open_asks(&open);
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].waiting[0].id, "b");
    s.append(reply("b", q.seq, "done")).unwrap();
    assert!(open_asks(&s.all().unwrap()).is_empty());
    for i in 0..10 {
        let target = if i < 5 { "b" } else { "c" };
        assert!(
            s.append(ask("a", target, &format!("directed {i}")))
                .unwrap()
                .entry
                .wake
        );
    }
    assert_eq!(open_asks(&s.all().unwrap()).len(), 10);
    assert_eq!(s.wake_pending("b", 0).unwrap().len(), 6);
    assert_eq!(s.wake_pending("c", 0).unwrap().len(), 5);
    assert!(s.append(ask("a", "b", "still send")).unwrap().entry.wake);
    assert_eq!(open_asks(&s.all().unwrap()).len(), 11);
    assert!(s.append(ask("a", "a", "self")).is_err());
}

#[test]
fn reply_to_unknown_entry_names_the_recovery() {
    let (_d, s) = space();
    let err = s.append(reply("a", 9, "x")).unwrap_err().to_string();
    assert!(err.contains("forge group log"), "{err}");
}

#[test]
fn stable_catchup_does_not_let_a_slow_reader_rewind_another() {
    let (_dir, s) = space();
    s.append(draft("a", Kind::Post, "one")).unwrap();
    let slow = s.end().unwrap();
    s.append(draft("a", Kind::Post, "two")).unwrap();
    let fast = s.end().unwrap();
    // Deterministic schedule: the reader which saw an older snapshot is the last to persist.
    s.store_cursor("reader", fast).unwrap();
    s.store_cursor("reader", slow).unwrap();
    assert_eq!(
        s.load_cursor("reader").unwrap(),
        Some(fast),
        "a stale consumer rewound the cursor"
    );
    assert!(s
        .since_cursor(s.load_cursor("reader").unwrap().unwrap())
        .unwrap()
        .0
        .is_empty());
    assert_eq!(s.load_cursor("other").unwrap(), None);
    // Overlap two real file writers as well as the fixed ordering above.
    let barrier = std::sync::Barrier::new(3);
    std::thread::scope(|scope| {
        for c in [slow, fast] {
            let (s, barrier) = (&s, &barrier);
            scope.spawn(move || {
                barrier.wait();
                s.store_cursor("overlap", c).unwrap();
            });
        }
        barrier.wait();
    });
    assert_eq!(s.load_cursor("overlap").unwrap(), Some(fast));
}

#[test]
fn stable_append_recovers_complete_json_whose_newline_was_lost() {
    let (_dir, s) = space();
    s.append(draft("a", Kind::Post, "one")).unwrap();
    let two = s.append(draft("a", Kind::Post, "two")).unwrap().entry;
    let f = std::fs::OpenOptions::new()
        .write(true)
        .open(s.log())
        .unwrap();
    f.set_len(f.metadata().unwrap().len() - 1).unwrap();
    // A line is invisible until recovered by the next writer.
    assert_eq!(s.all().unwrap().len(), 1);
    // Idempotency must also see the recovered entry, not append it again.
    let retry = s.append(draft("a", Kind::Post, "two")).unwrap();
    assert!(
        retry.duplicate,
        "missing newline caused a second copy of a valid entry"
    );
    assert_eq!(retry.entry.seq, two.seq);
    let three = s.append(draft("a", Kind::Post, "three")).unwrap();
    assert_eq!(three.entry.seq, 3);
    assert_eq!(
        s.all()
            .unwrap()
            .iter()
            .map(|e| (e.seq, e.text.as_str()))
            .collect::<Vec<_>>(),
        [(1, "one"), (2, "two"), (3, "three")]
    );
}

#[test]
fn stable_cursor_refuses_invalid_checkpoint_after_archive() {
    let (_dir, s) = space();
    s.append(draft("a", Kind::Post, "one")).unwrap();
    s.append(draft("a", Kind::Post, "two")).unwrap();
    let obsolete = s.end().unwrap();
    s.store_cursor("reader", obsolete).unwrap();
    std::fs::rename(s.log(), s.directory().join("archive.jsonl")).unwrap();
    s.append(draft("b", Kind::Post, "different new file"))
        .unwrap();
    // Never synthesise (new file length, old sequence) or move another member to it.
    assert!(s.since_cursor(obsolete).is_err());
    assert!(s.store_cursor("other", obsolete).is_err());
    assert_eq!(s.load_cursor("other").unwrap(), None);
    let end = s.end().unwrap();
    assert!(s
        .store_cursor(
            "other",
            Cursor {
                seq: 99,
                offset: end.offset
            }
        )
        .is_err());
    let (v, c) = s.since_cursor(Cursor::default()).unwrap();
    assert_eq!((v.len(), c.seq), (1, 1));
}

#[test]
fn cursor_reads_only_the_unseen_delta_and_survives_damage() {
    let (_d, s) = space();
    for i in 0..5 {
        s.append(draft("a", Kind::Post, &format!("n{i}"))).unwrap();
    }
    let (got, cur) = s.since_cursor(Cursor::default()).unwrap();
    assert_eq!(got.len(), 5);
    s.store_cursor("sess-1", cur).unwrap();
    assert!(s.since_cursor(cur).unwrap().0.is_empty());
    s.append(draft("b", Kind::Post, "n5")).unwrap();
    let saved = s.load_cursor("sess-1").unwrap().unwrap();
    let (got, next) = s.since_cursor(saved).unwrap();
    assert_eq!(got.iter().map(|e| e.seq).collect::<Vec<_>>(), [6]);
    // A cursor whose offset no longer lands on a line start falls back to seq.
    let bad = Cursor {
        offset: next.offset - 3,
        seq: 5,
    };
    assert_eq!(
        s.since_cursor(bad)
            .unwrap()
            .0
            .iter()
            .map(|e| e.seq)
            .collect::<Vec<_>>(),
        [6]
    );
    assert!(s.store_cursor("../x", cur).is_err());
}

#[test]
fn search_uses_terms_author_tag_and_file_references() {
    let (_d, s) = space();
    s.append(Draft {
        refs: vec!["src/state.rs".into(), "commit:abc1234".into()],
        tag: Some("decision".into()),
        ..draft("codex", Kind::Post, "Merge order fixed in async refresh")
    })
    .unwrap();
    s.append(draft("claude", Kind::Post, "unrelated")).unwrap();
    let q = |f: fn(&mut Query)| {
        let mut q = Query::default();
        f(&mut q);
        search(&s, &q, 10).unwrap().len()
    };
    assert_eq!(q(|q| q.terms = vec!["ASYNC".into(), "merge".into()]), 1);
    assert_eq!(q(|q| q.reference = Some("src".into())), 1);
    assert_eq!(q(|q| q.reference = Some("commit:abc1234".into())), 1);
    assert_eq!(q(|q| q.reference = Some("src/other.rs".into())), 0);
    assert_eq!(q(|q| q.from = Some("cla".into())), 1);
    assert_eq!(q(|q| q.tag = Some("decision".into())), 1);
    assert_eq!(q(|q| q.since_seq = 1), 1);
}

#[test]
fn limits_and_wake_state() {
    let (_d, s) = space();
    assert!(s
        .append(draft("a", Kind::Post, &"x".repeat(MAX_TEXT + 1)))
        .unwrap_err()
        .to_string()
        .contains("--ref"));
    assert!(s.append(draft("a", Kind::Post, "  ")).is_err());
    let q = s.append(ask("a", "b", "help")).unwrap().entry;
    assert_eq!(s.wake_pending("b", 0).unwrap().len(), 1);
    assert!(s.wake_pending("a", 0).unwrap().is_empty());
    assert!(s.wake_pending("b", q.seq).unwrap().is_empty());
    s.store_wake(
        "b",
        &WakeState {
            claimed: q.seq,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(s.load_wake("b").unwrap().claimed, q.seq);
    assert_eq!(parse_seq("#12").unwrap(), 12);
    assert_eq!(parse_seq("m7").unwrap(), 7);
    assert!(parse_seq("zero").is_err());
}

#[test]
fn human_quote_validates_parent_without_copying_text_or_adding_targets() {
    let (_dir, s) = space();
    let source = s
        .append(draft("a", Kind::Post, "@b original"))
        .unwrap()
        .entry;
    let send = |id| {
        s.append_user_post(
            "my response".into(),
            vec![],
            false,
            Some("quote-test".into()),
            Some(id),
        )
    };
    assert!(send(source.seq + 1).is_err());
    let sent = send(source.seq).unwrap().entry;
    assert_eq!(sent.re, Some(source.seq));
    assert_eq!(sent.text, "my response");
    assert!(sent.to.is_empty() && !sent.wake);
    assert!(send(source.seq).unwrap().duplicate);
    assert!(send(sent.seq).is_err());
    assert_eq!(s.all().unwrap().len(), 2);
}

#[test]
fn explicit_user_messages_share_log_without_impersonating_agents() {
    let (_dir, s) = space();
    assert!(!valid_session(USER_AUTHOR));
    assert!(s.append(draft(USER_AUTHOR, Kind::Post, "spoof")).is_err());
    let mut renamed = draft("a", Kind::Post, "looks like user");
    renamed.name = "User".into();
    assert!(!s.append(renamed).unwrap().entry.is_user_message());
    let ordinary = s
        .append_user_message("hello".into(), vec![], false, None)
        .unwrap()
        .entry;
    assert!(ordinary.is_user_message());
    assert!(!ordinary.wake);
    assert!(
        !s.append_user_message("hello".into(), vec![], false, None)
            .unwrap()
            .duplicate
    );
    let goal = s
        .append_user_message(
            "fix startup".into(),
            vec![who("b"), who("c")],
            true,
            Some("goal-1".into()),
        )
        .unwrap()
        .entry;
    assert!(goal.is_user_goal());
    assert!(goal.wake);
    assert_eq!(s.wake_pending("b", 0).unwrap(), vec![goal.clone()]);
    assert_eq!(s.wake_pending("c", 0).unwrap(), vec![goal.clone()]);
    assert!(s.wake_pending("a", 0).unwrap().is_empty());
    assert!(
        s.append_user_message(
            "fix startup".into(),
            vec![who("c"), who("b")],
            true,
            Some("goal-1".into())
        )
        .unwrap()
        .duplicate
    );
    assert!(s
        .append_user_message(
            "fix startup".into(),
            vec![who("b"), who("c")],
            false,
            Some("goal-1".into())
        )
        .is_err());
    let reply = s
        .append(reply("b", goal.seq, "findings ready"))
        .unwrap()
        .entry;
    assert!(!reply.wake);
    assert_eq!(reply.to[0].id, USER_AUTHOR);
    assert!(!reply.is_user_message());
    assert_eq!(s.all().unwrap().len(), 5);
}

#[test]
fn user_targets_are_explicit_valid_and_unique() {
    let (_dir, s) = space();
    for targets in [
        vec![who("../evil")],
        vec![who(USER_AUTHOR)],
        vec![who("one"), who("one")],
        vec![Target {
            id: "one".into(),
            name: "\x1b[31m".into(),
        }],
    ] {
        assert!(s
            .append_user_message("invalid".into(), targets, true, None)
            .is_err());
    }
    assert!(s
        .append_user_message("  ".into(), vec![], false, None)
        .is_err());
    assert!(s.is_empty());
    let goal = s
        .append_user_message("goal without a recipient".into(), vec![], true, None)
        .unwrap()
        .entry;
    assert!(goal.is_user_goal());
    assert!(!goal.wake);
    assert!(s.wake_pending("one", 0).unwrap().is_empty());
    assert!(s
        .append(Draft {
            to: vec![who("one")],
            ..draft("a", Kind::Post, "agent post")
        })
        .is_err());
}

#[test]
fn linked_directed_message_neither_answers_nor_wakes_parent_author() {
    let (_d, s) = space();
    let original = s.append(ask("a", "b", "first")).unwrap().entry;
    let delegated = s
        .append(Draft {
            re: Some(original.seq),
            ..ask("b", "c", "forward this")
        })
        .unwrap()
        .entry;
    assert_eq!(delegated.re, Some(original.seq));
    assert!(delegated.wake);
    assert_eq!(delegated.to, vec![who("c")]);
    assert!(s.wake_pending("a", 0).unwrap().is_empty());
    let entries = s.all().unwrap();
    let open = open_asks(&entries);
    assert_eq!(open.len(), 2);
    assert_eq!(open[0].ask.seq, original.seq);
    assert_eq!(open[0].waiting[0].id, "b");
    let answer = s.append(reply("c", delegated.seq, "answer")).unwrap().entry;
    assert_eq!(answer.to, vec![who("b")]);
    assert!(answer.wake);
    let entries = s.all().unwrap();
    let pending = open_asks(&entries);
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].ask.seq, original.seq);
    let done = s.append(reply("b", original.seq, "result")).unwrap().entry;
    assert_eq!(done.to, vec![who("a")]);
    assert!(done.wake);
    assert!(
        s.append(reply("b", original.seq, "updated result"))
            .unwrap()
            .entry
            .wake
    );
    assert!(
        !s.append(reply("b", original.seq, "extra detail"))
            .unwrap()
            .entry
            .wake
    );
    assert!(!s.append(reply("a", done.seq, "thanks")).unwrap().entry.wake);
    assert!(open_asks(&s.all().unwrap()).is_empty());
    assert!(s
        .append(Draft {
            re: Some(999),
            ..ask("b", "c", "no such parent")
        })
        .is_err());
}

#[test]
fn text_mentions_are_not_addresses_and_metadata_remains_distinct() {
    let (_d, s) = space();
    let note = s
        .append(draft("a", Kind::Post, "@b quoted @c a@b.example"))
        .unwrap()
        .entry;
    assert!(!note.wake && note.to.is_empty());
    let one = s
        .append(Draft {
            tag: Some("intent".into()),
            ..draft("a", Kind::Post, "same")
        })
        .unwrap();
    let two = s
        .append(Draft {
            tag: Some("decision".into()),
            ..draft("a", Kind::Post, "same")
        })
        .unwrap();
    assert!(!two.duplicate && two.entry.seq == one.entry.seq + 1);
    let three = s
        .append(Draft {
            tag: Some("decision".into()),
            refs: vec!["different.md".into()],
            ..draft("a", Kind::Post, "same")
        })
        .unwrap();
    assert!(!three.duplicate && three.entry.seq == two.entry.seq + 1);
}

#[test]
fn explicit_key_for_plain_send_survives_tail_churn() {
    let (_d, s) = space();
    let keyed = || Draft {
        key: Some("stable-retry".into()),
        ..draft("a", Kind::Post, "first message")
    };
    let first = s.append(keyed()).unwrap().entry;
    for i in 0..70 {
        let body = format!("churn {i} {}", "x".repeat(4000));
        s.append(draft("b", Kind::Post, &body)).unwrap();
    }
    assert!(s.len() > TAIL_WINDOW);
    let retry = s.append(keyed()).unwrap();
    assert!(retry.duplicate);
    assert_eq!(retry.entry.seq, first.seq);
    assert_eq!(s.all().unwrap().len(), 71);
    let conflicting = Draft {
        text: "not the same message".into(),
        ..keyed()
    };
    assert!(s.append(conflicting).is_err());
}

#[test]
fn repeated_original_address_normalizes_before_dedup_and_return_budget() {
    let (_d, s) = space();
    let original = s.append(ask("a", "b", "request")).unwrap().entry;
    let ack = s
        .append(Draft {
            re: Some(original.seq),
            key: Some("ack".into()),
            ..ask("b", "a", "ack")
        })
        .unwrap()
        .entry;
    assert_eq!(ack.kind, Kind::Reply);
    assert_eq!(ack.to, vec![who("a")]);
    assert!(ack.wake);
    let retry = s
        .append(Draft {
            key: Some("ack".into()),
            ..reply("b", original.seq, "ack")
        })
        .unwrap();
    assert!(retry.duplicate);
    assert_eq!(retry.entry.seq, ack.seq);
    assert!(open_asks(&s.all().unwrap()).is_empty());

    let done = s.append(reply("b", original.seq, "result")).unwrap().entry;
    assert!(done.wake);
    let same_result = s
        .append(Draft {
            re: Some(original.seq),
            ..ask("b", "a", "result")
        })
        .unwrap();
    assert!(same_result.duplicate);
    assert_eq!(same_result.entry.seq, done.seq);
    let quiet = s
        .append(Draft {
            re: Some(original.seq),
            ..ask("b", "a", "extra")
        })
        .unwrap()
        .entry;
    assert_eq!(quiet.kind, Kind::Reply);
    assert!(!quiet.wake);
    assert!(!s.append(reply("a", done.seq, "thanks")).unwrap().entry.wake);
    assert!(open_asks(&s.all().unwrap()).is_empty());

    // Explicit other/multiple audiences are new directed messages; neither
    // an unaddressed participant nor a multi-recipient send answers the parent.
    let another = s.append(ask("a", "b", "another request")).unwrap().entry;
    let outsider = s
        .append(Draft {
            re: Some(another.seq),
            ..ask("c", "a", "outsider notice")
        })
        .unwrap()
        .entry;
    assert_eq!(outsider.kind, Kind::Ask);
    assert!(outsider.wake);
    let multi = s
        .append(Draft {
            re: Some(another.seq),
            to: vec![who("a"), who("c")],
            ..draft("b", Kind::Ask, "new multi")
        })
        .unwrap()
        .entry;
    assert_eq!(multi.kind, Kind::Ask);
    assert_eq!(multi.to, vec![who("a"), who("c")]);
    assert!(multi.wake);
    let entries = s.all().unwrap();
    let pending = open_asks(&entries);
    assert!(pending
        .iter()
        .any(|o| o.ask.seq == another.seq && o.waiting.iter().any(|t| t.id == "b")));
    assert!(pending.iter().any(|o| o.ask.seq == outsider.seq));
    assert!(pending.iter().any(|o| o.ask.seq == multi.seq));
}

#[test]
fn goal_receipt_identity_survives_same_offset_archive_and_is_bounded() {
    let (_dir, s) = space();
    let target = Target {
        id: "original".into(),
        name: "Atlas".into(),
    };
    let goal = s
        .append_user_message(
            "objective".into(),
            vec![target],
            true,
            Some("goal-test".into()),
        )
        .unwrap()
        .entry;
    let identity = GoalIdentity {
        seq: goal.seq,
        at: goal.at,
    };
    let cursor = s.end().unwrap();
    s.store_cursor("original", cursor).unwrap();
    assert!(
        !s.goal_fetched("original", identity).unwrap(),
        "bare cursor is not exact receipt"
    );
    s.store_cursor_with_goal("original", cursor, Some(identity))
        .unwrap();
    assert!(s.goal_fetched("original", identity).unwrap());
    assert!(!s.goal_fetched("same-name-new-runtime", identity).unwrap());
    let observe = |id: &str, status| {
        s.observe_goal_wake(
            id,
            GoalWakeObservation {
                seq: identity.seq,
                at: identity.at,
                status,
            },
        )
        .unwrap()
    };
    observe("original", GoalWakeStatus::CursorHidden);
    let unchanged = std::fs::read(s.goal_wake_path()).unwrap();
    observe("original", GoalWakeStatus::CursorHidden);
    assert_eq!(std::fs::read(s.goal_wake_path()).unwrap(), unchanged);
    observe("original", GoalWakeStatus::Queued);
    assert_eq!(
        s.goal_wake_observation("original").unwrap().unwrap().status,
        GoalWakeStatus::Queued
    );
    for id in 0..70 {
        observe(&format!("other-{id}"), GoalWakeStatus::Settling);
    }
    let map = read_json::<GoalWakeMap>(&s.goal_wake_path())
        .unwrap()
        .unwrap();
    assert_eq!(map.members.len(), 64);
    // Deliberately reproduce a manual archival collision: identical byte
    // length and seq, but a different Goal timestamp.
    let mut new_goal = goal.clone();
    new_goal.at += 1;
    let mut bytes = serde_json::to_vec(&new_goal).unwrap();
    bytes.push(b'\n');
    assert_eq!(bytes.len() as u64, cursor.offset);
    std::fs::rename(s.log(), s.directory().join("archive.jsonl")).unwrap();
    std::fs::write(s.log(), bytes).unwrap();
    assert!(s.checkpoint_matches(cursor).unwrap());
    let new_identity = GoalIdentity {
        seq: new_goal.seq,
        at: new_goal.at,
    };
    assert!(
        !s.goal_fetched("original", new_identity).unwrap(),
        "old cursor can't prove new goal"
    );
    s.observe_goal_wake(
        "original",
        GoalWakeObservation {
            seq: new_identity.seq,
            at: new_identity.at,
            status: GoalWakeStatus::Settling,
        },
    )
    .unwrap();
    assert_eq!(
        s.goal_wake_observation("original").unwrap().unwrap().at,
        new_identity.at
    );
    assert!(
        s.goal_wake_observation("other-0").unwrap().is_none(),
        "old map reclaimed"
    );
}
