//! Search across indexed segments.
//!
//! Queries are parsed into safe FTS5 syntax, ranked with bm25, and collapsed
//! to the best matching segment per file. Filters are applied in the same
//! statement so the FTS index stays the only place text is read from.

pub mod query;

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use rusqlite::{params_from_iter, types::Value};

use crate::extract::Kind;
use crate::index::Db;

pub use query::Query;

const SNIPPET_TOKENS: i64 = 16;

#[derive(Debug)]
pub struct Hit {
    pub path: PathBuf,
    pub kind: Kind,
    pub modified: String,
    pub start: Option<f64>,
    pub snippet: String,
    pub score: f64,
}

pub fn run(db: &Db, query: &Query, limit: usize) -> Result<Vec<Hit>> {
    if limit == 0 {
        bail!("--limit must be at least 1");
    }
    let match_expr = query
        .match_expr
        .as_deref()
        .context("query has no search terms")?;

    let mut params = vec![Value::Text(match_expr.to_string())];
    let mut filters = vec!["f.status = 'indexed'".to_string()];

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

    let sql = format!(
        r#"
WITH hits AS (
    SELECT s.file_id,
           s.start,
           snippet(segments_fts, 0, '[', ']', '…', {SNIPPET_TOKENS}) AS snippet,
           bm25(segments_fts) AS score
    FROM segments_fts
    JOIN segments s ON s.id = segments_fts.rowid
    JOIN files f ON f.id = s.file_id
    JOIN folders d ON d.id = f.folder_id
    WHERE segments_fts MATCH ?1
      AND {filters}
),
best AS (
    SELECT *, ROW_NUMBER() OVER (PARTITION BY file_id ORDER BY score) AS position
    FROM hits
)
SELECT b.file_id,
       b.start,
       b.snippet,
       b.score,
       f.path,
       d.path,
       f.kind,
       COALESCE(date(f.mtime_ns / 1000000000, 'unixepoch'), '')
FROM best b
JOIN files f ON f.id = b.file_id
JOIN folders d ON d.id = f.folder_id
WHERE b.position = 1
ORDER BY b.score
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
            row.get::<_, Option<f64>>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, f64>(3)?,
            row.get::<_, String>(4)?,
            row.get::<_, String>(5)?,
            row.get::<_, String>(6)?,
            row.get::<_, String>(7)?,
        ))
    })?;

    let mut hits = Vec::new();
    for row in rows {
        let (start, snippet, score, relative, folder, kind, modified) = row?;
        let kind = Kind::from_key(&kind)
            .with_context(|| format!("index contains an unknown file kind: {kind}"))?;
        hits.push(Hit {
            path: Path::new(&folder).join(&relative),
            kind,
            modified,
            start,
            snippet: collapse_whitespace(&snippet),
            score,
        });
    }
    Ok(hits)
}

fn collapse_whitespace(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::Segment;

    const DAY: i64 = 86_400_000_000_000;

    fn segment(text: &str) -> Segment {
        Segment {
            start: None,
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
        run(db, &query, 20).unwrap()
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
        assert!(hits.iter().all(|hit| hit.snippet.contains("[invoice]")));
        assert!(
            hits.iter()
                .all(|hit| hit.path.parent().unwrap() == Path::new("/tmp/invoices"))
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
        assert_eq!(run(&db, &query, 1).unwrap().len(), 1);
        assert!(run(&db, &query, 0).is_err());
    }
}
