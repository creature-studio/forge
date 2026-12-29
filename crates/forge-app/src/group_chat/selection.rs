use super::image_label::{self, Image};
use super::*;
use std::ops::Range;

struct BodyRow {
    rect: Rect,
    seq: u64,
    bytes: Range<usize>,
    images: Vec<Image>,
}

fn cells(text: &str, src: Range<usize>, image: Option<&Image>) -> u16 {
    image.map_or_else(|| text[src].width(), Image::cells) as u16
}

struct Selected {
    seq: u64,
    bytes: Range<usize>,
    anchor: Option<Range<usize>>,
}

#[derive(Default)]
pub(crate) struct Selection {
    rows: Vec<BodyRow>,
    selected: Option<Selected>,
    pub(crate) copy: Rect,
    pub(crate) quote: Rect,
    pub(crate) notice: Option<&'static str>,
}

impl Selection {
    pub(crate) fn reset_layout(&mut self) {
        self.rows.clear();
        self.copy = Rect::default();
        self.quote = Rect::default();
    }

    pub(crate) fn active(&self) -> bool {
        self.selected.is_some()
    }

    pub(super) fn clear(&mut self) {
        self.selected = None;
        self.notice = None;
    }

    // Keep only visible row geometry. Selection endpoints belong to the
    // original message, so reflow never inserts line breaks into a copy.
    // `images` are the labels drawn in this row; each is one cell-run stop.
    pub(crate) fn register(
        &mut self,
        rect: Rect,
        seq: u64,
        text: &str,
        bytes: Range<usize>,
        images: &[Image],
    ) -> Option<Rect> {
        self.rows.push(BodyRow {
            rect,
            seq,
            bytes: bytes.clone(),
            images: images.to_vec(),
        });
        let selected = self.selected.as_ref().filter(|s| s.seq == seq)?;
        let (mut col, mut from, mut to) = (0u16, None, 0u16);
        for (src, image) in image_label::clusters(text, bytes, images) {
            let width = cells(text, src.clone(), image);
            if src.start < selected.bytes.end && selected.bytes.start < src.end {
                from.get_or_insert(col);
                to = col + width;
            }
            col += width;
        }
        let from = from?;
        (to > from).then(|| Rect::new(rect.x + from, rect.y, to - from, 1))
    }
}

impl BodyRow {
    fn grapheme(&self, text: &str, x: u16) -> Range<usize> {
        let mut col = self.rect.x;
        let mut last = self.bytes.start..self.bytes.start;
        for (src, image) in image_label::clusters(text, self.bytes.clone(), &self.images) {
            col += cells(text, src.clone(), image);
            last = src;
            if x < col {
                break;
            }
        }
        last
    }
}

impl Chat {
    pub(crate) fn select_body(&mut self, p: Position) {
        let Some(row) = self.selection.rows.iter().find(|row| row.rect.contains(p)) else {
            return;
        };
        let Some(msg) = self.messages.iter().find(|m| m.seq == row.seq) else {
            return;
        };
        self.selection.selected = Some(Selected {
            seq: row.seq,
            bytes: 0..msg.text.len(),
            anchor: Some(row.grapheme(&msg.text, p.x)),
        });
    }

    pub(crate) fn drag_body(&mut self, p: Position, release: bool) -> bool {
        let Some(s) = &mut self.selection.selected else {
            return false;
        };
        let Some(anchor) = &s.anchor else {
            return false;
        };
        if let Some(row) = self
            .selection
            .rows
            .iter()
            .filter(|r| r.seq == s.seq)
            .min_by_key(|r| r.rect.y.abs_diff(p.y))
        {
            if let Some(msg) = self.messages.iter().find(|m| m.seq == s.seq) {
                let x = match p.y.cmp(&row.rect.y) {
                    std::cmp::Ordering::Less => 0,
                    std::cmp::Ordering::Greater => u16::MAX,
                    std::cmp::Ordering::Equal => p.x,
                };
                let tip = row.grapheme(&msg.text, x);
                if !release || tip != *anchor {
                    s.bytes = anchor.start.min(tip.start)..anchor.end.max(tip.end);
                }
            }
        }
        if release {
            s.anchor = None;
        }
        true
    }

    pub(crate) fn selected_text(&self) -> Option<&str> {
        let s = self.selection.selected.as_ref()?;
        self.messages
            .iter()
            .find(|m| m.seq == s.seq)?
            .text
            .get(s.bytes.clone())
    }

    pub(super) fn copy_selection(&mut self) {
        let Some(text) = self.selected_text() else {
            return;
        };
        self.selection.notice = Some(match crate::host_clipboard::copy_text(text) {
            crate::host_clipboard::CopyOutcome::Native => "Copied",
            crate::host_clipboard::CopyOutcome::Osc52 => "Copy sent to terminal",
            crate::host_clipboard::CopyOutcome::Unavailable => "Clipboard unavailable",
        });
    }

    pub(crate) fn quote_selection(&mut self) {
        let Some(selected) = self.selection.selected.take() else {
            return;
        };
        if self.quote_id() != Some(selected.seq) {
            self.key = None;
        }
        self.quote = Some((selected.seq, selected.bytes));
        self.selection.clear();
    }

    pub(super) fn clear_quote(&mut self) {
        if self.quote.take().is_some() {
            self.key = None;
        }
        self.remove_quote = Rect::default();
    }

    pub(crate) fn quote_id(&self) -> Option<u64> {
        self.quote.as_ref().map(|(seq, _)| *seq)
    }

    // A paged-out source still has a valid ID. Only the local preview needs its text.
    pub(crate) fn quote_preview(&self) -> Option<(&str, &str)> {
        let (seq, bytes) = self.quote.as_ref()?;
        let msg = self.messages.iter().find(|msg| msg.seq == *seq)?;
        let author = if msg.is_user_message() {
            "You"
        } else {
            &msg.name
        };
        Some((author, msg.text.get(bytes.clone())?))
    }
}
