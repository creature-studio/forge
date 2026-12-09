//! Ordered, bounded, parser-independent PTY event transport.
use crate::MAX_DATA;
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::VecDeque,
    sync::{mpsc::SyncSender, Arc, Condvar, Mutex},
    time::Duration,
};

const MAX_BYTES: usize = 1024 * 1024;
const MAX_EVENTS: usize = 4096;

#[derive(Debug)]
pub(crate) enum Event {
    Data(Arc<[u8]>),
    Resize { rows: u16, cols: u16 },
    Foreground(Option<i32>),
    Eof,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum StreamKind {
    Data,
    Resize { rows: u16, cols: u16 },
    Foreground(Option<i32>),
    Idle,
    Eof,
    Gap,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StreamInfo {
    pub next: u64,
    pub latest: u64,
    pub kind: StreamKind,
    pub chunks: Vec<u16>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CheckpointInfo {
    pub next: u64,
    pub title: Option<String>,
    pub discarded_rows: u64,
    pub protocol: crate::protocol::InputProtocol,
    pub cwd_report: Option<Vec<u8>>,
    #[serde(default)]
    pub program_status: crate::program_status::ProgramStatus,
    #[serde(default)]
    pub colors: crate::terminal_colors::TerminalColors,
    pub gate: crate::sync_gate::GateState,
    pub eof: bool,
}
#[derive(Default)]
struct Log {
    events: VecDeque<Arc<Event>>,
    end: u64,
    bytes: usize,
    byte_end: u64,
    eof: bool,
}
impl Log {
    fn append(&mut self, event: Arc<Event>) -> u64 {
        if let Event::Data(bytes) = &*event {
            self.bytes += bytes.len();
            self.byte_end += bytes.len() as u64;
        }
        self.eof |= matches!(&*event, Event::Eof);
        self.events.push_back(event);
        self.end += 1;
        while self.bytes > MAX_BYTES || self.events.len() > MAX_EVENTS {
            if let Some(event) = self.events.pop_front() {
                if let Event::Data(bytes) = &*event {
                    self.bytes -= bytes.len();
                }
            }
        }
        self.end
    }
    fn byte_packet(&self, after: u64) -> Result<(crate::OutputInfo, Vec<u8>)> {
        ensure!(after <= self.byte_end, "invalid output cursor");
        let base = self.byte_end - self.bytes as u64;
        let start = after.max(base);
        let remaining = (self.byte_end - start) as usize;
        let mut skip = (start - base) as usize;
        let mut first = 0;
        // A caught-up reader must not walk the entire retained history.
        // Locate near-tail cursors from the back; older cursors retain the
        // forward traversal. Metadata events do not consume byte offsets.
        if remaining == 0 {
            first = self.events.len();
        } else if remaining < skip {
            let mut tail = remaining;
            for (index, event) in self.events.iter().enumerate().rev() {
                if let Event::Data(bytes) = &**event {
                    if tail <= bytes.len() {
                        first = index;
                        skip = bytes.len() - tail;
                        break;
                    }
                    tail -= bytes.len();
                }
            }
        }
        let mut data = Vec::with_capacity(MAX_DATA.min(remaining));
        for event in self.events.iter().skip(first) {
            if let Event::Data(bytes) = &**event {
                if skip >= bytes.len() {
                    skip -= bytes.len();
                    continue;
                }
                let take = (MAX_DATA - data.len()).min(bytes.len() - skip);
                data.extend_from_slice(&bytes[skip..skip + take]);
                skip = 0;
                if data.len() == MAX_DATA {
                    break;
                }
            }
        }
        Ok((
            crate::OutputInfo {
                start,
                next: start + data.len() as u64,
                latest: self.byte_end,
                eof: self.eof,
                exit_code: None,
            },
            data,
        ))
    }
    fn packet(&self, after: u64) -> Result<(StreamInfo, Vec<u8>)> {
        ensure!(after <= self.end, "invalid stream cursor");
        let base = self.end - self.events.len() as u64;
        let mut next = after;
        let mut data = Vec::new();
        let mut chunks = Vec::new();
        let kind = if after < base {
            StreamKind::Gap
        } else if after == self.end {
            if self.eof {
                StreamKind::Eof
            } else {
                StreamKind::Idle
            }
        } else {
            let start = (after - base) as usize;
            match &*self.events[start] {
                Event::Data(_) => {
                    // Coalesce adjacent data records, never cross resize/EOF.
                    for event in self.events.iter().skip(start) {
                        let Event::Data(bytes) = &**event else {
                            break;
                        };
                        if data.len() + bytes.len() > MAX_DATA {
                            break;
                        }
                        chunks.push(bytes.len() as u16);
                        data.extend_from_slice(bytes);
                        next += 1;
                    }
                    StreamKind::Data
                }
                Event::Resize { rows, cols } => {
                    next += 1;
                    StreamKind::Resize {
                        rows: *rows,
                        cols: *cols,
                    }
                }
                Event::Foreground(owner) => {
                    next += 1;
                    StreamKind::Foreground(*owner)
                }
                Event::Eof => {
                    next += 1;
                    StreamKind::Eof
                }
            }
        };
        Ok((
            StreamInfo {
                next,
                latest: self.end,
                kind,
                chunks,
            },
            data,
        ))
    }
}
#[derive(Default)]
pub(crate) struct Stream {
    log: Mutex<Log>,
    ready: Condvar,
}
impl Stream {
    pub(crate) fn read_bytes(
        &self,
        after: u64,
        wait_ms: u64,
    ) -> Result<(crate::OutputInfo, Vec<u8>)> {
        let log = self.log.lock().unwrap();
        ensure!(after <= log.byte_end, "invalid output cursor");
        let (log, _) = self
            .ready
            .wait_timeout_while(log, Duration::from_millis(wait_ms.min(1000)), |l| {
                l.byte_end == after && !l.eof
            })
            .unwrap();
        log.byte_packet(after)
    }
    pub(crate) fn read(&self, after: u64, wait_ms: u64) -> Result<(StreamInfo, Vec<u8>)> {
        let log = self.log.lock().unwrap();
        ensure!(after <= log.end, "invalid stream cursor");
        let (log, _) = self
            .ready
            .wait_timeout_while(log, Duration::from_millis(wait_ms.min(1000)), |l| {
                l.end == after && !l.eof
            })
            .unwrap();
        log.packet(after)
    }
}
/// One serialized producer for kernel reads and resize events; the log is
/// published and its lock released before the bounded parser queue is touched.
pub(crate) struct Producer {
    pub(crate) stream: Arc<Stream>,
    pub(crate) parser: SyncSender<(u64, Arc<Event>)>,
    pub(crate) foreground: Option<i32>,
}
impl Producer {
    pub(crate) fn sync_owner(&mut self, owner: Option<i32>) -> Result<()> {
        if self.foreground != owner {
            self.publish(Event::Foreground(owner))?;
            self.foreground = owner;
        }
        Ok(())
    }
    pub(crate) fn publish(&self, event: Event) -> Result<()> {
        let event = Arc::new(event);
        let seq = {
            let mut log = self.stream.log.lock().unwrap();
            ensure!(!log.eof, "PTY output closed");
            log.append(event.clone())
        };
        self.stream.ready.notify_all();
        self.parser
            .send((seq, event))
            .map_err(|_| anyhow::anyhow!("terminal checkpoint worker stopped"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn byte_offsets_share_the_ordered_raw_ring() {
        let mut log = Log::default();
        for _ in 0..128 {
            log.append(Arc::new(Event::Data(Arc::from(vec![1; 8192]))));
        }
        log.append(Arc::new(Event::Resize { rows: 23, cols: 70 }));
        log.append(Arc::new(Event::Data(Arc::from(b"end".as_slice()))));
        let (info, bytes) = log.byte_packet(0).unwrap();
        assert_eq!(info.start, 8192);
        assert_eq!(bytes.len(), MAX_DATA);
        assert_eq!(info.latest, MAX_BYTES as u64 + 3);
        assert!(log.byte_packet(info.latest + 1).is_err());
    }
    #[test]
    fn byte_reads_match_reference_across_eviction_and_metadata() {
        let mut log = Log::default();
        let mut expected = Vec::new();
        for i in 0..(MAX_EVENTS + 50) {
            let bytes = vec![(i % 251) as u8; i % 17 + 1];
            expected.extend_from_slice(&bytes);
            log.append(Arc::new(Event::Data(Arc::from(bytes))));
            if i % 3 == 0 {
                log.append(Arc::new(Event::Resize { rows: 23, cols: 70 }));
            }
        }
        log.append(Arc::new(Event::Foreground(None)));
        log.append(Arc::new(Event::Eof));
        let base = expected.len() - log.bytes;
        for after in (0..=expected.len())
            .step_by(97)
            .chain(expected.len().saturating_sub(100)..=expected.len())
        {
            let start = after.max(base);
            let end = (start + MAX_DATA).min(expected.len());
            let (info, actual) = log.byte_packet(after as u64).unwrap();
            assert_eq!(info.start, start as u64);
            assert_eq!(info.next, end as u64);
            assert_eq!(actual, expected[start..end]);
            assert!(info.eof);
        }
    }
    #[test]
    fn data_is_batched_but_not_across_resize_and_gap_is_explicit() {
        let mut log = Log::default();
        for bytes in [b"ab".as_slice(), b"cd"] {
            log.append(Arc::new(Event::Data(Arc::from(bytes))));
        }
        log.append(Arc::new(Event::Resize { rows: 23, cols: 70 }));
        log.append(Arc::new(Event::Data(Arc::from(b"ef".as_slice()))));
        let (info, bytes) = log.packet(0).unwrap();
        assert_eq!(
            (info.next, info.kind, bytes),
            (2, StreamKind::Data, b"abcd".to_vec())
        );
        let (info, bytes) = log.packet(2).unwrap();
        assert_eq!(info.kind, StreamKind::Resize { rows: 23, cols: 70 });
        assert!(bytes.is_empty());
        for _ in 0..MAX_EVENTS {
            log.append(Arc::new(Event::Data(Arc::from(b"x".as_slice()))));
        }
        assert_eq!(log.packet(0).unwrap().0.kind, StreamKind::Gap);
        assert!(log.events.len() <= MAX_EVENTS);
    }
    #[test]
    fn raw_publish_does_not_wait_for_parser() {
        let stream = Arc::new(Stream::default());
        let (tx, rx) = std::sync::mpsc::sync_channel(0);
        let producer = Producer {
            stream: stream.clone(),
            parser: tx,
            foreground: None,
        };
        let thread = std::thread::spawn(move || {
            producer
                .publish(Event::Data(Arc::from(b"ready".as_slice())))
                .unwrap()
        });
        // The producer is blocked sending to the deliberately stalled parser.
        // Raw output is already visible to the client.
        let (info, data) = stream.read(0, 1000).unwrap();
        assert_eq!(info.next, 1);
        assert_eq!(data, b"ready");
        assert_eq!(rx.recv().unwrap().0, 1);
        thread.join().unwrap();
    }
}
