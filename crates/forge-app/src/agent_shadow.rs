//! Opt-in, advisory terminal-screen ML, never an input or lifecycle authority.
use regex::Regex;
use serde::Deserialize;
use std::sync::OnceLock;

mod composer;
pub(crate) mod learning;
mod screen_mlp;
mod screen_sequence;

const N: usize = 16;
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Hint {
    Quiet,
    Running,
    Waiting,
    Draft,
    #[default]
    Unknown,
}
impl Hint {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Quiet => "ML Quiet",
            Self::Running => "ML Run",
            Self::Waiting => "ML Wait",
            Self::Draft => "Draft",
            Self::Unknown => "ML ?",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Composer {
    Empty,
    Draft,
    #[default]
    Unknown,
}

/// UI only. An editable box and the turn's lifecycle are independent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Presentation {
    lifecycle_hint: Option<Hint>,
    screen_evidence: bool,
    composer: Composer,
    native: bool,
}
impl Presentation {
    pub(super) fn label(self) -> Option<String> {
        let state = |hint: Hint| -> &'static str {
            match (self.screen_evidence, hint) {
                (true, Hint::Running) => "Screen Run",
                (true, Hint::Waiting) => "Screen Wait",
                _ => hint.label(),
            }
        };
        match (self.lifecycle_hint, self.composer, self.native) {
            (Some(hint @ (Hint::Running | Hint::Waiting)), Composer::Draft, _) => {
                Some(format!("{} · Draft", state(hint)))
            }
            (Some(hint @ (Hint::Running | Hint::Waiting)), _, _) => Some(state(hint).into()),
            (_, Composer::Draft, _) => Some("Draft".into()),
            (_, Composer::Empty, false) => Some("Input empty".into()),
            (_, _, false) => Some(Hint::Unknown.label().into()),
            (_, _, true) => None,
        }
    }

    #[cfg(test)]
    fn fixture_hint(self) -> Hint {
        self.lifecycle_hint.unwrap_or(match self.composer {
            Composer::Draft => Hint::Draft,
            Composer::Empty => Hint::Quiet,
            Composer::Unknown => Hint::Unknown,
        })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Mode {
    Off,
    #[default]
    Rules,
    Compare,
    Neural,
    Temporal,
    Sequence,
}
impl Mode {
    fn parse(value: Option<&str>) -> Self {
        match value {
            Some("neural") => Self::Neural,
            Some("temporal") => Self::Temporal,
            Some("sequence") => Self::Sequence,
            Some("compare") => Self::Compare,
            Some("0" | "off") => Self::Off,
            _ => Self::Rules,
        }
    }

    pub(super) fn suppresses(self, native_available: bool) -> bool {
        self == Self::Rules && native_available
    }

    pub(super) fn is_ml(self) -> bool {
        matches!(self, Self::Neural | Self::Temporal | Self::Sequence)
    }

    pub(super) fn label(self, hint: Presentation) -> Option<String> {
        if self.is_ml() {
            let state = hint.lifecycle_hint.unwrap_or_default().label();
            return Some(match hint.composer {
                Composer::Draft => format!("{state} · Draft"),
                Composer::Empty => format!("{state} · Empty"),
                Composer::Unknown => state.into(),
            });
        }
        if self == Self::Off {
            return None;
        }
        if self == Self::Rules {
            return match hint.composer {
                Composer::Draft => Some("Draft".into()),
                Composer::Empty => Some("Input empty".into()),
                Composer::Unknown => None,
            };
        }
        if self == Self::Compare && hint.lifecycle_hint.is_none() {
            return Some(
                match hint.composer {
                    Composer::Draft => "Screen ? · Draft",
                    Composer::Empty => "Screen ? · Empty",
                    Composer::Unknown => "Screen ?",
                }
                .into(),
            );
        }
        hint.label()
    }
}

pub(super) fn mode() -> Mode {
    static MODE: OnceLock<Mode> = OnceLock::new();
    *MODE.get_or_init(|| Mode::parse(std::env::var("FORGE_AGENT_SHADOW").ok().as_deref()))
}

#[derive(Deserialize)]
struct Weights {
    schema: u8,
    classes: [String; 4],
    features: [String; N],
    weights: [[f64; N]; 4],
}

const BUNDLED: &str = include_str!("agent_shadow_weights.json");
const MAX_WEIGHTS_FILE: u64 = 16 * 1024;

fn parse_weights(content: &[u8]) -> Option<Weights> {
    let w: Weights = serde_json::from_slice(content).ok()?;
    let expected = [
        "bias",
        "cursor_empty_composer",
        "cursor_near_draft",
        "visible_cursor",
        "live_footer",
        "active_text",
        "spinner",
        "render_motion",
        "native_dialog_title",
        "approval_choice_pair",
        "login_view",
        "dialog_footer",
        "dialog_signals",
        "activity_footer",
        "historic_prompt_only",
        "unknown_active_area",
    ];
    (w.schema == 2
        && w.classes == ["idle", "working", "blocked", "unknown"]
        && w.features == expected
        && w.weights
            .iter()
            .flatten()
            .all(|v| v.is_finite() && v.abs() <= 16.0))
    .then_some(w)
}

fn load_weights(path: Option<&std::path::Path>) -> Option<Weights> {
    use std::io::Read;
    if let Some(path) = path {
        let custom = (|| {
            let metadata = std::fs::metadata(path).ok()?;
            if !metadata.is_file() || metadata.len() > MAX_WEIGHTS_FILE {
                return None;
            }
            let mut input = Vec::new();
            std::fs::File::open(path)
                .ok()?
                .take(MAX_WEIGHTS_FILE + 1)
                .read_to_end(&mut input)
                .ok()?;
            (input.len() as u64 <= MAX_WEIGHTS_FILE)
                .then(|| parse_weights(&input))
                .flatten()
        })();
        if custom.is_some() {
            return custom;
        }
        tracing::warn!("Ignoring invalid Forge shadow model override; using built-in weights");
    }
    parse_weights(BUNDLED.as_bytes())
}

fn weights() -> Option<&'static Weights> {
    static WEIGHTS: OnceLock<Option<Weights>> = OnceLock::new();
    WEIGHTS
        .get_or_init(|| {
            let path = std::env::var_os("FORGE_AGENT_SHADOW_WEIGHTS");
            load_weights(path.as_deref().map(std::path::Path::new))
        })
        .as_ref()
}

struct Cues {
    placeholder: Regex,
    ready: Regex,
    active: Regex,
    activity_footer: Regex,
    spinner: Regex,
    dialog: Regex,
    choice: Regex,
    login: Regex,
    dialog_footer: Regex,
    open_footer: Regex,
}
fn cues() -> &'static Cues {
    static CUES: OnceLock<Cues> = OnceLock::new();
    CUES.get_or_init(|| {
        let build=|s|Regex::new(s).expect("known shadow observer pattern");
        Cues {
            placeholder:build(r"(?i)^(?:ask codex(?: to(?: do(?: anything)?)?)?|ask anything|type a message|send (?:a )?message)[.… ]*$|^(?:输入消息|输入你的问题)$"),
            ready:build(r"(?i)\b(?:ask codex to do anything|type a message|ask anything|send a message)\b|输入消息|输入你的问题"),
            active:build(r"(?i)(?:working|thinking|generating|running)(?:\s+for\b|\s*\.\.\.|…|\s*\([0-9]|$)|(?:esc|ctrl\+c)\s+to\s+(?:cancel|interrupt|stop)|正在(?:生成|运行|思考)"),
            activity_footer:build(r"(?i)(?:esc|ctrl\+c)\s+to\s+(?:cancel|interrupt|stop)|stop generation|按 Esc 停止"),
            spinner:build(r"(?i)^(?:[\u2801-\u28ff]|[●○◐◒]\s+(?:running|working|generating))"),
            dialog:build(r"(?i)^(?:requesting permission(?: for)?|run this command\?|approve this action\?|trust this folder\?|confirm(?: executing| dangerous operation)|允许执行|运行此命令|是否(?:允许|运行)|访问权限)"),
            choice:build(r"(?i)^\s*(?:[›❯>]\s*)?\d+[.)]\s+(?:yes|no|allow|deny|trust|cancel|是|否|允许|拒绝)"),
            login:build(r"(?i)^(?:sign in to continue|login required|authenticate to continue|enter device code|you are currently not signed in|请先登录|需要登录|请输入设备|请登录)"),
            dialog_footer:build(r"(?i)navigate\s*[·|/]|enter\s+(?:select|confirm)|press y/n|等待(?:审批|授权|用户)"),
            open_footer:build(r"(?i)ctrl\+p\s+commands|shift\+tab\s+agents|[╹┗][▀━─]{5,}"),
        }
    })
}

fn composer(line: &str) -> Option<(usize, &str)> {
    let aligned = line.trim_start();
    let marker = aligned.chars().next()?;
    if !matches!(marker, '›' | '❯' | '>') {
        return None;
    }
    let rest = &aligned[marker.len_utf8()..];
    if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
        return None;
    }
    Some((
        line[..line.len() - aligned.len()].chars().count(),
        rest.trim(),
    ))
}

fn braille_logo(line: &str) -> bool {
    let line = line.trim();
    line.chars().count() >= 8
        && line
            .chars()
            .all(|ch| ch.is_whitespace() || ('\u{2800}'..='\u{28ff}').contains(&ch))
}

fn normalize(
    profile: &str,
    rows: &mut [String],
    caret: &mut Option<(usize, usize)>,
    alternate: bool,
) {
    if profile == "agent:codex" {
        for line in rows {
            if braille_logo(line) {
                line.clear();
            }
        }
    } else if profile == "agent:opencode" && alternate {
        let Some((r, col)) = *caret else {
            return;
        };
        let Some(line) = rows.get(r) else {
            return;
        };
        let Some(indent) = line.find('┃') else {
            return;
        };
        if !line[..indent].bytes().all(|byte| byte == b' ') || col < indent + 3 {
            return;
        }
        let starts = |line: &String| {
            line.find('┃') == Some(indent) && line[..indent].bytes().all(|byte| byte == b' ')
        };
        let before = rows[r.saturating_sub(2)..r].iter().any(starts);
        let after = rows.iter().skip(r + 1).take(3).any(starts);
        let footer = rows
            .iter()
            .skip(r + 1)
            .take(7)
            .any(|s| cues().open_footer.is_match(s));
        if !(before && after && footer) {
            return;
        }
        let text = line[indent + '┃'.len_utf8()..].trim();
        // OpenCode's composer may be literally blank after an answer.
        let folded = text.to_ascii_lowercase();
        let placeholder = (folded.starts_with("ask anything…")
            || folded.starts_with("ask anything..."))
            && col <= indent + 4;
        rows[r] = format!(
            "{}› {}",
            " ".repeat(indent),
            if placeholder { "Ask anything…" } else { text }
        );
        *caret = Some((r, col - 1));
    }
}

fn signals(
    rows: &[String],
    caret: Option<(usize, usize)>,
    previous: &[String],
) -> ([f64; N], Vec<String>) {
    fn evidence(flag: bool) -> f64 {
        if flag {
            1.0
        } else {
            0.0
        }
    }
    let c = cues();
    let here = caret.and_then(|(r, col)| {
        rows.get(r)
            .and_then(|line| composer(line).map(|p| (r, col, p, line)))
    });
    let draft = here.is_some_and(|(_, _, (_, rest), line)| {
        !rest.is_empty() && !c.placeholder.is_match(rest) && !c.choice.is_match(line)
    });
    let continuation = caret.is_some_and(|(r, _)| {
        r > 0
            && here.is_none()
            && rows.get(r).is_some_and(|l| !l.trim().is_empty())
            && composer(&rows[r - 1]).is_some()
    });
    let empty = here.is_some_and(|(_, col, (indent, _), line)| {
        !draft && !continuation && !c.choice.is_match(line) && (indent..=indent + 4).contains(&col)
    });
    let end = rows
        .iter()
        .rposition(|s| !s.trim().is_empty())
        .map_or(0, |i| i + 1);
    let tail: Vec<_> = rows[end.saturating_sub(12)..end]
        .iter()
        .map(|line| line.trim().chars().take(360).collect::<String>())
        .collect();
    let focus: Vec<_> = tail
        .iter()
        .filter(|s| {
            !s.is_empty()
                && !(s.chars().count() >= 4
                    && s.chars()
                        .all(|x| matches!(x, '─' | '━' | '—' | '=' | '-' | ' ')))
        })
        .rev()
        .take(9)
        .collect();
    let dialog = focus.iter().any(|r| c.dialog.is_match(r));
    let choices = focus.iter().filter(|r| c.choice.is_match(r)).count();
    let login = focus.iter().take(7).any(|r| c.login.is_match(r));
    let dfooter = focus.iter().take(4).any(|r| c.dialog_footer.is_match(r));
    let afooter = focus.iter().take(4).any(|r| c.activity_footer.is_match(r));
    let active = focus
        .iter()
        .take(5)
        .any(|r| composer(r).is_none() && c.active.is_match(r));
    let spinner = focus.iter().take(5).any(|r| c.spinner.is_match(r));
    let confirmed = login || dialog && (choices >= 1 || dfooter) || choices >= 2 && dfooter;
    let motion = if !previous.is_empty() && previous != tail {
        let mut used = [false; 12];
        let matches = tail
            .iter()
            .filter(|s| {
                if let Some((idx, _)) = previous
                    .iter()
                    .take(12)
                    .enumerate()
                    .find(|(i, p)| !used[*i] && *p == *s)
                {
                    used[idx] = true;
                    true
                } else {
                    false
                }
            })
            .count();
        ((tail.len() - matches) as f64 / 4.0).min(1.0)
    } else {
        0.0
    };
    (
        [
            1.0,
            evidence(empty),
            evidence(draft || continuation),
            evidence(caret.is_some()),
            evidence(focus.iter().take(4).any(|r| c.ready.is_match(r))),
            evidence(active),
            evidence(spinner),
            motion,
            evidence(dialog),
            evidence(choices >= 2),
            evidence(login),
            evidence(dfooter),
            evidence(confirmed),
            evidence(afooter),
            evidence(!empty && !draft && focus.iter().any(|r| composer(r).is_some())),
            evidence(focus.is_empty()),
        ],
        tail,
    )
}

// These are display hints, not permission to send input or a lifecycle decision.
// Check a complete, current interaction panel before scoring ambiguous footers.
fn droid_ask_user_panel(rows: &[String]) -> bool {
    static HEADER: OnceLock<Regex> = OnceLock::new();
    static OPTION: OnceLock<Regex> = OnceLock::new();
    static FOOTER: OnceLock<Regex> = OnceLock::new();
    let header =
        HEADER.get_or_init(|| Regex::new(r"(?i)^ask user$").expect("Droid Ask User header"));
    let option =
        OPTION.get_or_init(|| Regex::new(r"^\s*[1-9]\d*[.)]\s+\S").expect("Droid numbered choice"));
    let footer = FOOTER.get_or_init(|| {
        Regex::new(r"(?i)^enter\s+choose\b.*space\s*/\s*1\s*-\s*4\b.*esc.*droid\s*$")
            .expect("Droid choice footer")
    });

    let end = rows
        .iter()
        .rposition(|row| !row.trim().is_empty())
        .map_or(0, |index| index + 1);
    let bounded = &rows[end.saturating_sub(24)..end];
    let Some(footer_at) = bounded.iter().rposition(|row| footer.is_match(row.trim())) else {
        return false;
    };
    // This must be the active bottom panel, not an old question in scrollback.
    if bounded[footer_at + 1..]
        .iter()
        .filter(|row| !row.trim().is_empty())
        .count()
        > 2
    {
        return false;
    }
    let Some(header_at) = bounded[..footer_at]
        .iter()
        .rposition(|row| header.is_match(row.trim()))
    else {
        return false;
    };
    bounded[header_at + 1..footer_at]
        .iter()
        .filter(|row| option.is_match(row.trim()))
        .count()
        >= 2
}

// These are display hints, not permission to send input or a lifecycle decision.
// Check a complete, current interaction panel before scoring ambiguous footers.
fn native_wait(profile: &str, rows: &[String], caret: Option<(usize, usize)>) -> bool {
    if profile == "agent:opencode" {
        return opencode_panel(rows).0;
    }
    if profile == "agent:droid" {
        // Droid's Ask User panel has no composer/caret. Its explicit choice UI
        // is sufficient lifecycle evidence on its own.
        return droid_ask_user_panel(rows);
    }
    if !matches!(profile, "agent:agy" | "agent:codex") {
        return false;
    }
    static A: OnceLock<[Regex; 3]> = OnceLock::new();
    static C: OnceLock<[Regex; 3]> = OnceLock::new();
    let compile = |patterns: [&str; 3]| patterns.map(|p| Regex::new(p).expect("native dialog cue"));
    let [header, choice, footer] = if profile == "agent:agy" {
        A.get_or_init(|| {
            compile([
                r"(?i)^question\s+[1-9]\d*/[1-9]\d*\s*[:：]",
                r"^[>›❯]\s*[1-9]\d*[.)]\s+\S",
                r"(?i)navigate\s*[·|/]\s*enter\s+select\s*[·|/]\s*esc\s+skip\s*$",
            ])
        })
    } else {
        C.get_or_init(|| compile([
            r"(?i)^(?:would you like to (?:run|approve)\b|trust this folder\?)",
            r"(?i)^(?:[>›❯»]\s*)?1[.)]\s+(?:yes,\s*(?:proceed|run)|trust and continue)\b",
            r"(?i)^(?:press\s+)?enter(?:\s+to)?\s+(?:confirm|continue)\b.*\besc\b.*\b(?:cancel|back|quit)\s*$",
        ]))
    };
    let end = rows
        .iter()
        .rposition(|r| !r.trim().is_empty())
        .map_or(0, |i| i + 1);
    let start = end.saturating_sub(20);
    let bounded = &rows[start..end];
    let Some(f) = bounded.iter().rposition(|r| footer.is_match(r.trim())) else {
        return false;
    };
    // A previous prompt can remain visible in scrollback after the new
    // composer is active. Only accept the panel near the current bottom.
    if bounded[f + 1..]
        .iter()
        .filter(|r| !r.trim().is_empty())
        .count()
        > 3
        || caret.is_some_and(|(r, _)| {
            r > start + f && rows.get(r).is_some_and(|l| composer(l).is_some())
        })
        || bounded[f + 1..]
            .iter()
            .any(|r| cues().ready.is_match(r.trim()))
    {
        return false;
    }
    let Some(h) = bounded[..f].iter().rposition(|r| header.is_match(r.trim())) else {
        return false;
    };
    let options = &bounded[h + 1..f];
    if profile == "agent:codex" {
        static FOCUS: OnceLock<Regex> = OnceLock::new();
        let focused = FOCUS.get_or_init(|| {
            Regex::new(r"^[>›❯»]\s*[1-9]\d*[.)]\s+\S").expect("Codex selected numbered option")
        });
        if !options.iter().any(|r| focused.is_match(r.trim())) {
            return false;
        }
    }
    options.iter().any(|r| choice.is_match(r.trim()))
}

fn opencode_panel(rows: &[String]) -> (bool, bool) {
    // Look at the active bottom panel, not the top status or past dialogue.
    let end = rows
        .iter()
        .rposition(|r| !r.trim().is_empty())
        .map_or(0, |i| i + 1);
    let tail = &rows[end.saturating_sub(12)..end];
    let permission = |row: &str| {
        row.trim_start()
            .strip_prefix('┃')
            .is_some_and(|body| body.trim().eq_ignore_ascii_case("△ Permission required"))
    };
    let approval = tail.iter().rposition(|r| permission(r)).is_some_and(|at| {
        let options = &tail[at + 1..];
        options.iter().any(|r| {
            let r = r.to_ascii_lowercase();
            r.contains("allow once") && r.contains("always allow") && r.contains("reject")
        }) && options.iter().any(|r| {
            let r = r.to_ascii_lowercase();
            r.contains("select") && r.contains("enter confirm")
        }) && !options.iter().any(|r| {
            let r = r.trim().to_ascii_lowercase();
            r.contains("ctrl+p commands") || r.contains("ctrl+p menu") || r.starts_with('›')
        })
    });
    let working = tail
        .iter()
        .rev()
        .filter(|r| !r.trim().is_empty())
        .take(3)
        .any(|r| {
            let r = r.trim().to_ascii_lowercase();
            r.starts_with(|c| matches!(c, '⬝' | '■'))
                && r.contains("esc interrupt")
                && (r.contains("ctrl+p commands") || r.contains("shift+tab agents"))
        });
    // The compact footer omits the spinner. Require the complete final
    // status line so an interrupt hint in the transcript cannot keep it busy.
    let compact = tail.last().is_some_and(|row| {
        let line = row.trim().to_ascii_lowercase();
        let mut fields = line.split('·').map(str::trim);
        fields.next() == Some("esc interrupt")
            && fields.next_back() == Some("ctrl+p menu")
            && fields.next_back() == Some("opencode")
    });
    (approval, working || compact)
}

fn native_running(profile: &str, rows: &[String]) -> bool {
    if profile == "agent:grok" {
        static GROK_BUSY: OnceLock<Regex> = OnceLock::new();
        let footer = GROK_BUSY.get_or_init(|| {
            Regex::new(r"(?i)^(?:[\u2800-\u28ff●○◐◒•]\s*)?(?:waiting for response|thinking)(?:…|\.{3})?\s+(?:\d+m\s*)?\d+(?:\.\d+)?s\b[^\r\n]*\[\s*stop\s*\]\s*$")
                .expect("Grok running status footer")
        });
        // A live Grok turn can leave the empty composer and its caret visible.
        // Look for both corroborating signals on the current bottom status row.
        return rows
            .iter()
            .rev()
            .filter(|r| !r.trim().is_empty())
            .take(6)
            .any(|row| footer.is_match(row.trim()));
    }
    if profile == "agent:opencode" {
        return opencode_panel(rows).1;
    }
    if profile != "agent:codex" {
        return false;
    }
    static WORKING: OnceLock<Regex> = OnceLock::new();
    let cue = WORKING.get_or_init(|| {
        Regex::new(r"(?i)^[•◦·✳✻⠋-⣿]\s*.+\([^()\n]*\besc to interrupt\)\s*$")
            .expect("native Codex interrupt cue")
    });
    rows.iter()
        .rev()
        .filter(|r| !r.trim().is_empty())
        .take(6)
        .any(|r| cue.is_match(r.trim()))
}

// A nonempty editable composer is orthogonal to the agent's lifecycle.
// Do not promote generic prompt-shaped transcript text into a draft.
fn visible_draft(
    profile: &str,
    rows: &[String],
    caret: Option<(usize, usize)>,
    alternate: bool,
) -> bool {
    let Some((r, col)) = caret else {
        return false;
    };
    let Some(line) = rows.get(r) else {
        return false;
    };
    if col == 0 || !matches!(profile, "agent:agy" | "agent:codex" | "agent:opencode") {
        return false;
    }
    let footer = rows
        .iter()
        .skip(r + 1)
        .filter(|row| !row.trim().is_empty())
        .take(5);
    let valid_line = |line: &str| {
        composer(line).is_some_and(|(_, text)| {
            !text.is_empty() && !cues().placeholder.is_match(text) && !cues().choice.is_match(line)
        })
    };
    if profile == "agent:opencode" {
        // Only accept the marker produced at the caret by the bounded
        // OpenCode composer adapter above; the native row still uses a border.
        let has_border = rows
            .iter()
            .skip(r + 1)
            .take(3)
            .any(|l| l.trim_start().starts_with('┃'));
        let shortcuts = rows
            .iter()
            .skip(r + 1)
            .take(7)
            .any(|l| cues().open_footer.is_match(l));
        return alternate
            && line.trim_start().starts_with("› ")
            && valid_line(line)
            && has_border
            && shortcuts;
    }
    if profile == "agent:codex" {
        return valid_line(line)
            && (footer.into_iter().any(|row| {
                let lower = row.to_ascii_lowercase();
                lower.contains("for shortcuts") || lower.contains("context ") && row.contains('·')
            }) || (alternate
                && rows.len().saturating_sub(r) <= 2
                && line.trim_start().starts_with('›')
                && col > 2
                && rows[r + 1..].iter().all(|l| l.trim().is_empty())));
    }
    let ruler = |line: &str| {
        let line = line.trim();
        line.chars().count() >= 12 && line.chars().all(|c| matches!(c, '─' | '━' | '—' | '-'))
    };
    // Agy renders its editor between two rules, in both scrolling and
    // alternate-screen layouts. Allow wrapped editable text inside the box.
    let upper = (r.saturating_sub(12)..r).rev().find(|&at| ruler(&rows[at]));
    let lower = (r + 1..rows.len().min(r + 13)).find(|&at| ruler(&rows[at]));
    let (Some(upper), Some(lower)) = (upper, lower) else {
        return false;
    };
    let Some(first) = rows
        .get(upper + 1)
        .filter(|first| composer(first).is_some())
    else {
        return false;
    };
    let nonempty = valid_line(first)
        || (upper + 1 < r
            && rows[upper + 2..lower]
                .iter()
                .any(|row| !row.trim().is_empty()));
    let mut bottom = rows
        .iter()
        .skip(lower + 1)
        .filter(|line| !line.trim().is_empty())
        .take(2)
        .peekable();
    // Both CLIs may hide shortcut text while the user is editing.
    nonempty
        && (bottom.peek().is_none()
            || bottom.any(|line| {
                let line = line.trim().to_ascii_lowercase();
                line.contains("for shortcuts") || line.starts_with("auto ·")
            }))
}

// Shared input layout rather than an Agent-specific keyword list. This only
// recognizes an active prompt tightly bounded by a closed box; the glyphs
// alone in history are not evidence. It does not mark the session ready.
fn rounded_composer(
    rows: &[String],
    caret: Option<(usize, usize)>,
    alternate: bool,
) -> Option<Hint> {
    let (r, col) = caret?;
    if !alternate || r == 0 || r + 1 >= rows.len() {
        return None;
    }
    let top = rows[r - 1].trim_end();
    let bottom = rows[r + 1].trim_end();
    let indent = top.bytes().take_while(|b| *b == b' ').count();
    let top_width = top
        .strip_prefix(&" ".repeat(indent))?
        .strip_prefix('╭')?
        .strip_suffix('╮')?;
    let bottom_width = bottom
        .strip_prefix(&" ".repeat(indent))?
        .strip_prefix('╰')?
        .strip_suffix('╯')?;
    let width = top_width.chars().count();
    if width < 12
        || !top_width.chars().all(|c| c == '─')
        || bottom_width.chars().count() != width
        || !bottom_width.starts_with("────────")
        || !bottom_width.ends_with('─')
        || col < indent + 3
        || col > indent + width
        || rows[r + 2..]
            .iter()
            .filter(|l| !l.trim().is_empty())
            .count()
            > 2
    {
        return None;
    }
    let contents = rows[r]
        .trim_end()
        .strip_prefix(&" ".repeat(indent))?
        .strip_prefix('│')?
        .strip_suffix('│')?;
    let prefix = contents.bytes().take_while(|b| *b == b' ').count();
    let prompt = contents.trim_start();
    if !prompt.starts_with('❯') || cues().choice.is_match(prompt) {
        return None;
    }
    let text = prompt.strip_prefix('❯')?;
    if !text.is_empty() && !text.starts_with(char::is_whitespace) {
        return None;
    }
    let cursor_home = indent + 1 + prefix + 2;
    if col < cursor_home {
        return None;
    }
    let text = text.trim();
    if text.is_empty() || cues().placeholder.is_match(text) {
        (col <= cursor_home + 1).then_some(Hint::Quiet)
    } else {
        // Other clients can have unfamiliar placeholder text at the
        // beginning. Require evidence that the caret moved into text.
        (col > cursor_home).then_some(Hint::Draft)
    }
}

/// Only definitive screen UI evidence, never the statistical score.
pub(super) fn screen_signal(
    profile: &str,
    text: &str,
    caret: Option<(usize, usize)>,
) -> Option<super::agent_awareness::Status> {
    use super::agent_awareness::Status;
    if !matches!(
        profile,
        "agent:codex" | "agent:opencode" | "agent:agy" | "agent:grok" | "agent:droid"
    ) {
        return None;
    }
    let rows = text.split('\n').map(str::to_owned).collect::<Vec<_>>();
    if native_wait(profile, &rows, caret) {
        Some(Status::Blocked)
    } else if native_running(profile, &rows) {
        Some(Status::Working)
    } else {
        None
    }
}

fn composer_evidence(
    profile: &str,
    rows: &[String],
    caret: Option<(usize, usize)>,
    alternate: bool,
) -> Composer {
    if visible_draft(profile, rows, caret, alternate) {
        return Composer::Draft;
    }
    if !profile.starts_with("agent:") {
        return Composer::Unknown;
    }
    match rounded_composer(rows, caret, alternate) {
        Some(Hint::Draft) => Composer::Draft,
        Some(Hint::Quiet) => Composer::Empty,
        _ if caret.is_some_and(|(r, col)| {
            rows.get(r).is_some_and(|row| {
                composer(row).is_some_and(|(indent, rest)| {
                    (rest.is_empty() || cues().placeholder.is_match(rest))
                        && (indent..=indent + 4).contains(&col)
                })
            })
        }) =>
        {
            Composer::Empty
        }
        _ => Composer::Unknown,
    }
}

fn predict(
    profile: &str,
    rows: &[String],
    caret: Option<(usize, usize)>,
    previous: &[String],
    alternate: bool,
    native: bool,
    use_model: bool,
) -> (Presentation, Vec<String>) {
    let (input, tail) = if use_model {
        signals(rows, caret, previous)
    } else {
        ([0.0; N], Vec::new())
    };
    // App lifecycle statistics cannot become permissions, and layout can't
    // manufacture an idle phase. Even a known working turn can have a draft.
    let composer = composer_evidence(profile, rows, caret, alternate);
    let explicit = if native {
        None
    } else if native_wait(profile, rows, caret) {
        Some(Hint::Waiting)
    } else if native_running(profile, rows) {
        Some(Hint::Running)
    } else {
        None
    };
    let lifecycle_hint = if native {
        None
    } else if use_model {
        explicit.or_else(|| match classify(&input) {
            h @ (Hint::Running | Hint::Waiting) => Some(h),
            // Suppress a visual guess of "quiet": the only positive
            // statement here is whether the current entry box looks empty.
            _ => None,
        })
    } else {
        explicit
    };
    (
        Presentation {
            lifecycle_hint,
            screen_evidence: explicit.is_some(),
            composer,
            native,
        },
        tail,
    )
}

fn classify(x: &[f64; N]) -> Hint {
    let Some(w) = weights() else {
        return Hint::Unknown;
    };
    let mut scores = w
        .weights
        .map(|w| w.iter().zip(x).map(|(w, x)| w * x).sum::<f64>());
    let shift = scores.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    for v in &mut scores {
        *v = (*v - shift).exp();
    }
    let denom = scores.iter().sum::<f64>();
    if !denom.is_finite() || denom <= 0.0 {
        return Hint::Unknown;
    }
    let (best, score) = scores
        .iter()
        .copied()
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .unwrap();
    let next = scores
        .iter()
        .copied()
        .enumerate()
        .filter(|(i, _)| *i != best)
        .map(|(_, x)| x)
        .fold(0.0_f64, f64::max);
    if score / denom < 0.72 || (score - next) / denom < 0.22 {
        return Hint::Unknown;
    }
    match best {
        0 if x[1] > 0.0 && [2, 5, 6, 12, 13].into_iter().all(|i| x[i] == 0.0) => Hint::Quiet,
        1 if x[12] == 0.0 && (x[13] > 0.0 || x[6] > 0.0 && x[5] > 0.0 && x[7] > 0.0) => {
            Hint::Running
        }
        2 if x[12] > 0.0 => Hint::Waiting,
        _ => Hint::Unknown,
    }
}

#[derive(Default)]
pub(super) struct Shadow {
    history: screen_mlp::History,
    sequence: Option<Box<screen_sequence::History>>,
    pub(super) revision: Option<u64>,
    pub(super) hint: Presentation,
    tail: Vec<String>,
}
impl Shadow {
    pub(super) fn needs_refresh(&self, revision: u64) -> bool {
        self.revision.is_some_and(|seen| seen != revision)
    }

    pub(super) fn observe(
        &mut self,
        profile: &str,
        revision: u64,
        screen: &vt100::Screen,
        native: bool,
        rule_only: bool,
    ) {
        let (height, width) = screen.size();
        if height.get() > 256 || width.get() > 512 {
            self.history = Default::default();
            self.sequence = None;
            self.hint = Presentation {
                native,
                ..Presentation::default()
            };
            self.revision = Some(revision);
            return;
        }
        if mode() == Mode::Sequence {
            let history = self.sequence.get_or_insert_with(Default::default);
            let now = std::time::Instant::now();
            let rows: Vec<_> = screen.rows(0, width.get()).collect();
            let learned = history.observe(screen, &rows, now);
            let layout = (height.get(), width.get(), screen.alternate_screen());
            let temporal = self.history.observe_at(&rows, layout, now);
            self.hint = Presentation {
                lifecycle_hint: Some(screen_sequence::combine(learned, temporal)),
                composer: composer::predict(screen),
                ..Presentation::default()
            };
            self.revision = Some(revision);
            return;
        }
        if mode() == Mode::Temporal {
            let rows: Vec<_> = screen.rows(0, width.get()).collect();
            let layout = (height.get(), width.get(), screen.alternate_screen());
            self.hint = Presentation {
                lifecycle_hint: Some(self.history.observe(&rows, layout)),
                composer: composer::predict(screen),
                ..Presentation::default()
            };
            self.revision = Some(revision);
            return;
        }
        if mode() == Mode::Neural {
            self.observe_neural(revision, screen);
            return;
        }
        let mut rows: Vec<_> = screen.rows(0, width.get()).collect();
        let mut caret = (!screen.hide_cursor()).then(|| {
            let (r, c) = screen.cursor_position();
            (r as usize, c as usize)
        });
        normalize(profile, &mut rows, &mut caret, screen.alternate_screen());
        if rule_only {
            self.hint = Presentation {
                composer: composer_evidence(profile, &rows, caret, screen.alternate_screen()),
                ..Presentation::default()
            };
            self.tail.clear();
            self.revision = Some(revision);
            return;
        }
        let (hint, tail) = predict(
            profile,
            &rows,
            caret,
            &self.tail,
            screen.alternate_screen(),
            native,
            false,
        );
        self.hint = hint;
        self.tail = tail;
        self.revision = Some(revision);
    }

    fn observe_neural(&mut self, revision: u64, screen: &vt100::Screen) {
        let (_, width) = screen.size();
        let rows: Vec<_> = screen.rows(0, width.get()).collect();
        self.hint = Presentation {
            lifecycle_hint: Some(screen_mlp::predict(&rows)),
            composer: composer::predict(screen),
            ..Presentation::default()
        };
        self.revision = Some(revision);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture_predict(
        profile: &str,
        rows: &[String],
        caret: Option<(usize, usize)>,
        previous: &[String],
        alternate: bool,
        native: bool,
    ) -> (Presentation, Vec<String>) {
        predict(profile, rows, caret, previous, alternate, native, true)
    }
    fn screen(
        rows: &[&str],
        mut cursor: Option<(usize, usize)>,
        profile: &str,
        alternate: bool,
    ) -> Hint {
        let mut rows = rows.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        normalize(profile, &mut rows, &mut cursor, alternate);
        fixture_predict(profile, &rows, cursor, &[], alternate, false)
            .0
            .fixture_hint()
    }
    #[test]
    fn frozen_weights_and_composer_evidence() {
        assert!(weights().is_some());
        assert_eq!(
            screen(
                &["› Ask Codex to do anything", "context"],
                Some((0, 2)),
                "agent:codex",
                true
            ),
            Hint::Quiet
        );
        assert_ne!(
            screen(
                &["› an unsent draft", "context"],
                Some((0, 5)),
                "agent:codex",
                true
            ),
            Hint::Quiet
        );
        assert_ne!(
            screen(
                &["› Ask Codex to do anything", "context"],
                Some((1, 2)),
                "agent:codex",
                true
            ),
            Hint::Quiet
        );
    }
    #[test]
    fn shared_weights_see_opencode_frame_but_not_lookalike() {
        let rows = [
            "   ┃",
            "   ┃  Ask anything… example",
            "   ┃",
            "   ┃  Build",
            "   ╹▀▀▀▀▀▀",
        ];
        assert_eq!(
            screen(&rows, Some((1, 6)), "agent:opencode", true),
            Hint::Quiet
        );
        assert_ne!(
            screen(&rows, Some((1, 12)), "agent:opencode", true),
            Hint::Quiet
        );
        assert_ne!(
            screen(&rows, Some((1, 6)), "agent:opencode", false),
            Hint::Quiet
        );
    }
    #[test]
    fn native_question_and_approval_beat_cancel_footer_but_not_for_stale_or_partial_frames() {
        let agy = [
            "Question",
            "Question 1/1: 想先试哪一个？",
            "> 1. (Recommended) 速览当前项目",
            "2. 跑一次体检",
            "5. Write-in...",
            "↑/↓ Navigate · enter Select · esc Skip",
            "esc to cancel",
            "auto · Gemini",
        ];
        let codex = [
            "Would you like to run the following command?",
            "$ printf FIXTURE",
            "› 1. Yes, proceed (y)",
            "2. No, and tell Codex what to do differently (esc)",
            "Press enter to confirm or esc to cancel",
        ];
        assert_eq!(screen(&agy, None, "agent:agy", true), Hint::Waiting);
        assert_eq!(screen(&codex, None, "agent:codex", true), Hint::Waiting);
        assert_ne!(screen(&agy[2..], None, "agent:agy", true), Hint::Waiting);
        assert_ne!(
            screen(&codex[1..], None, "agent:codex", true),
            Hint::Waiting
        );
        let mut closed = agy.to_vec();
        closed.push("> a new draft");
        assert_ne!(
            screen(&closed, Some((8, 8)), "agent:agy", true),
            Hint::Waiting
        );
        let mut closed = codex.to_vec();
        closed.push("› Ask Codex to do anything");
        assert_ne!(
            screen(&closed, Some((5, 2)), "agent:codex", true),
            Hint::Waiting
        );
    }

    #[test]
    fn native_drafts_are_distinct_from_idle_history_and_waiting() {
        let agy = [
            "> earlier submitted question",
            "Agy response",
            "──────────────────────────────────",
            "> 测试未发送",
            "  中文续行",
            "──────────────────────────────────",
            "auto · Gemini",
        ];
        for caret in [Some((3, 10)), Some((4, 8))] {
            assert_eq!(screen(&agy, caret, "agent:agy", false), Hint::Draft);
        }
        assert_ne!(screen(&agy, Some((0, 10)), "agent:agy", false), Hint::Draft);
        assert_ne!(screen(&agy, None, "agent:agy", false), Hint::Draft);
        let empty = [
            "──────────────────────────────────",
            ">",
            "──────────────────────────────────",
            "? for shortcuts",
        ];
        assert_ne!(
            screen(&empty, Some((1, 2)), "agent:agy", false),
            Hint::Draft
        );
        let codex = ["› a new draft", "← for agents · ? for shortcuts"];
        assert_eq!(
            screen(&codex, Some((0, 6)), "agent:codex", true),
            Hint::Draft
        );
        let running = [
            "• Working (2s • esc to interrupt)",
            "› a queued draft",
            "← for agents · ? for shortcuts",
        ];
        assert_eq!(
            screen(&running, Some((1, 6)), "agent:codex", true),
            Hint::Running
        );
        let past = [
            "› a historical prompt",
            "a response",
            "› Ask Codex to do anything",
            "← for agents · ? for shortcuts",
        ];
        assert_ne!(
            screen(&past, Some((2, 2)), "agent:codex", true),
            Hint::Draft
        );
    }

    #[test]
    fn native_drafts_can_hide_the_shortcuts_footer() {
        let agy = [
            "──────────────────────────────────",
            "> Draft",
            "──────────────────────────────────",
            "",
        ];
        let codex = ["prior response", "› Draft", ""];
        assert_eq!(screen(&agy, Some((1, 7)), "agent:agy", false), Hint::Draft);
        assert_eq!(
            screen(&codex, Some((1, 7)), "agent:codex", true),
            Hint::Draft
        );
        assert_ne!(
            screen(&codex, Some((1, 7)), "agent:codex", false),
            Hint::Draft
        );
    }

    #[test]
    fn codex_approval_does_not_depend_on_the_selected_answer() {
        let options = [
            "Would you like to run the following command?",
            "  1. Yes, proceed (y)",
            "› 2. Yes, and don't ask again (p)",
            "  3. No (esc)",
            "Press enter to confirm or esc to cancel",
        ];
        assert_eq!(screen(&options, None, "agent:codex", true), Hint::Waiting);
        let mut no = options;
        no[2] = "  2. Yes, and don't ask again (p)";
        no[3] = "› 3. No (esc)";
        assert_eq!(screen(&no, None, "agent:codex", true), Hint::Waiting);
        no[3] = options[3];
        assert!(!native_wait("agent:codex", &no.map(str::to_owned), None));
    }

    #[test]
    fn droid_ask_user_is_waiting_without_a_composer_or_caret() {
        let panel: Vec<String> = [
            "Hooks Notification → elicitation_dialog",
            "Ask User",
            "",
            "1. 审查当前改动",
            "   查看未提交的改动，找出 bug 和问题",
            "2. 跑测试和检查",
            "   运行 cargo test --workspace、git diff --check 和格式检查",
            "3. 解释代码",
            "   梳理项目结构或某个模块的实现",
            "4. 实现功能/修 bug",
            "   告诉我具体需求，我来改代码",
            "",
            "Enter choose · Space/1-4 · Esc stop Droid",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect();

        assert!(native_wait("agent:droid", &panel, None));
        assert_eq!(
            screen_signal("agent:droid", &panel.join("\n"), None),
            Some(super::super::agent_awareness::Status::Blocked)
        );

        let mut incomplete = panel.clone();
        incomplete.retain(|row| {
            !row.starts_with("2.") && !row.starts_with("3.") && !row.starts_with("4.")
        });
        assert!(!native_wait("agent:droid", &incomplete, None));

        let mut stale = panel.clone();
        stale.extend([
            "› Ask anything…".to_owned(),
            "ctrl+p commands".to_owned(),
            "model status".to_owned(),
        ]);
        assert!(!native_wait("agent:droid", &stale, None));

        let mut no_footer = panel;
        no_footer.pop();
        assert!(!native_wait("agent:droid", &no_footer, None));
    }

    #[test]
    fn opencode_empty_box_after_reply_and_unsent_draft_are_distinct() {
        let blank = ["┃", "┃  ", "┃", "┃  Build", "╹▀▀▀▀▀▀▀▀▀", "ctrl+p commands"];
        let mut draft = blank;
        draft[1] = "┃  unsent text";
        assert_eq!(
            screen(&blank, Some((1, 3)), "agent:opencode", true),
            Hint::Quiet
        );
        assert_eq!(
            screen(&draft, Some((1, 14)), "agent:opencode", true),
            Hint::Draft
        );
        assert_ne!(
            screen(&draft, Some((1, 14)), "agent:opencode", false),
            Hint::Draft
        );
        assert_ne!(screen(&draft, None, "agent:opencode", true), Hint::Draft);
    }

    #[test]
    fn opencode_can_report_waiting_or_running_without_an_editable_box() {
        let dialog = [
            "┃ △ Permission required",
            "┃ $ printf FIXTURE",
            "┃ Allow once   Always allow   Reject",
            "┃ ⇆ select  enter confirm",
            "┃",
        ];
        assert_eq!(screen(&dialog, None, "agent:opencode", true), Hint::Waiting);
        assert_ne!(
            screen(&dialog[..2], None, "agent:opencode", true),
            Hint::Waiting
        );
        let mut history = dialog.to_vec();
        history.push("› Ask anything…");
        history.push("ctrl+p commands");
        assert_ne!(
            screen(&history, Some((5, 2)), "agent:opencode", true),
            Hint::Waiting
        );
        assert_eq!(
            screen(
                &["⬝⬝■■ esc interrupt   shift+tab agents  ctrl+p commands"],
                None,
                "agent:opencode",
                true
            ),
            Hint::Running
        );
        assert_ne!(
            screen(
                &["I told you to use esc interrupt, ctrl+p commands"],
                None,
                "agent:opencode",
                true
            ),
            Hint::Running
        );
        assert_ne!(
            screen(&["› Ask anything…"], None, "agent:opencode", true),
            Hint::Quiet
        );
    }

    #[test]
    fn rounded_composer_transfers_without_learning_the_agent_name() {
        let blank = [
            "previous output",
            "╭──────────────╮",
            "│ ❯            │",
            "╰──────────────╯",
            "",
            "model",
        ];
        let mut draft = blank;
        draft[2] = "│ ❯ test       │";
        assert_eq!(
            screen(&blank, Some((2, 4)), "agent:grok", true),
            Hint::Quiet
        );
        assert_eq!(
            screen(&draft, Some((2, 8)), "agent:grok", true),
            Hint::Draft
        );
        assert_eq!(
            screen(&draft, Some((2, 8)), "agent:previously-unseen", true),
            Hint::Draft
        );
        assert_ne!(
            screen(&draft, Some((2, 4)), "agent:grok", true),
            Hint::Draft
        );
        assert_ne!(
            screen(&draft, Some((2, 8)), "agent:grok", false),
            Hint::Draft
        );
        assert_ne!(screen(&draft, None, "agent:grok", true), Hint::Draft);
        let mut broken = draft;
        broken[3] = "Previous printed output";
        assert_ne!(
            screen(&broken, Some((2, 8)), "agent:grok", true),
            Hint::Draft
        );
    }

    #[test]
    fn grok_live_stop_footer_beats_the_visible_empty_composer() {
        let active = [
            "Earlier output",
            "⠋ Waiting for response… 0.7s                      0.7s ↓21.9k [stop]",
            "╭──────────────╮",
            "│ ❯            │",
            "╰──────────────╯",
            "",
            "Ctrl+x: shortcuts",
        ];
        assert_eq!(
            screen(&active, Some((3, 4)), "agent:grok", true),
            Hint::Running
        );
        assert_eq!(screen(&active, None, "agent:grok", true), Hint::Running);
        let mut finished = active;
        finished[1] = "Worked for 5.1s";
        assert_eq!(
            screen(&finished, Some((3, 4)), "agent:grok", true),
            Hint::Quiet
        );
        finished[1] = "Earlier I saw Waiting for response… 0.7s [stop]";
        assert_ne!(
            screen(&finished, Some((3, 4)), "agent:grok", true),
            Hint::Running
        );
        finished[1] = "Thinking… 2.8s";
        assert_ne!(
            screen(&finished, Some((3, 4)), "agent:grok", true),
            Hint::Running
        );
    }

    #[test]
    fn native_phase_suppresses_screen_guess_without_hiding_draft() {
        let lines = [
            "• Working (2s • esc to interrupt)",
            "› an unsent draft",
            "← for agents · ? for shortcuts",
        ]
        .map(str::to_owned);
        let (fallback, _) = fixture_predict("agent:codex", &lines, Some((1, 8)), &[], true, false);
        assert_eq!(fallback.label().as_deref(), Some("Screen Run · Draft"));
        let (native, _) = fixture_predict("agent:codex", &lines, Some((1, 8)), &[], true, true);
        assert_eq!(native.label().as_deref(), Some("Draft"));
        let (native, _) = fixture_predict("agent:codex", &lines, None, &[], true, true);
        assert_eq!(native.label(), None);
        let empty = [
            "› Ask Codex to do anything",
            "← for agents · ? for shortcuts",
        ]
        .map(str::to_owned);
        let (present, _) = fixture_predict("agent:codex", &empty, Some((0, 2)), &[], true, false);
        assert_eq!(present.label().as_deref(), Some("Input empty"));
        let (missing, _) = fixture_predict("agent:codex", &empty, None, &[], true, false);
        assert_eq!(missing.label().as_deref(), Some("ML ?"));
    }

    #[test]
    fn editable_weights_are_limited_and_invalid_overrides_keep_the_default() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("weights.json");
        let baseline = parse_weights(BUNDLED.as_bytes()).unwrap();
        let mut edited: serde_json::Value = serde_json::from_str(BUNDLED).unwrap();
        edited["weights"][0][0] = serde_json::json!(4.0);
        std::fs::write(&file, edited.to_string()).unwrap();
        assert_eq!(load_weights(Some(&file)).unwrap().weights[0][0], 4.0);
        edited["weights"][0][0] = serde_json::json!(1600.0);
        std::fs::write(&file, edited.to_string()).unwrap();
        assert_eq!(load_weights(Some(&file)).unwrap().weights, baseline.weights);
        std::fs::write(&file, vec![b' '; MAX_WEIGHTS_FILE as usize + 1]).unwrap();
        assert_eq!(load_weights(Some(&file)).unwrap().weights, baseline.weights);
    }

    #[test]
    fn neural_observation_only_reads_the_screen() {
        use std::num::NonZeroU16;
        let mut parser = vt100::Parser::new(
            NonZeroU16::new(22).unwrap(),
            NonZeroU16::new(90).unwrap(),
            0,
        );
        parser.process(b"\x1b[20;1HWorking... 12s\r\nEsc: stop");
        let before = parser.screen().contents();
        let mut shadow = Shadow::default();
        assert!(!shadow.needs_refresh(42));
        shadow.observe_neural(42, parser.screen());
        assert_eq!(shadow.revision, Some(42));
        assert!(!shadow.needs_refresh(42));
        assert!(shadow.needs_refresh(43));
        assert_eq!(parser.screen().contents(), before);
        let mode = Mode::parse(Some("neural"));
        assert_eq!(mode.label(shadow.hint).as_deref(), Some("ML Run"));
        assert!(!mode.suppresses(true));
        assert_eq!(Mode::Rules.label(shadow.hint), None);
    }

    #[test]
    fn queue_placeholder_and_draft_during_a_turn() {
        let mut parser = vt100::Parser::new(32.try_into().unwrap(), 98.try_into().unwrap(), 0);
        let mut shadow = Shadow::default();
        let edge = "─".repeat(96);
        let queue = "\x1b[7mE\x1b[0;2mnter 引导 · Ctrl+Enter 加入队列\x1b[0m";
        for (phase, content, expected, composer) in [
            (
                "⣠ Streaming...  (Press ESC to stop)",
                queue,
                Hint::Running,
                Composer::Empty,
            ),
            (
                "⠘ Thinking...  (Press ESC to stop)",
                "abc\x1b[7m \x1b[0m",
                Hint::Running,
                Composer::Draft,
            ),
            (
                "⠰ Thinking...  (Press ESC to stop)",
                queue,
                Hint::Running,
                Composer::Empty,
            ),
            (
                "Hello there",
                "\x1b[7m \x1b[0m",
                Hint::Quiet,
                Composer::Empty,
            ),
        ] {
            let frame = format!("\x1b[2J\x1b[?25l\x1b[23;1H {phase}\r\n\r\n Auto (关) · 所有操作需要批准\r\n╭{edge}╮\r\n│ > {content}\x1b[98G│\r\n╰{edge}╯\r\n[⏱ 6秒] ? 查看帮助\r\nuser@host:/work --/-- tokens");
            parser.process(frame.as_bytes());
            shadow.observe_neural(1, parser.screen());
            assert_eq!(shadow.hint.lifecycle_hint, Some(expected), "{phase}");
            assert_eq!(shadow.hint.composer, composer, "{phase}");
            let rows = parser.screen().rows(0, 98).collect::<Vec<_>>();
            assert_eq!(
                shadow.history.observe(&rows, (32, 98, false)),
                expected,
                "{phase}"
            );
        }
    }

    #[test]
    fn finished_reply_with_empty_composer_is_quiet() {
        let fixture = include_str!("../../../scripts/fixtures/open-composer-after-reply.txt");
        let height = u16::try_from(fixture.lines().count()).unwrap();
        let mut parser = vt100::Parser::new(height.try_into().unwrap(), 90.try_into().unwrap(), 0);
        for (i, row) in fixture.lines().enumerate() {
            parser.process(format!("\x1b[{};1H{row}", i + 1).as_bytes());
        }
        parser.process(format!("\x1b[{};4H", height - 5).as_bytes());
        let mut shadow = Shadow::default();
        shadow.observe_neural(1, parser.screen());
        assert_eq!(
            Mode::Neural.label(shadow.hint).as_deref(),
            Some("ML Quiet · Empty")
        );
    }

    #[test]
    fn welcome_screen_with_empty_space_below_composer_is_quiet() {
        let fixture = include_str!("../../../scripts/fixtures/antigravity-welcome.txt");
        for height in [16u16, 31, 52] {
            let mut parser =
                vt100::Parser::new(height.try_into().unwrap(), 124.try_into().unwrap(), 0);
            for (i, row) in fixture.lines().enumerate() {
                parser.process(format!("\x1b[{};1H{row}", i + 1).as_bytes());
            }
            parser.process(b"\x1b[9;3H");
            let mut shadow = Shadow::default();
            shadow.observe_neural(1, parser.screen());
            assert_eq!(
                Mode::Neural.label(shadow.hint).as_deref(),
                Some("ML Quiet · Empty"),
                "{height} rows"
            );
            parser.process("检查状态".as_bytes());
            shadow.observe_neural(2, parser.screen());
            assert_eq!(
                Mode::Neural.label(shadow.hint).as_deref(),
                Some("ML Quiet · Draft"),
                "{height} rows"
            );
        }
    }

    #[test]
    fn command_completion_preserves_draft_and_turn_activity() {
        let menu = "── Configs ──\r\n/account                      Open Factory account in your browser\r\n/billing                      Open Factory billing in your browser\r\n/cd                           Change the current session working directory\r\n/cwd                          Change the current session working directory\r\n/droids                       Manage custom Droids (subagents)";
        for (activity, expected) in [
            ("", "ML Quiet · Draft"),
            ("Working... Esc to stop\r\n", "ML Run · Draft"),
        ] {
            let mut parser = vt100::Parser::new(25.try_into().unwrap(), 130.try_into().unwrap(), 0);
            let border = "─".repeat(128);
            let frame = format!(
                "你好！有什么需要我帮忙的，直接说就行。\r\n\r\nHooks Stop\r\n\
                 └─ /tmp/example hook (5s timeout) : Exit code 0\r\n\
                 └─ local service version=0.5.0\r\n\r\n{activity}\
                 {:112}Sonnet 5.5 (High)\r\n╭{border}╮\r\n{:129}│\r\n╰{border}╯\r\n{menu}",
                " Auto (High) · allow all commands", "│ > /"
            );
            parser.process(frame.as_bytes());
            parser.process(b"\x1b[7A\x1b[6G");
            let mut shadow = Shadow::default();
            shadow.observe_neural(1, parser.screen());
            assert_eq!(Mode::Neural.label(shadow.hint).as_deref(), Some(expected));
        }
    }

    #[test]
    fn rewind_shortcut_does_not_obscure_turn_activity() {
        let fixture = include_str!("../../../scripts/fixtures/antigravity-after-reply.txt");
        for (control, expected) in [
            ("", "ML Quiet · Empty"),
            ("⠴ Working… Ctrl+C to cancel", "ML Run · Empty"),
            ("↑↓ select enter submit esc dismiss", "ML Wait · Empty"),
        ] {
            let mut parser = vt100::Parser::new(31.try_into().unwrap(), 130.try_into().unwrap(), 0);
            for (i, row) in fixture.lines().enumerate() {
                parser.process(format!("\x1b[{};1H{row}", i + 1).as_bytes());
            }
            parser.process(format!("\x1b[11;1H{control}\x1b[13;3H").as_bytes());
            let mut shadow = Shadow::default();
            shadow.observe_neural(1, parser.screen());
            assert_eq!(Mode::Neural.label(shadow.hint).as_deref(), Some(expected));
        }
    }

    #[test]
    fn neural_draft_does_not_replace_running() {
        let mut parser = vt100::Parser::new(22.try_into().unwrap(), 90.try_into().unwrap(), 0);
        parser.process("\x1b[19;1HWorking... 12s\r\nEsc: stop\r\n┃  ".as_bytes());
        let mut shadow = Shadow::default();
        shadow.observe_neural(1, parser.screen());
        assert_eq!(shadow.hint.composer, Composer::Empty);
        parser.process("修改文件".as_bytes());
        shadow.observe_neural(2, parser.screen());
        for mode in [Mode::Neural, Mode::Temporal, Mode::Sequence] {
            assert_eq!(mode.label(shadow.hint).as_deref(), Some("ML Run · Draft"));
        }
        parser.process(b"\x1b[?25l");
        shadow.observe_neural(3, parser.screen());
        assert_eq!(shadow.hint.composer, Composer::Unknown);
        assert_eq!(shadow.hint.lifecycle_hint, Some(Hint::Running));
    }

    #[test]
    fn compare_displays_independent_visual_verdict_even_with_native_state() {
        let open = [
            "⠋ Waiting for response… 0.7s                      0.7s ↓21.9k [stop]",
            "╭──────────────╮",
            "│ ❯            │",
            "╰──────────────╯",
        ]
        .map(str::to_owned);
        let sample = |mode: Mode| {
            mode.label(
                fixture_predict(
                    "agent:grok",
                    &open,
                    Some((2, 4)),
                    &[],
                    true,
                    mode.suppresses(true),
                )
                .0,
            )
        };
        assert_eq!(Mode::parse(Some("1")), Mode::Rules);
        assert_eq!(Mode::parse(Some("compare")), Mode::Compare);
        assert_eq!(Mode::parse(None), Mode::Rules);
        assert_eq!(Mode::parse(Some("off")), Mode::Off);
        assert_eq!(sample(Mode::Off), None);
        assert_eq!(sample(Mode::Rules).as_deref(), Some("Input empty"));
        assert_eq!(sample(Mode::Compare).as_deref(), Some("Screen Run"));
        let empty = open[1..].to_vec();
        let fallback = fixture_predict("agent:grok", &empty, Some((1, 4)), &[], true, false).0;
        assert_eq!(
            Mode::Compare.label(fallback).as_deref(),
            Some("Screen ? · Empty")
        );
    }

    #[test]
    fn native_fixture_replay() {
        let Some(path) = std::env::var_os("FORGE_SHADOW_FIXTURE_FRAMES") else {
            return;
        };
        let report: Vec<serde_json::Value> =
            serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        assert!(!report.is_empty());
        for v in report {
            let profile = v["profile"].as_str().unwrap();
            let label = v["label"].as_str().unwrap();
            let frame = &v["frame"];
            let rows = frame["lines"]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| r.as_str().unwrap())
                .collect::<Vec<_>>();
            let terminal = &frame["terminal"];
            let caret = terminal["cursor_hidden"]
                .as_bool()
                .filter(|hidden| !*hidden)
                .and_then(|_| {
                    Some((
                        terminal["cursor"][0].as_u64()? as usize,
                        terminal["cursor"][1].as_u64()? as usize,
                    ))
                });
            let alternate = terminal["alternate_screen"].as_bool().unwrap_or(false);
            let hint = screen(&rows, caret, profile, alternate);
            eprintln!("{profile} {label}: {hint:?}");
            match label {
                "approval" | "question" => assert_eq!(hint, Hint::Waiting),
                "working" => assert_eq!(hint, Hint::Running),
                "idle" => assert_eq!(hint, Hint::Quiet),
                "draft" => assert_eq!(hint, Hint::Draft),
                _ => assert_ne!(hint, Hint::Waiting),
            }
        }
    }
}
