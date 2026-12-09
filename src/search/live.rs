//! Live plain-text search.
//!
//! Plain-text files are not stored in SQLite. Their contents are read from the
//! filesystem when a query runs, so new and edited files are searchable without
//! a reindex. A small process-local cache avoids re-reading unchanged files.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Result;
use unicode_normalization::UnicodeNormalization;

use super::query::{Query, Term, TermField};
use super::{HIGHLIGHT_CLOSE, HIGHLIGHT_OPEN, Hit, MatchSource, collapse_whitespace};
use crate::extract::Kind;
use crate::index::{Db, Excludes, scan};

pub const DEFAULT_BYTE_BUDGET: u64 = 64 * 1024 * 1024;
pub const DEFAULT_TIME_BUDGET: Duration = Duration::from_millis(1000);
const DEFAULT_CACHE_BYTES: usize = 64 * 1024 * 1024;
const MAX_WALK_ENTRIES: usize = 200_000;
const SNIPPET_RADIUS: usize = 240;

#[derive(Clone, Debug)]
pub struct Options {
    pub exclude_patterns: Vec<String>,
    pub byte_budget: u64,
    pub time_budget: Duration,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            exclude_patterns: Vec::new(),
            byte_budget: DEFAULT_BYTE_BUDGET,
            time_budget: DEFAULT_TIME_BUDGET,
        }
    }
}

impl Options {
    pub fn new(exclude_patterns: Vec<String>) -> Self {
        Self {
            exclude_patterns,
            ..Self::default()
        }
    }
}

#[derive(Debug, Default, Clone)]
pub struct Report {
    pub partial: bool,
    pub note: Option<String>,
    pub scanned_bytes: u64,
    pub candidates: usize,
    notes: Vec<String>,
}

impl Report {
    fn add_note(&mut self, note: impl Into<String>) {
        self.partial = true;
        let note = note.into();
        if !self.notes.contains(&note) {
            self.notes.push(note);
        }
        self.note = Some(self.notes.join("; "));
    }
}

pub struct Results {
    pub hits: Vec<Hit>,
    pub report: Report,
}

/// Bounded process-local cache of decoded text, keyed by path and freshness.
pub struct Cache {
    inner: Mutex<CacheInner>,
    capacity: usize,
}

struct CacheInner {
    entries: HashMap<PathBuf, CacheEntry>,
    order: VecDeque<PathBuf>,
    bytes: usize,
}

struct CacheEntry {
    size: i64,
    mtime_ns: i64,
    text: Arc<str>,
}

impl Default for Cache {
    fn default() -> Self {
        Self::new(DEFAULT_CACHE_BYTES)
    }
}

impl Cache {
    pub fn new(capacity: usize) -> Self {
        Self {
            inner: Mutex::new(CacheInner {
                entries: HashMap::new(),
                order: VecDeque::new(),
                bytes: 0,
            }),
            capacity,
        }
    }

    fn get(&self, path: &Path, size: i64, mtime_ns: i64) -> Option<Arc<str>> {
        if self.capacity == 0 {
            return None;
        }
        let mut inner = self.inner.lock().unwrap();
        let entry = inner.entries.get(path)?;
        if entry.size != size || entry.mtime_ns != mtime_ns {
            let removed = inner.entries.remove(path)?;
            inner.order.retain(|p| p != path);
            inner.bytes = inner.bytes.saturating_sub(removed.text.len());
            return None;
        }
        let text = Arc::clone(&entry.text);
        inner.order.retain(|p| p != path);
        inner.order.push_back(path.to_path_buf());
        Some(text)
    }

    /// Cache `text` and return the shared copy. Files too large for the cache
    /// still get a usable `Arc` so a single big file is not silently skipped.
    fn insert(&self, path: &Path, size: i64, mtime_ns: i64, text: &str) -> Option<Arc<str>> {
        if self.capacity == 0 || text.len() > self.capacity / 2 {
            return None;
        }
        let text: Arc<str> = Arc::from(text);
        let mut inner = self.inner.lock().unwrap();
        if let Some(old) = inner.entries.remove(path) {
            inner.bytes = inner.bytes.saturating_sub(old.text.len());
            inner.order.retain(|p| p != path);
        }
        while inner.bytes + text.len() > self.capacity {
            let Some(oldest) = inner.order.pop_front() else {
                break;
            };
            if let Some(old) = inner.entries.remove(&oldest) {
                inner.bytes = inner.bytes.saturating_sub(old.text.len());
            }
        }
        inner.bytes += text.len();
        inner.order.push_back(path.to_path_buf());
        inner.entries.insert(
            path.to_path_buf(),
            CacheEntry {
                size,
                mtime_ns,
                text: Arc::clone(&text),
            },
        );
        Some(text)
    }
}

/// Tokenized text stored in one normalized string plus compact spans. Keeping
/// the folded bytes together avoids a heap allocation per token, which matters
/// when a query reads many megabytes of source or log text.
#[derive(Default)]
struct Tokens {
    folded: String,
    spans: Vec<TokenSpan>,
}

#[derive(Clone, Copy)]
struct TokenSpan {
    folded_start: u32,
    folded_end: u32,
    start: u32,
    end: u32,
}

impl Tokens {
    fn len(&self) -> usize {
        self.spans.len()
    }

    fn folded(&self, index: usize) -> &str {
        let span = self.spans[index];
        &self.folded[span.folded_start as usize..span.folded_end as usize]
    }

    fn start(&self, index: usize) -> usize {
        self.spans[index].start as usize
    }

    fn end(&self, index: usize) -> usize {
        self.spans[index].end as usize
    }
}

struct QuerySequence {
    tokens: Vec<String>,
    prefix_last: bool,
}

struct FileMatch {
    matched: MatchSource,
    name_ranges: Vec<(usize, usize)>,
    content_ranges: Vec<(usize, usize)>,
    score: f64,
}

pub fn search(
    db: &Db,
    query: &Query,
    options: &Options,
    cache: &Cache,
    cancel: Option<&AtomicBool>,
) -> Result<Results> {
    let mut report = Report::default();
    if !query.kinds.is_empty() && !query.kinds.contains(&Kind::Text) {
        return Ok(Results {
            hits: Vec::new(),
            report,
        });
    }

    let roots = db
        .folders()?
        .into_iter()
        .map(|folder| PathBuf::from(folder.path))
        .filter(|root| {
            query.folders.is_empty()
                || query
                    .folders
                    .iter()
                    .any(|fragment| root.to_string_lossy().contains(fragment))
        })
        .collect::<Vec<_>>();
    if roots.is_empty() {
        return Ok(Results {
            hits: Vec::new(),
            report,
        });
    }

    let started = Instant::now();
    let deadline = started + options.time_budget;
    let mut candidates = Vec::new();
    for root in &roots {
        if cancelled(cancel) || Instant::now() >= deadline {
            report.add_note("Plain-text folder walk stopped at the time budget.");
            break;
        }
        let loaded = Excludes::load(root, &options.exclude_patterns);
        if let Some((path, message)) = loaded.error {
            report.add_note(format!(
                "Could not read exclusions at {}: {message}",
                path.display()
            ));
        }
        let scan = scan::collect_text(
            root,
            &loaded.excludes,
            Some(&scan::WalkControl {
                deadline: Some(deadline),
                cancel,
                max_entries: Some(MAX_WALK_ENTRIES),
            }),
        );
        if scan.truncated {
            report.add_note("Plain-text folder walk stopped early; results may be incomplete.");
        }
        for (path, message) in scan.errors {
            report.add_note(format!("Could not search {}: {message}", path.display()));
        }
        candidates.extend(scan.files);
    }

    candidates.sort_by(|a, b| a.absolute.cmp(&b.absolute));
    candidates.dedup_by(|a, b| a.absolute == b.absolute);
    report.candidates = candidates.len();

    let after_ns = query.after.as_deref().and_then(parse_date_ns);
    let before_ns = query.before.as_deref().and_then(parse_date_ns);
    // Negated content terms also need the file text, otherwise `name:notes
    // -draft` would match a note that contains "draft".
    let has_content_terms = query.terms.iter().any(|term| term.field == TermField::Any);

    let mut hits = Vec::new();
    let mut read_errors = 0usize;
    for file in candidates {
        if cancelled(cancel) {
            return Err(anyhow::anyhow!("search cancelled"));
        }
        if Instant::now() >= deadline {
            report.add_note("Plain-text content search stopped at the time budget.");
            break;
        }
        if after_ns.is_some_and(|after| file.mtime_ns < after)
            || before_ns.is_some_and(|before| file.mtime_ns >= before)
        {
            continue;
        }

        let name = file
            .absolute
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default()
            .to_string();
        let text = if has_content_terms {
            let remaining = options.byte_budget.saturating_sub(report.scanned_bytes);
            if remaining == 0 {
                report.add_note(format!(
                    "Plain-text search stopped after {} MB; results may be incomplete.",
                    options.byte_budget / (1024 * 1024)
                ));
                break;
            }
            if file.size.max(0) as u64 > remaining {
                // One oversized file must not hide matches in the smaller
                // files after it, so skip it with the same explicit warning.
                report.add_note(format!(
                    "Plain-text search skipped a file larger than the remaining {} MB budget; results may be incomplete.",
                    options.byte_budget / (1024 * 1024)
                ));
                continue;
            }
            match cache.get(&file.absolute, file.size, file.mtime_ns) {
                Some(text) => text,
                None => match std::fs::read(&file.absolute) {
                    Ok(bytes) => {
                        let text = String::from_utf8_lossy(&bytes).into_owned();
                        report.scanned_bytes += text.len() as u64;
                        cache
                            .insert(&file.absolute, file.size, file.mtime_ns, &text)
                            .unwrap_or_else(|| Arc::from(text))
                    }
                    Err(err) => {
                        read_errors += 1;
                        if read_errors <= 3 {
                            report.add_note(format!(
                                "Could not read {}: {}",
                                file.absolute.display(),
                                scan::describe_io_error(&err)
                            ));
                        }
                        continue;
                    }
                },
            }
        } else {
            Arc::from("")
        };

        if let Some(found) = evaluate(&text, &name, query) {
            let modified = modified_from_ns(file.mtime_ns);
            let name_highlight = highlight_all(&name, &found.name_ranges);
            let snippet = found
                .content_ranges
                .iter()
                .map(|(start, _)| *start)
                .min()
                .map(|start| snippet_window(&text, start, &found.content_ranges))
                .filter(|snippet| !snippet.is_empty());
            hits.push(Hit {
                path: file.absolute,
                name,
                kind: Kind::Text,
                modified,
                start: None,
                source: None,
                source_location: None,
                snippet,
                name_highlight,
                matched: found.matched,
                score: found.score,
            });
        }
    }

    if read_errors > 3 {
        report.add_note(format!(
            "{} more plain-text files could not be read.",
            read_errors - 3
        ));
    }

    hits.sort_by(|a, b| {
        b.matched
            .eq(&MatchSource::Name)
            .cmp(&a.matched.eq(&MatchSource::Name))
            .then_with(|| a.score.total_cmp(&b.score))
            .then_with(|| a.path.cmp(&b.path))
    });

    Ok(Results { hits, report })
}

fn cancelled(cancel: Option<&AtomicBool>) -> bool {
    cancel.is_some_and(|cancel| cancel.load(Ordering::Relaxed))
}

fn evaluate(text: &str, name: &str, query: &Query) -> Option<FileMatch> {
    let content_tokens = if text.is_empty() {
        Tokens::default()
    } else {
        tokenize(text)
    };
    let name_tokens = tokenize(name);

    let mut any_name = false;
    let mut name_ranges = Vec::new();
    let mut content_ranges = Vec::new();
    let mut content_terms = 0usize;
    let mut content_matches = 0usize;

    for term in &query.terms {
        let Some(sequence) = query_sequence(term) else {
            continue;
        };
        let name_hits = if term.field == TermField::Name || term.field == TermField::Any {
            occurrences(&name_tokens, &sequence)
        } else {
            Vec::new()
        };
        let content_hits = if term.field == TermField::Any {
            occurrences(&content_tokens, &sequence)
        } else {
            Vec::new()
        };

        if term.negated {
            if !name_hits.is_empty() || !content_hits.is_empty() {
                return None;
            }
            continue;
        }

        if term.field == TermField::Name {
            if name_hits.is_empty() {
                return None;
            }
        } else if name_hits.is_empty() && content_hits.is_empty() {
            return None;
        }

        if !name_hits.is_empty() {
            any_name = true;
            name_ranges.extend(name_hits);
        }
        if !content_hits.is_empty() {
            content_terms += 1;
            content_matches += content_hits.len();
            content_ranges.extend(content_hits);
        }
    }

    let matched = if any_name {
        MatchSource::Name
    } else {
        MatchSource::Content
    };
    let score = if any_name {
        -1000.0
    } else {
        -(1.0 + content_terms as f64 + (content_matches as f64).ln())
    };

    Some(FileMatch {
        matched,
        name_ranges,
        content_ranges,
        score,
    })
}

fn query_sequence(term: &Term) -> Option<QuerySequence> {
    let tokens = tokenize(&term.text);
    if tokens.len() == 0 {
        return None;
    }
    let tokens = (0..tokens.len())
        .map(|index| tokens.folded(index).to_string())
        .collect::<Vec<_>>();
    Some(QuerySequence {
        tokens,
        prefix_last: term.prefix,
    })
}

fn occurrences(tokens: &Tokens, sequence: &QuerySequence) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    if sequence.tokens.is_empty() || tokens.len() < sequence.tokens.len() {
        return out;
    }
    for start in 0..=tokens.len() - sequence.tokens.len() {
        let mut matched = true;
        for (offset, expected) in sequence.tokens.iter().enumerate() {
            let actual = tokens.folded(start + offset);
            let is_last = offset + 1 == sequence.tokens.len();
            let ok = if is_last && sequence.prefix_last {
                actual.starts_with(expected)
            } else {
                actual == expected
            };
            if !ok {
                matched = false;
                break;
            }
        }
        if matched {
            out.push((
                tokens.start(start),
                tokens.end(start + sequence.tokens.len() - 1),
            ));
        }
    }
    out
}

fn tokenize(text: &str) -> Tokens {
    let mut tokens = Tokens::default();
    let mut folded_start = 0u32;
    let mut start = 0u32;
    let mut end = 0u32;
    let mut in_token = false;

    for (offset, ch) in text.char_indices() {
        if is_combining_mark(ch) {
            continue;
        }
        let char_end = (offset + ch.len_utf8()) as u32;
        let mut got_alnum = false;
        for normalized in ch.to_lowercase().nfd() {
            if is_combining_mark(normalized) {
                continue;
            }
            if normalized.is_alphanumeric() {
                if !in_token {
                    folded_start = tokens.folded.len() as u32;
                    start = offset as u32;
                    in_token = true;
                }
                tokens.folded.push(normalized);
                end = char_end;
                got_alnum = true;
            }
        }
        if !got_alnum && in_token {
            close_token(&mut tokens, folded_start, start, end);
            in_token = false;
        }
    }
    if in_token {
        close_token(&mut tokens, folded_start, start, end);
    }
    tokens
}

fn close_token(tokens: &mut Tokens, folded_start: u32, start: u32, end: u32) {
    let folded_end = tokens.folded.len() as u32;
    tokens.folded.push('\0');
    tokens.spans.push(TokenSpan {
        folded_start,
        folded_end,
        start,
        end,
    });
}

fn is_combining_mark(ch: char) -> bool {
    matches!(
        ch as u32,
        0x0300..=0x036F
            | 0x1AB0..=0x1AFF
            | 0x1DC0..=0x1DFF
            | 0x20D0..=0x20FF
            | 0xFE20..=0xFE2F
    )
}

fn highlight_all(text: &str, ranges: &[(usize, usize)]) -> String {
    highlight_ranges(text, 0, text.len(), ranges)
}

fn snippet_window(text: &str, first: usize, ranges: &[(usize, usize)]) -> String {
    let mut start = first.saturating_sub(SNIPPET_RADIUS);
    while start > 0 && !text.is_char_boundary(start) {
        start -= 1;
    }
    let mut end = first.saturating_add(SNIPPET_RADIUS).min(text.len());
    while end < text.len() && !text.is_char_boundary(end) {
        end += 1;
    }
    let mut snippet = highlight_ranges(text, start, end, ranges);
    if start > 0 {
        snippet.insert(0, '…');
    }
    if end < text.len() {
        snippet.push('…');
    }
    collapse_whitespace(&snippet)
}

fn highlight_ranges(text: &str, start: usize, end: usize, ranges: &[(usize, usize)]) -> String {
    let mut clipped = ranges
        .iter()
        .copied()
        .filter(|(range_start, range_end)| *range_end > start && *range_start < end)
        .map(|(range_start, range_end)| (range_start.max(start), range_end.min(end)))
        .collect::<Vec<_>>();
    clipped.sort_unstable();
    clipped.dedup();

    let mut out = String::new();
    let mut cursor = start;
    for (range_start, range_end) in clipped {
        if range_start < cursor {
            continue;
        }
        out.push_str(&text[cursor..range_start]);
        out.push(HIGHLIGHT_OPEN);
        out.push_str(&text[range_start..range_end]);
        out.push(HIGHLIGHT_CLOSE);
        cursor = range_end;
    }
    out.push_str(&text[cursor..end]);
    out
}

fn parse_date_ns(value: &str) -> Option<i64> {
    let bytes = value.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    let year = value[0..4].parse::<i64>().ok()?;
    let month = value[5..7].parse::<i64>().ok()?;
    let day = value[8..10].parse::<i64>().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    Some(days_from_civil(year, month, day) * 86_400 * 1_000_000_000)
}

fn modified_from_ns(mtime_ns: i64) -> String {
    let seconds = mtime_ns.div_euclid(1_000_000_000);
    let (year, month, day) = civil_from_days(seconds.div_euclid(86_400));
    format!("{year:04}-{month:02}-{day:02}")
}

/// Days since 1970-01-01, UTC. Howard Hinnant's civil calendar algorithms.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let month_prime = if month > 2 { month - 3 } else { month + 9 };
    let day_of_year = (153 * month_prime + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let days = days + 719_468;
    let era = if days >= 0 { days } else { days - 146_096 } / 146_097;
    let day_of_era = days - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
    let month = if month_prime < 10 {
        month_prime + 3
    } else {
        month_prime - 9
    };
    (if month <= 2 { year + 1 } else { year }, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::UNIX_EPOCH;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let nanos = std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0);
            let path = std::env::temp_dir()
                .join(format!("findside-live-test-{}-{nanos}", std::process::id()));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn query(input: &str) -> Query {
        super::super::query::parse(input).unwrap()
    }

    fn search_dir(dir: &TempDir, input: &str) -> Results {
        let db = Db::open_in_memory().unwrap();
        db.upsert_folder(dir.0.to_str().unwrap()).unwrap();
        search_files(&db, input)
    }

    fn search_files(db: &Db, input: &str) -> Results {
        let cache = Cache::default();
        super::search(db, &query(input), &Options::default(), &cache, None).unwrap()
    }

    #[test]
    fn finds_new_and_edited_text_without_an_index() {
        let dir = TempDir::new();
        fs::write(dir.0.join("notes.txt"), "the quarterly invoice is ready").unwrap();
        let db = Db::open_in_memory().unwrap();
        db.upsert_folder(dir.0.to_str().unwrap()).unwrap();

        let hits = search_files(&db, "invoice");
        assert_eq!(hits.hits.len(), 1);
        assert_eq!(hits.hits[0].kind, Kind::Text);
        assert!(
            hits.hits[0]
                .snippet
                .as_deref()
                .map(super::super::render_highlight)
                .is_some_and(|snippet| snippet.contains("[invoice]"))
        );

        fs::write(dir.0.join("notes.txt"), "the budget is ready").unwrap();
        assert!(search_files(&db, "invoice").hits.is_empty());
        assert_eq!(search_files(&db, "budget").hits.len(), 1);
    }

    #[test]
    fn matches_names_content_phrases_prefixes_and_exclusions() {
        let dir = TempDir::new();
        fs::write(
            dir.0.join("Quarterly Notes.txt"),
            "the invoice total is final",
        )
        .unwrap();
        fs::write(dir.0.join("draft.txt"), "invoice draft").unwrap();

        assert_eq!(search_dir(&dir, "name:quarterly").hits.len(), 1);
        assert_eq!(search_dir(&dir, "invoice").hits.len(), 2);
        assert_eq!(search_dir(&dir, "invoic*").hits.len(), 2);
        assert_eq!(search_dir(&dir, "\"invoice total\"").hits.len(), 1);
        assert_eq!(search_dir(&dir, "invoice -draft").hits.len(), 1);
        assert_eq!(search_dir(&dir, "invoice type:text").hits.len(), 2);
        assert!(search_dir(&dir, "invoice type:pdf").hits.is_empty());
    }

    #[test]
    fn respects_hidden_and_ignore_rules() {
        let dir = TempDir::new();
        fs::write(dir.0.join("visible.txt"), "needle").unwrap();
        fs::write(dir.0.join(".hidden.txt"), "needle").unwrap();
        fs::write(dir.0.join("ignored.txt"), "needle").unwrap();
        fs::write(dir.0.join(".findsideignore"), "ignored.txt\n").unwrap();

        let hits = search_dir(&dir, "needle");
        assert_eq!(hits.hits.len(), 1);
        assert_eq!(hits.hits[0].name, "visible.txt");
    }

    #[test]
    fn case_and_diacritics_are_folded() {
        let dir = TempDir::new();
        fs::write(dir.0.join("cafe.txt"), "Café résumé").unwrap();
        assert_eq!(search_dir(&dir, "cafe").hits.len(), 1);
        assert_eq!(search_dir(&dir, "resume").hits.len(), 1);
        assert_eq!(search_dir(&dir, "CAFÉ").hits.len(), 1);
    }

    #[test]
    fn date_filters_use_the_file_mtime() {
        let dir = TempDir::new();
        let path = dir.0.join("old.txt");
        fs::write(&path, "invoice").unwrap();
        let old = UNIX_EPOCH + Duration::from_secs(86_400);
        let file = fs::File::options().write(true).open(&path).unwrap();
        file.set_modified(old).unwrap();

        assert_eq!(search_dir(&dir, "after:1970-01-01 invoice").hits.len(), 1);
        assert!(search_dir(&dir, "after:1970-01-03 invoice").hits.is_empty());
        assert_eq!(search_dir(&dir, "before:1970-01-03 invoice").hits.len(), 1);
    }

    #[test]
    fn date_helpers_round_trip() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2026, 12, 9), 20_796);
        assert_eq!(civil_from_days(20_796), (2026, 12, 9));
        assert_eq!(
            modified_from_ns(20_796 * 86_400 * 1_000_000_000),
            "2026-12-09"
        );
    }

    #[test]
    fn budget_marks_results_partial() {
        let dir = TempDir::new();
        fs::write(dir.0.join("a.txt"), "needle").unwrap();
        fs::write(dir.0.join("b.txt"), "needle").unwrap();
        let db = Db::open_in_memory().unwrap();
        db.upsert_folder(dir.0.to_str().unwrap()).unwrap();
        let options = Options {
            byte_budget: 1,
            ..Options::default()
        };
        let cache = Cache::default();
        let results = super::search(&db, &query("needle"), &options, &cache, None).unwrap();
        assert!(results.report.partial);
        assert!(results.report.note.is_some());
    }

    #[test]
    fn negated_content_terms_read_the_body() {
        let dir = TempDir::new();
        fs::write(dir.0.join("notes.txt"), "the invoice draft").unwrap();
        fs::write(dir.0.join("final.txt"), "the invoice").unwrap();
        let results = search_dir(&dir, "name:notes -draft");
        assert!(results.hits.is_empty());
        assert!(results.report.scanned_bytes > 0);
    }

    #[test]
    fn files_larger_than_the_cache_still_match() {
        let dir = TempDir::new();
        fs::write(dir.0.join("big.txt"), "needle").unwrap();
        let db = Db::open_in_memory().unwrap();
        db.upsert_folder(dir.0.to_str().unwrap()).unwrap();
        let cache = Cache::new(2);
        let results =
            super::search(&db, &query("needle"), &Options::default(), &cache, None).unwrap();
        assert_eq!(results.hits.len(), 1);
    }

    #[test]
    fn file_name_only_terms_do_not_read_content() {
        let dir = TempDir::new();
        fs::write(dir.0.join("invoice.txt"), "no matching body").unwrap();
        let results = search_dir(&dir, "name:invoice");
        assert_eq!(results.hits.len(), 1);
        assert!(results.hits[0].snippet.is_none());
        assert_eq!(results.report.scanned_bytes, 0);
    }

    #[test]
    fn cache_invalidates_when_size_or_mtime_changes() {
        let dir = TempDir::new();
        let path = dir.0.join("notes.txt");
        fs::write(&path, "needle").unwrap();
        let cache = Cache::default();
        assert!(cache.insert(&path, 6, 1, "needle").is_some());
        assert_eq!(cache.get(&path, 6, 1).as_deref(), Some("needle"));
        assert!(cache.get(&path, 7, 1).is_none());
    }
}
