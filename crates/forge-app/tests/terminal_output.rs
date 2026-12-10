//! Regression coverage for the bounded ANSI draw batch in ratatui-crossterm.
#![cfg(unix)]
use ratatui::{
    backend::{Backend, CrosstermBackend},
    buffer::Cell,
    style::{Color, Modifier},
};
use std::io::{self, Write};

#[derive(Default)]
struct Writer {
    bytes: Vec<u8>,
    writes: usize,
    flushes: usize,
    max_request: usize,
    partial: Option<usize>,
    fail_after: Option<usize>,
}

impl Write for Writer {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.writes += 1;
        self.max_request = self.max_request.max(data.len());
        if self
            .fail_after
            .is_some_and(|limit| self.bytes.len() >= limit)
        {
            return Err(io::Error::new(io::ErrorKind::BrokenPipe, "fixture closed"));
        }
        let n = self.partial.unwrap_or(data.len()).min(data.len());
        self.bytes.extend_from_slice(&data[..n]);
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.flushes += 1;
        Ok(())
    }
}

fn cells() -> Vec<Cell> {
    (0..20_000)
        .map(|i| {
            let mut cell = Cell::new(if i % 2 == 0 { "a" } else { "b" });
            cell.fg = Color::Rgb((i % 251) as u8, 8, 13);
            cell.bg = Color::Indexed((i % 8) as u8);
            cell.modifier = if i % 3 == 0 {
                Modifier::BOLD
            } else {
                Modifier::ITALIC
            };
            cell
        })
        .collect()
}

fn draw(backend: &mut CrosstermBackend<&mut Writer>, cells: &[Cell]) -> io::Result<()> {
    backend.draw(
        cells
            .iter()
            .enumerate()
            .map(|(i, cell)| ((i % 200) as u16, (i / 200) as u16, cell)),
    )
}

#[test]
fn bounded_batches_keep_bytes_and_flush_order_with_partial_writes() {
    let cells = cells();
    let mut full = Writer::default();
    let mut partial = Writer {
        partial: Some(31),
        ..Default::default()
    };
    for sink in [&mut full, &mut partial] {
        let mut backend = CrosstermBackend::new(&mut *sink);
        draw(&mut backend, &cells).unwrap();
        assert_eq!(sink.flushes, 0, "draw must not flush the underlying writer");
        assert!(sink.max_request <= 64 * 1024);
        let mut backend = CrosstermBackend::new(&mut *sink);
        Backend::flush(&mut backend).unwrap();
        assert_eq!(sink.flushes, 1);
    }
    assert!(full.bytes.len() > 64 * 1024 * 2);
    assert_eq!(full.bytes, partial.bytes);
    assert!(
        full.writes < 64,
        "expected bounded batching, got {}",
        full.writes
    );
}

#[test]
fn output_failure_does_not_retry_pending_data_on_drop() {
    let cells = cells();
    let mut sink = Writer {
        partial: Some(31),
        fail_after: Some(31),
        ..Default::default()
    };
    let err = draw(&mut CrosstermBackend::new(&mut sink), &cells).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::BrokenPipe);
    assert_eq!(sink.writes, 2);
    assert_eq!(sink.bytes.len(), 31);
    assert_eq!(sink.flushes, 0);
}

#[test]
fn sparse_draw_delivers_before_explicit_flush() {
    let cells = [Cell::new("x")];
    let mut sink = Writer::default();
    draw(&mut CrosstermBackend::new(&mut sink), &cells).unwrap();
    assert!(sink.bytes.contains(&b'x'));
    assert_eq!(sink.writes, 1);
    assert_eq!(sink.flushes, 0);
}
