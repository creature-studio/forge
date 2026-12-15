//! Opt-in, bounded diagnostics for native PTY output. Never records input events.
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::{json, Value};
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    io::{BufWriter, Write},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{sync_channel, SyncSender},
        Arc, Mutex,
    },
    time::Instant,
};

const LIMIT: usize = 32 * 1024 * 1024;
const MAX_CELLS: usize = 64 * 1024;

#[derive(Clone)]
pub(super) struct Trace {
    sender: SyncSender<Value>,
    start: Instant,
    sequence: Arc<AtomicU64>,
    dropped: Arc<AtomicU64>,
    closed: Arc<AtomicBool>,
    last_render: Arc<Mutex<Option<u64>>>,
}

impl Trace {
    pub(super) fn open(
        profile: Option<&super::shell::ShellProfile>,
        cols: u16,
        rows: u16,
    ) -> Option<Self> {
        let profile = profile?;
        let command = profile.command.file_name()?.to_str()?;
        Self::open_for(Some(profile.id.as_str()), Some(command), cols, rows)
    }

    pub(super) fn open_for(
        profile_id: Option<&str>,
        command: Option<&str>,
        cols: u16,
        rows: u16,
    ) -> Option<Self> {
        let selector = std::env::var("FORGE_PTY_TRACE").ok()?;
        if selector.is_empty() {
            return None;
        }
        let short_id = profile_id.and_then(|id| id.strip_prefix("agent:"));
        let matched = selector == "*"
            || profile_id.is_some_and(|id| selector == id)
            || short_id.is_some_and(|id| selector == id)
            || command.is_some_and(|cmd| selector == cmd);
        if !matched {
            return None;
        }
        let label = profile_id.or(command).unwrap_or("terminal");
        let temp = tempfile::Builder::new()
            .prefix("forge-pty-")
            .suffix(".jsonl")
            .tempfile()
            .ok()?;
        let (file, _) = temp.keep().ok()?;
        let (sender, receiver) = sync_channel::<Value>(32);
        let dropped = Arc::new(AtomicU64::new(0));
        let dropped_worker = dropped.clone();
        let closed = Arc::new(AtomicBool::new(false));
        let closed_worker = closed.clone();
        let start = Instant::now();
        std::thread::Builder::new()
            .name("forge-pty-trace".into())
            .spawn(move || {
                let mut writer = BufWriter::new(file);
                let mut written = 0;
                while let Ok(event) = receiver.recv() {
                    let Ok(mut line) = serde_json::to_vec(&event) else {
                        break;
                    };
                    line.push(b'\n');
                    if written + line.len() > LIMIT - 1024 {
                        let _ = writer.write_all(b"{\"kind\":\"limit_reached\"}\n");
                        break;
                    }
                    if writer
                        .write_all(&line)
                        .and_then(|_| writer.flush())
                        .is_err()
                    {
                        break;
                    }
                    written += line.len();
                }
                closed_worker.store(true, Ordering::Relaxed);
                let _ = writeln!(
                    writer,
                    "{}",
                    json!({"kind":"end","dropped":dropped_worker.load(Ordering::Relaxed)})
                );
                let _ = writer.flush();
            })
            .ok()?;
        let trace = Self {
            sender,
            start,
            sequence: Arc::new(AtomicU64::new(0)),
            dropped,
            closed,
            last_render: Arc::new(Mutex::new(None)),
        };
        trace.event(json!({"kind":"start","version":1,"pid":std::process::id(),"profile":label,"cols":cols,"rows":rows}));
        Some(trace)
    }

    fn event(&self, mut value: Value) {
        if self.closed.load(Ordering::Relaxed) {
            return;
        }
        value["seq"] = json!(self.sequence.fetch_add(1, Ordering::Relaxed));
        value["us"] = json!(self.start.elapsed().as_micros() as u64);
        value["dropped"] = json!(self.dropped.load(Ordering::Relaxed));
        if self.sender.try_send(value).is_err() {
            self.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub(super) fn raw(&self, bytes: &[u8], revision: u64) {
        if self.closed.load(Ordering::Relaxed) {
            return;
        }
        self.event(json!({"kind":"raw","revision":revision,"base64":STANDARD.encode(bytes)}));
    }

    pub(super) fn resize(&self, cols: u16, rows: u16, revision: u64) {
        self.event(json!({"kind":"resize","cols":cols,"rows":rows,"revision":revision}));
    }

    pub(super) fn parsed(&self, screen: &vt100::Screen, revision: u64) {
        if self.closed.load(Ordering::Relaxed) {
            return;
        }
        let (rows, cols) = screen.size();
        if usize::from(rows.get()) * usize::from(cols.get()) > MAX_CELLS {
            return;
        }
        self.event(
            json!({"kind":"parsed","revision":revision,"cols":cols.get(),"rows":rows.get(),
            "cursor":screen.cursor_position(),"text":screen.contents()}),
        );
    }

    pub(super) fn rendered(
        &self,
        snapshot: &super::snapshot::RenderSnapshot,
        frame: &mut ratatui::Frame<'_>,
        area: ratatui::layout::Rect,
    ) {
        if self.closed.load(Ordering::Relaxed)
            || usize::from(area.width) * usize::from(area.height) > MAX_CELLS
        {
            return;
        }
        let mut captured = Vec::with_capacity(area.height.into());
        let mut rendered = Vec::with_capacity(area.height.into());
        for y in 0..area.height {
            let mut row = String::new();
            for cell in snapshot.row(y.into()) {
                match cell {
                    Some(c) if c.is_wide_continuation() => {}
                    Some(c) if !c.contents().is_empty() => row.push_str(c.contents()),
                    _ => row.push(' '),
                }
            }
            captured.push(row);
            let mut row = String::new();
            for x in 0..area.width {
                row.push_str(frame.buffer_mut()[(area.x + x, area.y + y)].symbol());
            }
            rendered.push(row);
        }
        // Identical repeated UI paints are not useful for a text-corruption
        // diagnosis; retain different content even at the same revision.
        let mut hash = DefaultHasher::new();
        snapshot.parser_revision.hash(&mut hash);
        area.hash(&mut hash);
        snapshot.scrolled_back.hash(&mut hash);
        captured.hash(&mut hash);
        rendered.hash(&mut hash);
        if let Ok(mut last) = self.last_render.lock() {
            if *last == Some(hash.finish()) {
                return;
            }
            *last = Some(hash.finish());
        }
        self.event(json!({"kind":"render","revision":snapshot.parser_revision,"cols":area.width,"rows":area.height,
            "x":area.x,"y":area.y,"scrollback":snapshot.scrolled_back,
            "snapshot":captured,"rendered":rendered}));
    }
}
