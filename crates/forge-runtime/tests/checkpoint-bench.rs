//! A release-only microbenchmark of the work performed under the live parser lock.
use std::{hint::black_box, time::Instant};
use vt100::Parser;

#[test]
#[ignore = "release microbenchmark; use --release --ignored --nocapture"]
fn checkpoint_lock_cost() {
    let mut p = Parser::new(40.try_into().unwrap(), 120.try_into().unwrap(), 1000);
    let line = format!("{}\r\n", "forge-history-0123456789".repeat(4));
    for _ in 0..1100 {
        p.process(line.as_bytes());
    }
    assert_eq!(p.screen().scrollback_len(), 1000);
    let expected = p.export_snapshot().unwrap();
    const N: u32 = 100;
    // Warm both paths before measuring.
    black_box(p.capture_snapshot());
    black_box(p.export_snapshot().unwrap());
    let start = Instant::now();
    for _ in 0..N {
        black_box(p.export_snapshot().unwrap());
    }
    let old = start.elapsed() / N;
    let mut clone_time = std::time::Duration::ZERO;
    let mut encode_time = std::time::Duration::ZERO;
    for _ in 0..N {
        let start = Instant::now();
        let snapshot = black_box(p.capture_snapshot());
        clone_time += start.elapsed();
        let start = Instant::now();
        let body = black_box(snapshot.encode().unwrap());
        encode_time += start.elapsed();
        assert_eq!(body, expected);
    }
    let clone = clone_time / N;
    println!(
        "120x40, 1000 history rows, {} bytes, {} iterations",
        expected.len(),
        N
    );
    println!("old lock (encode) {:?}; new lock (capture) {:?}; encode outside lock {:?}; lock reduction {:.2}x",old,clone,encode_time/N,old.as_secs_f64()/clone.as_secs_f64());
}
