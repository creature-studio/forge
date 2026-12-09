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
            Self::Blocked => "Blocked",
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
    rules().contains_key(profile)
}
fn detect<'a>(rules: &'a Rules, profile: &str, screen: &str) -> (Status, Option<&'a str>) {
    rules
        .get(profile)
        .and_then(|rules| {
            rules
                .iter()
                .find(|r| r.all.iter().all(|pattern| pattern.is_match(screen)))
        })
        .map_or((Status::Unknown, None), |r| (r.state, Some(r.id.as_str())))
}

/// Per-session state, deliberately independent of sidebar acknowledgement.
/// Unknown never means Idle. Done only follows an observed Working turn.
#[derive(Default)]
pub(super) struct Observation {
    revision: Option<u64>,
    status: Status,
    saw_work: bool,
    native: Option<forge_runtime::program_status::ProgramStatus>,
    last_sample: Option<std::time::Instant>,
    status_since: Option<std::time::Instant>,
    inferred: bool,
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

    pub(super) fn sample(&mut self, profile: &str, revision: u64, screen: &str, visible: bool) {
        self.record_sample(revision);
        let (phase, rule) = detect(rules(), profile, screen);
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
                self.saw_work = true;
                self.status = Status::Working;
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
