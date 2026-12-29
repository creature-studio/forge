//! In-place multiline text editor. File I/O stays on the job scheduler.
use super::*;
use forge_fs::text::{self, TextDocument};
use ratatui::{
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph},
    Frame,
};
use std::sync::OnceLock;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width_editor::{UnicodeWidthChar, UnicodeWidthStr};

#[derive(Default)]
pub(super) struct EditingState {
    pub view: Option<TextEditor>,
    pending_load: Option<JobHandle<Result<TextEditor>>>,
    loading_path: Option<PathBuf>,
    parked: Vec<TextEditor>,
    search_jump: Option<(PathBuf, usize, usize)>, // 1-based line, byte column
    next_untitled: u64,
    closing_tab: Option<PathBuf>,
    return_focus: Option<PaneFocus>,
    terminal_config: bool,
    pub(super) in_preview: bool,
    pub(super) direct: bool,
    inline_preview_tab: Rect,
    inline_code_tab: Rect,
    return_markdown_code: Option<bool>,
    save_as: Option<String>,
    clipboard: String,
    clipboard_line: bool,
    system_clipboard: Option<arboard::Clipboard>,
}

/// A successful save is an editor-owned result. The workbench decides
/// whether to refresh workspace data or reload the terminal configuration.
struct EditorSaved {
    previous_path: PathBuf,
    path: PathBuf,
    terminal_config: bool,
    close: bool,
}

impl EditingState {
    pub(super) fn copy_field_text(&mut self, value: String) {
        write_editor_clipboard(&mut self.system_clipboard, &value);
        self.clipboard = value;
        self.clipboard_line = false;
    }

    pub(super) fn paste_field_text(&mut self) -> String {
        read_editor_clipboard(&mut self.system_clipboard).unwrap_or_else(|| self.clipboard.clone())
    }

    pub(super) fn workspace_search_overlays(&self, root: &Path) -> HashMap<PathBuf, String> {
        self.view
            .iter()
            .chain(&self.parked)
            .filter(|v| v.document.path.starts_with(root) && v.dirty())
            .map(|v| (v.document.path.clone(), v.value()))
            .collect()
    }

    fn apply_search_jump(&mut self) {
        let Some((path, line, byte)) = self.search_jump.as_ref() else {
            return;
        };
        let Some(view) = self.view.as_mut() else {
            return;
        };
        if &view.document.path != path {
            return;
        }
        let row = line
            .saturating_sub(1)
            .min(view.lines.len().saturating_sub(1));
        let text = &view.lines[row];
        // A clean file can change after scanning. Even then use a legal
        // grapheme boundary, never cut a codepoint or an emoji in half.
        let mut col = (*byte).min(text.len());
        while !text.is_char_boundary(col) {
            col -= 1;
        }
        view.row = row;
        view.col = grapheme_floor(text, col);
        view.preferred_col = None;
        view.anchor = None;
        view.follow_cursor = true;
        view.typing_run = None;
        view.top = row.saturating_sub(3);
        self.search_jump = None;
    }

    pub(super) fn refresh_if_affected(
        &mut self,
        jobs: &JobScheduler,
        root: &Path,
        affected: impl FnOnce(&Path) -> bool,
    ) {
        if let Some(view) = &mut self.view {
            let path = &view.document.path;
            if !view.config_document && path.starts_with(root) && affected(path) {
                view.revalidate_clean(jobs, root.to_owned());
            }
        }
    }

    fn poll_load(&mut self) -> Option<Result<(), String>> {
        if let Some(view) = &mut self.view {
            view.syntax_cache.poll();
            view.poll_disk_check();
        }
        let result = self.pending_load.as_mut()?.try_join()?;
        self.pending_load = None;
        self.loading_path = None;
        Some(match result {
            Ok(Ok(view)) => {
                self.view = Some(view);
                self.apply_search_jump();
                Ok(())
            }
            Ok(Err(error)) => Err(error.to_string()),
            Err(error) => Err(error.to_string()),
        })
    }

    // A save belongs to its document, not to whichever tab has focus when
    // disk I/O completes. Parked documents continue to receive their receipts.
    fn poll_save(&mut self, jobs: &JobScheduler) -> Option<Result<EditorSaved, String>> {
        self.view
            .iter_mut()
            .chain(self.parked.iter_mut())
            .find_map(|view| view.poll_save(jobs))
    }

    pub fn active(&self) -> bool {
        self.view.is_some() || self.pending_load.is_some()
    }
    pub fn saving(&self) -> bool {
        self.active_saving() || self.parked.iter().any(|v| v.pending_save.is_some())
    }
    pub fn active_saving(&self) -> bool {
        self.view.as_ref().is_some_and(|v| v.pending_save.is_some())
    }
    pub fn exit_confirmation(&self) -> bool {
        self.save_as.is_some() || self.view.as_ref().is_some_and(|v| v.confirm_close)
    }
    pub fn has_selection(&self) -> bool {
        self.view.as_ref().is_some_and(|v| v.selection().is_some())
    }
}

/// Bounded syntax cache: cursor and selection changes do not reparse code.
/// A small lookbehind preserves common multi-line scopes while scrolling.
#[derive(Default)]
struct EditorSyntaxCache {
    start: usize,
    top: usize,
    source: Vec<String>,
    path: String,
    theme: Option<forge_theme::Theme>,
    colored: Vec<Line<'static>>,
    revision: u64,
    colored_revision: u64,
    pending: Option<JobHandle<SyntaxJobResult>>,
}

type SyntaxJobResult = Result<(u64, Vec<Line<'static>>)>;

impl EditorSyntaxCache {
    fn poll(&mut self) {
        if let Some(result) = self.pending.as_mut().and_then(JobHandle::try_join) {
            self.pending = None;
            match result {
                Ok(Ok((revision, colored))) if revision == self.revision => {
                    self.colored = colored;
                    self.colored_revision = revision;
                }
                Ok(Ok(_)) => {} // Superseded source or viewport; keep existing colors.
                _ => self.colored_revision = self.revision,
            }
        }
    }

    fn visible<'a>(
        &'a mut self,
        jobs: &JobScheduler,
        theme: &forge_theme::Theme,
        path: &str,
        lines: &[String],
        top: usize,
        end: usize,
    ) -> &'a [Line<'static>] {
        self.poll();
        let start = top.saturating_sub(48);
        // Very long lines remain editable, but do not run language parsers
        // over them (including the Rust and Markdown fallback highlighters).
        let source = || {
            lines[start..end].iter().map(|line| {
                if line.len() > 16 * 1024 {
                    ""
                } else {
                    line.as_str()
                }
            })
        };
        if self.start != start
            || self.top != top
            || self.path != path
            || self.theme.as_ref() != Some(theme)
            || !self.source.iter().map(String::as_str).eq(source())
        {
            self.revision = self.revision.wrapping_add(1);
            // Reuse existing colors while the latest source is parsed. Text
            // always comes from the live document, never from these spans.
            if self.theme.as_ref() != Some(theme) || self.path != path {
                self.colored = vec![Line::default(); end - top];
            } else if self.top != top || self.colored.len() != end - top {
                self.colored = (top..end)
                    .map(|row| {
                        row.checked_sub(self.top)
                            .and_then(|index| self.colored.get(index))
                            .cloned()
                            .unwrap_or_default()
                    })
                    .collect();
            }
            self.start = start;
            self.top = top;
            self.path = path.to_owned();
            self.theme = Some(theme.clone());
            self.source = source().map(str::to_owned).collect();
            if matches!(
                forge_ui::TextLang::from_name(path),
                forge_ui::TextLang::Plain
            ) {
                jobs.cancel_key("editor:syntax");
                self.pending = None;
                self.colored.clear();
                self.colored.resize_with(end - top, Line::default);
                self.colored_revision = self.revision;
            }
        }
        // At most one parse is in flight. New keys only update the desired
        // revision, avoiding cancellation notifications and extra UI frames
        // for every key in a burst. The next parse uses the latest source.
        if self.pending.is_none() && self.colored_revision != self.revision {
            let source = self.source.clone();
            let theme = theme.clone();
            let path = path.to_owned();
            let revision = self.revision;
            self.pending =
                Some(
                    jobs.spawn(JobPriority::Low, Some("editor:syntax".into()), async move {
                        tokio::time::sleep(Duration::from_millis(16)).await;
                        Ok(tokio::task::spawn_blocking(move || {
                            let colored = forge_ui::highlight_code_lines(&theme, &path, &source)
                                .into_iter()
                                .skip(top - start)
                                .collect();
                            (revision, colored)
                        })
                        .await?)
                    }),
                );
        }
        &self.colored
    }
}

#[derive(Clone)]
struct Snapshot {
    // Only retain the replaced lines, plus the size of the unchanged suffix.
    // Typing in a large document must not copy the entire file for undo.
    lines: Vec<String>,
    start: usize,
    after: usize,
    row: usize,
    col: usize,
    anchor: Option<(usize, usize)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ConflictBlock {
    start: usize,
    base: Option<usize>,
    separator: usize,
    end: usize,
}

// Complete non-nested Git markers, including diff3/zdiff3.
fn conflict_blocks(lines: &[String]) -> Vec<ConflictBlock> {
    fn marker(line: &str, ch: u8) -> Option<usize> {
        let n = line.bytes().take_while(|&b| b == ch).count();
        (n >= 7 && (line.len() == n || line.as_bytes()[n] == b' ')).then_some(n)
    }
    let mut blocks = Vec::new();
    let mut pending: Option<(usize, usize, Option<usize>, Option<usize>)> = None;
    for (i, line) in lines.iter().enumerate() {
        if let Some(width) = marker(line, b'<') {
            if pending.is_some() {
                return Vec::new();
            }
            pending = Some((i, width, None, None));
        } else if let Some((start, width, base, sep)) = pending.as_mut() {
            if marker(line, b'|') == Some(*width) && base.is_none() && sep.is_none() {
                *base = Some(i);
            } else if line.len() == *width && marker(line, b'=') == Some(*width) && sep.is_none() {
                *sep = Some(i);
            } else if marker(line, b'>') == Some(*width) {
                let Some(separator) = *sep else {
                    return Vec::new();
                };
                blocks.push(ConflictBlock {
                    start: *start,
                    base: *base,
                    separator,
                    end: i,
                });
                pending = None;
            } else if b"|=>".iter().any(|&ch| marker(line, ch) == Some(*width)) {
                return Vec::new();
            }
        }
    }
    if pending.is_some() {
        Vec::new()
    } else {
        blocks
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ConflictAction {
    Previous,
    Next,
    Current,
    Incoming,
    Both,
    Base,
}

type FindOrigin = (usize, usize, Option<(usize, usize)>, usize, usize);

/// Local to a single editor buffer. Text edits remain owned by TextEditor.
#[derive(Default)]
struct EditorFind {
    open: bool,
    replacing: bool,
    replace_field: bool,
    query: String,
    replacement: String,
    match_case: bool,
    whole_word: bool,
    regex: bool,
    error: Option<String>,
    capped: bool,
    origin: Option<FindOrigin>,
    query_cursor: FindCursor,
    replacement_cursor: FindCursor,
    bar: crate::find_bar::Geometry,
    // Actual UTF-8 byte ranges in the current source line. The expression's
    // length is unrelated to the length of a regular expression match.
    matches: Vec<(usize, usize, usize)>,
    current: Option<usize>,
}

/// A second explicit save during I/O replaces only the next requested
/// snapshot. Edits made after that keystroke are *not* implicitly saved.
struct SaveIntent {
    value: String,
    revision: u64,
    close: bool,
    destination: Option<(PathBuf, PathBuf)>,
}

struct BufferSave {
    job: JobHandle<Result<TextDocument>>,
    revision: u64,
    close: bool,
    queued: Option<SaveIntent>,
}

#[derive(Default)]
struct FindCursor {
    caret: usize,
    anchor: Option<usize>,
}

impl FindCursor {
    fn selection(&self) -> Option<std::ops::Range<usize>> {
        let a = self.anchor?;
        (a != self.caret).then_some(a.min(self.caret)..a.max(self.caret))
    }

    fn replace(&mut self, field: &mut String, value: &str) {
        let range = self.selection().unwrap_or(self.caret..self.caret);
        if field.len() - range.len() + value.len() > 512 {
            return;
        }
        let at = range.start + value.len();
        field.replace_range(range, value);
        self.caret = grapheme_ceil(field, at);
        self.anchor = None;
    }

    fn move_to(&mut self, at: usize, extend: bool) {
        if extend {
            self.anchor.get_or_insert(self.caret);
        } else {
            self.anchor = None;
        }
        self.caret = at;
    }
}

impl EditorFind {
    #[cfg(test)]
    fn active(&self) -> (&str, &FindCursor) {
        if self.replacing && self.replace_field {
            (&self.replacement, &self.replacement_cursor)
        } else {
            (&self.query, &self.query_cursor)
        }
    }
    fn active_mut(&mut self) -> (&mut String, &mut FindCursor) {
        if self.replacing && self.replace_field {
            (&mut self.replacement, &mut self.replacement_cursor)
        } else {
            (&mut self.query, &mut self.query_cursor)
        }
    }
}

pub(super) struct TextEditor {
    document: TextDocument,
    revision: u64,
    pending_save: Option<BufferSave>,
    // Distinguishes configuration saves even if another view has taken focus.
    config_document: bool,
    disk_check: Option<(u64, JobHandle<Result<TextDocument>>)>,
    lines: Vec<String>,
    byte_len: usize,
    dirty_cache: OnceLock<bool>,
    row: usize,
    col: usize, // UTF-8 byte boundary
    preferred_col: Option<usize>,
    top: usize,
    left: usize, // display cells
    viewport: Rect,
    scrollbar: Rect,
    scrollbar_drag: Option<forge_ui::ScrollbarDrag>,
    message: String,
    confirm_close: bool,
    anchor: Option<(usize, usize)>,
    dragging: bool,
    drag_pointer: Option<(u16, u16)>,
    last_click: Option<(std::time::Instant, u16, u16, u8)>,
    // Wheel scrolling does not move the editing cursor.
    follow_cursor: bool,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    // Consecutive printable keystrokes form a single undo action.
    typing_run: Option<(usize, usize)>,
    find: Option<EditorFind>,
    goto_line: Option<String>,
    syntax_cache: EditorSyntaxCache,
    conflict_cache: OnceLock<Vec<ConflictBlock>>,
    conflict_mode: bool,
    conflict_hits: Vec<(Rect, ConflictAction, Option<usize>)>,
}

impl TextEditor {
    pub(super) fn blame_target(&self) -> Option<(&Path, usize)> {
        (!self.document.is_untitled()).then_some((self.document.path.as_path(), self.row + 1))
    }

    fn extend_mouse_selection(&mut self, x: u16, y: u16) {
        self.follow_cursor = true;
        self.preferred_col = None;
        self.last_click = None;
        let y = y.clamp(self.viewport.y, self.viewport.bottom() - 1);
        self.row = (self.top + (y - self.viewport.y) as usize).min(self.lines.len() - 1);
        let x = x.clamp(self.viewport.x, self.viewport.right() - 1);
        self.col = byte_at_cell(
            &self.lines[self.row],
            self.left + (x - self.viewport.x) as usize,
        );
    }

    fn new(document: TextDocument, line: usize) -> Self {
        let lines: Vec<_> = document.text.split('\n').map(str::to_owned).collect();
        let row = line.saturating_sub(1).min(lines.len() - 1);
        Self {
            byte_len: document.text.len(),
            revision: 0,
            pending_save: None,
            config_document: false,
            disk_check: None,
            dirty_cache: OnceLock::from(false),
            document,
            lines,
            row,
            col: 0,
            preferred_col: None,
            top: row.saturating_sub(3),
            left: 0,
            viewport: Rect::default(),
            scrollbar: Rect::default(),
            scrollbar_drag: None,
            message: String::new(),
            confirm_close: false,
            anchor: None,
            dragging: false,
            drag_pointer: None,
            last_click: None,
            follow_cursor: true,
            undo: Vec::new(),
            redo: Vec::new(),
            typing_run: None,
            find: None,
            goto_line: None,
            syntax_cache: EditorSyntaxCache::default(),
            conflict_cache: OnceLock::new(),
            conflict_mode: false,
            conflict_hits: Vec::new(),
        }
    }
    // Both watcher notifications and restored buffers use the same revision guard.
    fn revalidate_clean(&mut self, jobs: &JobScheduler, root: PathBuf) {
        if self.dirty() || self.document.is_new() || self.pending_save.is_some() {
            return;
        }
        if let Some((_, previous)) = self.disk_check.take() {
            jobs.cancel(previous.id);
        }
        let path = self.document.path.clone();
        let job = jobs.spawn(JobPriority::Normal, None, async move {
            tokio::task::spawn_blocking(move || text::load(&root, &path)).await?
        });
        self.disk_check = Some((self.revision, job));
    }

    fn poll_disk_check(&mut self) {
        let Some(result) = self.disk_check.as_mut().and_then(|(_, job)| job.try_join()) else {
            return;
        };
        let (revision, _) = self.disk_check.take().unwrap();
        if self.pending_save.is_some() || self.revision != revision || self.dirty() {
            return;
        }
        match result {
            Ok(Ok(doc)) if doc.text == self.document.text => self.document = doc,
            Ok(Ok(doc)) => {
                let (row, col, top, left) = (self.row, self.col, self.top, self.left);
                let mut fresh = Self::new(doc, row + 1);
                let line = &fresh.lines[fresh.row];
                let mut byte = col.min(line.len());
                while !line.is_char_boundary(byte) {
                    byte -= 1;
                }
                fresh.col = grapheme_floor(line, byte);
                fresh.top = top.min(fresh.lines.len() - 1);
                fresh.left = left;
                fresh.viewport = self.viewport;
                fresh.scrollbar = self.scrollbar;
                fresh.config_document = self.config_document;
                fresh.conflict_mode = self.conflict_mode;
                fresh.goto_line = self.goto_line.take();
                fresh.find = self.find.take();
                if let Some(find) = &mut fresh.find {
                    // Old offsets may no longer be valid UTF-8 boundaries.
                    find.matches.clear();
                    find.current = None;
                    find.origin = None;
                    if find.open {
                        find.origin = Some((fresh.row, fresh.col, None, fresh.top, fresh.left));
                        fresh.refresh_find();
                    }
                }
                fresh.message = "Reloaded changes from disk".into();
                *self = fresh;
            }
            _ => self.message = "Could not reload file · current buffer retained".into(),
        }
    }

    fn start_save(&mut self, jobs: &JobScheduler, intent: SaveIntent) {
        if let Some(pending) = &mut self.pending_save {
            if intent.revision == pending.revision {
                pending.close |= intent.close;
            } else {
                pending.queued = Some(intent);
            }
            return;
        }
        let SaveIntent {
            value,
            revision,
            close,
            destination,
        } = intent;
        let base = self.document.clone();
        self.message = "Saving…".into();
        self.confirm_close = false;
        // No latest-wins key: unrelated documents must never cancel each other.
        let job = jobs.spawn(JobPriority::High, None, async move {
            tokio::task::spawn_blocking(move || {
                let base = match destination {
                    Some((root, path)) => text::new_document(&root, &path)?,
                    None => base,
                };
                text::save(base, value)
            })
            .await?
        });
        self.pending_save = Some(BufferSave {
            job,
            revision,
            close,
            queued: None,
        });
    }

    fn poll_save(&mut self, jobs: &JobScheduler) -> Option<Result<EditorSaved, String>> {
        let result = self.pending_save.as_mut()?.job.try_join()?;
        let BufferSave {
            revision,
            close,
            queued,
            ..
        } = self.pending_save.take().unwrap();
        let saved = match result {
            Ok(Ok(doc)) => doc,
            other => {
                let error = match other {
                    Ok(Err(error)) => error.to_string(),
                    Err(error) => error.to_string(),
                    Ok(Ok(_)) => unreachable!(),
                };
                // External change or write failure: keep both the live text
                // and its original disk baseline. Never retry over a conflict.
                self.message = error.clone();
                self.confirm_close = false;
                return Some(Err(format!(
                    "Cannot save {}: {error}",
                    self.document.path.display()
                )));
            }
        };
        let previous_path = self.document.path.clone();
        self.document = saved;
        self.dirty_cache.take();
        let current = self.revision == revision;
        if current {
            self.dirty_cache = OnceLock::from(false);
        }
        self.message = if current {
            "Saved"
        } else {
            "Saved earlier edit · newer changes not saved"
        }
        .into();
        let mut close = close && current;
        if let Some(mut intent) = queued {
            // The first (possibly Save As) write established the new base.
            intent.destination = None;
            self.start_save(jobs, intent);
            close = false;
        }
        Some(Ok(EditorSaved {
            previous_path,
            path: self.document.path.clone(),
            terminal_config: self.config_document,
            close,
        }))
    }

    fn enable_conflicts(&mut self, jump: bool) {
        self.conflict_mode = true;
        if jump {
            if let Some(start) = self.conflicts().first().map(|b| b.start) {
                self.row = start;
                self.top = start.saturating_sub(3);
            }
        }
    }

    fn conflicts(&self) -> &[ConflictBlock] {
        self.conflict_cache
            .get_or_init(|| conflict_blocks(&self.lines))
    }

    fn active_conflict(&self) -> Option<usize> {
        self.conflicts()
            .iter()
            .position(|b| b.start <= self.row && self.row <= b.end)
    }

    fn apply_conflict(&mut self, action: ConflictAction) {
        let blocks = self.conflicts();
        if blocks.is_empty() {
            return;
        }
        let active = self.active_conflict();
        if matches!(action, ConflictAction::Previous | ConflictAction::Next) {
            let index = if action == ConflictAction::Next {
                blocks.iter().position(|b| b.start > self.row).unwrap_or(0)
            } else {
                blocks
                    .iter()
                    .rposition(|b| b.end < self.row)
                    .unwrap_or(blocks.len() - 1)
            };
            self.row = blocks[index].start;
        } else {
            let Some(index) = active else {
                self.message = "Move to a conflict first (Alt+Up/Down)".into();
                return;
            };
            let block = blocks[index];
            let mut replacement = Vec::new();
            if action == ConflictAction::Base {
                let Some(base) = block.base else {
                    self.message =
                        "No base marker in this block · use V in Conflicts to compare".into();
                    return;
                };
                replacement.extend_from_slice(&self.lines[base + 1..block.separator]);
            }
            if matches!(action, ConflictAction::Current | ConflictAction::Both) {
                replacement.extend_from_slice(
                    &self.lines[block.start + 1..block.base.unwrap_or(block.separator)],
                );
            }
            if matches!(action, ConflictAction::Incoming | ConflictAction::Both) {
                replacement.extend_from_slice(&self.lines[block.separator + 1..block.end]);
            }
            self.checkpoint_range(block.start, block.end + 1);
            self.lines.splice(block.start..=block.end, replacement);
            if self.lines.is_empty() {
                self.lines.push(String::new());
            }
            self.byte_len =
                self.lines.iter().map(String::len).sum::<usize>() + self.lines.len() - 1;
            self.row = block.start.min(self.lines.len() - 1);
            let next = self
                .conflicts()
                .iter()
                .find(|b| b.start >= self.row)
                .or_else(|| self.conflicts().first())
                .map(|b| b.start);
            if let Some(next) = next {
                self.row = next;
            }
            self.message = if self.conflicts().is_empty() {
                "No complete conflict blocks remain. Review, save, then stage.".into()
            } else {
                "Conflict accepted".into()
            };
        }
        self.col = 0;
        self.left = 0;
        self.anchor = None;
        self.dragging = false;
        self.follow_cursor = true;
        self.conflict_hits.clear();
    }

    fn preview_snapshot(&self) -> Preview {
        // The renderer has its normal bounded excerpt, never writes the file,
        // and never obtains unsaved bytes by trying to read the disk.
        let v = self.value();
        let mut end = v.len().min(forge_fs::PREVIEW_MAX_BYTES);
        while !v.is_char_boundary(end) {
            end -= 1;
        }
        forge_fs::preview_from_bytes(&self.document.path, &v.as_bytes()[..end], v.len() as u64)
    }

    fn value(&self) -> String {
        self.lines.join("\n")
    }
    fn dirty(&self) -> bool {
        *self.dirty_cache.get_or_init(|| {
            self.byte_len != self.document.text.len()
                || !self
                    .lines
                    .iter()
                    .map(String::as_str)
                    .eq(self.document.text.split('\n'))
        })
    }
    fn snapshot(&self, start: usize, end: usize) -> Snapshot {
        Snapshot {
            lines: self.lines[start..end].to_vec(),
            start,
            after: self.lines.len() - end,
            row: self.row,
            col: self.col,
            anchor: self.anchor,
        }
    }
    fn restore(&mut self, snapshot: Snapshot) {
        self.lines.splice(
            snapshot.start..self.lines.len() - snapshot.after,
            snapshot.lines,
        );
        self.byte_len = self.lines.iter().map(String::len).sum::<usize>() + self.lines.len() - 1;
        self.revision = self.revision.wrapping_add(1);
        self.dirty_cache.take();
        self.conflict_cache.take();
        self.conflict_hits.clear();
        self.preferred_col = None;
        self.row = snapshot.row;
        self.col = snapshot.col;
        self.anchor = snapshot.anchor;
        self.typing_run = None;
    }
    fn checkpoint(&mut self) {
        let (start, end) = self
            .selection()
            .map_or((self.row, self.row + 1), |((sr, _), (er, _))| (sr, er + 1));
        self.checkpoint_range(start, end);
    }
    fn checkpoint_range(&mut self, start: usize, end: usize) {
        self.typing_run = None;
        self.preferred_col = None;
        self.undo.push(self.snapshot(start, end));
        if self.undo.len() > 32 {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.revision = self.revision.wrapping_add(1);
        self.dirty_cache.take();
        self.conflict_cache.take();
        self.conflict_hits.clear();
        self.message.clear();
    }
    fn undo(&mut self, redo: bool) {
        self.typing_run = None;
        let snapshot = if redo {
            self.redo.pop()
        } else {
            self.undo.pop()
        };
        if let Some(snapshot) = snapshot {
            let current = self.snapshot(snapshot.start, self.lines.len() - snapshot.after);
            if redo {
                self.undo.push(current);
            } else {
                self.redo.push(current);
            }
            self.restore(snapshot);
            self.message.clear();
        }
    }
    fn selection(&self) -> Option<((usize, usize), (usize, usize))> {
        let anchor = self.anchor?;
        let cursor = (self.row, self.col);
        (anchor != cursor).then_some((anchor.min(cursor), anchor.max(cursor)))
    }
    fn selected_text(&self) -> Option<String> {
        let ((sr, sc), (er, ec)) = self.selection()?;
        if sr == er {
            return Some(self.lines[sr][sc..ec].into());
        }
        let mut selected = vec![self.lines[sr][sc..].to_owned()];
        selected.extend(self.lines[sr + 1..er].iter().cloned());
        selected.push(self.lines[er][..ec].to_owned());
        Some(selected.join("\n"))
    }
    fn selected_len(&self) -> usize {
        let Some(((sr, sc), (er, ec))) = self.selection() else {
            return 0;
        };
        if sr == er {
            ec - sc
        } else {
            self.lines[sr].len() - sc + ec + er - sr
                + self.lines[sr + 1..er]
                    .iter()
                    .map(String::len)
                    .sum::<usize>()
        }
    }
    // Caller checkpoints once, so replacing a selection is one undo step.
    fn remove_selection(&mut self) -> bool {
        let Some(((sr, sc), (er, ec))) = self.selection() else {
            return false;
        };
        self.byte_len -= self.selected_len();
        let tail = self.lines[er][ec..].to_owned();
        self.lines[sr].truncate(sc);
        self.lines[sr].push_str(&tail);
        self.lines.drain(sr + 1..er + 1);
        self.row = sr;
        self.col = sc;
        self.anchor = None;
        true
    }
    fn delete_selection(&mut self) -> bool {
        if self.selection().is_none() {
            return false;
        }
        self.checkpoint();
        let deleted = self.remove_selection();
        self.col = grapheme_floor(&self.lines[self.row], self.col);
        deleted
    }
    fn select_line(&mut self) {
        self.preferred_col = None;
        self.anchor = Some((self.row, 0));
        if self.row + 1 < self.lines.len() {
            self.row += 1;
            self.col = 0;
        } else if self.row > 0 {
            // Include the preceding newline when cutting the final line.
            self.anchor = Some((self.row - 1, self.lines[self.row - 1].len()));
            self.col = self.lines[self.row].len();
        } else {
            self.col = self.lines[self.row].len();
        }
    }
    fn select_all(&mut self) {
        self.preferred_col = None;
        self.anchor = Some((0, 0));
        self.row = self.lines.len() - 1;
        self.col = self.lines[self.row].len();
    }
    fn insert(&mut self, value: &str) {
        let value = value.replace("\r\n", "\n").replace('\r', "\n");
        let value: String = value
            .chars()
            .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
            .collect();
        if value.is_empty() {
            return;
        }
        if self.byte_len - self.selected_len() + value.len() > text::MAX_TEXT_BYTES {
            self.message = "Text exceeds the editor's 2 MiB limit".into();
            return;
        }
        // Plain consecutive keystrokes share one undo snapshot; a paste,
        // newline or selection replacement starts a separate action.
        let typing = self.selection().is_none()
            && value.chars().count() == 1
            && !value.contains('\n')
            && !value.contains('\t');
        if !typing || self.typing_run != Some((self.row, self.col)) {
            self.checkpoint();
        } else {
            self.revision = self.revision.wrapping_add(1);
            self.dirty_cache.take();
            self.conflict_cache.take();
            self.conflict_hits.clear();
            self.message.clear();
        }
        self.remove_selection();
        self.byte_len += value.len();
        self.anchor = None;
        let tail = self.lines[self.row].split_off(self.col);
        let parts: Vec<_> = value.split('\n').collect();
        self.lines[self.row].push_str(parts[0]);
        if parts.len() == 1 {
            self.col += parts[0].len();
            self.lines[self.row].push_str(&tail);
        } else {
            self.col = parts.last().unwrap().len();
            let mut added: Vec<String> = parts[1..].iter().map(|s| (*s).into()).collect();
            added.last_mut().unwrap().push_str(&tail);
            self.lines.splice(self.row + 1..self.row + 1, added);
            self.row += parts.len() - 1;
        }
        self.col = grapheme_ceil(&self.lines[self.row], self.col);
        self.preferred_col = None;
        self.typing_run = typing.then_some((self.row, self.col));
    }

    fn open_find(&mut self, replacing: bool) {
        let selected = self
            .selected_text()
            .filter(|s| !s.is_empty() && s.len() <= 256 && !s.contains('\n'));
        let mut find = self.find.take().unwrap_or_default();
        if !find.open {
            find.origin = Some((self.row, self.col, self.anchor, self.top, self.left));
            if let Some(selected) = selected {
                find.query = selected;
            }
        }
        find.query_cursor.caret = find.query.len();
        find.query_cursor.anchor = Some(0);
        find.replacement_cursor.caret = find.replacement.len();
        find.replacement_cursor.anchor = None;
        find.open = true;
        find.replacing = replacing;
        find.replace_field = false;
        self.find = Some(find);
        self.refresh_find();
    }

    fn find_pattern(&self) -> Result<Option<regex::Regex>, String> {
        let Some(find) = self.find.as_ref() else {
            return Ok(None);
        };
        if find.query.is_empty() {
            return Ok(None);
        }
        forge_fs::workspace::ContentMatcher::compile_regex(
            &find.query,
            find.match_case,
            find.whole_word,
            find.regex,
        )
        .map(Some)
        .map_err(|e| format!("Invalid expression: {e}"))
    }

    fn refresh_find(&mut self) {
        if self.find.is_none() {
            return;
        }
        let mut matches = Vec::new();
        let mut capped = false;
        let mut error = None;
        match self.find_pattern() {
            Ok(Some(pattern)) => {
                'scan: for (row, line) in self.lines.iter().enumerate() {
                    for found in pattern.find_iter(line) {
                        if matches.len() == 10_000 {
                            capped = true;
                            break 'scan;
                        }
                        matches.push((row, found.start(), found.end()));
                    }
                }
            }
            Err(err) => error = Some(err),
            Ok(None) => {}
        }
        let origin = self
            .selection()
            .map_or((self.row, self.col), |(start, _)| start);
        let current = if matches.is_empty() {
            None
        } else {
            Some(
                matches
                    .iter()
                    .position(|&(row, start, _)| (row, start) >= origin)
                    .unwrap_or(0),
            )
        };
        let find = self.find.as_mut().unwrap();
        let origin = find.origin;
        find.matches = matches;
        find.capped = capped;
        find.error = error;
        find.current = current;
        if let Some(i) = current {
            self.reveal_find_match(i);
        } else {
            if let Some((row, col, anchor, top, left)) = origin {
                self.row = row;
                self.col = col;
                self.anchor = anchor;
                self.top = top;
                self.left = left;
            } else {
                self.anchor = None;
            }
            self.message = find.error.clone().unwrap_or_else(|| {
                if find.query.is_empty() {
                    String::new()
                } else {
                    "No matches".into()
                }
            });
        }
    }

    // After Esc the prompt no longer owns the caret, but F3 still searches
    // from the current source position. A zero-width current match has
    // equal anchor/caret; use its exact byte coordinate to advance once.
    fn repeat_find(&mut self, backward: bool) -> bool {
        let Some(find) = self.find.as_ref().filter(|f| !f.query.is_empty()) else {
            return false;
        };
        let selected = self.selection();
        let visited = find
            .current
            .and_then(|i| find.matches.get(i))
            .copied()
            .filter(|&(row, start, end)| {
                self.lines.get(row).is_some_and(|line| {
                    if start > end
                        || end > line.len()
                        || !line.is_char_boundary(start)
                        || !line.is_char_boundary(end)
                    {
                        return false;
                    }
                    let left = grapheme_floor(line, start);
                    let right = if start == end {
                        left
                    } else {
                        grapheme_ceil(line, end)
                    };
                    self.anchor == Some((row, left)) && (self.row, self.col) == (row, right)
                })
            });
        let point = visited
            .map(|(row, start, _)| (row, start))
            .unwrap_or_else(|| selected.map_or((self.row, self.col), |(start, _)| start));
        let skip = visited.is_some() || selected.is_some();
        self.refresh_find();
        let find = self.find.as_ref().unwrap();
        if find.matches.is_empty() {
            return true;
        }
        let i = if backward {
            find.matches
                .partition_point(|&(row, start, _)| (row, start) < point)
                .checked_sub(1)
                .unwrap_or(find.matches.len() - 1)
        } else {
            let n = find.matches.partition_point(|&(row, start, _)| {
                (row, start) < point || (skip && (row, start) == point)
            });
            if n < find.matches.len() {
                n
            } else {
                0
            }
        };
        self.reveal_find_match(i);
        true
    }

    fn open_goto_line(&mut self) {
        if self.find.as_ref().is_some_and(|f| f.open) {
            self.find_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        }
        self.goto_line = Some(String::new());
        self.typing_run = None;
        self.message.clear();
    }

    fn goto_input(&mut self, value: &str) {
        let Some(input) = self.goto_line.as_mut() else {
            return;
        };
        let value = value.trim();
        if value.chars().all(|c| c.is_ascii_digit() || c == ':') && input.len() + value.len() <= 24
        {
            input.push_str(value);
        }
    }

    fn goto_key(&mut self, key: KeyEvent) -> bool {
        if self.goto_line.is_none() {
            return false;
        }
        match (key.code, key.modifiers) {
            (KeyCode::Esc, _) => {
                self.goto_line = None;
                self.message.clear();
            }
            (KeyCode::Backspace, _) => {
                self.goto_line.as_mut().unwrap().pop();
            }
            (KeyCode::Char('a' | 'A'), KeyModifiers::CONTROL) => {
                self.goto_line.as_mut().unwrap().clear()
            }
            (KeyCode::Char(c), mods)
                if !mods.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                self.goto_input(&c.to_string());
            }
            (KeyCode::Enter, _) => {
                let input = self.goto_line.as_deref().unwrap();
                let (row, col) = input.split_once(':').unwrap_or((input, "1"));
                let parsed = row
                    .parse::<usize>()
                    .ok()
                    .filter(|n| *n > 0)
                    .zip(col.parse::<usize>().ok().filter(|n| *n > 0));
                if let Some((row, col)) = parsed {
                    self.row = row.saturating_sub(1).min(self.lines.len() - 1);
                    self.col = byte_at_cell(&self.lines[self.row], col - 1);
                    self.goto_line = None;
                    self.anchor = None;
                    self.preferred_col = None;
                    self.follow_cursor = true;
                    self.typing_run = None;
                    self.message.clear();
                } else {
                    self.message = "Use a positive line number or line:column".into();
                }
            }
            _ => {}
        }
        true
    }

    fn reveal_find_match(&mut self, i: usize) {
        let Some(find) = self.find.as_mut() else {
            return;
        };
        let Some(&(row, start, end)) = find.matches.get(i) else {
            return;
        };
        let left = grapheme_floor(&self.lines[row], start);
        find.current = Some(i);
        self.row = row;
        self.anchor = Some((row, left));
        self.col = if start == end {
            left
        } else {
            grapheme_ceil(&self.lines[row], end)
        };
        self.preferred_col = None;
        self.follow_cursor = true;
        self.typing_run = None;
        self.message.clear();
    }

    fn find_next(&mut self, backward: bool) {
        let Some(find) = self.find.as_ref() else {
            return;
        };
        let len = find.matches.len();
        if len == 0 {
            self.message = find.error.clone().unwrap_or_else(|| "No matches".into());
            return;
        }
        let next = match find.current {
            Some(i) if backward => (i + len - 1) % len,
            Some(i) => (i + 1) % len,
            None => 0,
        };
        self.reveal_find_match(next);
    }

    fn replace_find_current(&mut self) {
        let Some(find) = self.find.as_ref().filter(|f| f.replacing) else {
            return;
        };
        let Some(index) = find.current else {
            return;
        };
        let Some(&(row, start, end)) = find.matches.get(index) else {
            return;
        };
        let replacement = find.replacement.clone();
        let Ok(Some(pattern)) = self.find_pattern() else {
            self.refresh_find();
            return;
        };
        let valid = self.lines.get(row).is_some_and(|line| {
            start <= end
                && line.is_char_boundary(start)
                && line.is_char_boundary(end)
                && pattern
                    .find_at(line, start)
                    .is_some_and(|m| m.start() == start && m.end() == end)
        });
        if !valid {
            self.refresh_find();
            return;
        }
        let new_len = self.byte_len - (end - start) + replacement.len();
        if new_len > text::MAX_TEXT_BYTES {
            self.message = "Replacement exceeds 2 MiB limit".into();
            return;
        }
        if self.lines[row][start..end] == replacement {
            // No-op and empty/zero-width replacements advance without an
            // unnecessary edit or undo snapshot.
            self.find_next(false);
            return;
        }
        self.checkpoint_range(row, row + 1);
        // Replace only the actual regex bytes, not the grapheme-expanded
        // visual selection. This also handles zero-width insertion.
        self.lines[row].replace_range(start..end, &replacement);
        self.byte_len = new_len;
        self.row = row;
        self.col = grapheme_ceil(&self.lines[row], start + replacement.len());
        self.anchor = None;
        let after = (self.row, self.col);
        self.find.as_mut().unwrap().origin = None;
        self.refresh_find();
        if start == end {
            // Never reselect the same boundary on automatic replace-next.
            // F3 can deliberately cycle to earlier matches.
            let point = (row, start + replacement.len());
            let n = self
                .find
                .as_ref()
                .unwrap()
                .matches
                .partition_point(|&(r, c, _)| (r, c) <= point);
            if n < self.find.as_ref().unwrap().matches.len() {
                self.reveal_find_match(n);
            } else {
                self.find.as_mut().unwrap().current = None;
                self.row = after.0;
                self.col = after.1;
                self.anchor = None;
                self.message = "No later match · F3 to cycle".into();
            }
        }
    }

    fn replace_find_all(&mut self) {
        let Some(find) = self
            .find
            .as_ref()
            .filter(|f| f.replacing && !f.query.is_empty())
        else {
            return;
        };
        let replacement = find.replacement.clone();
        let pattern = match self.find_pattern() {
            Ok(Some(pattern)) => pattern,
            _ => {
                self.refresh_find();
                return;
            }
        };
        // Enumerate the original lines exactly once; replacements are
        // literal and can neither get matched again nor form a zero-width
        // loop. Refuse the entire operation rather than modify a prefix.
        let mut rewritten = String::with_capacity(self.byte_len);
        let mut count = 0usize;
        for (row, line) in self.lines.iter().enumerate() {
            if row > 0 {
                rewritten.push('\n');
            }
            let mut cursor = 0;
            for found in pattern.find_iter(line) {
                count += 1;
                if count > 10_000 {
                    self.message = "More than 10,000 matches · replace all cancelled".into();
                    return;
                }
                if rewritten.len() + found.start() - cursor + replacement.len()
                    > text::MAX_TEXT_BYTES
                {
                    self.message = "Replacement exceeds 2 MiB limit".into();
                    return;
                }
                rewritten.push_str(&line[cursor..found.start()]);
                rewritten.push_str(&replacement);
                cursor = found.end();
            }
            if rewritten.len() + line.len() - cursor > text::MAX_TEXT_BYTES {
                self.message = "Replacement exceeds 2 MiB limit".into();
                return;
            }
            rewritten.push_str(&line[cursor..]);
        }
        if count == 0 {
            self.refresh_find();
            return;
        }
        if rewritten
            .split('\n')
            .eq(self.lines.iter().map(String::as_str))
        {
            self.message = format!("{count} matches · no changes");
            return;
        }
        self.checkpoint_range(0, self.lines.len());
        self.byte_len = rewritten.len();
        self.lines = rewritten.split('\n').map(str::to_owned).collect();
        self.row = self.row.min(self.lines.len() - 1);
        let line = &self.lines[self.row];
        self.col = self.col.min(line.len());
        while !line.is_char_boundary(self.col) {
            self.col -= 1;
        }
        self.col = grapheme_floor(line, self.col);
        self.anchor = None;
        self.find.as_mut().unwrap().origin = None;
        self.refresh_find();
        self.message = format!("Replaced {count} matches · Ctrl-Z to undo");
    }

    fn find_paste(&mut self, value: &str) {
        let Some(find) = self.find.as_mut().filter(|f| f.open) else {
            return;
        };
        let normalized: String = value
            .replace("\r\n", " ")
            .replace(['\n', '\r'], " ")
            .chars()
            .filter(|c| !c.is_control())
            .collect();
        if normalized.is_empty() {
            return;
        }
        let (field, cursor) = find.active_mut();
        cursor.replace(field, &normalized);
        if !find.replace_field {
            self.refresh_find();
        }
    }

    fn apply_find_panel_action(&mut self, action: crate::find_bar::Action) {
        use crate::find_bar::Action;
        match action {
            Action::Close => {
                let f = self.find.as_mut().unwrap();
                f.open = false;
                if let Some((row, col, anchor, top, left)) = f.origin.take() {
                    self.row = row;
                    self.col = col;
                    self.anchor = anchor;
                    self.top = top;
                    self.left = left;
                    self.follow_cursor = true;
                } else {
                    self.anchor = None;
                }
                self.preferred_col = None;
                self.message.clear();
            }
            Action::Previous => self.find_next(true),
            Action::Next => self.find_next(false),
            Action::Replace => self.replace_find_current(),
            Action::ReplaceAll => self.replace_find_all(),
            Action::Case | Action::Word | Action::Regex => {
                let f = self.find.as_mut().unwrap();
                let flag = match action {
                    Action::Case => &mut f.match_case,
                    Action::Word => &mut f.whole_word,
                    _ => &mut f.regex,
                };
                *flag = !*flag;
                self.refresh_find();
            }
        }
    }

    fn find_key(&mut self, key: KeyEvent) -> bool {
        let Some(find) = self.find.as_ref() else {
            return false;
        };
        if !find.open {
            return false;
        }
        if let Some(action) =
            crate::find_bar::Action::from_key(key, find.replacing, find.replace_field)
        {
            self.apply_find_panel_action(action);
            return true;
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        match key.code {
            KeyCode::Tab | KeyCode::BackTab => {
                let f = self.find.as_mut().unwrap();
                if f.replacing {
                    f.replace_field = !f.replace_field;
                }
            }
            KeyCode::Char('z') if ctrl => {
                self.undo(false);
                self.find.as_mut().unwrap().origin = None;
                self.refresh_find();
            }
            KeyCode::Char('y') if ctrl => {
                self.undo(true);
                self.find.as_mut().unwrap().origin = None;
                self.refresh_find();
            }
            KeyCode::Char('a') if ctrl => {
                let (field, cursor) = self.find.as_mut().unwrap().active_mut();
                cursor.anchor = Some(0);
                cursor.caret = field.len();
            }
            KeyCode::Left | KeyCode::Right | KeyCode::Home | KeyCode::End => {
                let (field, cursor) = self.find.as_mut().unwrap().active_mut();
                let left = key.code == KeyCode::Left;
                let at = match key.code {
                    KeyCode::Home => 0,
                    KeyCode::End => field.len(),
                    _ if !shift && cursor.selection().is_some() && !ctrl => {
                        let range = cursor.selection().unwrap();
                        if left {
                            range.start
                        } else {
                            range.end
                        }
                    }
                    _ if ctrl && left => word_start(field, cursor.caret),
                    _ if ctrl => word_end(field, cursor.caret),
                    _ if left => grapheme_prev(field, cursor.caret),
                    _ => grapheme_next(field, cursor.caret),
                };
                cursor.move_to(at, shift);
            }
            KeyCode::Backspace | KeyCode::Delete => {
                let f = self.find.as_mut().unwrap();
                let (field, cursor) = f.active_mut();
                if cursor.selection().is_none() {
                    let at = if key.code == KeyCode::Backspace {
                        if ctrl {
                            word_start(field, cursor.caret)
                        } else {
                            grapheme_prev(field, cursor.caret)
                        }
                    } else if ctrl {
                        word_end(field, cursor.caret)
                    } else {
                        grapheme_next(field, cursor.caret)
                    };
                    cursor.anchor = Some(at);
                }
                cursor.replace(field, "");
                if !f.replace_field {
                    self.refresh_find();
                }
            }
            KeyCode::Char(c) if !ctrl && !alt => self.find_paste(&c.to_string()),
            _ => {}
        }
        true
    }

    fn newline(&mut self) {
        let prefix = &self.lines[self.row][..self.col];
        let mut indent: String = prefix
            .chars()
            .take_while(|c| matches!(c, ' ' | '\t'))
            .take(256)
            .collect();
        if prefix.trim_end().ends_with(['{', '[', '(']) && indent.len() < 252 {
            if indent.starts_with('\t') {
                indent.push('\t');
            } else {
                indent.push_str("    ");
            }
        }
        self.insert(&format!("\n{indent}"));
    }

    fn smart_home(&mut self) {
        let first = self.lines[self.row]
            .find(|c: char| !matches!(c, ' ' | '\t'))
            .unwrap_or(self.lines[self.row].len());
        self.col = if self.col == first { 0 } else { first };
    }

    fn select_word(&mut self) {
        self.preferred_col = None;
        let line = &self.lines[self.row];
        if line.is_empty() {
            return;
        }
        let start = word_start(line, word_end(line, self.col));
        let end = word_end(line, start);
        if start != end {
            self.anchor = Some((self.row, start));
            self.col = end;
        }
    }

    fn delete_word(&mut self, backward: bool) {
        if self.selection().is_some() {
            self.delete_selection();
            return;
        }
        let old = (self.row, self.col);
        let target = if backward {
            word_start(&self.lines[self.row], self.col)
        } else {
            word_end(&self.lines[self.row], self.col)
        };
        if target != self.col {
            self.anchor = Some(old);
            self.col = target;
            self.delete_selection();
        } else if backward {
            self.backspace();
        } else {
            self.delete();
        }
    }

    fn smart_backspace(&mut self) {
        if self.selection().is_some() {
            self.delete_selection();
            return;
        }
        let prefix = &self.lines[self.row][..self.col];
        if !prefix.is_empty()
            && prefix.bytes().all(|b| b == b' ' || b == b'\t')
            && prefix.ends_with(' ')
        {
            let spaces = prefix.bytes().rev().take_while(|b| *b == b' ').count();
            let remove = if spaces % 4 == 0 { 4 } else { spaces % 4 };
            self.checkpoint();
            let start = self.col - remove;
            self.lines[self.row].drain(start..self.col);
            self.col = start;
            self.byte_len -= remove;
        } else {
            self.backspace();
        }
    }

    fn indent_lines(&mut self, dedent: bool) {
        if !dedent && self.selection().is_none() {
            let line = &self.lines[self.row];
            if line.starts_with('\t') {
                self.insert("\t");
            } else {
                let cells = display_width(&line[..self.col]);
                self.insert(&" ".repeat(4 - cells % 4));
            }
            return;
        }
        let selection = self.selection();
        let first = selection.map_or(self.row, |(start, _)| start.0);
        let mut last = selection.map_or(self.row, |(_, end)| end.0);
        if let Some((start, end)) = selection {
            if end.0 > start.0 && end.1 == 0 {
                last -= 1;
            }
        }
        let use_tabs = self.lines[first].starts_with('\t');
        let mut edits = Vec::new();
        let mut change: isize = 0;
        for (row, line) in self.lines.iter().enumerate().take(last + 1).skip(first) {
            let delta = if dedent {
                if line.starts_with('\t') {
                    -1
                } else {
                    -(line.bytes().take_while(|b| *b == b' ').take(4).count() as isize)
                }
            } else if use_tabs {
                1
            } else {
                4
            };
            edits.push((row, delta));
            change += delta;
        }
        if change == 0 {
            return;
        }
        if change > 0 && self.byte_len + change as usize > text::MAX_TEXT_BYTES {
            self.message = "Text exceeds the editor's 2 MiB limit".into();
            return;
        }
        self.checkpoint_range(first, last + 1);
        for &(row, delta) in &edits {
            if delta < 0 {
                self.lines[row].drain(..(-delta) as usize);
            } else if delta == 1 && use_tabs {
                self.lines[row].insert(0, '\t');
            } else if delta > 0 {
                self.lines[row].insert_str(0, "    ");
            }
        }
        let translate = |pos: (usize, usize)| {
            let delta = edits
                .iter()
                .find(|(row, _)| *row == pos.0)
                .map_or(0, |(_, delta)| *delta);
            (pos.0, pos.1.saturating_add_signed(delta))
        };
        (self.row, self.col) = translate((self.row, self.col));
        if let Some(anchor) = self.anchor {
            self.anchor = Some(translate(anchor));
        }
        self.byte_len = self.byte_len.saturating_add_signed(change);
    }

    fn move_lines(&mut self, upward: bool) {
        let selection = self.selection();
        let first = selection.map_or(self.row, |(start, _)| start.0);
        let mut last = selection.map_or(self.row, |(_, end)| end.0);
        if let Some((start, end)) = selection {
            if end.0 > start.0 && end.1 == 0 {
                last -= 1;
            }
        }
        if (upward && first == 0) || (!upward && last + 1 >= self.lines.len()) {
            return;
        }
        let from = if upward { first - 1 } else { first };
        let until = if upward { last + 1 } else { last + 2 };
        self.checkpoint_range(from, until);
        if upward {
            self.lines[from..until].rotate_left(1);
        } else {
            self.lines[from..until].rotate_right(1);
        }
        let translate = |row: usize| {
            if (first..=last).contains(&row) {
                if upward {
                    row - 1
                } else {
                    row + 1
                }
            } else if upward && row == first - 1 {
                last
            } else if !upward && row == last + 1 {
                first
            } else {
                row
            }
        };
        // A selection ending at column zero means its last line is excluded.
        // Preserve that exclusive endpoint when the block crosses a neighbor.
        let exclusive = selection.is_some_and(|(start, end)| end.0 > start.0 && end.1 == 0);
        let translate_pos = |(row, col): (usize, usize)| {
            if exclusive && row == last + 1 && col == 0 {
                if upward {
                    (last, 0)
                } else if last + 2 < self.lines.len() {
                    (last + 2, 0)
                } else {
                    (last + 1, self.lines[last + 1].len())
                }
            } else {
                (translate(row), col)
            }
        };
        let cursor = translate_pos((self.row, self.col));
        let anchor = self.anchor.map(translate_pos);
        (self.row, self.col) = cursor;
        self.anchor = anchor;
    }

    fn backspace(&mut self) {
        if self.delete_selection() {
            return;
        }
        self.anchor = None;
        if self.col > 0 {
            self.checkpoint();
            let start = grapheme_prev(&self.lines[self.row], self.col);
            self.lines[self.row].drain(start..self.col);
            self.byte_len -= self.col - start;
            self.col = start;
        } else if self.row > 0 {
            self.checkpoint_range(self.row - 1, self.row + 1);
            let line = self.lines.remove(self.row);
            self.row -= 1;
            self.col = self.lines[self.row].len();
            self.lines[self.row].push_str(&line);
            self.byte_len -= 1;
        }
        self.col = grapheme_floor(&self.lines[self.row], self.col);
    }
    fn delete(&mut self) {
        if self.delete_selection() {
            return;
        }
        self.anchor = None;
        if self.col < self.lines[self.row].len() {
            self.checkpoint();
            let end = grapheme_next(&self.lines[self.row], self.col);
            self.lines[self.row].drain(self.col..end);
            self.byte_len -= end - self.col;
        } else if self.row + 1 < self.lines.len() {
            self.checkpoint_range(self.row, self.row + 2);
            let next = self.lines.remove(self.row + 1);
            self.lines[self.row].push_str(&next);
            self.byte_len -= 1;
        }
        self.col = grapheme_floor(&self.lines[self.row], self.col);
    }
    fn pan_horizontal(&mut self, right: bool) {
        let width = usize::from(self.viewport.width);
        if width == 0 {
            return;
        }
        let step = (width / 5).clamp(4, 24);
        if right {
            let target = self.left.saturating_add(step);
            let budget = target.saturating_add(width);
            // Bound this wheel event to the visible lines and only the prefix required
            // to prove we can pan that far. Do not scan the whole document for its width.
            let mut extent = 0;
            for line in self
                .lines
                .iter()
                .skip(self.top)
                .take(self.viewport.height as usize)
            {
                let mut cells = 0;
                for g in line.graphemes(true) {
                    cells += grapheme_width(g);
                    if cells >= budget {
                        break;
                    }
                }
                extent = extent.max(cells);
                if extent >= budget {
                    break;
                }
            }
            // Right must not jump left merely because the user scrolled vertically
            // into shorter lines; a left gesture or the next caret movement can return.
            // Include the virtual end-of-line caret cell, just as End does. Otherwise
            // a wide grapheme clipped at the left can conceal the last cell at the right.
            self.left = self
                .left
                .max(target.min(extent.saturating_add(1).saturating_sub(width)));
        } else {
            self.left = self.left.saturating_sub(step);
        }
        self.follow_cursor = false;
    }

    fn up_down(&mut self, delta: isize) {
        let cells = *self
            .preferred_col
            .get_or_insert_with(|| display_width(&self.lines[self.row][..self.col]));
        self.row = self
            .row
            .saturating_add_signed(delta)
            .min(self.lines.len() - 1);
        self.col = byte_at_cell(&self.lines[self.row], cells);
    }
}

fn write_editor_clipboard(clipboard: &mut Option<arboard::Clipboard>, text: &str) -> bool {
    crate::host_clipboard::write_cached_or_osc52(clipboard, text)
}
fn read_editor_clipboard(clipboard: &mut Option<arboard::Clipboard>) -> Option<String> {
    crate::host_clipboard::read_cached(clipboard)
}

fn grapheme_width(g: &str) -> usize {
    if g == "\t" {
        4
    } else {
        g.width()
    }
}
pub(super) fn display_width(s: &str) -> usize {
    // Same width model as ratatui, including ZWJ emoji and flags.
    s.graphemes(true).map(grapheme_width).sum()
}
pub(super) fn byte_at_cell(s: &str, cell: usize) -> usize {
    let mut width = 0;
    for (idx, g) in s.grapheme_indices(true) {
        let n = grapheme_width(g);
        if width + n > cell {
            return idx;
        }
        width += n;
    }
    s.len()
}
fn grapheme_prev(s: &str, at: usize) -> usize {
    // Cursor uses contextual segmentation of the whole line, not a suffix;
    // regional indicators and ZWJ clusters can depend on preceding characters.
    let mut cursor = unicode_segmentation::GraphemeCursor::new(at, s.len(), true);
    cursor
        .prev_boundary(s, 0)
        .expect("complete line")
        .unwrap_or(0)
}
fn grapheme_next(s: &str, at: usize) -> usize {
    let mut cursor = unicode_segmentation::GraphemeCursor::new(at, s.len(), true);
    cursor
        .next_boundary(s, 0)
        .expect("complete line")
        .unwrap_or(s.len())
}
fn grapheme_floor(s: &str, at: usize) -> usize {
    let mut cursor = unicode_segmentation::GraphemeCursor::new(at, s.len(), true);
    if cursor.is_boundary(s, 0).expect("complete line") {
        at
    } else {
        grapheme_prev(s, at)
    }
}
fn grapheme_ceil(s: &str, at: usize) -> usize {
    let mut cursor = unicode_segmentation::GraphemeCursor::new(at, s.len(), true);
    if cursor.is_boundary(s, 0).expect("complete line") {
        at
    } else {
        grapheme_next(s, at)
    }
}
fn word_kind(g: &str) -> u8 {
    let ch = g.chars().next().unwrap_or(' ');
    if ch.is_whitespace() {
        0
    } else if ch.is_alphanumeric() || ch == '_' {
        1
    } else {
        2
    }
}
fn word_start(line: &str, col: usize) -> usize {
    let mut pos = col.min(line.len());
    let mut kind = None;
    while pos > 0 {
        let index = grapheme_prev(line, pos);
        let next = word_kind(&line[index..pos]);
        if let Some(k) = kind {
            if k != next {
                break;
            }
        } else if next != 0 {
            kind = Some(next);
        }
        pos = index;
    }
    pos
}
fn word_end(line: &str, col: usize) -> usize {
    let mut pos = col.min(line.len());
    let mut kind = None;
    while pos < line.len() {
        let end = grapheme_next(line, pos);
        let next = word_kind(&line[pos..end]);
        if let Some(k) = kind {
            if k != next {
                break;
            }
        } else if next != 0 {
            kind = Some(next);
        }
        pos = end;
    }
    pos
}

impl App {
    pub(super) fn open_standalone_editor(&mut self, document: text::TextDocument) {
        self.editing.view = Some(TextEditor::new(document, 1));
    }

    // Standalone stays lightweight until the user actually opens a second
    // document. Preserve this live buffer and its undo stack when promoting.
    fn enable_document_tabs(&mut self) {
        if !self.standalone_editor {
            return;
        }
        if let Some(path) = self.active_editor_path().map(Path::to_owned) {
            self.open_editor_workspace();
            self.editing.in_preview = true;
            self.editing.direct = true;
            self.pin_editor_document(&path);
            self.session.focus = PaneFocus::Preview;
        }
    }

    pub(super) fn editor_quick_open(&mut self, path: PathBuf, line: usize) {
        if self.editing.exit_confirmation() {
            return;
        }
        if self.active_editor_path() == Some(path.as_path()) {
            self.session.focus = PaneFocus::Preview;
            return;
        }
        if !path.starts_with(self.files.root()) {
            return;
        }
        self.enable_document_tabs();
        self.park_inline_editor();
        self.reveal_file_with_focus(path.clone(), line, PaneFocus::Preview);
        self.open_text_editor(path.clone(), line);
        if self.active_editor_path() == Some(path.as_path()) {
            self.editing.direct = true;
            self.pin_editor_document(&path);
            self.session.focus = PaneFocus::Preview;
        }
    }

    pub(super) fn open_workspace_search_hit(&mut self, hit: &forge_fs::workspace::SearchHit) {
        if self.editing.exit_confirmation() || !hit.path.starts_with(self.files.root()) {
            return;
        }
        if self.active_editor_path() != Some(hit.path.as_path()) {
            self.editor_quick_open(hit.path.clone(), hit.line);
        } else if !self.standalone_editor {
            // Update the file tree and its preview even for a hit in the same document.
            self.reveal_file_with_focus(hit.path.clone(), hit.line, PaneFocus::Preview);
        }
        if self.active_editor_path() == Some(hit.path.as_path()) {
            self.session.focus = PaneFocus::Preview;
            self.editing.search_jump = Some((
                hit.path.clone(),
                hit.line,
                hit.match_ranges.first().map_or(0, |r| r.start),
            ));
            self.editing.apply_search_jump();
        }
    }

    pub(super) fn open_text_editor(&mut self, path: PathBuf, line: usize) {
        if self.editing.in_preview && self.editing.active() {
            if self.editing.exit_confirmation() {
                return;
            }
            if self.active_editor_path() == Some(path.as_path()) {
                self.session.focus = PaneFocus::Preview;
                return;
            }
            self.park_inline_editor();
        }
        let conflict = self.scm.status().as_ref().is_some_and(|status| {
            status.entries().iter().any(|(relative, kind)| {
                *kind == forge_git::GitStatus::Conflicted && status.repo_root.join(relative) == path
            })
        });
        self.load_text_editor(path, line, conflict);
    }

    /// Source documents use the same live editor as explicit editing.
    /// Keep the tree's keyboard focus when a file is selected.
    pub(super) fn maybe_open_direct_editor(&mut self) {
        if self.editing.active()
            || self.agent_desktop()
            || self.in_git_sidebar()
            || self.standalone_editor
            || self.modal_open()
            || self.preview_state.preview_loading
            || !matches!(self.preview_state.preview_mode, PreviewMode::File)
            || (self.markdown_available() && !self.preview_state.markdown_code)
        {
            return;
        }
        let Some(path) =
            self.preview_state.preview.as_ref().and_then(|p| {
                matches!(p.content, PreviewContent::Text { .. }).then(|| p.path.clone())
            })
        else {
            return;
        };
        if self.editing.parked.iter().any(|v| v.document.path == path) && !path.is_file() {
            let focus = self.session.focus;
            self.restore_parked_inline(&path);
            self.session.focus = focus;
            return;
        }
        if !path
            .metadata()
            .is_ok_and(|m| m.is_file() && m.len() <= text::MAX_TEXT_BYTES as u64)
        {
            return;
        }
        let focus = self.session.focus;
        let line = self
            .preview_state
            .navigation
            .pending_source_line
            .unwrap_or_else(|| self.preview_source_line());
        self.open_text_editor(path, line);
        if self.editing.active() {
            self.editing.direct = true;
            self.session.focus = focus;
        }
    }

    pub(super) fn active_editor_path(&self) -> Option<&Path> {
        self.editing
            .view
            .as_ref()
            .map(|v| v.document.path.as_path())
            .or(self.editing.loading_path.as_deref())
    }

    pub(super) fn editor_path_dirty(&self, path: &Path) -> bool {
        // Tabs and tree entries already use the visible workspace root.
        // Only resolve alternate Windows roots here; never turn each tab
        // repaint into a filesystem lookup for ordinary workspace paths.
        #[cfg(windows)]
        let alternate = (!path.starts_with(self.files.root()))
            .then(|| text::editor_path(self.files.root(), path).ok())
            .flatten();
        #[cfg(windows)]
        let path = alternate.as_deref().unwrap_or(path);
        self.editing
            .view
            .iter()
            .chain(&self.editing.parked)
            .any(|v| v.document.path == path && v.dirty())
    }

    pub(super) fn any_editor_dirty(&self) -> bool {
        self.editing
            .view
            .iter()
            .chain(&self.editing.parked)
            .any(TextEditor::dirty)
    }

    // The actual live TextEditor moves between front and shelf; switching files
    // never serializes text or reconstructs history, selection or scroll.
    pub(super) fn park_inline_editor(&mut self) {
        self.suspend_inline_editor(false);
    }

    pub(super) fn suspend_inline_editor(&mut self, keep_unpinned: bool) {
        if self.standalone_editor || !self.editing.in_preview || self.editing.exit_confirmation() {
            return;
        }
        if let Some(mut view) = self.editing.view.take() {
            let path = &view.document.path;
            if keep_unpinned
                || view.revision != 0
                || view.pending_save.is_some()
                || self.workspace_tabs.for_path(path).is_some()
            {
                if view.revision != 0 {
                    self.pin_editor_document(path);
                }
                view.dragging = false;
                view.drag_pointer = None;
                view.last_click = None;
                view.typing_run = None;
                self.editing.parked.push(view);
            }
        }
        self.services.jobs.cancel_key("editor:load");
        self.editing.pending_load = None;
        self.editing.loading_path = None;
        self.editing.search_jump = None;
        self.editing.in_preview = false;
        self.editing.direct = false;
        self.editing.terminal_config = false;
        self.editing.return_focus = None;
        self.editing.closing_tab = None;
        self.editing.return_markdown_code = None;
    }

    fn take_parked_view(&mut self, path: &Path) -> Option<TextEditor> {
        let index = self
            .editing
            .parked
            .iter()
            .position(|v| v.document.path == path)?;
        Some(self.editing.parked.swap_remove(index))
    }

    // Existing users may open a never-saved draft or one no longer on disk.
    pub(super) fn restore_parked_inline(&mut self, path: &Path) -> bool {
        if self.editing.exit_confirmation()
            || !self.editing.parked.iter().any(|v| v.document.path == path)
        {
            return false;
        }
        if self.agent_desktop() {
            self.change_desktop(desktop::Desktop::Files);
        }
        if self.in_git_sidebar() {
            self.leave_git_sidebar();
        }
        self.focus_workspace_input();
        self.park_inline_editor();
        let Some(view) = self.take_parked_view(path) else {
            return false;
        };
        self.editing.return_focus = Some(self.session.focus);
        self.editing.in_preview = true;
        self.editing.direct = true;
        self.session.focus = PaneFocus::Preview;
        self.services.jobs.cancel_key("fs:preview");
        self.preview_state.pending_preview = None;
        self.preview_state.preview_mode = PreviewMode::File;
        let preview = view.preview_snapshot();
        self.preview_state.install_file_preview(path, preview);
        self.preview_state.markdown_code = true;
        self.editing.view = Some(view);
        true
    }

    // Explicit destructive actions are separate from navigation.
    pub(super) fn request_close_editor_path(&mut self, path: &Path) -> bool {
        if self.editing.exit_confirmation() {
            return false;
        }
        if self
            .editing
            .view
            .iter()
            .chain(&self.editing.parked)
            .any(|v| v.document.path == path && v.pending_save.is_some())
        {
            self.session.status = "Saving this document · close after the write completes".into();
            return false;
        }
        let active = self.active_editor_path() == Some(path);
        if !self.editor_path_dirty(path) {
            if active {
                self.close_text_editor();
            } else {
                self.editing.parked.retain(|v| v.document.path != path);
            }
            return true;
        }
        if !active && !self.restore_parked_inline(path) {
            return false;
        }
        self.editing.closing_tab = Some(path.to_path_buf());
        self.request_inline_editor_close(None)
    }

    pub(super) fn request_editor_exit(&mut self) -> bool {
        if self.editing.saving() {
            self.session.status = "Saving documents · wait before leaving the workspace".into();
            return false;
        }
        if self.editing.exit_confirmation() {
            return false;
        }
        if let Some(path) = self
            .editing
            .view
            .iter()
            .chain(&self.editing.parked)
            .find(|v| v.dirty())
            .map(|v| v.document.path.clone())
        {
            self.request_close_editor_path(&path);
            return false;
        }
        true
    }

    pub(super) fn with_draft_preview(&self, disk: Preview) -> Preview {
        if forge_ui::TextLang::from_name(&disk.path.to_string_lossy())
            == forge_ui::TextLang::Markdown
        {
            if let Some(v) = self
                .editing
                .view
                .iter()
                .chain(&self.editing.parked)
                .find(|v| v.document.path == disk.path && v.dirty())
            {
                return v.preview_snapshot();
            }
        }
        disk
    }

    pub(super) fn open_preview_editor(&mut self) {
        if self.editing.direct {
            self.session.focus = PaneFocus::Preview;
            return;
        }
        if self.editing.active() || self.navigation_busy() {
            return;
        }
        let Some(path) = self.preview_state.preview.as_ref().and_then(|preview| {
            matches!(preview.content, PreviewContent::Text { .. }).then(|| preview.path.clone())
        }) else {
            return;
        };
        let line = self.preview_source_line();
        self.open_text_editor(path, line);
        if self.editing.active() && !self.markdown_available() {
            self.editing.direct = true;
        }
    }

    pub(super) fn new_untitled_editor(&mut self) {
        if self.editing.in_preview && !self.editing.exit_confirmation() {
            self.park_inline_editor();
        }
        if self.editing.active() || self.navigation_busy() {
            return;
        }
        match text::untitled_document(self.files.root()) {
            Ok(mut document) => {
                loop {
                    self.editing.next_untitled += 1;
                    let path = self
                        .files
                        .root()
                        .join(format!("Untitled-{}", self.editing.next_untitled));
                    if !path.exists()
                        && !self.editing.parked.iter().any(|v| v.document.path == path)
                    {
                        document.path = path;
                        break;
                    }
                }
                self.close_tools();
                self.dismiss_menu();
                self.editing.return_focus = Some(self.session.focus);
                self.editing.in_preview = true;
                self.editing.direct = true;
                let view = TextEditor::new(document, 1);
                self.pin_editor_document(&view.document.path);
                self.services.jobs.cancel_key("fs:preview");
                self.preview_state.pending_preview = None;
                self.preview_state.preview_mode = PreviewMode::File;
                self.preview_state
                    .install_file_preview(&view.document.path, view.preview_snapshot());
                self.editing.view = Some(view);
                self.session.focus = PaneFocus::Preview;
            }
            Err(error) => self.session.status = format!("New file: {error}"),
        }
    }

    pub(super) fn open_conflict_editor(&mut self, path: PathBuf) {
        self.load_text_editor(path, 1, true);
    }

    fn load_text_editor(&mut self, path: PathBuf, line: usize, conflict: bool) {
        if self.editing.active() || self.navigation_busy() {
            return;
        }
        self.close_tools();
        self.dismiss_menu();
        self.session.write_status = None;

        // Editing a worktree file from Git is navigation into Files, not an
        // editor modal layered over a Git Diff. Otherwise Esc closes the
        // editor and unexpectedly reveals the Git Activity underneath.
        // Preserve Git selection/history for an explicit F2 return.
        if (self.in_git_sidebar() || (conflict && !path.starts_with(self.files.root())))
            && path.is_file()
        {
            self.leave_git_sidebar();
            self.reveal_file_with_focus(path.clone(), line, PaneFocus::List);
        }
        if self.agent_desktop() {
            self.change_desktop(desktop::Desktop::Files);
        }
        self.editing.return_focus = Some(self.session.focus);
        let root = self.files.root().to_path_buf();
        self.editing.terminal_config = false;
        self.editing.in_preview = !self.standalone_editor;
        let initial_x = if self
            .preview_state
            .preview
            .as_ref()
            .is_some_and(|p| p.path == path)
            && self.preview_source_line() == line
        {
            self.preview_state.presentation.preview_scroll_x
        } else {
            0
        };
        self.session.focus = PaneFocus::Preview;
        self.load_editor_document(
            root,
            path,
            line,
            conflict,
            self.editing.in_preview.then_some(initial_x),
        );
    }

    // Configuration is a single explicitly selected file outside the workspace.
    // Use its parent as the editor's containment root; do not switch workspace
    // or suspend Forge, so every existing PTY remains alive.
    pub(super) fn open_terminal_config_editor(&mut self, path: PathBuf) {
        if self.navigation_busy() {
            return;
        }
        let Some(root) = path.parent().map(Path::to_path_buf) else {
            return;
        };
        self.suspend_inline_editor(true);
        if self.editing.active() {
            return;
        }
        self.close_tools();
        self.dismiss_menu();
        self.editing.return_focus = Some(self.session.focus);
        self.editing.terminal_config = true;
        self.load_editor_document(root, path, 1, false, None);
        self.session.status =
            "Edit [terminal.profiles]; agent = true marks custom agents; save to reload".into();
    }

    fn load_editor_document(
        &mut self,
        root: PathBuf,
        path: PathBuf,
        line: usize,
        conflict: bool,
        inline_x: Option<usize>,
    ) {
        // A caller can supply a canonical/short Windows alias for a tab's
        // workspace-visible path. Resolve only on an explicit reopen with
        // parked documents, not in painting or the ordinary load hot path.
        #[cfg(windows)]
        let path = if !self.editing.parked.is_empty()
            && !self.editing.parked.iter().any(|v| v.document.path == path)
        {
            text::editor_path(&root, &path).unwrap_or(path)
        } else {
            path
        };
        if let Some(mut view) = self.take_parked_view(&path) {
            if conflict && !view.conflict_mode {
                view.enable_conflicts(false);
            }
            view.revalidate_clean(&self.services.jobs, root);
            self.editing.view = Some(view);
            return;
        }
        self.editing.loading_path = Some(path.clone());
        self.editing.pending_load = Some(self.services.jobs.spawn(
            JobPriority::High,
            Some("editor:load".into()),
            async move {
                tokio::task::spawn_blocking(move || {
                    let document = text::load(&root, &path)?;
                    // Grammar initialization and splitting large documents
                    // must not block input or the first loading frame.
                    let _ = forge_ui::TextLang::from_name(&path.to_string_lossy());
                    let mut editor = TextEditor::new(document, line);
                    if conflict {
                        editor.enable_conflicts(line == 1);
                    } else if let Some(x) = inline_x {
                        editor.top = editor.row;
                        editor.left = x;
                        editor.col = byte_at_cell(&editor.lines[editor.row], x);
                        editor.follow_cursor = false;
                    }
                    Ok(editor)
                })
                .await?
            },
        ));
    }
    fn close_text_editor(&mut self) {
        self.services.jobs.cancel_key("editor:load");
        self.services.jobs.cancel_key("editor:syntax");
        self.editing.pending_load = None;
        self.editing.loading_path = None;
        self.editing.search_jump = None;
        let closed_tab = self.editing.closing_tab.take();
        self.editing.view = None;
        let closed_config = std::mem::take(&mut self.editing.terminal_config);
        self.editing.in_preview = false;
        let direct = std::mem::take(&mut self.editing.direct);
        self.editing.inline_preview_tab = Rect::default();
        self.editing.inline_code_tab = Rect::default();
        self.editing.save_as = None;
        if self.standalone_editor {
            self.session.should_quit = true;
        }
        if let Some(focus) = self.editing.return_focus.take() {
            if !direct {
                self.session.focus = focus;
            }
        }
        if let Some(code) = self.editing.return_markdown_code.take() {
            self.set_markdown_code(code);
            self.session.focus = PaneFocus::Preview;
        }
        if let Some(id) = closed_tab
            .as_deref()
            .and_then(|p| self.workspace_tabs.for_path(p))
            .map(|tab| tab.id)
        {
            // Run the same neighbor/empty-view transition as a clean tab's ×.
            // The document was already removed, so no second prompt is shown.
            self.handle_workspace_tab_action(workspace_tabs::TabAction::Close(id));
        } else if closed_config {
            self.maybe_open_direct_editor();
        }
    }

    /// Keep a dirty buffer in place until the user explicitly saves or discards.
    pub(super) fn request_inline_editor_close(&mut self, mode: Option<bool>) -> bool {
        if self.editing.save_as.is_some() {
            return false;
        }
        if mode == Some(false) && self.editing.in_preview && !self.editing.exit_confirmation() {
            if let Some(view) = self.editing.view.as_ref() {
                let path = view.document.path.clone();
                let preview = view.preview_snapshot();
                self.services.jobs.cancel_key("fs:preview");
                self.preview_state.pending_preview = None;
                self.preview_state.preview_mode = PreviewMode::File;
                self.preview_state.install_file_preview(&path, preview);
                self.park_inline_editor();
                self.set_markdown_code(false);
                self.session.focus = PaneFocus::Preview;
                return true;
            }
        }
        if self.editing.active_saving() {
            return false;
        }
        if self
            .editing
            .view
            .as_ref()
            .is_some_and(|view| view.confirm_close)
        {
            return false;
        }
        self.editing.return_markdown_code = mode;
        if let Some(view) = &mut self.editing.view {
            if view.dirty() {
                view.confirm_close = true;
                self.session.focus = PaneFocus::Preview;
                return false;
            }
        }
        self.close_text_editor();
        true
    }

    fn save_text_editor(&mut self, close: bool) {
        if self
            .editing
            .view
            .as_ref()
            .is_some_and(|v| v.document.is_untitled() && v.pending_save.is_none())
        {
            self.editing.save_as = Some(String::new());
            return;
        }
        self.save_text_editor_to(close, None);
    }

    fn save_text_editor_to(&mut self, close: bool, path: Option<PathBuf>) {
        if let Some(requested) = path.as_ref() {
            let absolute = self.files.root().join(requested);
            if self
                .editing
                .parked
                .iter()
                .any(|v| v.document.path == absolute)
            {
                if let Some(view) = &mut self.editing.view {
                    view.message =
                        "Another open document already owns that path. Draft retained".into();
                    view.confirm_close = false;
                }
                return;
            }
        }
        let Some(view) = &mut self.editing.view else {
            return;
        };
        if view.pending_save.is_none() && !view.dirty() && !view.document.is_new() {
            view.confirm_close = false;
            view.message = "Saved".into();
            if close {
                self.close_text_editor();
            }
            return;
        }
        let value = view.value();
        if self.editing.terminal_config {
            if let Err(error) = Config::parse(&value) {
                view.message = format!("Invalid config: {error}");
                view.confirm_close = false;
                return;
            }
            view.config_document = true;
        }
        let intent = SaveIntent {
            value,
            revision: view.revision,
            close,
            destination: path.map(|p| (self.files.root().to_path_buf(), p)),
        };
        view.start_save(&self.services.jobs, intent);
    }
    pub(super) fn poll_editor(&mut self) {
        if let Some(Err(error)) = self.editing.poll_load() {
            self.session.status = format!("Text editor error: {error}");
            self.close_text_editor();
        }
        // Pin on the first actual change (keyboard, paste, cut, or conflict
        // action), not on a focus/selection change.
        if let Some(path) = self
            .editing
            .view
            .as_ref()
            .filter(|v| self.editing.in_preview && v.revision != 0)
            .filter(|v| self.workspace_tabs.for_path(&v.document.path).is_none())
            .map(|v| v.document.path.clone())
        {
            self.pin_editor_document(&path);
        }
        while let Some(receipt) = self.editing.poll_save(&self.services.jobs) {
            let saved = match receipt {
                Ok(saved) => saved,
                Err(error) => {
                    self.editing.return_markdown_code = None;
                    self.session.status = error;
                    continue;
                }
            };
            if saved.previous_path != saved.path {
                self.rename_editor_tab(&saved.previous_path, &saved.path);
                if let Some(view) = self
                    .editing
                    .view
                    .as_ref()
                    .filter(|v| v.document.path == saved.path)
                {
                    let preview = view.preview_snapshot();
                    self.preview_state
                        .install_file_preview(&saved.path, preview);
                }
                if self.editing.closing_tab.as_deref() == Some(&saved.previous_path) {
                    self.editing.closing_tab = Some(saved.path.clone());
                }
            }
            let foreground = self.active_editor_path() == Some(saved.path.as_path());
            self.session.status = format!("Saved {}", saved.path.display());
            if saved.terminal_config {
                match Config::load_checked() {
                    Ok(config) => {
                        self.config.terminal = config.terminal;
                        self.shell_profiles = None;
                        self.shell_discovery = None;
                        self.session.status = "Shell profiles reloaded".into();
                    }
                    Err(error) => self.session.status = error,
                }
            } else if !self.standalone_editor {
                if foreground && !self.agent_desktop() {
                    self.on_workspace_change(workspace_changes::WorkspaceChange::FileSaved);
                    self.refresh_blame_in_place();
                } else {
                    // A background receipt must not reveal the old path,
                    // change workbench/SCM selection, or steal focus.
                    self.invalidate_search_cache();
                    self.refresh_tree_in_place();
                    self.request_status();
                }
            }
            if saved.close && foreground {
                self.close_text_editor();
            } else if saved.close {
                self.editing
                    .parked
                    .retain(|v| v.document.path != saved.path);
                self.forget_editor_tab(&saved.path);
            }
        }
    }
    pub(super) fn handle_editor_paste(&mut self, value: &str) {
        if let Some(path) = &mut self.editing.save_as {
            path.extend(value.chars().filter(|ch| !ch.is_control()));
            return;
        }
        if let Some(view) = &mut self.editing.view {
            if !view.confirm_close {
                if view.goto_line.is_some() {
                    view.goto_input(value);
                    return;
                }
                view.follow_cursor = true;
                if view.find.as_ref().is_some_and(|find| find.open) {
                    view.find_paste(value);
                } else {
                    view.insert(value);
                }
            }
        }
    }
    pub(super) fn handle_editor_key(&mut self, mut key: KeyEvent) {
        if key
            .state
            .contains(crossterm::event::KeyEventState::LEGACY_BACKSPACE)
            && key.code == KeyCode::Char('h')
            && key.modifiers == KeyModifiers::CONTROL
        {
            key = KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE);
        }
        if let Some(path) = &mut self.editing.save_as {
            match (key.code, key.modifiers) {
                (KeyCode::Esc, _) => {
                    self.editing.save_as = None;
                    if let Some(view) = &mut self.editing.view {
                        view.confirm_close = false;
                    }
                    self.editing.return_markdown_code = None;
                }
                (KeyCode::Enter, _) if !path.trim().is_empty() => {
                    let destination = PathBuf::from(path.trim());
                    self.editing.save_as = None;
                    let close = self.editing.view.as_ref().is_some_and(|v| v.confirm_close);
                    self.save_text_editor_to(close, Some(destination));
                }
                (KeyCode::Backspace, _) => {
                    path.pop();
                }
                (KeyCode::Char('v'), KeyModifiers::CONTROL) => {
                    if let Some(value) = read_editor_clipboard(&mut self.editing.system_clipboard) {
                        path.extend(value.chars().filter(|ch| !ch.is_control()));
                    }
                }
                (KeyCode::Char(ch), modifiers)
                    if !modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
                        && !ch.is_control() =>
                {
                    path.push(ch);
                }
                _ => {}
            }
            return;
        }
        if key.code == KeyCode::F(4) && key.modifiers.is_empty() {
            self.keys.open = true;
            return;
        }
        let Some(mapped) = self.keys.remap(key, true) else {
            return;
        };
        key = mapped;
        key = match (key.code, key.modifiers) {
            (KeyCode::Insert, KeyModifiers::CONTROL) => {
                KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)
            }
            (KeyCode::Insert, KeyModifiers::SHIFT) => {
                KeyEvent::new(KeyCode::Char('v'), KeyModifiers::CONTROL)
            }
            (KeyCode::Delete, KeyModifiers::SHIFT) => {
                KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL)
            }
            _ => key,
        };
        if self
            .editing
            .view
            .as_ref()
            .is_some_and(|v| v.goto_line.is_some())
        {
            if key.code == KeyCode::Char('v') && key.modifiers == KeyModifiers::CONTROL {
                let value = read_editor_clipboard(&mut self.editing.system_clipboard)
                    .unwrap_or_else(|| self.editing.clipboard.clone());
                self.editing.view.as_mut().unwrap().goto_input(&value);
            } else {
                self.editing.view.as_mut().unwrap().goto_key(key);
            }
            return;
        }
        if !self.editing.exit_confirmation() {
            if key.modifiers == KeyModifiers::CONTROL
                && key.code == KeyCode::Char('n')
                && (self.editing.in_preview || self.standalone_editor)
            {
                self.enable_document_tabs();
                self.new_untitled_editor();
                return;
            }
            if self.dispatch_editor_command(key) {
                return;
            }
        }
        let Some(view) = &mut self.editing.view else {
            if key.code == KeyCode::Esc && !self.editing.direct {
                self.close_text_editor();
            }
            return;
        };
        view.dragging = false;
        view.drag_pointer = None;
        // Keyboard input resumes caret following after wheel scrolling.
        view.follow_cursor = true;
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if !matches!(
            key.code,
            KeyCode::Up | KeyCode::Down | KeyCode::PageUp | KeyCode::PageDown
        ) || key.modifiers.contains(KeyModifiers::ALT)
        {
            view.preferred_col = None;
        }
        if !matches!(key.code, KeyCode::Char(_))
            || ctrl
            || key
                .modifiers
                .intersects(KeyModifiers::ALT | KeyModifiers::SHIFT)
        {
            view.typing_run = None;
        }
        if ctrl && key.code == KeyCode::Char('s') {
            let close = view.confirm_close;
            self.save_text_editor(close);
            return;
        }
        if view.confirm_close {
            match key.code {
                // Do not let an accidental Enter silently throw away a draft.
                // Ctrl+D selects a word in the editor; pressing it again in
                // this confirmation must never discard the document.
                KeyCode::Char('d' | 'D')
                    if key.modifiers.is_empty() || key.modifiers == KeyModifiers::SHIFT =>
                {
                    self.close_text_editor()
                }
                KeyCode::Enter | KeyCode::Esc => {
                    view.confirm_close = false;
                    self.editing.return_markdown_code = None;
                    self.editing.closing_tab = None;
                }
                _ => {}
            }
            return;
        }
        if self.standalone_editor && ctrl && key.code == KeyCode::Char('o') {
            self.open_editor_workspace();
            return;
        }
        if key.modifiers == KeyModifiers::CONTROL && key.code == KeyCode::Char('g') {
            view.open_goto_line();
            return;
        }
        if key.modifiers == KeyModifiers::CONTROL && key.code == KeyCode::Char('f') {
            view.open_find(false);
            return;
        }
        if key.modifiers == KeyModifiers::CONTROL && key.code == KeyCode::Char('r') {
            view.open_find(true);
            return;
        }
        if view.find.as_ref().is_some_and(|f| f.open) && ctrl {
            match key.code {
                KeyCode::Char('c' | 'x') => {
                    let f = view.find.as_mut().unwrap();
                    let (field, cursor) = f.active_mut();
                    if let Some(range) = cursor.selection() {
                        let text = field[range].to_owned();
                        self.editing.clipboard = text.clone();
                        self.editing.clipboard_line = false;
                        write_editor_clipboard(&mut self.editing.system_clipboard, &text);
                        if key.code == KeyCode::Char('x') {
                            cursor.replace(field, "");
                            if !f.replace_field {
                                view.refresh_find();
                            }
                        }
                    }
                    return;
                }
                KeyCode::Char('v') => {
                    let text = read_editor_clipboard(&mut self.editing.system_clipboard)
                        .unwrap_or_else(|| self.editing.clipboard.clone());
                    view.find_paste(&text);
                    return;
                }
                _ => {}
            }
        }
        if view.find_key(key) {
            return;
        }
        if key.code == KeyCode::F(3)
            && matches!(key.modifiers, KeyModifiers::NONE | KeyModifiers::SHIFT)
            && view.repeat_find(key.modifiers == KeyModifiers::SHIFT)
        {
            return;
        }
        if key.code == KeyCode::F(3)
            && key.modifiers.is_empty()
            && self.editing.in_preview
            && matches!(
                forge_ui::TextLang::from_name(&view.document.path.to_string_lossy()),
                forge_ui::TextLang::Markdown
            )
        {
            self.request_inline_editor_close(Some(false));
            return;
        }
        if view.conflict_mode && key.modifiers == KeyModifiers::ALT {
            let action = match key.code {
                KeyCode::Up => Some(ConflictAction::Previous),
                KeyCode::Down => Some(ConflictAction::Next),
                KeyCode::Char('1') => Some(ConflictAction::Current),
                KeyCode::Char('2') => Some(ConflictAction::Incoming),
                KeyCode::Char('3') => Some(ConflictAction::Both),
                KeyCode::Char('4') => Some(ConflictAction::Base),
                _ => None,
            };
            if let Some(action) = action {
                view.apply_conflict(action);
                return;
            }
        }
        if key.code == KeyCode::Esc && view.selection().is_some() {
            view.anchor = None;
            view.dragging = false;
            view.message = "Selection cleared".into();
            return;
        }
        if key.code == KeyCode::Esc && (self.editing.direct || self.standalone_editor) {
            return;
        }
        if key.code == KeyCode::Esc || (ctrl && matches!(key.code, KeyCode::Char('q'))) {
            if view.pending_save.is_some() {
                view.message = "Saving this document · close after the write completes".into();
            } else if view.dirty() {
                self.editing.closing_tab = Some(view.document.path.clone());
                view.confirm_close = true;
            } else {
                self.editing.closing_tab = Some(view.document.path.clone());
                self.close_text_editor();
            }
            return;
        }
        if ctrl {
            match key.code {
                KeyCode::Char('d') if key.modifiers == KeyModifiers::CONTROL => {
                    view.select_word();
                    return;
                }
                KeyCode::Char('a') => {
                    view.select_all();
                    return;
                }
                KeyCode::Char('c' | 'x') => {
                    let whole_line = view.selection().is_none();
                    let line_text = whole_line.then(|| format!("{}\n", view.lines[view.row]));
                    if whole_line && key.code == KeyCode::Char('x') {
                        view.select_line();
                    }
                    let Some(text) = line_text.or_else(|| view.selected_text()) else {
                        view.message = "Select text first · Shift+arrows or mouse drag".into();
                        return;
                    };
                    self.editing.clipboard = text.clone();
                    self.editing.clipboard_line = whole_line;
                    let native = write_editor_clipboard(&mut self.editing.system_clipboard, &text);
                    if key.code == KeyCode::Char('x') {
                        view.delete_selection();
                    }
                    view.message = if native {
                        "Copied to clipboard"
                    } else {
                        "Copied within Forge · terminal clipboard requested · Ctrl-V Paste"
                    }
                    .into();
                    return;
                }
                KeyCode::Char('v') => {
                    let text = read_editor_clipboard(&mut self.editing.system_clipboard)
                        .unwrap_or_else(|| self.editing.clipboard.clone());
                    if text.is_empty() {
                        view.message =
                            "Clipboard empty · use terminal Paste for external text".into();
                    } else {
                        if self.editing.clipboard_line
                            && text == self.editing.clipboard
                            && view.selection().is_none()
                        {
                            view.col = 0;
                        }
                        view.insert(&text);
                    }
                    return;
                }
                _ => {}
            }
        }
        if key.modifiers == KeyModifiers::ALT {
            match key.code {
                KeyCode::Up => {
                    view.move_lines(true);
                    return;
                }
                KeyCode::Down => {
                    view.move_lines(false);
                    return;
                }
                _ => {}
            }
        }
        let movement = matches!(
            key.code,
            KeyCode::Left
                | KeyCode::Right
                | KeyCode::Up
                | KeyCode::Down
                | KeyCode::Home
                | KeyCode::End
                | KeyCode::PageUp
                | KeyCode::PageDown
        );
        if movement {
            if key.modifiers.contains(KeyModifiers::SHIFT) {
                view.anchor.get_or_insert((view.row, view.col));
            } else {
                if let Some((start, end)) = view.selection() {
                    if matches!(key.code, KeyCode::Left | KeyCode::Right) && !ctrl {
                        let (row, col) = if key.code == KeyCode::Left {
                            start
                        } else {
                            end
                        };
                        view.row = row;
                        view.col = col;
                        view.anchor = None;
                        return;
                    }
                }
                view.anchor = None;
            }
        }
        match key.code {
            KeyCode::Char('z') if ctrl => view.undo(false),
            KeyCode::Char('y') if ctrl => view.undo(true),
            KeyCode::Char(c) if !ctrl && !key.modifiers.contains(KeyModifiers::ALT) => {
                view.insert(&c.to_string())
            }
            KeyCode::Enter => view.newline(),
            KeyCode::Tab if key.modifiers.contains(KeyModifiers::SHIFT) => view.indent_lines(true),
            KeyCode::BackTab => view.indent_lines(true),
            KeyCode::Tab => view.indent_lines(false),
            KeyCode::Backspace if ctrl => view.delete_word(true),
            KeyCode::Delete if ctrl => view.delete_word(false),
            KeyCode::Backspace => view.smart_backspace(),
            KeyCode::Delete => view.delete(),
            KeyCode::Left => {
                if ctrl {
                    view.col = word_start(&view.lines[view.row], view.col);
                } else if view.col > 0 {
                    view.col = grapheme_prev(&view.lines[view.row], view.col);
                } else if view.row > 0 {
                    view.row -= 1;
                    view.col = view.lines[view.row].len();
                }
            }
            KeyCode::Right => {
                if ctrl {
                    view.col = word_end(&view.lines[view.row], view.col);
                } else if view.col < view.lines[view.row].len() {
                    view.col = grapheme_next(&view.lines[view.row], view.col);
                } else if view.row + 1 < view.lines.len() {
                    view.row += 1;
                    view.col = 0;
                }
            }
            KeyCode::Up => view.up_down(-1),
            KeyCode::Down => view.up_down(1),
            KeyCode::PageUp => view.up_down(-(view.viewport.height.max(1) as isize)),
            KeyCode::PageDown => view.up_down(view.viewport.height.max(1) as isize),
            KeyCode::Home => {
                if ctrl {
                    view.row = 0;
                    view.col = 0;
                } else {
                    view.smart_home();
                }
            }
            KeyCode::End => {
                if ctrl {
                    view.row = view.lines.len() - 1;
                }
                view.col = view.lines[view.row].len();
            }
            _ => {}
        }
    }
    pub(super) fn editor_selection_autoscroll_active(&self) -> bool {
        if self.modal_owner() != Some(crate::input_router::KeyOwner::Editor) {
            return false;
        }
        self.editing.view.as_ref().is_some_and(|view| {
            if !view.dragging || view.confirm_close || view.viewport.is_empty() {
                return false;
            }
            let Some((_, y)) = view.drag_pointer else {
                return false;
            };
            let max_top = view
                .lines
                .len()
                .saturating_sub(view.viewport.height as usize);
            match crate::preview_selection::edge_scroll_direction(view.viewport, y) {
                -1 => view.top > 0,
                1 => view.top < max_top,
                _ => false,
            }
        })
    }

    pub(super) fn tick_editor_selection_autoscroll(&mut self) {
        if !self.editor_selection_autoscroll_active() {
            return;
        }
        let view = self.editing.view.as_mut().unwrap();
        let (x, y) = view.drag_pointer.unwrap();
        let direction = crate::preview_selection::edge_scroll_direction(view.viewport, y);
        let max_top = view
            .lines
            .len()
            .saturating_sub(view.viewport.height as usize);
        view.top = view.top.saturating_add_signed(direction).min(max_top);
        view.extend_mouse_selection(x, y);
    }

    pub(super) fn handle_editor_mouse(&mut self, mouse: MouseEvent) {
        if self.editing.save_as.is_some()
            || self
                .editing
                .view
                .as_ref()
                .is_some_and(|v| v.goto_line.is_some())
        {
            return;
        }
        if self.editing.in_preview && mouse.kind == MouseEventKind::Down(MouseButton::Left) {
            let point = (mouse.column, mouse.row).into();
            let mode = if self.editing.inline_preview_tab.contains(point) {
                Some(false)
            } else if self.editing.inline_code_tab.contains(point) {
                Some(true)
            } else {
                None
            };
            if let Some(code) = mode {
                self.request_inline_editor_close(Some(code));
                return;
            }
        }
        let Some(view) = &mut self.editing.view else {
            return;
        };
        if view.confirm_close {
            return;
        }
        if let Some(hit) = view
            .find
            .as_ref()
            .filter(|f| f.open)
            .and_then(|f| f.bar.hit((mouse.column, mouse.row).into()))
        {
            use crate::find_bar::Hit;
            if mouse.kind == MouseEventKind::Down(MouseButton::Left) {
                match hit {
                    Hit::Field { replacement, cell } => {
                        let f = view.find.as_mut().unwrap();
                        f.replace_field = replacement;
                        let (field, cursor) = f.active_mut();
                        cursor.move_to(
                            byte_at_cell(field, cell),
                            mouse.modifiers.contains(KeyModifiers::SHIFT),
                        );
                    }
                    Hit::Action(action) => view.apply_find_panel_action(action),
                    Hit::Background => {}
                }
            }
            return;
        }
        if mouse.kind == MouseEventKind::Down(MouseButton::Left) {
            if let Some((_, action, target)) = view
                .conflict_hits
                .iter()
                .find(|(rect, _, _)| rect.contains((mouse.column, mouse.row).into()))
                .copied()
            {
                if let Some(start) = target.filter(|_| {
                    matches!(
                        action,
                        ConflictAction::Current | ConflictAction::Incoming | ConflictAction::Both
                    )
                }) {
                    if !view.conflicts().iter().any(|b| b.start == start) {
                        return;
                    }
                    view.row = start;
                    view.col = 0;
                }
                view.apply_conflict(action);
                return;
            }
        }
        if let Some(drag) = view.scrollbar_drag {
            match mouse.kind {
                MouseEventKind::Drag(MouseButton::Left) => {
                    let bar = forge_ui::VerticalScrollbar::new(
                        view.scrollbar,
                        view.top,
                        view.lines.len(),
                    );
                    if let Some(top) = bar.scroll_at(mouse.row, drag) {
                        view.top = top;
                        view.follow_cursor = false;
                    }
                    return;
                }
                MouseEventKind::Up(MouseButton::Left) => {
                    let bar = forge_ui::VerticalScrollbar::new(
                        view.scrollbar,
                        view.top,
                        view.lines.len(),
                    );
                    if let Some(top) = bar.scroll_at(mouse.row, drag) {
                        view.top = top;
                        view.follow_cursor = false;
                    }
                    view.scrollbar_drag = None;
                    return;
                }
                MouseEventKind::Down(MouseButton::Left) => {
                    view.scrollbar_drag = None;
                }
                _ => {}
            }
        }
        if mouse.kind == MouseEventKind::Down(MouseButton::Left) {
            let bar = forge_ui::VerticalScrollbar::new(view.scrollbar, view.top, view.lines.len());
            if let Some(drag) = bar.begin_drag(mouse.column, mouse.row) {
                if let Some(top) = bar.scroll_at(mouse.row, drag) {
                    view.top = top;
                    view.follow_cursor = false;
                }
                view.scrollbar_drag = Some(drag);
                view.dragging = false;
                view.drag_pointer = None;
                return;
            }
        }
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left)
                if view.viewport.contains((mouse.column, mouse.row).into()) =>
            {
                view.follow_cursor = true;
                view.preferred_col = None;
                if !mouse.modifiers.contains(KeyModifiers::SHIFT) {
                    view.anchor = None;
                } else {
                    view.anchor.get_or_insert((view.row, view.col));
                }
                view.row =
                    (view.top + (mouse.row - view.viewport.y) as usize).min(view.lines.len() - 1);
                view.col = byte_at_cell(
                    &view.lines[view.row],
                    view.left + (mouse.column - view.viewport.x) as usize,
                );
                view.anchor.get_or_insert((view.row, view.col));
                view.dragging = true;
                view.drag_pointer = None;
                view.typing_run = None;
                if let Some(find) = view.find.as_mut() {
                    find.origin = None;
                    find.open = false;
                }
                let now = std::time::Instant::now();
                let clicks = match view.last_click {
                    Some((when, x, y, count))
                        if now.duration_since(when) < Duration::from_millis(450)
                            && x == mouse.column
                            && y == mouse.row
                            && !mouse.modifiers.contains(KeyModifiers::SHIFT) =>
                    {
                        (count % 3) + 1
                    }
                    _ => 1,
                };
                view.last_click = Some((now, mouse.column, mouse.row, clicks));
                match clicks {
                    2 => {
                        view.select_word();
                        view.dragging = false;
                    }
                    3 => {
                        view.select_line();
                        view.dragging = false;
                    }
                    _ => {}
                }
            }
            MouseEventKind::Drag(MouseButton::Left)
                if view.dragging && view.viewport.width > 0 && view.viewport.height > 0 =>
            {
                view.drag_pointer = Some((mouse.column, mouse.row));
                view.extend_mouse_selection(mouse.column, mouse.row);
                if crate::preview_selection::edge_scroll_direction(view.viewport, mouse.row) != 0 {
                    self.selection_scroll_notify.notify_one();
                }
            }
            MouseEventKind::Up(MouseButton::Left) => {
                if view.dragging && !view.viewport.is_empty() {
                    view.extend_mouse_selection(mouse.column, mouse.row);
                }
                view.dragging = false;
                view.drag_pointer = None;
            }
            MouseEventKind::ScrollLeft
            | MouseEventKind::ScrollRight
            | MouseEventKind::ScrollUp
            | MouseEventKind::ScrollDown
                if view.viewport.contains((mouse.column, mouse.row).into())
                    && (matches!(
                        mouse.kind,
                        MouseEventKind::ScrollLeft | MouseEventKind::ScrollRight
                    ) || mouse.modifiers.contains(KeyModifiers::SHIFT)) =>
            {
                view.pan_horizontal(matches!(
                    mouse.kind,
                    MouseEventKind::ScrollRight | MouseEventKind::ScrollDown
                ));
            }
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                // Pan the viewport; never move the caret or selection anchor.
                let max_top = view
                    .lines
                    .len()
                    .saturating_sub(view.viewport.height.max(1) as usize);
                view.top = match mouse.kind {
                    MouseEventKind::ScrollUp => view.top.saturating_sub(3),
                    _ => view.top.saturating_add(3).min(max_top),
                };
                view.follow_cursor = false;
            }
            _ => {}
        }
    }
}

// Build borrowed style runs for the horizontal viewport. Work and allocations
// after locating its left edge depend on screen width, not source-line length.
pub(super) fn editor_line<'a>(
    source: &'a str,
    colored: Option<&Line<'_>>,
    selection: Option<std::ops::Range<usize>>,
    left: usize,
    width: usize,
    highlight: Style,
) -> (Line<'a>, u16) {
    if width == 0 {
        return (Line::default(), 0);
    }
    let start = byte_at_cell(source, left);
    let start_cell = display_width(&source[..start]);
    let mut cell = start_cell;
    let mut syntax = colored.into_iter().flat_map(|line| line.spans.iter());
    let mut syntax_end = 0;
    let mut syntax_style = Style::default();
    let mut spans = Vec::new();
    let mut run_start = start;
    let mut run_end = start;
    let mut run_style = Style::default();
    for (offset, g) in source[start..].grapheme_indices(true) {
        let byte = start + offset;
        if cell >= left + width && grapheme_width(g) > 0 {
            break;
        }
        while byte >= syntax_end {
            let Some(span) = syntax.next() else { break };
            syntax_end += span.content.len();
            syntax_style = span.style;
        }
        let style = if selection
            .as_ref()
            .is_some_and(|range| range.contains(&byte))
        {
            highlight
        } else {
            syntax_style
        };
        if style != run_style || g == "\t" {
            if run_start < byte {
                spans.push(Span::styled(&source[run_start..byte], run_style));
            }
            run_start = byte;
            run_style = style;
        }
        run_end = byte + g.len();
        if g == "\t" {
            spans.push(Span::styled("    ", style));
            run_start = run_end;
        }
        cell += grapheme_width(g);
    }
    if run_start < run_end {
        spans.push(Span::styled(&source[run_start..run_end], run_style));
    }
    if cell < left + width
        && selection
            .as_ref()
            .is_some_and(|range| range.contains(&source.len()))
    {
        spans.push(Span::styled(" ", highlight));
    }
    (
        Line::from(spans),
        (left - start_cell).min(u16::MAX as usize) as u16,
    )
}

fn matching_bracket(
    lines: &[String],
    row: usize,
    col: usize,
) -> Option<((usize, usize), (usize, usize))> {
    let line = lines.get(row)?;
    let bytes = line.as_bytes();
    let pick = |b: u8| matches!(b, b'(' | b')' | b'[' | b']' | b'{' | b'}');
    let idx = if col < bytes.len() && pick(bytes[col]) {
        col
    } else if col > 0 && col <= bytes.len() && pick(bytes[col - 1]) {
        col - 1
    } else {
        return None;
    };
    let (open, close, forward) = match bytes[idx] {
        b'(' => (b'(', b')', true),
        b'[' => (b'[', b']', true),
        b'{' => (b'{', b'}', true),
        b')' => (b'(', b')', false),
        b']' => (b'[', b']', false),
        b'}' => (b'{', b'}', false),
        _ => return None,
    };
    let mut depth = 0usize;
    if forward {
        let end_row = (row + 500).min(lines.len());
        for (r, text) in lines.iter().enumerate().take(end_row).skip(row) {
            let start = if r == row { idx } else { 0 };
            for (c, &b) in text.as_bytes().iter().enumerate().skip(start) {
                if b == open {
                    depth += 1;
                } else if b == close {
                    depth -= 1;
                    if depth == 0 {
                        return Some(((row, idx), (r, c)));
                    }
                }
            }
        }
    } else {
        let start_row = row.saturating_sub(500);
        for r in (start_row..=row).rev() {
            let text = lines[r].as_bytes();
            let end = if r == row { idx + 1 } else { text.len() };
            for c in (0..end).rev() {
                let b = text[c];
                if b == close {
                    depth += 1;
                } else if b == open {
                    depth -= 1;
                    if depth == 0 {
                        return Some(((row, idx), (r, c)));
                    }
                }
            }
        }
    }
    None
}

pub(super) fn draw_editor(frame: &mut Frame<'_>, area: Rect, app: &mut App, p: Palette) {
    frame.render_widget(Clear, area);
    let inline = app.editing.in_preview;
    let direct = app.editing.direct;
    let focused = app.session.focus == PaneFocus::Preview || !direct;
    let scrollbar_pointer = app.scrollbar_pointer;
    let inline_blame = app
        .config
        .git
        .blame
        .show_inline
        .then(|| {
            app.current_blame()
                .map(|(blame, line)| (blame.clone(), line))
        })
        .flatten();
    app.editing.inline_preview_tab = Rect::default();
    app.editing.inline_code_tab = Rect::default();
    if inline {
        frame
            .buffer_mut()
            .set_style(area, Style::default().fg(p.fg).bg(p.bg));
    }
    let saving = app.editing.active_saving();
    let save_as = app.editing.save_as.clone();
    let binding_help = app.keys.editor_help();
    let binding_help = if app.standalone_editor {
        format!("Ctrl+Q Quit · Ctrl+O Workspace · {binding_help}")
    } else {
        binding_help
    };
    let close_help = format!(
        "Unsaved · Enter/Esc Keep editing · {} Save & close · D Discard & close",
        app.keys.action_key("save")
    );
    let Some(view) = &mut app.editing.view else {
        let loading = Paragraph::new("Loading text… · Esc cancel");
        frame.render_widget(
            if inline {
                loading.style(Style::default().fg(p.fg_dim).bg(p.bg))
            } else {
                loading.block(
                    Block::default()
                        .borders(Borders::ALL)
                        .title(" Text editor "),
                )
            },
            area,
        );
        return;
    };
    let title = format!(
        " Edit {}{} ",
        view.document
            .path
            .strip_prefix(app.files.root())
            .unwrap_or(&view.document.path)
            .display(),
        if view.dirty() { " *" } else { "" }
    );
    let inner = if inline {
        let untitled = view.document.is_untitled();
        let markdown = matches!(
            forge_ui::TextLang::from_name(&view.document.path.to_string_lossy()),
            forge_ui::TextLang::Markdown
        );
        let show_modes = area.width >= 24 && !untitled && markdown;
        let mode_width = if show_modes { 16 } else { 0 };
        let path = view
            .document
            .path
            .strip_prefix(app.files.root())
            .unwrap_or(&view.document.path);
        let has_subdir = !untitled
            && path
                .parent()
                .is_some_and(|parent| !parent.as_os_str().is_empty());
        let show_header = untitled || show_modes || has_subdir;
        let heading_rows = if show_header { area.height.min(1) } else { 0 };
        if heading_rows > 0 {
            let title_rect = Rect::new(area.x, area.y, area.width.saturating_sub(mode_width), 1);
            let breadcrumb = if untitled {
                " Untitled".to_owned()
            } else {
                format!(" {}", path.display())
            };
            let mut header_spans = vec![Span::styled(
                breadcrumb,
                Style::default().fg(p.fg_dim).bg(p.bg),
            )];
            if view.dirty() {
                header_spans.push(Span::styled(
                    " *",
                    Style::default()
                        .fg(p.accent)
                        .bg(p.bg)
                        .add_modifier(Modifier::BOLD),
                ));
            }
            frame.render_widget(
                Paragraph::new(Line::from(header_spans)).style(Style::default().bg(p.bg)),
                title_rect,
            );
            if show_modes {
                let mut x = title_rect.right();
                let preview = Rect::new(x, area.y, 9, 1);
                app.editing.inline_preview_tab = preview;
                frame.render_widget(
                    Paragraph::new(" Preview ").style(Style::default().fg(p.fg_dim).bg(p.bg)),
                    preview,
                );
                x = preview.right();
                frame.render_widget(
                    Paragraph::new(" Edit ").style(
                        Style::default()
                            .fg(p.on_accent)
                            .bg(p.selection)
                            .add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
                    ),
                    Rect::new(x, area.y, area.right().saturating_sub(x), 1),
                );
            }
        }
        Rect::new(
            area.x,
            area.y + heading_rows,
            area.width,
            area.height.saturating_sub(heading_rows),
        )
    } else {
        let block = Block::default()
            .borders(Borders::ALL)
            .title(title)
            .style(Style::default().fg(p.fg).bg(p.bg));
        let inner = block.inner(area);
        frame.render_widget(block, area);
        inner
    };
    view.conflict_hits.clear();
    let conflict_blocks = if view.conflict_mode {
        view.conflicts().to_vec()
    } else {
        Vec::new()
    };
    let active = if view.conflict_mode {
        view.active_conflict()
    } else {
        None
    };
    let mut inner = inner;
    if view.conflict_mode && inner.height >= 5 {
        let has_base = active.is_some_and(|i| conflict_blocks[i].base.is_some());
        let label = if conflict_blocks.is_empty() {
            "No complete conflicts · Review & save, then stage".to_owned()
        } else {
            format!(
                "Conflict {}/{} · Alt+↑/↓  Alt+1/2/3{}",
                active.map_or(0, |i| i + 1),
                conflict_blocks.len(),
                if has_base { "/4 Base" } else { "" }
            )
        };
        frame.render_widget(
            Paragraph::new(label).style(Style::default().fg(p.warning)),
            Rect::new(inner.x, inner.y, inner.width, 1),
        );
        if !conflict_blocks.is_empty() {
            let compact = inner.width < 70;
            let buttons = [
                (" Prev ", ConflictAction::Previous),
                (" Next ", ConflictAction::Next),
                (
                    if compact {
                        " Current "
                    } else {
                        " Accept Current "
                    },
                    ConflictAction::Current,
                ),
                (
                    if compact {
                        " Incoming "
                    } else {
                        " Accept Incoming "
                    },
                    ConflictAction::Incoming,
                ),
                (
                    if compact { " Both " } else { " Accept Both " },
                    ConflictAction::Both,
                ),
                (" Base ", ConflictAction::Base),
            ];
            let mut x = inner.x;
            for (label, action) in buttons {
                if action == ConflictAction::Base && !has_base {
                    continue;
                }
                let width = label.len() as u16;
                if x.saturating_add(width) > inner.right() {
                    break;
                }
                let rect = Rect::new(x, inner.y + 1, width, 1);
                let enabled = !view.confirm_close
                    && (active.is_some()
                        || matches!(action, ConflictAction::Previous | ConflictAction::Next));
                frame.render_widget(
                    Paragraph::new(label).style(
                        Style::default()
                            .fg(if enabled { p.accent } else { p.fg_dim })
                            .add_modifier(Modifier::BOLD),
                    ),
                    rect,
                );
                if enabled {
                    view.conflict_hits.push((
                        rect,
                        action,
                        active.map(|i| conflict_blocks[i].start),
                    ));
                }
                x += width;
            }
        }
        inner.y += 2;
        inner.height -= 2;
    }
    let find_open = view.find.as_ref().is_some_and(|find| find.open);
    let compact_footer = inline
        && !view.confirm_close
        && !find_open
        && view.goto_line.is_none()
        && save_as.is_none();
    let footer_height = if compact_footer {
        1
    } else if inner.height > 2 {
        2
    } else {
        1
    };
    let num_width = view.lines.len().max(1).to_string().len().max(3);
    let est_gutter = (if inline && !view.conflict_mode {
        num_width + 3
    } else {
        view.lines.len().to_string().len() + 2
    })
    .min(inner.width.saturating_sub(1) as usize) as u16;
    let est_text_width = inner.width.saturating_sub(est_gutter + 1) as usize;
    let inline_blame_fits_full = inline_blame.as_ref().is_some_and(|(blame, _)| {
        if find_open || view.confirm_close {
            return false;
        }
        let full_label = if blame.uncommitted() {
            "Uncommitted changes".to_owned()
        } else {
            format!(
                "{} · {} · {} {}",
                blame.author,
                super::blame::relative_time(blame.time),
                &blame.oid[..blame.oid.len().min(8)],
                blame.summary
            )
        };
        let line_cells = display_width(&view.lines[view.row]).saturating_sub(view.left);
        let cursor_cells = display_width(&view.lines[view.row][..view.col])
            .saturating_sub(view.left)
            .saturating_add(1);
        let end_cells = line_cells.max(cursor_cells);
        let avail = est_text_width.saturating_sub(end_cells.saturating_add(3));
        unicode_width::UnicodeWidthStr::width(full_label.as_str()) <= avail
    });
    let blame_rows = if inline_blame.is_some()
        && !inline_blame_fits_full
        && !view.confirm_close
        && inner.height > footer_height + 2
    {
        1
    } else {
        0
    };
    let rows = Layout::vertical([
        Constraint::Min(0),
        Constraint::Length(blame_rows),
        Constraint::Length(footer_height),
    ])
    .split(inner);
    let gutter = est_gutter.min(rows[0].width.saturating_sub(1));
    let scrollbar_lane = (rows[0].width > gutter + 3 && rows[0].height >= 3)
        .then(|| Rect::new(rows[0].right() - 1, rows[0].y, 1, rows[0].height));
    let reserved_scrollbar = u16::from(scrollbar_lane.is_some());
    let text_area = Rect::new(
        rows[0].x + gutter,
        rows[0].y,
        rows[0].width.saturating_sub(gutter + reserved_scrollbar),
        rows[0].height,
    );
    view.viewport = text_area;
    if view.follow_cursor {
        if view.row < view.top {
            view.top = view.row;
        }
        if view.row >= view.top + text_area.height as usize {
            view.top = view
                .row
                .saturating_sub(text_area.height.saturating_sub(1) as usize);
        }
    } else {
        view.top = view.top.min(
            view.lines
                .len()
                .saturating_sub(text_area.height.max(1) as usize),
        );
    }
    let cursor = display_width(&view.lines[view.row][..view.col]);
    if view.follow_cursor {
        if cursor < view.left {
            view.left = cursor;
        }
        if cursor >= view.left + text_area.width as usize {
            view.left = cursor.saturating_sub(text_area.width.saturating_sub(1) as usize);
        }
    }
    // The right-hand bar is fixed. If a revealed match lands under it, reveal that
    // real source line just above the bar instead; manual wheel panning stays put.
    // Avoid unnecessary viewport jumps when the match is to the left of the bar.
    if view.follow_cursor && !view.confirm_close && !text_area.is_empty() {
        if let Some(find) = view.find.as_ref().filter(|f| f.open) {
            if let Some(&(row, start, end)) = find.current.and_then(|i| find.matches.get(i)) {
                if row == view.row && row >= view.top && row - view.top < text_area.height as usize
                {
                    let panel = crate::find_bar::bounds(rows[0], find.replacing);
                    let end_cell = if start == end {
                        cursor
                    } else {
                        cursor.saturating_sub(1)
                    };
                    let x = text_area.x
                        + end_cell
                            .saturating_sub(view.left)
                            .min(text_area.width as usize - 1) as u16;
                    let y = text_area.y + (row - view.top) as u16;
                    if panel.y > text_area.y && panel.contains((x, y).into()) {
                        view.top = row.saturating_sub(usize::from(panel.y - text_area.y - 1));
                    }
                }
            }
        }
    }
    // Only tokenize the visible editor window. Keep per-line styles separate
    // from selection, which must always take precedence over syntax colors.
    let syntax_theme = super::view::bridge_theme(p);
    let syntax_path = view.document.path.to_string_lossy();
    let visible_end = (view.top + text_area.height as usize).min(view.lines.len());
    let selection = view.selection();
    let colored = view.syntax_cache.visible(
        &app.services.jobs,
        &syntax_theme,
        &syntax_path,
        &view.lines,
        view.top,
        visible_end,
    );
    for (offset, line) in view
        .lines
        .iter()
        .enumerate()
        .skip(view.top)
        .take(text_area.height as usize)
    {
        let y = text_area.y + (offset - view.top) as u16;
        let is_current = offset == view.row;
        let row_bg = if is_current && focused && !view.confirm_close {
            p.surface
        } else {
            p.bg
        };
        if inline && !view.conflict_mode {
            let num_style = if is_current && focused {
                Style::default()
                    .fg(p.accent)
                    .bg(row_bg)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(p.fg_dim).bg(row_bg)
            };
            let sep_color = if is_current && focused {
                p.accent
            } else {
                forge_ui::to_color(syntax_theme.muted)
            };
            let sep_style = Style::default().fg(sep_color).bg(row_bg);
            let spans = vec![
                Span::styled(
                    format!("{:>width$} ", offset + 1, width = num_width),
                    num_style,
                ),
                Span::styled("│", sep_style),
                Span::styled(" ", Style::default().bg(row_bg)),
            ];
            frame.render_widget(
                Paragraph::new(Line::from(spans)).style(Style::default().bg(row_bg)),
                Rect::new(rows[0].x, y, gutter, 1),
            );
        } else {
            frame.render_widget(
                Paragraph::new(format!(
                    "{:>width$} ",
                    offset + 1,
                    width = gutter.saturating_sub(1) as usize
                ))
                .style(
                    Style::default().bg(row_bg).fg(conflict_blocks
                        .iter()
                        .find(|b| b.start <= offset && offset <= b.end)
                        .map_or(
                            if is_current && focused {
                                p.accent
                            } else {
                                p.fg_dim
                            },
                            |b| {
                                if offset == b.start
                                    || offset == b.end
                                    || offset == b.separator
                                    || b.base == Some(offset)
                                {
                                    p.warning
                                } else if offset < b.base.unwrap_or(b.separator) {
                                    p.success
                                } else if offset > b.separator {
                                    p.info
                                } else {
                                    p.fg_dim
                                }
                            },
                        )),
                ),
                Rect::new(rows[0].x, y, gutter, 1),
            );
        }
        let highlight = Style::default().fg(p.on_accent).bg(p.selection);
        let selected = selection.and_then(|((sr, sc), (er, ec))| {
            (offset >= sr && offset <= er).then_some(
                (if offset == sr { sc } else { 0 })..(if offset == er {
                    ec
                } else {
                    line.len() + 1
                }),
            )
        });
        let (visible, scroll) = editor_line(
            line,
            colored.get(offset - view.top),
            selected.clone(),
            view.left,
            text_area.width as usize,
            highlight,
        );
        frame.render_widget(
            Paragraph::new(visible)
                .style(Style::default().bg(row_bg))
                .scroll((0, scroll)),
            Rect::new(text_area.x, y, text_area.width, 1),
        );
        if text_area.width >= 2
            && display_width(line) > view.left + text_area.width as usize
            && !(is_current && cursor + 1 >= view.left + text_area.width as usize)
        {
            frame.buffer_mut()[(text_area.right() - 1, y)]
                .set_symbol("▸")
                .set_style(Style::default().fg(p.fg_dim).bg(row_bg));
        }
        if !view.confirm_close
            && view.left == 0
            && conflict_blocks.iter().any(|b| b.start == offset)
            && display_width(line) + 30 <= text_area.width as usize
            && selected.is_none()
        {
            let mut x = text_area.right() - 29;
            for (label, action) in [
                ("[Current]", ConflictAction::Current),
                ("[Incoming]", ConflictAction::Incoming),
                ("[Both]", ConflictAction::Both),
            ] {
                let rect = Rect::new(x, y, label.len() as u16, 1);
                frame.render_widget(
                    Paragraph::new(label)
                        .style(Style::default().fg(p.accent).add_modifier(Modifier::BOLD)),
                    rect,
                );
                view.conflict_hits.push((rect, action, Some(offset)));
                x += label.len() as u16 + 1;
            }
        }
    }
    let help = if saving {
        "Saving…"
    } else if view.confirm_close {
        &close_help
    } else {
        &binding_help
    };
    let tip = if view.message.is_empty() {
        if view.dirty() {
            "Modified"
        } else {
            "Saved"
        }
    } else {
        &view.message
    };
    let bar = scrollbar_lane
        .map(|lane| forge_ui::VerticalScrollbar::new(lane, view.top, view.lines.len()))
        .filter(|bar| bar.geometry().is_some());
    view.scrollbar = bar.map_or(Rect::default(), |bar| bar.area);
    if let Some(bar) = bar {
        let hovered = scrollbar_pointer.is_some_and(|point| bar.area.contains(point));
        let thumb_color = if view.scrollbar_drag.is_some() || (hovered && !view.confirm_close) {
            p.fg
        } else {
            p.fg_dim
        };
        bar.draw(frame, p.bg, p.border, thumb_color);
    }
    let message = format!("{}:{}  {}", view.row + 1, cursor + 1, tip);
    if focused && !view.confirm_close && selection.is_none() {
        if let Some((a, b)) = matching_bracket(&view.lines, view.row, view.col) {
            for (br, bc) in [a, b] {
                if br >= view.top && br < view.top + text_area.height as usize {
                    let cell = display_width(&view.lines[br][..bc]);
                    if cell >= view.left && cell < view.left + text_area.width as usize {
                        let x = text_area.x + (cell - view.left) as u16;
                        let y = text_area.y + (br - view.top) as u16;
                        if let Some(buf_cell) = frame.buffer_mut().cell_mut((x, y)) {
                            buf_cell.set_style(
                                Style::default()
                                    .fg(p.accent)
                                    .bg(if br == view.row { p.surface } else { p.bg })
                                    .add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
                            );
                        }
                    }
                }
            }
        }
    }
    if let Some((blame, line)) = inline_blame.as_ref().filter(|_| !view.confirm_close) {
        let cursor_y = (view.row >= view.top && view.row < view.top + text_area.height as usize)
            .then(|| text_area.y + (view.row - view.top) as u16);
        let cursor_end = if cursor >= view.left {
            text_area
                .x
                .saturating_add((cursor - view.left).min(text_area.width as usize) as u16)
                .saturating_add(1)
        } else {
            text_area.x
        };
        let fallback = if blame_rows == 1 {
            rows[1]
        } else {
            Rect::default()
        };
        super::view::draw_blame_attribution(
            frame, text_area, fallback, cursor_y, cursor_end, blame, *line, p,
        );
    }
    let footer = rows[2];
    if let Some(input) = view.goto_line.as_deref() {
        let prompt = format!("Go to line: {input}");
        let detail = if view.message.is_empty() {
            "Line[:column] · Enter go · Esc cancel"
        } else {
            &view.message
        };
        frame.render_widget(
            Paragraph::new(vec![Line::from(prompt.clone()), Line::from(detail)])
                .style(Style::default().fg(p.accent).bg(p.bg)),
            footer,
        );
        if focused && footer.height > 0 && footer.width > 0 {
            frame.set_cursor_position((
                footer.x + display_width(&prompt).min(footer.width as usize - 1) as u16,
                footer.y,
            ));
        }
        return;
    }
    // Status remains in its usual place; local find no longer consumes document rows.
    let help = if find_open && !view.confirm_close {
        if view.find.as_ref().is_some_and(|f| f.replacing) {
            "Tab field · Enter next/replace · Alt+A replace all · Esc"
        } else {
            "Enter/F3 next · Shift+F3 previous · Esc"
        }
    } else {
        help
    };
    if compact_footer {
        let status = if saving { "Saving…" } else { tip };
        let compact = if focused {
            format!("Ln {}, Col {} · {}", view.row + 1, cursor + 1, status)
        } else {
            format!(
                "Ln {}, Col {} · {} · Click to focus",
                view.row + 1,
                cursor + 1,
                status
            )
        };
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                compact,
                Style::default().fg(p.fg_dim).bg(p.bg),
            ))),
            footer,
        );
    } else {
        frame.render_widget(
            Paragraph::new(vec![
                Line::from(Span::styled(
                    help,
                    Style::default()
                        .fg(if view.confirm_close {
                            p.warning
                        } else {
                            p.fg_dim
                        })
                        .add_modifier(Modifier::BOLD),
                )),
                Line::from(message),
            ]),
            footer,
        );
    }
    if let Some(path) = save_as {
        if footer.width > 0 && footer.height > 0 {
            let prompt = format!("Save as (workspace path): {path}");
            let shown = if display_width(&prompt) >= footer.width as usize {
                prompt
                    .chars()
                    .rev()
                    .scan(0usize, |width, ch| {
                        *width += ch.width().unwrap_or(0);
                        (*width < footer.width as usize).then_some(ch)
                    })
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .collect::<String>()
            } else {
                prompt
            };
            frame.render_widget(Clear, footer);
            frame.render_widget(
                Paragraph::new(vec![
                    Line::from(shown.clone()),
                    Line::from("Enter Save · Esc Cancel"),
                ])
                .style(Style::default().fg(p.accent).bg(p.bg)),
                footer,
            );
            frame.set_cursor_position((
                footer.x + display_width(&shown).min(footer.width as usize - 1) as u16,
                footer.y,
            ));
        }
        return;
    }
    if let Some(f) = view.find.as_mut().filter(|f| f.open && !view.confirm_close) {
        use crate::find_bar::{Field, Panel};
        let replacement = f.replacing.then(|| Field {
            text: &f.replacement,
            caret: f.replacement_cursor.caret,
            selection: f.replacement_cursor.selection(),
        });
        f.bar = crate::find_bar::draw(
            frame,
            rows[0],
            Panel {
                title: " Find in file ",
                query: Field {
                    text: &f.query,
                    caret: f.query_cursor.caret,
                    selection: f.query_cursor.selection(),
                },
                replacement,
                replace_focused: f.replace_field,
                focused,
                match_case: f.match_case,
                whole_word: f.whole_word,
                regex: f.regex,
                error: f.error.as_deref(),
                pending: false,
                current: f.current,
                count: f.matches.len(),
                capped: f.capped,
            },
            p,
        );
        return;
    }
    if focused
        && !view.confirm_close
        && text_area.width > 0
        && text_area.height > 0
        && view.row >= view.top
        && view.row < view.top + text_area.height as usize
        && cursor >= view.left
        && cursor < view.left + text_area.width as usize
    {
        frame.set_cursor_position((
            text_area.x + (cursor - view.left) as u16,
            text_area.y + (view.row - view.top) as u16,
        ));
    }
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn editor_find_regex_ranges_and_literal_replacements_undo_once() {
        let (dir, _, path) = fixture("id=1 id=222\nID=33333");
        let mut v = TextEditor::new(text::load(dir.path(), &path).unwrap(), 1);
        v.open_find(true);
        v.find_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::ALT));
        v.find_paste(r"id=\d+");
        assert_eq!(
            v.find.as_ref().unwrap().matches,
            vec![(0, 0, 4), (0, 5, 11), (1, 0, 8)]
        );
        v.find_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        v.find_paste("$1");
        v.replace_find_current();
        assert_eq!(v.value(), "$1 id=222\nID=33333");
        v.replace_find_all();
        assert_eq!(v.value(), "$1 $1\n$1");
        v.undo(false);
        assert_eq!(v.value(), "$1 id=222\nID=33333");
        v.undo(false);
        assert_eq!(v.value(), "id=1 id=222\nID=33333");
    }

    #[tokio::test]
    async fn editor_find_whole_word_case_unicode_invalid_and_zero_width() {
        let (dir, _, path) = fixture("C++ C++x xC++ c++\n汉字 汉字甲 甲汉字");
        let mut v = TextEditor::new(text::load(dir.path(), &path).unwrap(), 1);
        v.open_find(false);
        v.find_paste("C++");
        v.find_key(KeyEvent::new(KeyCode::Char('w'), KeyModifiers::ALT));
        assert_eq!(
            v.find.as_ref().unwrap().matches,
            vec![(0, 0, 3), (0, 14, 17)]
        );
        v.find_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::ALT));
        assert_eq!(v.find.as_ref().unwrap().matches, vec![(0, 0, 3)]);
        v.find_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL));
        v.find_paste("汉字");
        assert_eq!(v.find.as_ref().unwrap().matches, vec![(1, 0, 6)]);
        v.find_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::ALT));
        v.find_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL));
        v.find_paste("[");
        assert!(v.find.as_ref().unwrap().error.is_some());
        assert!(v.find.as_ref().unwrap().matches.is_empty());

        let (dir, _, path) = fixture("甲\n乙");
        let mut v = TextEditor::new(text::load(dir.path(), &path).unwrap(), 1);
        v.open_find(true);
        v.find_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::ALT));
        v.find_paste("^");
        assert_eq!(v.find.as_ref().unwrap().matches, vec![(0, 0, 0), (1, 0, 0)]);
        v.find_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(v.repeat_find(false));
        assert_eq!(v.row, 0);
        assert!(v.repeat_find(false));
        assert_eq!(v.row, 1);
        assert!(v.repeat_find(true));
        assert_eq!(v.row, 0);
        v.open_find(true);
        v.find_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        v.find_paste("!");
        v.replace_find_current();
        assert_eq!(v.value(), "!甲\n乙");
        assert_eq!(v.row, 1);
        v.replace_find_current();
        assert_eq!(v.value(), "!甲\n!乙");
        v.replace_find_current();
        assert_eq!(v.value(), "!甲\n!乙");
        v.undo(false);
        v.undo(false);
        v.replace_find_all();
        assert_eq!(v.value(), "!甲\n!乙");
        v.undo(false);
        assert_eq!(v.value(), "甲\n乙");
    }

    #[tokio::test]
    async fn replace_all_refuses_navigation_overflow_without_partial_edits() {
        let original = "a".repeat(10_001);
        let (dir, _, path) = fixture(&original);
        let mut v = TextEditor::new(text::load(dir.path(), &path).unwrap(), 1);
        v.open_find(true);
        v.find_paste("a");
        assert_eq!(v.find.as_ref().unwrap().matches.len(), 10_000);
        assert!(v.find.as_ref().unwrap().capped);
        v.find_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        v.find_paste("b");
        v.replace_find_all();
        assert_eq!(v.value(), original);
        assert!(v.undo.is_empty());
        assert!(v.message.contains("cancelled"));
    }

    #[tokio::test]
    async fn trusted_editor_find_repeat_selects_each_direction_from_current_caret() {
        let (dir, _, path) = fixture("first second first third first");
        let mut v = TextEditor::new(text::load(dir.path(), &path).unwrap(), 1);
        v.open_find(false);
        v.find_paste("first");
        v.find_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(v.repeat_find(false));
        assert_eq!(v.anchor, Some((0, 0)));
        assert!(v.repeat_find(false));
        assert_eq!(v.anchor, Some((0, 13)));
        assert!(v.repeat_find(true));
        assert_eq!(v.anchor, Some((0, 0)));
    }

    #[tokio::test]
    async fn goto_line_is_one_based_preserves_cancel_and_never_splits_wide_text() {
        let (dir, _, path) = fixture("alpha\n中x\nlast");
        let mut v = TextEditor::new(text::load(dir.path(), &path).unwrap(), 1);
        v.col = 4;
        v.anchor = Some((0, 1));
        v.open_goto_line();
        v.goto_input("2:3");
        v.goto_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert_eq!((v.row, v.col, v.anchor), (0, 4, Some((0, 1))));
        v.open_goto_line();
        v.goto_input("2:3");
        v.goto_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!((v.row, v.col, v.anchor), (1, "中".len(), None));
        v.open_goto_line();
        v.goto_input("0");
        v.goto_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(v.goto_line.is_some());
        assert_eq!((v.row, v.col), (1, "中".len()));
    }

    #[tokio::test]
    async fn dirty_document_only_plain_d_may_discard_it() {
        let (_dir, mut app, path) = fixture("saved");
        app.open_text_editor(path.clone(), 1);
        finish(&mut app).await;
        app.handle_editor_paste("draft ");
        key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
        assert!(app.editing.view.as_ref().unwrap().confirm_close);
        key(&mut app, KeyCode::Char('d'), KeyModifiers::CONTROL);
        assert_eq!(app.editing.view.as_ref().unwrap().value(), "draft saved");
        key(&mut app, KeyCode::Char('d'), KeyModifiers::NONE);
        assert!(!app.editing.active());
        assert_eq!(std::fs::read_to_string(path).unwrap(), "saved");
    }

    #[tokio::test]
    async fn editor_visual_column_survives_short_lines_and_graphemes() {
        let (dir, _, path) = fixture("0123456789\nx\nabcdefghij");
        let mut v = TextEditor::new(text::load(dir.path(), &path).unwrap(), 1);
        v.col = 10;
        v.up_down(1);
        assert_eq!(v.col, 1);
        v.up_down(1);
        assert_eq!(v.col, 10);
        v.insert("X");
        assert!(v.value().ends_with("abcdefghijX"));
        let combined = "e\u{301}👩‍👩‍👧‍👦🇨🇳";
        let (dir, _, path) = fixture(combined);
        let mut v = TextEditor::new(text::load(dir.path(), &path).unwrap(), 1);
        v.col = combined.len();
        v.backspace();
        assert_eq!(v.value(), "e\u{301}👩‍👩‍👧‍👦");
        v.backspace();
        assert_eq!(v.value(), "e\u{301}");
        v.backspace();
        assert_eq!(v.value(), "");
        v.undo(false);
        assert_eq!(v.value(), "e\u{301}");
        assert_eq!(display_width("e\u{301}👩‍👩‍👧‍👦🇨🇳"), 5);
        assert_eq!(byte_at_cell("e\u{301}👩‍👩‍👧‍👦", 1), "e\u{301}".len());
        assert_eq!(byte_at_cell("e\u{301}👩‍👩‍👧‍👦", 2), "e\u{301}".len());
    }

    #[tokio::test]
    async fn editor_find_escape_restores_origin_without_replacing_match() {
        let (dir, _, path) = fixture("anchor needle end");
        let mut v = TextEditor::new(text::load(dir.path(), &path).unwrap(), 1);
        v.col = v.lines[0].len();
        v.open_find(false);
        v.find_paste("needle");
        assert_eq!(v.selected_text().as_deref(), Some("needle"));
        v.find_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(v.selection().is_none());
        v.insert("!");
        assert_eq!(v.value(), "anchor needle end!");
    }

    #[tokio::test]
    async fn editor_find_field_caret_selection_and_paste() {
        let (dir, _, path) = fixture("hello hello");
        let mut v = TextEditor::new(text::load(dir.path(), &path).unwrap(), 1);
        v.open_find(true);
        v.find_paste("hllo");
        v.find_key(KeyEvent::new(KeyCode::Home, KeyModifiers::NONE));
        v.find_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
        v.find_paste("e");
        assert_eq!(v.find.as_ref().unwrap().active().0, "hello");
        assert_eq!(v.find.as_ref().unwrap().matches.len(), 2);
        v.find_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        v.find_paste("abc");
        v.find_key(KeyEvent::new(KeyCode::Left, KeyModifiers::SHIFT));
        v.find_paste("Z");
        assert_eq!(v.find.as_ref().unwrap().active().0, "abZ");
        v.find_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL));
        v.find_paste("中文");
        v.find_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(v.value(), "中文 hello");
        v.find_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(!v.find.as_ref().unwrap().open);
    }

    #[tokio::test]
    async fn editor_search_bar_undo_redo_after_replace_all() {
        let (dir, _, path) = fixture("word word");
        let mut v = TextEditor::new(text::load(dir.path(), &path).unwrap(), 1);
        v.open_find(true);
        v.find_paste("word");
        v.find.as_mut().unwrap().replace_field = true;
        v.find_paste("new");
        v.find_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::ALT));
        assert_eq!(v.value(), "new new");
        v.find_key(KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL));
        assert_eq!(v.value(), "word word");
        v.find_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::CONTROL));
        assert_eq!(v.value(), "new new");
    }

    #[tokio::test]
    async fn moving_multiline_selection_keeps_selected_lines() {
        let (dir, _, path) = fixture("A\nB\nC\nD\nE");
        let mut v = TextEditor::new(text::load(dir.path(), &path).unwrap(), 1);
        v.anchor = Some((1, 0));
        v.row = 3;
        v.col = 0;
        v.move_lines(false);
        assert_eq!(v.value(), "A\nD\nB\nC\nE");
        assert_eq!(v.selected_text().as_deref(), Some("B\nC\n"));
        v.undo(false);
        assert_eq!(v.value(), "A\nB\nC\nD\nE");
        v.move_lines(true);
        assert_eq!(v.value(), "B\nC\nA\nD\nE");
        assert_eq!(v.selected_text().as_deref(), Some("B\nC\n"));

        let mut edge = TextEditor::new(text::load(dir.path(), &path).unwrap(), 1);
        edge.anchor = Some((2, 0));
        edge.row = 3;
        edge.col = 0;
        edge.move_lines(false);
        assert_eq!(edge.value(), "A\nB\nD\nC\nE");
        assert_eq!(edge.selected_text().as_deref(), Some("C\n"));
    }

    #[tokio::test]
    async fn editor_empty_replacement_and_replace_all_have_one_undo_step() {
        let (dir, _, path) = fixture("foo foo\n");
        let mut v = TextEditor::new(text::load(dir.path(), &path).unwrap(), 1);
        v.open_find(true);
        v.find_paste("foo");
        v.find.as_mut().unwrap().replace_field = true;
        v.replace_find_current();
        assert_eq!(v.value(), " foo\n");
        v.undo(false);
        assert_eq!(v.value(), "foo foo\n");
        v.refresh_find();
        v.replace_find_all();
        assert_eq!(v.value(), " \n");
        v.undo(false);
        assert_eq!(v.value(), "foo foo\n");
    }

    #[tokio::test]
    async fn editor_double_click_word_triple_click_line() {
        let (_dir, mut app, path) = fixture("hello world\nnext");
        app.open_text_editor(path, 1);
        finish(&mut app).await;
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(90, 12)).unwrap();
        term.draw(|f| draw_editor(f, f.area(), &mut app, Palette::default()))
            .unwrap();
        let rect = app.editing.view.as_ref().unwrap().viewport;
        let click = MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: rect.x + 2,
            row: rect.y,
            modifiers: KeyModifiers::NONE,
        };
        app.handle_editor_mouse(click);
        app.handle_editor_mouse(click);
        assert_eq!(
            app.editing
                .view
                .as_ref()
                .unwrap()
                .selected_text()
                .as_deref(),
            Some("hello")
        );
        app.handle_editor_mouse(click);
        assert_eq!(
            app.editing
                .view
                .as_ref()
                .unwrap()
                .selected_text()
                .as_deref(),
            Some("hello world\n")
        );
    }

    #[tokio::test]
    async fn editor_find_and_replace_remain_in_buffer_and_undo_atomically() {
        let (dir, _, path) = fixture("foo foo\nbar foo\n");
        let mut v = TextEditor::new(text::load(dir.path(), &path).unwrap(), 1);
        v.open_find(false);
        v.find_paste("foo");
        assert_eq!(v.find.as_ref().unwrap().matches.len(), 3);
        assert_eq!(v.selection(), Some(((0, 0), (0, 3))));
        v.find_next(false);
        assert_eq!(v.selection(), Some(((0, 4), (0, 7))));
        v.find.as_mut().unwrap().replacing = true;
        v.find.as_mut().unwrap().replace_field = true;
        v.find_paste("中文");
        v.replace_find_current();
        assert_eq!(v.value(), "foo 中文\nbar foo\n");
        v.undo(false);
        assert_eq!(v.value(), "foo foo\nbar foo\n");
        v.refresh_find();
        v.replace_find_all();
        assert_eq!(v.value(), "中文 中文\nbar 中文\n");
        v.undo(false);
        assert_eq!(v.value(), "foo foo\nbar foo\n");
    }

    #[tokio::test]
    async fn editor_find_shortcut_esc_does_not_close_or_change_document() {
        let (_dir, mut app, path) = fixture("hello world\n");
        app.open_text_editor(path, 1);
        finish(&mut app).await;
        key(&mut app, KeyCode::Char('f'), KeyModifiers::CONTROL);
        assert!(
            app.editing
                .view
                .as_ref()
                .unwrap()
                .find
                .as_ref()
                .unwrap()
                .open
        );
        for ch in "world".chars() {
            key(&mut app, KeyCode::Char(ch), KeyModifiers::NONE);
        }
        assert_eq!(
            app.editing.view.as_ref().unwrap().selection(),
            Some(((0, 6), (0, 11)))
        );
        key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
        assert!(
            !app.editing
                .view
                .as_ref()
                .unwrap()
                .find
                .as_ref()
                .unwrap()
                .open
        );
        assert_eq!(app.editing.view.as_ref().unwrap().value(), "hello world\n");
    }

    #[tokio::test]
    async fn editing_smart_indent_tab_and_home() {
        let (dir, _, path) = fixture("fn main() {\n    let x = 1;\n}\n");
        let mut v = TextEditor::new(text::load(dir.path(), &path).unwrap(), 1);
        v.col = v.lines[0].len();
        v.newline();
        assert_eq!(v.lines[1], "    ");
        assert_eq!(v.col, 4);
        v.smart_backspace();
        assert_eq!(v.lines[1], "");
        v.undo(false);
        assert_eq!(v.lines[1], "    ");
        v.smart_home();
        assert_eq!(v.col, 0);
        v.row = 2;
        v.col = 0;
        v.indent_lines(true);
        assert_eq!(v.lines[2], "let x = 1;");
        v.undo(false);
        assert_eq!(v.lines[2], "    let x = 1;");
        assert_eq!(v.byte_len, v.value().len());
    }

    #[tokio::test]
    async fn editing_selection_indent_moves_and_atomic_typing() {
        let (dir, _, path) = fixture("alpha\n中文 = 1\nlast\n");
        let mut v = TextEditor::new(text::load(dir.path(), &path).unwrap(), 1);
        v.insert("x");
        v.insert("y");
        v.insert("z");
        assert_eq!(v.undo.len(), 1);
        v.undo(false);
        assert_eq!(v.value(), "alpha\n中文 = 1\nlast\n");
        v.undo(true);
        assert_eq!(v.lines[0], "xyzalpha");

        v.anchor = Some((0, 0));
        v.row = 2;
        v.col = 0;
        v.indent_lines(false);
        assert_eq!(v.value(), "    xyzalpha\n    中文 = 1\nlast\n");
        assert_eq!(v.anchor, Some((0, 4)));
        assert_eq!(v.row, 2);
        assert_eq!(v.col, 0);
        v.undo(false);
        assert_eq!(v.lines[0], "xyzalpha");
        assert_eq!(v.byte_len, v.value().len());

        v.anchor = None;
        v.row = 1;
        v.col = 0;
        v.move_lines(true);
        assert_eq!(v.lines[0], "中文 = 1");
        assert_eq!(v.row, 0);
        v.undo(false);
        assert_eq!(v.lines[1], "中文 = 1");
    }

    #[tokio::test]
    async fn editing_word_shortcuts_and_utf8_boundaries() {
        let (_dir, mut app, path) = fixture("  foo_中文 bar\n");
        app.open_text_editor(path, 1);
        finish(&mut app).await;
        app.editing.view.as_mut().unwrap().col = 2;
        key(&mut app, KeyCode::Char('d'), KeyModifiers::CONTROL);
        assert_eq!(
            app.editing
                .view
                .as_ref()
                .unwrap()
                .selected_text()
                .as_deref(),
            Some("foo_中文")
        );
        key(&mut app, KeyCode::Char('x'), KeyModifiers::CONTROL);
        assert_eq!(app.editing.view.as_ref().unwrap().lines[0], "   bar");
        key(&mut app, KeyCode::Char('z'), KeyModifiers::CONTROL);
        assert_eq!(
            app.editing.view.as_ref().unwrap().lines[0],
            "  foo_中文 bar"
        );
        key(&mut app, KeyCode::Left, KeyModifiers::CONTROL);
        assert_eq!(app.editing.view.as_ref().unwrap().col, 2);
        key(&mut app, KeyCode::Right, KeyModifiers::CONTROL);
        assert_eq!(app.editing.view.as_ref().unwrap().col, 12);
        key(&mut app, KeyCode::Backspace, KeyModifiers::CONTROL);
        assert_eq!(app.editing.view.as_ref().unwrap().lines[0], "   bar");
    }

    #[tokio::test]
    async fn saving_keeps_new_edits_dirty_and_coalesces_requested_snapshots() {
        let (_dir, mut app, path) = fixture("");
        app.open_text_editor(path.clone(), 1);
        finish(&mut app).await;
        app.handle_editor_paste("A");
        app.save_text_editor(false);
        app.handle_editor_paste("甲");
        // A later request is queued against the base established by the first.
        app.save_text_editor(false);
        app.handle_editor_paste("乙");
        finish(&mut app).await;
        let v = app.editing.view.as_ref().unwrap();
        assert_eq!(v.value(), "A甲乙");
        assert!(v.dirty());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "A甲");
        app.save_text_editor(false);
        finish(&mut app).await;
        assert!(!app.editing.view.as_ref().unwrap().dirty());
        assert_eq!(std::fs::read_to_string(path).unwrap(), "A甲乙");
    }

    #[tokio::test]
    async fn close_after_save_does_not_discard_later_typing() {
        let (_dir, mut app, path) = fixture("");
        app.open_text_editor(path.clone(), 1);
        finish(&mut app).await;
        app.handle_editor_paste("old");
        app.save_text_editor(true);
        app.handle_editor_paste("-new");
        finish(&mut app).await;
        let view = app.editing.view.as_ref().unwrap();
        assert_eq!(view.value(), "old-new");
        assert!(view.dirty());
        assert!(!view.confirm_close);
        assert_eq!(std::fs::read_to_string(path).unwrap(), "old");
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn canonical_alias_reopens_the_same_parked_editor() {
        let (_dir, mut app, path) = fixture("same document");
        let alias = path.canonicalize().unwrap();
        app.open_text_editor(path.clone(), 1);
        finish(&mut app).await;
        app.handle_editor_paste("draft ");
        app.park_inline_editor();
        app.open_text_editor(alias.clone(), 1);
        finish(&mut app).await;
        let view = app.editing.view.as_ref().unwrap();
        assert_eq!(view.document.path, path);
        assert_eq!(view.value(), "draft same document");
        assert!(app.editor_path_dirty(&alias));
        assert!(app.editor_path_dirty(&path));
        assert!(app.editing.parked.is_empty());
        app.save_text_editor(false);
        finish(&mut app).await;
        assert_eq!(
            std::fs::read_to_string(path).unwrap(),
            "draft same document"
        );
    }

    #[tokio::test]
    async fn delayed_receipt_after_switch_does_not_touch_other_draft_or_its_focus() {
        let (dir, mut app, a) = fixture("A");
        let b = dir.path().join("b.txt");
        std::fs::write(&b, "B").unwrap();
        app.open_text_editor(a.clone(), 1);
        finish(&mut app).await;
        app.handle_editor_paste("1");
        app.save_text_editor(false);
        app.handle_editor_paste("2");
        app.park_inline_editor();
        app.open_text_editor(b.clone(), 1);
        finish(&mut app).await;
        app.handle_editor_paste("3");
        app.park_inline_editor();
        app.open_text_editor(a.clone(), 1);
        finish(&mut app).await;
        assert_eq!(app.editing.view.as_ref().unwrap().value(), "12A");
        assert!(app.editor_path_dirty(&a) && app.editor_path_dirty(&b));
        assert_eq!(std::fs::read_to_string(a).unwrap(), "1A");
        assert_eq!(std::fs::read_to_string(b).unwrap(), "B");
    }

    #[tokio::test]
    #[ignore = "manual editor latency measurements; run with --ignored --nocapture"]
    async fn profile_editor_latency() {
        for (name, content) in [
            ("short lines", "let item = 123;\n".repeat(60_000)),
            ("long line", "a".repeat(128 * 1024)),
            (
                "TypeScript",
                "const item = { value: 123 };\n".repeat(30_000),
            ),
        ] {
            let (_dir, mut app, path) = fixture(&content);
            app.editing.view = Some(TextEditor::new(
                text::load(app.files.root(), &path).unwrap(),
                1,
            ));
            if name == "TypeScript" {
                app.editing
                    .view
                    .as_mut()
                    .unwrap()
                    .document
                    .path
                    .set_extension("ts");
            }
            let mut terminal =
                ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 40)).unwrap();
            // Warm up syntax initialization separately from steady-state redraws.
            let start = std::time::Instant::now();
            terminal
                .draw(|f| draw_editor(f, f.area(), &mut app, Palette::default()))
                .unwrap();
            println!(
                "{name}: first draw {:.3} ms",
                start.elapsed().as_secs_f64() * 1000.0
            );
            let start = std::time::Instant::now();
            for _ in 0..10 {
                terminal
                    .draw(|f| draw_editor(f, f.area(), &mut app, Palette::default()))
                    .unwrap();
            }
            println!(
                "{name}: redraw {:.3} ms/frame",
                start.elapsed().as_secs_f64() * 100.0
            );
            let view = app.editing.view.as_mut().unwrap();
            let start = std::time::Instant::now();
            for _ in 0..32 {
                view.insert("x");
                std::hint::black_box(view.dirty());
            }
            println!(
                "{name}: insert + dirty {:.3} ms/key",
                start.elapsed().as_secs_f64() * 1000.0 / 32.0
            );
            let start = std::time::Instant::now();
            for _ in 0..10 {
                let view = app.editing.view.as_mut().unwrap();
                view.top = view.top.saturating_add(3).min(view.lines.len() - 1);
                view.follow_cursor = false;
                terminal
                    .draw(|f| draw_editor(f, f.area(), &mut app, Palette::default()))
                    .unwrap();
            }
            println!(
                "{name}: scroll {:.3} ms/frame",
                start.elapsed().as_secs_f64() * 100.0
            );
        }
    }

    #[tokio::test]
    async fn syntax_cache_scrolls_within_lookbehind_and_skips_very_long_lines() {
        let mut cache = EditorSyntaxCache::default();
        let jobs = JobScheduler::new();
        let theme = forge_theme::Theme::modern_ide();
        let mut source = (0..100)
            .map(|i| format!("const item{i} = {i};"))
            .collect::<Vec<_>>();
        cache.visible(&jobs, &theme, "example.ts", &source, 0, 10);
        settle_syntax(&mut cache).await;
        let scrolled = cache.visible(&jobs, &theme, "example.ts", &source, 3, 10);
        assert_eq!(scrolled.len(), 7);
        assert_eq!(
            scrolled[0]
                .spans
                .iter()
                .map(|s| s.content.as_ref())
                .collect::<String>(),
            source[3]
        );
        source[3] = "x".repeat(128 * 1024);
        cache.visible(&jobs, &theme, "example.rs", &source, 3, 10);
        assert!(
            cache.source[3].is_empty(),
            "long lines should bypass every syntax parser"
        );
    }

    #[test]
    fn editor_line_bounds_output_and_preserves_unicode_tabs_and_selection() {
        let highlight = Style::default().bg(ratatui::style::Color::Blue);
        let long = "x".repeat(128 * 1024);
        let (line, scroll) = editor_line(&long, None, None, 0, 80, highlight);
        assert_eq!(scroll, 0);
        assert_eq!(line.spans.len(), 1);
        assert_eq!(line.spans[0].content.len(), 80);
        assert!(matches!(
            line.spans[0].content,
            std::borrow::Cow::Borrowed(_)
        ));

        let text = "中\ta\u{301}bc";
        let syntax = Line::from(vec![
            Span::styled("中\t", Style::default().fg(ratatui::style::Color::Red)),
            Span::styled(
                "a\u{301}bc",
                Style::default().fg(ratatui::style::Color::Green),
            ),
        ]);
        let (line, scroll) = editor_line(text, Some(&syntax), Some(4..7), 3, 5, highlight);
        assert_eq!(
            scroll, 1,
            "scrolling into a tab retains its remaining cells"
        );
        assert_eq!(
            line.spans
                .iter()
                .map(|s| s.content.as_ref())
                .collect::<String>(),
            "    a\u{301}b"
        );
        assert_eq!(line.spans[0].style.fg, Some(ratatui::style::Color::Red));
        assert_eq!(line.spans[1].content, "a\u{301}");
        assert_eq!(line.spans[1].style, highlight);
        assert_eq!(line.spans[2].style.fg, Some(ratatui::style::Color::Green));

        let (line, _) = editor_line("a", None, Some(0..2), 0, 5, highlight);
        assert_eq!(
            line.spans.last().unwrap().content,
            " ",
            "selected newlines remain visible"
        );
        let (line, scroll) = editor_line(&long, None, None, 70_000, 5, highlight);
        assert_eq!(scroll, 0);
        assert_eq!(line.spans[0].content.len(), 5);
    }

    #[tokio::test]
    async fn undo_retains_only_changed_lines_and_tracks_bytes_and_saved_content() {
        let content = "中文\nsecond\nlast\n".repeat(1000);
        let (dir, _app, path) = fixture(&content);
        let mut view = TextEditor::new(text::load(dir.path(), &path).unwrap(), 1);
        assert!(!view.dirty());
        view.insert("x");
        assert!(view.dirty());
        assert_eq!(view.undo[0].lines, ["中文"]);
        view.backspace();
        assert!(
            !view.dirty(),
            "manually restoring saved text clears the dirty indicator"
        );
        view.row = 1;
        view.col = 0;
        view.backspace(); // Join with the preceding line.
        view.insert("\nnew\n");
        view.delete();
        view.anchor = Some((0, 3));
        view.row = 3;
        view.col = 2;
        assert_eq!(view.selected_len(), view.selected_text().unwrap().len());
        view.insert("replacement\n文");
        let edited = view.value();
        assert_eq!(view.byte_len, edited.len());
        let steps = view.undo.len();
        for _ in 0..steps {
            view.undo(false);
            assert_eq!(view.byte_len, view.value().len());
        }
        assert_eq!(view.value(), content);
        assert!(!view.dirty());
        for _ in 0..steps {
            view.undo(true);
            assert_eq!(view.byte_len, view.value().len());
        }
        assert_eq!(view.value(), edited);
        assert!(view.dirty());

        view.select_all();
        view.insert(&"a".repeat(text::MAX_TEXT_BYTES));
        assert_eq!(view.byte_len, text::MAX_TEXT_BYTES);
        let steps = view.undo.len();
        view.insert("中");
        assert_eq!(view.undo.len(), steps);
        assert_eq!(view.byte_len, text::MAX_TEXT_BYTES);
        view.select_all();
        view.insert("small");
        assert_eq!(view.value(), "small");
        assert_eq!(view.byte_len, 5);
    }

    async fn settle_syntax(cache: &mut EditorSyntaxCache) {
        tokio::time::timeout(Duration::from_secs(4), async {
            while cache.pending.is_some() {
                cache.poll();
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn syntax_cache_tracks_edits_and_bounded_scroll_window() {
        let mut cache = EditorSyntaxCache::default();
        let jobs = JobScheduler::new();
        let theme = forge_theme::Theme::modern_ide();
        let mut source = (0..200)
            .map(|i| format!("const item{i} = {i};"))
            .collect::<Vec<_>>();
        cache.visible(&jobs, &theme, "example.ts", &source, 100, 120);
        assert!(
            cache.pending.is_some(),
            "parsing must run outside the input frame"
        );
        settle_syntax(&mut cache).await;
        let first = cache.visible(&jobs, &theme, "example.ts", &source, 100, 120);
        assert_eq!(first.len(), 20);
        let initial = first[0]
            .spans
            .iter()
            .map(|s| s.content.as_ref())
            .collect::<String>();
        assert_eq!(initial, source[100]);
        assert_eq!(cache.source.len(), 68); // 48 lookbehind + 20 visible
        source[100] = "const updated = 999;".to_owned();
        cache.visible(&jobs, &theme, "example.ts", &source, 100, 120);
        let pending = cache.pending.as_ref().unwrap().id;
        for i in 0..10 {
            source[100] = format!("const updated = {i};");
            cache.visible(&jobs, &theme, "example.ts", &source, 100, 120);
        }
        assert_eq!(
            cache.pending.as_ref().unwrap().id,
            pending,
            "rapid edits must share one in-flight parse instead of flooding completion wakeups"
        );
        settle_syntax(&mut cache).await;
        assert_eq!(
            cache.colored[0]
                .spans
                .iter()
                .map(|s| s.content.as_ref())
                .collect::<String>(),
            initial,
            "an obsolete result must not replace current colors"
        );
        cache.visible(&jobs, &theme, "example.ts", &source, 100, 120);
        settle_syntax(&mut cache).await;
        let edited = cache.visible(&jobs, &theme, "example.ts", &source, 100, 120);
        assert_eq!(
            edited[0]
                .spans
                .iter()
                .map(|s| s.content.as_ref())
                .collect::<String>(),
            source[100]
        );
        assert_eq!(cache.source.len(), 68);
        assert_eq!(
            cache
                .visible(&jobs, &theme, "example.ts", &source, 101, 121)
                .len(),
            20
        );
    }

    use super::*;

    fn fixture(value: &str) -> (tempfile::TempDir, App, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("text.txt");
        std::fs::write(&path, value).unwrap();
        let app = create_workspace_at(ColorMode::Ansi16, dir.path().to_owned());
        (dir, app, path)
    }
    fn key(app: &mut App, code: KeyCode, modifiers: KeyModifiers) {
        app.handle_key(KeyEvent::new(code, modifiers));
    }
    async fn finish(app: &mut App) {
        tokio::time::timeout(Duration::from_secs(4), async {
            while app.editing.pending_load.is_some() || app.editing.saving() {
                app.poll_editor();
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
    }

    fn notify_external(app: &mut App, path: PathBuf, overflowed: bool) {
        app.on_workspace_change(workspace_changes::WorkspaceChange::External {
            git_metadata_changed: false,
            changed_paths: vec![path],
            overflowed,
        });
    }

    async fn finish_disk_check(view: &mut TextEditor) {
        tokio::time::timeout(Duration::from_secs(4), async {
            while view.disk_check.is_some() {
                view.poll_disk_check();
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn external_reload_tracks_editor_identity_and_keeps_find() {
        let (_dir, mut app, path) = fixture("long line\nmarker");
        app.load_editor_document(app.files.root().to_owned(), path.clone(), 2, false, None);
        finish(&mut app).await;
        let view = app.editing.view.as_mut().unwrap();
        view.open_find(false);
        view.find_paste("marker");
        std::fs::write(&path, "新 marker").unwrap();
        notify_external(&mut app, path.with_extension("other"), false);
        assert!(app.editing.view.as_ref().unwrap().disk_check.is_none());
        notify_external(&mut app, path, false);
        let view = app.editing.view.as_mut().unwrap();
        assert!(view.disk_check.is_some());
        finish_disk_check(view).await;
        assert_eq!(view.value(), "新 marker");
        let find = view.find.as_ref().unwrap();
        assert!(find.open);
        assert_eq!(find.matches, [(0, 4, 10)]);
        assert_eq!(find.origin.unwrap().0, 0);
    }

    #[tokio::test]
    async fn watcher_overflow_and_late_reads_respect_local_edits() {
        let (_dir, mut app, path) = fixture("base");
        app.load_editor_document(app.files.root().to_owned(), path.clone(), 1, false, None);
        finish(&mut app).await;
        std::fs::write(&path, "external").unwrap();
        notify_external(&mut app, path.with_extension("other"), true);
        let view = app.editing.view.as_mut().unwrap();
        assert!(view.disk_check.is_some());
        view.insert("local");
        finish_disk_check(view).await;
        assert_eq!(view.value(), "localbase");
        notify_external(&mut app, path, false);
        assert!(app.editing.view.as_ref().unwrap().disk_check.is_none());
    }

    #[tokio::test]
    async fn terminal_config_preserves_inline_document_and_find() {
        let (dir, mut app, path) = fixture("preview-marker");
        let config = dir.path().join("config.toml");
        std::fs::write(&config, "[terminal.profiles]").unwrap();
        let preview = forge_fs::preview_from_bytes(&path, b"preview-marker", 14);
        app.preview_state.install_file_preview(&path, preview);
        app.maybe_open_direct_editor();
        finish(&mut app).await;
        let view = app.editing.view.as_mut().unwrap();
        view.open_find(false);
        view.find_paste("marker");

        app.open_terminal_config_editor(config.clone());
        finish(&mut app).await;
        assert!(app.editing.terminal_config);
        assert_eq!(app.editing.view.as_ref().unwrap().document.path, config);
        app.close_text_editor();
        finish(&mut app).await;
        let view = app.editing.view.as_ref().unwrap();
        assert_eq!(view.document.path, path);
        assert_eq!(view.find.as_ref().unwrap().query, "marker");
        assert!(!app.editing.terminal_config);
    }

    #[tokio::test]
    async fn desktop_switch_keeps_find_in_an_unpinned_editor() {
        let (_dir, mut app, path) = fixture("preview-marker");
        let preview = forge_fs::preview_from_bytes(&path, b"preview-marker", 14);
        app.preview_state.install_file_preview(&path, preview);
        app.maybe_open_direct_editor();
        finish(&mut app).await;
        let view = app.editing.view.as_mut().unwrap();
        view.open_find(false);
        view.find_paste("marker");
        assert!(app.workspace_tabs.for_path(&path).is_none());

        app.change_desktop(desktop::Desktop::Agent);
        app.change_desktop(desktop::Desktop::Files);
        finish(&mut app).await;
        let view = app.editing.view.as_ref().unwrap();
        let find = view.find.as_ref().expect("restore the editor's Find state");
        assert!(find.open);
        assert_eq!(find.query, "marker");
        assert!(app.workspace_tabs.for_path(&path).is_none());
    }

    #[tokio::test]
    async fn normal_file_editor_has_no_dialog_frame_and_protects_mode_switch() {
        let (dir, mut app, _) = fixture("other");
        let path = dir.path().join("README.md");
        std::fs::write(&path, "# source").unwrap();
        app.open_text_editor(path, 1);
        assert!(app.editing.in_preview);
        assert_eq!(app.session.focus, PaneFocus::Preview);
        finish(&mut app).await;
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 24)).unwrap();
        let area = Rect::new(30, 2, 70, 20);
        term.draw(|f| {
            f.buffer_mut()[(0, 2)].set_symbol("S");
            draw_editor(f, area, &mut app, Palette::default());
        })
        .unwrap();
        let buf = term.backend().buffer();
        assert_eq!(buf[(0, 2)].symbol(), "S");
        assert_ne!(buf[(area.x, area.y)].symbol(), "┌");
        assert_ne!(buf[(area.x, area.bottom() - 1)].symbol(), "└");
        let preview = app.editing.inline_preview_tab;
        assert!(preview.width > 0);
        assert!(app.editing.inline_code_tab.is_empty());
        assert!(area.contains((preview.x, preview.y).into()));
        let click = MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: preview.x + 1,
            row: preview.y,
            modifiers: KeyModifiers::NONE,
        };
        app.handle_editor_paste("draft ");
        app.handle_editor_mouse(click);
        assert!(!app.editing.exit_confirmation());
        assert!(!app.editing.active());
        let path = dir.path().join("README.md");
        assert!(app.editor_path_dirty(&path));
        assert!(
            matches!(app.preview_state.preview.as_ref().map(|p| &p.content),
            Some(PreviewContent::Text {lines, ..}) if lines[0] == "draft # source")
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "# source");
        app.open_text_editor(path, 1);
        finish(&mut app).await;
        assert_eq!(app.editing.view.as_ref().unwrap().value(), "draft # source");
    }

    #[tokio::test]
    async fn untitled_ctrl_n_save_as_never_overwrites_or_creates_before_save() {
        let (dir, mut app, existing) = fixture("original");
        key(&mut app, KeyCode::Char('n'), KeyModifiers::CONTROL);
        assert!(app.editing.in_preview);
        assert!(app.editing.view.as_ref().unwrap().document.is_untitled());
        assert!(!dir.path().join("Untitled-1").exists());
        app.handle_editor_paste("draft content");
        key(&mut app, KeyCode::Char('s'), KeyModifiers::CONTROL);
        app.handle_editor_paste("text.txt");
        key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
        finish(&mut app).await;
        assert_eq!(std::fs::read_to_string(existing).unwrap(), "original");
        assert_eq!(app.editing.view.as_ref().unwrap().value(), "draft content");
        key(&mut app, KeyCode::Char('s'), KeyModifiers::CONTROL);
        app.handle_editor_paste("draft.md");
        key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
        finish(&mut app).await;
        assert_eq!(
            std::fs::read_to_string(dir.path().join("draft.md")).unwrap(),
            "draft content"
        );
        assert!(!app.editing.view.as_ref().unwrap().document.is_untitled());
        assert!(!app.editing.view.as_ref().unwrap().dirty());
        key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
        assert!(
            app.editing.active(),
            "Esc must not close an inline document"
        );
        let id = app
            .workspace_tabs
            .for_path(&dir.path().join("draft.md"))
            .unwrap()
            .id;
        app.handle_workspace_tab_action(workspace_tabs::TabAction::Close(id));
        assert!(!app.editing.active());
    }

    const CONFLICTS: &str = "prefix\n<<<<<<< HEAD\nours\n||||||| base\nold\n=======\ntheirs\n>>>>>>> branch\nmiddle\n<<<<<<< HEAD\n=======\nincoming\n>>>>>>> branch\nsuffix\n";

    #[test]
    fn conflict_parser_rejects_malformed_blocks_and_understands_diff3() {
        let lines = |value: &str| value.split('\n').map(str::to_owned).collect::<Vec<_>>();
        let blocks = conflict_blocks(&lines(CONFLICTS));
        assert_eq!(
            blocks,
            vec![
                ConflictBlock {
                    start: 1,
                    base: Some(3),
                    separator: 5,
                    end: 7
                },
                ConflictBlock {
                    start: 9,
                    base: None,
                    separator: 10,
                    end: 12
                }
            ]
        );
        assert!(conflict_blocks(&lines("<<<<<<< HEAD\na\n=======\nb")).is_empty());
        assert!(conflict_blocks(&lines(
            "<<<<<<< HEAD\n<<<<<<< nested\n=======\n>>>>>>> branch"
        ))
        .is_empty());
        assert_eq!(
            conflict_blocks(&lines("<<<<<<<<< HEAD\na\n=========\nb\n>>>>>>>>> side")).len(),
            1
        );
    }

    #[tokio::test]
    async fn conflict_base_is_undoable_and_requires_an_explicit_marker() {
        let (_dir, mut app, path) = fixture(CONFLICTS);
        app.open_conflict_editor(path.clone());
        finish(&mut app).await;
        key(&mut app, KeyCode::Char('4'), KeyModifiers::ALT);
        let edited = app.editing.view.as_ref().unwrap().value();
        assert!(edited.starts_with("prefix\nold\nmiddle\n<<<<<<< HEAD"));
        key(&mut app, KeyCode::Char('4'), KeyModifiers::ALT);
        assert_eq!(app.editing.view.as_ref().unwrap().value(), edited);
        key(&mut app, KeyCode::Char('z'), KeyModifiers::CONTROL);
        assert_eq!(app.editing.view.as_ref().unwrap().value(), CONFLICTS);
        assert_eq!(std::fs::read_to_string(path).unwrap(), CONFLICTS);
    }

    #[tokio::test]
    async fn conflict_accept_both_and_empty_current_preserve_context_and_undo() {
        let (_dir, mut app, path) = fixture(CONFLICTS);
        app.open_conflict_editor(path.clone());
        finish(&mut app).await;
        let v = app.editing.view.as_ref().unwrap();
        assert_eq!(v.active_conflict(), Some(0));
        key(&mut app, KeyCode::Char('3'), KeyModifiers::ALT);
        let v = app.editing.view.as_ref().unwrap();
        assert_eq!(v.conflicts().len(), 1);
        assert!(v.value().starts_with("prefix\nours\ntheirs\nmiddle\n"));
        key(&mut app, KeyCode::Char('1'), KeyModifiers::ALT);
        let v = app.editing.view.as_ref().unwrap();
        assert_eq!(v.value(), "prefix\nours\ntheirs\nmiddle\nsuffix\n");
        assert!(v.conflicts().is_empty());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), CONFLICTS);
        key(&mut app, KeyCode::Char('z'), KeyModifiers::CONTROL);
        assert_eq!(app.editing.view.as_ref().unwrap().conflicts().len(), 1);
        key(&mut app, KeyCode::Char('z'), KeyModifiers::CONTROL);
        assert_eq!(app.editing.view.as_ref().unwrap().value(), CONFLICTS);
        key(&mut app, KeyCode::Char('y'), KeyModifiers::CONTROL);
        key(&mut app, KeyCode::Char('2'), KeyModifiers::ALT);
        key(&mut app, KeyCode::Char('s'), KeyModifiers::CONTROL);
        finish(&mut app).await;
        assert_eq!(
            std::fs::read_to_string(path).unwrap(),
            "prefix\nours\ntheirs\nmiddle\nincoming\nsuffix\n"
        );
    }

    #[tokio::test]
    async fn inline_conflict_mouse_action_targets_its_own_block() {
        let (_dir, mut app, path) = fixture(CONFLICTS);
        app.open_conflict_editor(path);
        finish(&mut app).await;
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 30)).unwrap();
        terminal
            .draw(|f| draw_editor(f, f.area(), &mut app, Palette::default()))
            .unwrap();
        let rect = app
            .editing
            .view
            .as_ref()
            .unwrap()
            .conflict_hits
            .iter()
            .find(|(_, action, target)| *action == ConflictAction::Incoming && *target == Some(9))
            .unwrap()
            .0;
        app.handle_editor_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: rect.x,
            row: rect.y,
            modifiers: KeyModifiers::NONE,
        });
        let v = app.editing.view.as_ref().unwrap();
        assert_eq!(v.conflicts().len(), 1);
        assert!(v.value().ends_with("middle\nincoming\nsuffix\n"));
        assert!(v.value().contains("||||||| base"));
    }

    #[tokio::test]
    async fn conflict_examples_in_regular_files_do_not_enable_resolution() {
        let (_dir, mut app, path) = fixture(CONFLICTS);
        app.open_text_editor(path, 1);
        finish(&mut app).await;
        assert!(!app.editing.view.as_ref().unwrap().conflict_mode);
        key(&mut app, KeyCode::Char('3'), KeyModifiers::ALT);
        assert_eq!(app.editing.view.as_ref().unwrap().value(), CONFLICTS);
    }

    #[tokio::test]
    async fn editor_opened_from_git_is_in_files_and_esc_never_reveals_git() {
        let (_dir, mut app, path) = fixture("original");
        app.session.activity = ActivityTab::Git;
        app.session.focus = PaneFocus::Preview;
        app.open_text_editor(path.clone(), 1);
        assert_eq!(
            app.session.activity,
            ActivityTab::Files,
            "Editor must not sit on top of the Git Diff Activity"
        );
        assert!(app.editing.active());
        finish(&mut app).await;
        assert!(app.editing.view.is_some());

        // Normal Esc closes the clean editor, without changing Activity.
        key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
        assert!(!app.editing.active());
        assert_eq!(app.session.activity, ActivityTab::Files);
        assert_eq!(app.session.focus, PaneFocus::List);
        key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
        assert_eq!(app.session.activity, ActivityTab::Files);
        assert_eq!(app.session.focus, PaneFocus::List);

        // A dirty draft retains the normal confirmation behavior.
        app.session.activity = ActivityTab::Git;
        app.session.focus = PaneFocus::Preview;
        app.open_text_editor(path, 1);
        finish(&mut app).await;
        key(&mut app, KeyCode::Char('x'), KeyModifiers::NONE);
        key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
        assert!(app.editing.exit_confirmation());
        assert_eq!(app.session.activity, ActivityTab::Files);
        key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
        assert!(
            app.editing.active(),
            "Esc on dirty confirmation keeps editing"
        );
        key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
        key(&mut app, KeyCode::Char('D'), KeyModifiers::NONE);
        assert!(!app.editing.active());
        assert_eq!(app.session.activity, ActivityTab::Files);
    }

    #[tokio::test]
    async fn multiline_unicode_paste_save_and_editor_shortcuts_are_isolated() {
        let (_dir, mut app, path) = fixture("尾行");
        app.open_text_editor(path.clone(), 1);
        finish(&mut app).await;
        for c in "qgsp中文".chars() {
            key(&mut app, KeyCode::Char(c), KeyModifiers::NONE);
        }
        key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
        app.handle_editor_paste("粘贴\r\nsecond");
        assert_eq!(
            app.editing.view.as_ref().unwrap().value(),
            "qgsp中文\n粘贴\nsecond尾行"
        );
        assert!(!app.session.should_quit);
        assert!(!app.in_git_sidebar());
        assert!(app.scm.pending_write.is_none());
        key(&mut app, KeyCode::Char('s'), KeyModifiers::CONTROL);
        finish(&mut app).await;
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "qgsp中文\n粘贴\nsecond尾行"
        );
        assert!(!app.editing.view.as_ref().unwrap().dirty());
        key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
        assert!(!app.editing.active());
    }

    #[tokio::test]
    async fn dirty_close_can_resume_discard_or_save_and_close() {
        let (_dir, mut app, path) = fixture("original");
        app.open_text_editor(path.clone(), 1);
        finish(&mut app).await;
        app.handle_editor_paste("draft ");
        key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
        assert!(app.editing.view.as_ref().unwrap().confirm_close);
        app.handle_editor_paste("ignored");
        key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
        assert!(!app.editing.view.as_ref().unwrap().confirm_close);
        key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
        key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
        assert!(app.editing.active(), "Enter should keep the draft");
        key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
        key(&mut app, KeyCode::Char('d'), KeyModifiers::NONE);
        assert!(!app.editing.active());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "original");
        app.open_text_editor(path.clone(), 1);
        finish(&mut app).await;
        app.handle_editor_paste("saved ");
        key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
        key(&mut app, KeyCode::Char('s'), KeyModifiers::CONTROL);
        finish(&mut app).await;
        assert!(!app.editing.active());
        assert_eq!(std::fs::read_to_string(path).unwrap(), "saved original");
    }

    #[tokio::test]
    async fn esc_clears_editor_selection_before_exiting() {
        let (_dir, mut app, path) = fixture("hello");
        app.open_text_editor(path, 1);
        finish(&mut app).await;
        key(&mut app, KeyCode::Char('a'), KeyModifiers::CONTROL);
        assert!(app.editing.has_selection());

        key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
        assert!(app.editing.active());
        assert!(!app.editing.has_selection());
        key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
        assert!(!app.editing.active());
    }

    #[tokio::test]
    async fn external_changes_keep_draft_and_disk_content() {
        let (_dir, mut app, path) = fixture("original");
        app.open_text_editor(path.clone(), 1);
        finish(&mut app).await;
        app.handle_editor_paste("draft ");
        std::fs::write(&path, "external").unwrap();
        key(&mut app, KeyCode::Char('s'), KeyModifiers::CONTROL);
        finish(&mut app).await;
        let view = app.editing.view.as_ref().unwrap();
        assert_eq!(view.value(), "draft original");
        assert!(view.dirty());
        assert!(view.message.contains("changed on disk"));
        assert_eq!(std::fs::read_to_string(path).unwrap(), "external");
    }

    #[tokio::test]
    async fn unicode_cursor_delete_join_undo_redo_and_small_viewports() {
        let (_dir, mut app, path) = fixture("中a\nsecond");
        app.open_text_editor(path.clone(), 1);
        finish(&mut app).await;
        key(&mut app, KeyCode::Right, KeyModifiers::NONE);
        key(&mut app, KeyCode::Backspace, KeyModifiers::NONE);
        assert_eq!(app.editing.view.as_ref().unwrap().value(), "a\nsecond");
        key(&mut app, KeyCode::Char('z'), KeyModifiers::CONTROL);
        assert_eq!(app.editing.view.as_ref().unwrap().value(), "中a\nsecond");
        key(&mut app, KeyCode::Char('y'), KeyModifiers::CONTROL);
        key(&mut app, KeyCode::End, KeyModifiers::NONE);
        key(&mut app, KeyCode::Delete, KeyModifiers::NONE);
        assert_eq!(app.editing.view.as_ref().unwrap().value(), "asecond");
        app.handle_editor_paste("\n\t你好\nline\n");
        for (w, h) in [(1, 1), (4, 3), (12, 5), (40, 10), (100, 30)] {
            let mut terminal =
                ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
            terminal
                .draw(|frame| draw_editor(frame, frame.area(), &mut app, Palette::default()))
                .unwrap();
        }
    }

    #[tokio::test]
    async fn selection_copy_cut_line_delete_paste_and_undo() {
        let (_dir, mut app, path) = fixture("中文\nsecond\nlast");
        app.open_text_editor(path.clone(), 1);
        finish(&mut app).await;
        key(&mut app, KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert!(app.editing.active());
        assert!(!app.session.should_quit);
        key(&mut app, KeyCode::Right, KeyModifiers::SHIFT);
        key(&mut app, KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert_eq!(app.editing.clipboard, "中");
        key(&mut app, KeyCode::Delete, KeyModifiers::NONE);
        assert_eq!(
            app.editing.view.as_ref().unwrap().value(),
            "文\nsecond\nlast"
        );
        key(&mut app, KeyCode::Char('z'), KeyModifiers::CONTROL);
        assert_eq!(
            app.editing.view.as_ref().unwrap().value(),
            "中文\nsecond\nlast"
        );
        key(&mut app, KeyCode::Left, KeyModifiers::NONE);
        key(&mut app, KeyCode::Char('x'), KeyModifiers::CONTROL);
        assert_eq!(app.editing.clipboard, "中文\n");
        assert_eq!(app.editing.view.as_ref().unwrap().value(), "second\nlast");
        key(&mut app, KeyCode::Char('v'), KeyModifiers::CONTROL);
        assert_eq!(
            app.editing.view.as_ref().unwrap().value(),
            "中文\nsecond\nlast"
        );
        key(&mut app, KeyCode::Char('a'), KeyModifiers::CONTROL);
        app.handle_editor_paste("replacement");
        assert_eq!(app.editing.view.as_ref().unwrap().value(), "replacement");
        key(&mut app, KeyCode::Char('z'), KeyModifiers::CONTROL);
        assert_eq!(
            app.editing.view.as_ref().unwrap().value(),
            "中文\nsecond\nlast"
        );
        for line in [2, 3] {
            app.editing.view = Some(TextEditor::new(
                text::load(_dir.path(), &path).unwrap(),
                line,
            ));
            key(&mut app, KeyCode::Char('x'), KeyModifiers::CONTROL);
            let expected = if line == 2 {
                "中文\nlast"
            } else {
                "中文\nsecond"
            };
            assert_eq!(app.editing.view.as_ref().unwrap().value(), expected);
            key(&mut app, KeyCode::Char('z'), KeyModifiers::CONTROL);
            assert_eq!(
                app.editing.view.as_ref().unwrap().value(),
                "中文\nsecond\nlast"
            );
        }
    }

    #[tokio::test]
    async fn copy_without_selection_copies_line_without_changing_cursor_or_document() {
        let (_dir, mut app, path) = fixture("中文\nlast\n");
        app.open_text_editor(path, 1);
        finish(&mut app).await;
        key(&mut app, KeyCode::Right, KeyModifiers::NONE);
        let view = app.editing.view.as_ref().unwrap();
        let before = view.snapshot(0, view.lines.len());
        key(&mut app, KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert_eq!(app.editing.clipboard, "中文\n");
        assert!(app.editing.clipboard_line);
        let view = app.editing.view.as_ref().unwrap();
        assert_eq!(
            (view.row, view.col, view.anchor),
            (before.row, before.col, before.anchor)
        );
        assert_eq!(view.value(), before.lines.join("\n"));
        assert!(!view.dirty());
        assert!(view.undo.is_empty());
        key(&mut app, KeyCode::Char('v'), KeyModifiers::CONTROL);
        assert_eq!(
            app.editing.view.as_ref().unwrap().value(),
            "中文\n中文\nlast\n"
        );
        key(&mut app, KeyCode::End, KeyModifiers::CONTROL);
        key(&mut app, KeyCode::Insert, KeyModifiers::CONTROL);
        assert_eq!(app.editing.clipboard, "\n");
        assert!(!app.session.should_quit);
    }

    #[tokio::test]
    async fn mouse_wheel_scrolls_viewport_without_moving_cursor_or_selecting() {
        let content = (0..30)
            .map(|i| format!("line {i}"))
            .collect::<Vec<_>>()
            .join("\n");
        let (_dir, mut app, path) = fixture(&content);
        app.open_text_editor(path, 1);
        finish(&mut app).await;
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(90, 12)).unwrap();
        terminal
            .draw(|f| draw_editor(f, f.area(), &mut app, Palette::default()))
            .unwrap();
        let area = app.editing.view.as_ref().unwrap().viewport;
        let event = |kind| MouseEvent {
            kind,
            column: area.x + 2,
            row: area.y,
            modifiers: KeyModifiers::NONE,
        };

        // A click sets the anchor. Wheel events must not extend it.
        app.handle_editor_mouse(event(MouseEventKind::Down(MouseButton::Left)));
        app.handle_editor_mouse(event(MouseEventKind::Up(MouseButton::Left)));
        let before = {
            let v = app.editing.view.as_ref().unwrap();
            (v.row, v.col, v.anchor)
        };
        app.handle_editor_mouse(event(MouseEventKind::ScrollDown));
        {
            let v = app.editing.view.as_ref().unwrap();
            assert_eq!((v.row, v.col, v.anchor), before);
            assert!(v.selection().is_none());
            assert_eq!(v.top, 3);
        }
        terminal
            .draw(|f| draw_editor(f, f.area(), &mut app, Palette::default()))
            .unwrap();
        assert_eq!(
            app.editing.view.as_ref().unwrap().top,
            3,
            "render must not snap the wheel-scrolled viewport back to the caret"
        );
        app.handle_editor_mouse(event(MouseEventKind::ScrollUp));
        assert_eq!(app.editing.view.as_ref().unwrap().top, 0);
        app.handle_editor_mouse(event(MouseEventKind::ScrollDown));
        app.handle_editor_mouse(event(MouseEventKind::ScrollDown));
        assert_eq!(app.editing.view.as_ref().unwrap().top, 6);
        key(&mut app, KeyCode::Down, KeyModifiers::NONE);
        terminal
            .draw(|f| draw_editor(f, f.area(), &mut app, Palette::default()))
            .unwrap();
        let v = app.editing.view.as_ref().unwrap();
        assert!(v.follow_cursor);
        assert!(v.row >= v.top && v.row < v.top + v.viewport.height as usize);
        assert!(v.selection().is_none());
    }

    #[tokio::test]
    async fn editor_drag_autoscroll_extends_both_directions_and_stops_on_release() {
        let text = (0..40)
            .map(|i| format!("line {i:02}"))
            .collect::<Vec<_>>()
            .join("\n");
        let (_dir, mut app, path) = fixture(&text);
        app.open_text_editor(path, 1);
        finish(&mut app).await;
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(90, 12)).unwrap();
        terminal
            .draw(|f| draw_editor(f, f.area(), &mut app, Palette::default()))
            .unwrap();
        let area = app.editing.view.as_ref().unwrap().viewport;
        let event = |kind, x, y| MouseEvent {
            kind,
            column: x,
            row: y,
            modifiers: KeyModifiers::NONE,
        };
        let down = MouseEventKind::Down(MouseButton::Left);
        let drag = MouseEventKind::Drag(MouseButton::Left);
        let up = MouseEventKind::Up(MouseButton::Left);
        app.handle_editor_mouse(event(down, area.x, area.y));
        app.handle_editor_mouse(event(drag, area.x + 7, area.bottom() - 1));
        assert!(app.selection_autoscroll_active());
        for _ in 0..8 {
            app.tick_selection_autoscroll();
            terminal
                .draw(|f| draw_editor(f, f.area(), &mut app, Palette::default()))
                .unwrap();
        }
        let v = app.editing.view.as_ref().unwrap();
        assert_eq!(v.top, 8);
        assert_eq!(v.anchor, Some((0, 0)));
        assert_eq!(v.row, 8 + area.height as usize - 1);
        assert!(v.selected_text().unwrap().contains("line 08"));
        app.handle_editor_mouse(event(up, area.x + 7, area.bottom() - 1));
        assert!(!app.selection_autoscroll_active());
        app.tick_selection_autoscroll();
        assert_eq!(app.editing.view.as_ref().unwrap().top, 8);
        app.handle_editor_mouse(event(down, area.x + 7, area.y + 2));
        app.handle_editor_mouse(event(drag, area.x, area.y));
        for _ in 0..12 {
            app.tick_selection_autoscroll();
            terminal
                .draw(|f| draw_editor(f, f.area(), &mut app, Palette::default()))
                .unwrap();
        }
        let v = app.editing.view.as_ref().unwrap();
        assert_eq!(v.top, 0);
        assert_eq!(v.row, 0);
        assert!(!app.selection_autoscroll_active());
        assert!(v.selected_text().unwrap().starts_with("line 00"));
        app.handle_editor_mouse(event(up, area.x, area.y));
        assert!(!app.editing.view.as_ref().unwrap().dragging);
    }

    #[tokio::test]
    async fn mouse_drag_highlights_unicode_selection_and_backspace_deletes_it() {
        let (_dir, mut app, path) = fixture("中abc\nnext");
        app.open_text_editor(path, 1);
        finish(&mut app).await;
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(90, 12)).unwrap();
        terminal
            .draw(|f| draw_editor(f, f.area(), &mut app, Palette::default()))
            .unwrap();
        let area = app.editing.view.as_ref().unwrap().viewport;
        for (kind, x) in [
            (MouseEventKind::Down(MouseButton::Left), area.x),
            (MouseEventKind::Drag(MouseButton::Left), area.x + 3),
            (MouseEventKind::Up(MouseButton::Left), area.x + 3),
        ] {
            app.handle_editor_mouse(MouseEvent {
                kind,
                column: x,
                row: area.y,
                modifiers: KeyModifiers::NONE,
            });
        }
        assert_eq!(
            app.editing
                .view
                .as_ref()
                .unwrap()
                .selected_text()
                .as_deref(),
            Some("中a")
        );
        terminal
            .draw(|f| draw_editor(f, f.area(), &mut app, Palette::default()))
            .unwrap();
        assert_eq!(
            terminal.backend().buffer()[(area.x, area.y)].bg,
            Palette::default().selection
        );
        key(&mut app, KeyCode::Backspace, KeyModifiers::NONE);
        assert_eq!(app.editing.view.as_ref().unwrap().value(), "bc\nnext");
    }

    #[tokio::test]
    async fn binary_load_failure_and_cancelled_load_do_not_open_editor() {
        let (_dir, mut app, path) = fixture("\0binary");
        app.open_text_editor(path.clone(), 1);
        finish(&mut app).await;
        assert!(!app.editing.active());
        assert!(app.session.status.contains("Binary"));
        std::fs::write(&path, "text").unwrap();
        app.open_text_editor(path, 1);
        key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
        app.poll_editor();
        assert!(!app.editing.active());
    }

    #[tokio::test]
    async fn editor_scrollbar_renders_and_drags_without_moving_cursor() {
        let content = (1..=60)
            .map(|i| format!("line {i}"))
            .collect::<Vec<_>>()
            .join("\n");
        let (_dir, mut app, path) = fixture(&content);
        app.open_text_editor(path, 1);
        finish(&mut app).await;
        let backend = ratatui::backend::TestBackend::new(60, 14);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal
            .draw(|f| draw_editor(f, f.area(), &mut app, Palette::default()))
            .unwrap();
        let (bar, viewport, row, col) = {
            let v = app.editing.view.as_ref().unwrap();
            (v.scrollbar, v.viewport, v.row, v.col)
        };
        assert_eq!(bar.width, 1);
        assert!(bar.height >= 3);
        assert!(viewport.right() <= bar.x);
        let buf = terminal.backend().buffer();
        let glyphs: Vec<&str> = (bar.y..bar.bottom())
            .map(|y| buf[(bar.x, y)].symbol())
            .collect();
        assert!(glyphs.contains(&"┃") && glyphs.contains(&"│"));
        let event = |kind, y| MouseEvent {
            kind,
            column: bar.x,
            row: y,
            modifiers: KeyModifiers::NONE,
        };
        app.handle_editor_mouse(event(MouseEventKind::Down(MouseButton::Left), bar.y));
        app.handle_editor_mouse(event(
            MouseEventKind::Drag(MouseButton::Left),
            bar.bottom() - 1,
        ));
        app.handle_editor_mouse(event(
            MouseEventKind::Up(MouseButton::Left),
            bar.bottom() - 1,
        ));
        let v = app.editing.view.as_ref().unwrap();
        assert!(v.top > 0);
        assert!(!v.follow_cursor);
        assert!(v.scrollbar_drag.is_none());
        assert_eq!((v.row, v.col), (row, col));
    }
}
