//! Outer terminal inline-image protocol selection (Plan A: iTerm2 OSC 1337
//! native bitmap passthrough; Plan B: Unicode half-block TrueColor fallback).
use crate::outer_clipboard_transport::{self, Transport};
use std::sync::OnceLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OuterImageProtocol {
    /// Emit raw iTerm2 OSC 1337 directly to the outer terminal.
    Iterm2Direct,
    /// Emit iTerm2 OSC 1337 wrapped in tmux DCS passthrough (`allow-passthrough`).
    Iterm2Tmux,
    /// Render inside Ratatui cells using Unicode half-blocks (`▀`) + TrueColor.
    Halfblocks,
}

pub(crate) fn current() -> OuterImageProtocol {
    static CURRENT: OnceLock<OuterImageProtocol> = OnceLock::new();
    *CURRENT.get_or_init(detect)
}

impl OuterImageProtocol {
    pub(crate) fn uses_iterm2(self) -> bool {
        matches!(self, Self::Iterm2Direct | Self::Iterm2Tmux)
    }

    /// Format a validated ASCII base64 PNG payload as an iTerm2 OSC 1337
    /// inline image sequence sized in terminal cells.
    pub(crate) fn format_iterm2(
        self,
        width: u16,
        height: u16,
        preserve_aspect_ratio: bool,
        base64_png: &str,
    ) -> Option<String> {
        if width == 0 || height == 0 || base64_png.is_empty() {
            return None;
        }
        if !base64_png
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='))
        {
            return None;
        }
        let padding = base64_png
            .bytes()
            .rev()
            .take(2)
            .filter(|&b| b == b'=')
            .count();
        let decoded_size = (base64_png.len().saturating_mul(3) / 4).saturating_sub(padding);
        if decoded_size == 0 {
            return None;
        }
        let par = u8::from(preserve_aspect_ratio);
        match self {
            Self::Halfblocks => None,
            Self::Iterm2Direct => Some(format!(
                "\x1b]1337;File=inline=1;size={decoded_size};width={width};height={height};preserveAspectRatio={par}:{base64_png}\x07"
            )),
            Self::Iterm2Tmux => Some(format!(
                "\x1bPtmux;\x1b\x1b]1337;File=inline=1;size={decoded_size};width={width};height={height};preserveAspectRatio={par}:{base64_png}\x07\x1b\\"
            )),
        }
    }
}

fn detect() -> OuterImageProtocol {
    let transport = outer_clipboard_transport::current();
    detect_with(
        transport,
        std::env::var("FORGE_IMAGE_PROTOCOL").ok().as_deref(),
        std::env::var("REMOTODE_INLINE_IMAGES").ok().as_deref(),
        std::env::var("REMOTODE_CLIPBOARD_DIR").ok().as_deref(),
        std::env::var("TERM_PROGRAM").ok().as_deref(),
        std::env::var_os("ITERM_SESSION_ID").is_some(),
        std::env::var_os("WEZTERM_VERSION").is_some(),
        std::env::var("TMUX").ok().as_deref(),
    )
}

#[allow(clippy::too_many_arguments)]
fn detect_with(
    transport: Transport,
    override_mode: Option<&str>,
    remotode_flag: Option<&str>,
    remotode_clipboard_dir: Option<&str>,
    term_program: Option<&str>,
    has_iterm_session: bool,
    has_wezterm: bool,
    tmux_env: Option<&str>,
) -> OuterImageProtocol {
    let in_remotode_tmux = remotode_clipboard_dir
        .map(str::trim)
        .is_some_and(|v| !v.is_empty());

    let iterm2_for = |t: Transport| {
        if in_remotode_tmux {
            // Remotode Workbench runs inside a tmux pane with allow-passthrough on,
            // even when `env -i` strips TMUX/TMUX_PANE from the shell environment.
            return OuterImageProtocol::Iterm2Tmux;
        }
        match t {
            Transport::Direct => OuterImageProtocol::Iterm2Direct,
            Transport::Tmux => OuterImageProtocol::Iterm2Tmux,
            Transport::Disabled => OuterImageProtocol::Halfblocks,
        }
    };

    if let Some(mode) = override_mode.map(str::trim).filter(|s| !s.is_empty()) {
        if mode.eq_ignore_ascii_case("halfblocks")
            || mode.eq_ignore_ascii_case("blocks")
            || mode.eq_ignore_ascii_case("fallback")
        {
            return OuterImageProtocol::Halfblocks;
        }
        if mode.eq_ignore_ascii_case("iterm2-tmux") {
            return OuterImageProtocol::Iterm2Tmux;
        }
        if mode.eq_ignore_ascii_case("iterm2") || mode.eq_ignore_ascii_case("iip") {
            return iterm2_for(transport);
        }
    }

    if in_remotode_tmux {
        return OuterImageProtocol::Iterm2Tmux;
    }

    if !transport.available() {
        return OuterImageProtocol::Halfblocks;
    }

    let remotode_enabled = remotode_flag.is_some_and(|v| {
        let v = v.trim();
        v == "1" || v.eq_ignore_ascii_case("true") || v.eq_ignore_ascii_case("yes")
    });
    let remotode_tmux =
        transport == Transport::Tmux && tmux_env.is_some_and(|v| v.contains("/remotode/"));
    let known_iterm2_program = term_program.is_some_and(|tp| {
        [
            "iTerm.app",
            "WezTerm",
            "vscode",
            "Tabby",
            "mintty",
            "rio",
            "Hyper",
        ]
        .iter()
        .any(|known| tp.eq_ignore_ascii_case(known))
    });

    if remotode_enabled || remotode_tmux || known_iterm2_program || has_iterm_session || has_wezterm
    {
        iterm2_for(transport)
    } else {
        OuterImageProtocol::Halfblocks
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_selects_iterm2_tmux_for_remotode_workbench() {
        assert_eq!(
            detect_with(
                Transport::Tmux,
                None,
                None,
                None,
                None,
                false,
                false,
                Some("/home/user/.local/share/remotode/local-node-main/runtime/tmux.sock,123,0"),
            ),
            OuterImageProtocol::Iterm2Tmux
        );
        // Even when `env -i` strips TMUX/TMUX_PANE, REMOTODE_CLIPBOARD_DIR identifies
        // a Remotode Workbench tmux pane with allow-passthrough enabled.
        assert_eq!(
            detect_with(
                Transport::Direct,
                None,
                None,
                Some("/home/user/.local/share/remotode/local-node-main/runtime/clipboard/rn_123"),
                None,
                false,
                false,
                None,
            ),
            OuterImageProtocol::Iterm2Tmux
        );
    }

    #[test]
    fn falls_back_to_halfblocks_when_transport_disabled_or_unknown_terminal() {
        assert_eq!(
            detect_with(
                Transport::Disabled,
                Some("iterm2"),
                Some("1"),
                None,
                Some("iTerm.app"),
                true,
                false,
                None,
            ),
            OuterImageProtocol::Halfblocks
        );
        assert_eq!(
            detect_with(
                Transport::Direct,
                None,
                None,
                None,
                None,
                false,
                false,
                None
            ),
            OuterImageProtocol::Halfblocks
        );
        assert_eq!(
            detect_with(
                Transport::Direct,
                Some("halfblocks"),
                Some("1"),
                Some("/home/user/.local/share/remotode/local-node-main/runtime/clipboard/rn_123"),
                Some("iTerm.app"),
                true,
                false,
                None,
            ),
            OuterImageProtocol::Halfblocks
        );
    }

    #[test]
    fn formats_direct_and_tmux_osc_1337_and_rejects_control_bytes() {
        let direct = OuterImageProtocol::Iterm2Direct
            .format_iterm2(40, 20, false, "iVBORw0KGgo=")
            .unwrap();
        assert_eq!(
            direct,
            "\x1b]1337;File=inline=1;size=8;width=40;height=20;preserveAspectRatio=0:iVBORw0KGgo=\x07"
        );
        let tmux = OuterImageProtocol::Iterm2Tmux
            .format_iterm2(40, 20, true, "iVBORw0KGgo=")
            .unwrap();
        assert_eq!(
            tmux,
            "\x1bPtmux;\x1b\x1b]1337;File=inline=1;size=8;width=40;height=20;preserveAspectRatio=1:iVBORw0KGgo=\x07\x1b\\"
        );
        assert!(OuterImageProtocol::Iterm2Direct
            .format_iterm2(40, 20, false, "abc\x1b]52;c;")
            .is_none());
        assert!(OuterImageProtocol::Halfblocks
            .format_iterm2(40, 20, false, "iVBORw0KGgo=")
            .is_none());
    }
}
