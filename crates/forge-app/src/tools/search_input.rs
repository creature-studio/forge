//! Editing a search query is synchronous; one paste produces one search generation.
use super::*;
use std::ops::Range;
use tui_input::InputRequest;

impl Panel {
    pub(super) fn adopt_search_matcher(&mut self) {
        if let Some(matcher) = self.pending_matcher.as_ref().and_then(|s| s.get()).cloned() {
            self.matcher = Some(matcher);
            self.pending_matcher = None;
        }
    }

    fn is_search(&self) -> bool {
        matches!(self.kind, PanelKind::Files | PanelKind::Content)
    }

    pub(crate) fn query_selection_chars(&self) -> Option<Range<usize>> {
        if !self.is_search() {
            return None;
        }
        let start = self.query_anchor?;
        let end = self.input.cursor();
        (start != end).then_some(start.min(end)..start.max(end))
    }

    fn replace_query_selection(&mut self, insert: &str) {
        let cursor = self.input.cursor();
        let range = self.query_selection_chars().unwrap_or(cursor..cursor);
        let old = self.input.value();
        let to_byte = |index| old.char_indices().nth(index).map_or(old.len(), |(i, _)| i);
        let (start, end) = (to_byte(range.start), to_byte(range.end));
        let mut value = String::with_capacity(old.len() - (end - start) + insert.len());
        value.push_str(&old[..start]);
        value.push_str(insert);
        value.push_str(&old[end..]);
        self.input = tui_input::Input::new(value).with_cursor(range.start + insert.chars().count());
        self.query_anchor = None;
    }

    pub(super) fn update_search_title(&mut self) {
        self.title = format!(
            "Search contents · {}{}{}",
            if self.regex { "regex" } else { "literal" },
            if self.match_case {
                " · Match Case"
            } else {
                ""
            },
            if self.whole_word {
                " · Whole Word"
            } else {
                ""
            }
        );
    }

    /// The base widget already implements grapheme/word-aware navigation.
    /// Add selection without inheriting its Emacs Ctrl+A ("start of line").
    pub(super) fn edit_search_query(&mut self, key: KeyEvent) -> bool {
        if !self.is_search() {
            return false;
        }
        if matches!(key.code, KeyCode::Char('a' | 'A')) && key.modifiers == KeyModifiers::CONTROL {
            self.query_anchor = Some(0);
            self.input.handle(InputRequest::GoToEnd);
            return true;
        }
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if !key
            .modifiers
            .intersects(KeyModifiers::ALT | KeyModifiers::SUPER)
        {
            let directional = match key.code {
                KeyCode::Left => Some((
                    if ctrl {
                        InputRequest::GoToPrevWord
                    } else {
                        InputRequest::GoToPrevChar
                    },
                    false,
                )),
                KeyCode::Right => Some((
                    if ctrl {
                        InputRequest::GoToNextWord
                    } else {
                        InputRequest::GoToNextChar
                    },
                    true,
                )),
                KeyCode::Home => Some((InputRequest::GoToStart, false)),
                KeyCode::End => Some((InputRequest::GoToEnd, true)),
                _ => None,
            };
            if let Some((op, forward)) = directional {
                if shift {
                    self.query_anchor.get_or_insert(self.input.cursor());
                    self.input.handle(op);
                } else {
                    let selected = self.query_selection_chars();
                    self.query_anchor = None;
                    if let Some(r) = selected
                        .filter(|_| matches!(key.code, KeyCode::Left | KeyCode::Right) && !ctrl)
                    {
                        self.input.handle(InputRequest::SetCursor(if forward {
                            r.end
                        } else {
                            r.start
                        }));
                    } else {
                        self.input.handle(op);
                    }
                }
                return true;
            }
            if self.query_selection_chars().is_some() {
                match key.code {
                    KeyCode::Char(ch) if !ctrl && !ch.is_control() => {
                        self.replace_query_selection(ch.encode_utf8(&mut [0; 4]));
                        return true;
                    }
                    KeyCode::Backspace | KeyCode::Delete => {
                        self.replace_query_selection("");
                        return true;
                    }
                    _ => {}
                }
            }
        }
        self.query_anchor = None;
        false
    }
}

impl App {
    pub(super) fn search_clipboard_key(&mut self, key: KeyEvent) -> bool {
        if key.modifiers != KeyModifiers::CONTROL {
            return false;
        }
        let Some(panel) = self.tools.panel.as_mut().filter(|p| p.is_search()) else {
            return false;
        };
        match key.code {
            KeyCode::Char('c' | 'C' | 'x' | 'X') => {
                // In a text field Copy/Cut with no selection is a no-op,
                // not the generic tool-panel Ctrl+C dismissal.
                let Some(range) = panel.query_selection_chars() else {
                    return true;
                };
                let text = panel
                    .input
                    .value()
                    .chars()
                    .skip(range.start)
                    .take(range.len())
                    .collect();
                self.editing.copy_field_text(text);
                if matches!(key.code, KeyCode::Char('x' | 'X')) {
                    panel.replace_query_selection("");
                    self.reload_tools();
                }
                true
            }
            KeyCode::Char('v' | 'V') => {
                let text = self.editing.paste_field_text();
                self.paste_search_query(&text)
            }
            _ => false,
        }
    }

    pub(crate) fn paste_search_query(&mut self, text: &str) -> bool {
        let Some(panel) = self.tools.panel.as_mut().filter(|p| p.is_search()) else {
            return false;
        };
        // A terminal paste event isn't a sequence of key commands: do not
        // rebuild the index once per char or interpret embedded control bytes.
        let insert: String = text.chars().filter(|c| !c.is_control()).collect();
        if !insert.is_empty() {
            panel.replace_query_selection(&insert);
            self.reload_tools();
        }
        true
    }
}
