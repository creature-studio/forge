use vt100::{Callbacks, Parser, Screen};

#[derive(Default)]
struct Observations(Vec<String>);
impl Callbacks for Observations {
    fn set_window_title(&mut self, _: &mut Screen, title: &[u8]) {
        self.0.push(String::from_utf8_lossy(title).into_owned());
    }
    fn unhandled_csi(
        &mut self,
        _: &mut Screen,
        i1: Option<u8>,
        i2: Option<u8>,
        p: &[&[u16]],
        c: char,
    ) {
        self.0.push(format!("{i1:?}/{i2:?}/{p:?}/{c}"));
    }
}
fn new() -> Parser<Observations> {
    Parser::new_with_callbacks(
        8.try_into().unwrap(),
        24.try_into().unwrap(),
        80,
        Observations::default(),
    )
}

#[test]
fn exact_checkpoint_at_every_byte_boundary() {
    let mut stream = "initial\r\n".repeat(26).into_bytes();
    stream.extend_from_slice(b"\x1b[2;7r\x1b[?6h\x1b[3;4H\x1b[38;2;12;34;56m\x1b7");
    stream.extend_from_slice("宽字符e\u{301}".as_bytes());
    stream.extend_from_slice(b"\x1b[?1049h\x1b[2J\x1b[H\x1b[?2004h\x1b[?1006h\x1b[?1002h");
    stream.extend_from_slice("备用屏🌍".as_bytes());
    stream.extend_from_slice(b"\x1b]2;agent-title\x1b\\\x1b[6n\x1bP1;2|payload\x1b\\\x1b[?1049l\x1b8\x1b[?6l\x1b[r\x1b[0m\x1b[8;24HXZ");
    let mut whole = new();
    whole.process(&stream);
    let expected = whole.screen().state_formatted();
    let expected_callbacks = whole.callbacks().0.clone();
    for cut in 0..=stream.len() {
        let mut original = new();
        original.process(&stream[..cut]);
        let before = original.callbacks().0.clone();
        let checkpoint = original.export_snapshot().unwrap();
        let mut restored = Parser::import_snapshot(&checkpoint, Observations::default()).unwrap();
        assert!(
            restored.callbacks().0.is_empty(),
            "restore ran callbacks at {cut}"
        );
        restored.process(&stream[cut..]);
        original.process(&stream[cut..]);
        // VTE can retain irrelevant bytes in a scratch UTF-8 buffer depending
        // on chunk boundaries. Compare the same chunking exactly, and visible
        // state against the independent unsplit execution.
        assert!(
            restored.export_snapshot().unwrap() == original.export_snapshot().unwrap(),
            "different internal state at split {cut}"
        );
        assert_eq!(
            restored.screen().state_formatted(),
            expected,
            "different screen at {cut}"
        );
        let mut callbacks = before;
        callbacks.extend(restored.callbacks().0.iter().cloned());
        assert_eq!(
            callbacks, expected_callbacks,
            "different callbacks at split {cut}"
        );
    }
    eprintln!("checked {} byte boundaries", stream.len() + 1);
}

#[test]
fn checkpoint_survives_resize_and_rejects_trailing_bytes() {
    let mut p = new();
    p.process("row\r\n".repeat(50).as_bytes());
    p.process(b"\x1b[?1049h\x1b[3;5H\x1b[38;2;7;8");
    let snapshot = p.export_snapshot().unwrap();
    let mut q = Parser::import_snapshot(&snapshot, Observations::default()).unwrap();
    for parser in [&mut p, &mut q] {
        parser.set_size(12.try_into().unwrap(), 31.try_into().unwrap());
        parser.process(b";9mhello\x1b[?1049l\x1b[Hafter");
    }
    assert_eq!(p.export_snapshot().unwrap(), q.export_snapshot().unwrap());
    let mut bad = snapshot.clone();
    bad.push(0);
    assert!(Parser::import_snapshot(&bad, Observations::default()).is_err());
    assert!(
        Parser::import_snapshot(&snapshot[..snapshot.len() - 1], Observations::default()).is_err()
    );
}

#[test]
fn owned_checkpoint_is_independent_and_wire_compatible() {
    let mut p = new();
    p.process("history\r\n".repeat(50).as_bytes());
    p.process(b"\x1b[?1049h\x1b[38;2;7;8");
    let expected = p.export_snapshot().unwrap();
    let captured = p.capture_snapshot();
    p.process(b";9mchanged");
    assert_eq!(captured.encode().unwrap(), expected);
    let mut restored =
        Parser::import_snapshot(&captured.encode().unwrap(), Observations::default()).unwrap();
    restored.process(b";9mchanged");
    assert_eq!(
        p.export_snapshot().unwrap(),
        restored.export_snapshot().unwrap()
    );
}

#[test]
fn shared_history_snapshot_isolated_from_resize_scroll_and_eviction() {
    let mut p = new();
    p.process("history-宽字符\r\n".repeat(120).as_bytes());
    assert_eq!(p.screen().scrollback_len(), 80);
    let expected = p.export_snapshot().unwrap();
    let frozen = p.capture_snapshot();
    p.set_size(12.try_into().unwrap(), 40.try_into().unwrap());
    p.screen_mut().set_scrollback(40);
    p.screen_mut().set_scrollback(0);
    p.process("different\r\n".repeat(120).as_bytes());
    p.process(b"\x1b[3J");
    assert_eq!(frozen.encode().unwrap(), expected);
    let restored =
        Parser::import_snapshot(&frozen.encode().unwrap(), Observations::default()).unwrap();
    assert_eq!(restored.screen().scrollback_len(), 80);
    assert_eq!(restored.export_snapshot().unwrap(), expected);
}

#[test]
fn ascii_overwrites_both_halves_of_wide_cells_and_repeats() {
    let mut p = Parser::new(4.try_into().unwrap(), 8.try_into().unwrap(), 10);
    p.process("中文".as_bytes());
    assert!(p.screen().cell(0, 0).unwrap().is_wide());
    assert!(p.screen().cell(0, 1).unwrap().is_wide_continuation());
    // Overwrite a leading cell, then a continuation cell.
    p.process(b"\x1b[1;1HA\x1b[1;4HB");
    let screen = p.screen();
    for x in 0..4 {
        let c = screen.cell(0, x).unwrap();
        assert!(!c.is_wide());
        assert!(!c.is_wide_continuation());
    }
    assert_eq!(screen.cell(0, 0).unwrap().contents(), "A");
    assert_eq!(screen.cell(0, 3).unwrap().contents(), "B");
    // Repeat uses last_char, and combining marks must still attach to ASCII.
    p.process("\x1b[2;1H\x1b[31mZ\x1b[2b\u{301}".as_bytes());
    let screen = p.screen();
    assert_eq!(screen.cell(1, 0).unwrap().contents(), "Z");
    assert_eq!(screen.cell(1, 1).unwrap().contents(), "Z");
    assert_eq!(screen.cell(1, 2).unwrap().contents(), "Z\u{301}");
    assert_eq!(screen.cell(1, 2).unwrap().fgcolor(), vt100::Color::Idx(1));
}

#[test]
fn agy_repaint_disables_wrap_and_moves_backward_tab_stops() {
    let mut p = Parser::new(5.try_into().unwrap(), 32.try_into().unwrap(), 0);
    // AGY uses default tab stops to position a hyperlink during repaint.
    p.process(b"\x1b[2;30H\x1b[?7lABCDEFG");
    assert_eq!(p.screen().cell(1, 29).unwrap().contents(), "A");
    assert_eq!(p.screen().cell(1, 31).unwrap().contents(), "G");
    assert_eq!(p.screen().cell(2, 0).unwrap().contents(), "");
    let checkpoint = p.export_snapshot().unwrap();
    let mut restored = Parser::import_snapshot(&checkpoint, ()).unwrap();
    for parser in [&mut p, &mut restored] {
        parser.process(b"H\x1b[3Z\x1b]8;;file:///example\x07link\x1b]8;;\x07");
        assert_eq!(parser.screen().cell(1, 8).unwrap().contents(), "l");
        assert_eq!(parser.screen().cell(1, 31).unwrap().contents(), "H");
        assert_eq!(parser.screen().cell(2, 0).unwrap().contents(), "");
        parser.process(b"\x1b[2;32H\x1b[?7hXY");
        assert_eq!(parser.screen().cell(1, 31).unwrap().contents(), "X");
        assert_eq!(parser.screen().cell(2, 0).unwrap().contents(), "Y");
    }
    assert_eq!(
        p.export_snapshot().unwrap(),
        restored.export_snapshot().unwrap()
    );
}

#[test]
fn forward_backward_default_tab_stops_clamp_at_edges() {
    let mut p = Parser::new(3.try_into().unwrap(), 40.try_into().unwrap(), 0);
    p.process(b"\x1b[1;38H\x1b[3Z");
    assert_eq!(p.screen().cursor_position(), (0, 16));
    p.process(b"\x1b[Z");
    assert_eq!(p.screen().cursor_position(), (0, 8));
    p.process(b"\x1b[999Z");
    assert_eq!(p.screen().cursor_position(), (0, 0));
    p.process(b"\x1b[3I");
    assert_eq!(p.screen().cursor_position(), (0, 24));
    p.process(b"\x1b[999I");
    assert_eq!(p.screen().cursor_position(), (0, 39));
    p.process(b"X\x1b[Z");
    assert_eq!(p.screen().cursor_position(), (0, 32));
}

#[test]
fn no_wrap_preserves_combining_text_and_wide_cells_at_right_margin() {
    let mut p = Parser::new(3.try_into().unwrap(), 4.try_into().unwrap(), 0);
    p.process("\x1b[?7labcZ\u{301}中".as_bytes());
    assert_eq!(p.screen().cell(0, 3).unwrap().contents(), "Z\u{301}");
    assert_eq!(p.screen().cell(1, 0).unwrap().contents(), "");
    p.process("\x1b[1;3H中".as_bytes());
    assert!(p.screen().cell(0, 2).unwrap().is_wide());
    assert!(p.screen().cell(0, 3).unwrap().is_wide_continuation());
    p.process(b"X");
    assert!(!p.screen().cell(0, 2).unwrap().is_wide());
    assert_eq!(p.screen().cell(0, 3).unwrap().contents(), "X");
    assert_eq!(p.screen().cell(1, 0).unwrap().contents(), "");
}

#[test]
fn vertical_cursor_motion_cancels_pending_wrap_after_full_row() {
    for (motion, target) in [(b'A', 0), (b'B', 2)] {
        let mut p = Parser::new(5.try_into().unwrap(), 8.try_into().unwrap(), 0);
        p.process(b"\x1b[?1049h\x1b[2;1Habcdefgh");
        let mut restored = Parser::import_snapshot(&p.export_snapshot().unwrap(), ()).unwrap();
        for parser in [&mut p, &mut restored] {
            parser.process(b"\x1b[1");
            parser.process(&[motion, b'X', b'Y']);
            assert_eq!(parser.screen().cell(target, 7).unwrap().contents(), "X");
            assert_eq!(parser.screen().cell(target + 1, 0).unwrap().contents(), "Y");
        }
    }
}

#[test]
fn ascii_pending_wrap_scroll_and_checkpoint_on_narrow_viewports() {
    for width in [1u16, 2, 8, 24] {
        let mut p = Parser::new(2.try_into().unwrap(), width.try_into().unwrap(), 5);
        let mut q = Parser::new(2.try_into().unwrap(), width.try_into().unwrap(), 5);
        let text = "abcdefghijk\r\n中文xyz\x1b[31mABC\x1b[0m\r\n";
        for _ in 0..20 {
            p.process(text.as_bytes());
            for chunk in text.as_bytes().chunks(1) {
                q.process(chunk);
            }
        }
        assert_eq!(p.screen().state_formatted(), q.screen().state_formatted());
        assert_eq!(p.screen().scrollback_len(), q.screen().scrollback_len());
        assert_eq!(p.screen().scrollback_len(), 5);
        let checkpoint = p.export_snapshot().unwrap();
        let mut restored = Parser::import_snapshot(&checkpoint, ()).unwrap();
        for parser in [&mut p, &mut restored] {
            parser.set_size(3.try_into().unwrap(), 12.try_into().unwrap());
            parser.process(b"\x1b[?1049hABC\x1b[?1049l\x1b[H0123");
        }
        assert_eq!(
            p.export_snapshot().unwrap(),
            restored.export_snapshot().unwrap()
        );
    }
}

#[test]
fn identical_history_rows_share_storage_without_collapsing_logical_rows() {
    let mut p = Parser::new(4.try_into().unwrap(), 8.try_into().unwrap(), 20);
    p.process("same1234\r\n".repeat(32).as_bytes());
    assert_eq!(p.screen().scrollback_len(), 20);
    p.screen_mut().set_scrollback(20);
    let stamps: Vec<_> = p.screen().visible_rows().map(|r| r.stamp()).collect();
    assert_eq!(stamps.len(), 4);
    assert!(stamps.iter().all(|&stamp| stamp == stamps[0]));
    assert_eq!(
        p.screen().contents(),
        "same1234\nsame1234\nsame1234\nsame1234"
    );
    let checkpoint = p.export_snapshot().unwrap();
    let frozen = p.capture_snapshot();
    let mut restored = Parser::import_snapshot(&checkpoint, ()).unwrap();
    for parser in [&mut p, &mut restored] {
        parser.screen_mut().set_scrollback(0);
        parser.process(b"\x1b[31msame1234\x1b[0m\r\n");
        parser.process(b"distinct\r\n");
        parser.set_size(8.try_into().unwrap(), 12.try_into().unwrap());
        parser.screen_mut().set_scrollback(12);
        parser.screen_mut().set_scrollback(0);
        parser.process("new-中文\r\n".repeat(32).as_bytes());
    }
    assert_eq!(
        p.export_snapshot().unwrap(),
        restored.export_snapshot().unwrap()
    );
    assert_eq!(frozen.encode().unwrap(), checkpoint);
}

#[test]
fn history_sharing_requires_identical_style_and_content() {
    let mut p = Parser::new(4.try_into().unwrap(), 8.try_into().unwrap(), 20);
    for _ in 0..16 {
        p.process(b"\x1b[31msame1234\x1b[0m\r\n\x1b[32msame1234\x1b[0m\r\n");
    }
    p.screen_mut().set_scrollback(20);
    let rows: Vec<_> = p.screen().visible_rows().collect();
    assert_ne!(rows[0].stamp(), rows[1].stamp());
    assert_ne!(
        rows[0].cell(0).unwrap().fgcolor(),
        rows[1].cell(0).unwrap().fgcolor()
    );
    assert_eq!(p.screen().scrollback_len(), 20);
}
