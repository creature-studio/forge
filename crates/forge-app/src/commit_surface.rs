//! Native commit dialog surface. The parent component owns the draft and all actions.
use super::*;
use unicode_width::UnicodeWidthChar;

#[derive(Default, Props)]
pub(super) struct CommitSurfaceProps {
    pub(super) draft: Draft,
    pub(super) files: Vec<String>,
    pub(super) staged_count: Option<usize>,
}

pub(super) struct CommitSurface {
    draft: Draft,
    files: Vec<String>,
    staged_count: Option<usize>,
    palette: Palette,
}

impl Component for CommitSurface {
    type Props<'a> = CommitSurfaceProps;

    fn new(_props: &Self::Props<'_>) -> Self {
        Self {
            draft: Draft::default(),
            files: Vec::new(),
            staged_count: None,
            palette: Palette::default(),
        }
    }

    fn update(
        &mut self,
        props: &mut Self::Props<'_>,
        mut hooks: Hooks,
        updater: &mut ComponentUpdater,
    ) {
        let hooks = hooks.with_context_stack(updater.component_context_stack());
        self.palette = hooks.use_palette();
        self.draft = props.draft.clone();
        self.files.clone_from(&props.files);
        self.staged_count = props.staged_count;
    }

    fn draw(&mut self, drawer: &mut ComponentDrawer<'_, '_>) {
        draw_commit(
            drawer.frame,
            drawer.area,
            &self.draft,
            &self.files,
            self.staged_count,
            self.palette,
        );
    }
}

fn input_line(
    input: &tui_input::Input,
    active: bool,
    width: u16,
    placeholder: &str,
    p: Palette,
) -> Line<'static> {
    let chars: Vec<char> = input.value().chars().collect();
    if chars.is_empty() {
        let mut spans = Vec::new();
        if active {
            spans.push(Span::styled("▏", Style::default().fg(p.accent)));
        }
        spans.push(Span::styled(
            placeholder.to_owned(),
            Style::default().fg(p.fg_dim),
        ));
        return Line::from(spans);
    }
    let cursor = input.cursor().min(chars.len());
    let cells = |ch: char| UnicodeWidthChar::width(ch).unwrap_or(0);
    let mut left = 0;
    let mut before: usize = chars[..cursor].iter().map(|&ch| cells(ch)).sum();
    let budget = usize::from(width.saturating_sub(2));
    while active && before > budget && left < cursor {
        before = before.saturating_sub(cells(chars[left]));
        left += 1;
    }
    let mut spans = vec![Span::styled(
        if left > 0 { "‹" } else { "" },
        Style::default().fg(p.fg_dim),
    )];
    let mut run = String::new();
    for (i, &ch) in chars.iter().enumerate().skip(left) {
        if active && i == cursor {
            spans.push(Span::styled(
                std::mem::take(&mut run),
                Style::default().fg(p.fg),
            ));
            spans.push(Span::styled(
                ch.to_string(),
                Style::default().fg(p.on_accent).bg(p.accent),
            ));
        } else {
            run.push(if ch.is_control() { ' ' } else { ch });
        }
    }
    spans.push(Span::styled(run, Style::default().fg(p.fg)));
    if active && cursor == chars.len() {
        spans.push(Span::styled("▏", Style::default().fg(p.accent)));
    }
    Line::from(spans)
}

fn field_box(frame: &mut Frame<'_>, area: Rect, label: Line<'_>, active: bool, p: Palette) -> Rect {
    if area.height < 3 || area.width < 4 {
        if area.height >= 2 {
            frame.render_widget(
                Paragraph::new(label),
                Rect::new(area.x, area.y, area.width, 1),
            );
            return Rect::new(area.x, area.y + 1, area.width, area.height - 1);
        }
        return area;
    }
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(ratatui::widgets::BorderType::Rounded)
        .border_style(Style::default().fg(if active { p.border_active } else { p.border }))
        .title(label)
        .style(Style::default().fg(p.fg).bg(p.bg));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    inner
}

fn key(p: Palette, value: &'static str) -> Span<'static> {
    Span::styled(
        value,
        Style::default().fg(p.accent).add_modifier(Modifier::BOLD),
    )
}

fn draw_commit(
    frame: &mut Frame<'_>,
    area: Rect,
    draft: &Draft,
    files: &[String],
    staged_count: Option<usize>,
    original: Palette,
) {
    let area = area.intersection(frame.area());
    if area.width < 2 || area.height < 2 {
        return;
    }
    let p = dialog::modal_palette(original);
    let editing = !draft.confirming && !draft.cancel_pending;
    let title = if draft.cancel_pending {
        "Discard commit draft?"
    } else if draft.confirming {
        "Confirm commit"
    } else {
        "Commit changes"
    };
    let inner = dialog::draw_shell(frame, area, title, "", p);
    let pad = u16::from(inner.width >= 12);
    let content = Rect::new(
        inner.x + pad,
        inner.y,
        inner.width.saturating_sub(pad * 2),
        inner.height,
    );
    if content.is_empty() {
        return;
    }
    let row = |y| Rect::new(content.x, y, content.width, 1);
    let footer = content.bottom() - 1;
    let actions = if draft.cancel_pending {
        Line::from(vec![
            key(p, "D"),
            Span::raw(" discard draft   "),
            key(p, "Esc / Enter"),
            Span::raw(" keep editing"),
        ])
    } else if draft.confirming {
        Line::from(vec![
            key(p, "Enter"),
            Span::raw(" confirm commit   "),
            key(p, "Esc"),
            Span::raw(" back"),
        ])
    } else if content.width >= 54 {
        Line::from(vec![
            key(p, "Ctrl+S / Ctrl+Enter"),
            Span::raw(" review   "),
            key(p, "Esc"),
            Span::raw(" cancel   "),
            key(p, "Tab"),
            Span::raw(" field"),
        ])
    } else {
        Line::from(vec![
            key(p, "Ctrl+S"),
            Span::raw(" review  "),
            key(p, "Esc"),
            Span::raw(" cancel"),
        ])
    };
    frame.render_widget(
        Paragraph::new(actions).style(Style::default().fg(p.fg_dim)),
        row(footer),
    );

    let mut y = content.y;
    if y >= footer {
        return;
    }
    let staged = staged_count.map_or_else(
        || "STAGED   Loading Git status…".to_owned(),
        |n| format!("STAGED   {n} file{}", if n == 1 { "" } else { "s" }),
    );
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(
                staged,
                Style::default().fg(p.success).add_modifier(Modifier::BOLD),
            ),
            Span::styled("   All staged changes", Style::default().fg(p.fg_dim)),
        ])),
        row(y),
    );
    y += 1;
    if content.height >= 12 {
        let limit = if content.height >= 17 { 2 } else { 1 };
        for file in files.iter().take(limit) {
            if y >= footer {
                break;
            }
            frame.render_widget(
                Paragraph::new(Line::from(vec![
                    Span::styled("  • ", Style::default().fg(p.success)),
                    Span::styled(file.clone(), Style::default().fg(p.fg_dim)),
                ])),
                row(y),
            );
            y += 1;
        }
        if let Some(n) = staged_count {
            let more = n.saturating_sub(files.len().min(limit));
            if more > 0 && content.height >= 17 && y < footer {
                frame.render_widget(
                    Paragraph::new(format!("  + {more} more")).style(Style::default().fg(p.fg_dim)),
                    row(y),
                );
                y += 1;
            }
        }
        if y < footer {
            y += 1;
        }
    }
    if draft.cancel_pending && y < footer {
        frame.render_widget(
            Paragraph::new("Discard this message? Staged files will remain unchanged.")
                .style(Style::default().fg(p.warning)),
            row(y),
        );
        return;
    }
    let feedback = !draft.error.is_empty();
    let end = footer.saturating_sub(u16::from(feedback && footer > y));
    let available = end.saturating_sub(y);
    if available > 0 {
        let subject_active = editing && draft.field == Field::Subject;
        let body_active = editing && draft.field == Field::Body;
        let subject_height = if available >= 6 {
            3
        } else if available >= 3 {
            2
        } else {
            1
        };
        let len = draft.subject.value().chars().count();
        let label = Line::from(vec![
            Span::styled(
                " SUBJECT ",
                Style::default()
                    .fg(if subject_active { p.accent } else { p.fg })
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("{len}/72 "),
                Style::default().fg(if len > 72 { p.warning } else { p.fg_dim }),
            ),
        ]);
        // Give the active body priority in tiny terminal windows.
        let subject_height = if body_active && available == 1 {
            0
        } else {
            subject_height
        };
        if subject_height > 0 {
            let subject = field_box(
                frame,
                Rect::new(content.x, y, content.width, subject_height),
                label,
                subject_active,
                p,
            );
            if !subject.is_empty() {
                frame.render_widget(
                    Paragraph::new(input_line(
                        &draft.subject,
                        subject_active,
                        subject.width,
                        "Commit title",
                        p,
                    )),
                    subject,
                );
            }
            y += subject_height;
        }
        if end.saturating_sub(y) >= 5 {
            y += 1;
        }
        if y < end {
            let label = Line::from(vec![
                Span::styled(
                    " DESCRIPTION ",
                    Style::default()
                        .fg(if body_active { p.accent } else { p.fg })
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled("optional ", Style::default().fg(p.fg_dim)),
            ]);
            let body = field_box(
                frame,
                Rect::new(content.x, y, content.width, end - y),
                label,
                body_active,
                p,
            );
            let visible = usize::from(body.height);
            if visible > 0 {
                let first = if editing {
                    draft.cursor_line.saturating_sub(visible.saturating_sub(1))
                } else {
                    0
                };
                for (offset, line) in draft.body.iter().enumerate().skip(first).take(visible) {
                    let active = body_active && offset == draft.cursor_line;
                    let prefix = format!("{:>2} ", offset + 1);
                    let mut line = input_line(
                        line,
                        active,
                        body.width.saturating_sub(3),
                        if offset == 0 { "Optional details" } else { "" },
                        p,
                    );
                    line.spans.insert(
                        0,
                        Span::styled(
                            prefix,
                            Style::default().fg(if active { p.accent } else { p.fg_dim }),
                        ),
                    );
                    frame.render_widget(
                        Paragraph::new(line),
                        Rect::new(body.x, body.y + (offset - first) as u16, body.width, 1),
                    );
                }
            }
        }
    }
    if feedback && footer > content.y {
        frame.render_widget(
            Paragraph::new(format!("! {}", draft.error)).style(Style::default().fg(p.error)),
            row(footer - 1),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{backend::TestBackend, Terminal};

    #[test]
    fn native_commit_surface_fits_normal_and_compact_terminals() {
        let mut draft = Draft::default();
        draft.paste("feat: native dialog\n中文 body");
        for (w, h) in [(78, 20), (42, 12), (25, 7), (2, 2), (1, 1)] {
            let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
            terminal
                .draw(|frame| {
                    draw_commit(
                        frame,
                        frame.area(),
                        &draft,
                        &["src/task.rs".into()],
                        Some(1),
                        super::super::workspace_palette(),
                    )
                })
                .unwrap();
            let screen = terminal.backend().buffer();
            if w >= 42 {
                let text: String = screen.content().iter().map(|c| c.symbol()).collect();
                assert!(text.contains("STAGED"));
                assert!(text.contains("review"));
                assert!(text.contains("feat: native dialog"));
                assert!(
                    text.contains("中文 body") || text.contains("中 文  body"),
                    "{text}"
                );
            }
            if w >= 25 {
                assert_eq!(screen[(0, 0)].symbol(), "╭");
            }
        }
    }

    #[test]
    fn horizontal_input_view_preserves_cursor_and_unicode() {
        let input = tui_input::Input::new("abc路径中文很长的输入".into());
        let line = input_line(&input, true, 8, "", Palette::default());
        let text: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
        assert!(text.starts_with('‹'));
        assert!(text.ends_with('▏'));
    }
}
