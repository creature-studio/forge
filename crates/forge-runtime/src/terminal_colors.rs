//! Session-local xterm dynamic colors. The VT grid keeps original SGR colors;
//! resolving them at draw time also recolors existing cells and scrollback.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub type Rgb = [u8; 3];

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TerminalColors {
    pub foreground: Option<Rgb>,
    pub background: Option<Rgb>,
    pub indexed: BTreeMap<u8, Rgb>,
    // Optional outer terminal hints; used for queries, not for rendering
    // unmodified defaults (the outer terminal remains their owner).
    base_foreground: Option<u8>,
    base_background: Option<u8>,
}

impl TerminalColors {
    pub fn from_colorfgbg(hint: Option<&str>) -> Self {
        let mut colors = Self::default();
        if let Some(hint) = hint {
            let mut fields = hint.split(';');
            colors.base_foreground = fields.next().and_then(|v| v.parse().ok());
            colors.base_background = fields
                .next_back()
                .or_else(|| hint.split_once(';').map(|(_, v)| v))
                .and_then(|v| v.parse().ok());
        }
        colors
    }

    pub fn index(&self, n: u8) -> Option<Rgb> {
        self.indexed.get(&n).copied()
    }

    /// Consume supported OSC color commands and return bounded query replies.
    /// No commands are forwarded to the outer terminal.
    pub fn osc(&mut self, params: &[&[u8]]) -> Option<Vec<u8>> {
        let (command, args) = params.split_first()?;
        let mut reply = Vec::new();
        match *command {
            b"4" => {
                for pair in args.as_chunks::<2>().0.iter().take(256) {
                    let Some(n) = index(pair[0]) else {
                        continue;
                    };
                    if pair[1] == b"?" {
                        append_reply(
                            &mut reply,
                            &format!("4;{n}"),
                            self.index(n).unwrap_or_else(|| xterm(n)),
                        );
                    } else if let Some(rgb) = parse_color(pair[1]) {
                        self.indexed.insert(n, rgb);
                    }
                }
            }
            b"10" | b"11" => {
                // OSC 10 may set/query foreground and then background.
                let start = if *command == b"10" { 10 } else { 11 };
                for (offset, spec) in args.iter().take(12 - start).enumerate() {
                    let slot = start + offset;
                    let (current, base, fallback) = if slot == 10 {
                        (&mut self.foreground, self.base_foreground, 7)
                    } else {
                        (&mut self.background, self.base_background, 0)
                    };
                    if *spec == b"?" {
                        append_reply(
                            &mut reply,
                            if slot == 10 { "10" } else { "11" },
                            current.unwrap_or_else(|| xterm(base.unwrap_or(fallback))),
                        );
                    } else if let Some(rgb) = parse_color(spec) {
                        *current = Some(rgb);
                    }
                }
            }
            b"104" => {
                if args.is_empty() || args == [b"".as_slice()] {
                    self.indexed.clear();
                } else {
                    for arg in args {
                        if let Some(n) = index(arg) {
                            self.indexed.remove(&n);
                        }
                    }
                }
            }
            b"110" if args.is_empty() || args == [b"".as_slice()] => self.foreground = None,
            b"111" if args.is_empty() || args == [b"".as_slice()] => self.background = None,
            _ => return None,
        }
        Some(reply)
    }
}

fn index(bytes: &[u8]) -> Option<u8> {
    if bytes.is_empty() || bytes.len() > 3 || !bytes.iter().all(u8::is_ascii_digit) {
        return None;
    }
    std::str::from_utf8(bytes).ok()?.parse().ok()
}

fn component(s: &str) -> Option<u8> {
    if !(1..=4).contains(&s.len()) || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let value = u32::from_str_radix(s, 16).ok()?;
    let max = (1u32 << (4 * s.len())) - 1;
    Some(((value * 255 + max / 2) / max) as u8)
}

fn parse_color(bytes: &[u8]) -> Option<Rgb> {
    let s = std::str::from_utf8(bytes).ok()?;
    if !s.is_ascii() {
        return None;
    }
    if let Some(hex) = s.strip_prefix('#') {
        if !matches!(hex.len(), 3 | 6 | 9 | 12) {
            return None;
        }
        let n = hex.len() / 3;
        return Some([
            component(&hex[..n])?,
            component(&hex[n..2 * n])?,
            component(&hex[2 * n..])?,
        ]);
    }
    let mut parts = s.strip_prefix("rgb:")?.split('/');
    let color = [
        component(parts.next()?)?,
        component(parts.next()?)?,
        component(parts.next()?)?,
    ];
    if parts.next().is_some() {
        return None;
    }
    Some(color)
}

fn append_reply(reply: &mut Vec<u8>, command: &str, [r, g, b]: Rgb) {
    use std::io::Write;
    // A reply is always a known numeric command and three numeric channels.
    if reply.len() < 8192 - 64 {
        let _ = write!(
            reply,
            "\x1b]{command};rgb:{:04x}/{:04x}/{:04x}\x1b\\",
            u16::from(r) * 257,
            u16::from(g) * 257,
            u16::from(b) * 257
        );
    }
}

fn xterm(n: u8) -> Rgb {
    const ANSI: [Rgb; 16] = [
        [0, 0, 0],
        [205, 0, 0],
        [0, 205, 0],
        [205, 205, 0],
        [0, 0, 238],
        [205, 0, 205],
        [0, 205, 205],
        [229, 229, 229],
        [127, 127, 127],
        [255, 0, 0],
        [0, 255, 0],
        [255, 255, 0],
        [92, 92, 255],
        [255, 0, 255],
        [0, 255, 255],
        [255, 255, 255],
    ];
    match n {
        0..=15 => ANSI[n as usize],
        16..=231 => {
            let n = n - 16;
            let channel = |x: u8| if x == 0 { 0 } else { 55 + 40 * x };
            [channel(n / 36), channel(n / 6 % 6), channel(n % 6)]
        }
        _ => {
            let g = 8 + 10 * (n - 232);
            [g, g, g]
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn color_queries_overrides_reset_and_isolation() {
        let mut a = TerminalColors::from_colorfgbg(Some("15;0"));
        let b = TerminalColors::default();
        assert_eq!(
            a.osc(&[b"11", b"?"]).unwrap(),
            b"\x1b]11;rgb:0000/0000/0000\x1b\\"
        );
        a.osc(&[b"4", b"8", b"#82657b", b"3", b"rgb:c1/87/40"]);
        a.osc(&[b"10", b"#eee", b"#300a25"]);
        assert_eq!(a.index(8), Some([130, 101, 123]));
        assert_eq!(a.index(3), Some([193, 135, 64]));
        assert_eq!(a.foreground, Some([238; 3]));
        assert_eq!(a.background, Some([48, 10, 37]));
        assert_eq!(b.index(8), None);
        assert_eq!(
            a.osc(&[b"4", b"8", b"?"]).unwrap(),
            b"\x1b]4;8;rgb:8282/6565/7b7b\x1b\\"
        );
        let checkpoint = serde_json::to_string(&a).unwrap();
        assert_eq!(
            serde_json::from_str::<TerminalColors>(&checkpoint).unwrap(),
            a
        );
        a.osc(&[b"104", b"8"]);
        assert_eq!(a.index(8), None);
        assert!(a.index(3).is_some());
        a.osc(&[b"104"]);
        a.osc(&[b"110"]);
        a.osc(&[b"111"]);
        assert!(a.indexed.is_empty());
        assert_eq!(a.foreground, None);
        assert_eq!(a.background, None);
    }

    #[test]
    fn invalid_color_commands_do_not_change_state() {
        let mut colors = TerminalColors::default();
        colors.osc(&[b"4", b"256", b"#fff", b"8", b"#zzzzzz", b"3"]);
        colors.osc(&[b"11", b"rgb:0/0/0/0"]);
        assert_eq!(colors, TerminalColors::default());
        assert!(colors.osc(&[b"12", b"?"]).is_none());
        assert_eq!(xterm(231), [255; 3]);
        assert_eq!(xterm(255), [238; 3]);
    }
}
