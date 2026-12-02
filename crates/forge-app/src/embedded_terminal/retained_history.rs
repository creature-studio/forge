//! Bounded display snapshots, not a transcript of PTY bytes.
//! Import generates only printable text, SGR and line breaks for the local
//! parser. Never forwards saved bytes to the shell or protocol callbacks.
use serde::{Deserialize, Serialize};
use std::fmt::Write;
use vt100::{Color, Screen};

const LEGACY_RESTORE_MARKER: &str = "--- Restored terminal history ---";
const MAX_ROWS: usize = 2000;
const MAX_COLS: u16 = 512;
const MAX_BYTES: usize = 768 * 1024;
const MAX_CELLS: usize = 1_000_000;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct HistorySnapshot {
    width: u16,
    rows: Vec<Vec<Run>>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Style(u32, u32, u8);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Run(Style, String);

fn encode_color(color: Color) -> u32 {
    match color {
        Color::Default => 0,
        Color::Idx(i) => u32::from(i) + 1,
        Color::Rgb(r, g, b) => {
            0x1000000 | (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b)
        }
    }
}

impl Style {
    fn from_cell(c: &vt100::Cell) -> Self {
        Self(
            encode_color(c.fgcolor()),
            encode_color(c.bgcolor()),
            u8::from(c.bold())
                | (u8::from(c.dim()) << 1)
                | (u8::from(c.italic()) << 2)
                | (u8::from(c.underline()) << 3)
                | (u8::from(c.inverse()) << 4),
        )
    }

    fn sgr(self, out: &mut String) {
        out.push_str("\x1b[0");
        for (bit, code) in [(1, 1), (2, 2), (4, 3), (8, 4), (16, 7)] {
            if self.2 & bit != 0 {
                let _ = write!(out, ";{code}");
            }
        }
        for (color, code) in [(self.0, 38), (self.1, 48)] {
            if (1..=256).contains(&color) {
                let _ = write!(out, ";{code};5;{}", color - 1);
            } else if (0x1000000..=0x1ffffff).contains(&color) {
                let _ = write!(
                    out,
                    ";{code};2;{};{};{}",
                    (color >> 16) & 255,
                    (color >> 8) & 255,
                    color & 255
                );
            }
        }
        out.push('m');
    }
}

fn is_legacy_marker(row: &[Run]) -> bool {
    row.len() == 1 && row[0].0 == Style::default() && row[0].1.trim_end() == LEGACY_RESTORE_MARKER
}

impl HistorySnapshot {
    pub(crate) fn capture(mut screen: Screen) -> Option<Self> {
        if screen.alternate_screen() {
            return None;
        }
        let (height, width) = screen.size();
        let height = usize::from(height.get());
        let width = width.get().min(MAX_COLS);
        let history = screen.scrollback_len();
        let total = history + height;
        let count = total.min(MAX_ROWS).min(MAX_CELLS / usize::from(width));
        let mut rows = Vec::new();
        let mut bytes = 0;
        let mut last_top = None;
        for index in (total - count..total).rev() {
            let top = (index / height * height).min(history);
            if last_top != Some(top) {
                screen.set_scrollback(history - top);
                last_top = Some(top);
            }
            let y = (index - top) as u16;
            let mut runs: Vec<Run> = Vec::new();
            for x in 0..width {
                let Some(c) = screen.cell(y, x) else { continue };
                if c.is_wide_continuation() {
                    continue;
                }
                let style = Style::from_cell(c);
                let raw = c.contents();
                let text: String = if raw.is_empty() {
                    " ".into()
                } else {
                    raw.chars().filter(|c| !c.is_control()).collect()
                };
                if let Some(last) = runs.last_mut().filter(|r| r.0 == style) {
                    last.1.push_str(&text);
                } else {
                    runs.push(Run(style, text));
                }
            }
            if let Some(last) = runs.last_mut().filter(|r| r.0 == Style::default()) {
                last.1.truncate(last.1.trim_end_matches(' ').len());
                if last.1.is_empty() {
                    runs.pop();
                }
            }
            if rows.is_empty() && runs.is_empty() {
                continue;
            }
            if is_legacy_marker(&runs) {
                continue;
            }
            let len = serde_json::to_vec(&runs).ok()?.len() + 1;
            if bytes + len > MAX_BYTES {
                break;
            }
            bytes += len;
            rows.push(runs);
        }
        rows.reverse();
        (!rows.is_empty()).then_some(Self { width, rows })
    }

    pub(crate) fn width(&self) -> u16 {
        self.width.clamp(1, MAX_COLS)
    }

    pub(crate) fn import_text(&self) -> Option<String> {
        if self.width == 0
            || self.width > MAX_COLS
            || self.rows.len() > MAX_ROWS
            || serde_json::to_vec(self).ok()?.len() > MAX_BYTES + 128
        {
            return None;
        }
        let mut out = String::new();
        for row in &self.rows {
            if is_legacy_marker(row) {
                continue;
            }
            let mut chars = 0;
            for Run(style, text) in row {
                if text.chars().any(char::is_control) {
                    return None;
                }
                chars += text.chars().count();
                if chars > usize::from(self.width) * 22 {
                    return None;
                }
                style.sgr(&mut out);
                out.push_str(text);
            }
            out.push_str("\x1b[0m\r\n");
        }
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::num::NonZeroU16;
    fn parser() -> vt100::Parser {
        vt100::Parser::new(
            NonZeroU16::new(5).unwrap(),
            NonZeroU16::new(40).unwrap(),
            2000,
        )
    }
    #[test]
    fn restoring_legacy_snapshots_does_not_accumulate_markers() {
        let mut p = parser();
        p.process(b"old command\r\n--- Restored terminal history ---\r\nnew command\r\n");
        let mut snapshot = HistorySnapshot::capture(p.screen().clone()).unwrap();
        // Also simulate an older on-disk snapshot, before capture filtered it.
        snapshot
            .rows
            .push(vec![Run(Style::default(), LEGACY_RESTORE_MARKER.into())]);
        for _ in 0..3 {
            let imported = snapshot.import_text().unwrap();
            assert!(!imported.contains(LEGACY_RESTORE_MARKER));
            assert!(imported.contains("old command"));
            assert!(imported.contains("new command"));
            let mut q = parser();
            q.process(imported.as_bytes());
            snapshot = HistorySnapshot::capture(q.screen().clone()).unwrap();
        }
    }

    #[test]
    fn retains_styled_unicode_and_history_without_control_replay() {
        let mut p = parser();
        p.process(b"old line\r\n1\r\n2\r\n3\r\n4\r\n5\r\n");
        p.process("\x1b[31m中文 error\x1b[0m\r\nlast line".as_bytes());
        let snapshot = HistorySnapshot::capture(p.screen().clone()).unwrap();
        let bytes = serde_json::to_vec(&snapshot).unwrap();
        let restored: HistorySnapshot = serde_json::from_slice(&bytes).unwrap();
        let mut q = parser();
        q.process(restored.import_text().unwrap().as_bytes());
        assert!(q.screen().contents().contains("last line"));
        let history = q.screen().scrollback_len();
        q.screen_mut().set_scrollback(history);
        assert!(q.screen().contents().contains("old line"));
        q.screen_mut().set_scrollback(0);
        let mut found = false;
        for y in 0..5 {
            for x in 0..40 {
                if let Some(c) = q.screen().cell(y, x) {
                    if c.contents() == "中" {
                        assert_eq!(c.fgcolor(), Color::Idx(1));
                        found = true;
                    }
                }
            }
        }
        assert!(found);
        p.process(b"\x1b[?1049hsecret alternate screen");
        assert!(HistorySnapshot::capture(p.screen().clone()).is_none());
    }
    #[test]
    fn rejects_escape_and_limits_corrupt_snapshot() {
        let mut h = HistorySnapshot {
            width: 80,
            rows: vec![vec![Run(Style::default(), "\x1b]52;c;secret\x07".into())]],
        };
        assert!(h.import_text().is_none());
        h.rows = vec![vec![]; MAX_ROWS + 1];
        assert!(h.import_text().is_none());
    }
}
