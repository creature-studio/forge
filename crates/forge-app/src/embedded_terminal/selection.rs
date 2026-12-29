//! Terminal selection semantics independent of PTY input routing.
use super::TerminalParser;
use ratatui::style::{Color, Modifier, Style};
use std::time::{Duration, Instant};

pub(super) type Point = (u16, i64);
pub(super) type Range = (Point, Point);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Unit {
    #[default]
    Cell,
    Word,
    Line,
    Block,
}

#[derive(Default)]
pub(super) struct Gesture {
    last: Option<(Point, Instant, u8, u64)>,
    pub unit: Unit,
    pub anchor: Option<Range>,
}

impl Gesture {
    pub fn press(&mut self, point: Point, now: Instant, revision: u64) -> Unit {
        let count = self
            .last
            .filter(|(p, t, _, rev)| {
                *p == point
                    && *rev == revision
                    && now.saturating_duration_since(*t) <= Duration::from_millis(450)
            })
            .map_or(1, |(_, _, n, _)| if n == 3 { 1 } else { n + 1 });
        self.last = Some((point, now, count, revision));
        self.anchor = None;
        self.unit = match count {
            2 => Unit::Word,
            3 => Unit::Line,
            _ => Unit::Cell,
        };
        self.unit
    }

    pub fn block(&mut self) {
        self.reset();
        self.unit = Unit::Block;
    }

    pub fn dragged(&mut self) {
        self.last = None;
    }
    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

fn key(p: Point) -> (i64, u16) {
    (p.1, p.0)
}

pub(super) fn ordered((a, b): Range) -> Range {
    if key(a) <= key(b) {
        (a, b)
    } else {
        (b, a)
    }
}

pub(super) fn extend(anchor: Range, target: Range) -> Range {
    let (a, b) = ordered(anchor);
    let (c, d) = ordered(target);
    if key(c) < key(a) {
        (b, c)
    } else {
        (a, if key(d) > key(b) { d } else { b })
    }
}

fn bounds(parser: &TerminalParser) -> (i64, i64) {
    let screen = parser.screen();
    let base = if screen.alternate_screen() {
        0
    } else {
        parser.callbacks().discarded_rows
    };
    (base, base + screen.scrollback_len() as i64)
}

fn row_at(screen: &mut vt100::Screen, live: i64, row: i64) -> u16 {
    screen.set_scrollback((live - row).max(0) as usize);
    (row - live).max(0) as u16
}

fn leading(screen: &vt100::Screen, row: u16, x: u16) -> u16 {
    if screen
        .cell(row, x)
        .is_some_and(|c| c.is_wide_continuation())
    {
        x.saturating_sub(1)
    } else {
        x
    }
}

fn trailing(screen: &vt100::Screen, row: u16, x: u16) -> u16 {
    let x = leading(screen, row, x);
    if screen.cell(row, x).is_some_and(|c| c.is_wide()) {
        (x + 1).min(screen.size().1.get() - 1)
    } else {
        x
    }
}

fn word_class(s: &str) -> u8 {
    if s.is_empty() || s.chars().all(char::is_whitespace) {
        0
    } else if s
        .chars()
        .next()
        .is_some_and(|c| c.is_alphanumeric() || c == '_')
    {
        1
    } else {
        2
    }
}

/// Expand a cell to a word or a logical line, including soft-wrapped rows.
pub(super) fn span(parser: &TerminalParser, point: Point, unit: Unit) -> Range {
    let (base, live) = bounds(parser);
    let mut screen = parser.screen().clone();
    span_screen(&mut screen, base, live, point, unit)
}

fn span_screen(
    screen: &mut vt100::Screen,
    base: i64,
    live: i64,
    point: Point,
    unit: Unit,
) -> Range {
    let width = screen.size().1.get();
    let last = live + i64::from(screen.size().0.get()) - 1;
    let (x, y) = (point.0.min(width - 1), point.1.clamp(base, last));
    let row = row_at(screen, live, y);
    let x = leading(screen, row, x);
    if unit == Unit::Line {
        let mut first = y;
        let mut end = y;
        while first > base {
            let r = row_at(screen, live, first - 1);
            if !screen.row_wrapped(r) {
                break;
            }
            first -= 1;
        }
        while end < last {
            let r = row_at(screen, live, end);
            if !screen.row_wrapped(r) {
                break;
            }
            end += 1;
        }
        return ((0, first), (width - 1, end));
    }
    if matches!(unit, Unit::Cell | Unit::Block) {
        return ((x, y), (trailing(screen, row, x), y));
    }
    let class = screen.cell(row, x).map_or(0, |c| word_class(c.contents()));
    let mut a = (x, y);
    let mut b = (trailing(screen, row, x), y);
    while a.0 > 0 || a.1 > base {
        let prev = if a.0 > 0 {
            (a.0 - 1, a.1)
        } else {
            (width - 1, a.1 - 1)
        };
        let r = row_at(screen, live, prev.1);
        if a.0 == 0 && !screen.row_wrapped(r) {
            break;
        }
        let col = leading(screen, r, prev.0);
        if screen
            .cell(r, col)
            .is_none_or(|c| word_class(c.contents()) != class)
        {
            break;
        }
        a = (col, prev.1);
    }
    while b.0 + 1 < width || b.1 < last {
        let next = if b.0 + 1 < width {
            (b.0 + 1, b.1)
        } else {
            let r = row_at(screen, live, b.1);
            if !screen.row_wrapped(r) {
                break;
            }
            (0, b.1 + 1)
        };
        let r = row_at(screen, live, next.1);
        if screen
            .cell(r, next.0)
            .is_none_or(|c| word_class(c.contents()) != class)
        {
            break;
        }
        b = (trailing(screen, r, next.0), next.1);
    }
    (a, b)
}

/// Preserve internal empty cells, wide glyphs and logical line boundaries.
/// Only erase unoccupied trailing padding at hard line ends.
pub(super) fn extract(parser: &TerminalParser, range: Range, unit: Unit) -> Option<String> {
    let (base, live) = bounds(parser);
    let mut screen = parser.screen().clone();
    extract_screen(&mut screen, base, live, range, unit)
}

fn extract_screen(
    screen: &mut vt100::Screen,
    base: i64,
    live: i64,
    range: Range,
    unit: Unit,
) -> Option<String> {
    let (a, b) = ordered(range);
    let width = screen.size().1.get();
    if a.1 < base || b.1 >= live + i64::from(screen.size().0.get()) {
        return None;
    }
    let mut output = String::new();
    for y in a.1..=b.1 {
        let row = row_at(screen, live, y);
        let block = unit == Unit::Block;
        let left = leading(
            screen,
            row,
            if block {
                a.0.min(b.0).min(width - 1)
            } else if y == a.1 {
                a.0.min(width - 1)
            } else {
                0
            },
        );
        let right = if block {
            a.0.max(b.0).min(width - 1)
        } else if y == b.1 {
            b.0.min(width - 1)
        } else {
            width - 1
        };
        let wrapped = screen.row_wrapped(row);
        let mut blanks = 0;
        for x in left..=right {
            let Some(cell) = screen.cell(row, x) else {
                continue;
            };
            if cell.is_wide_continuation() {
                continue;
            }
            if cell.contents().is_empty() {
                blanks += 1;
            } else {
                output.extend(std::iter::repeat_n(' ', blanks));
                blanks = 0;
                output.push_str(cell.contents());
            }
        }
        if block {
            output.extend(std::iter::repeat_n(' ', blanks));
        }
        // Soft wrap is not a real newline; rectangular selection always
        // represents separate physical rows.
        if y < b.1 && (block || !wrapped) {
            output.push('\n');
        }
    }
    Some(output)
}

/// One bounded terminal history snapshot per confirmed selection gesture.
/// The child parser continues running; only selection navigation is frozen.
pub(super) struct Frozen {
    screen: vt100::Screen,
    base: i64,
    live: i64,
    pub revision: u64,
    initial_offset: usize,
}

impl Frozen {
    pub fn new(parser: &TerminalParser, revision: u64) -> Self {
        let (base, live) = bounds(parser);
        let screen = parser.screen().clone();
        let initial_offset = screen.scrollback();
        Self {
            screen,
            base,
            live,
            revision,
            initial_offset,
        }
    }
    pub fn screen(&self) -> &vt100::Screen {
        &self.screen
    }
    pub fn first_row(&self) -> i64 {
        self.live - self.screen.scrollback() as i64
    }
    pub fn offset(&self) -> usize {
        self.screen.scrollback()
    }
    pub fn can_scroll(&self, direction: isize) -> bool {
        if direction < 0 {
            self.offset() < self.screen.scrollback_len()
        } else {
            self.offset() > 0
        }
    }
    pub fn scroll(&mut self, amount: isize) {
        let current = self.offset();
        let next = if amount < 0 {
            current.saturating_add(amount.unsigned_abs())
        } else {
            current.saturating_sub(amount as usize)
        };
        self.screen.set_scrollback(next);
    }
    pub fn changed_offset(&self) -> bool {
        self.offset() != self.initial_offset
    }
    pub fn span(&mut self, point: Point, unit: Unit) -> Range {
        let offset = self.offset();
        let range = span_screen(&mut self.screen, self.base, self.live, point, unit);
        self.screen.set_scrollback(offset);
        range
    }
    pub fn extract(&self, range: Range, unit: Unit) -> Option<String> {
        extract_screen(&mut self.screen.clone(), self.base, self.live, range, unit)
    }
    pub fn finish(mut self, range: Range, unit: Unit) -> Option<String> {
        extract_screen(&mut self.screen, self.base, self.live, range, unit)
    }
}

/// Use one neutral selection surface even when child cells have ANSI colors.
pub(super) fn highlight(style: Style, bg: Color, fg: Color) -> Style {
    let background = match bg {
        Color::Rgb(r, g, b) if u16::from(r) + u16::from(g) + u16::from(b) > 384 => {
            Color::Rgb(173, 202, 230)
        }
        _ => Color::Rgb(43, 73, 104),
    };
    let original = if style.add_modifier.contains(Modifier::REVERSED) {
        style.bg
    } else {
        style.fg
    };
    let foreground = match original {
        Some(Color::Black | Color::DarkGray | Color::Reset) | None => fg,
        Some(c) if c == bg || c == background => fg,
        Some(c) => c,
    };
    style
        .fg(foreground)
        .bg(background)
        .remove_modifier(Modifier::REVERSED | Modifier::DIM)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn click_units_and_drag_reset() {
        let mut g = Gesture::default();
        let now = Instant::now();
        let p = (1, 2);
        assert_eq!(g.press(p, now, 0), Unit::Cell);
        assert_eq!(g.press(p, now, 0), Unit::Word);
        assert_eq!(g.press(p, now, 0), Unit::Line);
        assert_eq!(g.press(p, now, 0), Unit::Cell);
        g.dragged();
        assert_eq!(g.press(p, now, 0), Unit::Cell);
        assert_eq!(g.press(p, now + Duration::from_secs(1), 0), Unit::Cell);
    }
    #[test]
    fn word_drag_preserves_original_word_in_both_directions() {
        let anchor = ((3, 5), (8, 5));
        assert_eq!(extend(anchor, ((0, 3), (2, 3))), ((8, 5), (0, 3)));
        assert_eq!(extend(anchor, ((4, 6), (7, 6))), ((3, 5), (7, 6)));
        assert_eq!(extend(anchor, ((5, 5), (5, 5))), anchor);
    }

    fn parser(rows: u16, cols: u16) -> TerminalParser {
        use super::super::{TabTitle, TerminalCallbacks};
        use std::{
            num::NonZeroU16,
            sync::{Arc, Mutex, Weak},
        };
        TerminalParser::new_with_callbacks(
            NonZeroU16::new(rows).unwrap(),
            NonZeroU16::new(cols).unwrap(),
            20,
            TerminalCallbacks {
                reply_writer: Weak::new(),
                pending: Arc::new(Mutex::new(None)),
                title: Arc::new(Mutex::new(TabTitle::default())),
                discarded_rows: 0,
                reported_cwd: None,
                program_status: Default::default(),
                clipboard: Default::default(),
                colors: Default::default(),
                inline_images: Default::default(),
            },
        )
    }

    #[test]
    fn copy_preserves_cursor_gaps_and_soft_wrap() {
        let mut p = parser(6, 8);
        p.process(b"ab\x1b[2Ccd\r\n1234567890\r\n");
        assert_eq!(
            extract(&p, ((0, 0), (1, 2)), Unit::Cell).as_deref(),
            Some("ab  cd\n1234567890")
        );
    }

    #[test]
    fn copy_wide_character_from_either_half() {
        let mut p = parser(4, 8);
        p.process("A中B".as_bytes());
        assert_eq!(
            extract(&p, ((2, 0), (2, 0)), Unit::Cell).as_deref(),
            Some("中")
        );
        assert_eq!(
            extract(&p, ((0, 0), (3, 0)), Unit::Cell).as_deref(),
            Some("A中B")
        );
    }

    #[test]
    fn select_wrapped_word_and_logical_line() {
        let mut p = parser(4, 8);
        p.process(b"hello_world!\r\nnext");
        let word = span(&p, (1, 1), Unit::Word);
        assert_eq!(
            extract(&p, word, Unit::Word).as_deref(),
            Some("hello_world")
        );
        let line = span(&p, (1, 1), Unit::Line);
        assert_eq!(
            extract(&p, line, Unit::Line).as_deref(),
            Some("hello_world!")
        );
    }

    #[test]
    fn rectangular_copy_uses_same_columns_on_every_row() {
        let mut p = parser(4, 8);
        p.process(b"abcd\r\n1234");
        assert_eq!(
            extract(&p, ((2, 0), (1, 1)), Unit::Block).as_deref(),
            Some("bc\n23")
        );
    }

    #[test]
    fn frozen_copy_survives_live_rewrite() {
        let mut p = parser(4, 8);
        p.process(b"before");
        let view = Frozen::new(&p, 1);
        p.process(b"\x1b[Hafter!");
        assert_eq!(
            view.extract(((0, 0), (5, 0)), Unit::Cell).as_deref(),
            Some("before")
        );
        assert_eq!(
            extract(&p, ((0, 0), (5, 0)), Unit::Cell).as_deref(),
            Some("after!")
        );
    }

    #[test]
    fn changed_parser_revision_breaks_click_sequence() {
        let mut g = Gesture::default();
        let now = Instant::now();
        assert_eq!(g.press((0, 0), now, 0), Unit::Cell);
        assert_eq!(g.press((0, 0), now, 1), Unit::Cell);
    }
}
