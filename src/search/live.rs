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

use super::r#match::{analyze, highlight_name, snippet};
use super::query::{Query, TermField};
use super::{Hit, MatchSource};
use crate::extract::Kind;
use crate::index::{Db, Excludes, scan};
use anyhow::{Context, Result, bail};
use rusqlite::{params_from_iter, types::Value};

pub const DEFAULT_BYTE_BUDGET: u64 = 64 * 1024 * 1024;
pub const DEFAULT_TIME_BUDGET: Duration = Duration::from_millis(1000);
pub const AUTO_FILE_THRESHOLD: usize = 20_000;
pub const AUTO_BYTE_THRESHOLD: u64 = 128 * 1024 * 1024;
const DEFAULT_CACHE_BYTES: usize = 64 * 1024 * 1024;
const MAX_WALK_ENTRIES: usize = 200_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextMode {
    /// Read plain text from disk on every query.
    Walk,
    /// Use the persistent contentless token index.
    Index,
    /// Walk small corpora and use the index for large ones.
    #[default]
    Auto,
}

impl TextMode {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "walk" => Some(Self::Walk),
            "index" => Some(Self::Index),
            "auto" => Some(Self::Auto),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Walk => "walk",
            Self::Index => "index",
            Self::Auto => "auto",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Options {
    pub exclude_patterns: Vec<String>,
    pub byte_budget: u64,
    pub time_budget: Duration,
    pub text_mode: TextMode,
    /// Auto mode switches to the persistent index at these sizes.
    pub auto_file_threshold: usize,
    pub auto_byte_threshold: u64,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            exclude_patterns: Vec::new(),
            byte_budget: DEFAULT_BYTE_BUDGET,
            time_budget: DEFAULT_TIME_BUDGET,
            text_mode: TextMode::Auto,
            auto_file_threshold: AUTO_FILE_THRESHOLD,
            auto_byte_threshold: AUTO_BYTE_THRESHOLD,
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

    if use_persistent_index(db, options)? {
        return search_indexed(db, query, options, cache, cancel);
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

        if let Some(found) = analyze(&text, &name, query) {
            let modified = modified_from_ns(file.mtime_ns);
            let name_highlight = highlight_name(&name, &found.name_ranges);
            let snippet = snippet(&text, &found.content_ranges);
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

fn use_persistent_index(db: &Db, options: &Options) -> Result<bool> {
    match options.text_mode {
        TextMode::Walk => Ok(false),
        TextMode::Index => Ok(true),
        TextMode::Auto => {
            let (files, bytes) = db.live_stats()?;
            Ok(files as usize >= options.auto_file_threshold
                || bytes.max(0) as u64 >= options.auto_byte_threshold)
        }
    }
}

const INDEXED_HIT_CAP: usize = 2_000;

/// Query the persistent token index. Only the top hits are read from disk to
/// build snippets; no text is stored in SQLite.
fn search_indexed(
    db: &Db,
    query: &Query,
    options: &Options,
    cache: &Cache,
    cancel: Option<&AtomicBool>,
) -> Result<Results> {
    let mut report = Report::default();
    let match_expr = query
        .match_expr
        .as_deref()
        .context("query has no search terms")?;

    let mut params = vec![
        Value::Text(match_expr.to_string()),
        query
            .name_match_expr
            .as_ref()
            .map_or(Value::Null, |expr| Value::Text(expr.clone())),
    ];
    let mut filters = Vec::new();

    if let Some(after) = &query.after {
        params.push(Value::Text(after.clone()));
        filters.push(format!(
            "lf.mtime_ns >= CAST(strftime('%s', ?{}) AS INTEGER) * 1000000000",
            params.len()
        ));
    }
    if let Some(before) = &query.before {
        params.push(Value::Text(before.clone()));
        filters.push(format!(
            "lf.mtime_ns < CAST(strftime('%s', ?{}) AS INTEGER) * 1000000000",
            params.len()
        ));
    }
    if !query.folders.is_empty() {
        let parts = query
            .folders
            .iter()
            .map(|folder| {
                params.push(Value::Text(folder.clone()));
                format!("instr(d.path, ?{}) > 0", params.len())
            })
            .collect::<Vec<_>>()
            .join(" OR ");
        filters.push(format!("({parts})"));
    }

    params.push(Value::Integer(INDEXED_HIT_CAP as i64));
    let limit_param = params.len();
    let sql = format!(
        r#"
SELECT lf.id,
       lf.path,
       lf.name,
       lf.size,
       lf.mtime_ns,
       d.path,
       bm25(live_fts, 12.0, 1.0) AS score,
       CASE WHEN ?2 IS NULL THEN 0
            ELSE EXISTS(
                SELECT 1 FROM live_fts name_fts
                WHERE name_fts.rowid = lf.id
                  AND name_fts.live_fts MATCH ?2
            )
       END AS name_match
FROM live_fts
JOIN live_files lf ON lf.id = live_fts.rowid
JOIN folders d ON d.id = lf.folder_id
WHERE live_fts MATCH ?1
  {filters}
ORDER BY name_match DESC, score
LIMIT ?{limit_param}
"#,
        filters = filters
            .iter()
            .map(|filter| format!("AND {filter}"))
            .collect::<Vec<_>>()
            .join("\n  ")
    );

    let mut statement = db
        .conn()
        .prepare(&sql)
        .context("could not prepare plain-text index query")?;
    let rows = statement.query_map(params_from_iter(params.iter()), |row| {
        Ok((
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, i64>(3)?,
            row.get::<_, i64>(4)?,
            row.get::<_, String>(5)?,
            row.get::<_, f64>(6)?,
            row.get::<_, i64>(7)? != 0,
        ))
    })?;

    let mut hits = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut budget_exhausted = false;
    for row in rows {
        if cancelled(cancel) {
            bail!("search cancelled");
        }
        let (relative, name, size, mtime_ns, folder, score, sql_name_match) = row?;
        let absolute = Path::new(&folder).join(&relative);
        if !seen.insert(absolute.clone()) {
            continue;
        }

        let text = if budget_exhausted {
            Arc::from("")
        } else if options.byte_budget.saturating_sub(report.scanned_bytes) < size.max(0) as u64 {
            budget_exhausted = true;
            report
                .add_note("Plain-text snippet budget exhausted; showing matches without snippets.");
            Arc::from("")
        } else {
            match cache.get(&absolute, size, mtime_ns) {
                Some(text) => text,
                None => match std::fs::read(&absolute) {
                    Ok(bytes) => {
                        let text = String::from_utf8_lossy(&bytes).into_owned();
                        report.scanned_bytes += text.len() as u64;
                        cache
                            .insert(&absolute, size, mtime_ns, &text)
                            .unwrap_or_else(|| Arc::from(text))
                    }
                    Err(err) => {
                        report.add_note(format!(
                            "Could not read {}: {}",
                            absolute.display(),
                            scan::describe_io_error(&err)
                        ));
                        Arc::from("")
                    }
                },
            }
        };

        let found = analyze(&text, &name, query);
        let (matched, name_highlight, snippet, content_match) = match found {
            Some(found) => (
                found.matched,
                highlight_name(&name, &found.name_ranges),
                snippet(&text, &found.content_ranges),
                !found.content_ranges.is_empty(),
            ),
            None => {
                let matched = if sql_name_match {
                    MatchSource::Name
                } else {
                    MatchSource::Content
                };
                (matched, name.clone(), None, !sql_name_match)
            }
        };
        let _ = content_match;
        hits.push(Hit {
            path: absolute,
            name,
            kind: Kind::Text,
            modified: modified_from_ns(mtime_ns),
            start: None,
            source: None,
            source_location: None,
            snippet,
            name_highlight,
            matched,
            score,
        });
    }

    report.candidates = hits.len();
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
            static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let serial = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "findside-live-test-{}-{nanos}-{serial}",
                std::process::id()
            ));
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

    fn record_live(db: &Db, folder: i64, dir: &TempDir, name: &str, text: &str) {
        let path = dir.0.join(name);
        fs::write(&path, text).unwrap();
        let metadata = fs::metadata(&path).unwrap();
        let mtime_ns = metadata
            .modified()
            .unwrap()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos() as i64;
        db.record_live_file(folder, name, name, metadata.len() as i64, mtime_ns, text)
            .unwrap();
    }

    fn search_with_mode(db: &Db, input: &str, mode: TextMode) -> Results {
        let cache = Cache::default();
        let options = Options {
            text_mode: mode,
            ..Options::default()
        };
        super::search(db, &query(input), &options, &cache, None).unwrap()
    }

    #[test]
    fn indexed_mode_finds_tokens_and_reads_snippets_from_disk() {
        let dir = TempDir::new();
        let db = Db::open_in_memory().unwrap();
        let folder = db.upsert_folder(dir.0.to_str().unwrap()).unwrap();
        record_live(
            &db,
            folder,
            &dir,
            "notes.txt",
            "the persistent invoice index",
        );

        let results = search_with_mode(&db, "invoice", TextMode::Index);
        assert_eq!(results.hits.len(), 1);
        assert_eq!(results.hits[0].name, "notes.txt");
        assert!(
            results.hits[0]
                .snippet
                .as_deref()
                .map(super::super::render_highlight)
                .is_some_and(|snippet| snippet.contains("[invoice]"))
        );
    }

    #[test]
    fn indexed_mode_updates_when_postings_are_removed() {
        let dir = TempDir::new();
        let db = Db::open_in_memory().unwrap();
        let folder = db.upsert_folder(dir.0.to_str().unwrap()).unwrap();
        record_live(&db, folder, &dir, "notes.txt", "needle");

        assert_eq!(
            search_with_mode(&db, "needle", TextMode::Index).hits.len(),
            1
        );
        db.delete_live_path(folder, "notes.txt").unwrap();
        assert!(
            search_with_mode(&db, "needle", TextMode::Index)
                .hits
                .is_empty()
        );
    }

    #[test]
    fn auto_mode_walks_small_corpora_and_uses_a_large_index() {
        let dir = TempDir::new();
        fs::write(dir.0.join("disk.txt"), "ondisk token").unwrap();
        let db = Db::open_in_memory().unwrap();
        let folder = db.upsert_folder(dir.0.to_str().unwrap()).unwrap();
        // The posting only exists in the persistent index, so a walk cannot
        // find it. This distinguishes the selected mode.
        record_live(&db, folder, &dir, "notes.txt", "postings token");
        // Make the on-disk copy disagree with the postings so the two modes
        // cannot accidentally return the same hit.
        fs::write(dir.0.join("notes.txt"), "unrelated").unwrap();

        let walk_options = Options {
            text_mode: TextMode::Auto,
            auto_file_threshold: 100,
            ..Options::default()
        };
        let cache = Cache::default();
        assert!(
            super::search(&db, &query("postings"), &walk_options, &cache, None)
                .unwrap()
                .hits
                .is_empty()
        );
        assert_eq!(
            super::search(&db, &query("ondisk"), &walk_options, &cache, None)
                .unwrap()
                .hits
                .len(),
            1
        );

        let index_options = Options {
            text_mode: TextMode::Auto,
            auto_file_threshold: 1,
            ..Options::default()
        };
        assert_eq!(
            super::search(&db, &query("postings"), &index_options, &cache, None)
                .unwrap()
                .hits
                .len(),
            1
        );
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
