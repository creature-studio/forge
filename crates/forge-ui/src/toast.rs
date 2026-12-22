//! Non-modal, bounded operation notifications. No keyboard ownership.
use crate::{style::rgb, wrap_text_line};
use forge_theme::Theme;
use ratatui::{
    Frame,
    layout::{Position, Rect},
    style::{Modifier, Style},
    text::Line,
    widgets::{Block, BorderType, Borders, Clear, Paragraph},
};
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastLevel {
    Info,
    Success,
    Warning,
    Error,
}

impl ToastLevel {
    fn lifetime(self) -> Duration {
        Duration::from_secs(match self {
            Self::Info | Self::Success => 5,
            Self::Warning => 9,
            Self::Error => 15,
        })
    }
    fn symbol(self) -> &'static str {
        match self {
            Self::Info => "i",
            Self::Success => "✓",
            Self::Warning => "!",
            Self::Error => "×",
        }
    }
}

#[derive(Debug)]
struct Toast {
    id: u64,
    level: ToastLevel,
    title: String,
    body: String,
    expires_at: Instant,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToastAction {
    Dismiss(u64),
    Copy(String),
    Background,
}

#[derive(Debug)]
struct ToastHit {
    id: u64,
    area: Rect,
    close: Rect,
    copy: Rect,
}

/// Stores only transient results. Details are kept intact until dismissal,
/// while the visual stack is capped to avoid covering the workbench.
#[derive(Debug, Default)]
pub struct ToastStack {
    queue: VecDeque<Toast>,
    hits: Vec<ToastHit>,
    next_id: u64,
}

impl ToastStack {
    pub fn push(&mut self, level: ToastLevel, title: impl Into<String>, body: impl Into<String>) {
        self.push_at(level, title.into(), body.into(), Instant::now());
    }

    fn push_at(&mut self, level: ToastLevel, title: String, body: String, now: Instant) {
        self.expire(now);
        // Repeated failures refresh one card instead of flooding the screen.
        if let Some(existing) = self
            .queue
            .iter_mut()
            .find(|t| t.level == level && t.title == title && t.body == body)
        {
            existing.expires_at = now + level.lifetime();
            return;
        }
        self.next_id = self.next_id.wrapping_add(1);
        self.queue.push_back(Toast {
            id: self.next_id,
            level,
            title,
            body,
            expires_at: now + level.lifetime(),
        });
        while self.queue.len() > 8 {
            self.queue.pop_front();
        }
    }

    pub fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }

    pub fn needs_expire(&self, now: Instant) -> bool {
        self.queue.iter().any(|t| now >= t.expires_at)
    }

    pub fn expire(&mut self, now: Instant) {
        self.queue.retain(|t| now < t.expires_at);
        self.hits
            .retain(|h| self.queue.iter().any(|t| t.id == h.id));
    }

    pub fn clear_hits(&mut self) {
        self.hits.clear();
    }

    pub fn dismiss(&mut self, id: u64) {
        self.queue.retain(|t| t.id != id);
        self.hits.retain(|h| h.id != id);
    }

    pub fn action_at(&self, point: Position) -> Option<ToastAction> {
        let hit = self.hits.iter().find(|h| h.area.contains(point))?;
        let toast = self
            .queue
            .iter()
            .find(|t| t.id == hit.id && Instant::now() < t.expires_at)?;
        Some(if hit.close.contains(point) {
            ToastAction::Dismiss(hit.id)
        } else if hit.copy.contains(point) {
            ToastAction::Copy(format!("{}\n{}", toast.title, toast.body))
        } else {
            ToastAction::Background
        })
    }

    /// Draw on top of existing content, never clear/dim the surrounding UI,
    /// never set a cursor. Caller reserves header/footer in bounds.
    pub fn draw(&mut self, frame: &mut Frame<'_>, bounds: Rect, theme: &Theme) {
        self.hits.clear();
        let bounds = bounds.intersection(frame.area());
        if bounds.width < 20 || bounds.height < 5 {
            return;
        }
        let width = bounds
            .width
            .saturating_sub(2)
            .min(46)
            .min((bounds.width * 2 / 3).max(20));
        let x = bounds.right().saturating_sub(width + 1);
        let mut bottom = bounds.bottom();
        let now = Instant::now();
        for toast in self
            .queue
            .iter()
            .rev()
            .filter(|t| now < t.expires_at)
            .take(3)
        {
            let available = bottom.saturating_sub(bounds.y);
            if available < 5 {
                break;
            }
            let content_width = width.saturating_sub(4);
            let mut rows = Vec::new();
            let limit = usize::from(available.saturating_sub(4).min(6));
            let mut clipped = false;
            // Keep the full original body for Copy, and bound work per frame.
            for line in toast.body.lines() {
                let line: String = line
                    .chars()
                    .take(512)
                    .map(|c| if c.is_control() { ' ' } else { c })
                    .collect();
                for row in wrap_text_line(&Line::from(line), content_width) {
                    if rows.len() == limit {
                        clipped = true;
                        break;
                    }
                    rows.push(row);
                }
                if clipped {
                    break;
                }
            }
            if rows.is_empty() {
                rows.push(Line::from(""));
            }
            if clipped && rows.len() == limit {
                rows.pop();
                rows.push(Line::from("… Copy for full details"));
            }
            let height = rows.len() as u16 + 4;
            if height > available {
                break;
            }
            let area = Rect::new(x, bottom - height, width, height);
            let accent = rgb(match toast.level {
                ToastLevel::Info => theme.directory,
                ToastLevel::Success => theme.git_added,
                ToastLevel::Warning => theme.warning,
                ToastLevel::Error => theme.danger,
            });
            let bg = rgb(theme.menu_bg);
            let fg = rgb(theme.menu_fg);
            frame.render_widget(Clear, area);
            frame.render_widget(
                Block::default()
                    .borders(Borders::ALL)
                    .border_type(BorderType::Rounded)
                    .style(Style::default().fg(fg).bg(bg))
                    .border_style(Style::default().fg(rgb(theme.border))),
                area,
            );
            let title = Rect::new(area.x + 2, area.y + 1, area.width - 6, 1);
            let close = Rect::new(area.right() - 3, area.y + 1, 2, 1);
            frame.render_widget(
                Paragraph::new(format!("{} {}", toast.level.symbol(), toast.title)).style(
                    Style::default()
                        .fg(accent)
                        .bg(bg)
                        .add_modifier(Modifier::BOLD),
                ),
                title,
            );
            frame.render_widget(
                Paragraph::new("×").style(Style::default().fg(rgb(theme.muted)).bg(bg)),
                close,
            );
            frame.render_widget(
                Paragraph::new(rows).style(Style::default().fg(fg).bg(bg)),
                Rect::new(area.x + 2, area.y + 2, content_width, height - 4),
            );
            let copy = Rect::new(area.x + 2, area.bottom() - 2, 6, 1);
            frame.render_widget(
                Paragraph::new(" Copy ").style(Style::default().fg(rgb(theme.accent)).bg(bg)),
                copy,
            );
            self.hits.push(ToastHit {
                id: toast.id,
                area,
                close,
                copy,
            });
            bottom = area.y.saturating_sub(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};

    #[test]
    fn bounded_dedup_and_expiry() {
        let now = Instant::now();
        let mut s = ToastStack::default();
        for _ in 0..5 {
            s.push_at(ToastLevel::Error, "Error".into(), "Same".into(), now);
        }
        assert_eq!(s.queue.len(), 1);
        for n in 0..12 {
            s.push_at(ToastLevel::Info, "Info".into(), n.to_string(), now);
        }
        assert_eq!(s.queue.len(), 8);
        s.expire(now + Duration::from_secs(16));
        assert!(s.is_empty());
    }

    #[test]
    fn draw_only_card_cells_and_close_copy_hit_targets() {
        let mut s = ToastStack::default();
        s.push(
            ToastLevel::Error,
            "Sync failed",
            "未暂存的更改\nCommit or stash them.",
        );
        let mut terminal = Terminal::new(TestBackend::new(100, 25)).unwrap();
        terminal
            .draw(|f| {
                f.buffer_mut()[(0, 0)].set_symbol("A");
                s.draw(f, Rect::new(0, 1, 100, 21), &Theme::modern_ide());
            })
            .unwrap();
        assert_eq!(terminal.backend().buffer()[(0, 0)].symbol(), "A");
        let hit = &s.hits[0];
        let id = hit.id;
        assert!(hit.area.x > 50 && hit.area.bottom() <= 22);
        assert!(
            matches!(s.action_at((hit.copy.x, hit.copy.y).into()), Some(ToastAction::Copy(text)) if text.contains("Commit or stash"))
        );
        assert_eq!(
            s.action_at((hit.close.x, hit.close.y).into()),
            Some(ToastAction::Dismiss(id))
        );
        assert_eq!(s.action_at((0, 0).into()), None);
        s.dismiss(id);
        assert!(s.is_empty());
        for width in [1, 8, 20, 35] {
            let mut terminal = Terminal::new(TestBackend::new(width, 5)).unwrap();
            s.push(ToastLevel::Warning, "Warning", "some longer text");
            terminal
                .draw(|f| s.draw(f, f.area(), &Theme::modern_ide()))
                .unwrap();
        }
    }
}
