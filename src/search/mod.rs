//! Search across indexed segments and live plain-text files.
//!
//! Extracted media text is queried from FTS5, ranked with bm25, and collapsed
//! to the best matching segment per file. Plain text is read from disk by
//! [`live`] on every query, so edits do not need a reindex. Both result sets
//! are merged with one ranking order.

pub mod live;
pub(crate) mod r#match;
pub mod query;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use anyhow::{Context, Result, bail};
use rusqlite::{params_from_iter, types::Value};

use crate::extract::Kind;
use crate::index::Db;
use crate::pipeline::Source;

pub use query::Query;

/// Control characters keep FTS highlight markers from colliding with text
/// that already contains brackets. The CLI renders them as brackets; the GUI
/// turns them into attributed ranges.
pub const HIGHLIGHT_OPEN: char = '\u{1}';
pub const HIGHLIGHT_CLOSE: char = '\u{2}';

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MatchSource {
    Name,
    Content,
}

impl MatchSource {
    pub fn as_str(self) -> &'static str {
        match self {
            MatchSource::Name => "name",
            MatchSource::Content => "content",
        }
    }
}

#[derive(Debug)]
pub struct Hit {
    pub path: PathBuf,
    pub name: String,
    pub kind: Kind,
    pub modified: String,
    pub start: Option<f64>,
    pub source: Option<Source>,
    /// Page, slide, or spreadsheet row the matching segment came from.
    pub source_location: Option<String>,
    pub snippet: Option<String>,
    pub name_highlight: String,
    pub matched: MatchSource,
    pub score: f64,
}

pub struct Results {
    pub hits: Vec<Hit>,
    pub live: live::Report,
}

/// Search indexed transcripts and live plain-text files, then merge.
pub fn run(
    db: &Db,
    query: &Query,
    limit: usize,
    options: &live::Options,
    cache: &live::Cache,
    cancel: Option<&AtomicBool>,
) -> Result<Results> {
    let mut hits = run_indexed(db, query, limit)?;
    let live = live::search(db, query, options, cache, cancel)?;

    // Text rows from an older index are discarded even before migration runs;
    // the live view of the filesystem is authoritative for plain text.
    hits.retain(|hit| hit.kind != Kind::Text);
    let mut seen = HashSet::with_capacity(hits.len() + live.hits.len());
    seen.extend(hits.iter().map(|hit| hit.path.clone()));
    for hit in live.hits {
        if seen.insert(hit.path.clone()) {
            hits.push(hit);
        }
    }

    hits.sort_by(|a, b| {
        b.matched
            .eq(&MatchSource::Name)
            .cmp(&a.matched.eq(&MatchSource::Name))
            .then_with(|| a.score.total_cmp(&b.score))
            .then_with(|| a.path.cmp(&b.path))
    });
    hits.truncate(limit);
    Ok(Results {
        hits,
        live: live.report,
    })
}

/// Search only the stored index. Plain text lives on disk, so production
/// callers should use [`run`] instead.
pub fn run_indexed(db: &Db, query: &Query, limit: usize) -> Result<Vec<Hit>> {
    if limit == 0 {
        bail!("--limit must be at least 1");
    }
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
    let mut filters = vec!["(f.status = 'indexed' OR s.seq = -1)".to_string()];

    if !query.kinds.is_empty() {
        let mut placeholders = Vec::with_capacity(query.kinds.len());
        for kind in &query.kinds {
            params.push(Value::Text(kind.key().to_string()));
            placeholders.push(format!("?{}", params.len()));
        }
        filters.push(format!("f.kind IN ({})", placeholders.join(", ")));
    }

    if let Some(after) = &query.after {
        params.push(Value::Text(after.clone()));
        filters.push(format!(
            "f.mtime_ns >= CAST(strftime('%s', ?{}) AS INTEGER) * 1000000000",
            params.len()
        ));
    }

    if let Some(before) = &query.before {
        params.push(Value::Text(before.clone()));
        filters.push(format!(
            "f.mtime_ns < CAST(strftime('%s', ?{}) AS INTEGER) * 1000000000",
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

    params.push(Value::Integer(limit as i64));
    let limit_param = params.len();

    // Contentless FTS5 still ranks with bm25, but cannot generate snippets or
    // highlighted names. The best row per file is selected here, then its
    // compressed segment text is decoded for highlighting in Rust.
    let sql = format!(
        r#"
WITH hits AS (
    SELECT s.file_id,
           s.id AS segment_id,
           s.start,
           s.source,
           s.source_location,
           s.name,
           s.text_start,
           s.text_len,
           bm25(segments_fts, 12.0, 1.0) AS score,
           CASE WHEN ?2 IS NULL THEN 0
                ELSE EXISTS(
                    SELECT 1 FROM segments_fts name_fts
                    WHERE name_fts.rowid = s.id
                      AND name_fts.segments_fts MATCH ?2
                )
           END AS name_match
    FROM segments_fts
    JOIN segments s ON s.id = segments_fts.rowid
    JOIN files f ON f.id = s.file_id
    JOIN folders d ON d.id = f.folder_id
    WHERE segments_fts MATCH ?1
      AND {filters}
),
best AS (
    SELECT *, ROW_NUMBER() OVER (
        PARTITION BY file_id
        ORDER BY name_match DESC, score
    ) AS position
    FROM hits
)
SELECT b.file_id,
       b.segment_id,
       b.start,
       b.source,
       b.source_location,
       b.name,
       b.text_start,
       b.text_len,
       b.name_match,
       b.score,
       f.path,
       d.path,
       f.kind,
       COALESCE(date(f.mtime_ns / 1000000000, 'unixepoch'), ''),
       f.name
FROM best b
JOIN files f ON f.id = b.file_id
JOIN folders d ON d.id = f.folder_id
WHERE b.position = 1
ORDER BY b.name_match DESC, b.score
LIMIT ?{limit_param}
"#,
        filters = filters.join("\n      AND ")
    );

    let mut statement = db
        .conn()
        .prepare(&sql)
        .context("could not prepare search query")?;
    let rows = statement.query_map(params_from_iter(params.iter()), |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, Option<f64>>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, String>(4)?,
            row.get::<_, String>(5)?,
            row.get::<_, Option<i64>>(6)?,
            row.get::<_, Option<i64>>(7)?,
            row.get::<_, i64>(8)? != 0,
            row.get::<_, f64>(9)?,
            row.get::<_, String>(10)?,
            row.get::<_, String>(11)?,
            row.get::<_, String>(12)?,
            row.get::<_, String>(13)?,
            row.get::<_, String>(14)?,
        ))
    })?;

    let mut hits = Vec::new();
    let mut blobs: HashMap<i64, Option<Arc<Vec<u8>>>> = HashMap::new();
    for row in rows {
        let (
            file_id,
            start,
            source,
            location,
            name,
            text_start,
            text_len,
            sql_name_match,
            score,
            relative,
            folder,
            kind,
            modified,
            _file_name,
        ) = row?;
        let kind = Kind::from_key(&kind)
            .with_context(|| format!("index contains an unknown file kind: {kind}"))?;

        let text = segment_text(db, file_id, text_start, text_len, &mut blobs)?;
        let found = r#match::analyze(&text, &name, query);

        // Contentless FTS cannot tell us where a match landed, so the shared
        // matcher supplies the highlight ranges. If its tokenizer disagrees
        // with FTS on an exotic input, keep the hit and fall back to the SQL
        // name-match signal instead of dropping it.
        let (matched, name_highlight, snippet, content_match) = match found {
            Some(found) => (
                found.matched,
                r#match::highlight_name(&name, &found.name_ranges),
                r#match::snippet(&text, &found.content_ranges),
                found.content_match(),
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

        hits.push(Hit {
            path: Path::new(&folder).join(&relative),
            name,
            kind,
            modified,
            start: content_match.then_some(start).flatten(),
            source: content_match.then(|| Source::from_str(&source)).flatten(),
            source_location: content_match
                .then_some(location)
                .filter(|location| !location.is_empty()),
            snippet,
            name_highlight,
            matched,
            score,
        });
    }
    Ok(hits)
}

/// Decode one segment from its file's compressed blob, caching the decoded
/// blob for the duration of one search so multi-segment files decompress once.
fn segment_text(
    db: &Db,
    file_id: i64,
    start: Option<i64>,
    len: Option<i64>,
    cache: &mut HashMap<i64, Option<Arc<Vec<u8>>>>,
) -> Result<String> {
    let (Some(start), Some(len)) = (start, len) else {
        return Ok(String::new());
    };
    let raw = cache.entry(file_id).or_insert_with(|| {
        db.segment_blob(file_id)
            .ok()
            .flatten()
            .and_then(|(codec, raw_bytes, data)| {
                crate::index::blob::decode_blob(&codec, raw_bytes, &data).ok()
            })
            .map(Arc::new)
    });
    match raw {
        Some(bytes) => crate::index::blob::text_range(bytes, start, len),
        None => Ok(String::new()),
    }
}

pub(crate) fn collapse_whitespace(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Convert internal highlight markers to the brackets used by the terminal.
pub fn render_highlight(text: &str) -> String {
    text.replace(HIGHLIGHT_OPEN, "[")
        .replace(HIGHLIGHT_CLOSE, "]")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::Segment;

    const DAY: i64 = 86_400_000_000_000;

    fn segment(text: &str) -> Segment {
        Segment {
            start: None,
            source: None,
            source_location: None,
            text: text.to_string(),
        }
    }

    fn add(db: &Db, folder: i64, path: &str, kind: Kind, day: i64, segments: &[Segment]) -> i64 {
        db.record_indexed(folder, path, kind, 10, day * DAY, segments)
            .unwrap()
    }

    fn setup() -> (Db, i64, i64) {
        let db = Db::open_in_memory().unwrap();
        let invoices = db.upsert_folder("/tmp/invoices").unwrap();
        let other = db.upsert_folder("/tmp/other").unwrap();
        (db, invoices, other)
    }

    fn search(db: &Db, input: &str) -> Vec<Hit> {
        let query = query::parse(input).unwrap();
        run_indexed(db, &query, 20).unwrap()
    }

    fn search_prefix_last(db: &Db, input: &str) -> Vec<Hit> {
        let query = query::parse_prefix_last(input).unwrap();
        run_indexed(db, &query, 20).unwrap()
    }

    #[test]
    fn finds_content_and_returns_one_hit_per_file() {
        let (db, invoices, _) = setup();
        add(
            &db,
            invoices,
            "a.pdf",
            Kind::Pdf,
            1,
            &[
                segment("the invoice total is due"),
                segment("a second invoice mention"),
            ],
        );
        add(
            &db,
            invoices,
            "b.txt",
            Kind::Text,
            1,
            &[segment("an invoice in plain text")],
        );

        let hits = search(&db, "invoice");
        assert_eq!(hits.len(), 2, "two segments in a.pdf become one hit");
        assert!(hits.iter().all(|hit| {
            hit.snippet
                .as_deref()
                .is_some_and(|snippet| render_highlight(snippet).contains("[invoice]"))
        }));
        assert!(
            hits.iter()
                .all(|hit| hit.path.parent().unwrap() == Path::new("/tmp/invoices"))
        );
    }

    #[test]
    fn reports_the_location_of_a_content_match() {
        let (db, invoices, _) = setup();
        add(
            &db,
            invoices,
            "a.pdf",
            Kind::Pdf,
            1,
            &[
                Segment {
                    start: None,
                    source: None,
                    source_location: Some("page 1".to_string()),
                    text: "an unrelated introduction".to_string(),
                },
                Segment {
                    start: None,
                    source: None,
                    source_location: Some("page 4".to_string()),
                    text: "the invoice total is due".to_string(),
                },
            ],
        );

        let hits = search(&db, "invoice");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].source_location.as_deref(), Some("page 4"));
    }

    #[test]
    fn filename_matches_rank_before_content_matches() {
        let (db, invoices, _) = setup();
        add(
            &db,
            invoices,
            "budget.pdf",
            Kind::Pdf,
            1,
            &[segment("a quarterly summary")],
        );
        add(
            &db,
            invoices,
            "notes.txt",
            Kind::Text,
            1,
            &[segment("the budget and quarterly summary")],
        );

        let hits = search(&db, "budget");
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].name, "budget.pdf");
        assert_eq!(hits[0].matched, MatchSource::Name);
        assert!(render_highlight(&hits[0].name_highlight).contains("[budget]"));
        assert!(
            hits[0].snippet.is_none(),
            "a filename-only match must not show unrelated content"
        );
        assert_eq!(hits[1].name, "notes.txt");
        assert_eq!(hits[1].matched, MatchSource::Content);
    }

    #[test]
    fn terms_can_span_the_filename_and_content() {
        let (db, invoices, _) = setup();
        add(
            &db,
            invoices,
            "invoice.pdf",
            Kind::Pdf,
            1,
            &[segment("paid in 2024")],
        );

        let hits = search(&db, "invoice 2024");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].matched, MatchSource::Name);

        assert_eq!(search(&db, "name:invoice").len(), 1);
        assert_eq!(search(&db, "name:2024").len(), 0);
        assert_eq!(search(&db, "name:invoic*").len(), 1);
    }

    #[test]
    fn skipped_files_are_searchable_by_name() {
        let (db, invoices, _) = setup();
        db.record_status(
            invoices,
            "evicted.pdf",
            Kind::Pdf,
            10,
            1,
            crate::index::Status::Skipped,
            Some("not downloaded"),
        )
        .unwrap();

        let hits = search(&db, "evicted");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].matched, MatchSource::Name);
        assert!(hits[0].snippet.is_none());

        db.delete_file(db.folder_files(invoices).unwrap()[0].1)
            .unwrap();
        assert!(search(&db, "evicted").is_empty());
    }

    #[test]
    fn folder_filter_supports_spaces() {
        let db = Db::open_in_memory().unwrap();
        let folder = db.upsert_folder("/tmp/Project Files").unwrap();
        add(
            &db,
            folder,
            "report.txt",
            Kind::Text,
            1,
            &[segment("alpha beta")],
        );

        assert_eq!(search(&db, r#"report folder:"Project Files""#).len(), 1);
        assert_eq!(
            search(&db, r#"report folder:"/tmp/Project Files""#).len(),
            1
        );
    }

    #[test]
    fn phrase_prefix_and_exclusion_work() {
        let (db, invoices, _) = setup();
        add(
            &db,
            invoices,
            "report.txt",
            Kind::Text,
            1,
            &[segment("the quarterly report is final")],
        );
        add(
            &db,
            invoices,
            "draft.txt",
            Kind::Text,
            1,
            &[segment("quarterly report draft invoice")],
        );

        assert_eq!(search(&db, "\"quarterly report\"").len(), 2);
        assert_eq!(search(&db, "quar*").len(), 2);
        assert_eq!(search(&db, "report -draft").len(), 1);
    }

    #[test]
    fn prefix_last_finds_a_partial_final_word() {
        let (db, invoices, _) = setup();
        add(
            &db,
            invoices,
            "trailer.mp3",
            Kind::Audio,
            1,
            &[segment("Scream for Lulu it's a dog's life")],
        );

        assert!(
            search(&db, "Scream for L").is_empty(),
            "bare terms stay exact without prefix mode"
        );
        let hits = search_prefix_last(&db, "Scream for L");
        assert_eq!(hits.len(), 1);
        assert!(
            hits[0]
                .snippet
                .as_deref()
                .is_some_and(|snippet| { render_highlight(snippet).contains("[Lulu]") }),
            "snippet: {:?}",
            hits[0].snippet
        );
    }

    #[test]
    fn type_date_and_folder_filters_narrow_results() {
        let (db, invoices, other) = setup();
        add(
            &db,
            invoices,
            "new.pdf",
            Kind::Pdf,
            10,
            &[segment("invoice from the new system")],
        );
        add(
            &db,
            invoices,
            "old.txt",
            Kind::Text,
            1,
            &[segment("invoice from the old system")],
        );
        add(
            &db,
            other,
            "elsewhere.txt",
            Kind::Text,
            10,
            &[segment("invoice from elsewhere")],
        );

        let pdfs = search(&db, "type:pdf invoice");
        assert_eq!(pdfs.len(), 1);
        assert_eq!(pdfs[0].kind, Kind::Pdf);

        let recent = search(&db, "after:1970-01-05 invoice");
        assert_eq!(recent.len(), 2, "old.txt is filtered out");

        let scoped = search(&db, "folder:invoices invoice");
        assert_eq!(scoped.len(), 2);
        assert!(
            scoped
                .iter()
                .all(|hit| hit.path.starts_with("/tmp/invoices"))
        );
    }

    #[test]
    fn before_is_exclusive_and_limit_is_honored() {
        let (db, invoices, _) = setup();
        add(&db, invoices, "a.txt", Kind::Text, 1, &[segment("invoice")]);
        add(&db, invoices, "b.txt", Kind::Text, 2, &[segment("invoice")]);

        assert_eq!(search(&db, "before:1970-01-03 invoice").len(), 1);
        let query = query::parse("invoice").unwrap();
        assert_eq!(run_indexed(&db, &query, 1).unwrap().len(), 1);
        assert!(run_indexed(&db, &query, 0).is_err());
    }
}
