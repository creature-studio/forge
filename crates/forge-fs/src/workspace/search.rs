//! Bounded, in-process search. No external ripgrep executable is required.
use super::{SearchHit, SearchOptions, DEFAULT_EXCLUSIONS};
mod file_query;
use anyhow::Result;
use file_query::FileQuery;
use ignore::{WalkBuilder, WalkState};
use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;

const MAX_HITS: usize = 2000;
const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;
const MAX_PATHS: usize = 100_000;
const MAX_INDEX_BYTES: usize = 32 * 1024 * 1024;

/// The same bounded UTF-8 text domain used by content search.
pub struct ContentContext {
    pub lines: Vec<String>,
}

impl ContentContext {
    pub fn load(path: &Path, cancel: &AtomicBool) -> Result<Self> {
        anyhow::ensure!(!cancel.load(Ordering::Relaxed), "Context cancelled");
        anyhow::ensure!(
            fs::metadata(path)?.is_file(),
            "Context is not a regular file"
        );
        let file = fs::File::open(path)?;
        let metadata = file.metadata()?;
        anyhow::ensure!(metadata.is_file(), "Context is not a regular file");
        anyhow::ensure!(metadata.len() <= MAX_FILE_BYTES, "Context exceeds 2 MiB");
        let mut bytes = Vec::new();
        file.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes)?;
        anyhow::ensure!(
            bytes.len() as u64 <= MAX_FILE_BYTES,
            "Context exceeds 2 MiB"
        );
        Self::from_text(std::str::from_utf8(&bytes)?, cancel)
    }

    /// Keep an in-memory editor draft and its result preview on exactly the
    /// same bounded UTF-8 line domain as the on-disk search.
    pub fn from_text(text: &str, cancel: &AtomicBool) -> Result<Self> {
        anyhow::ensure!(!cancel.load(Ordering::Relaxed), "Context cancelled");
        anyhow::ensure!(text.len() as u64 <= MAX_FILE_BYTES, "Context exceeds 2 MiB");
        anyhow::ensure!(
            !text.as_bytes().contains(&0),
            "Binary file: context unavailable"
        );
        Ok(Self {
            lines: text.lines().map(str::to_owned).collect(),
        })
    }
}

/// The single matcher shared by content scanning and full-line highlighting.
/// All returned offsets are UTF-8 byte boundaries; regex matching keeps
/// zero-width matches, even though no character can be highlighted.
#[derive(Clone)]
pub struct ContentMatcher {
    pattern: regex::Regex,
    empty: bool,
    plain_literal: bool,
}

impl ContentMatcher {
    /// Compatibility entry point. Ordinary search is case-insensitive by default.
    pub fn new(query: &str, regex: bool) -> Result<Self> {
        Self::with_options(
            query,
            &SearchOptions {
                regex,
                ..Default::default()
            },
        )
    }

    pub fn with_options(query: &str, options: &SearchOptions) -> Result<Self> {
        let pattern =
            Self::compile_regex(query, options.match_case, options.whole_word, options.regex)?;
        Ok(Self {
            pattern,
            empty: query.is_empty(),
            plain_literal: !options.regex && !options.whole_word,
        })
    }

    /// Preview, the live editor and the workspace share one notion of a match.
    pub fn compile_regex(
        query: &str,
        match_case: bool,
        whole_word: bool,
        regex: bool,
    ) -> Result<regex::Regex> {
        let pattern = if regex {
            query.to_owned()
        } else {
            regex::escape(query)
        };
        // Unicode half-boundaries constrain the two neighbors without
        // requiring the expression itself to begin/end with a word char.
        // Thus punctuation-bearing identifiers such as C++ remain usable.
        let pattern = if whole_word {
            format!(r"\b{{start-half}}(?:{pattern})\b{{end-half}}")
        } else {
            pattern
        };
        Ok(regex::RegexBuilder::new(&pattern)
            .case_insensitive(!match_case)
            .build()?)
    }

    pub fn ranges(&self, text: &str) -> Vec<std::ops::Range<usize>> {
        if self.empty {
            return Vec::new();
        }
        self.pattern
            .find_iter(text)
            .take(512)
            .map(|m| m.start()..m.end())
            .collect()
    }
}

fn effective_options(options: &SearchOptions) -> SearchOptions {
    let mut options = options.clone();
    options.content = false;
    options.regex = false;
    options.match_case = false;
    options.whole_word = false;
    options.extension = options.extension.trim_start_matches('.').into();
    options
        .excluded
        .extend(DEFAULT_EXCLUSIONS.iter().map(|s| (*s).into()));
    options
}

fn walker(root: &Path, options: &SearchOptions) -> WalkBuilder {
    let excluded = effective_options(options).excluded;
    let mut walk = WalkBuilder::new(root);
    walk.hidden(!options.show_hidden)
        .follow_links(false)
        .threads(
            std::thread::available_parallelism()
                .map_or(2, usize::from)
                .clamp(1, 4),
        )
        .filter_entry(move |entry| {
            let name = entry.file_name().to_string_lossy();
            name != ".git"
                && (entry.depth() == 0
                    || !(entry.file_type().is_some_and(|t| t.is_dir())
                        && excluded.contains(name.as_ref())))
        });
    walk
}

fn eligible(path: &Path, options: &SearchOptions) -> bool {
    (options.extension.is_empty()
        || path.extension().and_then(|s| s.to_str())
            == Some(options.extension.trim_start_matches('.')))
        && options
            .allowed
            .as_ref()
            .is_none_or(|set| set.contains(path))
}

/// A single workspace snapshot. Queries never touch the filesystem.
/// The owner invalidates this snapshot on watcher events and workspace changes.
pub struct FileIndex {
    root: PathBuf,
    options: SearchOptions,
    paths: Vec<PathBuf>,
    pub truncated: bool,
    pub skipped: usize,
}

impl FileIndex {
    pub fn matches(&self, root: &Path, options: &SearchOptions) -> bool {
        self.root == root && self.options == effective_options(options)
    }

    pub fn build(root: &Path, options: &SearchOptions, cancel: &AtomicBool) -> Result<Self> {
        // Report an inaccessible root, but tolerate individual disappearing/unreadable files.
        fs::read_dir(root)?;
        let paths = Mutex::new((Vec::new(), 0usize, false));
        let skipped = AtomicUsize::new(0);
        walker(root, options).build_parallel().run(|| {
            Box::new(|entry| {
                if cancel.load(Ordering::Relaxed) {
                    return WalkState::Quit;
                }
                let entry = match entry {
                    Ok(entry) => entry,
                    Err(_) => {
                        skipped.fetch_add(1, Ordering::Relaxed);
                        return WalkState::Continue;
                    }
                };
                if entry.file_type().is_some_and(|t| t.is_file()) && eligible(entry.path(), options)
                {
                    let mut state = paths.lock().unwrap();
                    let bytes = entry.path().as_os_str().len() + std::mem::size_of::<PathBuf>();
                    if state.0.len() >= MAX_PATHS || state.1 + bytes > MAX_INDEX_BYTES {
                        state.2 = true;
                        return WalkState::Quit;
                    }
                    state.1 += bytes;
                    state.0.push(entry.into_path());
                }
                WalkState::Continue
            })
        });
        let (mut paths, _, truncated) = paths.into_inner().unwrap();
        paths.sort();
        Ok(Self {
            root: root.to_owned(),
            options: effective_options(options),
            paths,
            truncated,
            skipped: skipped.into_inner(),
        })
    }

    pub fn query(&self, query: &str, cancel: &AtomicBool) -> Vec<SearchHit> {
        // Keep only the best 2,000 rows, even for an empty or very broad query.
        let mut hits = std::collections::BinaryHeap::new();
        let query = FileQuery::new(query);
        for (index, path) in self.paths.iter().enumerate() {
            if cancel.load(Ordering::Relaxed) {
                return Vec::new();
            }
            let relative = path
                .strip_prefix(&self.root)
                .unwrap_or(path)
                .to_string_lossy();
            let basename = path.file_name().unwrap_or_default().to_string_lossy();
            if let Some(score) = query.score(&relative, &basename) {
                hits.push((score, index));
                if hits.len() > MAX_HITS {
                    hits.pop();
                }
            }
        }
        if cancel.load(Ordering::Relaxed) {
            return Vec::new();
        }
        hits.into_sorted_vec()
            .into_iter()
            .map(|(score, index)| SearchHit {
                path: self.paths[index].clone(),
                line: 1,
                text: String::new(),
                score,
                content: false,
                match_ranges: Vec::new(),
                first_column: 1,
                text_start: 0,
            })
            .collect()
    }

    /// For an empty quick-open query, prioritize known open/recent paths
    /// without bypassing the index's exclusions or 2,000-result budget.
    /// Return order is authoritative, even if the preferred paths would
    /// have fallen outside the ordinary empty query's bounded heap.
    pub fn query_with_preferred(
        &self,
        query: &str,
        preferred: &[PathBuf],
        cancel: &AtomicBool,
    ) -> Vec<SearchHit> {
        if !query.trim().is_empty() || preferred.is_empty() {
            return self.query(query, cancel);
        }
        let mut seen = std::collections::HashSet::<&Path>::new();
        let mut result = Vec::new();
        for candidate in preferred {
            if cancel.load(Ordering::Relaxed) {
                return Vec::new();
            }
            // build() sorts paths; membership must be proven from that
            // snapshot, rather than stat/open an arbitrary preferred path.
            let Ok(index) = self.paths.binary_search(candidate) else {
                continue;
            };
            let path = &self.paths[index];
            if seen.insert(path.as_path()) {
                result.push(SearchHit {
                    path: path.clone(),
                    line: 1,
                    text: String::new(),
                    score: result.len(),
                    content: false,
                    match_ranges: Vec::new(),
                    first_column: 1,
                    text_start: 0,
                });
            }
            if result.len() >= MAX_HITS {
                return result;
            }
        }
        let mut ordinary = self.query(query, cancel);
        if cancel.load(Ordering::Relaxed) {
            return Vec::new();
        }
        ordinary.retain(|hit| !seen.contains(hit.path.as_path()));
        ordinary.truncate(MAX_HITS - result.len());
        if !result.is_empty() {
            for hit in &mut ordinary {
                // Preserve ordinary ordering and keep all preferred scores
                // before ordinary scores for consumers that inspect score.
                hit.score = hit.score.saturating_add(MAX_HITS);
            }
        }
        result.extend(ordinary);
        result
    }
}

pub fn search(
    root: &Path,
    query: &str,
    options: &SearchOptions,
    cancel: &AtomicBool,
) -> Result<Vec<SearchHit>> {
    if !options.content {
        return Ok(FileIndex::build(root, options, cancel)?.query(query, cancel));
    }
    search_stream(root, query, options, cancel, |_| {})
}

/// Parallel fallback using the existing regex engine and ignore walker.
/// Each worker reuses a bounded read buffer; the shared hit budget stops traversal early.
/// The callback must be fast and nonblocking. It receives at most 2,000 hits.
pub fn search_stream(
    root: &Path,
    query: &str,
    options: &SearchOptions,
    cancel: &AtomicBool,
    on_hit: impl Fn(&SearchHit) + Sync,
) -> Result<Vec<SearchHit>> {
    search_stream_with_overlays(root, query, options, &HashMap::new(), cancel, on_hit)
}

/// Search the same workspace and filters while preferring current unsaved
/// editor text. Overlays never add paths: only regular files discovered by
/// the existing ignore/extension/allowed walker can use their in-memory text.
/// Invalid oversized or binary overlays are skipped, not replaced by stale disk text.
pub fn search_stream_with_overlays(
    root: &Path,
    query: &str,
    options: &SearchOptions,
    overlays: &HashMap<PathBuf, String>,
    cancel: &AtomicBool,
    on_hit: impl Fn(&SearchHit) + Sync,
) -> Result<Vec<SearchHit>> {
    if query.is_empty() || cancel.load(Ordering::Relaxed) {
        return Ok(Vec::new());
    }
    let matcher = ContentMatcher::with_options(query, options)?;
    search_stream_with_matcher(root, options, overlays, cancel, &matcher, on_hit)
}

/// Reuse the exact compiled matcher that the UI will use to present these hits.
/// The caller's filters still control which files can be read.
pub fn search_stream_with_matcher(
    root: &Path,
    options: &SearchOptions,
    overlays: &HashMap<PathBuf, String>,
    cancel: &AtomicBool,
    matcher: &ContentMatcher,
    on_hit: impl Fn(&SearchHit) + Sync,
) -> Result<Vec<SearchHit>> {
    if matcher.empty || cancel.load(Ordering::Relaxed) {
        return Ok(Vec::new());
    }
    fs::read_dir(root)?;
    let hits = Mutex::new(Vec::new());
    let full = AtomicBool::new(false);
    walker(root, options).build_parallel().run(|| {
        let mut bytes = Vec::new();
        let hits = &hits;
        let full = &full;
        let on_hit = &on_hit;
        // Regex scratch space is per worker instead of contended across threads.
        let matcher = (*matcher).clone();
        Box::new(move |entry| {
            if cancel.load(Ordering::Relaxed) || full.load(Ordering::Relaxed) {
                return WalkState::Quit;
            }
            let Ok(entry) = entry else {
                return WalkState::Continue;
            };
            if !entry.file_type().is_some_and(|t| t.is_file()) || !eligible(entry.path(), options) {
                return WalkState::Continue;
            }
            let path = entry.path();
            let text = if let Some(draft) = overlays.get(path) {
                if draft.len() as u64 > MAX_FILE_BYTES || draft.as_bytes().contains(&0) {
                    return WalkState::Continue;
                }
                draft.as_str()
            } else {
                let Ok(file) = fs::File::open(path) else {
                    return WalkState::Continue;
                };
                if file
                    .metadata()
                    .map_or(true, |m| !m.is_file() || m.len() > MAX_FILE_BYTES)
                {
                    return WalkState::Continue;
                }
                bytes.clear();
                if file
                    .take(MAX_FILE_BYTES + 1)
                    .read_to_end(&mut bytes)
                    .is_err()
                    || bytes.len() as u64 > MAX_FILE_BYTES
                    || bytes.contains(&0)
                {
                    return WalkState::Continue;
                }
                let Ok(text) = std::str::from_utf8(&bytes) else {
                    return WalkState::Continue;
                };
                text
            };
            // Most files do not contain the literal. Run the exact same compiled
            // matcher once on the file to skip thousands of per-line traversals.
            // Never do this with a regex: ^/$ can match individual line boundaries.
            // A cross-line literal is at worst a false positive for the subsequent
            // per-line scan, which remains the sole source of result ranges.
            if matcher.plain_literal && !matcher.pattern.is_match(text) {
                return WalkState::Continue;
            }
            for (index, line) in text.lines().enumerate() {
                if cancel.load(Ordering::Relaxed) || full.load(Ordering::Relaxed) {
                    return WalkState::Quit;
                }
                let match_ranges = matcher.ranges(line);
                let Some(first) = match_ranges.first() else {
                    continue;
                };
                // Include the hit even when it is far beyond column 400.
                // Metadata describes the original line, so renderers must not
                // re-evaluate whole-word/anchors on a truncated excerpt.
                let first_column = 1 + line[..first.start].chars().count();
                let text_start = line[..first.start]
                    .char_indices()
                    .rev()
                    .nth(119)
                    .map_or(0, |(offset, _)| offset);
                let text = line[text_start..].chars().take(400).collect();
                let hit = SearchHit {
                    path: path.to_owned(),
                    line: index + 1,
                    text,
                    score: 0,
                    content: true,
                    match_ranges,
                    first_column,
                    text_start,
                };
                let mut hits = hits.lock().unwrap();
                if hits.len() == MAX_HITS || cancel.load(Ordering::Relaxed) {
                    return WalkState::Quit;
                }
                on_hit(&hit);
                hits.push(hit);
                if hits.len() == MAX_HITS {
                    full.store(true, Ordering::Relaxed);
                    return WalkState::Quit;
                }
            }
            WalkState::Continue
        })
    });
    let mut hits = hits.into_inner().unwrap();
    hits.sort_by(|a, b| a.path.cmp(&b.path).then(a.line.cmp(&b.line)));
    Ok(hits)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn context_is_bounded_and_reports_unreadable_text() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("context");
        let cancel = AtomicBool::new(false);
        assert!(ContentContext::load(&path, &cancel).is_err());
        for bytes in [
            b"binary\0".to_vec(),
            b"invalid\xff".to_vec(),
            vec![b'x'; MAX_FILE_BYTES as usize + 1],
        ] {
            fs::write(&path, bytes).unwrap();
            assert!(ContentContext::load(&path, &cancel).is_err());
        }
        fs::write(&path, "before\r\n界needle[42]\r\nafter").unwrap();
        let context = ContentContext::load(&path, &cancel).unwrap();
        assert_eq!(context.lines, ["before", "界needle[42]", "after"]);
        let literal_hit = 3..13;
        assert_eq!(
            ContentMatcher::new("needle[42]", false)
                .unwrap()
                .ranges(&context.lines[1]),
            [literal_hit]
        );
        let regex_hit = 0..13;
        let case_insensitive_hit = 3..9;
        assert_eq!(
            ContentMatcher::new(r"界needle\[\d+\]", true)
                .unwrap()
                .ranges(&context.lines[1]),
            [regex_hit]
        );
        assert_eq!(
            ContentMatcher::new("NEEDLE", false)
                .unwrap()
                .ranges(&context.lines[1]),
            [case_insensitive_hit]
        );
        let case_sensitive = SearchOptions {
            match_case: true,
            ..Default::default()
        };
        assert!(ContentMatcher::with_options("NEEDLE", &case_sensitive)
            .unwrap()
            .ranges(&context.lines[1])
            .is_empty());
        assert!(ContentMatcher::new("[", true).is_err());
        cancel.store(true, Ordering::Relaxed);
        assert!(ContentContext::load(&path, &cancel).is_err());
    }

    #[test]
    fn content_matching_options_are_shared_and_byte_exact() {
        let rootdir = tempfile::tempdir().unwrap();
        let root = rootdir.path();
        let text = "Needle needle needlex\nC++ c++ xC++ C++x\n中文 中文词，中文\n\n界needle[42]";
        fs::write(root.join("a.txt"), text).unwrap();
        let cancel = AtomicBool::new(false);
        let context = ContentContext::load(&root.join("a.txt"), &cancel).unwrap();
        let mut options = SearchOptions {
            content: true,
            ..Default::default()
        };
        for (query, case, word, regex, expected_count) in [
            ("needle", false, false, false, 2),
            ("needle", true, true, false, 1),
            ("Needle", true, true, false, 1),
            ("C++", false, true, false, 1),
            ("中文", false, true, false, 1),
            (r"needle\[\d+\]", false, false, true, 1),
            ("^$", true, false, true, 1),
        ] {
            options.match_case = case;
            options.whole_word = word;
            options.regex = regex;
            let matcher = ContentMatcher::with_options(query, &options).unwrap();
            let hits = search(root, query, &options, &cancel).unwrap();
            assert_eq!(hits.len(), expected_count, "{query}");
            for hit in hits {
                let line = &context.lines[hit.line - 1];
                assert_eq!(hit.match_ranges, matcher.ranges(line));
                assert_eq!(
                    hit.first_column,
                    line[..hit.match_ranges[0].start].chars().count() + 1
                );
                for range in &hit.match_ranges {
                    assert!(line.is_char_boundary(range.start) && line.is_char_boundary(range.end));
                }
            }
        }
        options.regex = false;
        options.whole_word = true;
        options.match_case = false;
        let m = ContentMatcher::with_options("C++", &options).unwrap();
        assert_eq!(m.ranges("C++ c++ xC++ C++x"), [0..3, 4..7]);
        let m = ContentMatcher::with_options("中文", &options).unwrap();
        assert_eq!(m.ranges("中文 中文词，中文"), [0..6, 19..25]);
        options.regex = true;
        assert!(ContentMatcher::with_options("[", &options).is_err());
    }

    #[test]
    fn overlays_replace_only_eligible_disk_files_and_excerpt_contains_late_hit() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("workspace");
        fs::create_dir(&root).unwrap();
        fs::create_dir(root.join(".git")).unwrap();
        fs::create_dir(root.join("target")).unwrap();
        for name in [
            "real.txt",
            "wrong.rs",
            "oversized.txt",
            ".git/no.txt",
            "target/no.txt",
        ] {
            fs::write(root.join(name), "old needle").unwrap();
        }
        fs::write(dir.path().join("outside.txt"), "old needle").unwrap();
        let draft = format!("new first\n{}fresh needle tail", "界".repeat(650));
        let overlays = HashMap::from([
            (root.join("real.txt"), draft.clone()),
            (root.join("wrong.rs"), "fresh needle".into()),
            (
                root.join("oversized.txt"),
                "x".repeat(MAX_FILE_BYTES as usize + 1),
            ),
            (root.join("target/no.txt"), "fresh needle".into()),
            (root.join(".git/no.txt"), "fresh needle".into()),
            (root.join("not-existing.txt"), "fresh needle".into()),
            (dir.path().join("outside.txt"), "fresh needle".into()),
        ]);
        let options = SearchOptions {
            content: true,
            extension: "txt".into(),
            ..Default::default()
        };
        let cancel = AtomicBool::new(false);
        let found = search_stream_with_overlays(
            &root,
            "fresh needle",
            &options,
            &overlays,
            &cancel,
            |_| {},
        )
        .unwrap();
        assert_eq!(found.len(), 1);
        let hit = &found[0];
        assert_eq!(hit.path, root.join("real.txt"));
        assert_eq!(hit.line, 2);
        let expected_match = 1950..1962;
        assert_eq!(hit.match_ranges, [expected_match]);
        assert!(hit.text_start > 0);
        assert!(hit.text.contains("fresh needle"));
        let range = &hit.match_ranges[0];
        assert_eq!(
            &hit.text[range.start - hit.text_start..range.end - hit.text_start],
            "fresh needle"
        );
        assert!(search_stream_with_overlays(
            &root,
            "old needle",
            &options,
            &overlays,
            &cancel,
            |_| {}
        )
        .unwrap()
        .is_empty());
        assert_eq!(
            fs::read_to_string(root.join("real.txt")).unwrap(),
            "old needle"
        );
        let context = ContentContext::from_text(&draft, &cancel).unwrap();
        assert!(context.lines[1].ends_with("fresh needle tail"));
        let mut excluded = options.clone();
        excluded.allowed = Some(HashSet::new());
        assert!(search_stream_with_overlays(
            &root,
            "needle",
            &excluded,
            &overlays,
            &cancel,
            |_| {}
        )
        .unwrap()
        .is_empty());
        cancel.store(true, Ordering::Relaxed);
        assert!(
            search_stream_with_overlays(&root, "needle", &options, &overlays, &cancel, |_| {})
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn custom_exclusions_extend_defaults_and_git_is_always_hidden() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for folder in DEFAULT_EXCLUSIONS
            .iter()
            .copied()
            .chain([".git", "custom", "src"])
        {
            fs::create_dir(root.join(folder)).unwrap();
            fs::write(root.join(folder).join("match.txt"), "needle").unwrap();
        }
        fs::write(root.join(".gitignore"), "ignored.txt\n").unwrap();
        fs::write(root.join("ignored.txt"), "needle").unwrap();
        fs::write(root.join(".hidden"), "needle").unwrap();
        let mut options = SearchOptions {
            show_hidden: true,
            excluded: ["custom".into()].into(),
            ..Default::default()
        };
        let cancel = AtomicBool::new(false);
        let index = FileIndex::build(root, &options, &cancel).unwrap();
        let hits = index.query("match", &cancel);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].path, root.join("src/match.txt"));
        options.content = true;
        let hits = search(root, "needle", &options, &cancel).unwrap();
        assert_eq!(hits.len(), 2);
        assert!(hits.iter().any(|hit| hit.path == root.join(".hidden")));
    }

    #[test]
    fn cached_queries_do_not_enumerate_or_read_disk_and_keys_include_options() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("workspace");
        fs::create_dir(&root).unwrap();
        fs::write(root.join("application.rs"), "hello").unwrap();
        let cancel = AtomicBool::new(false);
        let options = SearchOptions::default();
        let index = FileIndex::build(&root, &options, &cancel).unwrap();
        assert_eq!(index.query("app", &cancel).len(), 1);
        // Even the directory no longer exists: a second query must be memory-only.
        fs::remove_dir_all(&root).unwrap();
        assert_eq!(index.query("aprs", &cancel).len(), 1);
        assert!(index.matches(&root, &options));
        assert!(!index.matches(dir.path(), &options));
        let mut changed = options.clone();
        changed.show_hidden = true;
        assert!(!index.matches(&root, &changed));
        changed = options.clone();
        changed.allowed = Some(HashSet::new());
        assert!(!index.matches(&root, &changed));
        cancel.store(true, Ordering::Relaxed);
        assert!(index.query("app", &cancel).is_empty());
    }

    #[test]
    fn parallel_content_stream_preserves_lines_literals_limits_and_cancellation() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(
            root.join("code.txt"),
            format!("first\r\nneedle[42]\r\n{}\n", "界".repeat(600)),
        )
        .unwrap();
        fs::write(root.join("binary"), b"needle\0").unwrap();
        fs::write(root.join("invalid"), b"needle\xff").unwrap();
        fs::write(root.join("large"), vec![b'n'; MAX_FILE_BYTES as usize + 1]).unwrap();
        let cancel = AtomicBool::new(false);
        let mut options = SearchOptions {
            content: true,
            ..Default::default()
        };
        let streamed = Mutex::new(Vec::new());
        let hits = search_stream(root, "needle[42]", &options, &cancel, |h| {
            streamed.lock().unwrap().push(h.line)
        })
        .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].line, 2);
        assert_eq!(*streamed.lock().unwrap(), [2]);
        assert_eq!(
            search(root, "界", &options, &cancel).unwrap()[0]
                .text
                .chars()
                .count(),
            400
        );
        options.regex = true;
        assert_eq!(
            search(root, r"needle\[\d+\]", &options, &cancel)
                .unwrap()
                .len(),
            1
        );
        assert!(search(root, "[", &options, &cancel).is_err());
        assert!(search(root, "", &options, &cancel).unwrap().is_empty());
        options.regex = false;
        fs::write(root.join("many"), "needle\n".repeat(3000)).unwrap();
        assert_eq!(
            search(root, "needle", &options, &cancel).unwrap().len(),
            MAX_HITS
        );
        let calls = AtomicUsize::new(0);
        search_stream(root, "needle", &options, &cancel, |_| {
            calls.fetch_add(1, Ordering::Relaxed);
            cancel.store(true, Ordering::Relaxed);
        })
        .unwrap();
        // A worker can already be waiting for the hit lock when cancellation occurs.
        assert!(calls.load(Ordering::Relaxed) <= 4);
        assert!(search(root, "needle", &options, &cancel)
            .unwrap()
            .is_empty());
        assert!(
            FileIndex::build(&root.join("missing"), &options, &AtomicBool::new(false)).is_err()
        );
    }

    #[test]
    fn filename_ranking_considers_files_after_the_result_limit() {
        let dir = tempfile::tempdir().unwrap();
        let cancel = AtomicBool::new(false);
        // Construct a snapshot directly to isolate ranking from traversal order.
        let mut paths: Vec<_> = (0..2500)
            .map(|n| dir.path().join(format!("a{n:04}-very-long.rs")))
            .collect();
        paths.push(dir.path().join("z.rs"));
        let index = FileIndex {
            root: dir.path().into(),
            options: SearchOptions::default(),
            paths,
            truncated: false,
            skipped: 0,
        };
        let hits = index.query("rs", &cancel);
        assert_eq!(hits.len(), MAX_HITS);
        assert!(hits[0].path.ends_with("z.rs"));
    }

    #[test]
    #[ignore = "explicit timing fixture; run with --ignored --nocapture"]
    fn search_timings() {
        let dir = tempfile::tempdir().unwrap();
        for n in 0..4000 {
            fs::write(
                dir.path().join(format!("file-{n:04}.rs")),
                "line one\nlet needle = 42;\n".repeat(100),
            )
            .unwrap();
        }
        let cancel = AtomicBool::new(false);
        let options = SearchOptions::default();
        let start = std::time::Instant::now();
        let index = FileIndex::build(dir.path(), &options, &cancel).unwrap();
        let indexed = start.elapsed();
        let start = std::time::Instant::now();
        for query in ["f", "fi", "file", "file3", "file39"] {
            index.query(query, &cancel);
        }
        let queried = start.elapsed();
        let start = std::time::Instant::now();
        let content = SearchOptions {
            content: true,
            ..options
        };
        let hits = search(dir.path(), "needle", &content, &cancel).unwrap();
        let matched = start.elapsed();
        let start = std::time::Instant::now();
        search(dir.path(), "absent-pattern", &content, &cancel).unwrap();
        println!("4,000 files / 10 MB: index={indexed:?}; five cached queries={queried:?}; content cap={} in {matched:?}; full no-match scan={:?}", hits.len(), start.elapsed());
    }
}
