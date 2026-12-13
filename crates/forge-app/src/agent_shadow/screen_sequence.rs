//! Advisory lifecycle classifier from styled VT rows and recent screen changes.
use super::{screen_mlp, Hint};
use serde::Deserialize;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

const BANDS: usize = 4;
const ROW_STATS: usize = 6;
const MOTION: usize = 12;
const FRAMES: usize = 4;
const EDITOR: usize = 10 + BANDS * ROW_STATS;
const CONTEXT: usize = EDITOR + 4;
const INPUTS: usize = CONTEXT + FRAMES * MOTION;
const HIDDEN: usize = 16;
const MAX_GAP: Duration = Duration::from_secs(10);

pub(super) fn combine(learned: Hint, temporal: Hint) -> Hint {
    match learned {
        Hint::Unknown if temporal == Hint::Waiting => Hint::Unknown,
        Hint::Unknown => temporal,
        _ => learned,
    }
}

#[derive(Default)]
struct Row {
    hash: u64,
    occupied: usize,
    start: usize,
    styled: [usize; 3],
}

impl Row {
    fn read(row: vt100::VisibleRow<'_>, width: u16) -> Self {
        let mut stats = Self {
            start: width as usize,
            ..Self::default()
        };
        let mut hash = DefaultHasher::new();
        for col in 0..width {
            let Some(cell) = row.cell(col) else { continue };
            let styles = [cell.bold(), cell.dim(), cell.inverse()];
            let text = cell.contents();
            if text.trim().is_empty() && !styles[2] {
                continue;
            }
            stats.start = stats.start.min(col as usize);
            stats.occupied += 1;
            for (count, on) in stats.styled.iter_mut().zip(styles) {
                *count += usize::from(on);
            }
            (col, text, styles).hash(&mut hash);
        }
        stats.hash = hash.finish();
        stats
    }

    fn layout(&self, width: f32) -> [f32; ROW_STATS] {
        if self.occupied == 0 {
            return [0.0; ROW_STATS];
        }
        let occupied = self.occupied as f32;
        [
            1.0,
            self.start as f32 / width,
            occupied / width,
            self.styled[0] as f32 / occupied,
            self.styled[1] as f32 / occupied,
            self.styled[2] as f32 / occupied,
        ]
    }
}

pub(super) struct History {
    latest: Option<Sample>,
    motion: [[f32; MOTION]; FRAMES],
    input: [f32; INPUTS],
    hint: Hint,
}

struct Sample {
    at: Instant,
    size: (u16, u16),
    alternate: bool,
    caret: Option<(u16, u16)>,
    rows: Vec<Row>,
}

impl Default for History {
    fn default() -> Self {
        Self {
            latest: None,
            motion: [[0.0; MOTION]; FRAMES],
            input: [0.0; INPUTS],
            hint: Hint::Unknown,
        }
    }
}

impl History {
    pub(super) fn observe(
        &mut self,
        screen: &vt100::Screen,
        rows: &[String],
        now: Instant,
    ) -> Hint {
        if self.update(screen, rows, now) {
            self.hint = predict(&self.input);
        }
        self.hint
    }

    fn update(&mut self, screen: &vt100::Screen, rows: &[String], now: Instant) -> bool {
        let (height, width) = screen.size();
        let size = (height.get(), width.get());
        let sample = Sample {
            at: now,
            size,
            alternate: screen.alternate_screen(),
            caret: (!screen.hide_cursor()).then(|| screen.cursor_position()),
            rows: screen
                .visible_rows()
                .map(|row| Row::read(row, size.1))
                .collect(),
        };
        let Some(end) = sample
            .rows
            .iter()
            .rposition(|row| row.occupied != 0)
            .map(|row| row + 1)
        else {
            *self = Self::default();
            return false;
        };
        match self.latest.as_ref().filter(|previous| {
            previous.size == sample.size
                && previous.alternate == sample.alternate
                && now.saturating_duration_since(previous.at) < MAX_GAP
        }) {
            Some(previous) => {
                let mut motion = sample.motion(previous);
                if motion[1..7].iter().all(|&value| value == 0.0) && motion[8] == 0.0 {
                    return false;
                }
                motion[9..].copy_from_slice(&self.input[..3]);
                self.motion.rotate_right(1);
                self.motion[0] = motion;
            }
            None => self.motion = [[0.0; MOTION]; FRAMES],
        }

        let tail = end.saturating_sub(16);
        let current = screen_mlp::row_scores(&rows[tail..end]);
        let above = screen_mlp::row_scores(&rows[tail.saturating_sub(16)..tail]);
        self.input[..3].copy_from_slice(&current);
        self.input[3..6].copy_from_slice(&above);
        let (height, width) = (f32::from(size.0), f32::from(size.1));
        let (row, col) = sample.caret.unwrap_or_default();
        self.input[6..10].copy_from_slice(&[
            f32::from(u8::from(sample.caret.is_some())),
            f32::from(row) / height,
            f32::from(col) / width,
            f32::from(u8::from(sample.alternate)),
        ]);
        for band in 0..BANDS {
            let start = 10 + band * ROW_STATS;
            let region = &sample.rows[band * end / BANDS..(band + 1) * end / BANDS];
            let output = &mut self.input[start..start + ROW_STATS];
            output.fill(0.0);
            for row in region {
                for (sum, value) in output.iter_mut().zip(row.layout(width)) {
                    *sum += value / region.len() as f32;
                }
            }
        }
        // Keep evidence above the caret when a popup displaces the footer.
        self.input[EDITOR..CONTEXT].fill(0.0);
        if let Some((row, _)) = sample.caret {
            let split = (usize::from(row) + 1).min(end);
            self.input[EDITOR] = (end - split).min(16) as f32 / 16.0;
            let scores = if split == end {
                current
            } else {
                screen_mlp::row_scores(&rows[split.saturating_sub(16)..split])
            };
            self.input[EDITOR + 1..CONTEXT].copy_from_slice(&scores);
        }
        for (out, motion) in self.input[CONTEXT..]
            .chunks_exact_mut(MOTION)
            .zip(&self.motion)
        {
            out.copy_from_slice(motion);
        }
        self.latest = Some(sample);
        true
    }
}

impl Sample {
    fn motion(&self, old: &Self) -> [f32; MOTION] {
        let height = self.rows.len();
        let mut values = [0.0; MOTION];
        values[0] = 1.0;
        for (i, (new, before)) in self.rows.iter().zip(&old.rows).enumerate() {
            if new.hash == before.hash {
                continue;
            }
            let band = i * BANDS / height;
            values[1 + band] += BANDS as f32 / height as f32;
            match (new.occupied, before.occupied) {
                (0, _) => values[5] += 1.0 / height as f32,
                (_, 0) => values[6] += 1.0 / height as f32,
                _ => {}
            }
        }
        values[7] = self.at.saturating_duration_since(old.at).as_secs_f32() / MAX_GAP.as_secs_f32();
        values[8] = f32::from(u8::from(self.caret != old.caret));
        values
    }
}

#[derive(Deserialize)]
struct Model {
    first: Vec<[f32; HIDDEN]>,
    bias: [f32; HIDDEN],
    second: [[f32; 3]; HIDDEN],
    output: [f32; 3],
    base: f32,
}

fn predict(input: &[f32; INPUTS]) -> Hint {
    static MODEL: OnceLock<Model> = OnceLock::new();
    let model = MODEL.get_or_init(|| {
        let model: Model = serde_json::from_str(include_str!("screen_sequence.json"))
            .expect("screen sequence model");
        assert_eq!(model.first.len(), INPUTS);
        model
    });
    let mut hidden = model.bias;
    for (x, weights) in input.iter().zip(&model.first) {
        for (unit, w) in hidden.iter_mut().zip(weights) {
            *unit += x * w;
        }
    }
    let mut logits = model.output;
    for (score, base) in logits.iter_mut().zip(input) {
        *score += model.base * base.max(0.001).ln();
    }
    for (unit, weights) in hidden.into_iter().zip(model.second) {
        let x = unit.tanh();
        for (score, weight) in logits.iter_mut().zip(weights) {
            *score += x * weight;
        }
    }
    screen_mlp::classify(screen_mlp::softmax(logits))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_shadow::Composer;
    use serde_json::json;

    #[test]
    fn numbered_question_with_stop_hint_waits() {
        let body = concat!(
            "Hooks Notification →elicitation_dialog\r\n",
            "  hook droid (5s timeout)\r\n",
            "  Computer Use computer_use_version=0.5.0\r\n",
            "你想让我做什么？\r\n\r\n",
            "\x1b[1m1. 审查当前改动\x1b[0m\r\n",
            "   查看工作区未提交的改动,找出 bug 和问题\r\n",
            "2. 跑测试和检查\r\n",
            "   运行 cargo test --workspace、git diff --check 和格式检查\r\n",
            "3. 解释代码\r\n",
            "   梳理项目结构或某个模块的实现\r\n",
            "4. 实现功能/修 bug\r\n",
            "   告诉我具体需求,我来改代码\r\n",
            "Or type your own answer...\r\n\r\n",
            "Enter choose · Space/1–4 · Esc stop Droid"
        );
        for width in [76u16, 106] {
            let mut parser =
                vt100::Parser::new(25.try_into().unwrap(), width.try_into().unwrap(), 0);
            parser.process(b"\x1b[2J\x1b[8;1H\x1b[?25l");
            parser.process(body.as_bytes());
            let screen = parser.screen();
            let rows = screen.rows(0, width).collect::<Vec<_>>();
            if std::env::var_os("FORGE_SEQUENCE_FEATURES").is_some() {
                let mut h = History::default();
                h.update(screen, &rows, Instant::now());
                println!("CHECK {:?}", (&h.input[..], 2));
                continue;
            }
            assert_eq!(
                History::default().observe(screen, &rows, Instant::now()),
                Hint::Waiting
            );
        }
    }

    #[test]
    fn completion_and_requested_selection_follow_different_turns() {
        for alternate in [false, true] {
            check_menu_transitions(alternate);
        }
    }

    fn check_menu_transitions(alternate: bool) {
        let menu = [
            "> /add-dir                      Add a directory to the workspace",
            "  /agents                       List available custom agents",
            "  /artifact                     View and review artifacts",
            "  /btw                          Ask a side question without interrupting the current task",
            "  /changelog                    Show release notes and changes",
            "   ↓ 66 more",
            "",
            "  ↑/↓ Navigate · enter Select · tab Complete",
            "esc to cancel                                                                                    auto · Gemini 4 Neon · medium",
        ].join("\r\n");
        let border = "─".repeat(126);
        for expected in [Hint::Quiet, Hint::Running, Hint::Waiting] {
            let mut history = History::default();
            let now = Instant::now();
            let status = if expected == Hint::Quiet {
                "你好！需要我帮你做点什么吗？"
            } else {
                "Working... Esc to stop"
            };
            for step in 0..3 {
                let mut parser =
                    vt100::Parser::new(28.try_into().unwrap(), 130.try_into().unwrap(), 0);
                let choices = if step == 2 {
                    menu.replace("> /add", "  /add")
                        .replace("  /agents", "> /agents")
                } else {
                    menu.clone()
                };
                let frame = if step == 0 {
                    format!("\x1b[23;1H{status}\r\n\r\n{border}\r\n> \r\n{border}\x1b[26;3H")
                } else if expected == Hint::Waiting {
                    format!("\x1b[16;1HChoose an option\r\n{border}\r\n{choices}\x1b[?25l")
                } else {
                    format!("\x1b[13;1H> 你好\r\n\r\n{status}\r\n\r\n{border}\r\n> /\r\n{border}\r\n{choices}\x1b[18;4H")
                };
                if alternate {
                    parser.process(b"\x1b[?1049h");
                }
                parser.process(frame.as_bytes());
                let screen = parser.screen();
                let rows = screen.rows(0, 130).collect::<Vec<_>>();
                let hint = history.observe(screen, &rows, now + Duration::from_millis(step * 320));
                if step > 0 {
                    if std::env::var_os("FORGE_SEQUENCE_FEATURES").is_some() {
                        let label = match expected {
                            Hint::Quiet => 0,
                            Hint::Running => 1,
                            _ => 2,
                        };
                        println!("CHECK {:?}", (&history.input[..], label));
                        if step == 1 {
                            let mut h = History::default();
                            h.update(screen, &rows, now);
                            println!("CHECK {:?}", (&h.input[..], label));
                        }
                        continue;
                    }
                    assert_eq!(hint, expected, "step {step}");
                    if step == 1 {
                        // A cold-start sequence model may abstain; the production path
                        // deliberately falls back to the independent temporal classifier.
                        let learned = History::default().observe(screen, &rows, now);
                        let (height, width) = screen.size();
                        let temporal = screen_mlp::History::default().observe_at(
                            &rows,
                            (height.get(), width.get(), screen.alternate_screen()),
                            now,
                        );
                        let combined = combine(learned, temporal);
                        if expected == Hint::Quiet {
                            assert_ne!(
                                combined,
                                Hint::Waiting,
                                "completion menu is not an approval"
                            );
                        } else {
                            assert_eq!(combined, expected, "cold start");
                        }
                    }
                    if expected != Hint::Waiting {
                        assert_eq!(super::super::composer::predict(screen), Composer::Draft);
                    }
                }
            }
        }
    }

    #[test]
    fn movement_uses_row_position_and_resets_after_a_gap() {
        let mut history = History::default();
        let mut terminal = vt100::Parser::new(24.try_into().unwrap(), 90.try_into().unwrap(), 0);
        let now = Instant::now();
        terminal.process(b"\x1b[16;1Hsame");
        let update = |history: &mut History, term: &vt100::Parser, at| {
            let screen = term.screen();
            let lines: Vec<_> = screen.rows(0, 90).collect();
            history.update(screen, &lines, at)
        };
        assert!(update(&mut history, &terminal, now));
        assert_eq!(history.input[CONTEXT], 0.0);
        terminal.process(b"\x1b[16;1H\x1b[2K\x1b[19;1Hsame");
        let next = now + Duration::from_millis(300);
        assert!(update(&mut history, &terminal, next));
        assert!(history.input[CONTEXT + 5] > 0.0);
        assert!(history.input[CONTEXT + 6] > 0.0);
        assert!(!update(
            &mut history,
            &terminal,
            next + Duration::from_millis(10)
        ));
        assert!(update(&mut history, &terminal, next + MAX_GAP));
        assert!(history.input[CONTEXT..].iter().all(|&x| x == 0.0));
        terminal.process(b"\x1b[2J");
        assert!(!update(&mut history, &terminal, next + MAX_GAP));
        assert!(history.latest.is_none());
    }

    #[test]
    fn abstention_keeps_temporal_evidence_without_promoting_a_menu_to_waiting() {
        assert_eq!(combine(Hint::Unknown, Hint::Running), Hint::Running);
        assert_eq!(combine(Hint::Unknown, Hint::Quiet), Hint::Quiet);
        assert_eq!(combine(Hint::Unknown, Hint::Waiting), Hint::Unknown);
        assert_eq!(combine(Hint::Quiet, Hint::Waiting), Hint::Quiet);
        assert_eq!(combine(Hint::Unknown, Hint::Unknown), Hint::Unknown);
    }

    #[derive(Deserialize)]
    struct Session {
        agent: String,
        frames: Vec<Frame>,
    }

    #[derive(Deserialize)]
    struct Frame {
        phase: String,
        label: String,
        draft: Option<bool>,
        rows: u16,
        cols: u16,
        ms: u64,
        packet: String,
    }

    /// Prints one record per observed frame. Labels are fixture actions, never model inputs.
    #[test]
    #[ignore = "requires isolated CLI fixtures"]
    fn replay_screen_sequence() {
        let paths = std::env::var("FORGE_SEQUENCE_REPLAY").expect("replay paths");
        let extract = std::env::var_os("FORGE_SEQUENCE_FEATURES").is_some();
        for path in paths.split(':') {
            let sessions: Vec<Session> =
                serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
            for (session_index, session) in sessions.into_iter().enumerate() {
                let mut sequence = History::default();
                let mut temporal = screen_mlp::History::default();
                let start = Instant::now();
                for frame in session.frames {
                    let mut parser = vt100::Parser::new(
                        frame.rows.try_into().unwrap(),
                        frame.cols.try_into().unwrap(),
                        0,
                    );
                    parser.process(frame.packet.as_bytes());
                    let screen = parser.screen();
                    let now = start + Duration::from_millis(frame.ms);
                    let mut timing = None;
                    let mut combined = None;
                    let rows_at = Instant::now();
                    let rows: Vec<_> = screen.rows(0, frame.cols).collect();
                    let rows_ns = rows_at.elapsed().as_nanos();
                    let baseline = if extract {
                        sequence.update(screen, &rows, now);
                        None
                    } else {
                        let time = Instant::now();
                        sequence.observe(screen, &rows, now);
                        let sequence_ns = time.elapsed().as_nanos();
                        let time = Instant::now();
                        let label = temporal.observe_at(
                            &rows,
                            (frame.rows, frame.cols, screen.alternate_screen()),
                            now,
                        );
                        combined = Some(combine(sequence.hint, label).label());
                        timing = Some([sequence_ns, time.elapsed().as_nanos(), rows_ns]);
                        Some(label.label())
                    };
                    let composer = match super::super::composer::predict(screen) {
                        Composer::Draft => Some(true),
                        Composer::Empty => Some(false),
                        Composer::Unknown => None,
                    };
                    let raw = std::env::var_os("FORGE_SEQUENCE_RAW").is_some();
                    let record = json!({
                        "file": path, "agent": session.agent, "session_index": session_index,
                        "ms": frame.ms, "size": [frame.rows, frame.cols], "phase": frame.phase,
                        "label": frame.label, "draft": frame.draft, "composer": composer,
                        "single": (!extract).then(|| screen_mlp::predict(&rows).label()),
                        "baseline": baseline, "sequence": sequence.hint.label(),
                        "combined": combined, "ns": timing,
                        "features": sequence.input.as_slice(),
                        "screen": raw.then(|| rows.clone())
                    });
                    println!("{record}");
                }
            }
        }
    }
}
