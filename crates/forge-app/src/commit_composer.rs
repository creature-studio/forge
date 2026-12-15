//! Modal Git commit composer: safe two-step confirmation and multiline draft.
use super::*;

#[path = "commit_surface.rs"]
mod surface;
use surface::CommitSurface;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    Subject,
    Body,
}

#[derive(Clone)]
struct Draft {
    subject: tui_input::Input,
    body: Vec<tui_input::Input>,
    cursor_line: usize,
    field: Field,
    confirming: bool,
    cancel_pending: bool,
    error: String,
}
impl Default for Draft {
    fn default() -> Self {
        Self {
            subject: tui_input::Input::default(),
            body: vec![tui_input::Input::default()],
            cursor_line: 0,
            field: Field::Subject,
            confirming: false,
            cancel_pending: false,
            error: String::new(),
        }
    }
}
impl Draft {
    /// A draft with any typed text or extra empty lines must not disappear on
    /// the first Esc. It is intentionally not validated as a Git message here.
    fn has_edits(&self) -> bool {
        !self.subject.value().is_empty()
            || self.body.len() > 1
            || self.body.iter().any(|line| !line.value().is_empty())
    }

    fn message(&self) -> Option<String> {
        let subject = self.subject.value().trim();
        if subject.is_empty() || subject.contains(['\n', '\r']) {
            return None;
        }
        let body = self
            .body
            .iter()
            .map(|line| line.value())
            .collect::<Vec<_>>()
            .join("\n");
        let body = body.trim_matches('\n').trim_end();
        Some(if body.is_empty() {
            subject.to_owned()
        } else {
            format!("{subject}\n\n{body}")
        })
    }
    fn new_line(&mut self) {
        if self.body.len() >= 32 {
            self.error = "Body limited to 32 lines".into();
            return;
        }
        let current = &self.body[self.cursor_line];
        let index = current
            .value()
            .char_indices()
            .nth(current.cursor())
            .map(|(byte, _)| byte)
            .unwrap_or(current.value().len());
        let (left, right) = current.value().split_at(index);
        let left = left.to_owned();
        let right = right.to_owned();
        self.body[self.cursor_line] = tui_input::Input::new(left);
        self.cursor_line += 1;
        self.body.insert(
            self.cursor_line,
            tui_input::Input::new(right).with_cursor(0),
        );
    }
    fn backspace(&mut self) {
        if self.body[self.cursor_line].cursor() > 0 {
            self.body[self.cursor_line].handle_event(&Event::Key(KeyEvent::new(
                KeyCode::Backspace,
                KeyModifiers::NONE,
            )));
        } else if self.cursor_line > 0 {
            let trailing = self.body.remove(self.cursor_line).value().to_owned();
            self.cursor_line -= 1;
            let mut prev = self.body[self.cursor_line].value().to_owned();
            let col = prev.chars().count();
            prev.push_str(&trailing);
            self.body[self.cursor_line] = tui_input::Input::new(prev).with_cursor(col);
        }
    }
    fn paste(&mut self, raw: &str) {
        let text = raw.replace("\r\n", "\n").replace('\r', "\n");
        let parts = text.split('\n').collect::<Vec<_>>();
        for (index, part) in parts.iter().enumerate() {
            if index > 0 {
                if self.field == Field::Subject {
                    self.field = Field::Body;
                } else {
                    self.new_line();
                }
            }
            for ch in part.chars().filter(|ch| !ch.is_control()) {
                let key = Event::Key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
                if self.field == Field::Subject {
                    self.subject.handle_event(&key);
                } else {
                    self.body[self.cursor_line].handle_event(&key);
                }
            }
        }
    }
    #[cfg(test)]
    fn body_display(&self) -> String {
        let first = self.cursor_line.saturating_sub(4);
        self.body
            .iter()
            .enumerate()
            .skip(first)
            .take(5)
            .map(|(i, value)| {
                let focused = self.field == Field::Body && i == self.cursor_line;
                let mut text = value.value().to_owned();
                if focused {
                    let at = text
                        .char_indices()
                        .nth(value.cursor())
                        .map(|(pos, _)| pos)
                        .unwrap_or(text.len());
                    text.insert(at, '▏');
                }
                format!("{} {:>2}  {text}", if focused { '›' } else { ' ' }, i + 1)
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

#[component]
pub(super) fn CommitEditor(mut hooks: Hooks) -> impl Into<AnyElement<'static>> {
    let app = *hooks.use_context::<State<App>>();
    let draft = hooks.use_state(Draft::default);
    hooks.use_event_handler(EventScope::Current, EventPriority::Normal, move |event| {
        match event {
            Event::Key(key) if key.kind == KeyEventKind::Press => {
                let mut d = draft.write();
                if d.cancel_pending {
                    match key.code {
                        KeyCode::Char('d' | 'D') => {
                            let mut model = app.write();
                            model.session.commit_open = false;
                            model.session.commit_confirming = false;
                            model.session.commit_cancel_pending = false;
                            model.session.status = "commit draft discarded".into();
                            d.cancel_pending = false;
                        }
                        KeyCode::Esc | KeyCode::Enter => {
                            d.cancel_pending = false;
                            app.write().session.commit_cancel_pending = false;
                        }
                        _ => {}
                    }
                } else if d.confirming {
                    match key.code {
                        KeyCode::Esc => {
                            d.confirming = false;
                            app.write().session.commit_confirming = false;
                        }
                        KeyCode::Enter => {
                            if let Some(message) = d.message() {
                                let mut model = app.write();
                                if model
                                    .scm
                                    .status()
                                    .as_ref()
                                    .is_some_and(|s| s.staged.is_empty())
                                {
                                    d.error = "No staged changes".into();
                                    d.confirming = false;
                                    model.session.commit_confirming = false;
                                } else {
                                    model.request_commit(message);
                                    if model.scm.pending_write.is_some() {
                                        model.session.commit_open = false;
                                        model.session.commit_confirming = false;
                                        model.session.commit_cancel_pending = false;
                                    } else {
                                        d.error = model.session.status.clone();
                                        d.confirming = false;
                                        model.session.commit_confirming = false;
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                } else {
                    match key.code {
                        KeyCode::Esc => {
                            if d.has_edits() {
                                d.cancel_pending = true;
                                app.write().session.commit_cancel_pending = true;
                            } else {
                                let mut model = app.write();
                                model.session.commit_open = false;
                                model.session.commit_confirming = false;
                                model.session.commit_cancel_pending = false;
                                model.session.status = "commit cancelled".into();
                            }
                        }
                        KeyCode::Enter if key.modifiers.contains(KeyModifiers::CONTROL) => {
                            if d.message().is_none() {
                                d.error = "Commit title cannot be empty".into();
                            } else if app
                                .read()
                                .scm
                                .status()
                                .as_ref()
                                .is_some_and(|s| s.staged.is_empty())
                            {
                                d.error = "No staged changes".into();
                            } else {
                                d.confirming = true;
                                app.write().session.commit_confirming = true;
                                d.error.clear();
                            }
                        }
                        KeyCode::Char('s') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                            if d.message().is_none() {
                                d.error = "Commit title cannot be empty".into();
                            } else if app
                                .read()
                                .scm
                                .status()
                                .as_ref()
                                .is_some_and(|s| s.staged.is_empty())
                            {
                                d.error = "No staged changes".into();
                            } else {
                                d.confirming = true;
                                app.write().session.commit_confirming = true;
                                d.error.clear();
                            }
                        }
                        KeyCode::Tab | KeyCode::BackTab => {
                            d.field = if d.field == Field::Subject {
                                Field::Body
                            } else {
                                Field::Subject
                            }
                        }
                        KeyCode::Enter if d.field == Field::Subject => d.field = Field::Body,
                        KeyCode::Enter => d.new_line(),
                        KeyCode::Up if d.field == Field::Body => {
                            d.cursor_line = d.cursor_line.saturating_sub(1)
                        }
                        KeyCode::Down if d.field == Field::Body => {
                            d.cursor_line = (d.cursor_line + 1).min(d.body.len() - 1)
                        }
                        KeyCode::Backspace if d.field == Field::Body => d.backspace(),
                        KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {}
                        _ => {
                            if d.field == Field::Subject {
                                d.subject.handle_event(&Event::Key(key));
                            } else {
                                let i = d.cursor_line;
                                d.body[i].handle_event(&Event::Key(key));
                            }
                        }
                    }
                }
            }
            Event::Paste(text) => {
                let mut d = draft.write();
                if !d.confirming {
                    d.paste(&text);
                }
            }
            _ => {}
        }
        EventResult::Consumed
    });
    let (staged_count, files) = {
        let model = app.read();
        match model.scm.status().as_ref() {
            Some(status) => (
                Some(status.staged.len()),
                status
                    .staged
                    .iter()
                    .take(2)
                    .map(|entry| entry.path.to_string())
                    .collect::<Vec<_>>(),
            ),
            None => (None, Vec::new()),
        }
    };
    let snapshot = draft.read().clone();
    element!(CommitSurface(draft: snapshot, files: files, staged_count: staged_count))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edited_commit_draft_requires_explicit_discard() {
        let mut draft = Draft::default();
        assert!(!draft.has_edits());
        draft.subject = tui_input::Input::new("work in progress".into());
        assert!(draft.has_edits());
        draft.subject = tui_input::Input::default();
        draft.body.push(tui_input::Input::default());
        assert!(draft.has_edits(), "extra blank lines are still a draft");
    }

    #[test]
    fn multiline_message_subject_body_and_blank_lines() {
        let mut draft = Draft::default();
        assert_eq!(draft.message(), None);
        draft.paste("feat(editor): improve commit flow\nDetails of change\n\nMore notes");
        assert_eq!(draft.field, Field::Body);
        assert_eq!(
            draft.message().as_deref(),
            Some("feat(editor): improve commit flow\n\nDetails of change\n\nMore notes")
        );
        draft.new_line();
        draft.paste("Next note");
        assert!(draft.message().unwrap().ends_with("More notes\nNext note"));
    }

    #[test]
    fn body_backspace_joins_lines_at_cursor() {
        let mut draft = Draft {
            field: Field::Body,
            ..Default::default()
        };
        draft.paste("one\ntwo");
        assert_eq!(draft.cursor_line, 1);
        draft.body[1] = tui_input::Input::new("two".into()).with_cursor(0);
        draft.backspace();
        assert_eq!(draft.body.len(), 1);
        assert_eq!(draft.body[0].value(), "onetwo");
        assert_eq!(draft.body[0].cursor(), 3);
    }

    #[test]
    fn body_display_marks_true_cursor_position() {
        let mut draft = Draft {
            field: Field::Body,
            ..Default::default()
        };
        draft.body[0] = tui_input::Input::new("中文abc".into()).with_cursor(2);
        assert!(draft.body_display().contains("中文▏abc"));
    }
}
