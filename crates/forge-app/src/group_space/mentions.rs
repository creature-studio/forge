pub(crate) fn mentions_all(text: &str) -> bool {
    mention_tokens(text)
        .iter()
        .any(|token| token.eq_ignore_ascii_case("all"))
}

/// Whitespace/punctuation and CJK prose can introduce a mention; an
/// embedded ASCII local part such as name@example.com is not a mention.
fn mention_boundary(before: Option<char>) -> bool {
    before.is_none_or(|c| c.is_whitespace()
        || matches!(c, '(' | '[' | '{' | '（' | '：' | ':' | ',' | '，' | '。' | '！' | '？' | '、' | ';' | '；')
        || matches!(c as u32, 0x3040..=0x30ff | 0x3400..=0x4dbf | 0x4e00..=0x9fff | 0xac00..=0xd7af | 0x20000..=0x323af))
}
pub(crate) fn mention_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '-'
}

fn spans(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut previous_end = None;
    text.match_indices('@').filter_map(move |(index, _)| {
        let prefix = &text[..index];
        if !mention_boundary(prefix.chars().next_back())
            && previous_end != Some(prefix.strip_suffix('/').unwrap_or(prefix).len())
        {
            return None;
        }
        let rest = &text[index + 1..];
        let end = rest.find(|c: char| !mention_char(c)).unwrap_or(rest.len());
        let email_domain = rest[end..]
            .strip_prefix('.')
            .is_some_and(|tail| tail.chars().next().is_some_and(char::is_alphanumeric));
        if end == 0 || email_domain {
            return None;
        }
        let next = index + 1 + end;
        previous_end = Some(next);
        Some((next, &rest[..end]))
    })
}

pub(crate) fn mention_start(prefix: &str) -> bool {
    if mention_boundary(prefix.chars().next_back()) {
        return true;
    }
    let before = prefix.strip_suffix('/').unwrap_or(prefix);
    spans(before)
        .last()
        .is_some_and(|(end, _)| end == before.len())
}

pub(crate) fn mention_tokens(text: &str) -> Vec<&str> {
    text.lines()
        .filter(|line| !line.starts_with("> "))
        .flat_map(spans)
        .map(|(_, token)| token)
        .collect()
}
