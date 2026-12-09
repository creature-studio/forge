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
