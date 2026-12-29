//! Presentation-only labels for Forge-generated image paths. The message and
//! draft text always keep the full path; callers use these ranges to draw a
//! short `[Image #n]` and to treat the path as one cursor/selection stop.
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Image {
    /// Byte range of the full path in the source text.
    pub(crate) src: Range<usize>,
    /// One-based position among all image paths of the same text.
    pub(crate) n: usize,
}

impl Image {
    pub(crate) fn label(&self) -> String {
        format!("[Image #{}]", self.n)
    }
    /// ASCII only, so cells equal bytes in every width implementation.
    pub(crate) fn cells(&self) -> usize {
        self.label().len()
    }
}

/// Whitespace-delimited tokens that are exactly a path written by
/// `stage_shared`. Surrounding text, punctuation and @mentions never match.
pub(crate) fn images(text: &str) -> Vec<Image> {
    let mut found = Vec::new();
    let mut start = None;
    let end_token = |start: &mut Option<usize>, end: usize, found: &mut Vec<Image>| {
        if let Some(s) = start.take() {
            if forge_runtime::image_attachment::is_shared_image_path(&text[s..end]) {
                found.push(Image {
                    src: s..end,
                    n: found.len() + 1,
                });
            }
        }
    };
    for (i, c) in text.char_indices() {
        if c.is_whitespace() {
            end_token(&mut start, i, &mut found);
        } else {
            start.get_or_insert(i);
        }
    }
    end_token(&mut start, text.len(), &mut found);
    found
}

/// Paths whose label does not fit `width` cells stay as real, wrapped text.
pub(crate) fn fit(mut images: Vec<Image>, width: usize) -> Vec<Image> {
    images.retain(|image| image.cells() <= width);
    images
}

/// Cursor/selection stops of `text[range]`: grapheme clusters, except that a
/// whole image path is one cluster. `images` must be sorted by position.
pub(crate) fn clusters<'a>(
    text: &'a str,
    range: Range<usize>,
    images: &'a [Image],
) -> impl Iterator<Item = (Range<usize>, Option<&'a Image>)> + 'a {
    let base = range.start;
    let end = range.end;
    let mut skip_to = base;
    text[range]
        .grapheme_indices(true)
        .filter_map(move |(i, g)| {
            let at = base + i;
            if at < skip_to {
                return None;
            }
            match images
                .iter()
                .find(|m| m.src.start == at && m.src.end <= end)
            {
                Some(image) => {
                    skip_to = image.src.end;
                    Some((image.src.clone(), Some(image)))
                }
                None => Some((at..at + g.len(), None)),
            }
        })
}

/// Plain one-line projection for surfaces that only need to read the text.
pub(crate) fn flat(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for image in images(text) {
        out.push_str(&text[at..image.src.start]);
        out.push_str(&image.label());
        at = image.src.end;
    }
    out.push_str(&text[at..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    const A: &str = "/tmp/forge-group-images-1000/group-AbC123xyz.png";
    const B: &str = "/var/tmp/forge-group-images-0/group-q_9-Z.jpg";

    #[test]
    fn only_exact_forge_paths_are_images_and_numbering_follows_order() {
        let text = format!("see {A}\n@Atlas {B} /tmp/other.png {A}x ({A}) @{A}");
        let found = images(&text);
        assert_eq!(found.len(), 2);
        assert_eq!((&text[found[0].src.clone()], found[0].n), (A, 1));
        assert_eq!((&text[found[1].src.clone()], found[1].n), (B, 2));
        assert_eq!(
            flat(&text),
            text.replacen(A, "[Image #1]", 1)
                .replacen(B, "[Image #2]", 1)
        );
        assert!(images("/tmp/forge-group-images-1000/other.png").is_empty());
        assert!(images("/tmp/forge-group-images-x/group-a.png").is_empty());
        assert!(images("/tmp/forge-group-images-1/group-a.gif").is_empty());
        assert!(images("/tmp/../forge-group-images-1/group-a.png").is_empty());
    }

    #[test]
    fn clusters_keep_text_and_make_each_path_one_stop() {
        let text = format!("a中 {A} e\u{301}");
        let found = images(&text);
        let all: Vec<_> = clusters(&text, 0..text.len(), &found).collect();
        assert_eq!(all.iter().filter(|(_, i)| i.is_some()).count(), 1);
        let joined: String = all.iter().map(|(r, _)| &text[r.clone()]).collect();
        assert_eq!(joined, text);
        let fitted = fit(found, 5);
        assert!(fitted.is_empty());
    }
}
