//! Host-owned literal search over the terminal's bounded retained cells.
//! No PTY input, workspace navigation, or renderer dependencies.
use vt100::Screen;

const MAX_QUERY: usize = 256;
const MAX_HITS: usize = 4096;
const MAX_CELLS: usize = 1_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Hit {
    pub start: (i64, u16),
    pub end: (i64, u16),
}

#[derive(Default)]
pub(super) struct Search {
    pub open: bool,
    pub query: String,
    pub hits: Vec<Hit>,
    pub selected: Option<usize>,
    pub revision: Option<u64>,
    pub limited: bool,
}

impl Search {
    pub fn append(&mut self, text: &str) {
        let room = MAX_QUERY.saturating_sub(self.query.chars().count());
        self.query
            .extend(text.chars().filter(|c| !c.is_control()).take(room));
    }

    pub fn scan(&mut self, mut screen: Screen, base: i64) {
        let anchor = self
            .selected
            .and_then(|i| self.hits.get(i))
            .map(|h| h.start);
        self.hits.clear();
        self.selected = None;
        self.limited = false;
        if self.query.is_empty() {
            return;
        }

        let (height, width) = screen.size();
        let (height, width) = (height.get(), width.get());
        let history = if screen.alternate_screen() {
            0
        } else {
            screen.scrollback_len()
        };
        let live = base + history as i64;
        // Newest retained rows first in the bounded *scope*, but enumerate
        // matches chronologically. Never clone additional terminal history.
        let count = history + usize::from(height);
        let budget = (MAX_CELLS / usize::from(width)).max(1);
        let skip = count.saturating_sub(budget);
        self.limited = skip != 0;
        let mut line = String::new();
        let mut cells: Vec<(usize, (i64, u16), u16)> = Vec::new();
        let mut last_top = None;
        for index in skip..count {
            let y = base + index as i64;
            // Advance in viewport-sized chunks rather than repeatedly
            // changing scrollback for every history row.
            let chunk = (index / usize::from(height)) * usize::from(height);
            let top = (base + chunk as i64).min(live);
            if last_top != Some(top) {
                screen.set_scrollback((live - top) as usize);
                last_top = Some(top);
            }
            let row = (y - top) as u16;
            let wrapped = screen.row_wrapped(row);
            for x in 0..width {
                let Some(cell) = screen.cell(row, x) else {
                    continue;
                };
                if cell.is_wide_continuation() {
                    continue;
                }
                let text = cell.contents();
                cells.push((line.len(), (y, x), if cell.is_wide() { 2 } else { 1 }));
                line.push_str(if text.is_empty() { " " } else { text });
            }
            if !wrapped || index + 1 == count {
                for (offset, matched) in line.match_indices(&self.query) {
                    if self.hits.len() == MAX_HITS {
                        self.limited = true;
                        break;
                    }
                    let a = cells.partition_point(|c| c.0 <= offset).saturating_sub(1);
                    let b = cells
                        .partition_point(|c| c.0 < offset + matched.len())
                        .saturating_sub(1);
                    if let (Some(first), Some(last)) = (cells.get(a), cells.get(b)) {
                        self.hits.push(Hit {
                            start: first.1,
                            end: (last.1 .0, last.1 .1.saturating_add(last.2 - 1)),
                        });
                    }
                }
                line.clear();
                cells.clear();
                if self.hits.len() == MAX_HITS {
                    self.limited = true;
                    break;
                }
            }
        }
        if !self.hits.is_empty() {
            self.selected = Some(anchor.map_or(self.hits.len() - 1, |point| {
                self.hits
                    .partition_point(|hit| hit.start < point)
                    .min(self.hits.len() - 1)
            }));
        }
    }

    pub fn step(&mut self, backwards: bool) {
        if let Some(i) = self.selected {
            self.selected = Some(if backwards {
                (i + self.hits.len() - 1) % self.hits.len()
            } else {
                (i + 1) % self.hits.len()
            });
        }
    }

    pub fn selected_hit(&self) -> Option<Hit> {
        self.selected.and_then(|i| self.hits.get(i)).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn matches_wide_and_wrapped_cells_without_modifying_source() {
        let mut p = vt100::Parser::new(3.try_into().unwrap(), 6.try_into().unwrap(), 20);
        p.process("ab中文cd\r\n中文".as_bytes());
        let screen = p.screen();
        let mut s = Search::default();
        s.append("文cd");
        s.scan(screen.clone(), 10);
        assert_eq!(
            s.hits,
            vec![Hit {
                start: (10, 4),
                end: (11, 1)
            }]
        );
        assert_eq!(screen.scrollback(), 0);
        s.query = "中文".into();
        s.scan(screen.clone(), 10);
        assert_eq!(s.hits.len(), 2);
        assert_eq!(s.hits[0].start, (10, 2));
        assert_eq!(s.hits[0].end, (10, 5));
        s.step(false);
        assert!(s.selected_hit().is_some());
    }

    #[test]
    fn evicted_rows_and_alternate_screen_do_not_reuse_old_hits() {
        let mut p = vt100::Parser::new(2.try_into().unwrap(), 20.try_into().unwrap(), 1);
        let mut s = Search::default();
        s.append("needle");
        p.process(b"needle\r\nline2");
        s.scan(p.screen().clone(), 0);
        assert_eq!(s.hits.len(), 1);
        p.process(b"\r\nline3\r\nline4\r\nline5");
        s.scan(p.screen().clone(), 2);
        assert!(s.hits.is_empty());
        p.process(b"\x1b[?1049hneedle");
        s.scan(p.screen().clone(), 0);
        assert_eq!(s.hits.len(), 1);
        p.process(b"\x1b[?1049l");
        s.scan(p.screen().clone(), 2);
        assert!(s.hits.is_empty());
    }

    #[test]
    fn searches_history_and_combining_cells() {
        let mut p = vt100::Parser::new(2.try_into().unwrap(), 20.try_into().unwrap(), 10);
        p.process("old e\u{301}\r\nline2\r\nline3\r\nline4".as_bytes());
        let mut s = Search::default();
        s.append("e\u{301}");
        s.scan(p.screen().clone(), 50);
        assert_eq!(
            s.hits,
            vec![Hit {
                start: (50, 4),
                end: (50, 4)
            }]
        );
    }
}
