//! Repeatable VT parsing and retained-history RSS workload.
use std::{hint::black_box, io::Write, time::Instant};
use vt100::Parser;
fn main() {
    let args: Vec<_> = std::env::args().collect();
    let mode = args.get(1).map(String::as_str).unwrap_or("ascii");
    let count: usize = args.get(2).and_then(|v| v.parse().ok()).unwrap_or(1);
    let iterations: usize = args.get(3).and_then(|v| v.parse().ok()).unwrap_or(100);
    let width: u16 = 200;
    let height: u16 = 50;
    let line=match mode {
        "ascii"=>format!("{}\r\n","ordinary terminal output 0123456789 ".repeat(5)),
        "styled"=>format!("{}\r\n","\x1b[1;38;5;12mhello\x1b[0m \x1b[4mworld\x1b[0m ".repeat(15)),
        "unicode"=>format!("{}\r\n","中文 e\u{301} ❤️ 👋 ordinary text ".repeat(6)),
        "redraw"=>"\x1b[H\x1b[2J\x1b[4;1Hhello 中文\x1b[4;7HABC\x1b[4;6Hxyz\x1b[5;1Hhello\x1b[2K\x1b[?1049h\x1b[1;1Htest\x1b[?1049l\r\n".to_owned(),
        "unique"=>String::new(),
        _=>panic!("expected ascii, styled, unicode, redraw or unique")
    };
    let stream = if mode == "unique" {
        (0..1200)
            .map(|i| {
                format!(
                    "{i:06} {} {:08x}\r\n",
                    "ordinary terminal output 0123456789 ".repeat(5),
                    (i as u32).wrapping_mul(0x9e3779b1)
                )
            })
            .collect::<String>()
    } else {
        line.repeat(1200)
    };
    let mut parsers: Vec<_> = (0..count)
        .map(|_| Parser::new(height.try_into().unwrap(), width.try_into().unwrap(), 1000))
        .collect();
    let start = Instant::now();
    for _ in 0..iterations {
        for p in &mut parsers {
            p.process(black_box(stream.as_bytes()));
        }
    }
    let elapsed = start.elapsed().as_secs_f64();
    let bytes = stream.len() * count * iterations;
    let history: usize = parsers.iter().map(|p| p.screen().scrollback_len()).sum();
    #[cfg(target_os = "linux")]
    let rss = std::fs::read_to_string("/proc/self/smaps_rollup")
        .unwrap_or_default()
        .lines()
        .filter(|s| s.starts_with("Rss:") || s.starts_with("Private_Dirty:"))
        .collect::<Vec<_>>()
        .join("; ");
    #[cfg(not(target_os = "linux"))]
    let rss = String::new();
    eprintln!("{mode}: {count} sessions, {bytes} bytes, {elapsed:.6}s, {:.2} MiB/s, retained {history} rows; {rss}",bytes as f64/1048576.0/elapsed);
    // Optionally emit exact serialized checkpoints for comparison.
    if args.get(4).is_some_and(|s| s == "snapshot") {
        let mut out = std::io::stdout().lock();
        for p in &parsers {
            let bytes = p.export_snapshot().unwrap();
            out.write_all(&(bytes.len() as u64).to_le_bytes()).unwrap();
            out.write_all(&bytes).unwrap();
        }
    }
    black_box(parsers);
}
