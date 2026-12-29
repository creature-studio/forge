//! Advisory Agent lifecycle detection. No input routing or PTY ownership.
use regex::Regex;
use serde::Deserialize;
use std::{collections::HashMap, sync::OnceLock};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Status {
    #[default]
    Unknown,
    Working,
    Blocked,
    Idle,
    Done,
    Failed,
    Exited,
}

impl Status {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Unknown => "Unknown",
            Self::Working => "Working",
            Self::Blocked => "Waiting",
            Self::Idle => "Idle",
            Self::Done => "Done",
            Self::Failed => "Failed",
            Self::Exited => "Exited",
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RuleSpec {
    id: String,
    state: Status,
    all: Vec<String>,
}
struct Rule {
    id: String,
    state: Status,
    all: Vec<Regex>,
}
type Specs = HashMap<String, Vec<RuleSpec>>;
type Rules = HashMap<String, Vec<Rule>>;

fn compile(specs: Specs) -> Result<Rules, String> {
    specs
        .into_iter()
        .map(|(profile, specs)| {
            let rules = specs
                .into_iter()
                .map(|spec| {
                    if !matches!(spec.state, Status::Working | Status::Blocked | Status::Idle)
                        || spec.all.is_empty()
                        || spec.id.is_empty()
                    {
                        return Err(format!("invalid agent rule: {}", spec.id));
                    }
                    let all = spec
                        .all
                        .into_iter()
                        .map(|s| Regex::new(&s).map_err(|e| e.to_string()))
                        .collect::<Result<Vec<_>, _>>()?;
                    Ok(Rule {
                        id: spec.id,
                        state: spec.state,
                        all,
                    })
                })
                .collect::<Result<Vec<_>, String>>()?;
            Ok((profile, rules))
        })
        .collect()
}
fn rules() -> &'static Rules {
    static RULES: OnceLock<Rules> = OnceLock::new();
    RULES.get_or_init(|| {
        let mut rules = compile(
            serde_json::from_str(include_str!("agent_detection.json"))
                .expect("bundled detection JSON"),
        )
        .expect("bundled detection rules");
        // An optional local override replaces only the named profile's rules.
        // Load once per process; no filesystem work on subsequent PTY events.
        if let Some(path) = forge_config::user_directory().map(|p| p.join("agent-detection.json")) {
            if let Ok(meta) = path.metadata() {
                let custom = if meta.len() <= 256 * 1024 {
                    std::fs::read_to_string(&path)
                        .map_err(|e| e.to_string())
                        .and_then(|s| serde_json::from_str(&s).map_err(|e| e.to_string()))
                        .and_then(compile)
                } else {
                    Err("manifest exceeds 256 KiB".to_owned())
                };
                match custom {
                    Ok(custom) => rules.extend(custom),
                    Err(error) => {
                        tracing::warn!(%error, "Ignoring invalid agent detection override")
                    }
                }
            }
        }
        rules
    })
}

pub(super) fn supports(profile: &str) -> bool {
    profile == "agent:grok" || rules().contains_key(profile)
}
fn detect<'a>(rules: &'a Rules, profile: &str, screen: &str) -> (Status, Option<&'a str>) {
    rules
        .get(profile)
        .and_then(|rules| {
            rules
                .iter()
                .filter(|r| r.all.iter().all(|pattern| pattern.is_match(screen)))
                .min_by_key(|r| match r.state {
                    Status::Blocked => 0,
                    Status::Working => 1,
                    _ => 2,
                })
        })
        .map_or((Status::Unknown, None), |r| (r.state, Some(r.id.as_str())))
}

// Reuse a screen decision only when sampled rows, width and caret match.
// A moved caret can distinguish a new composer from a stale choice panel.
type Detection = (Status, Option<&'static str>);

/// Require a known, empty single-line composer at the live caret. An idle
/// sidebar badge or a statistical prediction alone never permits input.
pub fn wake_prompt(profile: &str, rows: &[String], caret: (usize, usize), alternate: bool) -> bool {
    prompt_state(profile, rows, Some(caret), alternate) == PromptState::Ready
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptState {
    Waiting,
    Blocked,
    Failed,
    Ready,
}

/// A dialog can hide the cursor. Only a visible, empty composer can be ready.
pub fn prompt_state(
    profile: &str,
    rows: &[String],
    caret: Option<(usize, usize)>,
    alternate: bool,
) -> PromptState {
    let text = rows.join("\n");
    match detect_frame(profile, &text, caret).0 {
        Status::Blocked => return PromptState::Blocked,
        Status::Failed | Status::Exited => return PromptState::Failed,
        Status::Working => return PromptState::Waiting,
        _ => {}
    }
    if !text.to_ascii_lowercase().contains("esc to interrupt")
        && caret.is_some_and(|position| empty_composer(profile, rows, position, alternate))
    {
        PromptState::Ready
    } else {
        PromptState::Waiting
    }
}

/// Positive, Group-only proof for the real boxed Grok input. This is not
/// lifecycle detection and does not authorize other input paths.
pub fn grok_group_wake_prompt(rows: &[String], caret: (usize, usize), alternate: bool) -> bool {
    let (r, col) = caret;
    if !alternate || r == 0 || r + 1 >= rows.len() || rows.len() - r > 10 {
        return false;
    }
    let top = rows[r - 1].trim_end();
    let left = top.chars().take_while(|c| *c == ' ').count();
    // Grok 1.0.116 may render this single keyboard hint below a blank
    // separator. Accept the exact captured layout only, not arbitrary
    // nonempty content below the composer (menus and approval panels).
    let tail = &rows[r + 2..];
    let shortcuts = matches!(tail, [blank, hint]
        if blank.trim().is_empty()
            && hint.trim_end().strip_prefix(&" ".repeat(left)) == Some("Ctrl+.:shortcuts"));
    if !shortcuts && tail.iter().any(|line| !line.trim().is_empty()) {
        return false;
    }
    if col != left + 4 {
        return false;
    }
    let width = top.chars().count();
    let middle = rows[r].trim_end();
    let bottom = rows[r + 1].trim_end();
    if middle.chars().count() != width || bottom.chars().count() != width {
        return false;
    }
    let margin = " ".repeat(left);
    let Some(top) = top
        .strip_prefix(&margin)
        .and_then(|s| s.strip_prefix('╭'))
        .and_then(|s| s.strip_suffix('╮'))
    else {
        return false;
    };
    if top.chars().count() < 24 || !top.chars().all(|c| c == '─') {
        return false;
    }
    let Some(body) = middle
        .strip_prefix(&margin)
        .and_then(|s| s.strip_prefix("│ ❯ "))
        .and_then(|s| s.strip_suffix('│'))
    else {
        return false;
    };
    if !body.chars().all(|c| c == ' ') {
        return false;
    }
    let Some(footer) = bottom
        .strip_prefix(&margin)
        .and_then(|s| s.strip_prefix('╰'))
        .and_then(|s| s.strip_suffix('╯'))
    else {
        return false;
    };
    static FOOTER: OnceLock<Regex> = OnceLock::new();
    // Grok Build 1.0.116 also paints the Spark model as "grok-4.7 (Spark)".
    // Keep the remaining box, caret, empty input and interaction guards unchanged.
    if !FOOTER.get_or_init(|| Regex::new(r"^─{20,} (?:Grok [0-9]+(?:\.[0-9]+)+(?: \([a-z]+\))?|grok-[0-9]+(?:\.[0-9]+)+ \(Spark\)) · (?:always-approve|default|acceptEdits|auto|dontAsk|bypassPermissions|plan) ─+$").expect("Grok Group composer footer")).is_match(footer) {
        return false;
    }

    // Reuse the same existing Grok status detection; visible empty input
    // survives some running turns. Also refuse active menu/approval cues in
    // the nearby panel, even if its empty composer remains painted.
    let text = rows.join("\n");
    if matches!(
        detect_frame("agent:grok", &text, Some(caret)).0,
        Status::Working | Status::Blocked | Status::Failed | Status::Exited
    ) || text.to_ascii_lowercase().contains("esc to interrupt")
    {
        return false;
    }
    static INTERACTION: OnceLock<Regex> = OnceLock::new();
    let interaction = INTERACTION.get_or_init(|| Regex::new(r"(?i)\b(?:permission (?:required|request)|approval (?:required|request)|requires? approval|allow once|always allow|approve this|trust this|confirm (?:this|execution)|select a model|choose a model|enter (?:to )?(?:select|confirm)|esc (?:to )?cancel)\b|\[\s*stop\s*\]").expect("Grok active interaction exclusion"));
    !rows[r.saturating_sub(10)..r - 1]
        .iter()
        .any(|line| interaction.is_match(line))
}

fn empty_composer(profile: &str, rows: &[String], caret: (usize, usize), alternate: bool) -> bool {
    let (r, col) = caret;
    if r == 0 || r >= rows.len() || rows.len() - r > 10 {
        return false;
    }
    let line = rows[r].trim_start();
    let indent = rows[r].len() - line.len();
    let rest: Vec<_> = rows[r + 1..]
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    let rule = |s: &str| s.trim().len() >= 24 && s.trim().chars().all(|c| c == '─');
    let prev = rows[r - 1].trim();
    match (profile, rest.as_slice()) {
        ("agent:agy", [bottom, footer, ..]) => {
            rule(prev)
                && rule(bottom)
                && line.trim_end() == ">"
                && col == indent + 2
                && (footer.contains("? for shortcuts") || footer.contains("Gemini"))
        }
        ("agent:opencode", [border, mode, base, tail @ ..]) => {
            alternate
                && prev == "┃"
                && line.trim_end() == "┃"
                && col == indent + 3
                && *border == "┃"
                && mode.starts_with('┃')
                && base.starts_with('╹')
                && tail.iter().any(|l| l.contains("ctrl+p commands"))
        }
        ("agent:codex", [footer, ..]) => {
            col == indent + 2
                && matches!(
                    line.trim_end(),
                    "›" | "› Ask anything" | "› Ask Codex to do anything"
                )
                && (footer.contains("? for shortcuts") || codex_context_left(footer))
        }
        ("agent:claude", [bottom, footer, ..]) => {
            col == indent + 2
                && line.trim_end() == "❯"
                && rule(prev)
                && rule(bottom)
                && footer.contains("? for shortcuts")
        }
        _ => false,
    }
}

fn codex_context_left(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    if lower.contains("context left") {
        return true;
    }
    // Two-line Codex footer: "... · Context 85% left · ~/path · ..."
    lower.split("context ").skip(1).any(|after| {
        let digits = after.bytes().take_while(|b| b.is_ascii_digit()).count();
        digits > 0 && after[digits..].starts_with("% left")
    })
}

fn detect_frame(profile: &str, screen: &str, caret: Option<(usize, usize)>) -> Detection {
    let builtin = super::agent_screen_rules::screen_signal(profile, screen, caret);
    if builtin == Some(Status::Blocked) {
        return (Status::Blocked, Some("active_interaction_panel"));
    }
    let mut configured = detect(rules(), profile, screen);
    // These built-in text-only patterns alone cannot tell an active panel
    // from a leftover panel above the current composer. Use its bounded
    // active-panel recognizer instead. Login and custom rules stay intact.
    if matches!(
        (profile, configured.1),
        ("agent:codex", Some("approval" | "folder_trust"))
            | ("agent:opencode", Some("permission_panel"))
    ) {
        configured = (Status::Unknown, None);
    }
    if configured.0 == Status::Blocked {
        return configured;
    }
    if builtin == Some(Status::Working) {
        return (Status::Working, Some("active_running_control"));
    }
    configured
}

struct ScreenCache {
    profile: String,
    width: u16,
    stamps: Vec<u64>,
    caret: Option<(usize, usize)>,
    grok_alternate: bool,
    detection: Detection,
}

pub(super) enum ScreenEvidence {
    Cached(Detection),
    Changed {
        width: u16,
        stamps: Vec<u64>,
        caret: Option<(usize, usize)>,
        grok_alternate: bool,
        text: String,
    },
}

fn sample_start(profile: &str, screen: &vt100::Screen) -> usize {
    if matches!(profile, "agent:agy" | "agent:droid") {
        // Sign-in status can be above the bottom sample window.
        0
    } else {
        let bottom = usize::from(screen.size().0.get().saturating_sub(24));
        let cursor = usize::from(screen.cursor_position().0);
        bottom.min(cursor.saturating_sub(16))
    }
}

fn screen_text(screen: &vt100::Screen, start: usize, width: u16) -> String {
    // Preserve the detector's exact old row-separator and blank-row semantics.
    screen
        .rows(0, width)
        .skip(start)
        .collect::<Vec<_>>()
        .join("\n")
}

/// Per-session state, deliberately independent of sidebar acknowledgement.
/// Unknown never means Idle. Done only follows an observed Working turn.
#[derive(Default)]
pub(super) struct Observation {
    revision: Option<u64>,
    status: Status,
    saw_work: bool,
    after_screen_wait: bool,
    native: Option<forge_runtime::program_status::ProgramStatus>,
    last_sample: Option<std::time::Instant>,
    status_since: Option<std::time::Instant>,
    inferred: bool,
    screen_cache: Option<ScreenCache>,
}
impl Observation {
    fn record_sample(&mut self, revision: u64) {
        if self.revision != Some(revision) {
            self.last_sample = Some(std::time::Instant::now());
        }
    }
    fn record_transition(&mut self, previous: Status) {
        if previous != self.status || self.status_since.is_none() {
            self.status_since = Some(std::time::Instant::now());
        }
    }
    pub(super) fn details(
        &self,
    ) -> (
        &'static str,
        Option<std::time::Duration>,
        Option<std::time::Duration>,
    ) {
        (
            if self.native.is_some() {
                "Native OSC"
            } else if self.inferred {
                "Screen inference"
            } else {
                "Unknown"
            },
            self.status_since.map(|t| t.elapsed()),
            self.last_sample.map(|t| t.elapsed()),
        )
    }
    pub(super) fn needs_sample(&self, revision: u64) -> bool {
        self.revision != Some(revision)
    }

    /// Native root reports take precedence over screen rules, including
    /// completion without a sampled Working frame. Duplicate reports do not
    /// re-raise an acknowledged Done badge.
    pub(super) fn sample_native(
        &mut self,
        report: forge_runtime::program_status::ProgramStatus,
        revision: u64,
        visible: bool,
    ) -> bool {
        use forge_runtime::program_status::Phase;
        self.record_sample(revision);
        let previous = self.status;
        if let Some(phase) = report.phase {
            self.revision = Some(revision);
            if self.native != Some(report) {
                self.native = Some(report);
                self.saw_work = phase == Phase::Working;
                self.after_screen_wait = phase == Phase::Blocked;
                self.status = match phase {
                    Phase::Idle if self.status == Status::Done && !visible => Status::Done,
                    Phase::Idle => Status::Idle,
                    Phase::Working => Status::Working,
                    Phase::Blocked => Status::Blocked,
                    Phase::Done if visible => Status::Idle,
                    Phase::Done => Status::Done,
                    Phase::Error => Status::Failed,
                };
            }
            self.inferred = false;
            self.record_transition(previous);
            true
        } else {
            if self.native.take().is_some() {
                self.status = Status::Unknown;
                self.saw_work = false;
            }
            false
        }
    }

    /// Called while holding the parser lock. No text allocation or regex on
    /// unchanged detection rows; the regex itself runs after releasing the lock.
    pub(super) fn screen_evidence(&self, profile: &str, screen: &vt100::Screen) -> ScreenEvidence {
        let start = sample_start(profile, screen);
        let width = screen.size().1.get();
        let stamps = || screen.visible_rows().skip(start).map(|row| row.stamp());
        // Existing display detectors only need the caret row. Grok's
        // positive empty-composer evidence also needs the actual column and
        // alternate-screen mode, including on cache hits.
        let grok = profile == "agent:grok";
        let grok_alternate = grok && screen.alternate_screen();
        let caret = if screen.hide_cursor() {
            None
        } else {
            let (row, col) = screen.cursor_position();
            (row as usize)
                .checked_sub(start)
                .map(|row| (row, if grok { col as usize } else { 0 }))
        };
        if let Some(cache) = &self.screen_cache {
            if cache.profile == profile
                && cache.width == width
                && cache.caret == caret
                && cache.grok_alternate == grok_alternate
                && stamps().eq(cache.stamps.iter().copied())
            {
                return ScreenEvidence::Cached(cache.detection);
            }
        }
        ScreenEvidence::Changed {
            width,
            stamps: stamps().collect(),
            caret,
            grok_alternate,
            text: screen_text(screen, start, width),
        }
    }

    pub(super) fn sample_screen(
        &mut self,
        profile: &str,
        revision: u64,
        evidence: ScreenEvidence,
        visible: bool,
    ) {
        let detection = match evidence {
            ScreenEvidence::Cached(detection) => detection,
            ScreenEvidence::Changed {
                width,
                stamps,
                caret,
                grok_alternate,
                text,
            } => {
                let mut detection = detect_frame(profile, &text, caret);
                // Native OSC was checked by the terminal owner before this
                // fallback. Do not reinterpret existing busy/blocked/error
                // evidence; only fill Grok's Unknown with an advisory Idle.
                if profile == "agent:grok" && detection.0 == Status::Unknown && grok_alternate {
                    if let Some(caret) = caret {
                        let rows: Vec<String> = text.split('\n').map(str::to_owned).collect();
                        if grok_group_wake_prompt(&rows, caret, grok_alternate) {
                            detection = (Status::Idle, Some("grok_empty_composer"));
                        }
                    }
                }
                self.screen_cache = Some(ScreenCache {
                    profile: profile.to_owned(),
                    width,
                    stamps,
                    caret,
                    grok_alternate,
                    detection,
                });
                detection
            }
        };
        self.sample_detected(profile, revision, detection, visible);
    }

    pub(super) fn sample(&mut self, profile: &str, revision: u64, screen: &str, visible: bool) {
        self.screen_cache = None;
        self.sample_detected(profile, revision, detect(rules(), profile, screen), visible);
    }

    fn sample_detected(
        &mut self,
        profile: &str,
        revision: u64,
        (phase, rule): Detection,
        visible: bool,
    ) {
        self.record_sample(revision);
        let previous = self.status;
        self.observe(revision, phase, visible);
        if rule.is_some() {
            self.inferred = true;
        } else if self.status != Status::Done {
            self.inferred = false;
        }
        self.record_transition(previous);
        if self.status != previous {
            tracing::trace!(profile, ?previous, status = ?self.status, rule = rule.unwrap_or("none"),
                "agent state changed");
        }
    }
    fn observe(&mut self, revision: u64, phase: Status, visible: bool) {
        self.revision = Some(revision);
        match phase {
            Status::Working => {
                self.after_screen_wait = false;
                self.saw_work = true;
                self.status = Status::Working;
            }
            Status::Blocked => {
                self.after_screen_wait = true;
                self.status = Status::Blocked;
            }
            Status::Idle if self.after_screen_wait => {
                self.status = Status::Unknown;
            }
            Status::Idle => {
                if visible {
                    self.saw_work = false;
                    self.status = Status::Idle;
                } else if self.saw_work || self.status == Status::Done {
                    self.saw_work = false;
                    self.status = Status::Done;
                } else {
                    self.status = Status::Idle;
                }
            }
            // Keep a completed notification through an unrecognized redraw.
            Status::Unknown if self.status == Status::Done => {}
            _ => self.status = phase,
        }
    }
    pub(super) fn status(&mut self, visible: bool) -> Status {
        if visible && self.status == Status::Done {
            self.status = Status::Idle;
            self.status_since = Some(std::time::Instant::now());
        }
        self.status
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn group_grok_box_is_positive_evidence_only() {
        fn frame(version: &str, mode: &str, input: &str) -> Vec<String> {
            let mut rows = vec![String::new(); 43];
            rows[37] = format!("  ╭{}╮", "─".repeat(138));
            rows[38] = format!("  │ ❯ {input:<135}│");
            let label = format!(" Grok {version} · {mode} ─");
            rows[39] = format!("  ╰{}{label}╯", "─".repeat(138 - label.chars().count()));
            rows
        }
        let rows = frame("4.6 (high)", "always-approve", "");
        assert!(grok_group_wake_prompt(&rows, (38, 6), true));
        assert!(grok_group_wake_prompt(
            &frame("4.7 (low)", "default", ""),
            (38, 6),
            true
        ));
        // Actual alternate model label seen in Grok Build 1.0.116.
        let spark = |input: &str, mode: &str| {
            let mut rows = frame("4.7 (low)", mode, input);
            let label = format!(" grok-4.7 (Spark) · {mode} ─");
            rows[39] = format!("  ╰{}{label}╯", "─".repeat(138 - label.chars().count()));
            rows
        };
        assert!(grok_group_wake_prompt(
            &spark("", "always-approve"),
            (38, 6),
            true
        ));
        assert!(!grok_group_wake_prompt(
            &spark("typed text", "always-approve"),
            (38, 6),
            true
        ));
        assert!(!grok_group_wake_prompt(
            &spark("", "unknown-mode"),
            (38, 6),
            true
        ));
        let mut spark_blocked = spark("", "always-approve");
        spark_blocked[35] = "Permission required · Always allow · Reject".into();
        assert!(!grok_group_wake_prompt(&spark_blocked, (38, 6), true));
        // The generic prompt authorization remains unchanged; the display-only fallback is separate.
        assert_ne!(
            prompt_state("agent:grok", &rows, Some((38, 6)), true),
            PromptState::Ready
        );
        assert!(!grok_group_wake_prompt(&rows, (38, 5), true));
        assert!(!grok_group_wake_prompt(&rows, (38, 6), false));
        assert!(!grok_group_wake_prompt(
            &frame("4.6 (high)", "unknown-mode", ""),
            (38, 6),
            true
        ));
        assert!(!grok_group_wake_prompt(
            &frame("4.6 (high)", "always-approve", "typed text"),
            (38, 6),
            true
        ));
        for cue in [
            "⠋ Waiting for response… 0.7s [stop]",
            "Permission required · Always allow · Reject",
            "Select a model · Enter select · Esc cancel",
        ] {
            let mut changed = rows.clone();
            changed[35] = cue.into();
            assert!(!grok_group_wake_prompt(&changed, (38, 6), true), "{cue}");
        }
        let mut changed = rows.clone();
        changed[40] = "Enter confirm".into();
        assert!(!grok_group_wake_prompt(&changed, (38, 6), true));
        let mut changed = rows.clone();
        changed[37].pop();
        assert!(!grok_group_wake_prompt(&changed, (38, 6), true));
    }

    #[test]
    fn grok_group_wake_accepts_only_observed_shortcuts_footer() {
        // Orion, Grok 1.0.116, actual 44x129 screen and caret at (40, 5).
        let mut rows = vec![String::new(); 44];
        rows[29] = "    Worked for 37s".into();
        rows[39] = format!(" ╭{}╮", "─".repeat(125));
        rows[40] = format!(" │ ❯ {:122}│", "");
        let footer = " Grok 4.7 (high) · always-approve ─";
        rows[41] = format!(" ╰{}{footer}╯", "─".repeat(125 - footer.chars().count()));
        rows[43] = " Ctrl+.:shortcuts".into();
        let ready = |rows: &[String]| grok_group_wake_prompt(rows, (40, 5), true);
        assert!(
            ready(&rows),
            "observed empty composer and exact shortcuts footer"
        );

        // The all-blank footer remains valid; no arbitrary panel is allowed.
        let mut old = rows.clone();
        old[43].clear();
        assert!(ready(&old));
        for cue in [
            " Permission required",
            " Ctrl+.:shortcuts / Enter confirm",
            " Ctrl+.:shortcuts extra",
            "Ctrl+.:shortcuts",
            "  Ctrl+.:shortcuts",
            " Enter confirm",
        ] {
            let mut changed = rows.clone();
            changed[43] = cue.into();
            assert!(!ready(&changed), "{cue:?}");
        }
        let mut changed = rows.clone();
        changed[42] = " Ctrl+.:shortcuts".into();
        assert!(
            !ready(&changed),
            "duplicate hints are not a proven empty footer"
        );
        changed[43].clear();
        assert!(
            !ready(&changed),
            "wrong hint position is not the observed layout"
        );
        for cue in ["Permission required", "Select a model", "Esc to interrupt"] {
            let mut changed = rows.clone();
            changed[37] = cue.into();
            assert!(!ready(&changed), "{cue:?}");
        }
        let mut changed = rows.clone();
        changed[40] = format!(" │ ❯ {:122}│", "draft");
        assert!(!ready(&changed));
        assert!(!grok_group_wake_prompt(&rows, (40, 4), true));
        assert!(!grok_group_wake_prompt(&rows, (40, 5), false));
    }

    #[test]
    fn grok_real_terminal_shape_display_idle_working_and_unknown_without_native_spoof() {
        fn boxed(input: &str, cue: &str, caret_col: u16) -> String {
            let footer = " Grok 4.6 (high) · always-approve ─";
            format!("\x1b[?1049h\x1b[2J\x1b[35;1H{cue}\x1b[38;1H  ╭{}╮\x1b[39;1H  │ ❯ {input:<135}│\x1b[40;1H  ╰{}{footer}╯\x1b[39;{caret_col}H\x1b[?25h",
                "─".repeat(138),"─".repeat(138-footer.chars().count()))
        }
        let mut p = parser(43, 144);
        let mut o = Observation::default();
        p.process(boxed("", "", 7).as_bytes());
        let evidence = o.screen_evidence("agent:grok", p.screen());
        o.sample_screen("agent:grok", 1, evidence, true);
        assert_eq!(o.status(true), Status::Idle);
        assert_eq!(o.details().0, "Screen inference");
        // A moved caret with identical rows must invalidate the prior cache.
        p.process(b"\x1b[39;6H");
        let evidence = o.screen_evidence("agent:grok", p.screen());
        assert!(matches!(evidence, ScreenEvidence::Changed { .. }));
        o.sample_screen("agent:grok", 2, evidence, true);
        assert_eq!(o.status(true), Status::Unknown);
        p.process(boxed("", "⠋ Waiting for response… 0.7s [stop]", 7).as_bytes());
        let evidence = o.screen_evidence("agent:grok", p.screen());
        o.sample_screen("agent:grok", 3, evidence, true);
        assert_eq!(o.status(true), Status::Working);
        for (revision, input, cue) in [
            (4, "half typed draft", ""),
            (
                5,
                "",
                "Permission required · allow once · always allow · reject",
            ),
            (6, "", "Select a model · Enter select · Esc cancel"),
        ] {
            p.process(boxed(input, cue, 7).as_bytes());
            let evidence = o.screen_evidence("agent:grok", p.screen());
            o.sample_screen("agent:grok", revision, evidence, true);
            assert_eq!(o.status(true), Status::Unknown, "{input} {cue}");
        }
        p.process(boxed("", "", 7).as_bytes());
        p.process(b"\x1b[?25l");
        let evidence = o.screen_evidence("agent:grok", p.screen());
        o.sample_screen("agent:grok", 7, evidence, true);
        assert_eq!(o.status(true), Status::Unknown);
        p.process(b"\x1b[?25h");
        let evidence = o.screen_evidence("agent:grok", p.screen());
        o.sample_screen("agent:grok", 8, evidence, true);
        assert_eq!(o.status(true), Status::Idle);
        // The terminal owner samples native status first and short-circuits
        // this fallback when a current native report exists.
        let mut native = forge_runtime::program_status::ProgramStatus::default();
        native.osc(&[b"7501", b"state=working"]);
        assert!(o.sample_native(native, 9, true));
        assert_eq!(o.status(true), Status::Working);
        assert_eq!(o.details().0, "Native OSC");
        native.osc(&[b"7501", b"state=blocked"]);
        assert!(o.sample_native(native, 10, true));
        assert_eq!(o.status(true), Status::Blocked);
    }

    #[test]
    fn primary_screen_rules_distinguish_waiting_running_and_unsettled() {
        let agy = "Question 1/1: 请选择\n> 1. 运行测试\n2. 查看结果\n↑/↓ Navigate · enter Select · esc Skip\nesc to cancel";
        let grok = "⠋ Waiting for response… 0.7s                       0.7s [stop]\n╭──────────────╮\n│ ❯            │\n╰──────────────╯";
        let codex = "• Working (2s • esc to interrupt)\nWould you like to run the following command?\n1. Yes, proceed (y)\n› 2. No (esc)\nPress enter to confirm or esc to cancel";
        let composer = "› Ask Codex to do anything";
        assert_eq!(detect_frame("agent:agy", agy, None).0, Status::Blocked);
        assert_eq!(
            detect_frame("agent:grok", grok, Some((2, 4))).0,
            Status::Working
        );
        assert_eq!(detect_frame("agent:codex", codex, None).0, Status::Blocked);
        assert_ne!(
            detect_frame("agent:codex", &format!("{codex}\n{composer}"), Some((5, 2))).0,
            Status::Blocked
        );
        assert_eq!(Status::Blocked.label(), "Waiting");
        let mut o = Observation::default();
        for (revision, evidence, want) in [
            (1, Status::Working, Status::Working),
            (2, Status::Blocked, Status::Blocked),
            (3, Status::Idle, Status::Unknown),
            (4, Status::Unknown, Status::Unknown),
            (5, Status::Working, Status::Working),
            (6, Status::Idle, Status::Idle),
        ] {
            o.sample_detected("agent:codex", revision, (evidence, Some("fixture")), true);
            assert_eq!(o.status(true), want);
        }
        let mut report = forge_runtime::program_status::ProgramStatus::default();
        report.osc(&[b"7501", b"state=blocked"]);
        assert!(o.sample_native(report, 7, true));
        report.osc(&[b"7501", b"state=idle"]);
        assert!(o.sample_native(report, 8, true));
        assert_eq!(o.status(true), Status::Idle);
    }

    #[test]
    fn opencode_compact_footer_only_marks_the_active_turn() {
        let footer = "  esc interrupt · Build · DeepSeek V4.1 Flash Free [high] · 138.9K (69%) · OpenCode · ctrl+p menu  \n\n";
        let status = |text: &str| detect_frame("agent:opencode", text, None).0;
        assert_eq!(status(footer), Status::Working);
        assert_eq!(status(&format!("Example {footer}")), Status::Unknown);
        assert_eq!(status(&format!("{footer}› Ask anything…")), Status::Unknown);
        assert_eq!(
            status("esc interrupt · Build · ctrl+p menu"),
            Status::Unknown
        );
    }

    #[test]
    fn opencode_explicit_fallback_never_guesses_idle() {
        let profile = "agent:opencode";
        let approval = "┃  △ Permission required\n┃  $ printf FIXTURE\n┃   Allow once   Always allow   Reject       ⇆ select  enter confirm\n┃\n";
        let running = "   ⬝⬝■■ esc interrupt          shift+tab agents   ctrl+p commands\n";
        let blank = "┃\n┃\n╹▀▀▀▀▀▀\nctrl+p commands\n";
        assert_eq!(detect(rules(), profile, approval).0, Status::Blocked);
        assert_eq!(detect(rules(), profile, running).0, Status::Working);
        assert_eq!(detect(rules(), profile, blank).0, Status::Unknown);
        assert_eq!(
            detect(rules(), profile, &format!("{approval}{blank}")).0,
            Status::Unknown
        );
        let mut observation = Observation::default();
        let mut osc = forge_runtime::program_status::ProgramStatus::default();
        osc.osc(&[b"7501", b"state=idle"]);
        assert!(observation.sample_native(osc, 1, true));
        assert_eq!(observation.status(true), Status::Idle);
        assert_eq!(observation.details().0, "Native OSC");
    }

    #[test]
    fn agent_observation_reports_source_and_elapsed_without_polling() {
        use forge_runtime::program_status::{Phase, ProgramStatus};
        let mut o = Observation::default();
        assert_eq!(o.details().0, "Unknown");
        o.sample(
            "agent:codex",
            1,
            "• Working (12s • esc to interrupt)\n› Ask Codex to do anything",
            false,
        );
        // sample is also a public boundary; it must record a revision itself.
        assert_eq!(o.details().0, "Screen inference");
        assert!(o.details().1.is_some());
        assert!(o.sample_native(
            ProgramStatus {
                phase: Some(Phase::Blocked),
                generation: 1
            },
            2,
            false
        ));
        assert_eq!(o.details().0, "Native OSC");
        assert!(o.details().1.is_some() && o.details().2.is_some());
        assert_eq!(o.status(false), Status::Blocked);
    }

    fn builtin() -> Rules {
        compile(serde_json::from_str(include_str!("agent_detection.json")).unwrap()).unwrap()
    }
    #[test]
    fn startup_recognizes_active_dialogs_and_requires_a_visible_empty_caret() {
        let rows = |text: &str| text.lines().map(String::from).collect::<Vec<_>>();
        let sign_in =
            "› 1. Sign in with ChatGPT\n  2. Sign in with Device Code\nPress Enter to continue";
        let trust = "Trust this folder?\n› 1. Trust and continue\nenter continue · esc back";
        for panel in [sign_in, trust] {
            assert_eq!(
                prompt_state("agent:codex", &rows(panel), None, false),
                PromptState::Blocked
            );
            let ready = rows(&format!("{panel}\n› \n? for shortcuts"));
            assert_eq!(
                prompt_state("agent:codex", &ready, Some((3, 2)), false),
                PromptState::Ready
            );
            // Without a live caret the trust panel may still be active.
            assert_ne!(
                prompt_state("agent:codex", &ready, None, false),
                PromptState::Ready
            );
        }
        assert_eq!(
            prompt_state(
                "agent:codex",
                &rows("Codex\n› \n? for shortcuts"),
                None,
                false
            ),
            PromptState::Waiting
        );
    }

    #[test]
    fn codex_live_controls_not_transcript_or_stale_title() {
        let r = builtin();
        let classify = |s| detect(&r, "agent:codex", s).0;
        assert_eq!(
            classify("• Working (12s • esc to interrupt)\n› Ask Codex to do anything"),
            Status::Working
        );
        assert_eq!(classify("Would you like to run the following command?\n› 1. Yes, proceed (y)\nPress enter to confirm or esc to cancel"), Status::Blocked);
        assert_eq!(
            classify("Trust this folder?\n› 1. Trust and continue\nenter continue · esc back"),
            Status::Blocked
        );
        assert_eq!(
            classify("Worked for 22m 57s\n» Ask Codex to do anything"),
            Status::Idle
        );
        assert_eq!(
            classify("The agent said Working yesterday"),
            Status::Unknown
        );
        assert_eq!(classify("⠋ Fixture turn"), Status::Unknown);
        assert_eq!(
            detect(&r, "custom", "› Ask Codex to do anything").0,
            Status::Unknown
        );
    }
    #[test]
    fn claude_selection_footer_and_live_spinner() {
        let r = builtin();
        let classify = |s| detect(&r, "agent:claude", s).0;
        assert_eq!(classify("❯ 1. Option one\n  2. Option two\nEnter to select · ↑/↓ to navigate · Esc to cancel\n──── name ────"), Status::Blocked);
        assert_eq!(
            classify("✻ Thinking… (12s · esc to interrupt)"),
            Status::Working
        );
        assert_eq!(classify("❯\n  ? for shortcuts"), Status::Idle);
        assert_eq!(
            classify("Here is a quote about esc to interrupt"),
            Status::Unknown
        );
    }

    #[test]
    fn droid_login_requires_live_login_controls() {
        let r = builtin();
        let classify = |s| detect(&r, "agent:droid", s).0;
        assert_eq!(classify("Welcome to Factory CLI\nPlease login with your Factory account to continue.\n> Login\n  Sign in to a Factory Custom Deployment"), Status::Blocked);
        assert_eq!(
            classify("Please login with your Factory account to continue."),
            Status::Unknown
        );
        assert_eq!(classify("Working on your task"), Status::Unknown);
        assert_eq!(classify("Login succeeded"), Status::Unknown);
    }

    #[test]
    fn droid_ask_user_panel_is_blocked_without_a_composer() {
        let screen = [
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
        .join("\n");

        assert_eq!(
            detect_frame("agent:droid", &screen, None),
            (Status::Blocked, Some("active_interaction_panel"))
        );
    }

    #[test]
    fn agy_sign_in_fallback_and_native_precedence() {
        use forge_runtime::program_status::ProgramStatus;
        let r = builtin();
        assert_eq!(
            detect(
                &r,
                "agent:agy",
                "Welcome to the Antigravity CLI. You are currently not signed in."
            )
            .0,
            Status::Blocked
        );
        assert_eq!(
            detect(&r, "agent:agy", "some unknown screen").0,
            Status::Unknown
        );
        let mut o = Observation::default();
        let mut report = ProgramStatus::default();
        report.osc(&[b"7501", b"state=working:app=antigravity"]);
        assert!(o.sample_native(report, 1, false));
        assert_eq!(o.status(false), Status::Working);
        report.osc(&[b"7501", b"state=blocked:kind=permission"]);
        assert!(o.sample_native(report, 2, false));
        assert_eq!(o.status(false), Status::Blocked);
        report.osc(&[b"7501", b"state=done"]);
        assert!(o.sample_native(report, 3, false));
        assert_eq!(o.status(false), Status::Done);
        assert_eq!(o.status(true), Status::Idle);
        assert!(o.sample_native(report, 4, false));
        assert_eq!(o.status(false), Status::Idle);
        report.osc(&[b"7501", b"state=error"]);
        assert!(o.sample_native(report, 5, false));
        assert_eq!(o.status(false), Status::Failed);
        report.osc(&[b"7501", b"state=clear"]);
        assert!(!o.sample_native(report, 6, false));
        assert_eq!(o.status(false), Status::Unknown);
    }
    fn parser(rows: u16, cols: u16) -> vt100::Parser {
        use std::num::NonZeroU16;
        vt100::Parser::new(
            NonZeroU16::new(rows).unwrap(),
            NonZeroU16::new(cols).unwrap(),
            100,
        )
    }

    fn verify_sample(
        old: &mut Observation,
        new: &mut Observation,
        profile: &str,
        p: &vt100::Parser,
        revision: u64,
        visible: bool,
        expect_cached: bool,
    ) {
        let screen = p.screen();
        let old_text = screen_text(screen, sample_start(profile, screen), screen.size().1.get());
        old.sample(profile, revision, &old_text, visible);
        let evidence = new.screen_evidence(profile, screen);
        assert_eq!(matches!(evidence, ScreenEvidence::Cached(_)), expect_cached);
        new.sample_screen(profile, revision, evidence, visible);
        assert_eq!(old.status, new.status);
        assert_eq!(old.saw_work, new.saw_work);
        assert_eq!(old.inferred, new.inferred);
        assert_eq!(old.status(visible), new.status(visible));
        assert_eq!(old.needs_sample(revision), new.needs_sample(revision));
    }

    #[test]
    fn screen_cache_keeps_detection_and_lifecycle_equivalent() {
        let mut p = parser(50, 200);
        let mut old = Observation::default();
        let mut new = Observation::default();
        let profile = "agent:codex";
        p.process("\x1b[45;1H• Working (12s • esc to interrupt)".as_bytes());
        verify_sample(&mut old, &mut new, profile, &p, 1, false, false);
        assert_eq!(new.status(false), Status::Working);
        p.process(b"\x1b[2;3H");
        verify_sample(&mut old, &mut new, profile, &p, 2, false, false);
        p.process(b"top changed");
        verify_sample(&mut old, &mut new, profile, &p, 3, false, false);
        p.process("\x1b[45;1H\x1b[2K› Ask Codex to do anything".as_bytes());
        verify_sample(&mut old, &mut new, profile, &p, 4, false, false);
        assert_eq!(new.status(false), Status::Done);
        verify_sample(&mut old, &mut new, profile, &p, 5, true, true);
        assert_eq!(new.status(false), Status::Idle);
        verify_sample(&mut old, &mut new, profile, &p, 6, false, true);

        // Agy uses the full viewport, including the sign-in row at the top.
        p.process(
            b"\x1b[2J\x1b[1;1HWelcome to the Antigravity CLI. You are currently not signed in.",
        );
        verify_sample(&mut old, &mut new, "agent:agy", &p, 7, false, false);
        assert_eq!(new.status(false), Status::Blocked);
        p.process(b"\x1b[45;1H");
        verify_sample(&mut old, &mut new, "agent:agy", &p, 8, false, false);
        p.process(b"\x1b[1;1H\x1b[2K");
        verify_sample(&mut old, &mut new, "agent:agy", &p, 9, false, false);
        assert_eq!(new.status(false), Status::Unknown);
        use std::num::NonZeroU16;
        p.set_size(NonZeroU16::new(50).unwrap(), NonZeroU16::new(100).unwrap());
        verify_sample(&mut old, &mut new, "agent:agy", &p, 10, false, false);
        // Switch to an entirely different screen with otherwise equal geometry.
        let replacement = parser(50, 100);
        verify_sample(
            &mut old,
            &mut new,
            "agent:agy",
            &replacement,
            11,
            false,
            false,
        );
    }

    #[test]
    #[ignore = "manual Release benchmark: Agent status detection on unchanged sampled rows"]
    fn benchmark_agent_screen_detection() {
        use std::{hint::black_box, time::Instant};
        for (profile, rows, cols) in [
            ("agent:codex", 50, 200),
            ("agent:agy", 50, 200),
            ("agent:agy", 100, 240),
        ] {
            let mut p = parser(rows, cols);
            for row in 1..=rows {
                p.process(
                    format!(
                        "\x1b[{row};1H{}",
                        "ordinary output ".repeat(usize::from(cols) / 16 - 1)
                    )
                    .as_bytes(),
                );
            }
            if profile == "agent:agy" {
                p.process(b"\x1b[1;1H\x1b[2KWelcome to the Antigravity CLI. You are currently not signed in.");
            } else {
                p.process(format!("\x1b[{rows};1H\x1b[2K› Ask Codex to do anything").as_bytes());
            }
            let screen = p.screen();
            let start_row = sample_start(profile, screen);
            let mut old = Observation::default();
            let mut new = Observation::default();
            let mut legacy = Vec::new();
            let mut cached = Vec::new();
            let initial = new.screen_evidence(profile, screen);
            new.sample_screen(profile, 0, initial, false);
            for _ in 0..5 {
                let t = Instant::now();
                for revision in 1..=1000 {
                    let text = screen_text(black_box(screen), start_row, cols);
                    old.sample(profile, revision, &text, false);
                    black_box(old.status(false));
                }
                legacy.push(t.elapsed());
                let t = Instant::now();
                for revision in 1..=1000 {
                    let evidence = new.screen_evidence(profile, black_box(screen));
                    assert!(matches!(evidence, ScreenEvidence::Cached(_)));
                    new.sample_screen(profile, revision, evidence, false);
                    black_box(new.status(false));
                }
                cached.push(t.elapsed());
                assert_eq!(old.status(false), new.status(false));
            }
            legacy.sort();
            cached.sort();
            println!(
                "{profile} {cols}x{rows} 1000 samples: old_ms={:.3} cached_ms={:.3} speedup={:.2}x",
                legacy[2].as_secs_f64() * 1000.0,
                cached[2].as_secs_f64() * 1000.0,
                legacy[2].as_secs_f64() / cached[2].as_secs_f64()
            );
            // On cache misses, include stamp comparison and key construction
            // as well as the actual text extraction and detection. Exclude
            // the parser mutation from both measurements.
            let mut miss_old = Vec::new();
            let mut miss_new = Vec::new();
            for run in 0..5 {
                let mut old_elapsed = std::time::Duration::ZERO;
                let mut new_elapsed = std::time::Duration::ZERO;
                for i in 0..1000 {
                    let revision = 1001 + run * 1000 + i;
                    let ch = if i % 2 == 0 { 'A' } else { 'B' };
                    p.process(format!("\x1b[{};1H{ch}", rows - 1).as_bytes());
                    let screen = p.screen();
                    let t = Instant::now();
                    let text = screen_text(black_box(screen), start_row, cols);
                    old.sample(profile, revision, &text, false);
                    black_box(old.status(false));
                    old_elapsed += t.elapsed();
                    let t = Instant::now();
                    let evidence = new.screen_evidence(profile, black_box(screen));
                    assert!(matches!(evidence, ScreenEvidence::Changed { .. }));
                    new.sample_screen(profile, revision, evidence, false);
                    black_box(new.status(false));
                    new_elapsed += t.elapsed();
                    assert_eq!(old.status(false), new.status(false));
                }
                miss_old.push(old_elapsed);
                miss_new.push(new_elapsed);
            }
            miss_old.sort();
            miss_new.sort();
            println!(
                "{profile} {cols}x{rows} 1000 changed samples: old_ms={:.3} new_ms={:.3} ratio={:.3}x",
                miss_old[2].as_secs_f64() * 1000.0,
                miss_new[2].as_secs_f64() * 1000.0,
                miss_new[2].as_secs_f64() / miss_old[2].as_secs_f64()
            );
        }
    }

    #[test]
    fn completion_is_unread_until_visible_and_unknown_is_not_idle() {
        let mut o = Observation::default();
        o.observe(1, Status::Idle, false);
        assert_eq!(o.status(false), Status::Idle);
        o.observe(2, Status::Working, false);
        o.observe(3, Status::Unknown, false);
        assert_eq!(o.status(false), Status::Unknown);
        o.observe(4, Status::Idle, false);
        assert_eq!(o.status(false), Status::Done);
        o.observe(5, Status::Unknown, false);
        assert_eq!(o.status(false), Status::Done);
        assert_eq!(o.status(true), Status::Idle);
        assert_eq!(o.status(false), Status::Idle);
        o.observe(6, Status::Working, true);
        o.observe(7, Status::Idle, true);
        assert_eq!(o.status(false), Status::Idle);
        assert!(!o.needs_sample(7));
    }

    #[test]
    fn codex_two_line_footer_is_ready_and_protects_drafts() {
        let rows = |lines: &[&str]| lines.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        let two_line = rows(&[
            "• 已将修复任务 #7 派发给 AGY。",
            "",
            "› Ask Codex to do anything",
            "",
            "  GPT-6.3-Astra medium · Context 85% left · ~/tools/forge · 5h 66% left · weekly 71% left",
            "  ← for agents · ? for shortcuts                                                                ⚠ 5 warnings · f2 to view",
        ]);
        assert_eq!(
            prompt_state("agent:codex", &two_line, Some((2, 2)), true),
            PromptState::Ready
        );
        // Existing single-line footers remain Ready.
        let single_context = rows(&["Codex", "› Ask Codex to do anything", "  95% context left"]);
        assert_eq!(
            prompt_state("agent:codex", &single_context, Some((1, 2)), false),
            PromptState::Ready
        );
        // Single-line draft must not be Ready.
        let draft = rows(&[
            "Codex",
            "› half typed draft",
            "",
            "  GPT-6.3-Astra medium · Context 85% left · ~/tools/forge",
            "  ← for agents · ? for shortcuts",
        ]);
        assert_eq!(
            prompt_state("agent:codex", &draft, Some((1, 2)), true),
            PromptState::Waiting
        );
        // Multi-line draft with an empty first line must not match the footer below it.
        let multiline_draft = rows(&[
            "Codex",
            "› ",
            "  second line of draft",
            "  GPT-6.3-Astra medium · Context 85% left · ~/tools/forge",
            "  ← for agents · ? for shortcuts",
        ]);
        assert_eq!(
            prompt_state("agent:codex", &multiline_draft, Some((1, 2)), true),
            PromptState::Waiting
        );
        // Running turn or hidden cursor stays Waiting.
        let running = rows(&[
            "• Working (2s • esc to interrupt)",
            "› Ask Codex to do anything",
            "",
            "  GPT-6.3-Astra medium · Context 85% left · ~/tools/forge",
            "  ← for agents · ? for shortcuts",
        ]);
        assert_eq!(
            prompt_state("agent:codex", &running, Some((1, 2)), true),
            PromptState::Waiting
        );
        assert_eq!(
            prompt_state("agent:codex", &two_line, None, true),
            PromptState::Waiting
        );
    }
}
