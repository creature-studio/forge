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

// The detector depends on text, not cursor position, mode changes, or
// content outside its sampled rows. Reuse classification only on exact VT
// row identities and width. Still run the lifecycle state machine each time.
type Detection = (Status, Option<&'static str>);

struct ScreenCache {
    profile: String,
    width: u16,
    stamps: Vec<u64>,
    detection: Detection,
}

pub(super) enum ScreenEvidence {
    Cached(Detection),
    Changed {
        width: u16,
        stamps: Vec<u64>,
        text: String,
    },
}

fn sample_start(profile: &str, screen: &vt100::Screen) -> usize {
    if profile == "agent:agy" {
        // Sign-in status can be at the top even with empty rows below.
        0
    } else {
        usize::from(screen.size().0.get().saturating_sub(12))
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
        if let Some(cache) = &self.screen_cache {
            if cache.profile == profile
                && cache.width == width
                && stamps().eq(cache.stamps.iter().copied())
            {
                return ScreenEvidence::Cached(cache.detection);
            }
        }
        ScreenEvidence::Changed {
            width,
            stamps: stamps().collect(),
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
                text,
            } => {
                let detection = detect(rules(), profile, &text);
                self.screen_cache = Some(ScreenCache {
                    profile: profile.to_owned(),
                    width,
                    stamps,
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
        verify_sample(&mut old, &mut new, profile, &p, 2, false, true);
        p.process(b"top changed");
        verify_sample(&mut old, &mut new, profile, &p, 3, false, true);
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
        verify_sample(&mut old, &mut new, "agent:agy", &p, 8, false, true);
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
