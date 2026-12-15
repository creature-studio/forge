//! Local-only learning sidecar. It observes screen samples and user feedback,
//! but never participates in lifecycle, input, permission, or dispatch decisions.
use super::screen_mlp;
use crate::agent_awareness::Status;
use forge_runtime::program_status::Phase;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, Receiver, SyncSender, TrySendError},
        OnceLock,
    },
    time::{SystemTime, UNIX_EPOCH},
};

const QUEUE_CAPACITY: usize = 32;
const MAX_LOG_BYTES: u64 = 64 * 1024 * 1024;

static ENABLED: OnceLock<AtomicBool> = OnceLock::new();
static SENDER: OnceLock<Option<SyncSender<Event>>> = OnceLock::new();
static NEXT_SAMPLE: AtomicU64 = AtomicU64::new(1);
static NEXT_SESSION: AtomicU64 = AtomicU64::new(1);
static DROPPED_SAMPLES: AtomicU64 = AtomicU64::new(0);
static LOG_REVISION: AtomicU64 = AtomicU64::new(0);

pub(crate) fn log_revision() -> u64 {
    LOG_REVISION.load(Ordering::Relaxed)
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Label {
    Idle,
    Working,
    Waiting,
    Done,
    Failed,
}

impl Label {
    pub(crate) fn from_index(index: usize) -> Option<Self> {
        match index {
            0 => Some(Self::Idle),
            1 => Some(Self::Working),
            2 => Some(Self::Waiting),
            3 => Some(Self::Done),
            4 => Some(Self::Failed),
            _ => None,
        }
    }

    fn from_status(status: Status) -> Option<Self> {
        match status {
            Status::Idle => Some(Self::Idle),
            Status::Working => Some(Self::Working),
            Status::Blocked => Some(Self::Waiting),
            Status::Done => Some(Self::Done),
            Status::Failed => Some(Self::Failed),
            Status::Unknown | Status::Exited => None,
        }
    }
}

pub(crate) fn label_from_phase(phase: Option<Phase>) -> Option<Label> {
    match phase {
        Some(Phase::Idle) => Some(Label::Idle),
        Some(Phase::Working) => Some(Label::Working),
        Some(Phase::Blocked) => Some(Label::Waiting),
        Some(Phase::Done) => Some(Label::Done),
        Some(Phase::Error) => Some(Label::Failed),
        None => None,
    }
}

#[derive(Deserialize)]
struct LearningConfig {
    enabled: bool,
}

pub(crate) fn learning_dir() -> io::Result<PathBuf> {
    forge_config::user_directory()
        .map(|path| path.join("learning"))
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Forge user directory unavailable"))
}

pub(crate) fn reminders() -> bool {
    learning_dir()
        .and_then(|dir| fs::read(dir.join("ready-alerts")))
        .is_ok_and(|value| value == b"on")
}

pub(crate) fn set_reminders(value: bool) -> io::Result<()> {
    let dir = learning_dir()?;
    fs::create_dir_all(&dir)?;
    set_private_dir(&dir)?;
    write_private(
        &dir.join("ready-alerts"),
        if value { b"on" } else { b"off" },
    )
}

fn read_enabled() -> bool {
    if let Some(value) = std::env::var_os("FORGE_AGENT_LEARNING") {
        return matches!(
            value.to_string_lossy().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        );
    }
    learning_dir()
        .ok()
        .and_then(|dir| fs::read(dir.join("config.json")).ok())
        .and_then(|bytes| serde_json::from_slice::<LearningConfig>(&bytes).ok())
        .is_some_and(|config| config.enabled)
}

fn enabled_flag() -> &'static AtomicBool {
    ENABLED.get_or_init(|| AtomicBool::new(read_enabled()))
}

pub(crate) fn enabled() -> bool {
    enabled_flag().load(Ordering::Acquire)
}

/// Called from terminal construction or the explicit UI toggle, never from
/// the screen-sampling hot path. Worker startup is therefore off the PTY path.
pub(crate) fn initialize() {
    if enabled() {
        let _ = sender();
    }
}

pub(crate) fn set_enabled(value: bool) -> io::Result<()> {
    let dir = learning_dir()?;
    fs::create_dir_all(&dir)?;
    set_private_dir(&dir)?;

    let path = dir.join("config.json");
    let bytes = serde_json::to_vec(&serde_json::json!({ "enabled": value }))
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    write_private(&path, &bytes)?;

    enabled_flag().store(value, Ordering::Release);
    if value {
        initialize();
    }
    Ok(())
}

struct FrameInput {
    sample_id: String,
    session_id: String,
    profile: String,
    revision: u64,
    captured_at_ms: u64,
    height: u16,
    width: u16,
    prediction: Option<Label>,
    label: Option<Label>,
    screen: String,
}

enum Event {
    Frame(FrameInput),
    Feedback {
        sample_id: String,
        label: Label,
        labeled_at_ms: u64,
    },
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum DiskRecord {
    Frame {
        schema: u8,
        sample_id: String,
        session_id: String,
        profile: String,
        revision: u64,
        captured_at_ms: u64,
        height: u16,
        width: u16,
        prediction: Option<Label>,
        label: Option<Label>,
        label_source: Option<&'static str>,
        features: Vec<u16>,
    },
    Feedback {
        schema: u8,
        sample_id: String,
        label: Label,
        labeled_at_ms: u64,
    },
}

fn sender() -> Option<&'static SyncSender<Event>> {
    SENDER
        .get_or_init(|| {
            let (tx, rx) = mpsc::sync_channel(QUEUE_CAPACITY);
            match std::thread::Builder::new()
                .name("forge-learning-writer".into())
                .spawn(move || worker(rx))
            {
                Ok(_) => Some(tx),
                Err(error) => {
                    tracing::warn!(%error, "Could not start Forge learning sidecar");
                    None
                }
            }
        })
        .as_ref()
}

/// Enqueue a bounded screen sample. The screen text exists only in this
/// in-memory message; the worker persists hashed sparse features, never text.
pub(crate) fn capture_frame(
    session_id: &mut Option<String>,
    profile: &str,
    revision: u64,
    screen: String,
    size: (u16, u16),
    prediction: Status,
    native_phase: Option<Phase>,
) -> Option<String> {
    if !enabled() || screen.is_empty() {
        return None;
    }
    let sender = sender()?;
    let session_id = session_id
        .get_or_insert_with(|| {
            format!(
                "{}-{}-{}",
                std::process::id(),
                timestamp_ms(),
                NEXT_SESSION.fetch_add(1, Ordering::Relaxed)
            )
        })
        .clone();
    let sample_id = format!(
        "{}-{}-{}",
        std::process::id(),
        timestamp_ms(),
        NEXT_SAMPLE.fetch_add(1, Ordering::Relaxed)
    );
    let screen = bounded_screen(&screen);
    let event = Event::Frame(FrameInput {
        sample_id: sample_id.clone(),
        session_id,
        profile: profile.to_owned(),
        revision,
        captured_at_ms: timestamp_ms(),
        height: size.0,
        width: size.1,
        prediction: Label::from_status(prediction),
        label: label_from_phase(native_phase),
        screen,
    });
    match sender.try_send(event) {
        Ok(()) => Some(sample_id),
        Err(TrySendError::Full(_)) => {
            DROPPED_SAMPLES.fetch_add(1, Ordering::Relaxed);
            None
        }
        Err(TrySendError::Disconnected(_)) => None,
    }
}

/// A label is an explicit user correction. It is appended as a separate event
/// so repeated corrections are auditable and the exporter can use the latest.
pub(crate) fn label_sample(sample_id: &str, label: Label) -> bool {
    if sample_id.is_empty() {
        return false;
    }
    let Some(sender) = sender() else {
        return false;
    };
    sender
        .try_send(Event::Feedback {
            sample_id: sample_id.to_owned(),
            label,
            labeled_at_ms: timestamp_ms(),
        })
        .is_ok()
}

fn bounded_screen(screen: &str) -> String {
    let mut rows: Vec<String> = screen
        .lines()
        .rev()
        .take(16)
        .map(|line| line.chars().take(512).collect())
        .collect();
    rows.reverse();
    rows.join("\n")
}

fn worker(receiver: Receiver<Event>) {
    while let Ok(event) = receiver.recv() {
        let result = match event {
            Event::Frame(frame) => write_frame(frame),
            Event::Feedback {
                sample_id,
                label,
                labeled_at_ms,
            } => append_record(&DiskRecord::Feedback {
                schema: 1,
                sample_id,
                label,
                labeled_at_ms,
            }),
        };
        if let Err(error) = result {
            tracing::warn!(%error, "Forge learning sidecar dropped a record");
        } else {
            LOG_REVISION.fetch_add(1, Ordering::Relaxed);
        }
    }
}

fn write_frame(frame: FrameInput) -> io::Result<()> {
    let rows: Vec<String> = frame.screen.lines().map(str::to_owned).collect();
    let encoded = screen_mlp::encode(&rows);
    let features = encoded
        .iter()
        .enumerate()
        .filter_map(|(index, active)| active.then_some(index as u16))
        .collect();
    append_record(&DiskRecord::Frame {
        schema: 1,
        sample_id: frame.sample_id,
        session_id: frame.session_id,
        profile: frame.profile,
        revision: frame.revision,
        captured_at_ms: frame.captured_at_ms,
        height: frame.height,
        width: frame.width,
        prediction: frame.prediction,
        label: frame.label,
        label_source: frame.label.map(|_| "native_osc"),
        features,
    })
}

fn append_record(record: &DiskRecord) -> io::Result<()> {
    let dir = learning_dir()?;
    fs::create_dir_all(&dir)?;
    set_private_dir(&dir)?;

    let path = dir.join("observations.jsonl");
    if path
        .metadata()
        .is_ok_and(|metadata| metadata.len() >= MAX_LOG_BYTES)
    {
        let backup = dir.join("observations.1.jsonl");
        let _ = fs::remove_file(&backup);
        fs::rename(&path, &backup)?;
    }

    let mut file = open_private_append(&path)?;
    serde_json::to_writer(&mut file, record)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    file.write_all(b"\n")?;
    file.flush()
}

fn timestamp_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(u64::MAX as u128) as u64
}

fn write_private(path: &std::path::Path, bytes: &[u8]) -> io::Result<()> {
    let mut options = OpenOptions::new();
    options.create(true).write(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(bytes)?;
    file.flush()?;
    set_private_file(path)
}

fn open_private_append(path: &std::path::Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(path)?;
    set_private_file(path)?;
    Ok(file)
}

#[cfg(unix)]
fn set_private_dir(path: &std::path::Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))
}

#[cfg(not(unix))]
fn set_private_dir(_path: &std::path::Path) -> io::Result<()> {
    Ok(())
}

#[cfg(unix)]
fn set_private_file(path: &std::path::Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))
}

#[cfg(not(unix))]
fn set_private_file(_path: &std::path::Path) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn label_menu_is_stable() {
        assert_eq!(Label::from_index(0), Some(Label::Idle));
        assert_eq!(Label::from_index(1), Some(Label::Working));
        assert_eq!(Label::from_index(2), Some(Label::Waiting));
        assert_eq!(Label::from_index(3), Some(Label::Done));
        assert_eq!(Label::from_index(4), Some(Label::Failed));
        assert_eq!(Label::from_index(5), None);
    }

    #[test]
    fn native_phases_map_to_training_labels() {
        assert_eq!(label_from_phase(Some(Phase::Idle)), Some(Label::Idle));
        assert_eq!(label_from_phase(Some(Phase::Working)), Some(Label::Working));
        assert_eq!(label_from_phase(Some(Phase::Blocked)), Some(Label::Waiting));
        assert_eq!(label_from_phase(Some(Phase::Done)), Some(Label::Done));
        assert_eq!(label_from_phase(Some(Phase::Error)), Some(Label::Failed));
        assert_eq!(label_from_phase(None), None);
    }

    #[test]
    fn stored_frame_contains_features_but_never_screen_text() {
        let secret_fixture = "private-token-should-never-be-written";
        let rows = vec![secret_fixture.to_owned()];
        let encoded = screen_mlp::encode(&rows);
        let features: Vec<u16> = encoded
            .iter()
            .enumerate()
            .filter_map(|(index, active)| active.then_some(index as u16))
            .collect();
        let record = DiskRecord::Frame {
            schema: 1,
            sample_id: "1-1".into(),
            session_id: "1-1".into(),
            profile: "agent:droid".into(),
            revision: 1,
            captured_at_ms: 1,
            height: 24,
            width: 80,
            prediction: Some(Label::Working),
            label: None,
            label_source: None,
            features,
        };
        let json = serde_json::to_string(&record).unwrap();
        assert!(!json.contains(secret_fixture));
        assert!(json.contains("\"features\""));
        assert!(!json.contains("\"screen\""));
    }
}
