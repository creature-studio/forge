//! Background terminal state for exact checkpoints and optional observation.
use crate::{DisplayInfo, DisplayRequest, MAX_DATA, MAX_FRAME};
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use std::hash::{Hash, Hasher};
use std::{num::NonZeroU16, sync::mpsc::SyncSender};

const SCROLLBACK: usize = 1000;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ViewRequest {
    /// Pages of one view must use the same revision; None starts a new view.
    pub revision: Option<u64>,
    pub scrollback: usize,
    pub start_row: u16,
    pub count: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ViewInfo {
    pub revision: u64,
    pub output_cursor: u64,
    pub rows: u16,
    pub cols: u16,
    pub scrollback: usize,
    pub scrollback_len: usize,
    pub next_row: u16,
    pub cursor: (u16, u16),
    pub hide_cursor: bool,
    pub cursor_style: String,
    pub alternate_screen: bool,
    pub application_keypad: bool,
    pub application_cursor: bool,
    pub bracketed_paste: bool,
    pub mouse_mode: String,
    pub mouse_encoding: String,
    pub title: Option<String>,
    pub reply_overflow: bool,
}

/// Colors: 0 = default, 1..256 = indexed 0..255, 0x1000000 | RGB = true color.
/// Flags: bold, dim, italic, underline, inverse, wide, wide continuation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cell(pub String, pub u32, pub u32, pub u8);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Row {
    pub wrapped: bool,
    pub cells: Vec<Cell>,
}
fn color(value: vt100::Color) -> u32 {
    match value {
        vt100::Color::Default => 0,
        vt100::Color::Idx(i) => u32::from(i) + 1,
        vt100::Color::Rgb(r, g, b) => {
            0x1000000 | (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b)
        }
    }
}

struct Callbacks {
    input: SyncSender<crate::InputPacket>,
    title: Option<String>,
    reply_overflow: bool,
    discarded: u64,
    cwd_report: Option<Vec<u8>>,
    program_status: crate::program_status::ProgramStatus,
    colors: crate::terminal_colors::TerminalColors,
    last_working: Option<u64>,
    // A local wake fence, not session identity or part of the checkpoint.
    wake_scope: u64,
}
impl Callbacks {
    fn boundary(&mut self) {
        self.last_working = None;
        self.wake_scope = self.wake_scope.wrapping_add(1);
    }

    fn native_query(&mut self, params: &[&[u8]]) -> bool {
        match self.program_status.observe(params) {
            crate::program_status::OscEvent::Query => true,
            crate::program_status::OscEvent::Boundary => {
                self.boundary();
                false
            }
            crate::program_status::OscEvent::Other => false,
        }
    }
}
impl vt100::Callbacks for Callbacks {
    fn full_reset(&mut self, _: &mut vt100::Screen) {
        self.program_status.full_reset();
        self.boundary();
    }
    fn unhandled_osc(&mut self, _: &mut vt100::Screen, params: &[&[u8]]) {
        if let Some(reply) = self.colors.osc(params) {
            if !reply.is_empty()
                && self
                    .input
                    .try_send(crate::InputPacket::Bytes(reply))
                    .is_err()
            {
                self.reply_overflow = true;
            }
        } else if self.native_query(params) {
            if self
                .input
                .try_send(crate::InputPacket::Bytes(
                    crate::program_status::QUERY_REPLY.to_vec(),
                ))
                .is_err()
            {
                self.reply_overflow = true;
            }
        } else if params.first() == Some(&&b"7"[..]) {
            self.cwd_report = params
                .get(1)
                .filter(|p| p.len() <= 8192)
                .map(|p| p.to_vec());
        }
        // Observe even a working→done pair received in one PTY read.
        if self.program_status.phase == Some(crate::program_status::Phase::Working) {
            self.last_working = Some(self.program_status.generation);
        }
    }
    fn on_scroll(&mut self, _: vt100::capture::RowContents<'_>, alternate: bool) {
        if !alternate {
            self.discarded += 1;
        }
    }
    fn set_window_title(&mut self, _: &mut vt100::Screen, title: &[u8]) {
        let title: String = String::from_utf8_lossy(title)
            .chars()
            .filter(|ch| !ch.is_control())
            .take(512)
            .collect();
        let title = title.trim();
        self.title = (!title.is_empty()).then(|| title.to_owned());
    }

    fn unhandled_csi(
        &mut self,
        screen: &mut vt100::Screen,
        i1: Option<u8>,
        i2: Option<u8>,
        params: &[&[u16]],
        c: char,
    ) {
        let Some(response) = csi_query_reply(i1, i2, params, c, screen.cursor_position()) else {
            return;
        };
        // Never block the reader waiting for a full PTY input queue.
        if self
            .input
            .try_send(crate::InputPacket::Bytes(response))
            .is_err()
        {
            self.reply_overflow = true;
        }
    }
}

/// Answers terminal identity/status queries for both local and hosted PTYs.
/// Only DA1's default parameter is a query. Private replies, other device
/// attributes and malformed parameter lists must not generate input.
pub fn csi_query_reply(
    i1: Option<u8>,
    i2: Option<u8>,
    params: &[&[u16]],
    action: char,
    cursor: (u16, u16),
) -> Option<Vec<u8>> {
    match (i1, i2, params, action) {
        (None, None, p, 'c') if p.is_empty() || p == [&[0u16][..]] => {
            // VT100 with advanced video. DA1 also terminates capability probes.
            Some(b"\x1b[?1;2c".to_vec())
        }
        (None, None, [p], 'n') if *p == [5] => Some(b"\x1b[0n".to_vec()),
        (None, None, [p], 't') if *p == [16] => Some(b"\x1b[6;16;8t".to_vec()),
        (None | Some(b'?'), None, [p], 'n') if *p == [6] => {
            let (row, col) = cursor;
            let prefix = if i1.is_some() { "?" } else { "" };
            Some(format!("\x1b[{prefix}{};{}R", row + 1, col + 1).into_bytes())
        }
        _ => None,
    }
}

/// Empty known_rows requests a full frame. Subsequent requests send the
/// last successfully applied row digests; only changed rows are returned.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FrameRequest {
    pub after_revision: Option<u64>,
    pub wait_ms: u64,
    pub scrollback: usize,
    pub known_rows: Vec<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FrameInfo {
    pub view: ViewInfo,
    /// OSC status sampled at the same revision as the visible terminal.
    #[serde(default)]
    pub program_status: crate::program_status::ProgramStatus,
    pub row_hashes: Vec<String>,
    pub eof: bool,
    pub exit_code: Option<u32>,
}

/// Each changed row is (row index: u16 BE, wrapped: u8, then cols cells).
/// Each cell is (flags:u8, fg:u32 BE, bg:u32 BE, UTF-8 length:u8, bytes).
/// No ANSI replay or JSON serialization for the hot rendering path.
pub fn decode_frame(info: &FrameInfo, bytes: &[u8]) -> Result<Vec<(u16, Row)>> {
    decode_rows(info.view.rows, info.view.cols, bytes)
}
pub(crate) fn decode_rows(rows: u16, cols: u16, mut bytes: &[u8]) -> Result<Vec<(u16, Row)>> {
    fn take<'a>(bytes: &mut &'a [u8], n: usize) -> Result<&'a [u8]> {
        ensure!(bytes.len() >= n, "truncated screen frame");
        let (head, tail) = bytes.split_at(n);
        *bytes = tail;
        Ok(head)
    }
    ensure!(
        rows <= 1000 && cols <= 512 && bytes.len() <= MAX_FRAME,
        "invalid frame dimensions"
    );
    let mut result = Vec::new();
    let mut seen = vec![false; rows as usize];
    while !bytes.is_empty() {
        let row = u16::from_be_bytes(take(&mut bytes, 2)?.try_into().unwrap());
        ensure!(row < rows && !seen[row as usize], "invalid frame row");
        seen[row as usize] = true;
        let wrapped = take(&mut bytes, 1)?[0] != 0;
        let mut cells = Vec::with_capacity(cols as usize);
        for _ in 0..cols {
            let flags = take(&mut bytes, 1)?[0];
            let fg = u32::from_be_bytes(take(&mut bytes, 4)?.try_into().unwrap());
            let bg = u32::from_be_bytes(take(&mut bytes, 4)?.try_into().unwrap());
            let len = take(&mut bytes, 1)?[0] as usize;
            ensure!(len <= 22, "invalid terminal cell length");
            let text = std::str::from_utf8(take(&mut bytes, len)?)?.to_owned();
            cells.push(Cell(text, fg, bg, flags));
        }
        result.push((row, Row { wrapped, cells }));
    }
    Ok(result)
}
fn cell_parts(c: &vt100::Cell) -> (&str, u32, u32, u8) {
    let flags = (c.bold() as u8)
        | ((c.dim() as u8) << 1)
        | ((c.italic() as u8) << 2)
        | ((c.underline() as u8) << 3)
        | ((c.inverse() as u8) << 4)
        | ((c.is_wide() as u8) << 5)
        | ((c.is_wide_continuation() as u8) << 6);
    (c.contents(), color(c.fgcolor()), color(c.bgcolor()), flags)
}
fn encode_row(screen: &vt100::Screen, index: u16, cols: u16, row: &mut Vec<u8>) {
    row.push(screen.row_wrapped(index) as u8);
    for col in 0..cols {
        let (text, fg, bg, flags) = screen
            .cell(index, col)
            .map(cell_parts)
            .unwrap_or(("", 0, 0, 0));
        row.push(flags);
        row.extend(fg.to_be_bytes());
        row.extend(bg.to_be_bytes());
        row.push(text.len() as u8);
        row.extend(text.as_bytes());
    }
}

/// Cold, immutable terminal state. Uses the existing exact snapshot wire
/// format; compression is an internal storage detail, never a new protocol.
pub(crate) struct Archive {
    pub(crate) info: crate::CheckpointInfo,
    revision: u64,
    history_epoch: u64,
    reply_overflow: bool,
    bytes: Box<[u8]>,
    original_len: usize,
}
impl Archive {
    pub(crate) fn sizes(&self) -> (usize, usize) {
        (self.bytes.len(), self.original_len)
    }
    pub(crate) fn decode(&self) -> Result<Vec<u8>> {
        use std::io::Read;
        let mut bytes = Vec::with_capacity(self.original_len);
        flate2::read::DeflateDecoder::new(&self.bytes[..])
            .take(self.original_len as u64 + 1)
            .read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() == self.original_len,
            "invalid archived checkpoint length"
        );
        Ok(bytes)
    }
    pub(crate) fn restore(&self) -> Result<Terminal> {
        let (input, _receiver) = std::sync::mpsc::sync_channel(0);
        let callbacks = Callbacks {
            input,
            title: self.info.title.clone(),
            reply_overflow: self.reply_overflow,
            discarded: self.info.discarded_rows,
            cwd_report: self.info.cwd_report.clone(),
            program_status: self.info.program_status,
            wake_scope: 0,
            last_working: None, // Replayed output is not proof of a live submission.
            colors: self.info.colors.clone(),
        };
        Ok(Terminal {
            parser: vt100::Parser::import_snapshot(&self.decode()?, callbacks)?,
            revision: self.revision,
            history_epoch: self.history_epoch,
            protocol: self.info.protocol.clone(),
            gate: crate::sync_gate::FrameGate::restore(self.info.gate),
            row_digests: RowDigestCache::default(),
        })
    }
}
// Bounded cache of digests, not encoded frame copies. Stamps are global
// content identities; width also affects encoding for partially filled rows.
#[derive(Default)]
struct RowDigestCache {
    width: u16,
    rows: Vec<(u64, String)>,
}
pub(crate) struct Terminal {
    parser: vt100::Parser<Callbacks>,
    revision: u64,
    history_epoch: u64,
    protocol: crate::protocol::InputProtocol,
    gate: crate::sync_gate::FrameGate,
    row_digests: RowDigestCache,
}
impl Terminal {
    pub(crate) fn new(rows: u16, cols: u16, input: SyncSender<crate::InputPacket>) -> Self {
        Self {
            parser: vt100::Parser::new_with_callbacks(
                NonZeroU16::new(rows).unwrap(),
                NonZeroU16::new(cols).unwrap(),
                SCROLLBACK,
                Callbacks {
                    input,
                    title: None,
                    reply_overflow: false,
                    discarded: 0,
                    cwd_report: None,
                    program_status: Default::default(),
                    colors: Default::default(),
                    last_working: None,
                    wake_scope: 0,
                },
            ),
            revision: 1,
            history_epoch: 1,
            protocol: crate::protocol::InputProtocol::default(),
            gate: crate::sync_gate::FrameGate::default(),
            row_digests: RowDigestCache::default(),
        }
    }
    pub(crate) fn set_colors(&mut self, colors: crate::terminal_colors::TerminalColors) {
        self.parser.callbacks_mut().colors = colors;
    }
    pub(crate) fn set_shell_owner(&mut self, owner: Option<i32>) {
        self.protocol = crate::protocol::InputProtocol::with_shell_owner(owner);
    }
    pub(crate) fn sync_foreground(&mut self, owner: Option<i32>) {
        if self.protocol.sync(&mut self.parser, owner) {
            self.gate = crate::sync_gate::FrameGate::default();
            self.history_epoch += 1;
            self.revision += 1;
        }
    }
    pub(crate) fn image_paste_mode(&self, cwd: &std::path::Path) -> bool {
        crate::image_composer::accepts(self.parser.screen(), cwd)
    }
    pub(crate) fn has_mouse_lease(&self, owner: Option<i32>) -> bool {
        self.protocol.has_mouse_lease(&self.parser, owner)
    }
    pub(crate) fn process(&mut self, data: &[u8]) {
        self.gate.accept(data);
        let before = self.parser.screen().alternate_screen();
        let before_len = self.parser.screen().scrollback_len();
        let before_end = self.parser.callbacks().discarded + before_len as u64;
        self.protocol
            .output(&mut self.parser, self.protocol.foreground(), data);
        let after = self.parser.screen();
        let end = self.parser.callbacks().discarded + after.scrollback_len() as u64;
        if before != after.alternate_screen() || end < before_end {
            self.history_epoch += 1;
        }
        self.revision += 1;
    }
    pub(crate) fn resize(&mut self, rows: u16, cols: u16) {
        self.history_epoch += 1;
        self.parser.set_size(
            NonZeroU16::new(rows).unwrap(),
            NonZeroU16::new(cols).unwrap(),
        );
        self.revision += 1;
    }
    pub(crate) fn capture_checkpoint(
        &self,
        next: u64,
        eof: bool,
    ) -> (crate::CheckpointInfo, vt100::Snapshot) {
        (
            self.checkpoint_info(next, eof),
            self.parser.capture_snapshot(),
        )
    }
    fn checkpoint_info(&self, next: u64, eof: bool) -> crate::CheckpointInfo {
        let callbacks = self.parser.callbacks();
        crate::CheckpointInfo {
            next,
            title: callbacks.title.clone(),
            discarded_rows: callbacks.discarded,
            protocol: self.protocol.clone(),
            cwd_report: callbacks.cwd_report.clone(),
            program_status: callbacks.program_status.at_end(eof),
            colors: callbacks.colors.clone(),
            gate: self.gate.checkpoint(),
            eof,
        }
    }
    pub(crate) fn archive(&self, next: u64) -> Result<Archive> {
        let mut info = self.checkpoint_info(next, true);
        // No more updates can arrive; an expired synchronized frame must not
        // hide the final screen from an attaching frontend.
        info.gate = crate::sync_gate::FrameGate::default().checkpoint();
        // A final state needs neither a grid clone nor a full uncompressed
        // buffer. Batch the serializer's small writes before deflation.
        let encoder = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::fast());
        let mut buffered = std::io::BufWriter::with_capacity(64 * 1024, encoder);
        self.parser.write_snapshot(&mut buffered)?;
        let mut encoder = buffered.into_inner().map_err(|e| e.into_error())?;
        encoder.try_finish()?;
        let original_len = usize::try_from(encoder.total_in())?;
        ensure!(original_len <= MAX_FRAME, "archived checkpoint too large");
        let bytes = encoder.finish()?;
        Ok(Archive {
            info,
            revision: self.revision,
            history_epoch: self.history_epoch,
            reply_overflow: self.parser.callbacks().reply_overflow,
            bytes: bytes.into_boxed_slice(),
            original_len,
        })
    }

    pub(crate) fn wake_scope(&self) -> u64 {
        self.parser.callbacks().wake_scope
    }
    pub(crate) fn wake_status(&self) -> (crate::program_status::ProgramStatus, Option<u64>) {
        let cb = self.parser.callbacks();
        (cb.program_status, cb.last_working)
    }
    pub(crate) fn revision(&self) -> u64 {
        self.revision
    }

    fn capture<T>(
        &mut self,
        scrollback: usize,
        output_cursor: u64,
        render: impl FnOnce(&vt100::Screen, u16, u16) -> Result<(u16, T)>,
    ) -> Result<(ViewInfo, T)> {
        let cb = self.parser.callbacks();
        let title = cb.title.clone();
        let reply_overflow = cb.reply_overflow;
        let screen = self.parser.screen_mut();
        let (rows, cols) = screen.size();
        let (rows, cols) = (rows.get(), cols.get());
        let cursor = screen.cursor_position();
        let alternate_screen = screen.alternate_screen();
        let scrollback_len = screen.scrollback_len().min(screen.scrollback_capacity());
        screen.set_scrollback(scrollback.min(scrollback_len));
        let offset = screen.scrollback();
        let result = render(screen, rows, cols);
        // Viewport is a client property; never leave the authoritative parser scrolled.
        screen.set_scrollback(0);
        let (next_row, data) = result?;
        Ok((
            ViewInfo {
                revision: self.revision,
                output_cursor,
                rows,
                cols,
                scrollback: offset,
                scrollback_len,
                next_row,
                cursor,
                hide_cursor: screen.hide_cursor() || offset != 0,
                cursor_style: format!("{:?}", screen.cursor_style()),
                alternate_screen,
                application_keypad: screen.application_keypad(),
                application_cursor: screen.application_cursor(),
                bracketed_paste: screen.bracketed_paste(),
                mouse_mode: format!("{:?}", screen.mouse_protocol_mode()),
                mouse_encoding: format!("{:?}", screen.mouse_protocol_encoding()),
                title,
                reply_overflow,
            },
            data,
        ))
    }

    pub(crate) fn view(
        &mut self,
        req: ViewRequest,
        output_cursor: u64,
    ) -> Result<(ViewInfo, Vec<u8>)> {
        ensure!(
            req.revision.is_none_or(|r| r == self.revision),
            "terminal view changed; restart snapshot"
        );
        self.capture(req.scrollback, output_cursor, |screen, rows, cols| {
            ensure!(req.start_row < rows && req.count > 0, "invalid view range");
            let mut encoded = vec![b'['];
            let mut next = req.start_row;
            let end = rows.min(req.start_row.saturating_add(req.count.min(16)));
            while next < end {
                let cells = (0..cols)
                    .map(|col| {
                        let (text, fg, bg, flags) = screen
                            .cell(next, col)
                            .map(cell_parts)
                            .unwrap_or(("", 0, 0, 0));
                        Cell(text.to_owned(), fg, bg, flags)
                    })
                    .collect();
                let row = serde_json::to_vec(&Row {
                    wrapped: screen.row_wrapped(next),
                    cells,
                })?;
                let comma = usize::from(next != req.start_row);
                if encoded.len() + comma + row.len() + 1 > MAX_DATA {
                    ensure!(next != req.start_row, "one terminal row exceeds frame size");
                    break;
                }
                if comma != 0 {
                    encoded.push(b',');
                }
                encoded.extend(row);
                next += 1;
            }
            encoded.push(b']');
            Ok((next, encoded))
        })
    }

    /// One revision contains both the visible grid and a contiguous history suffix.
    pub(crate) fn display(
        &mut self,
        mut req: DisplayRequest,
        output_cursor: u64,
        eof: bool,
        exit_code: Option<u32>,
    ) -> Result<(DisplayInfo, Vec<u8>)> {
        req.frame.scrollback = 0;
        let screen = self.parser.screen();
        let base = if screen.alternate_screen() {
            0
        } else {
            self.parser.callbacks().discarded
        };
        let len = screen.scrollback_len().min(screen.scrollback_capacity());
        let end = base + len as u64;
        let start = req
            .history
            .filter(|c| c.epoch == self.history_epoch && (base..=end).contains(&c.end))
            .map_or(base, |c| c.end);
        let epoch = self.history_epoch;
        let (frame, visible) = self.frame(req.frame, output_cursor, eof, exit_code)?;
        let screen = self.parser.screen_mut();
        let (height, width) = screen.size();
        let (height, width) = (height.get() as usize, width.get());
        let mut history = Vec::new();
        let first = (start - base) as usize;
        let result = (|| {
            let mut last_top = None;
            for index in first..len {
                let top = index / height * height;
                if last_top != Some(top) {
                    screen.set_scrollback(len - top);
                    last_top = Some(top);
                }
                history.extend(((index - first) as u16).to_be_bytes());
                encode_row(screen, (index - top) as u16, width, &mut history);
                ensure!(
                    history.len() + visible.len() <= MAX_FRAME,
                    "display frame too large"
                );
            }
            Ok(())
        })();
        screen.set_scrollback(0);
        result?;
        let history_bytes = history.len();
        history.extend(visible);
        Ok((
            DisplayInfo {
                frame,
                history_epoch: epoch,
                history_base: base,
                history_start: start,
                history_end: end,
                history_bytes,
            },
            history,
        ))
    }

    pub(crate) fn frame(
        &mut self,
        req: FrameRequest,
        output_cursor: u64,
        eof: bool,
        exit_code: Option<u32>,
    ) -> Result<(FrameInfo, Vec<u8>)> {
        ensure!(req.known_rows.len() <= 512, "too many row digests");
        // Temporarily move the small cache out so capture can borrow the
        // parser mutably. Restore it even if the request exceeds MAX_FRAME.
        let mut cache = std::mem::take(&mut self.row_digests);
        let result = self.capture(req.scrollback, output_cursor, |screen, rows, cols| {
            if cache.width != cols {
                cache.rows.clear();
                cache.width = cols;
            }
            cache.rows.resize_with(usize::from(rows), Default::default);
            let mut hashes = Vec::with_capacity(rows as usize);
            let mut data = Vec::new();
            let mut row = Vec::with_capacity(cols as usize * 12 + 1);
            let mut visible = screen.visible_rows();
            for index in 0..rows {
                let entry = &mut cache.rows[usize::from(index)];
                let stamp = visible.next().map_or(0, |row| row.stamp());
                let known = req.known_rows.get(usize::from(index));
                if stamp != 0 && entry.0 == stamp && known == Some(&entry.1) {
                    hashes.push(entry.1.clone());
                    continue;
                }
                row.clear();
                encode_row(screen, index, cols, &mut row);
                let mut hasher = std::collections::hash_map::DefaultHasher::new();
                row.hash(&mut hasher);
                let digest = format!("{:016x}", hasher.finish());
                *entry = (stamp, digest.clone());
                if known != Some(&digest) {
                    ensure!(
                        data.len() + row.len() + 2 <= MAX_FRAME,
                        "screen frame too large"
                    );
                    data.extend(index.to_be_bytes());
                    data.extend(&row);
                }
                hashes.push(digest);
            }
            Ok((rows, (hashes, data)))
        });
        self.row_digests = cache;
        let (view, (row_hashes, bytes)) = result?;
        Ok((
            FrameInfo {
                view,
                program_status: self
                    .parser
                    .callbacks()
                    .program_status
                    .at_end(eof || exit_code.is_some()),
                row_hashes,
                eof,
                exit_code,
            },
            bytes,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn view(t: &mut Terminal, scrollback: usize) -> (ViewInfo, Vec<Row>) {
        let (meta, data) = t
            .view(
                ViewRequest {
                    revision: None,
                    scrollback,
                    start_row: 0,
                    count: 16,
                },
                42,
            )
            .unwrap();
        (meta, serde_json::from_slice(&data).unwrap())
    }
    fn text(rows: &[Row]) -> String {
        rows.iter()
            .flat_map(|r| r.cells.iter())
            .map(|c| c.0.as_str())
            .collect()
    }
    #[test]
    #[ignore = "manual Release benchmark: runtime frame and history observation"]
    fn benchmark_runtime_observation() {
        use std::{hint::black_box, time::Instant};
        for (height, width) in [(50, 200), (200, 240), (512, 512)] {
            let (tx, _rx) = std::sync::mpsc::sync_channel(16);
            let mut t = Terminal::new(height, width, tx);
            for i in 0..1600 {
                t.process(
                    format!(
                        "{i:06} {} 中文e\u{301}\r\n",
                        "ordinary output ".repeat(width as usize / 18)
                    )
                    .as_bytes(),
                );
            }
            let req = FrameRequest {
                after_revision: None,
                wait_ms: 0,
                scrollback: 0,
                known_rows: vec![],
            };
            let (info, full) = t.frame(req.clone(), 42, false, None).unwrap();
            let known = FrameRequest {
                known_rows: info.row_hashes.clone(),
                ..req.clone()
            };
            let scrolled = FrameRequest {
                scrollback: 500,
                ..req.clone()
            };
            for (name, request, rounds) in [
                ("full", req, 50),
                ("unchanged", known, 50),
                ("history", scrolled, 50),
            ] {
                let mut times = Vec::new();
                let mut size = 0;
                for _ in 0..5 {
                    let start = Instant::now();
                    for _ in 0..rounds {
                        let (meta, bytes) = t.frame(request.clone(), 42, false, None).unwrap();
                        size = bytes.len();
                        black_box(meta);
                        black_box(bytes);
                    }
                    times.push(start.elapsed());
                }
                times.sort();
                if name == "unchanged" {
                    assert_eq!(size, 0);
                }
                if name == "full" {
                    assert_eq!(size, full.len());
                }
                println!(
                    "{width}x{height} {name}: {:.3} us/frame, {size} bytes",
                    times[2].as_secs_f64() * 1e6 / f64::from(rounds)
                );
            }
        }
    }

    #[test]
    fn archived_state_preserves_exact_checkpoint_and_observations() {
        let (tx, _) = std::sync::mpsc::sync_channel(16);
        let mut t = Terminal::new(12, 80, tx);
        t.process("history-宽字符\r\n".repeat(1500).as_bytes());
        t.process(b"\x1b]4;1;#c18740\x07\x1b]11;#300a25\x07");
        t.process(b"\x1b[?1049h\x1b[31mALT\x1b]2;archive-title\x07\x1b[3");
        let original = t.parser.export_snapshot().unwrap();
        let archive = t.archive(123).unwrap();
        assert_eq!(archive.decode().unwrap(), original);
        assert!(archive.sizes().0 < archive.sizes().1 / 10);
        assert!(archive.info.eof);
        assert_eq!(archive.info.next, 123);
        let mut restored = archive.restore().unwrap();
        assert_eq!(
            restored.parser.callbacks().colors,
            t.parser.callbacks().colors
        );
        assert_eq!(
            restored.parser.callbacks().colors.index(1),
            Some([193, 135, 64])
        );
        let (a, rows_a) = view(&mut t, 0);
        let (b, rows_b) = view(&mut restored, 0);
        assert_eq!(rows_a, rows_b);
        assert_eq!(a.title, b.title);
        assert_eq!(a.revision, b.revision);
        assert!(b.alternate_screen);
        t.process(b"2mEND\x1b[?1049l");
        restored.process(b"2mEND\x1b[?1049l");
        assert_eq!(
            t.parser.export_snapshot().unwrap(),
            restored.parser.export_snapshot().unwrap()
        );
        assert_eq!(view(&mut t, 1000).1, view(&mut restored, 1000).1);
    }
    #[test]
    fn alternate_screen_and_history_are_authoritative() {
        let (tx, _) = std::sync::mpsc::sync_channel(16);
        let mut t = Terminal::new(4, 20, tx);
        t.process(b"first\r\nsecond\r\nthird\r\nfourth\r\nfifth");
        let (meta, rows) = view(&mut t, 1);
        assert!(meta.scrollback_len >= 1);
        assert!(text(&rows).contains("first"));
        t.process(b"\x1b[?1049h\x1b[2J\x1b[H\x1b[31mALT\x1b[?25l\x1b[?2004h\x1b]2;agent-title\x07");
        let (meta, rows) = view(&mut t, 0);
        assert!(meta.alternate_screen && meta.hide_cursor && meta.bracketed_paste);
        assert_eq!(meta.title.as_deref(), Some("agent-title"));
        assert!(text(&rows).contains("ALT"));
        assert_eq!(rows[0].cells[0].1, 2);
        t.process(b"\x1b[?1049l");
        let (meta, rows) = view(&mut t, 0);
        assert!(!meta.alternate_screen);
        assert!(text(&rows).contains("fifth"));
        assert!(!text(&rows).contains("ALT"));
    }
    #[test]
    #[ignore = "release microbenchmark; use --release --ignored --nocapture"]
    fn benchmark_raw_vs_diff() {
        use std::{hint::black_box, time::Instant};
        const N: usize = 5000;
        let (tx, _) = std::sync::mpsc::sync_channel(16);
        let mut server = Terminal::new(40, 120, tx);
        let mut client = vt100::Parser::new(40.try_into().unwrap(), 120.try_into().unwrap(), 1000);
        let updates = (0..N)
            .map(|i| format!("\x1b[10;10H{:08}", i).into_bytes())
            .collect::<Vec<_>>();
        let mut hashes = Vec::new();
        let start = Instant::now();
        let mut diff_bytes = 0;
        for data in &updates {
            server.process(data);
            let (info, body) = server
                .frame(
                    FrameRequest {
                        after_revision: None,
                        wait_ms: 0,
                        scrollback: 0,
                        known_rows: hashes,
                    },
                    0,
                    false,
                    None,
                )
                .unwrap();
            diff_bytes += body.len();
            black_box(decode_frame(&info, &body).unwrap());
            hashes = info.row_hashes;
        }
        let diff_time = start.elapsed();
        let (tx, _) = std::sync::mpsc::sync_channel(16);
        let mut server = Terminal::new(40, 120, tx);
        let start = Instant::now();
        let mut raw_bytes = 0;
        for data in &updates {
            server.process(data);
            client.process(black_box(data));
            raw_bytes += data.len();
        }
        let raw_time = start.elapsed();
        assert_eq!(
            server.parser.screen().state_formatted(),
            client.screen().state_formatted()
        );
        println!(
            "N={N}, screen=120x40, raw={raw_time:?}, diff={diff_time:?}, raw_body={raw_bytes}, diff_body={diff_bytes}"
        );
        println!(
            "CPU-path ratio {:.2}x; payload ratio {:.2}x",
            diff_time.as_secs_f64() / raw_time.as_secs_f64(),
            diff_bytes as f64 / raw_bytes as f64
        );
        // Snapshot cost measured separately from the interactive output path.
        let start = Instant::now();
        let mut checkpoint = Vec::new();
        for _ in 0..100 {
            checkpoint = black_box(server.parser.export_snapshot().unwrap());
        }
        println!(
            "empty-history 120x40 snapshot {} bytes, encode avg {:?}",
            checkpoint.len(),
            start.elapsed() / 100
        );
    }
    #[test]
    fn cached_frame_matches_fresh_encoding_across_viewports_and_clients() {
        let (tx, _rx) = std::sync::mpsc::sync_channel(16);
        let mut t = Terminal::new(8, 24, tx);
        t.process("same 中文e\u{301}\r\n".repeat(90).as_bytes());
        let mut known = Vec::new();
        for step in 0..28 {
            match step {
                4 => t.process(b"\x1b[3;4Hchanged\x1b[31mred"),
                8 => t.resize(12, 31),
                12 => t.process(b"\x1b[?1049h\x1b[Halternate"),
                16 => t.process(b"\x1b[?1049l"),
                20 => t.resize(6, 12),
                24 => t.process(b"\x1b[3J"),
                _ => {}
            }
            let scrollback = if step % 4 >= 2 { 10 } else { 0 };
            // Multiple clients may have missing or stale row digests.
            let request = FrameRequest {
                after_revision: None,
                wait_ms: 0,
                scrollback,
                known_rows: if step % 7 == 0 {
                    Vec::new()
                } else {
                    known.clone()
                },
            };
            let (cached, cached_bytes) = t.frame(request.clone(), 42, false, None).unwrap();
            let cache = std::mem::take(&mut t.row_digests);
            let (fresh, fresh_bytes) = t.frame(request, 42, false, None).unwrap();
            t.row_digests = cache;
            assert_eq!(cached.row_hashes, fresh.row_hashes, "step {step}");
            assert_eq!(cached_bytes, fresh_bytes, "step {step}");
            assert_eq!(
                serde_json::to_value(&cached).unwrap(),
                serde_json::to_value(&fresh).unwrap()
            );
            known = cached.row_hashes;

            // Direct indexed cell lookup must equal the original iterator
            // for every visible row, including history/live boundaries.
            let screen = t.parser.screen_mut();
            screen.set_scrollback(scrollback);
            let (rows, cols) = screen.size();
            let visible: Vec<_> = screen.visible_rows().collect();
            for y in 0..rows.get() {
                for x in 0..cols.get() {
                    let direct = screen.cell(y, x);
                    let iter = visible.get(y as usize).and_then(|row| row.cell(x));
                    assert_eq!(direct, iter, "step {step}, {y}:{x}");
                }
            }
            assert!(screen.cell(rows.get(), 0).is_none());
            screen.set_scrollback(0);
        }
    }

    #[test]
    fn binary_frames_only_send_changed_rows() {
        let (tx, _) = std::sync::mpsc::sync_channel(16);
        let mut t = Terminal::new(24, 80, tx);
        t.process("hello\r\n世界".as_bytes());
        let request = |known_rows| FrameRequest {
            after_revision: None,
            wait_ms: 0,
            scrollback: 0,
            known_rows,
        };
        let (first, full) = t.frame(request(Vec::new()), 0, false, None).unwrap();
        let original = decode_frame(&first, &full).unwrap();
        assert_eq!(original.len(), 24);
        assert!(original[1].1.cells[0].3 & 32 != 0);
        assert!(original[1].1.cells[1].3 & 64 != 0);
        let (_, same) = t
            .frame(request(first.row_hashes.clone()), 0, false, None)
            .unwrap();
        assert!(same.is_empty());
        t.process(b"\x1b[3;1Hchanged");
        let (next, diff) = t.frame(request(first.row_hashes), 10, false, None).unwrap();
        let changed = decode_frame(&next, &diff).unwrap();
        assert_eq!(changed.len(), 1);
        assert_eq!(changed[0].0, 2);
        assert!(diff.len() * 20 < full.len());
        assert!(decode_frame(&next, &diff[..diff.len() - 1]).is_err());
    }
    #[test]
    fn program_status_follows_frame_revision_even_without_printed_text() {
        let (tx, _rx) = std::sync::mpsc::sync_channel(16);
        let mut terminal = Terminal::new(8, 20, tx);
        let frame = |terminal: &mut Terminal| {
            terminal
                .frame(
                    FrameRequest {
                        after_revision: None,
                        wait_ms: 0,
                        scrollback: 0,
                        known_rows: vec![],
                    },
                    0,
                    false,
                    None,
                )
                .unwrap()
                .0
        };
        terminal.process(b"\x1b]7501;state=blocked:kind=auth\x07");
        let blocked = frame(&mut terminal);
        assert_eq!(
            blocked.program_status.phase,
            Some(crate::program_status::Phase::Blocked)
        );
        terminal.process(b"\x1b]7501;state=idle\x07");
        let idle = frame(&mut terminal);
        assert_eq!(
            idle.program_status.phase,
            Some(crate::program_status::Phase::Idle)
        );
        assert_ne!(idle.view.revision, blocked.view.revision);
    }

    #[test]
    fn native_status_probe_ends_with_primary_device_attributes() {
        let (tx, rx) = std::sync::mpsc::sync_channel(8);
        let mut t = Terminal::new(8, 20, tx);
        t.process(b"\x1b]7501;?\x1b\\\x1b[");
        assert!(
            matches!(rx.try_recv().unwrap(), crate::InputPacket::Bytes(b)
            if b == crate::program_status::QUERY_REPLY)
        );
        assert!(rx.try_recv().is_err());
        t.process(b"c\x1b[0c");
        for _ in 0..2 {
            assert!(
                matches!(rx.try_recv().unwrap(), crate::InputPacket::Bytes(b)
                if b == b"\x1b[?1;2c")
            );
        }
        // Do not answer secondary/tertiary DA, reply packets or malformed DA1.
        t.process(b"\x1b[>c\x1b[=c\x1b[?1;2c\x1b[1c\x1b[0;0c\x1b[0:0c");
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn revision_conflicts_and_detached_query() {
        let (tx, rx) = std::sync::mpsc::sync_channel(16);
        let mut t = Terminal::new(8, 20, tx);
        let (before, _) = view(&mut t, 0);
        t.process(b"\x1b[3;4H\x1b[6n");
        assert!(
            matches!(rx.try_recv().unwrap(), crate::InputPacket::Bytes(b) if b == b"\x1b[3;4R")
        );
        assert!(t
            .view(
                ViewRequest {
                    revision: Some(before.revision),
                    scrollback: 0,
                    start_row: 0,
                    count: 1
                },
                0
            )
            .is_err());
    }
}

#[cfg(test)]
#[path = "native_status_contract.rs"]
mod native_status_contract;
