use unicode_segmentation::UnicodeSegmentation;

/// Compare the original pair before horizontal clipping. Byte masks can span
/// multiple syntax tokens without depending on their colors or cell widths.
pub(super) fn marks(old: &str, new: &str) -> (Vec<bool>, Vec<bool>) {
    // Limit both tokenization and the LCS table per visible replacement row.
    if old == new || old.len().max(new.len()) > 4096 {
        return Default::default();
    }
    let left: Vec<_> = old.split_word_bound_indices().collect();
    let right: Vec<_> = new.split_word_bound_indices().collect();
    let mut i = 0;
    while i < left.len().min(right.len()) && left[i].1 == right[i].1 {
        i += 1;
    }
    let (mut end_l, mut end_r) = (left.len(), right.len());
    while end_l > i && end_r > i && left[end_l - 1].1 == right[end_r - 1].1 {
        end_l -= 1;
        end_r -= 1;
    }
    let mut removed = vec![false; old.len()];
    let mut added = vec![false; new.len()];
    let left = &left[i..end_l];
    let right = &right[i..end_r];
    for &(start, word) in left {
        removed[start..start + word.len()].fill(true);
    }
    for &(start, word) in right {
        added[start..start + word.len()].fill(true);
    }
    let stride = right.len() + 1;
    let cells = (left.len() + 1) * stride;
    if left.is_empty() || right.is_empty() || cells > 8192 {
        return (removed, added);
    }

    // Clear unchanged islands between edits, matching repeated words in order.
    let mut lengths = vec![0u16; cells];
    for (x, &(_, a)) in left.iter().enumerate() {
        for (y, &(_, b)) in right.iter().enumerate() {
            let at = (x + 1) * stride + y + 1;
            lengths[at] = if a == b {
                lengths[at - stride - 1] + 1
            } else {
                lengths[at - stride].max(lengths[at - 1])
            };
        }
    }
    let (mut x, mut y) = (left.len(), right.len());
    while x > 0 && y > 0 {
        let (a, word) = left[x - 1];
        let (b, other) = right[y - 1];
        let at = x * stride + y;
        if word == other {
            removed[a..a + word.len()].fill(false);
            added[b..b + word.len()].fill(false);
            x -= 1;
            y -= 1;
        } else if lengths[at - stride] >= lengths[at - 1] {
            x -= 1;
        } else {
            y -= 1;
        }
    }
    (removed, added)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn marked(text: &str, mask: &[bool]) -> String {
        text.char_indices()
            .filter_map(|(i, ch)| mask[i].then_some(ch))
            .collect()
    }

    #[test]
    fn keeps_shared_words_and_marks_whitespace_and_unicode() {
        let old = "甲 old + old = 1";
        let new = "乙 next + old = 2";
        let (a, b) = marks(old, new);
        assert_eq!(marked(old, &a), "甲old1");
        assert_eq!(marked(new, &b), "乙next2");
        assert_eq!(marks("x", "x "), (vec![false], vec![false, true]));
        assert_eq!(marks("a b", "ab").0, vec![true; 3]);
    }

    #[test]
    fn limits_large_replacements() {
        assert_eq!(marks(&"x".repeat(4097), "y"), Default::default());
        let (a, b) = marks(&"a.".repeat(80), &"b.".repeat(80));
        assert_eq!(a, b);
        assert!(a[1] && !a[159]);
    }
}
