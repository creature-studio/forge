//! A frontend's read-only projection of the authoritative terminal. History
//! rows are shared by Arc; freezing a selection never copies every cell.
use crate::{state::decode_rows, Cell, FrameInfo, FrameRequest, Row, MAX_FRAME};
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryCursor {
    pub epoch: u64,
    pub end: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DisplayRequest {
    pub frame: FrameRequest,
    pub history: Option<HistoryCursor>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DisplayInfo {
    pub frame: FrameInfo,
    pub history_epoch: u64,
    pub history_base: u64,
    pub history_start: u64,
    pub history_end: u64,
    pub history_bytes: usize,
}

/// A presentation-only cache, never fed terminal output or input sequences.
#[derive(Debug, Clone)]
pub struct Display {
    info: DisplayInfo,
    history: Arc<Vec<Arc<Row>>>,
    live: Arc<Vec<Arc<Row>>>,
    offset: usize,
}

impl Display {
    pub fn request(previous: Option<&Self>, wait_ms: u64) -> DisplayRequest {
        DisplayRequest {
            frame: FrameRequest {
                after_revision: previous.map(|d| d.info.frame.view.revision),
                wait_ms,
                scrollback: 0,
                known_rows: previous.map_or_else(Vec::new, |d| d.info.frame.row_hashes.clone()),
            },
            history: previous.map(|d| HistoryCursor {
                epoch: d.info.history_epoch,
                end: d.info.history_end,
            }),
        }
    }

    /// Reject incomplete frames rather than showing a partly updated screen.
    pub fn apply(previous: Option<&Self>, info: DisplayInfo, bytes: &[u8]) -> Result<Self> {
        let v = &info.frame.view;
        ensure!(
            (1..=512).contains(&v.rows)
                && (1..=512).contains(&v.cols)
                && v.scrollback == 0
                && info.frame.row_hashes.len() == usize::from(v.rows),
            "invalid display dimensions"
        );
        ensure!(
            bytes.len() <= MAX_FRAME && info.history_bytes <= bytes.len(),
            "invalid display body"
        );
        ensure!(
            info.history_base <= info.history_start
                && info.history_start <= info.history_end
                && info.history_end - info.history_base <= 1000
                && info.history_end - info.history_base == v.scrollback_len as u64,
            "invalid history range"
        );
        let (history_data, screen_data) = bytes.split_at(info.history_bytes);
        let history_count = (info.history_end - info.history_start) as u16;
        let mut history = Vec::with_capacity(v.scrollback_len);
        if info.history_start > info.history_base {
            let old = previous
                .filter(|d| {
                    d.info.history_epoch == info.history_epoch
                        && d.info.frame.view.cols == v.cols
                        && d.info.history_base <= info.history_base
                        && d.info.history_end == info.history_start
                })
                .ok_or_else(|| anyhow::anyhow!("missing history prefix"))?;
            let first = (info.history_base - old.info.history_base) as usize;
            history.extend(old.history.iter().skip(first).cloned());
        }
        let decoded = decode_rows(history_count, v.cols, history_data)?;
        ensure!(
            decoded.len() == history_count as usize,
            "incomplete history suffix"
        );
        for (i, (index, row)) in decoded.into_iter().enumerate() {
            ensure!(index as usize == i, "unordered history suffix");
            history.push(Arc::new(row));
        }
        ensure!(history.len() == v.scrollback_len, "incomplete history");
        let mut changed = vec![None; v.rows as usize];
        for (index, row) in decode_rows(v.rows, v.cols, screen_data)? {
            changed[index as usize] = Some(Arc::new(row));
        }
        let live: Vec<_> = changed
            .into_iter()
            .enumerate()
            .map(|(i, row)| {
                if let Some(row) = row {
                    return Ok(row);
                }
                previous
                    .filter(|d| {
                        d.info.frame.view.cols == v.cols
                            && d.info.frame.row_hashes.get(i) == info.frame.row_hashes.get(i)
                    })
                    .and_then(|d| d.live.get(i).cloned())
                    .ok_or_else(|| anyhow::anyhow!("missing changed screen row"))
            })
            .collect::<Result<_>>()?;

        let offset = previous
            .filter(|d| {
                !v.alternate_screen
                    && !d.info.frame.view.alternate_screen
                    && d.info.history_epoch == info.history_epoch
                    && d.offset > 0
            })
            .map_or(0, |d| {
                info.history_end
                    .saturating_sub(d.info.history_end.saturating_sub(d.offset as u64))
                    as usize
            })
            .min(history.len());
        Ok(Self {
            info,
            history: Arc::new(history),
            live: Arc::new(live),
            offset,
        })
    }

    pub fn info(&self) -> &DisplayInfo {
        &self.info
    }
    pub fn scrollback(&self) -> usize {
        self.offset
    }
    pub fn scrollback_len(&self) -> usize {
        self.history.len()
    }
    pub fn set_scrollback(&mut self, offset: usize) {
        self.offset = offset.min(self.history.len());
    }
    pub fn base(&self) -> i64 {
        self.info.history_base as i64
    }
    pub fn row(&self, y: u16) -> Option<&Row> {
        if y >= self.info.frame.view.rows {
            return None;
        }
        let index = self.history.len() - self.offset + y as usize;
        if index < self.history.len() {
            self.history.get(index).map(Arc::as_ref)
        } else {
            self.live.get(index - self.history.len()).map(Arc::as_ref)
        }
    }
    pub fn cell(&self, y: u16, x: u16) -> Option<&Cell> {
        self.row(y)?.cells.get(x as usize)
    }
}
