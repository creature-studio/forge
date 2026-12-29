//! The Group's shared text space: one append-only, per-Group log.
//!
//! The log is the single source of truth for what members said, asked and
//! answered. Wake reminders, cursors and status views are all derived from it
//! and can be lost without losing a message. Agent entries are working notes;
//! user-origin entries come from an explicit Group UI send. Neither enlarges
//! the native Agent's authority.
//!
//! Only identity, addressing, reply links and the wake decision are
//! structured; the body is free text. The author is supplied by the caller
//! from the runtime-attested session, never from user-controlled text. The
//! human author is a reserved identity, not a runtime session.
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
pub mod coordination;
pub(crate) mod mentions;
use std::{
    collections::HashSet,
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

pub const MAX_TEXT: usize = 4096;
pub const MAX_REFS: usize = 8;
const MAX_REF: usize = 200;
const MAX_TARGETS: usize = 4;
/// UI-selected live members, bounded independently from Agent Ask traffic.
const MAX_USER_TARGETS: usize = 64;
const USER_AUTHOR: &str = "@user";
/// Same author, kind, addressees and text inside this window is one message.
const DUPLICATE_WINDOW_MS: u64 = 120_000;
/// Maximum wake-producing direct replies one addressee may send to one Ask
/// (e.g. an acknowledgement followed by the completed result).
pub const MAX_REPLY_WAKES_PER_ASK: usize = 2;
/// One log file never grows past this; see docs for the archive procedure.
pub const MAX_LOG_BYTES: u64 = 32 * 1024 * 1024;
const TAIL_WINDOW: u64 = 256 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// Free text for whoever needs it. Agent posts never wake anyone.
    /// Explicitly addressed human UI messages may request a reminder.
    Post,
    /// A directed message to specific members. Wakes them once and allows an answer.
    Ask,
    /// Answer to an entry. Wakes the asker only when it answers a request.
    Reply,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Target {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub seq: u64,
    /// Milliseconds since the Unix epoch.
    pub at: u64,
    /// Runtime session ID of the author, or the reserved human UI identity.
    pub from: String,
    /// Author's label when written; sessions are renamed and restarted.
    pub name: String,
    pub kind: Kind,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub to: Vec<Target>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub re: Option<u64>,
    /// Optional short label such as intent or decision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    /// Files, commits, tasks: "src/a.rs", "commit:abc123", "task:research".
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refs: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// Decided at write time under the log lock; the pump only reads it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub wake: bool,
    pub text: String,
}

impl Entry {
    /// A human send from the Group UI, not an Agent display-name claim.
    pub fn is_user_message(&self) -> bool {
        self.from == USER_AUTHOR
    }

    pub fn is_user_goal(&self) -> bool {
        self.is_user_message() && self.tag.as_deref() == Some("goal")
    }

    pub fn is_broadcast(&self) -> bool {
        self.is_user_message() && self.tag.as_deref() == Some("coordinate")
    }
}

#[derive(Clone, Debug)]
pub struct Draft {
    pub from: String,
    pub name: String,
    pub kind: Kind,
    pub to: Vec<Target>,
    pub re: Option<u64>,
    pub tag: Option<String>,
    pub refs: Vec<String>,
    pub key: Option<String>,
    pub text: String,
}

#[derive(Debug)]
pub struct Appended {
    pub entry: Entry,
    /// The same message was already recorded; nothing was written.
    pub duplicate: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cursor {
    pub offset: u64,
    pub seq: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoalIdentity {
    pub seq: u64,
    pub at: u64,
}

#[derive(Serialize, Deserialize)]
struct StoredCursor {
    #[serde(flatten)]
    cursor: Cursor,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    fetched_goal: Option<GoalIdentity>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WakeState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coordination: Option<coordination::Claim>,
    /// Highest sequence for which a reminder was attempted. Never resent.
    pub claimed: u64,
    pub sent_ms: Vec<u64>,
    pub suppressed: u64,
    /// Rules configured at native launch or claimed for a safe wake. A claim is not delivery confirmation.
    #[serde(default)]
    pub rules_version: u32,
}

/// Diagnostic only; it never grants readiness, advances a cursor or retries input.
/// The exact goal sequence and timestamp bind this observation to one recipient.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GoalWakeStatus {
    Settling,
    NativeWorking,
    NativeBlocked,
    NativeError,
    NativeCleared,
    CursorHidden,
    ComposerUnverified,
    ObservationUnavailable,
    Suppressed,
    AttemptUnknown,
    Queued,
}
impl GoalWakeStatus {
    fn is_attempt(self) -> bool {
        matches!(self, Self::Suppressed | Self::AttemptUnknown | Self::Queued)
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Settling => "settling",
            Self::NativeWorking => "working",
            Self::NativeBlocked => "blocked",
            Self::NativeError => "error",
            Self::NativeCleared => "native unknown",
            Self::CursorHidden => "cursor hidden",
            Self::ComposerUnverified => "not ready",
            Self::ObservationUnavailable => "readiness unknown",
            Self::Suppressed => "rate limited",
            Self::AttemptUnknown => "attempt unknown",
            Self::Queued => "reminder queued",
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoalWakeObservation {
    pub seq: u64,
    pub at: u64,
    pub status: GoalWakeStatus,
}
#[derive(Serialize, Deserialize)]
struct GoalWakeMap {
    goal: GoalIdentity,
    members: std::collections::BTreeMap<String, GoalWakeItem>,
}
#[derive(Serialize, Deserialize)]
struct GoalWakeItem {
    status: GoalWakeStatus,
    written_ms: u64,
}
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(u64::MAX as u128) as u64
}

/// Session IDs name cursor files; refuse anything that could escape the directory.
pub fn valid_session(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 96
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn valid_label(text: &str, max: usize) -> bool {
    !text.is_empty()
        && text.len() <= max
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':' | b'/'))
}

pub struct Space {
    dir: PathBuf,
}

impl Space {
    pub fn open(root: &Path, group: u64) -> Result<Self> {
        Ok(Self {
            dir: crate::group_context::space_directory(root, group)?,
        })
    }

    #[cfg(test)]
    pub(crate) fn in_directory(dir: PathBuf) -> Self {
        Self { dir }
    }

    pub fn directory(&self) -> &Path {
        &self.dir
    }

    fn log(&self) -> PathBuf {
        self.dir.join("log.jsonl")
    }

    fn lock(&self) -> Result<File> {
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.dir.join("log.lock"))?;
        file.lock()?;
        Ok(file)
    }

    pub fn len(&self) -> u64 {
        fs::metadata(self.log()).map(|m| m.len()).unwrap_or(0)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Complete lines from byte offset 'start' (which must be a line start).
    /// A torn final line is ignored until a later append completes it.
    fn read_from(&self, start: u64) -> Result<Vec<(Entry, u64)>> {
        let mut file = match File::open(self.log()) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e.into()),
        };
        let len = file.metadata()?.len();
        if start >= len {
            return Ok(Vec::new());
        }
        file.seek(SeekFrom::Start(start))?;
        let mut bytes = Vec::with_capacity((len - start).min(MAX_LOG_BYTES) as usize);
        file.take(MAX_LOG_BYTES).read_to_end(&mut bytes)?;
        let mut out = Vec::new();
        let mut at = 0usize;
        while let Some(n) = bytes[at..].iter().position(|b| *b == b'\n') {
            let line = &bytes[at..at + n];
            at += n + 1;
            // A damaged line is skipped, never allowed to hide later entries.
            if let Ok(entry) = serde_json::from_slice::<Entry>(line) {
                out.push((entry, start + at as u64));
            }
        }
        Ok(out)
    }

    /// Entries after 'seq', reading only as much of the tail as needed.
    pub fn after_seq(&self, seq: u64) -> Result<Vec<Entry>> {
        let len = self.len();
        let mut window = TAIL_WINDOW.min(len.max(1));
        loop {
            let start = len.saturating_sub(window);
            let start = self.line_start(start)?;
            let got = self.read_from(start)?;
            let covered = start == 0 || got.first().is_some_and(|(e, _)| e.seq <= seq);
            if covered || window >= len {
                return Ok(got
                    .into_iter()
                    .map(|(e, _)| e)
                    .filter(|e| e.seq > seq)
                    .collect());
            }
            window = window.saturating_mul(4);
        }
    }

    /// Smallest line-start offset at or after 'at'.
    fn line_start(&self, at: u64) -> Result<u64> {
        if at == 0 {
            return Ok(0);
        }
        let mut file = File::open(self.log())?;
        file.seek(SeekFrom::Start(at - 1))?;
        let mut buf = [0u8; 4096];
        let mut pos = at - 1;
        loop {
            let n = file.read(&mut buf)?;
            if n == 0 {
                return Ok(pos);
            }
            if let Some(i) = buf[..n].iter().position(|b| *b == b'\n') {
                return Ok(pos + i as u64 + 1);
            }
            pos += n as u64;
        }
    }

    pub fn tail(&self, count: usize) -> Result<Vec<Entry>> {
        let len = self.len();
        let mut window = TAIL_WINDOW.min(len.max(1));
        loop {
            let start = self.line_start(len.saturating_sub(window))?;
            let got = self.read_from(start)?;
            if got.len() >= count || start == 0 {
                let skip = got.len().saturating_sub(count);
                return Ok(got.into_iter().skip(skip).map(|(e, _)| e).collect());
            }
            window = window.saturating_mul(4);
        }
    }

    pub fn all(&self) -> Result<Vec<Entry>> {
        Ok(self.read_from(0)?.into_iter().map(|(e, _)| e).collect())
    }

    pub fn get(&self, seq: u64) -> Result<Option<Entry>> {
        Ok(self.all()?.into_iter().find(|e| e.seq == seq))
    }

    /// Everything after a reader's cursor. The cursor's offset is a fast
    /// path; if it no longer matches a line boundary the sequence number is used.
    pub fn since_cursor(&self, cursor: Cursor) -> Result<(Vec<Entry>, Cursor)> {
        let (rows, end) = self.since_cursor_with_offsets(cursor)?;
        Ok((rows.into_iter().map(|(e, _)| e).collect(), end))
    }

    /// Same read with the actual end offset of each parsed entry. A bounded
    /// reader can checkpoint part of this very snapshot, without reopening it.
    pub fn since_cursor_with_offsets(&self, cursor: Cursor) -> Result<(Vec<(Entry, u64)>, Cursor)> {
        let to = |(e, offset): &(Entry, u64)| Cursor {
            offset: *offset,
            seq: e.seq,
        };
        if self.checkpoint_matches(cursor)? {
            let got = self.read_from(cursor.offset)?;
            let next = got.last().map(to).unwrap_or(cursor);
            return Ok((got, next));
        }
        // A displaced byte offset can be repaired using the sequence. A reset
        // log cannot justify an old sequence: never invent (new length, old seq).
        let mut got = self.read_from(0)?;
        let end = got.last().map(to).unwrap_or_default();
        ensure!(cursor.seq <= end.seq, "saved Group position is past the current log (archived or replaced); use 'forge group log' or start a fresh session");
        got.retain(|(e, _)| e.seq > cursor.seq);
        Ok((got, end))
    }

    /// Read the record immediately preceding an exclusive offset, with any
    /// trailing newline already stripped. Usually a single 4 KiB read.
    fn record_before(file: &mut File, end: u64) -> Result<(u64, Vec<u8>)> {
        let mut pos = end;
        let mut block = [0u8; 4096];
        let start = loop {
            if pos == 0 {
                break 0;
            }
            let lo = pos.saturating_sub(block.len() as u64);
            let bytes = &mut block[..(pos - lo) as usize];
            file.seek(SeekFrom::Start(lo))?;
            file.read_exact(bytes)?;
            if let Some(i) = bytes.iter().rposition(|b| *b == b'\n') {
                break lo + i as u64 + 1;
            }
            pos = lo;
        };
        ensure!(
            end - start <= MAX_LOG_BYTES,
            "Group log record exceeds the log size limit"
        );
        file.seek(SeekFrom::Start(start))?;
        let mut data = vec![0; (end - start) as usize];
        file.read_exact(&mut data)?;
        Ok((start, data))
    }

    /// A newline boundary alone is not enough: it must terminate the entry
    /// with this sequence in the log that is currently on disk.
    fn checkpoint_matches(&self, c: Cursor) -> Result<bool> {
        if c.offset == 0 || c.seq == 0 {
            return Ok(c == Cursor::default());
        }
        if c.offset > self.len() || self.byte_at(c.offset - 1)? != Some(b'\n') {
            return Ok(false);
        }
        let mut file = File::open(self.log())?;
        let (_, data) = Self::record_before(&mut file, c.offset - 1)?;
        Ok(serde_json::from_slice::<Entry>(&data).is_ok_and(|e| e.seq == c.seq))
    }

    /// Caller holds the Group writer lock. Recover a fully written record
    /// *before* deduplication and sequence assignment. Truncate only an
    /// incomplete/malformed final record; never rewrite earlier complete lines.
    fn repair_torn_tail(&self, len: u64) -> Result<()> {
        if len == 0 || self.byte_at(len - 1)? == Some(b'\n') {
            return Ok(());
        }
        // Windows append-only access lacks the write permission needed by
        // set_len. The existing Group writer lock protects this repair.
        let mut file = OpenOptions::new().read(true).write(true).open(self.log())?;
        let (start, data) = Self::record_before(&mut file, len)?;
        match serde_json::from_slice::<Entry>(&data) {
            Ok(e) => {
                let previous = self.tail(1)?.last().map(|e| e.seq).unwrap_or(0);
                // A complete but conflicting sequence may signal wider damage.
                // Preserve the bytes and fail closed rather than deleting it.
                ensure!(
                    previous.checked_add(1) == Some(e.seq),
                    "valid but out-of-order final Group record; inspect the log before writing"
                );
                file.seek(SeekFrom::End(0))?;
                file.write_all(b"\n")?;
            }
            Err(_) => file.set_len(start)?,
        }
        file.sync_data()?;
        Ok(())
    }

    fn byte_at(&self, at: u64) -> Result<Option<u8>> {
        let mut file = File::open(self.log())?;
        file.seek(SeekFrom::Start(at))?;
        let mut b = [0u8; 1];
        Ok((file.read(&mut b)? == 1).then_some(b[0]))
    }

    /// Cursor at the current end of the log.
    pub fn end(&self) -> Result<Cursor> {
        let all = self.read_from(self.line_start(self.len().saturating_sub(TAIL_WINDOW))?)?;
        Ok(match all.last() {
            Some((e, end)) => Cursor {
                offset: *end,
                seq: e.seq,
            },
            None => Cursor {
                offset: self.len(),
                seq: 0,
            },
        })
    }

    pub fn append(&self, draft: Draft) -> Result<Appended> {
        validate(&draft, false)?;
        self.append_validated(draft, false)
    }

    /// Only for an explicit human Group UI send. The UI supplies current Group
    /// members as targets, not IDs parsed from untrusted message text. With no
    /// target the message is visible in history but never triggers a reminder.
    /// The runtime revalidates live membership before any input delivery.
    pub fn append_user_message(
        &self,
        text: String,
        targets: Vec<Target>,
        goal: bool,
        key: Option<String>,
    ) -> Result<Appended> {
        self.append_user_post(text, targets, goal, key, None)
    }

    /// A quote links to a post in this context without deriving recipients.
    pub(crate) fn append_user_post(
        &self,
        text: String,
        targets: Vec<Target>,
        goal: bool,
        key: Option<String>,
        quote: Option<u64>,
    ) -> Result<Appended> {
        let draft = Draft {
            from: USER_AUTHOR.into(),
            name: "User".into(),
            kind: Kind::Post,
            to: targets,
            re: quote,
            tag: if goal {
                Some("goal".into())
            } else if mentions::mentions_all(&text) {
                Some("coordinate".into())
            } else {
                None
            },
            refs: vec![],
            key,
            text,
        };
        validate(&draft, true)?;
        self.append_validated(draft, true)
    }

    fn append_validated(&self, mut draft: Draft, user: bool) -> Result<Appended> {
        let _lock = self.lock()?;
        let path = self.log();
        let len = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        ensure!(
            len < MAX_LOG_BYTES,
            "this Group's log is full ({} MiB). Ask the user to archive {} (see docs/group-collaboration.md)",
            MAX_LOG_BYTES >> 20,
            path.display()
        );
        self.repair_torn_tail(len)?;
        // Explicit retry keys remain valid even after a large amount of chatter.
        let needs_full = draft.kind != Kind::Post || draft.key.is_some() || draft.re.is_some();
        let window = if needs_full {
            self.all()?
        } else {
            self.tail_entries_for_dedupe()?
        };
        // Resolve the parent and normalize delivery under the same log lock,
        // before idempotency. Repeating only the original sender's address
        // when answering a directed message is the same reply, not a new
        // directed request. Other explicit addresses remain a new message.
        let parent =
            draft
                .re
                .map(|re| {
                    window.iter().find(|e| e.seq == re).with_context(|| {
                format!("no entry #{re} in this Group. Run 'forge group log' to see entry numbers")
            })
                })
                .transpose()?;
        if draft.kind == Kind::Ask
            && draft.to.len() == 1
            && parent.is_some_and(|p| {
                p.kind == Kind::Ask
                    && p.from != draft.from
                    && p.to.iter().any(|t| t.id == draft.from)
                    && draft.to[0].id == p.from
            })
        {
            draft.kind = Kind::Reply;
            draft.to.clear();
        }
        // Two deliberate human sends of identical text are separate events;
        // only a stable explicit retry key is deduplicated for the UI.
        if !user || draft.key.is_some() {
            if let Some(found) = find_duplicate(&window, &draft, now_ms())? {
                return Ok(Appended {
                    entry: found.clone(),
                    duplicate: true,
                });
            }
        }
        let last = if needs_full {
            window.last().map(|e| e.seq).unwrap_or(0)
        } else {
            self.tail(1)?.last().map(|e| e.seq).unwrap_or(0)
        };
        let mut to = draft.to.clone();
        let wake = match draft.kind {
            Kind::Post => user && !to.is_empty(),
            // A directed message requests attention, not a mandatory reply.
            // Unanswered history never prevents a new message. The runtime
            // independently limits reminders and the log retains every send.
            Kind::Ask => true,
            Kind::Reply => {
                let re = draft.re.context("reply needs the entry number")?;
                let parent = parent.context("reply needs a valid entry number")?;
                if parent.from != draft.from {
                    to = vec![Target {
                        id: parent.from.clone(),
                        name: parent.name.clone(),
                    }];
                }
                let addressed = parent.kind == Kind::Ask
                    && parent.to.iter().any(|t| t.id == draft.from)
                    && parent.from != draft.from;
                let prior_wakes = window
                    .iter()
                    .filter(|e| {
                        e.kind == Kind::Reply && e.re == Some(re) && e.from == draft.from && e.wake
                    })
                    .count();
                // Allow a confirmation reply plus a completion reply from an
                // addressed member to wake the asker without guessing text.
                // Further replies, thanks and replies to replies stay quiet.
                addressed && prior_wakes < MAX_REPLY_WAKES_PER_ASK
            }
        };
        let entry = Entry {
            seq: last + 1,
            at: now_ms(),
            from: draft.from,
            name: draft.name,
            kind: draft.kind,
            to,
            re: draft.re,
            tag: draft.tag,
            refs: draft.refs,
            key: draft.key,
            wake,
            text: draft.text,
        };
        let mut line = serde_json::to_vec(&entry)?;
        line.push(b'\n');
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .read(true)
            .open(&path)?;
        file.write_all(&line)?;
        file.sync_data()?;
        Ok(Appended {
            entry,
            duplicate: false,
        })
    }

    fn tail_entries_for_dedupe(&self) -> Result<Vec<Entry>> {
        let len = self.len();
        let start = self.line_start(len.saturating_sub(TAIL_WINDOW))?;
        Ok(self.read_from(start)?.into_iter().map(|(e, _)| e).collect())
    }

    fn cursor_path(&self, session: &str) -> Result<PathBuf> {
        ensure!(valid_session(session), "invalid session ID");
        Ok(self.dir.join("cursors").join(format!("{session}.json")))
    }

    pub fn load_cursor(&self, session: &str) -> Result<Option<Cursor>> {
        read_json(&self.cursor_path(session)?)
    }

    pub fn store_cursor(&self, session: &str, cursor: Cursor) -> Result<()> {
        self.store_cursor_with_goal(session, cursor, None)
    }

    /// The optional identity comes only from an explicitly fetched, addressed
    /// Goal in the flushed catchup output. It does not change cursor semantics.
    pub fn store_cursor_with_goal(
        &self,
        session: &str,
        cursor: Cursor,
        fetched: Option<GoalIdentity>,
    ) -> Result<()> {
        let path = self.cursor_path(session)?;
        let _lock = self.lock()?;
        ensure!(self.checkpoint_matches(cursor)?, "Group log no longer matches the requested read position; use 'forge group log' or start a fresh session");
        let mut fetched_goal = fetched.filter(|g| g.seq <= cursor.seq);
        if let Some(old) = read_json::<StoredCursor>(&path)? {
            if old.cursor.seq > cursor.seq {
                ensure!(self.checkpoint_matches(old.cursor)?, "saved Group position belongs to an archived or replaced log; use 'forge group log' or start a fresh session");
                return Ok(());
            }
            if fetched_goal.is_none() {
                fetched_goal = old.fetched_goal;
            }
            if old.cursor == cursor && old.fetched_goal == fetched_goal {
                return Ok(());
            }
        }
        write_json(
            &path,
            &StoredCursor {
                cursor,
                fetched_goal,
            },
        )
    }

    fn wake_path(&self, session: &str) -> Result<PathBuf> {
        ensure!(valid_session(session), "invalid session ID");
        Ok(self.dir.join("wake").join(format!("{session}.json")))
    }

    pub fn load_wake(&self, session: &str) -> Result<WakeState> {
        Ok(read_json(&self.wake_path(session)?)?.unwrap_or_default())
    }

    pub fn store_wake(&self, session: &str, state: &WakeState) -> Result<()> {
        write_json(&self.wake_path(session)?, state)
    }

    fn goal_wake_path(&self) -> PathBuf {
        self.dir.join("goal-wake.json")
    }
    pub fn goal_wake_observation(&self, session: &str) -> Result<Option<GoalWakeObservation>> {
        ensure!(valid_session(session), "invalid session ID");
        Ok(
            read_json::<GoalWakeMap>(&self.goal_wake_path())?.and_then(|map| {
                map.members.get(session).map(|item| GoalWakeObservation {
                    seq: map.goal.seq,
                    at: map.goal.at,
                    status: item.status,
                })
            }),
        )
    }
    pub fn observe_goal_wake(&self, session: &str, observation: GoalWakeObservation) -> Result<()> {
        ensure!(valid_session(session), "invalid session ID");
        let path = self.goal_wake_path();
        let goal = GoalIdentity {
            seq: observation.seq,
            at: observation.at,
        };
        let mut map = read_json::<GoalWakeMap>(&path)?.unwrap_or_else(|| GoalWakeMap {
            goal,
            members: Default::default(),
        });
        if map.goal != goal {
            // Different Goal or archived log. Do not let an older pending
            // recipient overwrite the latest observed Goal.
            if map.goal.seq > goal.seq
                && (map.goal.at >= goal.at
                    || self
                        .get(map.goal.seq)?
                        .is_some_and(|e| e.is_user_goal() && e.at == map.goal.at))
            {
                return Ok(());
            }
            map = GoalWakeMap {
                goal,
                members: Default::default(),
            };
        }
        let now = now_ms();
        if let Some(old) = map.members.get(session) {
            if old.status == observation.status {
                return Ok(());
            }
            // Only transient readiness reasons are throttled. Queue outcomes
            // (including rollback from an unknown attempt) remain immediate.
            if !observation.status.is_attempt()
                && !old.status.is_attempt()
                && now.saturating_sub(old.written_ms) < 500
            {
                return Ok(());
            }
        } else if map.members.len() >= 64 {
            return Ok(());
        }
        map.members.insert(
            session.to_owned(),
            GoalWakeItem {
                status: observation.status,
                written_ms: now,
            },
        );
        write_json(&path, &map)
    }
    pub fn goal_fetched(&self, session: &str, goal: GoalIdentity) -> Result<bool> {
        let Some(record) = read_json::<StoredCursor>(&self.cursor_path(session)?)? else {
            return Ok(false);
        };
        Ok(record.fetched_goal == Some(goal)
            && record.cursor.seq >= goal.seq
            && self.checkpoint_matches(record.cursor)?)
    }

    /// Entries that should wake 'target' and have not been claimed yet.
    pub fn wake_pending(&self, target: &str, claimed: u64) -> Result<Vec<Entry>> {
        Ok(self
            .after_seq(claimed)?
            .into_iter()
            .filter(|e| e.wake && !e.is_broadcast() && e.to.iter().any(|t| t.id == target))
            .collect())
    }
}

fn validate(d: &Draft, user: bool) -> Result<()> {
    ensure!(
        !d.text.trim().is_empty(),
        "message is empty. Pass the text as an argument or on stdin"
    );
    ensure!(
        d.text.len() <= MAX_TEXT,
        "message is {} bytes; the limit is {MAX_TEXT}. Put long material in a file and reference it with --ref PATH",
        d.text.len()
    );
    ensure!(!d.text.contains('\0'), "message contains a NUL byte");
    ensure!(
        if user {
            d.from == USER_AUTHOR
        } else {
            valid_session(&d.from)
        },
        "invalid author session"
    );
    ensure!(d.refs.len() <= MAX_REFS, "at most {MAX_REFS} --ref values");
    for r in &d.refs {
        ensure!(
            !r.is_empty() && r.len() <= MAX_REF && !r.chars().any(char::is_control),
            "invalid --ref value"
        );
    }
    if let Some(tag) = &d.tag {
        ensure!(valid_label(tag, 24), "invalid tag");
    }
    if let Some(key) = &d.key {
        ensure!(
            valid_label(key, 64),
            "--key accepts 1-64 letters, digits, - _ . : /"
        );
    }
    match d.kind {
        Kind::Post if user => {
            ensure!(d.to.len() <= MAX_USER_TARGETS, "too many Group recipients");
            let mut ids = std::collections::BTreeSet::new();
            for target in &d.to {
                ensure!(valid_session(&target.id), "invalid recipient session");
                ensure!(ids.insert(&target.id), "duplicate Group recipient");
                ensure!(
                    !target.name.trim().is_empty()
                        && target.name.len() <= 200
                        && !target.name.chars().any(char::is_control),
                    "invalid recipient label"
                );
            }
        }
        Kind::Post => ensure!(d.to.is_empty() && d.re.is_none(), "post has no addressee"),
        Kind::Ask => {
            ensure!(
                !d.to.is_empty() && d.to.len() <= MAX_TARGETS,
                "a request needs 1-{MAX_TARGETS} addressees"
            );
            ensure!(
                d.to.iter().all(|t| t.id != d.from),
                "you cannot ask yourself. Use 'forge group send' for notes"
            );
        }
        Kind::Reply => ensure!(
            d.re.is_some() && d.to.is_empty(),
            "an ordinary reply needs the entry number and no explicit addressees"
        ),
    }
    Ok(())
}

fn find_duplicate<'a>(window: &'a [Entry], d: &Draft, now: u64) -> Result<Option<&'a Entry>> {
    if let Some(key) = &d.key {
        let prior = window
            .iter()
            .rev()
            .find(|e| e.from == d.from && e.key.as_deref() == Some(key));
        if let Some(prior) = prior {
            ensure!(
                same_content(prior, d),
                "--key {key} was already used for a different message (#{}). Use a new key",
                prior.seq
            );
            return Ok(Some(prior));
        }
        return Ok(None);
    }
    Ok(window.iter().rev().find(|e| {
        e.key.is_none()
            && e.at + DUPLICATE_WINDOW_MS >= now
            && e.from == d.from
            && same_content(e, d)
    }))
}

fn same_content(e: &Entry, d: &Draft) -> bool {
    if e.kind != d.kind || e.re != d.re || e.text != d.text || e.tag != d.tag || e.refs != d.refs {
        return false;
    }
    if e.kind == Kind::Reply {
        // Reply recipients are derived from `re` and `from` after deduplication.
        return true;
    }
    let mut a: Vec<_> = e.to.iter().map(|t| t.id.as_str()).collect();
    let mut b: Vec<_> = d.to.iter().map(|t| t.id.as_str()).collect();
    a.sort_unstable();
    b.sort_unstable();
    a == b
}

#[derive(Debug)]
pub struct OpenAsk<'a> {
    pub ask: &'a Entry,
    /// Addressees that have not replied yet.
    pub waiting: Vec<&'a Target>,
}

/// Directed messages whose addressees have not replied in the shared log.
/// This is observation, not a required response or separate task state.
pub fn open_asks(entries: &[Entry]) -> Vec<OpenAsk<'_>> {
    let answers: HashSet<_> = entries
        .iter()
        .filter(|r| r.kind == Kind::Reply)
        .flat_map(|r| {
            r.re.into_iter().flat_map(move |re| {
                r.to.iter()
                    .map(move |t| (re, r.from.as_str(), t.id.as_str()))
            })
        })
        .collect();
    entries
        .iter()
        .filter(|e| e.kind == Kind::Ask)
        .filter_map(|ask| {
            let waiting: Vec<_> = ask
                .to
                .iter()
                .filter(|t| !answers.contains(&(ask.seq, t.id.as_str(), ask.from.as_str())))
                .collect();
            (!waiting.is_empty()).then_some(OpenAsk { ask, waiting })
        })
        .collect()
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    match fs::read(path) {
        // An unreadable cache is treated as absent; the log stays authoritative.
        Ok(bytes) => Ok(serde_json::from_slice(&bytes).ok()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let parent = path.parent().context("missing parent")?;
    fs::create_dir_all(parent)?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    tmp.write_all(&serde_json::to_vec(value)?)?;
    tmp.persist(path).map_err(|e| e.error)?;
    Ok(())
}

/// Search over the whole log. All terms must match, case-insensitively.
#[derive(Debug, Default, Clone)]
pub struct Query {
    pub terms: Vec<String>,
    pub from: Option<String>,
    pub tag: Option<String>,
    pub reference: Option<String>,
    pub since_seq: u64,
}

impl Query {
    pub fn matches(&self, e: &Entry) -> bool {
        if e.seq <= self.since_seq {
            return false;
        }
        if let Some(from) = &self.from {
            let f = from.to_lowercase();
            if e.from != *from && !e.name.to_lowercase().starts_with(&f) {
                return false;
            }
        }
        if let Some(tag) = &self.tag {
            if e.tag.as_deref() != Some(tag) {
                return false;
            }
        }
        if let Some(r) = &self.reference {
            let r = r.trim_start_matches("./").to_lowercase();
            let hit = e.refs.iter().any(|x| {
                let x = x.trim_start_matches("./").to_lowercase();
                x == r || x.starts_with(&format!("{r}/")) || r.starts_with(&format!("{x}/"))
            }) || e.text.to_lowercase().contains(&r);
            if !hit {
                return false;
            }
        }
        let hay = format!("{}\n{}", e.text, e.refs.join(" ")).to_lowercase();
        self.terms.iter().all(|t| hay.contains(&t.to_lowercase()))
    }
}

pub fn search(space: &Space, query: &Query, limit: usize) -> Result<Vec<Entry>> {
    let mut hits: Vec<Entry> = space
        .all()?
        .into_iter()
        .filter(|e| query.matches(e))
        .collect();
    let skip = hits.len().saturating_sub(limit);
    hits.drain(..skip);
    Ok(hits)
}

/// Parse "12", "#12" or "m12".
pub fn parse_seq(text: &str) -> Result<u64> {
    let t = text.trim().trim_start_matches(['#', 'm']);
    match t.parse::<u64>() {
        Ok(n) if n > 0 => Ok(n),
        _ => bail!("'{text}' is not an entry number. Use the number shown by 'forge group log', e.g. 12 or #12"),
    }
}

#[cfg(test)]
mod tests;
