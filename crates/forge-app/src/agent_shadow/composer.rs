//! Independent, advisory composer prediction from visible terminal cells.
use super::Composer;
use serde::Deserialize;
use std::sync::OnceLock;

#[derive(Deserialize)]
struct Model {
    first: Vec<[f32; 12]>,
    second: [[f32; 3]; 12],
}

// Some TUIs paint their caret as one reverse-video cell. A selection or
// multiple highlights are ambiguous. Keep the search inside the model window.
fn caret(screen: &vt100::Screen) -> Option<(u16, u16)> {
    if !screen.hide_cursor() {
        return Some(screen.cursor_position());
    }
    let (height, width) = screen.size();
    let mut found = None;
    for (r, row) in screen
        .visible_rows()
        .enumerate()
        .skip(height.get().saturating_sub(16) as usize)
    {
        for col in 0..width.get() {
            if row.cell(col).is_some_and(|cell| cell.inverse()) {
                if found.is_some() {
                    return None;
                }
                found = Some((r as u16, col));
            }
        }
    }
    found
}

pub(super) fn predict(screen: &vt100::Screen) -> Composer {
    let Some((row, col)) = caret(screen) else {
        return Composer::Unknown;
    };
    let (height, width) = screen.size();
    if row >= height.get() || col >= width.get() {
        return Composer::Unknown;
    }
    let at = |x| {
        screen
            .cell(row, x)
            .and_then(|cell| cell.contents().chars().next())
            .unwrap_or(' ')
    };
    let Some(start) = (0..width.get()).find(|&x| at(x) != ' ') else {
        return Composer::Unknown;
    };
    // Same two windows as scripts/train_composer.py, indexed in display cells.
    let prefix = (start..start + 5).map(at);
    let cursor = (0..12).map(|i| (col + i).checked_sub(4).map(at).unwrap_or(' '));
    classify(prefix.chain(cursor))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mode_placeholder_and_typed_mode_have_different_caret_positions() {
        let mut parser = vt100::Parser::new(24.try_into().unwrap(), 90.try_into().unwrap(), 0);
        parser.process(b"> Auto mode: edits & safe commands\x1b[3G");
        assert_eq!(predict(parser.screen()), Composer::Empty);
        parser.process(b"\x1b[12G\x1b[K");
        assert_eq!(predict(parser.screen()), Composer::Draft);
    }

    #[test]
    fn painted_caret_is_independent_of_terminal_cursor() {
        let mut parser = vt100::Parser::new(24.try_into().unwrap(), 90.try_into().unwrap(), 0);
        for (text, expected) in [
            ("", Composer::Empty),
            ("a", Composer::Draft),
            ("a中文", Composer::Draft),
            ("", Composer::Empty),
        ] {
            parser.process(
                format!("\x1b[?25l\x1b[2J\x1b[20;1H│ > {text}\x1b[7m \x1b[0m     │\x1b[24;1H")
                    .as_bytes(),
            );
            assert_eq!(predict(parser.screen()), expected);
        }
        parser.process(b"\x1b[7mX\x1b[0m");
        assert_eq!(predict(parser.screen()), Composer::Unknown);
    }
}

fn classify(cells: impl Iterator<Item = char>) -> Composer {
    const BIAS: usize = 17 * 35;
    static MODEL: OnceLock<Model> = OnceLock::new();
    let model = MODEL.get_or_init(|| {
        let model: Model =
            serde_json::from_str(include_str!("composer.json")).expect("composer MLP");
        assert_eq!(model.first.len(), BIAS + 1);
        model
    });
    let mut hidden = model.first[BIAS];
    for (i, c) in cells.enumerate() {
        if c == ' ' {
            continue;
        }
        for offset in [0, 1 + usize::from(c.is_alphanumeric()), 3 + c as usize % 32] {
            for (unit, w) in hidden.iter_mut().zip(model.first[i * 35 + offset]) {
                *unit += w;
            }
        }
    }
    let mut logits = [0f32; 3];
    for (unit, weights) in hidden.into_iter().zip(model.second) {
        let h = unit.tanh();
        for (score, w) in logits.iter_mut().zip(weights) {
            *score += h * w;
        }
    }
    let [empty, draft, _] = super::screen_mlp::softmax(logits);
    if empty >= 0.7 {
        Composer::Empty
    } else if draft >= 0.7 {
        Composer::Draft
    } else {
        Composer::Unknown
    }
}
