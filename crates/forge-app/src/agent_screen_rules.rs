//! Deterministic evidence for the live terminal status badge.
//! These rules never authorize input, tool execution, or Group wake.
use regex::Regex;
use std::sync::OnceLock;

fn ready_composer(text: &str) -> bool {
    static READY: OnceLock<Regex> = OnceLock::new();
    READY
        .get_or_init(|| Regex::new(r"(?i)\b(?:ask codex to do anything|type a message|ask anything|send a message)\b|输入消息|输入你的问题").expect("known composer readiness pattern"))
        .is_match(text)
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
// Check a complete, current interaction panel before interpreting ambiguous footers.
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
        || bounded[f + 1..].iter().any(|r| ready_composer(r.trim()))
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
