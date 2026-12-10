//! Measure the outer Crossterm writer independently of the parser and UI.
use ratatui::{
    backend::{Backend, CrosstermBackend},
    buffer::Buffer,
    layout::Rect,
    style::{Color, Modifier},
};
use std::{
    io::{self, BufWriter, Write},
    time::Instant,
};
fn main() -> io::Result<()> {
    let args: Vec<_> = std::env::args().collect();
    let mode = args.get(1).map(String::as_str).unwrap_or("direct");
    let workload = args.get(2).map(String::as_str).unwrap_or("dense");
    let rounds: usize = args.get(3).and_then(|v| v.parse().ok()).unwrap_or(200);
    let area = Rect::new(0, 0, 200, 50);
    let mut buffer = Buffer::empty(area);
    for y in 0..area.height {
        for x in 0..area.width {
            let c = &mut buffer[(x, y)];
            c.set_symbol(if x % 5 == 0 { "中" } else { "a" });
            c.fg = Color::Indexed(((x / 8 + y) % 16) as u8);
            c.bg = Color::Indexed((y % 8) as u8);
            if x % 11 == 0 {
                c.modifier = Modifier::BOLD;
            }
        }
    }
    let coords: Vec<_> = (0..area.height)
        .flat_map(|y| (0..area.width).map(move |x| (x, y)))
        .filter(|&(x, y)| match workload {
            "sparse" => x == 10 && y == 10,
            "row" => y == 10,
            "dense" => true,
            _ => false,
        })
        .collect();
    let t = Instant::now();
    for _ in 0..rounds {
        let cells = coords.iter().map(|&(x, y)| (x, y, &buffer[(x, y)]));
        match mode {
            "direct" => {
                let mut b = CrosstermBackend::new(io::stdout());
                b.draw(cells)?;
                Backend::flush(&mut b)?;
            }
            "buffered" => {
                let mut out = BufWriter::with_capacity(64 * 1024, io::stdout());
                let mut b = CrosstermBackend::new(&mut out);
                b.draw(cells)?;
                out.flush()?;
            }
            _ => panic!("expected direct or buffered"),
        }
    }
    eprintln!(
        "{mode} {workload}: {rounds} frames, {} cells/frame, {:.3} ms total",
        coords.len(),
        t.elapsed().as_secs_f64() * 1000.
    );
    Ok(())
}
