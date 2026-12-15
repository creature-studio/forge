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
                && (footer.contains("? for shortcuts") || footer.contains("context left"))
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

fn detect_frame(profile: &str, screen: &str, caret: Option<(usize, usize)>) -> Detection {
    let builtin = super::agent_shadow::screen_signal(profile, screen, caret);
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
    detection: Detection,
}

pub(super) enum ScreenEvidence {
    Cached(Detection),
    Changed {
        height: u16,
        width: u16,
        stamps: Vec<u64>,
        caret: Option<(usize, usize)>,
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
    learning_session: Option<String>,
    last_learning_sample: Option<String>,
    last_learning_capture: Option<std::time::Instant>,
    last_learning_status: Status,
    last_learning_label: Option<crate::agent_shadow::learning::Label>,
    pub(super) shadow: crate::agent_shadow::Shadow,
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

    fn capture_learning_frame(
        &mut self,
        profile: &str,
        revision: u64,
        screen: String,
        size: (u16, u16),
        native_phase: Option<forge_runtime::program_status::Phase>,
    ) {
        use crate::agent_shadow::learning;
        if !learning::enabled() {
            return;
        }
        let now = std::time::Instant::now();
        let native_label = learning::label_from_phase(native_phase);
        let state_changed = self.status != self.last_learning_status;
        let label_changed = native_label.is_some() && native_label != self.last_learning_label;
        let interval_elapsed = self.last_learning_capture.map_or(true, |last| {
            now.saturating_duration_since(last) >= std::time::Duration::from_millis(500)
        });
        if !state_changed && !label_changed && !interval_elapsed {
            return;
        }
        if let Some(sample_id) = learning::capture_frame(
            &mut self.learning_session,
            profile,
            revision,
            screen,
            size,
            self.status,
            native_phase,
        ) {
            self.last_learning_sample = Some(sample_id);
            self.last_learning_capture = Some(now);
            self.last_learning_status = self.status;
            if native_label.is_some() {
                self.last_learning_label = native_label;
            }
        }
    }

    pub(super) fn capture_native_learning(
        &mut self,
        profile: &str,
        revision: u64,
        screen: &vt100::Screen,
        phase: Option<forge_runtime::program_status::Phase>,
    ) {
        if !crate::agent_shadow::learning::enabled() || screen.scrollback() != 0 {
            return;
        }
        let (height, width) = screen.size();
        let rows: Vec<_> = screen.rows(0, width.get()).collect();
        let start = rows.len().saturating_sub(16);
        let text = rows[start..].join("\n");
        self.capture_learning_frame(profile, revision, text, (height.get(), width.get()), phase);
    }

    pub(super) fn has_learning_sample(&self) -> bool {
        self.last_learning_sample.is_some()
    }

    pub(super) fn label_latest_learning_sample(
        &self,
        label: crate::agent_shadow::learning::Label,
    ) -> bool {
        self.last_learning_sample
            .as_deref()
            .is_some_and(|sample_id| crate::agent_shadow::learning::label_sample(sample_id, label))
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
        let height = screen.size().0.get();
        let width = screen.size().1.get();
        let stamps = || screen.visible_rows().skip(start).map(|row| row.stamp());
        let caret = if screen.hide_cursor() {
            None
        } else {
            let (row, _) = screen.cursor_position();
            (row as usize).checked_sub(start).map(|row| (row, 0))
        };
        if let Some(cache) = &self.screen_cache {
            if cache.profile == profile
                && cache.width == width
                && cache.caret == caret
                && stamps().eq(cache.stamps.iter().copied())
            {
                return ScreenEvidence::Cached(cache.detection);
            }
        }
        ScreenEvidence::Changed {
            height,
            width,
            stamps: stamps().collect(),
            caret,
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
        let mut learning_frame = None;
        let detection = match evidence {
            ScreenEvidence::Cached(detection) => detection,
            ScreenEvidence::Changed {
                height,
                width,
                stamps,
                caret,
                text,
            } => {
                let detection = detect_frame(profile, &text, caret);
                if crate::agent_shadow::learning::enabled() {
                    learning_frame = Some((height, width, text));
                }
                self.screen_cache = Some(ScreenCache {
                    profile: profile.to_owned(),
                    width,
                    stamps,
                    caret,
                    detection,
                });
                detection
            }
        };
        self.sample_detected(profile, revision, detection, visible);
        if let Some((height, width, text)) = learning_frame {
            self.capture_learning_frame(profile, revision, text, (height, width), None);
        }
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
    fn native_capture_primary_rule_replay() {
        let Some(path) = std::env::var_os("FORGE_SHADOW_FIXTURE_FRAMES") else {
            return;
        };
        let report: Vec<serde_json::Value> =
            serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        let mut checked = 0;
        for v in report {
            let profile = v["profile"].as_str().unwrap();
            let expected = match v["label"].as_str().unwrap() {
                "approval" | "question" => Status::Blocked,
                "working" => Status::Working,
                _ => continue,
            };
            let frame = &v["frame"];
            let rows = frame["lines"]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| r.as_str().unwrap())
                .collect::<Vec<_>>();
            let start = if matches!(profile, "agent:agy" | "agent:droid") {
                0
            } else {
                rows.len().saturating_sub(24)
            };
            let terminal = &frame["terminal"];
            let caret = terminal["cursor_hidden"]
                .as_bool()
                .filter(|hidden| !*hidden)
                .and_then(|_| {
                    let row = (terminal["cursor"][0].as_u64()? as usize).checked_sub(start)?;
                    Some((row, terminal["cursor"][1].as_u64()? as usize))
                });
            assert_eq!(
                detect_frame(profile, &rows[start..].join("\n"), caret).0,
                expected,
                "primary screen rule {profile}: {}",
                v["label"]
            );
            checked += 1;
        }
        assert!(checked > 0);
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
}
