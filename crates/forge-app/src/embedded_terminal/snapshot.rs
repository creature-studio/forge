//! Row-granular render snapshot of a terminal screen.
//!
//! The parser owns screen state. This module owns only the committed copy the
//! renderer reads after the parser lock is released. vt100 stamps every row
//! with a content identity that changes on any mutation and survives
//! scrolling, so a refresh compares one integer per row instead of cloning
//! and comparing every cell. Rows whose stamp is unchanged keep their cells;
//! rows that merely moved (scroll, IL/DL, scrollback viewing) are moved, not
//! copied; only genuinely new content is cloned out of the parser.
use super::inline_images::VisibleInlineImage;
use vt100::{Cell, Screen, VisibleRow};

#[derive(Default)]
pub(super) struct SnapshotRow {
    /// vt100 row stamp. 0 means unknown, which is never reused.
    stamp: u64,
    cells: Vec<Option<Cell>>,
}

/// How the last refresh obtained each row.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Refresh {
    /// Unchanged at the same position: no cell was touched.
    pub reused: usize,
    /// Same content at a new position: the row buffer was moved.
    pub moved: usize,
    /// New content cloned from the screen.
    pub rebuilt: usize,
}

pub(super) struct RenderSnapshot {
    pub(super) revision: u64,
    pub(super) parser_revision: u64,
    pub(super) size: (u16, u16),
    rows: Vec<SnapshotRow>,
    pub(super) cursor: (u16, u16),
    pub(super) hide_cursor: bool,
    pub(super) scrolled_back: bool,
    pub(super) first_row: i64,
    #[cfg(all(test, unix))]
    pub(super) refresh: Refresh,
    pub(super) colors: forge_runtime::terminal_colors::TerminalColors,
    pub(super) inline_images: Vec<VisibleInlineImage>,
}

impl RenderSnapshot {
    /// Cells of one viewport row; always exactly `size.0` long.
    pub(super) fn row(&self, y: usize) -> &[Option<Cell>] {
        self.rows.get(y).map_or(&[], |row| row.cells.as_slice())
    }

    pub(super) fn into_rows(self) -> Vec<SnapshotRow> {
        self.rows
    }

    pub(super) fn from_rows(
        rows: (Vec<SnapshotRow>, Refresh),
        size: (u16, u16),
        meta: Meta,
    ) -> Self {
        Self {
            revision: meta.revision,
            parser_revision: meta.parser_revision,
            size,
            rows: rows.0,
            cursor: meta.cursor,
            hide_cursor: meta.hide_cursor,
            scrolled_back: meta.scrolled_back,
            first_row: meta.first_row,
            #[cfg(all(test, unix))]
            refresh: rows.1,
            colors: meta.colors,
            inline_images: meta.inline_images,
        }
    }

    /// Placeholder shown while a synchronized update hides the parser screen:
    /// the previous committed frame padded or cropped to `size`. Its rows are
    /// unstamped, so the next real refresh rebuilds them.
    pub(super) fn resized_hold(previous: Option<&Self>, size: (u16, u16)) -> Self {
        let (width, height) = (usize::from(size.0), usize::from(size.1));
        let rows = (0..height)
            .map(|y| {
                let mut cells = vec![None; width];
                if let Some(old) = previous {
                    for (slot, cell) in cells.iter_mut().zip(old.row(y)) {
                        slot.clone_from(cell);
                    }
                }
                SnapshotRow { stamp: 0, cells }
            })
            .collect();
        Self {
            revision: previous.map_or(0, |s| s.revision),
            parser_revision: u64::MAX,
            size,
            rows,
            cursor: (0, 0),
            hide_cursor: true,
            scrolled_back: false,
            first_row: previous.map_or(0, |s| s.first_row),
            #[cfg(all(test, unix))]
            refresh: Refresh::default(),
            colors: previous.map(|s| s.colors.clone()).unwrap_or_default(),
            inline_images: Vec::new(),
        }
    }
}

/// Scalar screen state captured together with the rows under one lock.
pub(super) struct Meta {
    pub revision: u64,
    pub parser_revision: u64,
    pub cursor: (u16, u16),
    pub hide_cursor: bool,
    pub scrolled_back: bool,
    pub first_row: i64,
    pub colors: forge_runtime::terminal_colors::TerminalColors,
    pub inline_images: Vec<VisibleInlineImage>,
}

fn fill(row: &mut SnapshotRow, view: Option<VisibleRow<'_>>, width: u16) {
    row.stamp = view.map_or(0, |v| v.stamp());
    row.cells.clear();
    row.cells
        .extend((0..width).map(|x| view.and_then(|v| v.cell(x)).cloned()));
}

/// Produce rows equal to `screen.cell(y, x).cloned()` for the viewport,
/// reusing `previous` wherever vt100's row stamps prove the content is
/// unchanged. `previous` may come from any screen or size: a row is reused
/// only on an exact stamp and width match.
pub(super) fn capture(
    screen: &Screen,
    (width, height): (u16, u16),
    mut previous: Vec<SnapshotRow>,
) -> (Vec<SnapshotRow>, Refresh) {
    let w = usize::from(width);
    previous.resize_with(usize::from(height), SnapshotRow::default);
    let mut refresh = Refresh::default();
    let mut pending: Vec<(usize, Option<VisibleRow<'_>>)> = Vec::new();
    let mut views = screen.visible_rows();
    for (y, row) in previous.iter_mut().enumerate() {
        let view = views.next();
        let stamp = view.map_or(0, |v| v.stamp());
        if stamp != 0 && row.stamp == stamp && row.cells.len() == w {
            refresh.reused += 1;
        } else {
            pending.push((y, view));
        }
    }
    match pending.as_slice() {
        [] => {}
        // A displaced row can only be reused at another index, so a lone
        // changed row has no donor.
        &[(y, view)] => {
            fill(&mut previous[y], view, width);
            refresh.rebuilt = 1;
        }
        _ => {
            // Old buffers of every non-matching position are donors for rows
            // that moved there, and spare allocations for rows that changed.
            let mut old: Vec<Option<SnapshotRow>> = pending
                .iter()
                .map(|&(y, _)| Some(std::mem::take(&mut previous[y])))
                .collect();
            let mut index: Vec<(u64, usize)> = old
                .iter()
                .enumerate()
                .filter_map(|(i, row)| {
                    let row = row.as_ref()?;
                    (row.stamp != 0 && row.cells.len() == w).then_some((row.stamp, i))
                })
                .collect();
            index.sort_unstable();
            let mut deferred = Vec::new();
            for &(y, view) in &pending {
                let stamp = view.map_or(0, |v| v.stamp());
                let first = index.partition_point(|&(s, _)| s < stamp);
                let donor = (stamp != 0)
                    .then(|| {
                        index[first..]
                            .iter()
                            .take_while(|&&(s, _)| s == stamp)
                            .find_map(|&(_, i)| old[i].take())
                    })
                    .flatten();
                match donor {
                    Some(row) => {
                        previous[y] = row;
                        refresh.moved += 1;
                    }
                    None => deferred.push((y, view)),
                }
            }
            let mut spare = old.into_iter().flatten();
            for (y, view) in deferred {
                let mut row = spare.next().unwrap_or_default();
                fill(&mut row, view, width);
                previous[y] = row;
                refresh.rebuilt += 1;
            }
        }
    }
    (previous, refresh)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::num::NonZeroU16;

    fn parser(rows: u16, cols: u16, scrollback: usize) -> vt100::Parser {
        vt100::Parser::new(
            NonZeroU16::new(rows).unwrap(),
            NonZeroU16::new(cols).unwrap(),
            scrollback,
        )
    }

    /// The full snapshot Forge took before row stamps: every cell, cloned.
    fn full_snapshot(screen: &Screen, (width, height): (u16, u16)) -> Vec<Option<Cell>> {
        (0..height)
            .flat_map(|y| (0..width).map(move |x| screen.cell(y, x).cloned()))
            .collect()
    }

    fn flatten(rows: &[SnapshotRow]) -> Vec<Option<Cell>> {
        rows.iter()
            .flat_map(|row| row.cells.iter().cloned())
            .collect()
    }

    fn assert_equivalent(rows: &[SnapshotRow], screen: &Screen, size: (u16, u16), context: &str) {
        assert_eq!(rows.len(), usize::from(size.1), "{context}");
        assert!(
            rows.iter().all(|r| r.cells.len() == usize::from(size.0)),
            "{context}: ragged rows"
        );
        assert!(
            flatten(rows) == full_snapshot(screen, size),
            "{context}: incremental snapshot diverged from the full snapshot\n{:?}",
            screen.contents()
        );
    }

    fn screen_size(p: &vt100::Parser) -> (u16, u16) {
        let (rows, cols) = p.screen().size();
        (cols.get(), rows.get())
    }

    fn fill_screen(p: &mut vt100::Parser) {
        let (rows, _) = p.screen().size();
        let mut text = String::from("\x1b[2J\x1b[H");
        for i in 0..rows.get() {
            text.push_str(&format!("line {i:02} {}\r\n", "x".repeat(usize::from(i))));
        }
        p.process(text.as_bytes());
    }

    #[test]
    fn identical_screen_reuses_every_row_without_touching_cells() {
        let mut p = parser(24, 80, 100);
        fill_screen(&mut p);
        let size = screen_size(&p);
        let (rows, first) = capture(p.screen(), size, Vec::new());
        assert_eq!(first.rebuilt, 24);
        let pointers: Vec<_> = rows.iter().map(|r| r.cells.as_ptr()).collect();
        let (rows, second) = capture(p.screen(), size, rows);
        assert_eq!(
            second,
            Refresh {
                reused: 24,
                moved: 0,
                rebuilt: 0
            }
        );
        assert_eq!(
            pointers,
            rows.iter().map(|r| r.cells.as_ptr()).collect::<Vec<_>>()
        );
        assert_equivalent(&rows, p.screen(), size, "idle");
    }

    #[test]
    fn one_character_change_rebuilds_only_its_row() {
        let mut p = parser(24, 80, 100);
        fill_screen(&mut p);
        let size = screen_size(&p);
        let (rows, _) = capture(p.screen(), size, Vec::new());
        let before: Vec<_> = rows.iter().map(|r| (r.stamp, r.cells.as_ptr())).collect();
        let reference = flatten(&rows);

        // Row 7 (1-based 8), column 3.
        p.process(b"\x1b[8;4HZ");
        let (rows, refresh) = capture(p.screen(), size, rows);
        assert_eq!(
            refresh,
            Refresh {
                reused: 23,
                moved: 0,
                rebuilt: 1
            }
        );
        for (y, row) in rows.iter().enumerate() {
            if y == 7 {
                assert_ne!(row.stamp, before[y].0, "edited row keeps its identity");
            } else {
                assert_eq!(row.stamp, before[y].0, "row {y} identity");
                assert_eq!(
                    row.cells.as_ptr(),
                    before[y].1,
                    "row {y} buffer was touched"
                );
            }
        }
        let after = flatten(&rows);
        let differing: Vec<usize> = (0..after.len())
            .filter(|&i| after[i] != reference[i])
            .collect();
        assert_eq!(differing, vec![7 * 80 + 3]);
        assert_equivalent(&rows, p.screen(), size, "single cell");
    }

    #[test]
    fn rewriting_a_cell_with_the_same_value_is_still_equivalent() {
        let mut p = parser(5, 20, 10);
        p.process(b"hello");
        let size = screen_size(&p);
        let (rows, _) = capture(p.screen(), size, Vec::new());
        p.process(b"\x1b[1;1Hh");
        let (rows, refresh) = capture(p.screen(), size, rows);
        assert!(refresh.rebuilt <= 1);
        assert_equivalent(&rows, p.screen(), size, "same value");
    }

    #[test]
    fn scrolling_moves_rows_instead_of_copying_them() {
        let mut p = parser(24, 80, 100);
        fill_screen(&mut p);
        // The cursor sits on the last row after the trailing CRLF scroll.
        p.process(b"tail");
        let size = screen_size(&p);
        let (rows, _) = capture(p.screen(), size, Vec::new());
        let old_buffers: Vec<_> = rows.iter().map(|r| r.cells.as_ptr()).collect();

        p.process(b"\r\nnext");
        let (rows, refresh) = capture(p.screen(), size, rows);
        assert_equivalent(&rows, p.screen(), size, "scroll by one");
        assert!(refresh.rebuilt <= 1, "{refresh:?}");
        assert!(refresh.moved >= 22, "{refresh:?}");
        for y in 0..23 {
            assert_eq!(
                rows[y].cells.as_ptr(),
                old_buffers[y + 1],
                "row {y} should be the old row {} moved up",
                y + 1
            );
        }
    }

    #[test]
    fn line_insert_delete_and_scroll_regions_stay_equivalent() {
        let mut p = parser(12, 40, 50);
        fill_screen(&mut p);
        let size = screen_size(&p);
        let mut rows = capture(p.screen(), size, Vec::new()).0;
        for (name, bytes) in [
            ("IL", &b"\x1b[3;1H\x1b[2L"[..]),
            ("DL", b"\x1b[5;1H\x1b[3M"),
            ("region", b"\x1b[3;8r\x1b[8;1H\n\n\x1b[r"),
            ("SU", b"\x1b[2S"),
            ("SD", b"\x1b[3T"),
            ("RI", b"\x1b[H\x1bM\x1bM"),
            ("ICH", b"\x1b[2;3H\x1b[4@"),
            ("DCH", b"\x1b[2;3H\x1b[2P"),
            ("ECH", b"\x1b[2;3H\x1b[5X"),
            ("EL", b"\x1b[4;5H\x1b[K"),
            ("ED", b"\x1b[6;1H\x1b[J"),
        ] {
            p.process(bytes);
            let (next, _) = capture(p.screen(), size, rows);
            assert_equivalent(&next, p.screen(), size, name);
            rows = next;
        }
    }

    #[test]
    fn wide_and_combining_characters_match_the_full_snapshot() {
        let mut p = parser(6, 16, 20);
        let size = screen_size(&p);
        p.process("中文字符\r\ne\u{301}a\u{308}\r\n😀 emoji\r\nabc中".as_bytes());
        let (rows, _) = capture(p.screen(), size, Vec::new());
        assert_equivalent(&rows, p.screen(), size, "wide");
        // Overwrite half of a wide glyph, then a combining mark.
        p.process("\x1b[1;2Hx\x1b[2;1H\u{301}".as_bytes());
        let (rows, refresh) = capture(p.screen(), size, rows);
        assert_equivalent(&rows, p.screen(), size, "wide overwrite");
        assert!(refresh.rebuilt <= 2, "{refresh:?}");
    }

    #[test]
    fn scrollback_viewing_history_and_clearing_it_stay_equivalent() {
        let mut p = parser(8, 30, 40);
        let mut text = String::new();
        for i in 0..60 {
            text.push_str(&format!("history {i}\r\n"));
        }
        p.process(text.as_bytes());
        let size = screen_size(&p);
        let mut rows = capture(p.screen(), size, Vec::new()).0;
        for offset in [1, 2, 7, 8, 9, 20, 40, 3, 0] {
            p.screen_mut().set_scrollback(offset);
            let (next, refresh) = capture(p.screen(), size, rows);
            assert_equivalent(&next, p.screen(), size, &format!("offset {offset}"));
            rows = next;
            // New output while scrolled back keeps the viewport anchored.
            p.process(b"more\r\n");
            let (next, _) = capture(p.screen(), size, rows);
            assert_equivalent(&next, p.screen(), size, &format!("output at {offset}"));
            rows = next;
            let _ = refresh;
        }
        // Shifting the view by one row reuses all but the new edge row.
        p.screen_mut().set_scrollback(10);
        let (rows, _) = capture(p.screen(), size, rows);
        p.screen_mut().set_scrollback(11);
        let (rows, refresh) = capture(p.screen(), size, rows);
        assert_equivalent(&rows, p.screen(), size, "view shifted");
        assert!(refresh.rebuilt <= 1 && refresh.moved >= 6, "{refresh:?}");
        p.process(b"\x1b[3J");
        let (rows, _) = capture(p.screen(), size, rows);
        assert_equivalent(&rows, p.screen(), size, "history cleared");
    }

    #[test]
    fn alternate_screen_round_trip_stays_equivalent() {
        let mut p = parser(10, 30, 30);
        fill_screen(&mut p);
        let size = screen_size(&p);
        let rows = capture(p.screen(), size, Vec::new()).0;
        p.process(b"\x1b[?1049h\x1b[2J\x1b[Halt screen\r\nsecond");
        let (rows, _) = capture(p.screen(), size, rows);
        assert_equivalent(&rows, p.screen(), size, "alt");
        p.process(b"\x1b[?1049l");
        let (rows, _) = capture(p.screen(), size, rows);
        assert_equivalent(&rows, p.screen(), size, "main restored");
        // Row identities are global, so alt and main rows never alias.
        let (rows, refresh) = capture(p.screen(), size, rows);
        assert_eq!(refresh.reused, 10, "{refresh:?}");
        assert_equivalent(&rows, p.screen(), size, "main idle");
    }

    #[test]
    fn resize_and_mismatched_previous_snapshots_stay_equivalent() {
        let mut p = parser(10, 30, 30);
        fill_screen(&mut p);
        let mut rows = capture(p.screen(), screen_size(&p), Vec::new()).0;
        for (r, c) in [
            (14, 30),
            (14, 12),
            (6, 40),
            (3, 3),
            (10, 30),
            (1, 5),
            (9, 2),
        ] {
            p.set_size(NonZeroU16::new(r).unwrap(), NonZeroU16::new(c).unwrap());
            let size = screen_size(&p);
            let (next, _) = capture(p.screen(), size, rows);
            assert_equivalent(&next, p.screen(), size, &format!("resize {r}x{c}"));
            rows = next;
        }
        // A viewport narrower than the screen: stale wider rows are not reused.
        let screen_width = screen_size(&p).0;
        let narrow = (screen_width.saturating_sub(1).max(1), 4);
        let (narrow_rows, _) = capture(p.screen(), narrow, rows);
        assert_equivalent(&narrow_rows, p.screen(), narrow, "narrow viewport");
    }

    #[test]
    fn restored_checkpoint_is_stamped_lazily_and_serializes_unchanged() {
        let mut p = parser(10, 30, 30);
        fill_screen(&mut p);
        p.process(b"\x1b[31mred\x1b[0m \xe4\xb8\xad");
        // Serialization must not depend on whether rows were stamped yet.
        let unstamped = p.export_snapshot().unwrap();
        let size = screen_size(&p);
        let rows = capture(p.screen(), size, Vec::new()).0;
        assert!(
            p.export_snapshot().unwrap() == unstamped,
            "row stamps leaked into the checkpoint format"
        );
        let restored = vt100::Parser::import_snapshot(&unstamped, ()).unwrap();
        let (rows, _) = capture(restored.screen(), size, rows);
        assert_equivalent(&rows, restored.screen(), size, "restored");
        let (_, again) = capture(restored.screen(), size, rows);
        assert_eq!(
            again.rebuilt, 0,
            "restored rows must be stamped once and then reused"
        );
    }

    #[test]
    fn cloned_screens_share_identities_but_diverge_safely() {
        let mut p = parser(8, 20, 20);
        fill_screen(&mut p);
        let size = screen_size(&p);
        let rows = capture(p.screen(), size, Vec::new()).0;
        let frozen = p.screen().clone();
        p.process(b"\x1b[3;1Hchanged");
        let (live, _) = capture(p.screen(), size, rows);
        assert_equivalent(&live, p.screen(), size, "live");
        let (view, refresh) = capture(&frozen, size, live);
        assert_equivalent(&view, &frozen, size, "frozen");
        assert_eq!(refresh.rebuilt, 1, "{refresh:?}");
    }

    struct Rng(u64);
    impl Rng {
        fn next(&mut self, n: usize) -> usize {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((self.0 >> 33) as usize) % n
        }
    }

    fn random_chunk(rng: &mut Rng) -> Vec<u8> {
        const WORDS: [&str; 12] = [
            "alpha", "beta ", "gamma", "中文", "e\u{301}", "😀", "tab\t", "x", " ", "AB", "wide字",
            "~",
        ];
        let mut out = Vec::new();
        for _ in 0..1 + rng.next(6) {
            let (a, b) = (1 + rng.next(14), 1 + rng.next(45));
            let sequence = match rng.next(36) {
                0..=9 => WORDS[rng.next(WORDS.len())].to_owned(),
                10 => "\r\n".into(),
                11 => "\n".into(),
                12 => "\r".into(),
                13 => "\x08".into(),
                14 => format!("\x1b[{a};{b}H"),
                15 => format!("\x1b[{}K", rng.next(3)),
                16 => format!("\x1b[{}J", rng.next(4)),
                17 => format!("\x1b[{}L", rng.next(4)),
                18 => format!("\x1b[{}M", rng.next(4)),
                19 => format!("\x1b[{}@", rng.next(5)),
                20 => format!("\x1b[{}P", rng.next(5)),
                21 => format!("\x1b[{}X", rng.next(6)),
                22 => format!("\x1b[{}S", rng.next(4)),
                23 => format!("\x1b[{}T", rng.next(4)),
                24 => format!("\x1b[{a};{}r", a + rng.next(8)),
                25 => "\x1b[r".into(),
                26 => "\x1b[?1049h".into(),
                27 => "\x1b[?1049l".into(),
                28 => format!("\x1b[{}m", [0, 1, 7, 31, 42, 4][rng.next(6)]),
                29 => "\x1bM".into(),
                30 => "\x1bD".into(),
                31 => "\x1b7".into(),
                32 => "\x1b8".into(),
                33 => format!("\x1b[{}C", rng.next(6)),
                34 => format!("\x1b[{}A", rng.next(4)),
                _ => "\x1b[?2026h".into(),
            };
            out.extend_from_slice(sequence.as_bytes());
        }
        out
    }

    #[test]
    fn randomized_terminal_streams_match_the_full_snapshot_at_every_step() {
        for seed in 0..24_u64 {
            let mut rng = Rng(seed * 7919 + 1);
            let mut p = parser(
                1 + rng.next(14) as u16,
                2 + rng.next(45) as u16,
                5 + rng.next(60),
            );
            let mut rows = Vec::new();
            let (mut reused, mut moved, mut rebuilt) = (0, 0, 0);
            for step in 0..400 {
                match rng.next(14) {
                    0 => p.set_size(
                        NonZeroU16::new(1 + rng.next(14) as u16).unwrap(),
                        NonZeroU16::new(2 + rng.next(45) as u16).unwrap(),
                    ),
                    1 => p.screen_mut().set_scrollback(rng.next(40)),
                    2 => p.screen_mut().set_scrollback(0),
                    _ => p.process(&random_chunk(&mut rng)),
                }
                let size = screen_size(&p);
                let (next, refresh) = capture(p.screen(), size, rows);
                assert_equivalent(&next, p.screen(), size, &format!("seed {seed} step {step}"));
                reused += refresh.reused;
                moved += refresh.moved;
                rebuilt += refresh.rebuilt;
                rows = next;
            }
            assert!(
                reused + moved > 0 && rebuilt > 0,
                "seed {seed} never exercised reuse and rebuild: {reused}/{moved}/{rebuilt}"
            );
        }
    }

    #[test]
    fn resized_hold_pads_and_crops_the_last_committed_frame() {
        let mut p = parser(3, 4, 0);
        p.process(b"abcd\r\nefgh\r\nijkl");
        let size = screen_size(&p);
        let (rows, refresh) = capture(p.screen(), size, Vec::new());
        let snapshot = RenderSnapshot::from_rows(
            (rows, refresh),
            size,
            Meta {
                revision: 5,
                parser_revision: 9,
                cursor: (2, 3),
                hide_cursor: false,
                scrolled_back: false,
                first_row: 7,
                colors: Default::default(),
                inline_images: Vec::new(),
            },
        );
        let grown = RenderSnapshot::resized_hold(Some(&snapshot), (6, 4));
        assert_eq!(
            (grown.revision, grown.first_row, grown.parser_revision),
            (5, 7, u64::MAX)
        );
        assert_eq!(grown.row(0).len(), 6);
        assert_eq!(grown.row(0)[0].as_ref().unwrap().contents(), "a");
        assert!(grown.row(0)[5].is_none() && grown.row(3).iter().all(Option::is_none));
        let cropped = RenderSnapshot::resized_hold(Some(&snapshot), (2, 2));
        assert_eq!(cropped.row(1)[1].as_ref().unwrap().contents(), "f");
        assert_eq!(cropped.row(1).len(), 2);
        // Unstamped placeholder rows are never reused by the next refresh.
        let (rows, refresh) = capture(p.screen(), size, grown.into_rows());
        assert_eq!(refresh.reused, 0);
        assert_equivalent(&rows, p.screen(), size, "after hold");
    }

    /// Release microbenchmark: `cargo test --release -p forge-app
    /// snapshot_benchmark -- --ignored --nocapture`.
    #[test]
    #[ignore = "microbenchmark; run in release mode"]
    fn snapshot_benchmark() {
        use std::time::{Duration, Instant};

        struct Case {
            name: &'static str,
            step: fn(&mut vt100::Parser, usize),
        }
        let cases = [
            Case {
                name: "idle (no output)",
                step: |_, _| {},
            },
            Case {
                name: "single character change",
                step: |p, i| {
                    let ch = if i % 2 == 0 { b'a' } else { b'b' };
                    p.process(&[b"\x1b[10;5H".as_slice(), &[ch]].concat());
                },
            },
            Case {
                name: "full-screen rewrite",
                step: |p, i| {
                    let (rows, cols) = p.screen().size();
                    let mut out = String::from("\x1b[H");
                    for y in 0..rows.get() {
                        let line: String = (0..cols.get())
                            .map(|x| {
                                char::from(
                                    b'a' + ((usize::from(x) + usize::from(y) + i) % 26) as u8,
                                )
                            })
                            .collect();
                        out.push_str(&line);
                    }
                    p.process(out.as_bytes());
                },
            },
            Case {
                name: "scroll by one line",
                step: |p, i| p.process(format!("\r\nline {i} of streamed output").as_bytes()),
            },
        ];
        println!(
            "\n{:<26} {:>9} {:>14} {:>14} {:>9} {:>20}",
            "workload", "size", "full (ns)", "incr (ns)", "speedup", "reused/moved/rebuilt"
        );
        for &(cols, rows) in &[(80_u16, 24_u16), (200, 50)] {
            for case in &cases {
                let mut p = parser(rows, cols, 2000);
                fill_screen(&mut p);
                let size = screen_size(&p);
                let mut full = Vec::new();
                let mut incremental = capture(p.screen(), size, Vec::new()).0;
                let iterations = 3000;
                let (mut full_time, mut incr_time) = (Duration::ZERO, Duration::ZERO);
                let (mut reused, mut moved, mut rebuilt) = (0, 0, 0);
                for i in 0..iterations {
                    (case.step)(&mut p, i);
                    let started = Instant::now();
                    full.clear();
                    let screen = p.screen();
                    full.extend(
                        (0..size.1)
                            .flat_map(|y| (0..size.0).map(move |x| screen.cell(y, x).cloned())),
                    );
                    full_time += started.elapsed();
                    std::hint::black_box(&full);

                    let started = Instant::now();
                    let (next, refresh) = capture(p.screen(), size, incremental);
                    incr_time += started.elapsed();
                    std::hint::black_box(&next);
                    incremental = next;
                    reused += refresh.reused;
                    moved += refresh.moved;
                    rebuilt += refresh.rebuilt;
                    // Results must agree on every iteration, not just on average.
                    assert!(
                        flatten(&incremental) == full,
                        "{} diverged at {i}",
                        case.name
                    );
                }
                let per = |d: Duration| d.as_nanos() as f64 / iterations as f64;
                println!(
                    "{:<26} {:>9} {:>14.0} {:>14.0} {:>8.1}x {:>20}",
                    case.name,
                    format!("{cols}x{rows}"),
                    per(full_time),
                    per(incr_time),
                    per(full_time) / per(incr_time),
                    format!(
                        "{:.1}/{:.1}/{:.1}",
                        reused as f64 / iterations as f64,
                        moved as f64 / iterations as f64,
                        rebuilt as f64 / iterations as f64
                    ),
                );
            }
        }
    }
}
