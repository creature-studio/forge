//! Single in-file find panel for both read-only source and editable buffers.
//! The owners retain their distinct match sources and mutation permissions.
use super::Palette;
use crate::editor::{display_width, editor_line};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    layout::{Position, Rect},
    style::Style,
    text::Line,
    widgets::{Block, Borders, Clear, Paragraph},
    Frame,
};
use std::ops::Range;

pub(super) struct Field<'a> {
    pub text: &'a str,
    pub caret: usize,
    pub selection: Option<Range<usize>>,
}
pub(super) struct Panel<'a> {
    pub title: &'static str,
    pub query: Field<'a>,
    pub replacement: Option<Field<'a>>,
    pub replace_focused: bool,
    pub focused: bool,
    pub match_case: bool,
    pub whole_word: bool,
    pub regex: bool,
    pub error: Option<&'a str>,
    pub pending: bool,
    pub current: Option<usize>,
    pub count: usize,
    pub capped: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Action {
    Case,
    Word,
    Regex,
    Previous,
    Next,
    Close,
    Replace,
    ReplaceAll,
}

impl Action {
    /// Resolve common field shortcuts once, whether the buffer is editable or read-only.
    /// Replace (and replace-all) is unavailable unless an editable replacement field exists.
    pub fn from_key(key: KeyEvent, replacing: bool, replacement_focused: bool) -> Option<Self> {
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        Some(match key.code {
            KeyCode::Esc => Self::Close,
            KeyCode::Enter if replacing && replacement_focused && !shift => Self::Replace,
            KeyCode::F(3) | KeyCode::Enter => {
                if shift {
                    Self::Previous
                } else {
                    Self::Next
                }
            }
            KeyCode::Char('p' | 'P') if alt => Self::Previous,
            KeyCode::Char('c' | 'C') if alt => Self::Case,
            KeyCode::Char('w' | 'W') if alt => Self::Word,
            KeyCode::Char('r' | 'R') if alt => Self::Regex,
            KeyCode::Char('a' | 'A') if alt && replacing => Self::ReplaceAll,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Hit {
    Field { replacement: bool, cell: usize },
    Action(Action),
    Background,
}

#[derive(Clone, Default, Debug)]
pub(super) struct Geometry {
    pub rect: Rect,
    fields: Vec<(Rect, bool, usize)>,
    buttons: Vec<(Rect, Action)>,
}
impl Geometry {
    /// Only painted labels hit. Field pointers and painting share the same horizontal scroll.
    pub fn hit(&self, point: Position) -> Option<Hit> {
        if !self.rect.contains(point) {
            return None;
        }
        for &(rect, replacement, left) in &self.fields {
            if rect.contains(point) {
                return Some(Hit::Field {
                    replacement,
                    cell: left + (point.x - rect.x) as usize,
                });
            }
        }
        Some(
            self.buttons
                .iter()
                .find(|(r, _)| r.contains(point))
                .map_or(Hit::Background, |&(_, action)| Hit::Action(action)),
        )
    }
}

fn label(frame: &mut Frame<'_>, r: Rect, text: &str, style: Style) {
    if !r.is_empty() {
        frame.render_widget(Paragraph::new(Line::raw(text)).style(style), r);
    }
}
fn row(r: Rect, n: u16) -> Rect {
    Rect::new(r.x, r.y + n, r.width, 1)
}

fn field(
    frame: &mut Frame<'_>,
    mut r: Rect,
    f: &Field<'_>,
    replacement: bool,
    active: bool,
    p: Palette,
    hits: &mut Geometry,
) {
    if r.is_empty() {
        return;
    }
    let prefix = if replacement && r.width >= 16 {
        " Replace: "
    } else {
        " "
    };
    let prefix_w = (prefix.len() as u16).min(r.width.saturating_sub(1));
    label(
        frame,
        Rect::new(r.x, r.y, prefix_w, 1),
        prefix,
        Style::default().fg(p.fg_dim),
    );
    r.x += prefix_w;
    r.width -= prefix_w;
    let caret = display_width(&f.text[..f.caret.min(f.text.len())]);
    let width = usize::from(r.width);
    let left = if active {
        caret.saturating_sub(width - 1)
    } else {
        0
    };
    if f.text.is_empty() {
        let prompt = if replacement {
            "Replacement text"
        } else {
            "Search text"
        };
        label(frame, r, prompt, Style::default().fg(p.fg_dim));
    } else {
        let (line, scroll) = editor_line(
            f.text,
            None,
            f.selection.clone().filter(|_| active),
            left,
            width,
            Style::default().fg(p.on_accent).bg(p.selection),
        );
        frame.render_widget(
            Paragraph::new(line)
                .style(Style::default().fg(p.fg))
                .scroll((0, scroll)),
            r,
        );
    }
    hits.fields.push((r, replacement, left));
    // Both sides use a real terminal caret. Do not insert a glyph into the input;
    // it shifts every tap target to the right of that glyph.
    if active {
        frame.set_cursor_position((r.x + (caret - left).min(width - 1) as u16, r.y));
    }
}

fn controls(frame: &mut Frame<'_>, r: Rect, s: &Panel<'_>, p: Palette, hits: &mut Geometry) {
    if r.width == 0 {
        return;
    }
    let mut button = |x: u16, text: &str, action: Action, active: bool, command: bool| {
        let w = display_width(text) as u16;
        if x < r.x || x.saturating_add(w) > r.right() {
            return;
        }
        let rect = Rect::new(x, r.y, w, 1);
        label(
            frame,
            rect,
            text,
            Style::default()
                .fg(if active {
                    p.on_accent
                } else if command {
                    p.accent
                } else {
                    p.fg_dim
                })
                .bg(if active { p.accent } else { p.bg }),
        );
        hits.buttons.push((rect, action));
    };
    // Place actions from the right, options from the left. Compact controls never
    // overlap; omitted actions remain available through their normal shortcuts.
    let full = r.width >= if s.replacement.is_some() { 54 } else { 34 };
    let (prev, next) = if full {
        ("↑Prev", "↓Next")
    } else {
        ("↑", "↓")
    };
    let gap = if full { 2 } else { 1 };
    let mut x = r.right();
    for (txt, a) in [
        ("×", Action::Close),
        (next, Action::Next),
        (prev, Action::Previous),
    ] {
        let w = display_width(txt) as u16;
        if x < r.x + w {
            break;
        }
        x -= w;
        button(x, txt, a, false, true);
        x = x.saturating_sub(gap);
    }
    let mut left = r.x + u16::from(full);
    let buttons: [(&str, Action, bool, bool); 5] = [
        (
            if full { " Aa " } else { "Aa" },
            Action::Case,
            s.match_case,
            false,
        ),
        (
            if full { " W " } else { "W" },
            Action::Word,
            s.whole_word,
            false,
        ),
        (
            if full { " .* " } else { ".*" },
            Action::Regex,
            s.regex,
            false,
        ),
        ("Replace", Action::Replace, false, true),
        ("All", Action::ReplaceAll, false, true),
    ];
    for (txt, action, active, command) in buttons {
        if command && s.replacement.is_none() {
            break;
        }
        let w = display_width(txt) as u16;
        if left.saturating_add(w) > x {
            break;
        }
        button(left, txt, action, active, command);
        left += w + 1;
    }
}

/// The viewport and renderer use the same anchored rectangle: navigating a match must
/// not hide it under the panel or move the controls out from under the pointer.
pub(super) fn bounds(area: Rect, replacing: bool) -> Rect {
    let height = area.height.min(if replacing { 5 } else { 4 });
    let width = area.width.min(68);
    Rect::new(
        area.right() - width,
        area.y + u16::from(area.height > height),
        width,
        height,
    )
}

pub(super) fn draw(frame: &mut Frame<'_>, area: Rect, panel: Panel<'_>, p: Palette) -> Geometry {
    if area.is_empty() {
        return Geometry::default();
    }
    let replacing = panel.replacement.is_some();
    let rect = bounds(area, replacing);
    let (width, height) = (rect.width, rect.height);
    let mut hits = Geometry {
        rect,
        ..Default::default()
    };
    frame.render_widget(Clear, rect);
    let inner = if width >= 10 && height >= 3 {
        let block = Block::default()
            .borders(Borders::ALL)
            .title(panel.title)
            .style(Style::default().fg(p.fg).bg(p.bg))
            .border_style(Style::default().fg(if panel.focused { p.accent } else { p.border }));
        let inside = block.inner(rect);
        frame.render_widget(block, rect);
        inside
    } else {
        frame
            .buffer_mut()
            .set_style(rect, Style::default().fg(p.fg).bg(p.bg));
        rect
    };
    if inner.is_empty() {
        return hits;
    }
    let dual = replacing && inner.height >= 2;
    let only_replacement = replacing && !dual && panel.replace_focused;
    if !only_replacement {
        let mut r = row(inner, 0);
        let status = if let Some(err) = panel.error {
            format!("Invalid: {}", err.lines().last().unwrap_or("expression"))
        } else if panel.pending {
            "Searching…".into()
        } else if panel.query.text.is_empty() {
            String::new()
        } else {
            format!(
                "{}/{}{}",
                panel.current.map_or(0, |i| i + 1),
                panel.count,
                if panel.capped { "+" } else { "" }
            )
        };
        let status_w = display_width(&status).min(usize::from(r.width / 2)) as u16;
        if status_w > 0 && r.width >= 8 {
            let at = Rect::new(r.right() - status_w, r.y, status_w, 1);
            label(
                frame,
                at,
                &status,
                Style::default().fg(if panel.error.is_some() {
                    p.warning
                } else {
                    p.fg_dim
                }),
            );
            r.width -= status_w + 1;
        }
        field(
            frame,
            r,
            &panel.query,
            false,
            panel.focused && !panel.replace_focused,
            p,
            &mut hits,
        );
    }
    if let Some(f) = &panel.replacement {
        if dual || only_replacement {
            field(
                frame,
                row(inner, u16::from(dual)),
                f,
                true,
                panel.focused && panel.replace_focused,
                p,
                &mut hits,
            );
        }
    }
    let controls_y = if dual { 2 } else { 1 };
    if inner.height > controls_y {
        controls(frame, row(inner, controls_y), &panel, p, &mut hits);
    }
    hits
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{backend::TestBackend, Terminal};
    fn panel() -> Panel<'static> {
        Panel {
            title: " Find in file ",
            query: Field {
                text: "a中文z",
                caret: 7,
                selection: Some(1..7),
            },
            replacement: None,
            replace_focused: false,
            focused: true,
            match_case: true,
            whole_word: false,
            regex: false,
            error: None,
            pending: false,
            current: Some(0),
            count: 2,
            capped: false,
        }
    }
    #[test]
    fn both_layout_and_hits_follow_real_visible_controls() {
        for (w, h) in [
            (118, 30),
            (74, 15),
            (35, 10),
            (24, 6),
            (15, 4),
            (12, 3),
            (8, 2),
            (4, 1),
        ] {
            for replacing in [false, true] {
                let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
                let mut g = Geometry::default();
                let p = crate::view::workspace_palette();
                t.draw(|fr| {
                    let mut s = panel();
                    if replacing {
                        s.replace_focused = true;
                        s.replacement = Some(Field {
                            text: "value",
                            caret: 3,
                            selection: None,
                        });
                    }
                    g = draw(fr, fr.area(), s, p);
                })
                .unwrap();
                assert_eq!(g.rect.right(), w);
                let mut seen = std::collections::BTreeSet::new();
                for (r, action) in &g.buttons {
                    assert!(g.rect.contains((r.x, r.y).into()));
                    assert!(g.rect.contains((r.right() - 1, r.y).into()));
                    for x in r.x..r.right() {
                        assert!(seen.insert((x, r.y)), "overlap");
                        assert_eq!(g.hit((x, r.y).into()), Some(Hit::Action(*action)));
                    }
                }
                let &(r, f, left) = g
                    .fields
                    .iter()
                    .find(|(_, flag, _)| *flag == replacing)
                    .unwrap();
                assert_eq!(
                    g.hit((r.x, r.y).into()),
                    Some(Hit::Field {
                        replacement: f,
                        cell: left
                    })
                );
                if w >= 35 && h >= 6 {
                    assert!(g.buttons.iter().any(|x| x.1 == Action::Close));
                }
            }
        }
    }
}
