//! Prepared fuzzy query for cached, workspace-relative file paths.
//!
//! A small deterministic rank replaces filename-only matching. This module
//! never walks disk or builds a lowercase copy of each indexed path.
#[derive(Debug, Clone, Copy)]
struct Match {
    kind: usize, // exact, prefix, contiguous, subsequence
    cost: usize,
}

struct Needle {
    chars: Vec<char>,
    failure: Vec<usize>,
}

impl Needle {
    fn new(value: &str) -> Self {
        let chars: Vec<_> = value.chars().flat_map(char::to_lowercase).collect();
        // KMP prefix table: reused for each candidate and each query term.
        let mut failure = vec![0; chars.len()];
        let mut n = 0;
        for i in 1..chars.len() {
            while n > 0 && chars[i] != chars[n] {
                n = failure[n - 1];
            }
            if chars[i] == chars[n] {
                n += 1;
            }
            failure[i] = n;
        }
        Self { chars, failure }
    }

    fn score(&self, haystack: &str) -> Option<Match> {
        if haystack.is_ascii() {
            self.scan(
                haystack
                    .bytes()
                    .map(|byte| fold_separator(byte as char).to_ascii_lowercase()),
            )
        } else {
            self.scan(
                haystack
                    .chars()
                    .flat_map(|ch| fold_separator(ch).to_lowercase()),
            )
        }
    }

    fn scan(&self, mut haystack: impl Iterator<Item = char>) -> Option<Match> {
        if self.chars.is_empty() {
            return Some(Match { kind: 0, cost: 0 });
        }
        let mut common = 0;
        let mut fuzzy = 0;
        let mut first = 0;
        let mut last = 0;
        let mut at = 0;
        while let Some(ch) = haystack.next() {
            // Greedy subsequence is a fallback, not a prerequisite for
            // contiguous matching. KMP still finds a later contiguous run.
            if fuzzy < self.chars.len() && ch == self.chars[fuzzy] {
                if fuzzy == 0 {
                    first = at;
                }
                fuzzy += 1;
                last = at;
            }
            while common > 0 && ch != self.chars[common] {
                common = self.failure[common - 1];
            }
            if ch == self.chars[common] {
                common += 1;
                if common == self.chars.len() {
                    let start = at + 1 - common;
                    if start == 0 {
                        let kind = if haystack.next().is_none() { 0 } else { 1 };
                        return Some(Match { kind, cost: 0 });
                    }
                    return Some(Match {
                        kind: 2,
                        cost: start,
                    });
                }
            }
            at += 1;
        }
        (fuzzy == self.chars.len()).then(|| {
            let gaps = last + 1 - first - fuzzy;
            Match {
                kind: 3,
                cost: first.saturating_add(gaps.saturating_mul(4)),
            }
        })
    }
}

fn fold_separator(ch: char) -> char {
    if cfg!(windows) && ch == '\\' {
        '/'
    } else {
        ch
    }
}

// Encode rank tiers into the existing SearchHit.score API (lower is better).
// A long path or gaps cannot overtake a stronger semantic match.
const RANK_BAND: usize = 1 << 20;

pub(super) struct FileQuery {
    whole: Needle,
    terms: Vec<Needle>,
    explicit_path: bool,
}

impl FileQuery {
    pub(super) fn new(value: &str) -> Self {
        let value = value.trim().replace('\\', "/");
        let value = value.trim_start_matches("./");
        let terms: Vec<_> = value.split_whitespace().map(Needle::new).collect();
        Self {
            whole: Needle::new(value),
            terms,
            explicit_path: value.contains('/'),
        }
    }

    pub(super) fn score(&self, relative: &str, basename: &str) -> Option<usize> {
        let path_cost = relative.len().saturating_mul(2).saturating_add(
            relative
                .bytes()
                .filter(|&byte| byte == b'/' || (cfg!(windows) && byte == b'\\'))
                .count()
                .saturating_mul(16),
        );
        let name_cost = basename.len().saturating_mul(8).saturating_add(path_cost);
        let rank = |tier: usize, cost: usize| tier * RANK_BAND + cost.min(RANK_BAND - 1);
        if self.whole.chars.is_empty() {
            return Some(rank(0, name_cost));
        }
        // Root-level files require no duplicate scan; an exact relative path
        // is always more specific than the same basename in a directory.
        let name = if self.explicit_path {
            None
        } else {
            self.whole.score(basename)
        };
        if let Some(m) = name {
            if m.kind == 0 {
                return Some(rank(if basename == relative { 0 } else { 1 }, name_cost));
            }
            if m.kind <= 2 {
                return Some(rank(m.kind + 1, name_cost.saturating_add(m.cost)));
            }
        }
        let path = if basename == relative {
            name
        } else {
            self.whole.score(relative)
        };
        if let Some(m) = path {
            if m.kind == 0 {
                return Some(rank(0, path_cost));
            }
            if m.kind <= 2 {
                let tier = if self.explicit_path {
                    m.kind + 1
                } else {
                    m.kind + 3
                };
                return Some(rank(tier, path_cost.saturating_add(m.cost)));
            }
        }

        // Try the entire literal first (important for actual filenames with
        // spaces). If it misses, allow independent terms in either path or
        // basename, including directory terms written in either order.
        if self.terms.len() > 1 {
            let all = self.terms.iter().try_fold(name_cost, |cost, term| {
                let best_name = term.score(basename).map(|m| m.kind * 64 + m.cost);
                let best_path = if basename == relative {
                    None
                } else {
                    term.score(relative).map(|m| m.kind * 64 + 24 + m.cost)
                };
                best_name
                    .into_iter()
                    .chain(best_path)
                    .min()
                    .map(|m| cost.saturating_add(m))
            });
            if let Some(cost) = all {
                return Some(rank(6, cost));
            }
        }
        name.map(|m| rank(7, name_cost.saturating_add(m.cost)))
            .or_else(|| path.map(|m| rank(8, path_cost.saturating_add(m.cost))))
    }
}

#[cfg(test)]
mod tests {
    use super::super::{FileIndex, MAX_HITS, MAX_INDEX_BYTES, MAX_PATHS};
    use crate::workspace::SearchOptions;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::AtomicBool;

    fn results(index: &FileIndex, root: &Path, query: &str) -> Vec<String> {
        index
            .query(query, &AtomicBool::new(false))
            .into_iter()
            .map(|hit| {
                hit.path
                    .strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect()
    }

    #[test]
    fn relative_path_term_ranking_and_literal_spaces() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        for rel in [
            "main.rs",
            "src/main.rs",
            "test/main.rs",
            "nested/long/main.rs",
            "src/main_helper.rs",
            "src/ui/search_panel.rs",
            "docs/main-rs-notes.md",
            "docs/Guide to Files.md",
            "docs/Guide to Something Files.md",
            "资料/项目总结.TXT",
            "Résumé.md",
        ] {
            let path = root.join(rel);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "text").unwrap();
        }
        let index =
            FileIndex::build(root, &SearchOptions::default(), &AtomicBool::new(false)).unwrap();
        let query = |value: &str| results(&index, root, value);
        assert_eq!(query("src/main.rs")[0], "src/main.rs");
        assert_eq!(query("./src/main.rs")[0], "src/main.rs");
        assert_eq!(query("src\\main.rs")[0], "src/main.rs");
        assert_eq!(query("src/ui/search")[0], "src/ui/search_panel.rs");
        assert_eq!(query("src main")[0], "src/main.rs");
        assert_eq!(query("main src")[0], "src/main.rs");
        assert_eq!(query("mnrs")[0], "main.rs");
        assert!(query("src main").iter().all(|p| p.starts_with("src/")));
        assert_eq!(
            &query("main.rs")[..4],
            [
                "main.rs",
                "src/main.rs",
                "test/main.rs",
                "nested/long/main.rs"
            ]
        );
        assert_eq!(query("guide to files.md")[0], "docs/Guide to Files.md");
        assert_eq!(query("资料 项目")[0], "资料/项目总结.TXT");
        assert_eq!(query("项目总结.txt")[0], "资料/项目总结.TXT");
        assert_eq!(query("RÉSUMÉ")[0], "Résumé.md");
        assert!(query("not-present").is_empty());
        // The search domain is the relative path, not the absolute root:
        // querying a root component doesn't match every file.
        assert!(query(root.to_str().unwrap()).is_empty());
        assert_eq!(query("main.rs"), query("main.rs"));
    }

    #[test]
    fn bounded_snapshot_rank_and_cancel_stable_even_at_limit() {
        let root = PathBuf::from("/workspace");
        let mut paths: Vec<_> = (0..MAX_HITS + 10)
            .map(|n| root.join(format!("dir-{n:04}/source-with-long-name.rs")))
            .collect();
        paths.push(root.join("src/main.rs"));
        paths.sort();
        let index = FileIndex {
            root: root.clone(),
            options: SearchOptions::default(),
            paths,
            truncated: false,
            skipped: 0,
        };
        assert_eq!(results(&index, &root, "rs").len(), MAX_HITS);
        assert_eq!(results(&index, &root, "src/main.rs"), ["src/main.rs"]);
        let cancel = AtomicBool::new(true);
        assert!(index.query("rs", &cancel).is_empty());
    }

    #[test]
    fn preferred_empty_query_preserves_order_filters_and_budget() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        fs::create_dir(root.join(".git")).unwrap();
        fs::write(root.join(".gitignore"), "ignored.txt\n").unwrap();
        fs::write(root.join("ignored.txt"), "text").unwrap();
        fs::create_dir_all(root.join("deeply-nested/long-directory")).unwrap();
        let one = root.join("deeply-nested/long-directory/zzz-preferred-first-long-file-name.rs");
        let two = root.join("deeply-nested/long-directory/aaa-preferred-second-long-file-name.rs");
        fs::write(&one, "text").unwrap();
        fs::write(&two, "text").unwrap();
        for n in 0..MAX_HITS + 10 {
            fs::write(root.join(format!("a{n:04}.rs")), "text").unwrap();
        }
        let cancel = AtomicBool::new(false);
        let index = FileIndex::build(root, &SearchOptions::default(), &cancel).unwrap();
        let ordinary = index.query("", &cancel);
        assert_eq!(ordinary.len(), MAX_HITS);
        assert!(!ordinary
            .iter()
            .any(|hit| hit.path == one || hit.path == two));
        let preferred = vec![
            one.clone(),
            root.join("ignored.txt"),
            two.clone(),
            one.clone(),
            root.join("missing.rs"),
            tmp.path().join("../outside.rs"),
        ];
        let hits = index.query_with_preferred("", &preferred, &cancel);
        assert_eq!(hits.len(), MAX_HITS);
        assert_eq!(&hits[0].path, &one);
        assert_eq!(&hits[1].path, &two);
        assert_eq!(hits.iter().filter(|hit| hit.path == one).count(), 1);
        assert!(!hits.iter().any(|hit| hit.path.ends_with("ignored.txt")));
        assert!(hits.windows(2).all(|pair| pair[0].score <= pair[1].score));
        let nonempty = index.query_with_preferred("a0000.rs", &preferred, &cancel);
        assert_eq!(nonempty[0].path, root.join("a0000.rs"));
        assert!(!nonempty
            .iter()
            .any(|hit| hit.path == one || hit.path == two));
        // An oversized preferred list itself is capped, and duplicates do
        // not consume the limit.
        let many: Vec<_> = index.paths.iter().rev().cloned().collect();
        let capped = index.query_with_preferred("", &many, &cancel);
        assert_eq!(capped.len(), MAX_HITS);
        assert_eq!(capped[0].path, many[0]);
        let cancelled = AtomicBool::new(true);
        assert!(index
            .query_with_preferred("", &preferred, &cancelled)
            .is_empty());
    }

    #[test]
    #[ignore = "explicit timing fixture; cargo test --release bounded_file_query_timings -- --ignored --nocapture"]
    fn bounded_file_query_timings() {
        let root = PathBuf::from("/workspace");
        let mut paths: Vec<_> = (0..MAX_PATHS)
            .map(|n| {
                root.join(format!(
                    "crates/module-{}/src/component-{n:05}/main_panel.rs",
                    n % 100
                ))
            })
            .collect();
        paths.sort();
        let size: usize = paths
            .iter()
            .map(|p| p.as_os_str().len() + std::mem::size_of::<PathBuf>())
            .sum();
        assert!(size <= MAX_INDEX_BYTES);
        let index = FileIndex {
            root,
            options: SearchOptions::default(),
            paths,
            truncated: false,
            skipped: 0,
        };
        let cancel = AtomicBool::new(false);
        for query in [
            "",
            "m",
            "mnpnrs",
            "main_panel.rs",
            "module-38 main_panel",
            "src/component-12345/main",
            "xyz",
        ] {
            let mut timings = Vec::new();
            for _ in 0..7 {
                let start = std::time::Instant::now();
                let result = index.query(query, &cancel);
                timings.push(start.elapsed());
                std::hint::black_box(result);
            }
            timings.sort();
            println!(
                "cached paths={} index_bytes={size} query={query:?} median={:?} max={:?}",
                MAX_PATHS, timings[3], timings[6]
            );
        }
    }
}
