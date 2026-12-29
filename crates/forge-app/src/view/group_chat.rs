//! Group conversation presentation. Every message is still stored in the
//! existing append-only Group log; folding only changes the visible rows.
use super::*;
use crate::group_chat::image_label::{self, Image};
use crate::group_space::{Entry as Message, Kind};
use ratatui::layout::Alignment;
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

fn row(area: Rect, y: u16) -> Rect {
    Rect::new(area.x, area.y.saturating_add(y), area.width, 1)
}

fn clip(text: &str, width: usize) -> String {
    if text.width() <= width {
        return text.to_owned();
    }
    if width == 0 {
        return String::new();
    }
    let mut out = String::new();
    let mut cells = 0;
    for g in text.graphemes(true) {
        if cells + g.width() >= width {
            break;
        }
        out.push_str(g);
        cells += g.width();
    }
    out.push('…');
    out
}

fn clip_handle(text: &str, width: usize) -> String {
    if text.width() <= width || width < 10 {
        return clip(text, width);
    }
    // Keep the disambiguating suffix visible when a long Agent name wraps.
    let tail_budget = width.min(16) / 2;
    let mut cells = 0;
    let mut pieces = Vec::new();
    for g in text.graphemes(true).rev().take(12) {
        if cells + g.width() > tail_budget {
            break;
        }
        cells += g.width();
        pieces.push(g);
    }
    let tail = pieces.into_iter().rev().collect::<String>();
    let lead = width.saturating_sub(tail.width());
    format!("{}{}", clip(text, lead), tail)
}

/// One wrapped row. `src` is the exact byte range of the message it shows;
/// `marks` are byte ranges of `shown` that stand in for an image path.
struct WrapRow {
    shown: String,
    src: Range<usize>,
    marks: Vec<Range<usize>>,
}

impl WrapRow {
    fn at(start: usize) -> Self {
        Self {
            shown: String::new(),
            src: start..start,
            marks: Vec::new(),
        }
    }
}

// Keep word boundaries when possible, but still wrap unbroken logs, identifiers
// and CJK by grapheme. Never lose the complete body: this is a view projection.
// An image path in `images` is drawn as its short label and is never split.
fn wrap_rows(text: &str, width: usize, images: &[Image]) -> Vec<WrapRow> {
    let width = width.max(1);
    let mut rows = Vec::new();
    let mut base = 0;
    for segment in text.split('\n') {
        let mut row = WrapRow::at(base);
        let mut cells = 0;
        let mut skip_to = base;
        for (i, token) in segment.split_word_bound_indices() {
            let at = base + i;
            if at < skip_to {
                continue;
            }
            if let Some(image) = images.iter().find(|m| m.src.start == at) {
                let label = image.label();
                if cells > 0 && cells + label.len() > width {
                    rows.push(std::mem::replace(&mut row, WrapRow::at(at)));
                    cells = 0;
                }
                row.marks
                    .push(row.shown.len()..row.shown.len() + label.len());
                row.shown.push_str(&label);
                row.src.end = image.src.end;
                cells += label.len();
                skip_to = image.src.end;
                continue;
            }
            let token_width = token.width();
            if token_width <= width && cells > 0 && cells + token_width > width {
                rows.push(std::mem::replace(&mut row, WrapRow::at(at)));
                cells = 0;
            }
            for (gi, g) in token.grapheme_indices(true) {
                let n = g.width();
                if n > width {
                    // A wide grapheme cannot be rendered at width=1.
                    // Its original text remains available in the Group log.
                    continue;
                }
                if cells + n > width && !row.shown.is_empty() {
                    rows.push(std::mem::replace(&mut row, WrapRow::at(at + gi)));
                    cells = 0;
                }
                row.shown.push_str(g);
                row.src.end = at + gi + g.len();
                cells += n;
            }
        }
        rows.push(row);
        base += segment.len() + 1;
    }
    rows
}

fn wrapped(text: &str, width: usize) -> Vec<String> {
    wrap_rows(text, width, &[])
        .into_iter()
        .map(|r| r.shown)
        .collect()
}

fn styled(text: &str, marks: &[Range<usize>], base: Style, accent: Style) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    let mut at = 0;
    for mark in marks {
        if at < mark.start {
            spans.push(Span::styled(text[at..mark.start].to_owned(), base));
        }
        spans.push(Span::styled(text[mark.clone()].to_owned(), accent));
        at = mark.end;
    }
    if at < text.len() || spans.is_empty() {
        spans.push(Span::styled(text[at..].to_owned(), base));
    }
    spans
}

// UTC calendar date without an additional time/locale dependency. Time
// headings stay short; date is rendered once per day instead of on every line.
fn date(ms: u64) -> String {
    let s = ms / 1000;
    let z = (s / 86400).min(2_932_896) as i64 + 719_468;
    let era = z / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    format!(
        "{:04}-{:02}-{:02} · UTC",
        year + i64::from(month <= 2),
        month,
        day
    )
}

fn clock(ms: u64) -> String {
    let s = ms / 1000;
    format!("{:02}:{:02}", s / 3600 % 24, s / 60 % 60)
}

fn reading_column(area: Rect) -> Rect {
    // Use the entire chat pane, with only a small breathing margin.
    // The composer, history and action hitboxes share this geometry.
    let margins = if area.width >= 28 { 4 } else { 2 };
    let width = area.width.saturating_sub(margins);
    Rect::new(
        area.x + area.width.saturating_sub(width) / 2,
        area.y,
        width,
        area.height,
    )
}

struct ChatRow {
    x: u16,
    width: u16,
    content: Line<'static>,
    style: Style,
    action: Option<u64>,
    body: Option<(u64, Range<usize>, Vec<Image>)>,
}

impl ChatRow {
    fn new(x: u16, width: u16, content: Line<'static>, style: Style) -> Self {
        Self {
            x,
            width,
            content,
            style,
            action: None,
            body: None,
        }
    }
}

fn targets(message: &Message, width: usize) -> String {
    if message.to.is_empty() {
        return String::new();
    }
    if message.is_broadcast() {
        return format!("@all · {} members", message.to.len());
    }
    if message.is_user_goal() {
        return format!(
            "To {} member{}",
            message.to.len(),
            if message.to.len() == 1 { "" } else { "s" }
        );
    }
    let mut shown = String::from("To ");
    let mut count = 0usize;
    for (index, target) in message.to.iter().enumerate() {
        let handle = format!("@{}", target.name);
        let sep = if count == 0 { "" } else { ", " };
        let remaining = message.to.len().saturating_sub(index + 1);
        let suffix = if remaining > 0 {
            format!(" +{remaining}")
        } else {
            String::new()
        };
        let candidate_width = shown.width() + sep.width() + handle.width() + suffix.width();
        if count > 0 && candidate_width > width {
            break;
        }
        if count == 0 && candidate_width > width {
            let budget = width.saturating_sub(3 + suffix.width());
            return format!("To {}{suffix}", clip_handle(&handle, budget));
        }
        shown.push_str(sep);
        shown.push_str(&handle);
        count += 1;
    }
    let more = message.to.len().saturating_sub(count);
    if more > 0 {
        shown.push_str(&format!(" +{more}"));
    }
    shown
}

fn message_rows(
    message: &Message,
    column: u16,
    preview: usize,
    expanded: bool,
    p: Palette,
    receipts: Option<&[String]>,
) -> Vec<ChatRow> {
    let normal = Style::default().fg(p.fg).bg(p.bg);
    let dim = normal.fg(p.fg_dim);
    let human = message.is_user_message();
    let goal = message.is_user_goal();
    let card_limit = column;
    if card_limit < 4 {
        return vec![ChatRow::new(
            0,
            column,
            Line::from(clip(&message.text, column as usize)),
            normal,
        )];
    }
    // Leave an extra right-edge margin on normal panes so wide CJK glyphs do
    // not hug or clip against the terminal border when font metrics drift.
    let body_limit = if card_limit >= 24 {
        card_limit.saturating_sub(4)
    } else {
        card_limit.saturating_sub(3)
    } as usize;
    let images = image_label::fit(image_label::images(&message.text), body_limit);
    let body = wrap_rows(&message.text, body_limit, &images);
    let fold_after = if human {
        preview.saturating_mul(2)
    } else {
        preview
    };
    let long = body.len() > fold_after;
    let shown = if long && !expanded {
        fold_after
    } else {
        body.len()
    };
    let label = if human {
        if goal {
            "You · Goal".into()
        } else {
            "You".to_owned()
        }
    } else {
        message.name.clone()
    };
    let relation = if let Some(seq) = message.re {
        if human {
            format!(" · Quote #{seq}")
        } else if message.kind == Kind::Ask {
            format!(" · Ask #{seq}")
        } else {
            format!(" · Reply #{seq}")
        }
    } else if !human && message.kind == Kind::Ask {
        " · Mention".into()
    } else {
        String::new()
    };
    let kind = format!(" · #{}{relation}", message.seq);
    let recipient = targets(message, body_limit);
    let meta = format!("{label}{kind}");
    // An intent is still a normal message. Only its author header carries
    // this quiet metadata marker; body, folding and selections are unchanged.
    let marker = if !human && message.tag.as_deref() == Some("intent") {
        " · Intent"
    } else {
        ""
    };
    let time = clock(message.at);
    let control = if expanded {
        format!("▾ Collapse · {} lines", body.len())
    } else {
        format!("▸ Show all {} lines", body.len())
    };
    // Keep conversational notes compact and right-align the user's notes.
    // Goals and substantial Agent output use the available reading surface;
    // no fixed-width cap forces wide terminals to wrap prematurely.
    let min_width = (meta.width() + marker.width() + time.width() + 5).max(22);
    let content_width = body
        .iter()
        .take(shown)
        .map(|line| line.shown.width() + 3)
        .max()
        .unwrap_or(3)
        .max(if recipient.is_empty() {
            0
        } else {
            recipient.width() + 3
        })
        .max(if long { control.width() + 3 } else { 0 });
    let width = if goal || (!human && body.len() > 1) || long {
        card_limit
    } else {
        min_width.max(content_width).min(card_limit as usize) as u16
    };
    let x = if human {
        column.saturating_sub(width)
    } else {
        0
    };
    let header_color = if human || goal { p.accent } else { p.fg };
    let title_width = (width as usize).saturating_sub(time.width() + 2);
    let title_style = normal.fg(header_color).add_modifier(Modifier::BOLD);
    let (mut spans, title_cells) = if !marker.is_empty() && title_width > marker.width() {
        // Reserve the full marker next to the author, rather than showing
        // a clipped badge in a narrow pane.
        let author = clip(&label, title_width - marker.width());
        let kind = clip(
            &kind,
            title_width.saturating_sub(author.width() + marker.width()),
        );
        let cells = author.width() + marker.width() + kind.width();
        let mut spans = vec![Span::styled(author, title_style), Span::styled(marker, dim)];
        if !kind.is_empty() {
            spans.push(Span::styled(kind, title_style));
        }
        (spans, cells)
    } else {
        let title = clip(&meta, title_width);
        let cells = title.width();
        (vec![Span::styled(title, title_style)], cells)
    };
    let gap = (width as usize).saturating_sub(title_cells + time.width());
    spans.push(Span::raw(" ".repeat(gap)));
    spans.push(Span::styled(time, dim));
    let header = Line::from(spans);
    let mut rows = vec![ChatRow::new(x, width, header, normal)];
    if !recipient.is_empty() {
        rows.push(ChatRow::new(
            x,
            width,
            Line::from(Span::styled(clip(&recipient, width as usize), dim)),
            normal,
        ));
    }
    if let Some(receipts) = receipts {
        // Keep the composer anchored; receipt text is part of the goal card.
        for line in wrapped(&receipts.join(" · "), width.saturating_sub(2) as usize) {
            rows.push(ChatRow::new(
                x,
                width,
                Line::from(Span::styled(line, dim)),
                normal,
            ));
        }
    }
    let card_bg = if goal {
        super::mix_surface(p.bg, p.accent, 23)
    } else if human {
        super::mix_surface(p.bg, p.accent, 18)
    } else {
        super::mix_surface(p.bg, p.surface, 45)
    };
    let body_style = normal.bg(card_bg);
    // Most messages are conversational, not log rows. Reserve a quiet rail
    // for goals and expandable output, leaving ordinary bubbles unruled.
    let rail = if goal || expanded { p.accent } else { p.border };
    let prefix = if goal || long { "▏ " } else { "  " };
    let make_control = || {
        let line = Line::from(vec![
            Span::styled(prefix, body_style.fg(rail)),
            Span::styled(
                clip(&control, width.saturating_sub(3) as usize),
                body_style.fg(p.accent).add_modifier(Modifier::BOLD),
            ),
        ]);
        let mut item = ChatRow::new(x, width, line, body_style);
        item.action = Some(message.seq);
        item
    };
    if long && expanded {
        rows.push(make_control());
    }
    // Use the actual bubble width as the wrapping width as well. The card
    // width is derived from the widest displayed row, so no hidden clipping.
    for line in body.into_iter().take(shown) {
        let mut spans = vec![Span::styled(prefix, body_style.fg(rail))];
        spans.extend(styled(
            &line.shown,
            &line.marks,
            body_style,
            body_style.fg(p.accent),
        ));
        let mut item = ChatRow::new(x, width, Line::from(spans), body_style);
        let row_images = images
            .iter()
            .filter(|m| line.src.start <= m.src.start && m.src.end <= line.src.end)
            .cloned()
            .collect();
        item.body = Some((message.seq, line.src, row_images));
        rows.push(item);
    }
    if long && (!expanded || shown > preview.saturating_mul(2)) {
        rows.push(make_control());
    }
    rows.push(ChatRow::new(0, column, Line::default(), normal));
    rows
}

fn selected_window(count: usize, selected: usize, capacity: usize) -> std::ops::Range<usize> {
    let amount = count.min(capacity.max(1));
    let start = selected
        .saturating_add(1)
        .saturating_sub(amount)
        .min(count.saturating_sub(amount));
    start..start.saturating_add(amount)
}

fn draw_mention_popup(
    frame: &mut Frame<'_>,
    chat: &mut crate::group_chat::Chat,
    column: Rect,
    popup_bottom: u16,
    cursor_col: usize,
    p: Palette,
) {
    chat.mention_hits.clear();
    let Some(popup) = chat.mention_popup() else {
        return;
    };
    let available = popup_bottom.saturating_sub(column.y);
    if available < 3 || column.width < 12 {
        return;
    }
    let width = column.width.min(44);
    let cap = (available.saturating_sub(2) as usize).clamp(1, 6);
    let visible = selected_window(popup.items.len(), popup.selected, cap);
    let content_rows = visible.len().max(1) as u16;
    let height = (content_rows + 2).min(available);
    // Start near the mention being typed, clamped to the reading column.
    let query_cells = (popup.query.width() + 1).min(u16::MAX as usize) as u16;
    let preferred = chat
        .composer
        .x
        .saturating_add(cursor_col as u16)
        .saturating_sub(query_cells);
    let x = preferred.clamp(column.x, column.right().saturating_sub(width));
    let box_area = Rect::new(x, popup_bottom.saturating_sub(height), width, height);
    // Never retain a click target for a fold control covered by the popup.
    chat.message_hits.retain(|(r, _)| {
        r.right() <= box_area.x
            || r.x >= box_area.right()
            || r.bottom() <= box_area.y
            || r.y >= box_area.bottom()
    });
    frame.render_widget(Clear, box_area);
    let normal = Style::default().fg(p.fg).bg(p.surface);
    let title = if popup.query.is_empty() {
        "Mention an Agent".to_owned()
    } else {
        format!("Mention · @{}", popup.query)
    };
    // The popup is an elevated list, not a second framed editor. Use Forge's
    // existing surface and selection palette instead of a heavy border.
    frame.buffer_mut().set_style(box_area, normal);
    let headline = Rect::new(
        box_area.x + 1,
        box_area.y,
        box_area.width.saturating_sub(2),
        1,
    );
    frame.render_widget(
        Paragraph::new(clip(&title, headline.width as usize))
            .style(normal.fg(p.fg).add_modifier(Modifier::BOLD)),
        headline,
    );
    let body = Rect::new(
        box_area.x + 1,
        box_area.y + 1,
        box_area.width.saturating_sub(2),
        box_area.height.saturating_sub(1),
    );
    if body.height == 0 || body.width == 0 {
        return;
    }
    if popup.items.is_empty() {
        frame.render_widget(
            Paragraph::new(" No matching Agent").style(normal.fg(p.fg_dim)),
            row(body, 0),
        );
    } else {
        for (display, item_index) in visible.enumerate().take(body.height as usize) {
            let item = &popup.items[item_index];
            let selected = item_index == popup.selected;
            let entry = row(body, display as u16);
            let style = if selected {
                normal.bg(p.selection).add_modifier(Modifier::BOLD)
            } else {
                normal
            };
            frame.buffer_mut().set_style(entry, style);
            let marker = if selected { "› " } else { "  " };
            let identity = item
                .profile
                .as_deref()
                .and_then(|v| v.rsplit(':').next())
                .unwrap_or("unknown");
            let right = clip(identity, (body.width as usize / 4).min(12));
            let shown = clip_handle(
                &format!("@{}", item.handle),
                (body.width as usize).saturating_sub(right.width() + 3),
            );
            let gap = (body.width as usize)
                .saturating_sub(marker.width() + shown.width() + right.width());
            let candidate = Line::from(vec![
                Span::styled(format!("{marker}{shown}"), style),
                Span::raw(" ".repeat(gap)),
                Span::styled(right, style.fg(p.fg_dim)),
            ]);
            frame.render_widget(Paragraph::new(candidate).style(style), entry);
            chat.mention_hits.push((entry, item.target.id.clone()));
            if selected {
                chat.mark_mention_rendered(Some(item.target.id.clone()));
            }
        }
    }
    if body.height > content_rows {
        let help = if popup.items.len() > cap {
            format!(
                " ↑↓  Enter/Tab   {}/{}",
                popup.selected.saturating_add(1),
                popup.items.len()
            )
        } else {
            " ↑↓  Enter/Tab · Esc".into()
        };
        frame.render_widget(
            Paragraph::new(clip(&help, body.width as usize)).style(normal.fg(p.fg_dim)),
            row(body, body.height - 1),
        );
    }
}

fn draw_quote(
    frame: &mut Frame<'_>,
    area: Rect,
    chat: &mut crate::group_chat::Chat,
    seq: u64,
    p: Palette,
) {
    let base = Style::default().bg(super::mix_surface(p.bg, p.accent, 12));
    let accent = base.fg(p.accent).add_modifier(Modifier::BOLD);
    let close = Rect::new(area.right() - 3, area.y, 3, 1);
    chat.remove_quote = close;
    let room = area.width.saturating_sub(3) as usize;
    let label = if room >= 18 {
        format!("▏ ↪ Quote #{seq}")
    } else {
        format!("▏ #{seq}")
    };
    let mut spans = vec![Span::styled(clip(&label, room), accent)];
    let remaining = room.saturating_sub(label.width());
    if let Some((author, text)) = chat.quote_preview().filter(|_| remaining >= 8) {
        let name = clip(author, (remaining / 3).min(24));
        let excerpt = image_label::flat(text)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let preview = clip(&excerpt, remaining.saturating_sub(name.width() + 6));
        spans.push(Span::styled(
            format!("  {name}"),
            base.fg(p.fg).add_modifier(Modifier::BOLD),
        ));
        spans.push(Span::styled(format!("  · {preview}"), base.fg(p.fg_dim)));
    }
    frame.render_widget(Paragraph::new(Line::from(spans)).style(base), area);
    frame.render_widget(Paragraph::new(" × ").style(accent), close);
}

pub(super) fn draw(frame: &mut Frame<'_>, area: Rect, model: &mut App, p: Palette) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let title = model.group_chat_name().unwrap_or_else(|| "Group".into());
    let (members, member_error) = model.group_chat_members();
    let offline_count = model.group_chat_offline_count();
    let owns_keyboard = model.typing_owner() == input_router::KeyOwner::GroupChat;
    let Some(chat) = model.group_chat_update() else {
        return;
    };
    chat.history = Rect::default();
    chat.composer = Rect::default();
    chat.send = Rect::default();
    chat.goal = Rect::default();
    chat.message_hits.clear();
    chat.selection.reset_layout();
    chat.remove_quote = Rect::default();
    chat.message_anchors.clear();
    chat.mention_hits.clear();
    chat.mark_mention_rendered(None);
    let normal = Style::default().fg(p.fg).bg(p.bg);
    let dim = normal.fg(p.fg_dim);
    frame.buffer_mut().set_style(area, normal);
    let header = row(area, 0);
    let header_style = normal.bg(super::mix_surface(p.bg, p.surface, 40));
    frame.buffer_mut().set_style(header, header_style);
    let member_label = if member_error.is_some() {
        "Members unavailable".to_owned()
    } else if members.is_empty() && offline_count == 0 {
        "No connected Agents".into()
    } else {
        let pending = members.iter().filter(|m| m.rules_pending).count();
        if pending > 0 {
            format!("● {} connected · {pending} rules pending", members.len())
        } else {
            format!("● {} connected", members.len())
        }
    };
    let member_label = if offline_count > 0 {
        format!("{member_label} · {offline_count} offline")
    } else {
        member_label
    };
    let count_width = (member_label.width() + 2).min((area.width / 2) as usize) as u16;
    let title_rect = Rect::new(
        area.x + u16::from(area.width > 1),
        area.y,
        area.width.saturating_sub(count_width + 2),
        1,
    );
    let context_label = "   ·   Group chat";
    let title_limit = if title_rect.width as usize > context_label.width() + 7 {
        title_rect.width as usize - context_label.width()
    } else {
        title_rect.width as usize
    };
    let mut title_spans = vec![Span::styled(
        clip(&title, title_limit),
        header_style.add_modifier(Modifier::BOLD),
    )];
    if title_limit < title_rect.width as usize {
        title_spans.push(Span::styled(context_label, header_style.fg(p.fg_dim)));
    }
    frame.render_widget(
        Paragraph::new(Line::from(title_spans)).style(header_style),
        title_rect,
    );
    let count_rect = Rect::new(
        area.right().saturating_sub(count_width),
        area.y,
        count_width,
        1,
    );
    frame.render_widget(
        Paragraph::new(clip(&member_label, count_width as usize)).style(header_style.fg(
            if member_error.is_some() {
                p.warning
            } else if members.is_empty() {
                p.fg_dim
            } else {
                p.success
            },
        )),
        count_rect,
    );
    if area.height < 8 || area.width < 12 {
        return;
    }
    let column = reading_column(Rect::new(area.x, area.y + 1, area.width, area.height - 1));
    if column.width < 8 {
        return;
    }
    let width = column.width as usize;
    // Reserve an action/status line plus a framed composer; grow it with the
    // actual draft up to six lines, never displacing all of the history.
    let max_draft = if column.height >= 16 {
        ((column.height - 8) / 3).clamp(2, 6) as usize
    } else {
        1
    };
    let text_width = column.width.saturating_sub(4) as usize;
    let input = chat.composer_view(text_width.max(1), max_draft);
    let draft_height = input.lines.len().max(1).min(max_draft) as u16;
    let composer_height = draft_height + 2;
    let action_y = column.height - 1;
    // Anchor the composer to the action bar, independent of history,
    // errors, and other transient status text. Reuse the existing spacer
    // above it as a stable status row; no extra row is taken on scroll.
    let composer_y = action_y.saturating_sub(composer_height);
    let quote_y = composer_y.saturating_sub(1);
    let status_y = quote_y.saturating_sub(u16::from(chat.quote_id().is_some()));
    let history_h = status_y;
    let popup_bottom = column.y + status_y;
    chat.history = Rect::new(area.x, column.y, area.width, history_h);
    let mut rows = Vec::<ChatRow>::new();
    if chat.older {
        rows.push(ChatRow::new(
            0,
            column.width,
            Line::from(Span::styled("↑ Scroll up to load older messages", dim))
                .alignment(Alignment::Center),
            normal,
        ));
    }
    let mut last_date = None;
    let preview = if area.height < 20 { 4 } else { 7 };
    let mut round = None;
    if let Some(start) = chat.messages.iter().rposition(Message::is_user_message) {
        for entry in &chat.messages[start..] {
            crate::group_space::coordination::Round::observe(&mut round, entry);
        }
    }
    let progress = round.map(|r| {
        (
            r.post.seq,
            [chat.round_status(&r, crate::group_space::now_ms())],
        )
    });
    for message in &chat.messages {
        let day = message.at / 86_400_000;
        if last_date != Some(day) {
            rows.push(ChatRow::new(
                0,
                column.width,
                Line::from(Span::styled(date(message.at), dim)).alignment(Alignment::Center),
                normal,
            ));
            rows.push(ChatRow::new(0, column.width, Line::default(), normal));
            last_date = Some(day);
        }
        let anchor = rows.len();
        chat.message_anchors.insert(message.seq, anchor);
        rows.extend(message_rows(
            message,
            column.width,
            preview,
            chat.expanded_messages.contains(&message.seq),
            p,
            progress
                .as_ref()
                .filter(|(seq, _)| *seq == message.seq)
                .map(|(_, labels)| labels.as_slice())
                .or_else(|| {
                    chat.goal_receipts
                        .as_ref()
                        .filter(|(seq, at, _)| *seq == message.seq && *at == message.at)
                        .map(|(_, _, labels)| labels.as_slice())
                }),
        ));
    }
    chat.total_rows = rows.len();
    let bottom = rows.len().saturating_sub(history_h as usize);
    let offset = chat.offset.unwrap_or(bottom).min(bottom);
    if rows.is_empty() && history_h > 0 {
        let center = Rect::new(column.x, column.y + history_h / 2, column.width, 1);
        frame.render_widget(
            Paragraph::new("A shared conversation starts here.")
                .alignment(Alignment::Center)
                .style(dim),
            center,
        );
        if center.y + 1 < column.y + history_h {
            frame.render_widget(
                Paragraph::new("Send a note, mention someone, or share a goal.")
                    .alignment(Alignment::Center)
                    .style(dim),
                Rect::new(center.x, center.y + 1, center.width, 1),
            );
        }
    } else {
        for (display, item) in rows
            .into_iter()
            .skip(offset)
            .take(history_h as usize)
            .enumerate()
        {
            let rect = Rect::new(column.x + item.x, column.y + display as u16, item.width, 1);
            frame.buffer_mut().set_style(rect, item.style);
            let highlight = item.body.as_ref().and_then(|(seq, bytes, images)| {
                let body = Rect::new(rect.x + 2, rect.y, rect.width.saturating_sub(2), 1);
                let message = chat.messages.iter().find(|m| m.seq == *seq)?;
                chat.selection
                    .register(body, *seq, &message.text, bytes.clone(), images)
            });
            frame.render_widget(Paragraph::new(item.content).style(item.style), rect);
            if let Some(selected) = highlight {
                frame
                    .buffer_mut()
                    .set_style(selected, normal.bg(p.accent).fg(p.bg));
            }
            if let Some(seq) = item.action {
                chat.message_hits.push((rect, seq));
            }
        }
    }

    if let Some(seq) = chat.quote_id() {
        draw_quote(frame, row(column, quote_y), chat, seq, p);
    }
    let composer_box = Rect::new(
        column.x,
        column.y + composer_y,
        column.width,
        composer_height,
    );
    let draft_bg = super::mix_surface(p.bg, p.surface, 75);
    let draft_style = normal.bg(draft_bg);
    // One quiet editing surface with a slim focus rail. The clickable text
    // rect stays precise and excludes both padding and rail.
    frame.buffer_mut().set_style(composer_box, draft_style);
    for y in 0..composer_box.height {
        let mark = Rect::new(composer_box.x, composer_box.y + y, 1, 1);
        frame.render_widget(
            Paragraph::new("▏").style(draft_style.fg(if owns_keyboard {
                p.accent
            } else {
                p.border
            })),
            mark,
        );
    }
    chat.composer = Rect::new(
        composer_box.x + 2,
        composer_box.y + 1,
        composer_box.width.saturating_sub(4),
        composer_box.height.saturating_sub(2),
    );
    let display: Vec<_> = if chat.draft.value().is_empty() {
        vec![Line::from(Span::styled(
            "Write a message…   @ to mention",
            dim.bg(draft_bg),
        ))]
    } else {
        input
            .lines
            .iter()
            .zip(&input.marks)
            .map(|(line, marks)| {
                Line::from(styled(line, marks, draft_style, draft_style.fg(p.accent)))
            })
            .collect()
    };
    frame.render_widget(Paragraph::new(display).style(draft_style), chat.composer);
    let status = if let Some(error) = &chat.error {
        error.clone()
    } else if chat.offset.is_some() && offset < bottom {
        format!("Browsing history · ↓ {} rows below · PgDn", bottom - offset)
    } else if chat.offset.is_some() {
        "Browsing history · at latest".into()
    } else if chat.mention_popup().is_some()
        && (popup_bottom.saturating_sub(column.y) < 3 || column.width < 12)
    {
        "Not enough space for mentions · Esc closes".into()
    } else if input.total_rows > draft_height as usize {
        format!(
            "Draft lines {}–{} of {}",
            input.top_row + 1,
            input.top_row + draft_height as usize,
            input.total_rows
        )
    } else {
        String::new()
    };
    if chat.selection.active() {
        let y = column.y + status_y;
        let (copy, quote) = if width >= 28 {
            (" Copy ^C ", " Quote ^R ")
        } else {
            ("Copy", "Quote")
        };
        chat.selection.copy = Rect::new(column.x, y, copy.len() as u16, 1);
        chat.selection.quote = Rect::new(chat.selection.copy.right() + 1, y, quote.len() as u16, 1);
        let button = normal.bg(p.surface).fg(p.accent);
        frame.render_widget(Paragraph::new(copy).style(button), chat.selection.copy);
        frame.render_widget(Paragraph::new(quote).style(button), chat.selection.quote);
        let x = chat.selection.quote.right() + 1;
        frame.render_widget(
            Paragraph::new(chat.selection.notice.unwrap_or("Esc clear")).style(dim),
            Rect::new(x, y, column.right().saturating_sub(x), 1),
        );
    } else if !status.is_empty() {
        frame.render_widget(
            Paragraph::new(clip(&status, width)).style(if chat.error.is_some() {
                dim.fg(p.warning)
            } else {
                dim
            }),
            row(column, status_y),
        );
    }
    let enabled = !chat.draft.value().trim().is_empty();
    let send_style = if enabled {
        normal.bg(p.accent).fg(p.bg).add_modifier(Modifier::BOLD)
    } else {
        dim.bg(p.surface)
    };
    let goal_style = if enabled {
        normal.bg(p.surface)
    } else {
        dim.bg(p.surface)
    };
    let send_width = 8.min(column.width);
    let goal_width = 13.min(column.width.saturating_sub(send_width + 1));
    chat.send = Rect::new(
        column.right().saturating_sub(send_width),
        column.y + action_y,
        send_width,
        1,
    );
    chat.goal = Rect::new(
        chat.send.x.saturating_sub(goal_width + 1),
        column.y + action_y,
        goal_width,
        1,
    );
    let help = Rect::new(
        column.x,
        column.y + action_y,
        chat.goal.x.saturating_sub(column.x),
        1,
    );
    let hint = if help.width >= 38 {
        "@ mention · Shift+Enter newline"
    } else {
        "@ mention · ↵ send"
    };
    frame.render_widget(
        Paragraph::new(clip(hint, help.width as usize)).style(dim),
        help,
    );
    if goal_width > 0 {
        frame.render_widget(Paragraph::new(" Goal to all ").style(goal_style), chat.goal);
    }
    frame.render_widget(Paragraph::new(" Send ").style(send_style), chat.send);

    draw_mention_popup(frame, chat, column, popup_bottom, input.cursor_col, p);
    if owns_keyboard && chat.composer.width > 0 && chat.composer.height > 0 {
        let x = (chat.composer.x + input.cursor_col as u16).min(chat.composer.right() - 1);
        let y = (chat.composer.y + input.cursor_row as u16).min(chat.composer.bottom() - 1);
        frame.set_cursor_position((x, y));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn agent(text: String) -> Message {
        Message {
            seq: 1,
            at: 0,
            from: "agent".into(),
            name: "Atlas".into(),
            kind: Kind::Post,
            to: vec![],
            re: None,
            tag: None,
            refs: vec![],
            key: None,
            wake: false,
            text,
        }
    }
    #[test]
    fn goal_receipts_stay_in_card_and_wrap_at_available_width() {
        let mut m = agent("shared objective".into());
        m.from = "@user".into();
        m.tag = Some("goal".into());
        let p = workspace_palette();
        let labels = vec![
            "Atlas: reminder queued".into(),
            "Nova: cursor hidden".into(),
            "Orion: offline / fetched".into(),
        ];
        let rows = message_rows(&m, 45, 7, false, p, Some(&labels));
        let rendered = rows
            .iter()
            .flat_map(|r| r.content.spans.iter())
            .map(|s| s.content.as_ref())
            .collect::<String>();
        assert!(
            rendered.contains("reminder queued") && rendered.contains("cursor hidden"),
            "{rendered}"
        );
        assert!(rows.iter().all(|r| r.x + r.width <= 45));
    }
    #[test]
    fn intent_marker_is_dim_header_metadata_only() {
        let p = workspace_palette();
        let mut message = agent(
            (0..18)
                .map(|i| format!("工作意向第 {i:02} 行"))
                .collect::<Vec<_>>()
                .join("\n"),
        );
        message.name = "测试成员 Atlas".into();
        message.re = Some(7);
        message.kind = Kind::Reply;
        for width in [24, 52, 172] {
            for expanded in [false, true] {
                message.tag = None;
                let ordinary = message_rows(&message, width, 7, expanded, p, None);
                message.tag = Some("intent".into());
                let tagged = message_rows(&message, width, 7, expanded, p, None);
                assert_eq!(tagged.len(), ordinary.len());
                assert!(!ordinary[0]
                    .content
                    .spans
                    .iter()
                    .any(|span| span.content == " · Intent"));
                let marker = tagged[0]
                    .content
                    .spans
                    .iter()
                    .find(|span| span.content == " · Intent")
                    .expect("marker remains visible at a normal pane width");
                assert_eq!(marker.style.fg, Some(p.fg_dim));
                assert!(!marker.style.add_modifier.contains(Modifier::BOLD));
                for (ordinary, tagged) in ordinary.iter().skip(1).zip(tagged.iter().skip(1)) {
                    assert_eq!(ordinary.content, tagged.content);
                    assert_eq!(ordinary.style, tagged.style);
                    assert_eq!(ordinary.body, tagged.body);
                    assert_eq!(ordinary.action, tagged.action);
                }
                assert!(tagged
                    .iter()
                    .all(|row| row.content.width() <= row.width as usize));
            }
        }
        for width in 8..24 {
            let tagged = message_rows(&message, width, 7, false, p, None);
            assert!(tagged
                .iter()
                .all(|row| row.content.width() <= row.width as usize));
            assert_eq!(
                tagged[0]
                    .content
                    .spans
                    .iter()
                    .filter(|span| span.content == " · Intent")
                    .count(),
                usize::from(width >= 17)
            );
        }
    }

    #[test]
    fn long_agent_output_folds_and_all_rows_reappear_when_expanded() {
        let original = (0..40)
            .map(|i| format!("line {i:02} 你好"))
            .collect::<Vec<_>>()
            .join("\n");
        let m = agent(original.clone());
        let p = workspace_palette();
        let collapsed = message_rows(&m, 108, 7, false, p, None);
        let expanded = message_rows(&m, 108, 7, true, p, None);
        assert!(collapsed.len() < 12);
        assert!(collapsed.iter().any(|row| row.action == Some(m.seq)));
        assert!(expanded.len() > 40);
        assert!(expanded.iter().filter(|r| r.action == Some(m.seq)).count() >= 2);
        assert_eq!(m.text, original);
        for row in collapsed.iter().chain(&expanded) {
            assert!(row.x + row.width <= 108);
        }
    }
    #[test]
    fn history_draws_image_labels_but_selects_and_copies_the_real_path() {
        use crate::group_chat::Chat;
        use ratatui::layout::Position;
        const P: &str = "/tmp/forge-group-images-1000/group-AbC123xyz.png";
        const Q: &str = "/tmp/forge-group-images-1000/group-Zz9.jpg";
        let text = format!("look {P}\n@Atlas {Q} done");
        let mut chat = Chat::default();
        chat.messages.push(agent(text.clone()));
        let rows = message_rows(&chat.messages[0], 30, 7, false, workspace_palette(), None);
        let shown: Vec<String> = rows
            .iter()
            .filter(|r| r.body.is_some())
            .map(|r| {
                r.content.spans[1..]
                    .iter()
                    .map(|s| s.content.as_ref())
                    .collect()
            })
            .collect();
        assert_eq!(shown, ["look [Image #1]", "@Atlas [Image #2] done"]);
        for row in rows.iter().filter(|r| r.body.is_some()) {
            // Labels are accent-coloured; surrounding text and the mention are not.
            let marked: Vec<_> = row.content.spans[1..]
                .iter()
                .filter(|s| s.style.fg == Some(workspace_palette().accent))
                .map(|s| s.content.as_ref())
                .collect();
            assert!(marked.iter().all(|m| m.starts_with("[Image #")));
            assert_eq!(marked.len(), 1);
        }
        for (y, item) in rows.iter().enumerate() {
            if let Some((seq, bytes, images)) = &item.body {
                chat.selection.register(
                    Rect::new(2, y as u16, 27, 1),
                    *seq,
                    &text,
                    bytes.clone(),
                    images,
                );
            }
        }
        // A click on the second label selects the whole message; the copy text
        // is the stored text, never the label.
        chat.select_body(Position::new(2 + 10, 2));
        assert_eq!(chat.selected_text(), Some(text.as_str()));
        assert_eq!(chat.messages[0].text, text);
        // Dragging from the label's last cell back to the first selects its whole path.
        let row = Position::new(2 + 8, 2);
        chat.select_body(row);
        assert!(chat.drag_body(Position::new(2 + 7, 2), true));
        assert_eq!(chat.selected_text(), Some(text.as_str()));
        chat.selection.reset_layout();
        let rows = message_rows(&chat.messages[0], 30, 7, false, workspace_palette(), None);
        let (seq, bytes, images) = rows.iter().filter_map(|r| r.body.clone()).nth(1).unwrap();
        let rect = chat
            .selection
            .register(Rect::new(2, 2, 27, 1), seq, &text, bytes, &images);
        assert_eq!(rect, Some(Rect::new(2, 2, 22, 1)));
    }

    #[test]
    fn image_label_wraps_atomically_and_narrow_widths_keep_the_real_path() {
        const P: &str = "/tmp/forge-group-images-1000/group-AbC123xyz.png";
        let text = format!("abcdefgh {P}");
        let images = image_label::images(&text);
        let rows = wrap_rows(&text, 12, &image_label::fit(images.clone(), 12));
        assert_eq!(
            rows.iter().map(|r| r.shown.as_str()).collect::<Vec<_>>(),
            ["abcdefgh ", "[Image #1]"]
        );
        assert_eq!(&text[rows[1].src.clone()], P);
        let expected_mark = 0..10;
        assert_eq!(rows[1].marks, [expected_mark]);
        // Too narrow for the label: the real path wraps like any other text.
        let narrow = wrap_rows(&text, 6, &image_label::fit(images, 6));
        assert!(narrow.iter().all(|r| r.marks.is_empty()));
        let joined: String = narrow.iter().map(|r| r.shown.as_str()).collect();
        assert_eq!(joined, text);
    }

    #[test]
    fn reading_surface_uses_all_available_width() {
        for width in [12, 24, 60, 92, 120, 180, 240] {
            let area = Rect::new(25, 3, width, 40);
            let column = reading_column(area);
            let margin = if width >= 28 { 2 } else { 1 };
            assert_eq!(column.x, area.x + margin);
            assert_eq!(column.right(), area.right() - margin);
            assert_eq!(column.y, area.y);
            assert_eq!(column.height, area.height);
        }
    }

    #[test]
    fn body_selection_tracks_source_across_wraps_and_quotes_without_sending() {
        use crate::group_chat::Chat;
        use ratatui::layout::Position;
        let mut chat = Chat::default();
        let text = "a中e\u{301}12345678901234567890\n@Atlas";
        chat.messages.push(agent(text.into()));
        let rows = message_rows(&chat.messages[0], 14, 7, false, workspace_palette(), None);
        for (y, item) in rows.iter().enumerate() {
            if let Some((seq, bytes, images)) = &item.body {
                chat.selection.register(
                    Rect::new(2, y as u16, 12, 1),
                    *seq,
                    text,
                    bytes.clone(),
                    images,
                );
            }
        }
        let bottom = Position::new(7, rows.len() as u16 - 2);
        chat.select_body(bottom);
        assert_eq!(chat.selected_text(), Some(text));
        let top = Position::new(4, 1);
        assert!(chat.drag_body(top, false));
        assert!(chat.drag_body(top, true));
        assert_eq!(chat.selected_text(), Some(&text[1..]));
        chat.selection.reset_layout();
        assert_eq!(
            chat.selection
                .register(Rect::new(2, 1, 40, 1), 1, "a中e\u{301}", 0..7, &[]),
            Some(Rect::new(3, 1, 3, 1))
        );
        chat.draft = tui_input::Input::new("draft".into());
        let cursor = chat.draft.cursor();
        chat.quote_selection();
        assert_eq!(chat.draft.value(), "draft");
        assert_eq!(chat.draft.cursor(), cursor);
        assert_eq!(chat.quote_id(), Some(1));
        assert_eq!(chat.quote_preview(), Some(("Atlas", &text[1..])));
        assert!(!chat.selection.active());
        assert_eq!(chat.messages[0].text, text);
    }

    #[test]
    fn wide_output_reflows_but_short_chat_stays_compact() {
        let text = "中文 diagnostic result ".repeat(16);
        let m = agent(text);
        let p = workspace_palette();
        let narrow = message_rows(&m, 52, 7, true, p, None);
        let wide = message_rows(&m, 172, 7, true, p, None);
        assert!(wide.len() < narrow.len());
        assert_eq!(wide[0].width, 172);
        assert_eq!(narrow[0].width, 52);
        for row in &wide {
            assert!(row.x + row.width <= 172);
            assert!(row.content.width() <= row.width as usize);
        }
        let short = message_rows(&agent("OK".into()), 172, 7, false, p, None);
        assert!(short[0].width < 40);
        assert_eq!(short[0].x, 0);
    }

    #[test]
    fn body_wrap_is_bounded_and_preserves_unicode() {
        let input = "你好 世界/long_id_and_words";
        for width in [2, 4, 8, 16] {
            let rows = wrapped(input, width);
            assert!(rows.iter().all(|line| line.width() <= width));
            assert_eq!(rows.concat(), input);
        }
        assert_eq!(wrapped("foo bar baz", 7), vec!["foo bar", " baz"]);
    }
    #[test]
    fn mention_candidate_window_keeps_selected_item_visible() {
        assert_eq!(selected_window(10, 0, 4), 0..4);
        assert_eq!(selected_window(10, 9, 4), 6..10);
        assert_eq!(selected_window(0, 0, 4), 0..0);
    }

    #[test]
    fn headers_show_seq_and_distinguish_ask_from_reply_while_expanding_targets() {
        use crate::group_space::Target;
        let p = workspace_palette();
        let mut ask = agent("please run checks".into());
        ask.seq = 18;
        ask.name = "nova".into();
        ask.kind = Kind::Ask;
        ask.re = Some(17);
        ask.to = vec![
            Target {
                id: "a".into(),
                name: "Nova".into(),
            },
            Target {
                id: "b".into(),
                name: "Atlas".into(),
            },
        ];
        let rows = message_rows(&ask, 60, 7, false, p, None);
        let header: String = rows[0]
            .content
            .spans
            .iter()
            .map(|s| s.content.as_ref())
            .collect();
        assert!(header.contains("nova · #18 · Ask #17"), "{header}");
        let recipient: String = rows[1]
            .content
            .spans
            .iter()
            .map(|s| s.content.as_ref())
            .collect();
        assert_eq!(recipient, "To @Nova, @Atlas");

        // Narrow width folds extra targets cleanly.
        assert_eq!(targets(&ask, 14), "To @Nova +1");

        let mut reply = agent("done".into());
        reply.seq = 20;
        reply.name = "atlas".into();
        reply.kind = Kind::Reply;
        reply.re = Some(18);
        let rows = message_rows(&reply, 60, 7, false, p, None);
        let header: String = rows[0]
            .content
            .spans
            .iter()
            .map(|s| s.content.as_ref())
            .collect();
        assert!(header.contains("atlas · #20 · Reply #18"), "{header}");
    }
}
