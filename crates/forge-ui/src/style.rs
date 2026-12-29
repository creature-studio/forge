//! Theme → Ratatui style helpers + modern dark IDE chrome.
//!
//! Default emission is **Ansi256** so charcoal greys from `Theme::modern_ide`
//! stay visible. Named Ansi16 / TrueColor when forced.

use std::sync::atomic::{AtomicU8, Ordering};

use forge_theme::{match_vga, nearest_vga, to_ansi256, ColorMode, Rgb, Theme, VgaNamed};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Span;
use ratatui::widgets::Block;
use ratatui::Frame;

const MODE_TRUECOLOR: u8 = 0;
const MODE_ANSI256: u8 = 1;
const MODE_ANSI16: u8 = 2;

static COLOR_MODE: AtomicU8 = AtomicU8::new(MODE_ANSI256);

/// Install the color emission mode used by every `rgb()` call.
pub fn set_color_mode(mode: ColorMode) {
    let v = match mode {
        ColorMode::TrueColor => MODE_TRUECOLOR,
        ColorMode::Ansi256 => MODE_ANSI256,
        ColorMode::Ansi16 => MODE_ANSI16,
    };
    COLOR_MODE.store(v, Ordering::Relaxed);
}

/// Current color emission mode.
pub fn color_mode() -> ColorMode {
    match COLOR_MODE.load(Ordering::Relaxed) {
        MODE_TRUECOLOR => ColorMode::TrueColor,
        MODE_ANSI256 => ColorMode::Ansi256,
        _ => ColorMode::Ansi16,
    }
}

fn vga_to_ratatui(n: VgaNamed) -> Color {
    match n {
        VgaNamed::Black => Color::Black,
        VgaNamed::Blue => Color::Blue,
        VgaNamed::Green => Color::Green,
        VgaNamed::Cyan => Color::Cyan,
        VgaNamed::Red => Color::Red,
        VgaNamed::Magenta => Color::Magenta,
        VgaNamed::Brown => Color::Yellow,
        VgaNamed::LightGray => Color::Gray,
        VgaNamed::DarkGray => Color::DarkGray,
        VgaNamed::LightBlue => Color::LightBlue,
        VgaNamed::LightGreen => Color::LightGreen,
        VgaNamed::LightCyan => Color::LightCyan,
        VgaNamed::LightRed => Color::LightRed,
        VgaNamed::LightMagenta => Color::LightMagenta,
        VgaNamed::Yellow => Color::LightYellow,
        VgaNamed::White => Color::White,
    }
}

/// Convert a theme RGB into a Ratatui `Color` for the active [`ColorMode`].
#[inline]
pub fn rgb(c: Rgb) -> Color {
    match color_mode() {
        ColorMode::Ansi16 => vga_to_ratatui(nearest_vga(c)),
        ColorMode::Ansi256 => {
            if let Some(named) = match_vga(c) {
                vga_to_ratatui(named)
            } else {
                Color::Indexed(to_ansi256(c))
            }
        }
        ColorMode::TrueColor => {
            if let Some(named) = match_vga(c) {
                vga_to_ratatui(named)
            } else {
                Color::Rgb(c.r, c.g, c.b)
            }
        }
    }
}

#[inline]
pub fn fg_bg(fg: Rgb, bg: Rgb) -> Style {
    Style::default().fg(rgb(fg)).bg(rgb(bg))
}

pub fn muted(theme: &Theme) -> Style {
    fg_bg(theme.muted, theme.panel_bg)
}

pub fn chrome(theme: &Theme) -> Style {
    fg_bg(theme.chrome_fg, theme.chrome_bg)
}

pub fn chrome_hotkey(theme: &Theme) -> Style {
    fg_bg(theme.chrome_hotkey, theme.chrome_bg).add_modifier(Modifier::BOLD)
}

pub fn fill_panel(frame: &mut Frame<'_>, area: Rect, theme: &Theme) {
    frame.render_widget(
        Block::default().style(fg_bg(theme.fg, theme.panel_bg)),
        area,
    );
}

/// ASCII-safe pill: `[text]` with fg/bg (no powerline / rounded glyphs).
pub fn pill_spans(text: &str, fg: Rgb, bg: Rgb) -> Vec<Span<'static>> {
    vec![
        Span::styled("[".to_string(), Style::default().fg(rgb(fg)).bg(rgb(bg))),
        Span::styled(
            text.to_string(),
            Style::default()
                .fg(rgb(fg))
                .bg(rgb(bg))
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled("]".to_string(), Style::default().fg(rgb(fg)).bg(rgb(bg))),
    ]
}
