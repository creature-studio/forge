//! Profile data belongs to the Forge user, across workspaces. Only an explicit
//! TrainCandidate command can start a fit. The timer only requests audits.
use crate::{agent_shadow::learning, terminal_sessions::TerminalSessions, App};
use forge_ui::{ContextAction, ContextMenu, ContextMenuItem, ContextTarget};
use serde::Deserialize;
use std::{
    collections::HashMap,
    fs,
    path::Path,
    process::Command,
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

#[derive(Deserialize)]
struct Report {
    profile: String,
    new: usize,
    sessions: usize,
    blockers: Vec<String>,
    test: Option<Score>,
}

#[derive(Deserialize)]
struct Score {
    macro_f1: f64,
}

impl Report {
    fn gate(&self) -> String {
        match self.blockers.first().map(String::as_str) {
            None => "Ready for manual training".into(),
            Some("need_300_new") => "Need 300 new samples".into(),
            Some("need_10_sessions") => "Need 10 sessions".into(),
            Some("session_over_30_percent") => "One session exceeds 30%".into(),
            Some(reason) if reason.starts_with("need_20_") => {
                format!("Need 20 {} samples", &reason[8..])
            }
            Some(_) => "Need more class coverage".into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Request {
    Audit,
    Train(String),
}

type Outcome = Result<Vec<Report>, &'static str>;

fn run(dir: &Path, request: &Request) -> Outcome {
    if !dir.join("observations.jsonl").exists() && !dir.join("observations.1.jsonl").exists() {
        return Ok(vec![]);
    }
    // Never execute scripts from the currently open workspace.
    let scratch = tempfile::tempdir().map_err(|_| "Cannot create temp dir")?;
    for (name, source) in [
        (
            "train_agent_learning.py",
            include_str!("../../../scripts/train_agent_learning.py"),
        ),
        (
            "agent_learning_dataset.py",
            include_str!("../../../scripts/agent_learning_dataset.py"),
        ),
        (
            "export_agent_learning.py",
            include_str!("../../../scripts/export_agent_learning.py"),
        ),
    ] {
        fs::write(scratch.path().join(name), source).map_err(|_| "Cannot unpack trainer")?;
    }
    let mut command = Command::new(if cfg!(windows) { "python" } else { "python3" });
    command
        .args(["-E", "-X", "utf8"])
        .arg(scratch.path().join("train_agent_learning.py"))
        .arg("--input")
        .arg(dir.join("observations.jsonl"));
    let _lock = if let Request::Train(profile) = request {
        let lock =
            fs::File::create(dir.join("training.lock")).map_err(|_| "Cannot open training lock")?;
        lock.try_lock().map_err(|_| "Training already running")?;
        command.arg(format!("--train={profile}"));
        Some(lock)
    } else {
        None
    };
    let output = command.output().map_err(|_| "Python 3.10+ required")?;
    if !output.status.success() && !(output.status.code() == Some(2) && !output.stdout.is_empty()) {
        let error = String::from_utf8_lossy(&output.stderr);
        if error.starts_with("No matching observations") {
            return Ok(vec![]);
        }
        tracing::warn!(status = ?output.status, "Agent training worker failed");
        return Err(if error.contains("No module named 'numpy'") {
            "Install Python NumPy"
        } else {
            "Check Python and logs"
        });
    }
    output
        .stdout
        .split(|b| *b == b'\n')
        .filter(|line| !line.is_empty())
        .map(|line| serde_json::from_slice(line).map_err(|_| "Invalid training report"))
        .collect()
}

#[derive(Default)]
pub(super) struct Training {
    alerts: bool,
    reports: HashMap<String, Report>,
    job: Option<(Request, JoinHandle<Outcome>)>,
    last_audit: Option<(Instant, u64)>,
    notice: Option<(Instant, String)>,
    error: Option<&'static str>,
    last_score: HashMap<String, f64>,
}

impl Training {
    pub(super) fn new() -> Self {
        Self {
            alerts: learning::reminders(),
            ..Self::default()
        }
    }

    pub(super) fn notice(&self) -> Option<&str> {
        self.notice.as_ref().map(|(_, text)| text.as_str())
    }

    fn announce(&mut self, text: String) {
        self.notice = Some((Instant::now(), text));
    }

    fn audit_due(&self) -> bool {
        self.alerts
            && self.job.is_none()
            && self.last_audit.is_none_or(|(time, revision)| {
                time.elapsed() >= Duration::from_secs(60) && revision != learning::log_revision()
            })
    }

    pub(super) fn needs_tick(&self) -> bool {
        self.audit_due()
            || self.job.as_ref().is_some_and(|(_, job)| job.is_finished())
            || self
                .notice
                .as_ref()
                .is_some_and(|(time, _)| time.elapsed() >= Duration::from_secs(10))
    }

    fn start(&mut self, request: Request) {
        if self.job.is_some() {
            return;
        }
        self.error = None;
        if request == Request::Audit {
            self.last_audit = Some((Instant::now(), learning::log_revision()));
        }
        let task = request.clone();
        match thread::Builder::new()
            .name("forge-training".into())
            .spawn(move || {
                let dir = learning::learning_dir().map_err(|_| "No learning directory")?;
                run(&dir, &task)
            }) {
            Ok(job) => self.job = Some((request, job)),
            Err(_) => self.error = Some("Cannot start worker"),
        }
    }

    fn complete(&mut self, request: Request, result: Outcome) {
        let reports = match result {
            Ok(reports) => reports,
            Err(error) => {
                self.error = Some(error);
                self.announce(format!("Learning check failed: {error}"));
                return;
            }
        };
        match request {
            Request::Audit => {
                let ready: Vec<_> = reports
                    .iter()
                    .filter(|r| {
                        r.blockers.is_empty()
                            && !self
                                .reports
                                .get(&r.profile)
                                .is_some_and(|old| old.blockers.is_empty())
                    })
                    .map(|r| r.profile.clone())
                    .collect();
                if self.alerts && !ready.is_empty() {
                    self.announce(format!(
                        "Training ready · {} · Agent menu → Model training",
                        ready.join(", ")
                    ));
                }
                self.reports = reports
                    .into_iter()
                    .map(|r| (r.profile.clone(), r))
                    .collect();
            }
            Request::Train(profile) => {
                self.reports.remove(&profile);
                if let Some(mut report) = reports.into_iter().find(|r| r.profile == profile) {
                    if let Some(score) = &report.test {
                        self.last_score.insert(profile.clone(), score.macro_f1);
                        self.announce(format!(
                            "{profile} candidate saved · Macro F1 {:.1}% · Not activated",
                            score.macro_f1 * 100.
                        ));
                        report.new = 0;
                        report.blockers = vec!["need_300_new".into()];
                    } else {
                        self.announce(format!("{profile} · {}", report.gate()));
                    }
                    self.reports.insert(profile, report);
                } else {
                    self.announce(format!("{profile} · No samples available"));
                }
            }
        }
    }
}

impl App {
    fn training_profile(&self, id: u64) -> Option<String> {
        let term = self.terminals.get(id)?;
        let root = TerminalSessions::root_key(self.files.root());
        (term.workspace_origin() == Some(root.as_path()))
            .then(|| term.learning_profile())?
            .map(str::to_owned)
    }

    pub(super) fn training_action(&mut self, id: u64, action: ContextAction) {
        let Some(profile) = self.training_profile(id) else {
            return;
        };
        let state = &mut self.training;
        match action {
            ContextAction::TrainingReminders => {
                if learning::set_reminders(!state.alerts).is_ok() {
                    state.alerts = !state.alerts;
                    state.last_audit = None;
                } else {
                    state.announce("Failed: could not save training alerts".into());
                }
            }
            ContextAction::TrainCandidate
                if state.error.is_none()
                    && state
                        .reports
                        .get(&profile)
                        .is_some_and(|r| r.blockers.is_empty()) =>
            {
                state.start(Request::Train(profile.clone()));
            }
            ContextAction::TrainingRefresh | ContextAction::AgentTraining => {
                state.start(Request::Audit)
            }
            _ => {}
        }
        self.show_training(id, &profile);
    }

    fn show_training(&mut self, id: u64, profile: &str) {
        use ContextAction::*;
        let state = &self.training;
        let idle = state.job.is_none();
        let report = state.reports.get(profile);
        let ready = report.is_some_and(|r| r.blockers.is_empty());
        let items = [
            (TrainingProfile, false),
            (TrainingProgress, false),
            (TrainingCoverage, false),
            (TrainingGate, false),
            (TrainingRefresh, idle),
            (TrainingReminders, true),
            (TrainCandidate, idle && ready && state.error.is_none()),
        ]
        .into_iter()
        .map(|(action, enabled)| ContextMenuItem { action, enabled })
        .collect();
        let window = self.layout_state.geometry.window;
        let Some(mut menu) = ContextMenu::new(
            items,
            window.x + window.width / 3,
            window.y + window.height / 3,
            ContextTarget::AgentSession { id, group: false },
        ) else {
            return;
        };
        menu.labels
            .insert(TrainingProfile, format!("Manual · {profile}"));
        menu.labels.insert(
            TrainingProgress,
            format!("New samples   {} / 300", report.map_or(0, |r| r.new)),
        );
        menu.labels.insert(
            TrainingCoverage,
            format!("Sessions      {} / 10", report.map_or(0, |r| r.sessions)),
        );
        let gate = match &state.job {
            Some((Request::Train(name), _)) if name == profile => "Training candidate…".into(),
            Some((Request::Train(_), _)) => "Another profile training".into(),
            Some(_) => "Checking samples…".into(),
            None => state
                .error
                .map(str::to_owned)
                .unwrap_or_else(|| report.map_or("No samples yet".into(), Report::gate)),
        };
        menu.labels.insert(TrainingGate, gate);
        menu.labels.insert(
            TrainingReminders,
            format!(
                "Ready alerts (all)   {}",
                if state.alerts { "On" } else { "Off" }
            ),
        );
        if let Some(score) = state.last_score.get(profile) {
            menu.items.push(ContextMenuItem {
                action: TrainingScore,
                enabled: false,
            });
            menu.labels.insert(
                TrainingScore,
                format!("Last candidate F1   {:.1}%", score * 100.),
            );
        }
        if let Some(old) = &self.session.context_menu {
            if old.labels.contains_key(&TrainingGate) {
                if let Some(index) = menu
                    .items
                    .iter()
                    .position(|item| item.enabled && Some(item.action) == old.current_action())
                {
                    menu.selected = index;
                }
            }
        }
        self.session.context_menu = Some(menu);
    }

    pub(super) fn tick_training(&mut self) {
        let state = &mut self.training;
        if state
            .notice
            .as_ref()
            .is_some_and(|(time, _)| time.elapsed() >= Duration::from_secs(10))
        {
            state.notice = None;
        }
        if state.audit_due() {
            state.start(Request::Audit);
        } else if state.job.as_ref().is_some_and(|(_, job)| job.is_finished()) {
            let (request, job) = state.job.take().unwrap();
            state.complete(
                request,
                job.join().unwrap_or(Err("Training worker stopped")),
            );
        } else {
            return;
        }
        let Some(menu) = self
            .session
            .context_menu
            .as_ref()
            .filter(|m| m.labels.contains_key(&ContextAction::TrainingGate))
        else {
            return;
        };
        let ContextTarget::AgentSession { id, .. } = menu.target else {
            return;
        };
        if let Some(profile) = self.training_profile(id) {
            self.show_training(id, &profile);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ready() -> Outcome {
        Ok(vec![Report {
            profile: "agent:a".into(),
            new: 300,
            sessions: 10,
            blockers: vec![],
            test: None,
        }])
    }

    #[test]
    fn alerts_are_opt_in_and_only_announce_transitions() {
        let mut state = Training::default();
        assert!(!state.audit_due());
        state.complete(Request::Audit, ready());
        assert!(state.notice().is_none());
        state.alerts = true;
        state.complete(Request::Audit, Ok(vec![]));
        state.complete(Request::Audit, ready());
        assert!(state.notice().unwrap().contains("agent:a"));
        state.notice = None;
        state.complete(Request::Audit, ready());
        assert!(state.notice().is_none());
        assert!(state.job.is_none());
        state.last_audit = Some((Instant::now(), learning::log_revision().wrapping_add(1)));
        assert!(!state.audit_due());
    }

    #[tokio::test]
    async fn manual_menu_is_profile_scoped_and_completion_does_not_reopen_it() {
        let root = tempfile::tempdir().unwrap();
        let mut app =
            crate::create_workspace_at(crate::ColorMode::TrueColor, root.path().to_owned());
        app.training = Training::default();
        app.training.complete(Request::Audit, ready());
        for (profile, expected) in [("agent:b", false), ("agent:a", true)] {
            app.show_training(1, profile);
            let menu = app.session.context_menu.take().unwrap();
            assert_eq!(
                menu.items
                    .iter()
                    .find(|i| i.action == ContextAction::TrainCandidate)
                    .unwrap()
                    .enabled,
                expected
            );
            assert!(menu.labels[&ContextAction::TrainingReminders].ends_with("Off"));
        }
        app.training.job = Some((Request::Audit, thread::spawn(ready)));
        while !app.training.needs_tick() {
            tokio::task::yield_now().await;
        }
        app.tick_training();
        assert!(app.training.job.is_none());
        assert!(app.session.context_menu.is_none());
    }

    #[test]
    #[ignore = "requires Python 3.10+ and NumPy"]
    fn bundled_worker_audits_without_training_and_rechecks_before_fit() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let mut log = fs::File::create(dir.path().join("observations.jsonl")).unwrap();
        let labels = ["idle", "working", "waiting", "done", "failed"];
        for i in 0..300 {
            writeln!(log,"{}",serde_json::json!({
                "schema":1,"type":"frame","profile":"agent:a","session_id":(i/30).to_string(),
                "sample_id":i.to_string(),"features":[i,1000+i%5],"label":labels[i%5],"label_source":"native_osc"
            })).unwrap();
        }
        drop(log);
        assert!(run(dir.path(), &Request::Audit).unwrap()[0]
            .blockers
            .is_empty());
        assert!(!dir.path().join("candidates").exists());
        let manual = Request::Train("agent:a".into());
        assert!(run(dir.path(), &manual).unwrap()[0].test.is_some());
        let blocked = run(dir.path(), &manual).unwrap();
        assert_eq!(blocked[0].new, 0);
        assert!(blocked[0].test.is_none());
    }
}
