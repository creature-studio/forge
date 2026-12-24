//! Human Group chat presentation. The existing Group log owns messages and wake delivery.
use super::*;
use crate::group_space::{Entry as Message, Space, Target};
use ratatui::layout::{Position, Rect};
use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use tui_input::{backend::crossterm::EventHandler, Input, InputRequest};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width_editor::UnicodeWidthStr;

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct ChatKey {
    root: PathBuf,
    group: u64,
    context: u64,
}

#[derive(Default)]
pub(super) struct State {
    selected: Option<ChatKey>,
    chats: HashMap<ChatKey, Chat>,
}

pub(super) struct Chat {
    pub(super) draft: Input,
    pub(super) messages: Vec<Message>,
    pub(super) goal_receipts: Option<(u64, u64, Vec<String>)>,
    pub(super) error: Option<String>,
    pub(super) history: Rect,
    pub(super) composer: Rect,
    pub(super) send: Rect,
    pub(super) goal: Rect,
    pub(super) offset: Option<usize>,
    pub(super) total_rows: usize,
    pub(super) page_len: usize,
    pub(super) older: bool,
    pub(super) expanded_messages: HashSet<u64>,
    pub(super) message_hits: Vec<(Rect, u64)>,
    pub(super) message_anchors: HashMap<u64, usize>,
    pub(super) mention_hits: Vec<(Rect, String)>,
    mention_rendered: Option<String>,
    mention_selected: Option<String>,
    mention_dismissed: Option<usize>,
    selected_mentions: HashMap<String, String>,
    preferred_column: Option<usize>,
    signature: Option<(u64, std::time::SystemTime)>,
    checked: Option<Instant>,
    members_checked: Option<Instant>,
    members: Vec<Member>,
    member_error: Option<String>,
    key: Option<(String, Vec<Target>, bool, String)>,
}
impl Default for Chat {
    fn default() -> Self {
        Self {
            draft: Input::default(),
            messages: vec![],
            goal_receipts: None,
            error: None,
            history: Rect::default(),
            composer: Rect::default(),
            send: Rect::default(),
            goal: Rect::default(),
            offset: None,
            total_rows: 0,
            page_len: 150,
            older: false,
            expanded_messages: HashSet::new(),
            message_hits: vec![],
            message_anchors: HashMap::new(),
            mention_hits: vec![],
            mention_rendered: None,
            mention_selected: None,
            mention_dismissed: None,
            selected_mentions: HashMap::new(),
            preferred_column: None,
            signature: None,
            checked: None,
            members_checked: None,
            members: vec![],
            member_error: None,
            key: None,
        }
    }
}

#[derive(Clone)]
pub(super) struct Member {
    pub(super) target: Target,
    pub(super) handle: String,
    pub(super) profile: Option<String>,
    pub(super) rules_pending: bool,
}

pub(super) struct MentionPopup {
    pub(super) query: String,
    pub(super) items: Vec<Member>,
    pub(super) selected: usize,
}

pub(super) struct ComposerView {
    pub(super) lines: Vec<String>,
    pub(super) cursor_row: usize,
    pub(super) cursor_col: usize,
    pub(super) top_row: usize,
    pub(super) total_rows: usize,
}

#[derive(Clone, Debug)]
struct MentionSpan {
    start: usize,
    end: usize,
    query: String,
}

/// Whitespace/punctuation and CJK prose can introduce a mention; an
/// embedded ASCII local part such as name@example.com is not a mention.
fn mention_boundary(before: Option<char>) -> bool {
    before.is_none_or(|c| c.is_whitespace()
        || matches!(c, '(' | '[' | '{' | '（' | '：' | ':' | ',' | '，' | '。' | '！' | '？' | '、')
        || matches!(c as u32, 0x3040..=0x30ff | 0x3400..=0x4dbf | 0x4e00..=0x9fff | 0xac00..=0xd7af | 0x20000..=0x323af))
}
fn mention_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '-'
}

fn mention_at_cursor(text: &str, cursor: usize) -> Option<MentionSpan> {
    let chars: Vec<_> = text.chars().collect();
    let cursor = cursor.min(chars.len());
    let mut left = cursor;
    while left > 0 && mention_char(chars[left - 1]) {
        left -= 1;
    }
    if left == 0 || chars[left - 1] != '@' {
        return None;
    }
    let start = left - 1;
    if !mention_boundary(start.checked_sub(1).map(|i| chars[i])) {
        return None;
    }
    let mut end = cursor;
    while end < chars.len() && mention_char(chars[end]) {
        end += 1;
    }
    // Do not treat an e-mail domain as a mention.
    if chars.get(end) == Some(&'.') && chars.get(end + 1).is_some_and(|c| c.is_alphanumeric()) {
        return None;
    }
    Some(MentionSpan {
        start,
        end,
        query: chars[left..cursor].iter().collect(),
    })
}

/// A row's stops are Unicode grapheme boundaries in character indices and
/// terminal columns. The same projection drives rendering, vertical cursor
/// movement and mouse hit-testing without consulting a PTY.
struct ComposerRow {
    text: String,
    stops: Vec<(usize, usize)>,
}
impl ComposerRow {
    fn new(start: usize) -> Self {
        Self {
            text: String::new(),
            stops: vec![(start, 0)],
        }
    }
    fn end(&self) -> (usize, usize) {
        *self.stops.last().expect("row has start")
    }
    fn start(&self) -> usize {
        self.stops[0].0
    }
    fn nearest(&self, col: usize) -> usize {
        self.stops
            .iter()
            .min_by_key(|(_, x)| x.abs_diff(col))
            .unwrap()
            .0
    }
}
fn composer_rows(text: &str, width: usize) -> Vec<ComposerRow> {
    let width = width.max(1);
    let mut rows = vec![ComposerRow::new(0)];
    let mut at = 0usize;
    for cluster in text.graphemes(true) {
        let count = cluster.chars().count();
        if cluster == "\n" {
            at += count;
            rows.push(ComposerRow::new(at));
            continue;
        }
        let cells = UnicodeWidthStr::width(cluster);
        let current = rows.last().unwrap();
        if !current.text.is_empty() && current.end().1.saturating_add(cells) > width {
            rows.push(ComposerRow::new(at));
        }
        let row = rows.last_mut().unwrap();
        let col = row.end().1;
        row.text.push_str(cluster);
        at += count;
        row.stops.push((at, col.saturating_add(cells)));
    }
    if rows.last().unwrap().end().1 >= width && !rows.last().unwrap().text.is_empty() {
        rows.push(ComposerRow::new(at));
    }
    rows
}
fn composer_cursor(rows: &[ComposerRow], cursor: usize) -> (usize, usize) {
    let row = rows
        .iter()
        .rposition(|row| row.start() <= cursor)
        .unwrap_or(0);
    let col = rows[row]
        .stops
        .iter()
        .rev()
        .find(|(i, _)| *i <= cursor)
        .map(|(_, x)| *x)
        .unwrap_or(0);
    (row, col)
}
fn grapheme_bounds(text: &str) -> Vec<usize> {
    let mut at = 0usize;
    let mut bounds = vec![0];
    for g in text.graphemes(true) {
        at += g.chars().count();
        bounds.push(at);
    }
    bounds
}

fn signature(key: &ChatKey) -> Option<(u64, std::time::SystemTime)> {
    let path = key
        .root
        .join(".forge")
        .join("contexts")
        .join(key.context.to_string())
        .join("log.jsonl");
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.len(), meta.modified().ok()?))
}

impl Chat {
    fn refresh(&mut self, key: &ChatKey, force: bool) {
        let sig = signature(key);
        if !force && self.checked.is_some() && sig == self.signature {
            return;
        }
        self.checked = Some(Instant::now());
        let outcome = Space::open(&key.root, key.context)
            .and_then(|space| space.tail(self.page_len.saturating_add(1)));
        match outcome {
            Ok(mut messages) => {
                self.older = messages.len() > self.page_len;
                if self.older {
                    messages.remove(0);
                }
                self.messages = messages;
                if self
                    .error
                    .as_deref()
                    .is_some_and(|e| e.starts_with("Could not load chat:"))
                {
                    self.error = None;
                }
                self.signature = sig;
            }
            Err(err) => {
                self.error = Some(format!("Could not load chat: {err}"));
                self.signature = sig;
            }
        }
    }

    fn reset_hit_areas(&mut self) {
        self.history = Rect::default();
        self.composer = Rect::default();
        self.send = Rect::default();
        self.goal = Rect::default();
        self.invalidate_mention_render();
        self.message_hits.clear();
        self.message_anchors.clear();
    }

    fn scroll(&mut self, delta: isize) {
        let bottom = self.total_rows.saturating_sub(self.history.height as usize);
        let start = self.offset.unwrap_or(bottom);
        let next = start.saturating_add_signed(delta).min(bottom);
        self.offset = (next < bottom || delta < 0 && self.older).then_some(next);
        if next == 0 && delta < 0 && self.older {
            self.page_len = self.page_len.saturating_add(150);
            // The newly extended history is anchored at its beginning. The
            // bounded page only grows in response to an explicit scroll.
            self.checked = None;
        }
    }

    fn insert(&mut self, text: &str) {
        let current = self.draft.value().len();
        let mut room = crate::group_space::MAX_TEXT.saturating_sub(current);
        let mut clipped = false;
        for ch in text
            .chars()
            .filter(|c| *c == '\n' || *c == '\t' || !c.is_control())
        {
            let ch = if ch == '\t' { ' ' } else { ch };
            if ch.len_utf8() > room {
                clipped = true;
                break;
            }
            self.draft.handle(InputRequest::InsertChar(ch));
            room -= ch.len_utf8();
        }
        if self.draft.value().len() != current {
            self.text_changed();
        }
        if clipped {
            self.error = Some("Message is at the size limit".into());
        }
    }

    fn text_changed(&mut self) {
        self.key = None;
        self.error = None;
        self.mention_selected = None;
        self.invalidate_mention_render();
        self.preferred_column = None;
        let active = mention_at_cursor(self.draft.value(), self.draft.cursor());
        if active.as_ref().map(|m| m.start) != self.mention_dismissed {
            self.mention_dismissed = None;
        }
        let tokens: Vec<_> = mention_tokens(self.draft.value())
            .into_iter()
            .map(str::to_lowercase)
            .collect();
        self.selected_mentions
            .retain(|token, _| tokens.contains(token));
    }

    fn set_cursor(&mut self, at: usize, vertical: bool) {
        self.draft = Input::new(self.draft.value().to_owned()).with_cursor(at);
        self.mention_selected = None;
        self.invalidate_mention_render();
        let active = mention_at_cursor(self.draft.value(), at);
        if active.as_ref().map(|m| m.start) != self.mention_dismissed {
            self.mention_dismissed = None;
        }
        if !vertical {
            self.preferred_column = None;
        }
    }

    fn replace_range(&mut self, start: usize, end: usize, replacement: &str) -> bool {
        let head: String = self.draft.value().chars().take(start).collect();
        let tail: String = self.draft.value().chars().skip(end).collect();
        let value = format!("{head}{replacement}{tail}");
        if value.len() > crate::group_space::MAX_TEXT {
            self.error = Some("Message is at the size limit".into());
            return false;
        }
        let cursor = start + replacement.chars().count();
        let changed = self.draft.value() != value;
        self.draft = Input::new(value).with_cursor(cursor);
        if changed {
            self.error = None;
            self.text_changed();
        }
        true
    }

    pub(super) fn mention_popup(&self) -> Option<MentionPopup> {
        let span = mention_at_cursor(self.draft.value(), self.draft.cursor())?;
        if self.mention_dismissed == Some(span.start) {
            return None;
        }
        let query = span.query.to_lowercase();
        let items: Vec<_> = self
            .members
            .iter()
            .filter(|m| {
                m.handle.to_lowercase().starts_with(&query)
                    || m.target.name.to_lowercase().contains(&query)
                    || m.profile
                        .as_deref()
                        .is_some_and(|p| p.to_lowercase().starts_with(&query))
            })
            .cloned()
            .collect();
        let selected = self
            .mention_selected
            .as_ref()
            .and_then(|id| items.iter().position(|m| &m.target.id == id))
            .unwrap_or(0);
        Some(MentionPopup {
            query: span.query,
            items,
            selected,
        })
    }

    /// The renderer records only the actual highlighted, visible runtime ID.
    /// A fresh membership snapshot may reorder the list, but it may not
    /// replace this confirmation identity with its first row.
    pub(super) fn mark_mention_rendered(&mut self, selected_id: Option<String>) {
        self.mention_rendered = selected_id.clone();
        if let Some(id) = selected_id {
            self.mention_selected = Some(id);
        }
    }

    fn invalidate_mention_render(&mut self) {
        self.mention_rendered = None;
        self.mention_hits.clear();
    }

    fn choose_relative(&mut self, delta: isize) {
        if let Some(popup) = self.mention_popup() {
            if popup.items.is_empty() {
                return;
            }
            let n = popup.items.len();
            let i = (popup.selected as isize + delta).rem_euclid(n as isize) as usize;
            self.mention_selected = Some(popup.items[i].target.id.clone());
            self.invalidate_mention_render(); // new selection must actually be drawn before accepting
        }
    }

    fn dismiss_mention(&mut self) -> bool {
        if self.mention_popup().is_none() {
            return false;
        }
        self.mention_dismissed =
            mention_at_cursor(self.draft.value(), self.draft.cursor()).map(|s| s.start);
        self.mention_selected = None;
        self.invalidate_mention_render();
        true
    }

    fn accept_mention(&mut self, selected_id: Option<&str>) -> bool {
        let Some(popup) = self.mention_popup() else {
            return false;
        };
        let Some(id) = selected_id else {
            self.error = Some("Choose a visible Agent first".into());
            return true;
        };
        let Some(member) = popup.items.iter().find(|m| m.target.id == id) else {
            self.error =
                Some("Selected Agent is no longer available for this mention; choose again".into());
            self.mention_selected = None;
            self.invalidate_mention_render();
            return true;
        };
        let Some(span) = mention_at_cursor(self.draft.value(), self.draft.cursor()) else {
            return true;
        };
        let token = member.handle.to_lowercase();
        if self
            .selected_mentions
            .get(&token)
            .is_some_and(|old| old != &member.target.id)
        {
            self.error = Some(format!(
                "@{} already refers to a different member. Edit the earlier mention first.",
                member.handle
            ));
            return true;
        }
        let end = if self.draft.value().chars().nth(span.end) == Some(' ') {
            span.end + 1
        } else {
            span.end
        };
        if self.replace_range(span.start, end, &format!("@{} ", member.handle)) {
            self.selected_mentions
                .insert(token, member.target.id.clone());
            self.mention_selected = None;
            self.mention_dismissed = None;
            self.invalidate_mention_render();
        }
        // Confirming a candidate is deliberately not a Send.
        true
    }

    pub(super) fn composer_view(&self, width: usize, max_rows: usize) -> ComposerView {
        let rows = composer_rows(self.draft.value(), width);
        let (row, col) = composer_cursor(&rows, self.draft.cursor());
        let top = row.saturating_sub(max_rows.max(1) - 1);
        ComposerView {
            lines: rows
                .iter()
                .skip(top)
                .take(max_rows.max(1))
                .map(|r| r.text.clone())
                .collect(),
            cursor_row: row - top,
            cursor_col: col.min(width.saturating_sub(1)),
            top_row: top,
            total_rows: rows.len(),
        }
    }

    fn move_vertical(&mut self, delta: isize) {
        let rows = composer_rows(self.draft.value(), self.composer.width.max(1) as usize);
        let (row, col) = composer_cursor(&rows, self.draft.cursor());
        let wanted = *self.preferred_column.get_or_insert(col);
        let next = row.saturating_add_signed(delta).min(rows.len() - 1);
        self.set_cursor(rows[next].nearest(wanted), true);
    }

    fn move_horizontal(&mut self, right: bool) {
        let bounds = grapheme_bounds(self.draft.value());
        let at = self.draft.cursor();
        let next = if right {
            bounds.iter().copied().find(|n| *n > at)
        } else {
            bounds.iter().rev().copied().find(|n| *n < at)
        };
        if let Some(next) = next {
            self.set_cursor(next, false);
        }
    }

    fn erase_grapheme(&mut self, right: bool) {
        let bounds = grapheme_bounds(self.draft.value());
        let at = self.draft.cursor();
        let left = bounds.iter().rev().copied().find(|n| *n < at);
        let next = bounds.iter().copied().find(|n| *n > at);
        let exact = bounds.contains(&at);
        let range = if right {
            next.map(|end| (if exact { at } else { left.unwrap_or(0) }, end))
        } else if exact {
            left.map(|start| (start, at))
        } else {
            left.zip(next)
        };
        if let Some((start, end)) = range {
            self.replace_range(start, end, "");
        }
    }

    fn move_line_edge(&mut self, end: bool) {
        let rows = composer_rows(self.draft.value(), self.composer.width.max(1) as usize);
        let (row, _) = composer_cursor(&rows, self.draft.cursor());
        let at = if end {
            rows[row].end().0
        } else {
            rows[row].start()
        };
        self.set_cursor(at, false);
    }

    fn click_composer(&mut self, p: Position) {
        let width = self.composer.width.max(1) as usize;
        let rows = composer_rows(self.draft.value(), width);
        let view = self.composer_view(width, self.composer.height.max(1) as usize);
        let row = (view.top_row + p.y.saturating_sub(self.composer.y) as usize).min(rows.len() - 1);
        self.mention_dismissed = None;
        self.set_cursor(
            rows[row].nearest(p.x.saturating_sub(self.composer.x) as usize),
            false,
        );
    }

    fn toggle_message(&mut self, id: u64) {
        if !self.expanded_messages.remove(&id) {
            self.expanded_messages.insert(id);
        }
        if let Some(anchor) = self.message_anchors.get(&id) {
            self.offset = Some(*anchor);
        }
    }

    fn prepare_send(
        &mut self,
        text: &str,
        members: &[Member],
        goal: bool,
    ) -> anyhow::Result<(Vec<Target>, String)> {
        if let Some((old, targets, old_goal, key)) = &self.key {
            anyhow::ensure!(
                *old == text && *old_goal == goal,
                "Previous send not confirmed. Retry its original send action or edit the draft."
            );
            // An ambiguous write retries the original immutable request; a
            // member joining, disconnecting or renaming cannot expand it.
            return Ok((targets.clone(), key.clone()));
        }
        let targets = resolve_targets_with_pins(text, members, goal, &self.selected_mentions)?;
        let key = send_key();
        self.key = Some((text.to_owned(), targets.clone(), goal, key.clone()));
        Ok((targets, key))
    }
}

fn handle_base(name: &str) -> String {
    let result: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect();
    if result.is_empty() {
        "agent".into()
    } else {
        result
    }
}

fn distinct_handles(targets: Vec<Target>) -> Vec<Member> {
    let mut members: Vec<_> = targets
        .into_iter()
        .map(|target| Member {
            handle: handle_base(&target.name),
            target,
            profile: None,
            rules_pending: false,
        })
        .collect();
    // Use a stable suffix for aliases which normalize to the same handle.
    // Sending always uses the runtime ID, never an arbitrary ID from text.
    let bases: Vec<_> = members.iter().map(|m| m.handle.to_lowercase()).collect();
    for (i, m) in members.iter_mut().enumerate() {
        if bases.iter().filter(|base| **base == bases[i]).count() > 1 {
            let suffix: String = m
                .target
                .id
                .chars()
                .rev()
                .take(8)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect();
            m.handle = format!("{}-{}", m.handle, suffix);
        }
    }
    members
}

fn mention_tokens(text: &str) -> Vec<&str> {
    let mut tokens = Vec::new();
    for (index, _) in text.match_indices('@') {
        let before = text[..index].chars().next_back();
        if !mention_boundary(before) {
            continue; // e-mail and other embedded @ are ordinary body text.
        }
        let rest = &text[index + 1..];
        let end = rest.find(|c: char| !mention_char(c)).unwrap_or(rest.len());
        let email_domain = rest[end..]
            .strip_prefix('.')
            .is_some_and(|tail| tail.chars().next().is_some_and(char::is_alphanumeric));
        if end > 0 && !email_domain {
            tokens.push(&rest[..end]);
        }
    }
    tokens
}
#[cfg(test)]
fn resolve_targets(text: &str, members: &[Member], goal: bool) -> anyhow::Result<Vec<Target>> {
    resolve_targets_with_pins(text, members, goal, &HashMap::new())
}

fn resolve_targets_with_pins(
    text: &str,
    members: &[Member],
    goal: bool,
    pins: &HashMap<String, String>,
) -> anyhow::Result<Vec<Target>> {
    let mut targets = Vec::new();
    for token in mention_tokens(text) {
        let lookup = token.to_lowercase();
        let matched: Vec<_> = if let Some(id) = pins.get(&lookup) {
            let found: Vec<_> = members.iter().filter(|m| &m.target.id == id).collect();
            anyhow::ensure!(
                found.len() == 1,
                "Selected @{} is no longer live; edit the mention",
                token
            );
            found
        } else {
            members
                .iter()
                .filter(|m| m.handle.to_lowercase() == lookup)
                .collect()
        };
        anyhow::ensure!(
            matched.len() == 1,
            "Unknown or ambiguous @{}. Use @ + Tab or the listed names",
            token
        );
        let target = &matched[0].target;
        if !targets.iter().any(|t: &Target| t.id == target.id) {
            targets.push(target.clone());
        }
    }
    if goal {
        anyhow::ensure!(
            !members.is_empty(),
            "No connected Group Agents to receive a goal"
        );
        targets = members.iter().map(|m| m.target.clone()).collect();
    }
    Ok(targets)
}

static SEND_SEQUENCE: AtomicU64 = AtomicU64::new(1);
fn send_key() -> String {
    format!(
        "human-ui-{}-{}-{}",
        std::process::id(),
        crate::group_space::now_ms(),
        SEND_SEQUENCE.fetch_add(1, Ordering::Relaxed)
    )
}

impl App {
    fn group_chat_key(&self) -> Option<ChatKey> {
        if !self.agent_desktop() {
            return None;
        }
        let selected = self.desktop.group_chat.selected.as_ref()?;
        let root = terminal_sessions::TerminalSessions::root_key(self.files.root());
        if selected.root != root {
            return None;
        }
        let group = self.terminals.group(&root, selected.group)?;
        (group.context_id() == selected.context).then(|| selected.clone())
    }

    pub(super) fn active_group_chat(&self) -> Option<u64> {
        self.group_chat_key().map(|k| k.group)
    }

    pub(super) fn open_group_chat(&mut self, group: u64) {
        let root = terminal_sessions::TerminalSessions::root_key(self.files.root());
        let Some(record) = self.terminals.group(&root, group) else {
            return;
        };
        let key = ChatKey {
            root,
            group,
            context: record.context_id(),
        };
        self.cancel_pointer_capture();
        if let Some(term) = self.terminals.active.as_mut() {
            term.set_focused(false);
            term.set_visible(false);
            term.maximized = false;
        }
        let chat = self
            .desktop
            .group_chat
            .chats
            .entry(key.clone())
            .or_default();
        chat.reset_hit_areas();
        chat.refresh(&key, true);
        chat.members_checked = None;
        self.desktop.group_chat.selected = Some(key);
        self.desktop.agent_reveal_selection = true;
    }

    pub(super) fn park_group_chat_terminal(&mut self) {
        if let Some(term) = self.terminals.active.as_mut() {
            term.set_focused(false);
            term.set_visible(false);
            term.maximized = false;
        }
    }

    pub(super) fn close_group_chat(&mut self) {
        self.desktop.group_chat.selected = None;
    }

    pub(super) fn group_chat_changed(&self) -> bool {
        let Some(key) = self.group_chat_key() else {
            return false;
        };
        let Some(chat) = self.desktop.group_chat.chats.get(&key) else {
            return true;
        };
        chat.checked.is_none()
            || signature(&key) != chat.signature
            || chat
                .members_checked
                .is_none_or(|at| at.elapsed() >= Duration::from_secs(2))
    }

    pub(super) fn group_chat_update(&mut self) -> Option<&mut Chat> {
        let key = self.group_chat_key()?;
        let chat = self.desktop.group_chat.chats.get_mut(&key)?;
        chat.refresh(&key, false);
        Some(chat)
    }

    fn group_chat_mut(&mut self) -> Option<&mut Chat> {
        let key = self.group_chat_key()?;
        self.desktop.group_chat.chats.get_mut(&key)
    }

    pub(super) fn group_chat_offline_count(&self) -> usize {
        let Some(key) = self.group_chat_key() else { return 0; };
        self.terminals.saved_tabs(&key.root).iter().filter(|tab|
            tab.context_binding.id() == Some(key.context) &&
            self.terminals.dormant_kind(&key.root, tab) == terminal_sessions::DormantKind::Offline
        ).count()
    }

    pub(super) fn group_chat_name(&self) -> Option<String> {
        let key = self.group_chat_key()?;
        let selected = self.terminals.group(&key.root, key.group)?;
        let other: Vec<_> = self
            .terminals
            .group_names(&key.root)
            .into_iter()
            .filter(|name| {
                self.terminals
                    .group_id(&key.root, name)
                    .and_then(|id| self.terminals.group(&key.root, id))
                    .is_some_and(|g| g.id != selected.id && g.context_id() == key.context)
            })
            .collect();
        Some(if other.is_empty() {
            selected.name.clone()
        } else {
            format!("{} · Shared context ({})", selected.name, other.join(", "))
        })
    }

    // The shared Group resolver includes detached live runtime sessions and
    // inherited parent/controller relations. Never substitute sidebar labels.
    fn read_group_chat_members(key: &ChatKey) -> anyhow::Result<Vec<Member>> {
        #[cfg(unix)]
        {
            let live = match crate::group_context::live_group_members(&key.root, key.context) {
                Ok(live) => live,
                Err(error) => {
                    // An absent daemon is a confirmed empty registry in the
                    // sidebar, not a communication failure. Do not fabricate
                    // connected targets when there is no process.
                    if embedded_terminal::EmbeddedTerminal::persistent_sessions()
                        .is_ok_and(|sessions| sessions.is_empty()) {
                        return Ok(Vec::new());
                    }
                    return Err(error);
                }
            };
            let profiles: HashMap<_, _> = live
                .iter()
                .map(|m| (m.id.clone(), m.profile.clone()))
                .collect();
            let mut targets: Vec<_> = live
                .into_iter()
                .map(|m| Target {
                    id: m.id,
                    name: m.display_name,
                })
                .collect();
            targets.sort_by(|a, b| {
                a.name
                    .to_lowercase()
                    .cmp(&b.name.to_lowercase())
                    .then(a.id.cmp(&b.id))
            });
            targets.dedup_by(|a, b| a.id == b.id);
            let mut members = distinct_handles(targets);
            let space = crate::group_space::Space::open(&key.root, key.context)?;
            for member in &mut members {
                member.profile = profiles.get(&member.target.id).cloned().flatten();
                // A non-pending record only means configured/attempted, not
                // that an Agent actually read or accepted the rules.
                member.rules_pending = !space.load_wake(&member.target.id).is_ok_and(|s|
                    s.rules_version >= crate::group_context::GROUP_RULES_VERSION);
            }
            Ok(members)
        }
        #[cfg(not(unix))]
        {
            let _ = key;
            anyhow::bail!("Persistent Group members are unavailable on this platform")
        }
    }

    fn cache_members(chat: &mut Chat, result: anyhow::Result<Vec<Member>>) {
        chat.members_checked = Some(Instant::now());
        match result {
            Ok(members) => {
                chat.members = members;
                chat.member_error = None;
            }
            Err(err) => {
                chat.members.clear();
                chat.member_error = Some(format!("{err}"));
            }
        }
    }

    pub(super) fn group_chat_members(&mut self) -> (Vec<Member>, Option<String>) {
        let Some(key) = self.group_chat_key() else {
            return (vec![], None);
        };
        let Some(chat) = self.desktop.group_chat.chats.get_mut(&key) else {
            return (vec![], None);
        };
        if chat
            .members_checked
            .is_none_or(|at| at.elapsed() >= Duration::from_secs(2))
        {
            Self::cache_members(chat, Self::read_group_chat_members(&key));
            chat.goal_receipts = (|| {
                let goal = chat.messages.iter().rev().find(|m| m.is_user_goal())?;
                let space = Space::open(&key.root, key.context).ok()?;
                let labels = goal.to.iter().map(|target| {
                    let live = chat.members.iter().any(|m| m.target.id == target.id);
                    let replied = chat.messages.iter().any(|m| m.from == target.id && m.re == Some(goal.seq));
                    let fetched = space.goal_fetched(&target.id, crate::group_space::GoalIdentity { seq: goal.seq, at: goal.at }).unwrap_or(false);
                    let observation = space.goal_wake_observation(&target.id).ok().flatten()
                        .filter(|o| o.seq == goal.seq && o.at == goal.at);
                    let claim = space.load_wake(&target.id).ok().is_some_and(|s| s.claimed >= goal.seq);
                    let label = if replied { "reply" } else if fetched { "fetched" }
                        else if let Some(o) = observation { o.status.label() }
                        else if claim { "receipt unknown" } else { "pending" };
                    let availability = if chat.member_error.is_some() { "availability unknown / " }
                        else if !live { "not connected / " } else { "" };
                    format!("{}: {availability}{label}", target.name)
                }).collect();
                Some((goal.seq, goal.at, labels))
            })();
        }
        (chat.members.clone(), chat.member_error.clone())
    }

    /// Confirm the last actually rendered keyboard or mouse ID against a
    /// fresh live member snapshot. Never substitute a different candidate.
    fn confirm_group_mention(&mut self, selected_id: Option<String>) {
        let Some(key) = self.group_chat_key() else {
            return;
        };
        let result = Self::read_group_chat_members(&key);
        let Some(chat) = self.desktop.group_chat.chats.get_mut(&key) else {
            return;
        };
        Self::cache_members(chat, result);
        if let Some(err) = &chat.member_error {
            chat.error = Some(format!(
                "Cannot confirm Group members: {err}. Choose again."
            ));
            chat.invalidate_mention_render();
            return;
        }
        chat.accept_mention(selected_id.as_deref());
    }

    pub(super) fn group_chat_send(&mut self, goal: bool) {
        let Some(key) = self.group_chat_key() else {
            return;
        };
        let Some(chat) = self.desktop.group_chat.chats.get_mut(&key) else {
            return;
        };
        let text = chat.draft.value().trim().to_owned();
        if text.is_empty() {
            return;
        }
        // Freeze only after the first explicit send. Fresh addressed sends
        // synchronously resolve real membership. Plain notes work offline.
        if chat.key.is_none() && (goal || !mention_tokens(&text).is_empty()) {
            Self::cache_members(chat, Self::read_group_chat_members(&key));
            if let Some(err) = &chat.member_error {
                chat.error = Some(format!("Cannot confirm Group members: {err}. Draft kept."));
                return;
            }
        }
        let members = chat.members.clone();
        let (targets, request) = match chat.prepare_send(&text, &members, goal) {
            Ok(request) => request,
            Err(err) => {
                chat.error = Some(err.to_string());
                return;
            }
        };
        match Space::open(&key.root, key.context)
            .and_then(|space| space.append_user_message(text, targets, goal, Some(request)))
        {
            Ok(_) => {
                chat.draft.reset();
                chat.key = None;
                chat.mention_selected = None;
                chat.mention_dismissed = None;
                chat.selected_mentions.clear();
                chat.preferred_column = None;
                chat.invalidate_mention_render();
                chat.error = None;
                chat.offset = None;
                chat.refresh(&key, true);
            }
            Err(err) => {
                chat.error = Some(format!(
                    "Message not confirmed: {err}. Draft kept; retry to check the same send."
                ));
            }
        }
    }

    pub(super) fn group_chat_paste(&mut self, text: &str) -> bool {
        let Some(chat) = self.group_chat_mut() else {
            return false;
        };
        chat.insert(text);
        true
    }

    pub(super) fn group_chat_key_input(&mut self, key: KeyEvent) {
        if key.kind == crossterm::event::KeyEventKind::Release {
            return;
        }
        // Popup navigation wins over composer movement/Send, but modified
        // Enter is still a newline and Ctrl+G is the explicit Goal action.
        if key.modifiers == KeyModifiers::NONE
            && matches!(
                key.code,
                KeyCode::Up | KeyCode::Down | KeyCode::Enter | KeyCode::Tab | KeyCode::Esc
            )
        {
            let active = self
                .group_chat_mut()
                .is_some_and(|chat| chat.mention_popup().is_some());
            if active {
                if matches!(key.code, KeyCode::Enter | KeyCode::Tab) {
                    let displayed = self
                        .group_chat_mut()
                        .and_then(|chat| chat.mention_rendered.clone());
                    self.confirm_group_mention(displayed);
                    return;
                }
                let _ = self.group_chat_members();
                if let Some(chat) = self.group_chat_mut() {
                    match key.code {
                        KeyCode::Up => chat.choose_relative(-1),
                        KeyCode::Down => chat.choose_relative(1),
                        KeyCode::Esc => {
                            chat.dismiss_mention();
                        }
                        _ => (),
                    }
                }
                return;
            }
        }
        match (key.code, key.modifiers) {
            (KeyCode::Enter, KeyModifiers::NONE) => {
                self.group_chat_send(false);
                return;
            }
            (KeyCode::Char('g' | 'G'), KeyModifiers::CONTROL) => {
                self.group_chat_send(true);
                return;
            }
            (KeyCode::Esc, KeyModifiers::NONE) => {
                if !self.agent_session_ids().is_empty() {
                    self.close_group_chat();
                    self.select_agent_session();
                }
                return;
            }
            (KeyCode::F(8), KeyModifiers::NONE) => {
                self.switch_desktop(desktop::Desktop::Files);
                return;
            }
            (KeyCode::Char(d @ '1'..='8'), KeyModifiers::ALT) => {
                if let Some(id) = self
                    .agent_session_ids()
                    .get(d as usize - '1' as usize)
                    .copied()
                {
                    self.activate_terminal_tab(id);
                }
                return;
            }
            (KeyCode::Tab, KeyModifiers::NONE) => return,
            _ => {}
        }
        let Some(chat) = self.group_chat_mut() else {
            return;
        };
        match (key.code, key.modifiers) {
            (KeyCode::PageUp, _) => chat.scroll(-(chat.history.height.max(1) as isize)),
            (KeyCode::PageDown, _) => chat.scroll(chat.history.height.max(1) as isize),
            (KeyCode::Home, KeyModifiers::CONTROL) => chat.set_cursor(0, false),
            (KeyCode::End, KeyModifiers::CONTROL) => {
                chat.set_cursor(chat.draft.value().chars().count(), false)
            }
            (KeyCode::Home, KeyModifiers::NONE) => chat.move_line_edge(false),
            (KeyCode::End, KeyModifiers::NONE) => chat.move_line_edge(true),
            (KeyCode::Up, KeyModifiers::NONE) => chat.move_vertical(-1),
            (KeyCode::Down, KeyModifiers::NONE) => chat.move_vertical(1),
            (KeyCode::Left, KeyModifiers::NONE) => chat.move_horizontal(false),
            (KeyCode::Right, KeyModifiers::NONE) => chat.move_horizontal(true),
            (KeyCode::Backspace, KeyModifiers::NONE) => chat.erase_grapheme(false),
            (KeyCode::Delete, KeyModifiers::NONE) => chat.erase_grapheme(true),
            (KeyCode::Enter, KeyModifiers::SHIFT) => chat.insert("\n"),
            (KeyCode::Char('v' | 'V'), mods)
                if mods.contains(KeyModifiers::CONTROL) && !mods.contains(KeyModifiers::ALT) =>
            {
                match arboard::Clipboard::new().and_then(|mut cb| cb.get_text()) {
                    Ok(text) => chat.insert(&text),
                    Err(err) => chat.error = Some(format!("Could not paste clipboard: {err}")),
                }
            }
            (KeyCode::Char(ch), mods)
                if !mods.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                chat.insert(&ch.to_string());
            }
            _ => {
                // Keep existing word movement/edit keys. Text mutation
                // invalidates a retry, cursor motion alone never does.
                let old = chat.draft.clone();
                chat.draft.handle_event(&crossterm::event::Event::Key(key));
                if chat.draft.value().len() > crate::group_space::MAX_TEXT {
                    chat.draft = old;
                    chat.error = Some("Message is at the size limit".into());
                } else if chat.draft.value() != old.value() {
                    chat.text_changed();
                } else if chat.draft.cursor() != old.cursor() {
                    chat.set_cursor(chat.draft.cursor(), false);
                }
            }
        }
        let active = chat.mention_popup().is_some();
        if active {
            let _ = self.group_chat_members();
        }
    }

    pub(super) fn group_chat_mouse(&mut self, mouse: MouseEvent) -> bool {
        let Some(chat) = self.group_chat_mut() else {
            return false;
        };
        let p = Position::new(mouse.column, mouse.row);
        let send = chat.send.contains(p);
        let goal = chat.goal.contains(p);
        if chat.mention_popup().is_some() {
            if let Some(id) = chat
                .mention_hits
                .iter()
                .find(|(rect, _)| rect.contains(p))
                .map(|(_, id)| id.clone())
            {
                if mouse.kind == MouseEventKind::Down(MouseButton::Left) {
                    self.confirm_group_mention(Some(id));
                }
                return true;
            }
        }
        if chat.history.contains(p) {
            match mouse.kind {
                MouseEventKind::ScrollUp => chat.scroll(-3),
                MouseEventKind::ScrollDown => chat.scroll(3),
                MouseEventKind::Down(MouseButton::Left) => {
                    chat.dismiss_mention();
                    if let Some(id) = chat
                        .message_hits
                        .iter()
                        .find(|(rect, _)| rect.contains(p))
                        .map(|(_, id)| *id)
                    {
                        chat.toggle_message(id);
                    }
                }
                _ => {}
            }
            return true;
        }
        if send || goal {
            if mouse.kind == MouseEventKind::Down(MouseButton::Left) {
                self.group_chat_send(goal);
            }
            return true;
        }
        if chat.composer.contains(p) {
            if mouse.kind == MouseEventKind::Down(MouseButton::Left) {
                chat.click_composer(p);
            }
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn background_terminal_install_does_not_steal_group_draft() {
        let dir = tempfile::tempdir().unwrap();
        let root = terminal_sessions::TerminalSessions::root_key(dir.path());
        let mut app = create_workspace_at(ColorMode::Ansi16, root.clone());
        app.workspace_storage = None;
        app.switch_desktop(desktop::Desktop::Agent);
        assert!(app.create_agent_group("Test"));
        let group = app.terminals.group_id(&root, "Test").unwrap();
        app.open_group_chat(group);
        assert!(app.handle_paste("half"));
        let mut arrival =
            embedded_terminal::EmbeddedTerminal::start(&root, 80, 12, app.terminal_notify.clone())
                .unwrap();
        arrival.assign_workspace(root.clone());
        let id = arrival.id;
        app.terminals.install(arrival);
        app.reconcile_terminal_focus();
        assert_eq!(app.active_group_chat(), Some(group));
        assert_eq!(app.typing_owner(), input_router::KeyOwner::GroupChat);
        assert!(app.handle_paste(" finished"));
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        let messages = Space::open(&root, group).unwrap().all().unwrap();
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].text, "half finished");
        let term = app.terminals.get(id).unwrap();
        assert!(!term.is_visible() && !term.is_focused());
        app.activate_terminal_tab(id);
        assert!(app.active_group_chat().is_none());
        assert_eq!(app.typing_owner(), input_router::KeyOwner::Terminal);
    }

    #[test]
    fn unconfirmed_send_freezes_targets_and_key_until_text_changes() {
        let mut chat = Chat::default();
        chat.draft = Input::new("goal".into());
        let old = distinct_handles(vec![Target {
            id: "a".into(),
            name: "Alice".into(),
        }]);
        let changed = distinct_handles(vec![Target {
            id: "b".into(),
            name: "Bob".into(),
        }]);
        let first = chat.prepare_send("goal", &old, true).unwrap();
        assert_eq!(first, chat.prepare_send("goal", &changed, true).unwrap());
        chat.insert("");
        chat.insert("\u{1b}");
        assert_eq!(first, chat.prepare_send("goal", &changed, true).unwrap());
        assert!(chat.prepare_send("goal", &changed, false).is_err());
        chat.insert(" now");
        let second = chat.prepare_send("goal now", &changed, true).unwrap();
        assert_eq!(second.0[0].id, "b");
        assert_ne!(first.1, second.1);
    }
    #[test]
    fn mentions_resolve_by_unique_names_not_email_or_substrings() {
        let members = distinct_handles(vec![
            Target {
                id: "droid-one".into(),
                name: "Droid".into(),
            },
            Target {
                id: "droid-two".into(),
                name: "Droid".into(),
            },
            Target {
                id: "codex".into(),
                name: "Codex".into(),
            },
        ]);
        assert_ne!(members[0].handle, members[1].handle);
        assert!(resolve_targets("example@codex.com", &members, false)
            .unwrap()
            .is_empty());
        assert!(resolve_targets("@Droid look", &members, false).is_err());
        assert_eq!(
            resolve_targets("@codex, @Codex test", &members, false).unwrap()[0].id,
            "codex"
        );
        assert_eq!(resolve_targets("goal", &members, true).unwrap().len(), 3);
    }
    #[test]
    fn mention_popup_filters_selects_and_keeps_identity_across_rename() {
        let mut chat = Chat::default();
        chat.members = distinct_handles(vec![
            Target {
                id: "a".into(),
                name: "Codex".into(),
            },
            Target {
                id: "b".into(),
                name: "Droid".into(),
            },
        ]);
        chat.insert("请@");
        let popup = chat.mention_popup().unwrap();
        assert_eq!(popup.query, "");
        assert_eq!(popup.items.len(), 2);
        chat.choose_relative(1);
        assert_eq!(chat.mention_popup().unwrap().selected, 1);
        chat.mark_mention_rendered(Some("b".into()));
        let displayed = chat.mention_rendered.clone();
        assert!(chat.accept_mention(displayed.as_deref()));
        assert_eq!(chat.draft.value(), "请@Droid ");
        assert!(chat.mention_popup().is_none());
        chat.insert("检查");
        // The chosen handle is pinned to b even if a later member adopts it.
        chat.members = distinct_handles(vec![
            Target {
                id: "b".into(),
                name: "Renamed".into(),
            },
            Target {
                id: "new".into(),
                name: "Droid".into(),
            },
        ]);
        let text = chat.draft.value().to_owned();
        let members = chat.members.clone();
        let (targets, _) = chat.prepare_send(&text, &members, false).unwrap();
        assert_eq!(targets[0].id, "b");
        chat.key = None; // simulate a fresh, not-yet-sent draft
        chat.members.retain(|m| m.target.id != "b");
        assert!(chat
            .prepare_send(&text, &chat.members.clone(), false)
            .is_err());
        assert!(mention_tokens("name@example.com 中文@host.com").is_empty());
        assert_eq!(mention_tokens("请@Codex 处理"), ["Codex"]);
    }

    #[test]
    fn popup_esc_filters_and_completes_token_at_cursor_without_sending() {
        let mut chat = Chat::default();
        chat.members = distinct_handles(vec![
            Target {
                id: "a".into(),
                name: "Codex".into(),
            },
            Target {
                id: "b".into(),
                name: "Droid".into(),
            },
        ]);
        chat.insert("前@Dr");
        assert_eq!(chat.mention_popup().unwrap().items[0].target.id, "b");
        assert!(chat.dismiss_mention());
        assert!(chat.mention_popup().is_none());
        chat.insert("o");
        assert!(
            chat.mention_popup().is_none(),
            "dismissal persists for this token"
        );
        chat.insert(" ");
        chat.insert("@CoX suffix");
        chat.set_cursor("前@Dro @Co".chars().count(), false);
        assert_eq!(chat.mention_popup().unwrap().query, "Co");
        chat.mark_mention_rendered(Some("a".into()));
        assert!(chat.accept_mention(Some("a")));
        assert_eq!(chat.draft.value(), "前@Dro @Codex suffix");
        assert!(chat.key.is_none(), "completion does not send");
        assert!(chat.mention_popup().is_none());
        chat.draft = Input::new("email@example.com".into());
        assert!(chat.mention_popup().is_none());
    }

    #[test]
    fn multiline_composer_maps_unicode_graphemes_and_mouse_to_char_positions() {
        let mut chat = Chat::default();
        chat.composer = Rect::new(10, 20, 4, 2);
        chat.insert("A界B\n中e\u{301}");
        let view = chat.composer_view(4, 2);
        assert_eq!(view.lines, ["A界B", "中e\u{301}"]);
        assert_eq!(
            (view.cursor_row, view.cursor_col, view.total_rows),
            (1, 3, 2)
        );
        chat.click_composer(Position::new(12, 21));
        assert_eq!(chat.draft.cursor(), "A界B\n中".chars().count());
        chat.erase_grapheme(true);
        assert_eq!(chat.draft.value(), "A界B\n中");
        chat.insert("👩‍💻");
        chat.move_horizontal(false);
        assert_eq!(chat.draft.cursor(), "A界B\n中".chars().count());
        chat.move_horizontal(true);
        chat.erase_grapheme(false);
        assert_eq!(chat.draft.value(), "A界B\n中");
        chat.move_vertical(-1);
        assert_eq!(chat.draft.cursor(), "A".chars().count());
        chat.move_vertical(1);
        assert_eq!(chat.draft.cursor(), "A界B\n中".chars().count());
        chat.insert("字");
        assert_eq!(chat.draft.value(), "A界B\n中字");
        let wrapped = chat.composer_view(4, 2);
        assert!(wrapped.cursor_row < 2 && wrapped.cursor_col < 4);
    }

    #[test]
    fn history_toggle_anchors_to_message_without_changing_draft() {
        let mut chat = Chat::default();
        chat.insert("draft");
        chat.message_anchors.insert(7, 5);
        chat.toggle_message(7);
        assert!(chat.expanded_messages.contains(&7));
        assert_eq!(chat.offset, Some(5));
        chat.toggle_message(7);
        assert!(!chat.expanded_messages.contains(&7));
        assert_eq!(chat.offset, Some(5));
        assert_eq!(chat.draft.value(), "draft");
    }
    #[test]
    fn rendered_candidate_identity_survives_reorder_and_cannot_fall_back_after_exit() {
        let mut chat = Chat::default();
        let target = |id: &str, name: &str| Target {
            id: id.into(),
            name: name.into(),
        };
        chat.members = distinct_handles(vec![target("a", "Atlas"), target("b", "Boreal")]);
        chat.insert("@");
        let first = chat.mention_popup().unwrap();
        assert_eq!(first.items[first.selected].target.id, "a");
        // An actual frame highlighted Atlas. Another member joins and sorts first.
        chat.mark_mention_rendered(Some("a".into()));
        let clicked = (Rect::new(2, 3, 10, 1), "a".to_owned());
        chat.mention_hits.push(clicked.clone());
        chat.members = distinct_handles(vec![
            target("new", "Aardvark"),
            target("b", "Boreal"),
            target("a", "Atlas"),
        ]);
        let refreshed = chat.mention_popup().unwrap();
        assert_eq!(refreshed.items[refreshed.selected].target.id, "a");
        assert_eq!(chat.mention_hits[0].1, "a");
        let displayed = chat.mention_rendered.clone();
        assert!(chat.accept_mention(displayed.as_deref()));
        assert_eq!(chat.draft.value(), "@Atlas ");
        assert_eq!(
            chat.selected_mentions.get("atlas").map(String::as_str),
            Some("a")
        );

        let mut chat = Chat::default();
        chat.members = distinct_handles(vec![target("a", "Atlas"), target("b", "Boreal")]);
        chat.insert("@");
        chat.mark_mention_rendered(Some("a".into()));
        chat.mention_hits.push(clicked);
        // Either a keyboard confirmation or click on the old physical row
        // must fail after Atlas left, rather than selecting Boreal.
        let rendered = chat.mention_rendered.clone();
        chat.members = distinct_handles(vec![target("b", "Boreal")]);
        let hit = chat.mention_hits[0].1.clone();
        assert!(chat.accept_mention(rendered.as_deref()));
        assert_eq!(chat.draft.value(), "@");
        assert!(chat
            .error
            .as_deref()
            .unwrap()
            .contains("no longer available"));
        assert!(chat.accept_mention(Some(&hit)));
        assert_eq!(chat.draft.value(), "@");
        assert!(chat.accept_mention(None));
        assert_eq!(chat.draft.value(), "@");
        chat.mark_mention_rendered(Some("b".into()));
        assert!(chat.accept_mention(Some("b")));
        assert_eq!(chat.draft.value(), "@Boreal ");
    }
}
