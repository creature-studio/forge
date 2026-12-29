//! Incremental file-local find, independent of the preview's loaded pages.
//! The scanner reads bounded buffers and keeps match coordinates, not file text.
use super::*;
use std::io::{BufRead, BufReader};
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

const MAX_MATCHES: usize = 20_000;
const MAX_SCAN_BYTES: u64 = 128 * 1024 * 1024;
const MAX_LINE_BYTES: usize = 1024 * 1024;
const MAX_QUERY_BYTES: usize = 180;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct FileMatch {
    pub line: usize, // 1-based source line or split row
    pub column: Option<forge_ui::DiffColumn>,
    pub start: usize, // source bytes for files, display cells for Diff
    pub end: usize,
}

#[derive(Default)]
pub(super) struct FileFindState {
    pub diff: bool,
    pub open: bool,
    pub(super) bar: find_bar::Geometry,
    pub input_active: bool,
    pub path: PathBuf,
    pub query: String,
    pub cursor: usize, // UTF-8 byte index at a character boundary
    pub(super) anchor: Option<usize>,
    pub match_case: bool,
    pub whole_word: bool,
    pub regex: bool,
    pub matches: Vec<FileMatch>,
    pub active: Option<usize>,
    pub pending: Option<JobHandle<Result<FindScan, String>>>,
    pub capped: bool,
    pub error: Option<String>,
    pub jump_target: Option<usize>,
}

impl FileFindState {
    pub(super) fn selection(&self) -> Option<Range<usize>> {
        let anchor = self.anchor?;
        (anchor != self.cursor).then(|| anchor.min(self.cursor)..anchor.max(self.cursor))
    }

    fn select_all(&mut self) {
        self.cursor = self.query.len();
        self.anchor = (!self.query.is_empty()).then_some(0);
    }

    fn previous(&self) -> usize {
        self.query
            .grapheme_indices(true)
            .take_while(|(at, _)| *at < self.cursor)
            .last()
            .map_or(0, |(at, _)| at)
    }

    fn next(&self) -> usize {
        self.query
            .grapheme_indices(true)
            .find_map(|(at, _)| (at > self.cursor).then_some(at))
            .unwrap_or(self.query.len())
    }

    pub(super) fn move_to(&mut self, position: usize, selecting: bool) {
        if selecting {
            self.anchor.get_or_insert(self.cursor);
        } else {
            self.anchor = None;
        }
        self.cursor = position;
    }

    fn replace_range(&mut self, range: Range<usize>, text: &str) -> bool {
        let changed = self.query[range.clone()] != *text;
        self.cursor = range.start + text.len();
        self.query.replace_range(range, text);
        self.anchor = None;
        changed
    }

    fn insert_text(&mut self, text: &str) -> bool {
        let range = self.selection().unwrap_or(self.cursor..self.cursor);
        let available = MAX_QUERY_BYTES.saturating_sub(self.query.len() - range.len());
        let mut value = String::new();
        for ch in text.chars().filter(|ch| !ch.is_control()) {
            if value.len() + ch.len_utf8() > available {
                break;
            }
            value.push(ch);
        }
        if value.is_empty() {
            return false;
        }
        self.replace_range(range, &value)
    }

    fn delete(&mut self, backward: bool) -> bool {
        let range = self.selection().unwrap_or_else(|| {
            if backward {
                self.previous()..self.cursor
            } else {
                self.cursor..self.next()
            }
        });
        self.replace_range(range, "")
    }
}

pub(super) struct FindScan {
    matches: Vec<FileMatch>,
    capped: bool,
}

fn compile_pattern(
    query: &str,
    match_case: bool,
    whole_word: bool,
    regex: bool,
) -> Result<regex::Regex, String> {
    // Share query semantics with workspace content and live-editor find,
    // but use the raw iterator below: this scanner has its own larger,
    // file-local result budget and must not inherit an excerpt's line cap.
    forge_fs::workspace::ContentMatcher::compile_regex(query, match_case, whole_word, regex)
        .map_err(|e| format!("Invalid expression: {e}"))
}

fn scan_file(path: &Path, pattern: &regex::Regex) -> Result<FindScan, String> {
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut reader = BufReader::with_capacity(32 * 1024, file);
    let mut line = Vec::<u8>::new();
    let mut consumed = 0u64;
    let mut row = 0usize;
    let mut matches = Vec::new();
    let mut capped = false;
    loop {
        let mut seen_line = false;
        line.clear();
        loop {
            let buffer = reader.fill_buf().map_err(|e| e.to_string())?;
            if buffer.is_empty() {
                break;
            }
            seen_line = true;
            let count = buffer
                .iter()
                .position(|b| *b == b'\n')
                .map_or(buffer.len(), |i| i + 1);
            let remaining = MAX_SCAN_BYTES.saturating_sub(consumed) as usize;
            let take = count.min(remaining);
            if line.len() < MAX_LINE_BYTES {
                let keep = take.min(MAX_LINE_BYTES - line.len());
                line.extend_from_slice(&buffer[..keep]);
            }
            let newline = buffer.get(count.saturating_sub(1)) == Some(&b'\n');
            reader.consume(take);
            consumed += take as u64;
            if take < count || consumed >= MAX_SCAN_BYTES {
                capped = true;
                break;
            }
            if newline {
                break;
            }
        }
        if !seen_line {
            break;
        }
        row += 1;
        if let Ok(text) = std::str::from_utf8(&line) {
            let text = text.trim_end_matches(['\r', '\n']);
            for found in pattern.find_iter(text) {
                if matches.len() >= MAX_MATCHES {
                    capped = true;
                    break;
                }
                matches.push(FileMatch {
                    line: row,
                    column: None,
                    start: found.start(),
                    end: found.end(),
                });
            }
        }
        if capped {
            break;
        }
    }
    Ok(FindScan { matches, capped })
}

fn scan_diff(snapshot: forge_ui::DiffSnapshot, pattern: &regex::Regex) -> FindScan {
    use unicode_width::UnicodeWidthStr;
    let mut matches = Vec::new();
    for (row, column, text) in snapshot.code() {
        let (mut byte, mut cell) = (0, 0);
        for found in pattern.find_iter(text) {
            if matches.len() == MAX_MATCHES {
                return FindScan {
                    matches,
                    capped: true,
                };
            }
            let start = cell + text[byte..found.start()].width();
            cell = start + found.as_str().width();
            byte = found.end();
            matches.push(FileMatch {
                line: row + 1,
                column: Some(column),
                start,
                end: cell,
            });
        }
    }
    FindScan {
        matches,
        capped: false,
    }
}

impl App {
    pub(super) fn open_diff_find(&mut self) {
        if self.preview_state.preview_loading
            || self.preview_state.pending_diff.is_some()
            || self.preview_state.file_diff.is_none()
        {
            self.session.status = "Wait for the diff to load".into();
            return;
        }
        if !self.preview_state.find.diff {
            self.reset_file_find();
            self.preview_state.find.diff = true;
        }
        self.show_preview_find();
    }

    pub(super) fn open_file_find(&mut self) {
        if !matches!(self.preview_state.preview_mode, PreviewMode::File)
            || self.preview_state.preview_loading
        {
            self.session.status = "Open a text file first to find within it".into();
            return;
        }
        let Some(preview) = self.preview_state.preview.as_ref() else {
            return;
        };
        if !matches!(preview.content, PreviewContent::Text { .. }) {
            return;
        }
        let path = preview.path.clone();
        if self.preview_state.find.path != path {
            self.preview_state.find = FileFindState::default();
            self.preview_state.find.path = path;
        }
        if self.markdown_available() {
            self.preview_state.markdown_code = true;
        }
        self.show_preview_find();
    }

    fn show_preview_find(&mut self) {
        self.preview_state.find.open = true;
        self.focus_find_input();
        self.preview_state.find.select_all();
        if !self.preview_state.find.query.is_empty() && self.preview_state.find.matches.is_empty() {
            self.start_file_find();
        }
    }

    pub(super) fn close_file_find(&mut self) {
        self.preview_state.find.open = false;
        self.blur_find_input();
        self.preview_state.find.jump_target = None;
        self.preview_state.find.pending = None;
        self.services.jobs.cancel_key("fs:file-find");
    }

    pub(super) fn reset_file_find(&mut self) {
        self.close_file_find();
        self.preview_state.find = FileFindState::default();
    }

    pub(super) fn start_file_find(&mut self) {
        let find = &mut self.preview_state.find;
        find.pending = None;
        find.matches.clear();
        find.active = None;
        find.error = None;
        find.capped = false;
        find.jump_target = None;
        self.services.jobs.cancel_key("fs:file-find");
        if find.query.is_empty() || (!find.diff && find.path.as_os_str().is_empty()) {
            return;
        }
        let path = find.path.clone();
        let query = find.query.clone();
        let match_case = find.match_case;
        let whole_word = find.whole_word;
        let regex = find.regex;
        let snapshot = if find.diff {
            let Some(snapshot) = self.preview_state.diff_snapshot() else {
                return;
            };
            Some(snapshot)
        } else {
            None
        };
        self.preview_state.find.pending = Some(self.services.jobs.spawn(
            JobPriority::Normal,
            Some("fs:file-find".into()),
            async move {
                // The scheduler cancels superseded jobs while this debounce is
                // sleeping, avoiding one full file scan per typed character.
                tokio::time::sleep(std::time::Duration::from_millis(140)).await;
                tokio::task::spawn_blocking(move || {
                    let pattern = compile_pattern(&query, match_case, whole_word, regex)?;
                    match snapshot {
                        Some(rows) => Ok(scan_diff(rows, &pattern)),
                        None => scan_file(&path, &pattern),
                    }
                })
                .await
                .map_err(|e| e.to_string())?
            },
        ));
    }

    pub(super) fn poll_file_find(&mut self) -> bool {
        let Some((_, result)) =
            pending_request::take_ready(&mut self.preview_state.find.pending, |job| job.try_join())
        else {
            return false;
        };
        let diff = self.preview_state.find.diff;
        if !self.preview_state.find.open
            || diff != matches!(self.preview_state.preview_mode, PreviewMode::Diff)
        {
            return true;
        }
        if !diff
            && self
                .preview_state
                .preview
                .as_ref()
                .is_none_or(|p| p.path != self.preview_state.find.path)
        {
            return true;
        }
        match result {
            Ok(Ok(scan)) => {
                let find = &mut self.preview_state.find;
                find.capped = scan.capped;
                find.matches = scan.matches;
                if !find.matches.is_empty() {
                    let here = if diff {
                        self.preview_state.presentation.preview_scroll + 1
                    } else {
                        self.preview_source_line()
                    };
                    let index = self
                        .preview_state
                        .find
                        .matches
                        .partition_point(|m| m.line < here);
                    self.preview_state.find.active =
                        Some(index.min(self.preview_state.find.matches.len() - 1));
                    self.navigate_file_find_to_active();
                }
            }
            Ok(Err(e)) => self.preview_state.find.error = Some(e),
            Err(JobError::Cancelled | JobError::Shutdown) => {}
        }
        true
    }

    pub(super) fn navigate_file_find(&mut self, next: bool) {
        let find = &mut self.preview_state.find;
        if find.matches.is_empty() {
            return;
        }
        let last = find.matches.len() - 1;
        find.active = Some(match find.active {
            None => {
                if next {
                    0
                } else {
                    last
                }
            }
            Some(i) if next => (i + 1) % find.matches.len(),
            Some(0) => last,
            Some(i) => i - 1,
        });
        self.navigate_file_find_to_active();
    }

    fn navigate_file_find_to_active(&mut self) {
        let find = &self.preview_state.find;
        let Some(index) = find.active else {
            return;
        };
        let Some(target) = find.matches.get(index) else {
            return;
        };
        let target_line = target.line;
        if let Some(column) = target.column {
            let area = self.layout_state.geometry.preview_inner;
            self.preview_state.reveal_diff_match(
                area,
                target_line - 1,
                column,
                target.start,
                target.end,
            );
            return;
        }
        self.preview_state.find.jump_target = Some(target_line);
        self.advance_file_find_jump();
    }

    pub(super) fn advance_file_find_jump(&mut self) {
        if !self.preview_state.find.open {
            self.preview_state.find.jump_target = None;
            return;
        }
        let Some(line) = self.preview_state.find.jump_target else {
            return;
        };
        let Some(preview) = self.preview_state.preview.as_ref() else {
            return;
        };
        if preview.path != self.preview_state.find.path {
            self.preview_state.find.jump_target = None;
            return;
        }
        let PreviewContent::Text {
            lines, truncated, ..
        } = &preview.content
        else {
            return;
        };
        if lines.len() >= line {
            self.preview_state.find.jump_target = None;
            self.preview_state.navigation.pending_source_line = Some(line);
            self.preview_state.navigation.pending_find_byte = self
                .preview_state
                .find
                .active
                .and_then(|i| self.preview_state.find.matches.get(i))
                .map(|hit| hit.start);
            self.preview_state.presentation.preview_scroll = self
                .preview_state
                .presentation
                .text_rows
                .source_to_row(line);
        } else if *truncated {
            self.maybe_request_preview_page();
        } else {
            self.preview_state.find.jump_target = None;
        }
    }

    pub(super) fn apply_preview_find_action(&mut self, action: crate::find_bar::Action) {
        use crate::find_bar::Action;
        match action {
            Action::Close => self.close_file_find(),
            Action::Next => self.navigate_file_find(true),
            Action::Previous => self.navigate_file_find(false),
            Action::Case | Action::Word | Action::Regex => {
                let f = &mut self.preview_state.find;
                let flag = match action {
                    Action::Case => &mut f.match_case,
                    Action::Word => &mut f.whole_word,
                    _ => &mut f.regex,
                };
                *flag = !*flag;
                self.start_file_find();
            }
            // Read-only previews never advertise a replacement field or mutate the source.
            Action::Replace | Action::ReplaceAll => {}
        }
    }

    pub(super) fn handle_file_find_key(&mut self, key: KeyEvent) {
        if key
            .modifiers
            .contains(KeyModifiers::CONTROL | KeyModifiers::SHIFT)
            && matches!(key.code, KeyCode::Char('f' | 'F'))
        {
            self.close_file_find();
            self.open_tools(tools::PanelKind::Content);
            return;
        }
        if let Some(action) = crate::find_bar::Action::from_key(key, false, false) {
            self.apply_preview_find_action(action);
            return;
        }
        if matches!(key.code, KeyCode::Tab) {
            self.blur_find_input();
            return;
        }
        if key.modifiers.contains(KeyModifiers::ALT) {
            return;
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        if ctrl && matches!(key.code, KeyCode::Char('c' | 'C' | 'x' | 'X')) {
            if let Some(range) = self.preview_state.find.selection() {
                let selected = self.preview_state.find.query[range.clone()].to_owned();
                self.editing.copy_field_text(selected);
                if matches!(key.code, KeyCode::Char('x' | 'X'))
                    && self.preview_state.find.replace_range(range, "")
                {
                    self.start_file_find();
                }
            }
            return;
        }
        if ctrl && matches!(key.code, KeyCode::Char('v' | 'V')) {
            let text = self.editing.paste_field_text();
            self.handle_file_find_paste(&text);
            return;
        }
        let find = &mut self.preview_state.find;
        let changed = match key.code {
            KeyCode::Char('a' | 'A' | 'f' | 'F') if ctrl => {
                find.select_all();
                false
            }
            KeyCode::Char(c)
                if !c.is_control()
                    && (key.modifiers.is_empty() || key.modifiers == KeyModifiers::SHIFT) =>
            {
                let mut bytes = [0; 4];
                find.insert_text(c.encode_utf8(&mut bytes))
            }
            KeyCode::Backspace => find.delete(true),
            KeyCode::Delete => find.delete(false),
            KeyCode::Left => {
                let at = if shift {
                    find.previous()
                } else {
                    find.selection()
                        .map_or_else(|| find.previous(), |range| range.start)
                };
                find.move_to(at, shift);
                false
            }
            KeyCode::Right => {
                let at = if shift {
                    find.next()
                } else {
                    find.selection()
                        .map_or_else(|| find.next(), |range| range.end)
                };
                find.move_to(at, shift);
                false
            }
            KeyCode::Home => {
                find.move_to(0, shift);
                false
            }
            KeyCode::End => {
                find.move_to(find.query.len(), shift);
                false
            }
            _ => false,
        };
        if changed {
            self.start_file_find();
        }
    }

    pub(super) fn handle_file_find_paste(&mut self, text: &str) {
        if !self.preview_state.find.open || !self.preview_state.find.input_active {
            return;
        }
        if self.preview_state.find.insert_text(text) {
            self.start_file_find();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn diff_find_counts_context_once_and_maps_both_sides_in_cells() {
        use forge_model::{DiffLine, DiffLineKind::*};
        use forge_ui::DiffColumn::*;
        let lines = [
            (Header, "@@ -1,2 +1,2 @@"),
            (Context, " 中文 needle"),
            (Delete, "-needle old"),
            (Add, "+new needle"),
        ]
        .map(|(kind, text)| DiffLine {
            kind,
            text: text.into(),
        });
        let mut cache = forge_ui::SplitRowsCache::default();
        let snapshot = cache.snapshot(&lines);
        cache.clear();
        let hits = scan_diff(
            snapshot,
            &compile_pattern("NEEDLE", false, true, false).unwrap(),
        );
        let positions: Vec<_> = hits
            .matches
            .iter()
            .map(|m| (m.column.unwrap(), m.start, m.end))
            .collect();
        assert_eq!(positions, [(Both, 5, 11), (Old, 0, 6), (New, 4, 10)]);
    }

    #[test]
    fn streaming_scan_reads_past_preview_limit_and_retains_utf8_byte_offsets() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("server.log");
        let content = (1..=2800)
            .map(|line| {
                if line == 1753 {
                    format!("{line} 发生错误: ERROR code=42 error\n")
                } else {
                    format!("{line} request completed successfully\n")
                }
            })
            .collect::<String>();
        std::fs::write(&path, content).unwrap();

        let insensitive = compile_pattern("error", false, false, false).unwrap();
        let found = scan_file(&path, &insensitive).unwrap();
        assert_eq!(found.matches.len(), 2);
        assert!(found.matches.iter().all(|m| m.line == 1753));
        assert_eq!(found.matches[0].start, "1753 发生错误: ".len());
        assert_eq!(found.matches[0].end - found.matches[0].start, 5);

        let sensitive = compile_pattern("ERROR", true, false, false).unwrap();
        let found = scan_file(&path, &sensitive).unwrap();
        assert_eq!(found.matches.len(), 1);

        let words = compile_pattern("error", false, true, false).unwrap();
        let found = scan_file(&path, &words).unwrap();
        assert_eq!(found.matches.len(), 2);

        let regex = compile_pattern(r"code=\d{2}", true, false, true).unwrap();
        assert_eq!(scan_file(&path, &regex).unwrap().matches.len(), 1);
        assert!(compile_pattern("[", true, false, true).is_err());
    }

    #[test]
    fn whole_word_preview_matches_punctuation_unicode_and_zero_width() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("large-readonly.txt");
        std::fs::write(
            &path,
            format!(
                "C++ C++x xC++ C++。\n汉字 汉字甲 甲汉字\n\n{}\n",
                "C++ ".repeat(600)
            ),
        )
        .unwrap();
        let literal = compile_pattern("C++", true, true, false).unwrap();
        let found = scan_file(&path, &literal).unwrap();
        // Workspace content excerpts cap ranges per line, but preview
        // allows up to 20,000 coordinates across the source file.
        assert_eq!(found.matches.len(), 602);
        assert_eq!(
            (
                found.matches[0].line,
                found.matches[0].start,
                found.matches[0].end
            ),
            (1, 0, 3)
        );
        assert_eq!(
            (
                found.matches[1].line,
                found.matches[1].start,
                found.matches[1].end
            ),
            (1, 14, 17)
        );
        assert_eq!(found.matches.iter().filter(|m| m.line == 4).count(), 600);
        let unicode =
            scan_file(&path, &compile_pattern("汉字", true, true, false).unwrap()).unwrap();
        assert_eq!(unicode.matches.len(), 1);
        assert_eq!(
            (
                unicode.matches[0].line,
                unicode.matches[0].start,
                unicode.matches[0].end
            ),
            (2, 0, "汉字".len())
        );
        let zero = scan_file(&path, &compile_pattern("^$", true, true, true).unwrap()).unwrap();
        assert_eq!(
            zero.matches,
            vec![FileMatch {
                line: 3,
                column: None,
                start: 0,
                end: 0
            }]
        );
    }

    #[tokio::test]
    async fn selecting_preview_query_preserves_hits_and_paste_replaces_unicode_selection() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("find.log");
        std::fs::write(&file, "中文e\u{301}末尾").unwrap();
        let mut app = create_workspace_at(ColorMode::Ansi16, dir.path().to_owned());
        ready_file(&mut app, &file).await;
        app.open_file_find();
        app.preview_state.find.query = "中文e\u{301}".into();
        app.preview_state.find.cursor = app.preview_state.find.query.len();
        let hits = vec![FileMatch {
            line: 1,
            column: None,
            start: 0,
            end: 9,
        }];
        app.preview_state.find.matches = hits.clone();
        app.preview_state.find.active = Some(0);
        app.handle_file_find_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL));
        assert_eq!(app.preview_state.find.query, "中文e\u{301}");
        assert_eq!(app.preview_state.find.selection(), Some(0..9));
        assert_eq!(app.preview_state.find.matches, hits);
        assert_eq!(app.preview_state.find.active, Some(0));
        assert!(app.preview_state.find.pending.is_none());

        app.handle_file_find_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
        assert_eq!(app.preview_state.find.selection(), None);
        app.handle_file_find_key(KeyEvent::new(KeyCode::Left, KeyModifiers::SHIFT));
        assert_eq!(app.preview_state.find.selection(), Some(6..9));
        app.handle_file_find_paste("新\r\n");
        assert_eq!(app.preview_state.find.query, "中文新");
        assert_eq!(app.preview_state.find.cursor, 9);
        assert!(app.preview_state.find.pending.is_some());
        assert!(app.preview_state.find.selection().is_none());

        // Closing/reopening retains the previous completed search and selects
        // the existing query for replacement instead of clearing it.
        app.close_file_find();
        app.preview_state.find.matches = hits.clone();
        app.preview_state.find.active = Some(0);
        app.open_file_find();
        assert_eq!(app.preview_state.find.selection(), Some(0..9));
        assert_eq!(app.preview_state.find.matches, hits);
        assert!(app.preview_state.find.pending.is_none());
        app.handle_file_find_key(KeyEvent::new(KeyCode::Char('v'), KeyModifiers::CONTROL));
        // An empty clipboard is harmless; explicit paste below tests budget.
        app.preview_state.find.select_all();
        app.handle_file_find_paste(&"界".repeat(100));
        assert_eq!(app.preview_state.find.query.len(), MAX_QUERY_BYTES);
        app.handle_file_find_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE));
        assert_eq!(app.preview_state.find.query.len(), MAX_QUERY_BYTES);
        app.handle_file_find_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL));
        app.handle_file_find_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL));
        assert!(app.preview_state.find.query.is_empty());
        app.handle_file_find_key(KeyEvent::new(KeyCode::Char('v'), KeyModifiers::CONTROL));
        assert_eq!(app.preview_state.find.query, "界".repeat(60));
    }

    async fn ready_file(app: &mut App, path: &Path) {
        tokio::time::timeout(Duration::from_secs(4), async {
            loop {
                app.poll_pending_list();
                if app.files.pending_lists.is_empty() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        app.files.selected = app
            .files
            .visible
            .iter()
            .position(|row| row.entry.path == path)
            .unwrap();
        app.request_preview_for_selection();
        tokio::time::timeout(Duration::from_secs(4), async {
            loop {
                app.poll_pending_preview();
                if app.preview_state.pending_preview.is_none() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn find_jumps_into_not_yet_loaded_page_and_preserves_wrap_mapping() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("long.log");
        let content = (1..=2800)
            .map(|n| {
                if n == 1744 {
                    format!(
                        "{n} {}needle final target — 中文\n",
                        "long prefix ".repeat(12)
                    )
                } else {
                    format!("{n} some verbose test line\n")
                }
            })
            .collect::<String>();
        std::fs::write(&file, content).unwrap();
        let mut app = create_workspace_at(ColorMode::Ansi16, dir.path().to_owned());
        ready_file(&mut app, &file).await;
        app.layout_state.geometry.preview_inner.height = 20;
        app.layout_state.geometry.preview_inner.width = 40;
        app.open_file_find();
        assert!(app.preview_state.find.open);
        app.preview_state.find.query = "needle".into();
        app.preview_state.find.cursor = 6;
        app.start_file_find();
        tokio::time::timeout(Duration::from_secs(8), async {
            loop {
                app.poll_file_find();
                app.poll_pending_page();
                if app.preview_state.find.pending.is_none()
                    && app.preview_state.find.jump_target.is_none()
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(app.preview_state.find.matches.len(), 1);
        assert_eq!(app.preview_state.find.active, Some(0));
        assert_eq!(app.preview_state.find.matches[0].line, 1744);
        assert_eq!(app.preview_state.navigation.pending_source_line, Some(1744));
        let byte = app.preview_state.find.matches[0].start;
        assert_eq!(app.preview_state.navigation.pending_find_byte, Some(byte));
        assert!(matches!(
            &app.preview_state.preview.as_ref().unwrap().content,
            PreviewContent::Text { lines, .. } if lines.len() >= 1744
        ));
        assert!(app.preview_state.find.jump_target.is_none());

        app.navigate_file_find(true);
        assert_eq!(app.preview_state.find.active, Some(0));
        app.handle_file_find_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(!app.preview_state.find.open);
        assert_eq!(app.preview_state.navigation.pending_source_line, Some(1744));
    }

    #[tokio::test]
    async fn closing_find_cancels_search_and_does_not_change_scroll_later() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("source.log");
        std::fs::write(
            &file,
            (0..1000)
                .map(|n| format!("{n} search text\n"))
                .collect::<String>(),
        )
        .unwrap();
        let mut app = create_workspace_at(ColorMode::Ansi16, dir.path().to_owned());
        ready_file(&mut app, &file).await;
        app.session.focus = PaneFocus::Preview;
        app.preview_state.presentation.preview_scroll = 10;
        app.open_file_find();
        app.preview_state.find.query = "search".into();
        app.start_file_find();
        assert!(app.preview_state.find.pending.is_some());
        app.handle_file_find_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(!app.preview_state.find.open);
        assert!(app.preview_state.find.pending.is_none());
        assert!(app.preview_state.find.jump_target.is_none());
        tokio::time::sleep(Duration::from_millis(200)).await;
        app.poll_file_find();
        assert_eq!(app.preview_state.presentation.preview_scroll, 10);
        assert!(app.preview_state.find.matches.is_empty());

        // Reopen keeps the previous query but starts a fresh scan.
        app.open_file_find();
        assert!(app.preview_state.find.open);
        assert!(app.preview_state.find.pending.is_some());
    }

    #[tokio::test]
    async fn find_shortcuts_leave_workspace_search_and_preview_scroll_accessible() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("sample.log");
        // Large files retain the paged read-only viewer and its search.
        std::fs::write(&file, "hello\nHELLO\n".repeat(200_000)).unwrap();
        let mut app = create_workspace_at(ColorMode::Ansi16, dir.path().to_owned());
        ready_file(&mut app, &file).await;
        app.session.focus = PaneFocus::Preview;
        app.handle_key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::CONTROL));
        assert!(app.preview_state.find.open && app.preview_state.find.input_active);
        app.handle_key(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('i'), KeyModifiers::NONE));
        assert_eq!(app.preview_state.find.query, "hi");
        app.handle_key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE));
        assert_eq!(app.preview_state.find.query, "h");
        app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        assert!(!app.preview_state.find.input_active);
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(!app.preview_state.find.open);
        app.handle_key(KeyEvent::new(
            KeyCode::Char('F'),
            KeyModifiers::CONTROL | KeyModifiers::SHIFT,
        ));
        assert!(app
            .tools
            .panel
            .as_ref()
            .is_some_and(|p| matches!(p.kind, tools::PanelKind::Content)));
    }

    #[tokio::test]
    async fn file_find_paste_inserts_sanitized_query_and_runs_single_scan() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("paste.log");
        std::fs::write(&file, "alpha\nbeta-target\ngamma\n").unwrap();
        let mut app = create_workspace_at(ColorMode::Ansi16, dir.path().to_owned());
        ready_file(&mut app, &file).await;
        app.session.focus = PaneFocus::Preview;
        app.open_file_find();
        assert!(app.preview_state.find.open && app.preview_state.find.input_active);

        app.handle_file_find_paste("beta-target\r\n");
        assert_eq!(app.preview_state.find.query, "beta-target");
        tokio::time::timeout(Duration::from_secs(3), async {
            while app.preview_state.find.pending.is_some() {
                app.poll_file_find();
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(app.preview_state.find.matches.len(), 1);
        assert_eq!(app.preview_state.find.matches[0].line, 2);
    }
}
