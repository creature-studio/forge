//! Experimental screen-only classifier. No profile, native status or rule inputs.
use super::Hint;
use serde::Deserialize;
use std::sync::OnceLock;

#[derive(Deserialize)]
struct Model {
    first: Vec<[i8; 16]>,
    second: [[i8; 3]; 16],
    scale: f32,
}

pub(super) fn encode(rows: &[String]) -> [bool; 8192] {
    let mut features = [false; 8192];
    for (row, line) in rows.iter().rev().take(16).enumerate() {
        let bytes = &line.as_bytes()[..line.len().min(512)];
        let Some(start) = bytes.iter().position(|b| !b.is_ascii_whitespace()) else {
            continue;
        };
        let end = bytes
            .iter()
            .rposition(|b| !b.is_ascii_whitespace())
            .unwrap();
        let mut a = 2u32;
        let mut b = bytes[start].to_ascii_lowercase() as u32;
        let position = (row as u32 / 4 + 1).wrapping_mul(2246822519);
        for c in bytes[start + 1..=end]
            .iter()
            .map(u8::to_ascii_lowercase)
            .chain([3])
        {
            let hash = ((a * 257 + b) * 257 + c as u32).wrapping_mul(2654435761);
            features[(hash >> 20) as usize] = true;
            features[4096 + ((hash ^ position) >> 20) as usize] = true;
            (a, b) = (b, c as u32);
        }
    }
    features
}

pub(super) fn predict(rows: &[String]) -> Hint {
    classify(row_scores(content_window(rows)))
}

fn content_window(rows: &[String]) -> &[String] {
    let end = rows
        .iter()
        .rposition(|row| !row.trim_ascii().is_empty())
        .map_or(0, |row| row + 1);
    &rows[end.saturating_sub(16)..end]
}

pub(super) fn row_scores(rows: &[String]) -> [f32; 3] {
    scores(&encode(rows))
}

fn scores(features: &[bool; 8192]) -> [f32; 3] {
    static MODEL: OnceLock<Model> = OnceLock::new();
    let model = MODEL.get_or_init(|| {
        let m: Model = serde_json::from_str(include_str!("screen_mlp.json")).expect("bundled MLP");
        assert_eq!(m.first.len(), 8192);
        m
    });
    let mut hidden = [0i32; 16];
    let mut count = 0;
    for (&active, weights) in features.iter().zip(&model.first) {
        if active {
            count += 1;
            for (unit, w) in hidden.iter_mut().zip(weights) {
                *unit += *w as i32;
            }
        }
    }
    if count == 0 {
        return [0.; 3];
    }
    let mut logits = [0f32; 3];
    for (unit, weights) in hidden.into_iter().zip(model.second) {
        for (score, w) in logits.iter_mut().zip(weights) {
            *score += (unit.max(0) * w as i32) as f32;
        }
    }
    let scale = model.scale / (count as f32).sqrt();
    softmax(logits.map(|x| x * scale))
}

pub(super) fn softmax(logits: [f32; 3]) -> [f32; 3] {
    let max = logits.into_iter().fold(f32::NEG_INFINITY, f32::max);
    let p = logits.map(|x| (x - max).exp());
    let sum: f32 = p.iter().sum();
    p.map(|x| x / sum)
}

pub(super) fn classify(logits: [f32; 3]) -> Hint {
    let best = (0..3)
        .max_by(|&a, &b| logits[a].total_cmp(&logits[b]))
        .unwrap();
    if logits[best] < 0.65 {
        Hint::Unknown
    } else {
        [Hint::Quiet, Hint::Running, Hint::Waiting][best]
    }
}

#[derive(Deserialize)]
struct TemporalModel {
    first: [[f32; 8]; 9],
    second: [[f32; 3]; 8],
    delta: Vec<[i8; 3]>,
    scale: f32,
}

fn transition(now: [f32; 3], prior: [f32; 3], changed: &[String]) -> Hint {
    static NET: OnceLock<TemporalModel> = OnceLock::new();
    let net = NET.get_or_init(|| {
        let net: TemporalModel =
            serde_json::from_str(include_str!("temporal_mlp.json")).expect("bundled temporal MLP");
        assert_eq!(net.delta.len(), 4096);
        net
    });
    let changes = encode(changed);
    let mut hidden = [0f32; 8];
    for (x, weights) in now
        .into_iter()
        .chain(prior)
        .chain(scores(&changes))
        .zip(&net.first)
    {
        for (h, w) in hidden.iter_mut().zip(weights) {
            *h += x * w;
        }
    }
    let mut logits = [0f32; 3];
    for (h, weights) in hidden.into_iter().zip(&net.second) {
        let value = h.tanh();
        for (l, w) in logits.iter_mut().zip(weights) {
            *l += value * w;
        }
    }
    // The first half contains position-independent byte trigrams.
    for (&active, weights) in changes[..4096].iter().zip(&net.delta) {
        if active {
            for (l, w) in logits.iter_mut().zip(weights) {
                *l += *w as f32 * net.scale;
            }
        }
    }
    classify(softmax(logits))
}

#[derive(Default)]
pub(super) struct History {
    layout: Option<(u16, u16, bool)>,
    last: Option<std::time::Instant>,
    hashes: Vec<u64>,
    scores: [f32; 3],
    hint: Hint,
}

impl History {
    pub(super) fn observe(&mut self, rows: &[String], layout: (u16, u16, bool)) -> Hint {
        self.observe_at(rows, layout, std::time::Instant::now())
    }

    pub(super) fn observe_at(
        &mut self,
        rows: &[String],
        layout: (u16, u16, bool),
        now: std::time::Instant,
    ) -> Hint {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let rows = content_window(rows);
        if rows.is_empty() {
            *self = Self::default();
            return Hint::Unknown;
        }
        let hashes: Vec<_> = rows
            .iter()
            .map(|s| {
                let mut h = DefaultHasher::new();
                s.hash(&mut h);
                h.finish()
            })
            .collect();
        let contiguous = self.layout == Some(layout)
            && self.last.is_some_and(|t| {
                now.saturating_duration_since(t) < std::time::Duration::from_secs(10)
            });
        if contiguous && self.hashes == hashes {
            return self.hint;
        }
        let current = scores(&encode(rows));
        self.hint = if contiguous {
            let changed: Vec<_> = rows
                .iter()
                .zip(&hashes)
                .filter(|(s, h)| !s.trim_ascii().is_empty() && !self.hashes.contains(h))
                .map(|(s, _)| s.clone())
                .collect();
            transition(current, self.scores, &changed)
        } else {
            classify(current)
        };
        self.hashes = hashes;
        self.scores = current;
        self.layout = Some(layout);
        self.last = Some(now);
        self.hint
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temporal_history_distinguishes_stale_controls_and_resets() {
        let mut history = History::default();
        let layout = (30, 96, true);
        let mut rows = vec!["• Working (12s • esc to interrupt)".to_owned()];
        assert_eq!(history.observe(&rows, layout), Hint::Running);
        rows.extend([
            "• Worked for 35s".into(),
            "› Ask Codex to do anything".into(),
        ]);
        assert_eq!(predict(&rows), Hint::Running);
        assert_eq!(history.observe(&rows, layout), Hint::Quiet);
        assert_eq!(history.observe(&rows, layout), Hint::Quiet);
        assert_eq!(History::default().observe(&rows, layout), predict(&rows));
        assert_eq!(history.observe(&rows, (30, 100, true)), predict(&rows));
        assert_eq!(history.observe(&[], layout), Hint::Unknown);
        assert!(history.hashes.is_empty());
        rows.truncate(1);
        assert_eq!(history.observe(&rows, layout), Hint::Running);
        rows.truncate(1);
        rows.extend([
            "• Worked for 35s".into(),
            "› Ask Codex to do anything".into(),
        ]);
        history.last = std::time::Instant::now().checked_sub(std::time::Duration::from_secs(11));
        assert_eq!(history.observe(&rows, layout), predict(&rows));
    }

    #[test]
    fn blank_bottom_space_preserves_screen_activity() {
        for (text, expected) in [
            ("Task completed\nEnter a command", Hint::Quiet),
            ("Working... 12s\nEsc: stop", Hint::Running),
            ("Allow file edits?\nYes / No", Hint::Waiting),
            (" \t\n ", Hint::Unknown),
        ] {
            let mut rows: Vec<_> = text.lines().map(str::to_owned).collect();
            assert_eq!(predict(&rows), expected);
            rows.extend(vec![" ".to_owned(); 24]);
            assert_eq!(predict(&rows), expected);
        }
    }

    #[test]
    fn new_controls_can_reverse_the_same_static_verdict() {
        let run = ["Working... 12s".to_owned(), "Esc: stop".to_owned()];
        let wait = ["Allow file edits?".to_owned(), "Yes / No".to_owned()];
        let layout = (32, 80, false);
        for (old, new, expected) in [(&run, &wait, Hint::Waiting), (&wait, &run, Hint::Running)] {
            let mut history = History::default();
            history.observe(old, layout);
            let rows = [old.as_slice(), new.as_slice()].concat();
            assert_eq!(history.observe(&rows, layout), expected);
            assert_eq!(history.observe(&rows, (32, 80, true)), predict(&rows));
        }
    }

    #[test]
    fn localized_onboarding_and_persistent_editor() {
        let layout = (32, 90, false);
        let mut history = History::default();
        let mut check = |text: &str, expected| {
            let rows: Vec<_> = text.lines().map(str::to_owned).collect();
            assert_eq!(predict(&rows), expected);
            assert_eq!(history.observe(&rows, layout), expected);
        };
        check(
            "Welcome to Factory CLI\nPlease login with your Factory account to continue.\n> Login\n  Sign in to a Factory Custom Deployment\n  Exit",
            Hint::Waiting,
        );
        check(
            "请在信任之前检查其中的文件以及 .factory 配置\n> 1. 信任此文件夹\n  2. 不信任并退出\n\nEnter 确认 · Esc 退出",
            Hint::Waiting,
        );
        let edge = "─".repeat(72);
        let editor = format!(
            "Auto (高) · 允许所有命令               Sonnet 5.5 (高)\n╭{edge}╮\n│ > {:69}│\n╰{edge}╯\n[⏱ 0秒] ? 查看帮助            TMUX ⧉\nuser@host:/work --/-- tokens",
            ""
        );
        check(&editor, Hint::Quiet);
        check(&format!("思考中…\n按 Esc 中断\n{editor}"), Hint::Running);
        check(&editor, Hint::Quiet);
    }

    #[test]
    fn long_question_menu_with_title_above_window() {
        let body = include_str!("../../../../scripts/fixtures/long-question.txt");
        for border in ["┃  ", "│  ", ""] {
            let mut rows: Vec<_> = body.split('\n').map(|s| format!("{border}{s}")).collect();
            rows.extend([border.to_owned(), String::new()]);
            let layout = (32, 84, true);
            assert_eq!(predict(&rows), Hint::Waiting);
            let mut history = History::default();
            assert_eq!(history.observe(&rows, layout), Hint::Waiting);
            history.observe(&["Working... 12s".into(), "Esc: stop".into()], layout);
            assert_eq!(history.observe(&rows, layout), Hint::Waiting);
            let footer = rows.len() - 4;
            rows[footer] = format!("{border}Working... Esc: stop");
            assert_eq!(predict(&rows), Hint::Running);
            assert_eq!(history.observe(&rows, layout), Hint::Running);
        }
    }

    #[test]
    fn content_window_keeps_internal_blank_lines_and_skips_older_rows() {
        let mut rows = vec!["Working".into(); 7];
        rows.extend(vec![String::new(); 15]);
        rows.push("Enter a command".into());
        rows.extend(vec![String::new(); 24]);
        assert_eq!(content_window(&rows), &rows[7..23]);
    }

    #[test]
    fn encoding_folds_ascii_case_and_keeps_non_ascii_content() {
        assert_eq!(encode(&[" A ".into()]), encode(&["a".into()]));
        assert_ne!(encode(&["中文".into()]), encode(&["文字".into()]));
    }

    #[test]
    #[ignore = "requires an independent replay file"]
    fn replay_screen_mlp() {
        let data = std::fs::read(std::env::var("FORGE_MLP_REPLAY").unwrap()).unwrap();
        let frames: Vec<serde_json::Value> = serde_json::from_slice(&data).unwrap();
        let temporal = std::env::var_os("FORGE_MLP_TEMPORAL").is_some();
        let mut history = History::default();
        let mut hits = 0;
        let mut screens = Vec::new();
        for f in &frames {
            let rows: Vec<String> = serde_json::from_value(f["frame"]["lines"].clone()).unwrap();
            let expected = match f["label"].as_str().unwrap() {
                "idle" => Hint::Quiet,
                "working" => Hint::Running,
                "approval" | "blocked" | "question" => Hint::Waiting,
                other => panic!("unscored label {other}"),
            };
            let start_session = matches!(f["phase"].as_str(), Some("startup" | "idle"));
            let layout = (
                rows.len() as u16,
                f["width"].as_u64().unwrap_or_default() as u16,
                false,
            );
            if start_session {
                history = History::default();
            }
            let got = if temporal {
                history.observe(&rows, layout)
            } else {
                predict(&rows)
            };
            hits += usize::from(got == expected);
            eprintln!("{} {} {expected:?} -> {got:?}", f["profile"], f["phase"]);
            screens.push((rows, layout, start_session));
        }
        assert!(!screens.is_empty());
        let start = std::time::Instant::now();
        for _ in 0..100 {
            for (rows, layout, start_session) in &screens {
                if *start_session {
                    history = History::default();
                }
                std::hint::black_box(if temporal {
                    history.observe(rows, *layout)
                } else {
                    predict(rows)
                });
            }
        }
        eprintln!(
            "{hits}/{} correct, {:?} per screen",
            screens.len(),
            start.elapsed() / (100 * screens.len() as u32)
        );
        assert!(hits * 10 >= screens.len() * 9);
    }
}
