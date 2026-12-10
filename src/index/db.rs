//! SQLite storage for folders, files, and searchable segments.
//!
//! The FTS5 table uses `content='segments'` with triggers, so the inverted
//! index is always consistent with the rows it derives from.

use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};

use anyhow::{Context, Result, bail};
use rusqlite::{Connection, OptionalExtension, params};

use crate::extract::Kind;
use crate::pipeline::Segment;

/// Delete the on-disk index and WAL files. Does not touch indexed source files.
/// Caller must drop any open `Db` first.
pub fn reset_index(db_path: &Path) -> Result<()> {
    if let Some(parent) = db_path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("could not create {}", parent.display()))?;
    }
    for path in [
        db_path.to_path_buf(),
        sibling(db_path, "wal"),
        sibling(db_path, "shm"),
    ] {
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => {
                return Err(err).with_context(|| format!("could not remove {}", path.display()));
            }
        }
    }
    Ok(())
}

fn sibling(db_path: &Path, suffix: &str) -> std::path::PathBuf {
    let name = db_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("index.sqlite");
    db_path.with_file_name(format!("{name}-{suffix}"))
}

const SCHEMA_VERSION: i64 = 8;

/// Bump a version when its extractor starts producing different segments.
/// Existing rows default to 0, so only extractors that actually changed need
/// their version raised. Unchanged media is then re-extracted without forcing
/// a full document pass.
const TEXT_EXTRACTOR_VERSION: i64 = 2;
const PDF_EXTRACTOR_VERSION: i64 = 3;
const WORD_EXTRACTOR_VERSION: i64 = 2;
const SHEET_EXTRACTOR_VERSION: i64 = 1;
const SLIDES_EXTRACTOR_VERSION: i64 = 1;
const IMAGE_EXTRACTOR_VERSION: i64 = 0;
const AUDIO_EXTRACTOR_VERSION: i64 = 0;
const VIDEO_EXTRACTOR_VERSION: i64 = 1;

pub fn extractor_version(kind: Kind) -> i64 {
    match kind {
        Kind::Text => TEXT_EXTRACTOR_VERSION,
        Kind::Pdf => PDF_EXTRACTOR_VERSION,
        Kind::WordProcessing => WORD_EXTRACTOR_VERSION,
        Kind::Spreadsheet => SHEET_EXTRACTOR_VERSION,
        Kind::Presentation => SLIDES_EXTRACTOR_VERSION,
        Kind::Image => IMAGE_EXTRACTOR_VERSION,
        Kind::Audio => AUDIO_EXTRACTOR_VERSION,
        Kind::Video => VIDEO_EXTRACTOR_VERSION,
    }
}

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS folders (
    id              INTEGER PRIMARY KEY,
    path            TEXT NOT NULL UNIQUE,
    added_at        INTEGER NOT NULL,
    last_indexed_at INTEGER,
    exclude_patterns TEXT NOT NULL DEFAULT '',
    last_event_id   INTEGER
);

CREATE TABLE IF NOT EXISTS files (
    id          INTEGER PRIMARY KEY,
    folder_id   INTEGER NOT NULL REFERENCES folders(id) ON DELETE CASCADE,
    path        TEXT NOT NULL,
    name        TEXT NOT NULL,
    kind              TEXT NOT NULL,
    size              INTEGER NOT NULL,
    mtime_ns          INTEGER NOT NULL,
    status            TEXT NOT NULL,
    skip_reason       TEXT,
    indexed_at        INTEGER,
    extractor_version INTEGER NOT NULL DEFAULT 0,
    UNIQUE(folder_id, path)
);

CREATE INDEX IF NOT EXISTS files_folder ON files(folder_id);

CREATE TABLE IF NOT EXISTS segments (
    id      INTEGER PRIMARY KEY,
    file_id INTEGER NOT NULL REFERENCES files(id) ON DELETE CASCADE,
    seq     INTEGER NOT NULL,
    start   REAL,
    source  TEXT NOT NULL DEFAULT '',
    source_location TEXT NOT NULL DEFAULT '',
    name    TEXT NOT NULL,
    text_start INTEGER,
    text_len   INTEGER
);

CREATE INDEX IF NOT EXISTS segments_file ON segments(file_id);

CREATE TABLE IF NOT EXISTS segment_blobs (
    file_id   INTEGER PRIMARY KEY REFERENCES files(id) ON DELETE CASCADE,
    codec     TEXT NOT NULL,
    raw_bytes INTEGER NOT NULL,
    data      BLOB NOT NULL
);

CREATE VIRTUAL TABLE IF NOT EXISTS segments_fts USING fts5(
    name,
    text,
    content='',
    contentless_delete=1,
    tokenize='unicode61 remove_diacritics 2'
);

CREATE TABLE IF NOT EXISTS live_files (
    id        INTEGER PRIMARY KEY,
    folder_id INTEGER NOT NULL REFERENCES folders(id) ON DELETE CASCADE,
    path      TEXT NOT NULL,
    name      TEXT NOT NULL,
    size      INTEGER NOT NULL,
    mtime_ns  INTEGER NOT NULL,
    UNIQUE(folder_id, path)
);

CREATE INDEX IF NOT EXISTS live_files_folder ON live_files(folder_id);

CREATE VIRTUAL TABLE IF NOT EXISTS live_fts USING fts5(
    name,
    text,
    content='',
    contentless_delete=1,
    tokenize='unicode61 remove_diacritics 2'
);
"#;

const LIVE_FTS_SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS live_files (
    id        INTEGER PRIMARY KEY,
    folder_id INTEGER NOT NULL REFERENCES folders(id) ON DELETE CASCADE,
    path      TEXT NOT NULL,
    name      TEXT NOT NULL,
    size      INTEGER NOT NULL,
    mtime_ns  INTEGER NOT NULL,
    UNIQUE(folder_id, path)
);

CREATE INDEX IF NOT EXISTS live_files_folder ON live_files(folder_id);

CREATE VIRTUAL TABLE IF NOT EXISTS live_fts USING fts5(
    name,
    text,
    content='',
    contentless_delete=1,
    tokenize='unicode61 remove_diacritics 2'
);
"#;

const FTS_SCHEMA: &str = r#"
CREATE VIRTUAL TABLE segments_fts USING fts5(
    name,
    text,
    content='segments',
    content_rowid='id',
    tokenize='unicode61 remove_diacritics 2'
);

CREATE TRIGGER segments_ai AFTER INSERT ON segments BEGIN
    INSERT INTO segments_fts(rowid, name, text) VALUES (new.id, new.name, new.text);
END;

CREATE TRIGGER segments_ad AFTER DELETE ON segments BEGIN
    INSERT INTO segments_fts(segments_fts, rowid, name, text)
    VALUES ('delete', old.id, old.name, old.text);
END;

CREATE TRIGGER segments_au AFTER UPDATE ON segments BEGIN
    INSERT INTO segments_fts(segments_fts, rowid, name, text)
    VALUES ('delete', old.id, old.name, old.text);
    INSERT INTO segments_fts(rowid, name, text) VALUES (new.id, new.name, new.text);
END;
"#;

const CONTENTLESS_FTS_SCHEMA: &str = r#"
CREATE VIRTUAL TABLE segments_fts USING fts5(
    name,
    text,
    content='',
    contentless_delete=1,
    tokenize='unicode61 remove_diacritics 2'
);
"#;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Indexed,
    Skipped,
    Error,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Indexed => "indexed",
            Status::Skipped => "skipped",
            Status::Error => "error",
        }
    }

    fn from_str(value: &str) -> Self {
        match value {
            "indexed" => Status::Indexed,
            "skipped" => Status::Skipped,
            _ => Status::Error,
        }
    }
}

pub struct FileState {
    pub size: i64,
    pub mtime_ns: i64,
    pub status: Status,
    pub extractor_version: i64,
}

#[derive(Default, Debug)]
pub struct Stats {
    pub folders: i64,
    pub files: i64,
    pub indexed: i64,
    pub skipped: i64,
    pub errors: i64,
    pub segments: i64,
}

pub struct FolderInfo {
    pub id: i64,
    pub path: String,
    pub files: i64,
    pub last_indexed_at: Option<i64>,
    pub exclude_patterns: Vec<String>,
    pub last_event_id: Option<i64>,
}

/// Result of permanently removing a folder from the local index.
#[derive(Default, Debug)]
pub struct RemovedFolder {
    pub removed: bool,
    pub files: i64,
    pub segments: i64,
}

pub struct Problem {
    /// Absolute path of the indexed folder this row belongs to.
    pub folder: String,
    /// Absolute path of the file (folder joined with the relative path).
    pub path: std::path::PathBuf,
    pub status: Status,
    pub reason: Option<String>,
}

pub struct Db {
    conn: Connection,
    /// Shared by every connection in the daemon. SQLite has one writer; taking
    /// this around whole transactions (and `VACUUM`) turns "database is locked"
    /// races into short waits instead of failed index runs.
    write_gate: Option<Arc<Mutex<()>>>,
}

impl Db {
    pub fn open(path: &Path) -> Result<Self> {
        Self::open_inner(path, None)
    }

    /// Open a connection that shares a process-wide write gate with other
    /// connections (used by `findside serve`).
    pub fn open_shared(path: &Path, gate: Arc<Mutex<()>>) -> Result<Self> {
        Self::open_inner(path, Some(gate))
    }

    fn open_inner(path: &Path, write_gate: Option<Arc<Mutex<()>>>) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("could not create {}", parent.display()))?;
        }

        // Opening can create the schema, so it must not race another open.
        let mut db = {
            let _guard = write_gate.as_ref().map(|gate| gate.lock().unwrap());
            let conn = Connection::open(path)
                .with_context(|| format!("could not open index at {}", path.display()))?;
            Self::init(conn)?
        };
        db.write_gate = write_gate;
        Ok(db)
    }

    #[cfg(test)]
    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn write_guard(&self) -> Option<MutexGuard<'_, ()>> {
        self.write_gate.as_ref().map(|gate| gate.lock().unwrap())
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.execute_batch(
            "PRAGMA foreign_keys = ON;
             PRAGMA synchronous = NORMAL;
             PRAGMA journal_mode = WAL;
             PRAGMA busy_timeout = 5000;",
        )?;

        let version: i64 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if version > SCHEMA_VERSION {
            bail!(
                "index schema is newer than this build ({version} > {SCHEMA_VERSION}); \
                 update findside"
            );
        }
        match version {
            0 => {
                conn.execute_batch(SCHEMA)?;
                conn.pragma_update(None, "user_version", SCHEMA_VERSION)?;
            }
            1 => {
                migrate_v1_to_v2(&conn)?;
                migrate_v2_to_v3(&conn)?;
                migrate_v3_to_v4(&conn)?;
                migrate_v4_to_v5(&conn)?;
                migrate_v5_to_v6(&conn)?;
                migrate_v6_to_v7(&conn)?;
                migrate_v7_to_v8(&conn)?;
            }
            2 => {
                migrate_v2_to_v3(&conn)?;
                migrate_v3_to_v4(&conn)?;
                migrate_v4_to_v5(&conn)?;
                migrate_v5_to_v6(&conn)?;
                migrate_v6_to_v7(&conn)?;
                migrate_v7_to_v8(&conn)?;
            }
            3 => {
                migrate_v3_to_v4(&conn)?;
                migrate_v4_to_v5(&conn)?;
                migrate_v5_to_v6(&conn)?;
                migrate_v6_to_v7(&conn)?;
                migrate_v7_to_v8(&conn)?;
            }
            4 => {
                migrate_v4_to_v5(&conn)?;
                migrate_v5_to_v6(&conn)?;
                migrate_v6_to_v7(&conn)?;
                migrate_v7_to_v8(&conn)?;
            }
            5 => {
                migrate_v5_to_v6(&conn)?;
                migrate_v6_to_v7(&conn)?;
                migrate_v7_to_v8(&conn)?;
            }
            6 => {
                migrate_v6_to_v7(&conn)?;
                migrate_v7_to_v8(&conn)?;
            }
            7 => migrate_v7_to_v8(&conn)?,
            _ => {}
        }
        // Repair indexes built by an early v6 that left the old `text` column
        // behind. Harmless for current v6 databases, which have no such column.
        repair_legacy_text_column(&conn)?;

        Ok(Self {
            conn,
            write_gate: None,
        })
    }

    /// Read-only access for the search layer. Writes stay in this module.
    pub(crate) fn conn(&self) -> &Connection {
        &self.conn
    }

    pub fn upsert_folder(&self, path: &str) -> Result<i64> {
        let _guard = self.write_guard();
        self.conn
            .query_row(
                "INSERT INTO folders (path, added_at) VALUES (?1, ?2)
                 ON CONFLICT(path) DO UPDATE SET path = excluded.path
                 RETURNING id",
                params![path, super::now()],
                |row| row.get(0),
            )
            .context("could not record folder")
    }

    pub fn mark_folder_indexed(&self, folder_id: i64, at: i64) -> Result<()> {
        let _guard = self.write_guard();
        self.conn.execute(
            "UPDATE folders SET last_indexed_at = ?1 WHERE id = ?2",
            params![at, folder_id],
        )?;
        Ok(())
    }

    /// Persist the app-level exclusion globs used for this folder so the
    /// filesystem watcher can refresh without the original request.
    pub fn set_folder_excludes(&self, folder_id: i64, patterns: &[String]) -> Result<()> {
        let _guard = self.write_guard();
        self.conn.execute(
            "UPDATE folders SET exclude_patterns = ?1 WHERE id = ?2",
            params![patterns.join("\n"), folder_id],
        )?;
        Ok(())
    }

    pub fn set_last_event_id(&self, folder_id: i64, event_id: i64) -> Result<()> {
        let _guard = self.write_guard();
        self.conn.execute(
            "UPDATE folders SET last_event_id = ?1 WHERE id = ?2",
            params![event_id, folder_id],
        )?;
        Ok(())
    }

    /// Record one plain-text file's tokens. The text itself is not stored;
    /// only postings and the stat metadata used to invalidate them.
    pub fn record_live_file(
        &self,
        folder_id: i64,
        path: &str,
        name: &str,
        size: i64,
        mtime_ns: i64,
        text: &str,
    ) -> Result<()> {
        let _guard = self.write_guard();
        let tx = self.conn.unchecked_transaction()?;
        let id = tx.query_row(
            "INSERT INTO live_files (folder_id, path, name, size, mtime_ns)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(folder_id, path) DO UPDATE SET
                 name = excluded.name,
                 size = excluded.size,
                 mtime_ns = excluded.mtime_ns
             RETURNING id",
            params![folder_id, path, name, size, mtime_ns],
            |row| row.get::<_, i64>(0),
        )?;
        tx.execute("DELETE FROM live_fts WHERE rowid = ?1", [id])?;
        tx.execute(
            "INSERT INTO live_fts(rowid, name, text) VALUES (?1, ?2, ?3)",
            params![id, name, text],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn delete_live_path(&self, folder_id: i64, path: &str) -> Result<()> {
        let _guard = self.write_guard();
        let tx = self.conn.unchecked_transaction()?;
        let id: Option<i64> = tx
            .query_row(
                "SELECT id FROM live_files WHERE folder_id = ?1 AND path = ?2",
                params![folder_id, path],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(id) = id {
            tx.execute("DELETE FROM live_fts WHERE rowid = ?1", [id])?;
            tx.execute("DELETE FROM live_files WHERE id = ?1", [id])?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn live_file_current(
        &self,
        folder_id: i64,
        path: &str,
        size: i64,
        mtime_ns: i64,
    ) -> Result<bool> {
        let count: i64 = self.conn.query_row(
            "SELECT count(*) FROM live_files
             WHERE folder_id = ?1 AND path = ?2 AND size = ?3 AND mtime_ns = ?4",
            params![folder_id, path, size, mtime_ns],
            |row| row.get(0),
        )?;
        Ok(count > 0)
    }

    pub fn live_files(&self, folder_id: i64) -> Result<Vec<(String, i64)>> {
        let mut statement = self
            .conn
            .prepare("SELECT path, id FROM live_files WHERE folder_id = ?1")?;
        let rows = statement.query_map([folder_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn delete_live_file(&self, id: i64) -> Result<()> {
        let _guard = self.write_guard();
        let tx = self.conn.unchecked_transaction()?;
        tx.execute("DELETE FROM live_fts WHERE rowid = ?1", [id])?;
        tx.execute("DELETE FROM live_files WHERE id = ?1", [id])?;
        tx.commit()?;
        Ok(())
    }

    pub fn live_stats(&self) -> Result<(i64, i64)> {
        Ok(self.conn.query_row(
            "SELECT count(*), COALESCE(sum(size), 0) FROM live_files",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?)
    }

    pub fn file_state(&self, folder_id: i64, path: &str) -> Result<Option<FileState>> {
        let state = self
            .conn
            .query_row(
                "SELECT size, mtime_ns, status, extractor_version FROM files
                 WHERE folder_id = ?1 AND path = ?2",
                params![folder_id, path],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, i64>(3)?,
                    ))
                },
            )
            .optional()?;

        Ok(
            state.map(|(size, mtime_ns, status, extractor_version)| FileState {
                size,
                mtime_ns,
                status: Status::from_str(&status),
                extractor_version,
            }),
        )
    }

    /// Record a file that produced no searchable text, such as a skipped or
    /// failed file. Any text from an earlier run is removed in the same call.
    #[allow(clippy::too_many_arguments)]
    pub fn record_status(
        &self,
        folder_id: i64,
        path: &str,
        kind: Kind,
        size: i64,
        mtime_ns: i64,
        status: Status,
        reason: Option<&str>,
    ) -> Result<i64> {
        debug_assert_ne!(status, Status::Indexed);
        let _guard = self.write_guard();
        let tx = self.conn.unchecked_transaction()?;
        let id = upsert_file(
            &tx,
            folder_id,
            path,
            kind,
            size,
            mtime_ns,
            status,
            reason,
            None,
            extractor_version(kind),
        )?;
        delete_file_text(&tx, id)?;
        if kind == Kind::Text {
            delete_live_path_sql(&tx, folder_id, path)?;
        }
        // Keep the filename searchable even when the file produced no text.
        let name = file_name(path);
        tx.execute(
            "INSERT INTO segments (file_id, seq, start, source, name, text_start, text_len)
             VALUES (?1, -1, NULL, '', ?2, NULL, NULL)",
            params![id, name],
        )?;
        let segment_id = tx.last_insert_rowid();
        tx.execute(
            "INSERT INTO segments_fts(rowid, name, text) VALUES (?1, ?2, '')",
            params![segment_id, name],
        )?;
        tx.commit()?;
        Ok(id)
    }

    /// Record recoverable output for an incomplete extraction. Native + any
    /// recovered segments remain searchable; whole-file status is `error` with
    /// an explicit reason, never a silently complete result.
    #[allow(clippy::too_many_arguments)]
    pub fn record_error_with_retained(
        &self,
        folder_id: i64,
        path: &str,
        kind: Kind,
        size: i64,
        mtime_ns: i64,
        segments: &[Segment],
        reason: Option<&str>,
    ) -> Result<i64> {
        let _guard = self.write_guard();
        let tx = self.conn.unchecked_transaction()?;
        let id = upsert_file(
            &tx,
            folder_id,
            path,
            kind,
            size,
            mtime_ns,
            Status::Error,
            reason,
            None,
            extractor_version(kind),
        )?;
        delete_file_text(&tx, id)?;
        if !segments.is_empty() {
            let texts = segments
                .iter()
                .map(|segment| segment.text.clone())
                .collect::<Vec<_>>();
            let encoded = super::blob::encode(&texts)?;
            tx.execute(
                "INSERT INTO segment_blobs (file_id, codec, raw_bytes, data)
                 VALUES (?1, ?2, ?3, ?4)",
                params![id, encoded.codec, encoded.raw_bytes, encoded.data],
            )?;

            let name = file_name(path);
            let mut insert = tx.prepare(
                "INSERT INTO segments
                     (file_id, seq, start, source, source_location, name, text_start, text_len)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            )?;
            let mut postings =
                tx.prepare("INSERT INTO segments_fts(rowid, name, text) VALUES (?1, ?2, ?3)")?;
            for (seq, (segment, (start, len))) in segments.iter().zip(&encoded.ranges).enumerate() {
                insert.execute(params![
                    id,
                    seq as i64,
                    segment.start,
                    segment.source.map(|source| source.as_str()).unwrap_or(""),
                    segment.source_location.as_deref().unwrap_or(""),
                    name,
                    start,
                    len
                ])?;
                postings.execute(params![tx.last_insert_rowid(), name, segment.text])?;
            }
        } else {
            let name = file_name(path);
            tx.execute(
                "INSERT INTO segments (file_id, seq, start, source, name, text_start, text_len)
                 VALUES (?1, -1, NULL, '', ?2, NULL, NULL)",
                params![id, name],
            )?;
            let segment_id = tx.last_insert_rowid();
            tx.execute(
                "INSERT INTO segments_fts(rowid, name, text) VALUES (?1, ?2, '')",
                params![segment_id, name],
            )?;
        }
        tx.commit()?;
        Ok(id)
    }

    /// Record a file and replace all of its segments atomically, so an
    /// interrupted run cannot leave a file marked `indexed` with stale text.
    #[allow(clippy::too_many_arguments)]
    pub fn record_indexed(
        &self,
        folder_id: i64,
        path: &str,
        kind: Kind,
        size: i64,
        mtime_ns: i64,
        segments: &[Segment],
    ) -> Result<i64> {
        let _guard = self.write_guard();
        let tx = self.conn.unchecked_transaction()?;
        let id = upsert_file(
            &tx,
            folder_id,
            path,
            kind,
            size,
            mtime_ns,
            Status::Indexed,
            None,
            Some(super::now()),
            extractor_version(kind),
        )?;
        delete_file_text(&tx, id)?;
        if !segments.is_empty() {
            // One blob per file so repeated values in long spreadsheets share a
            // compression window. Segment rows keep byte ranges into it.
            let texts = segments
                .iter()
                .map(|segment| segment.text.clone())
                .collect::<Vec<_>>();
            let encoded = super::blob::encode(&texts)?;
            tx.execute(
                "INSERT INTO segment_blobs (file_id, codec, raw_bytes, data)
                 VALUES (?1, ?2, ?3, ?4)",
                params![id, encoded.codec, encoded.raw_bytes, encoded.data],
            )?;

            let name = file_name(path);
            let mut insert = tx.prepare(
                "INSERT INTO segments
                     (file_id, seq, start, source, source_location, name, text_start, text_len)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            )?;
            let mut postings =
                tx.prepare("INSERT INTO segments_fts(rowid, name, text) VALUES (?1, ?2, ?3)")?;
            for (seq, (segment, (start, len))) in segments.iter().zip(&encoded.ranges).enumerate() {
                insert.execute(params![
                    id,
                    seq as i64,
                    segment.start,
                    segment.source.map(|source| source.as_str()).unwrap_or(""),
                    segment.source_location.as_deref().unwrap_or(""),
                    name,
                    start,
                    len
                ])?;
                postings.execute(params![tx.last_insert_rowid(), name, segment.text])?;
            }
        }
        tx.commit()?;
        Ok(id)
    }

    pub fn folder_files(&self, folder_id: i64) -> Result<Vec<(String, i64)>> {
        let mut statement = self
            .conn
            .prepare("SELECT path, id FROM files WHERE folder_id = ?1")?;
        let rows = statement.query_map([folder_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn delete_file(&self, file_id: i64) -> Result<()> {
        let _guard = self.write_guard();
        let tx = self.conn.unchecked_transaction()?;
        // Text files also have a contentless postings row keyed by path.
        let live = tx
            .query_row(
                "SELECT folder_id, path FROM files WHERE id = ?1",
                [file_id],
                |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()?;
        delete_file_text(&tx, file_id)?;
        tx.execute("DELETE FROM files WHERE id = ?1", [file_id])?;
        if let Some((folder_id, path)) = live {
            delete_live_path_sql(&tx, folder_id, &path)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Read the compressed blob backing one file's segment text.
    pub(crate) fn segment_blob(&self, file_id: i64) -> Result<Option<(String, i64, Vec<u8>)>> {
        let blob = self
            .conn
            .query_row(
                "SELECT codec, raw_bytes, data FROM segment_blobs WHERE file_id = ?1",
                [file_id],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, Vec<u8>>(2)?,
                    ))
                },
            )
            .optional()?;
        Ok(blob)
    }

    /// Permanently remove a folder and all indexed data for it, then compact
    /// the database to free storage. Files on disk are not touched.
    ///
    /// `segments_fts` is external-content FTS5; `segments_ad` removes rows,
    /// and a rebuild reconciles. `VACUUM` runs after commit (cannot run inside
    /// a transaction). Unknown folders are a no-op.
    pub fn remove_folder(&self, path: &Path) -> Result<RemovedFolder> {
        let _guard = self.write_guard();
        let raw = path.to_string_lossy().to_string();
        let canonical = std::fs::canonicalize(path)
            .ok()
            .map(|path| path.to_string_lossy().to_string());

        let tx = self.conn.unchecked_transaction()?;
        let id = if let Some(canonical) = &canonical {
            tx.query_row(
                "SELECT id FROM folders WHERE path = ?1 OR path = ?2",
                params![raw, canonical],
                |row| row.get::<_, i64>(0),
            )
            .optional()?
        } else {
            tx.query_row("SELECT id FROM folders WHERE path = ?1", [raw], |row| {
                row.get::<_, i64>(0)
            })
            .optional()?
        };

        let Some(id) = id else {
            tx.commit()?;
            return Ok(RemovedFolder::default());
        };

        let files: i64 = tx.query_row(
            "SELECT count(*) FROM files WHERE folder_id = ?1",
            [id],
            |row| row.get(0),
        )?;
        let segments: i64 = tx.query_row(
            "SELECT count(*) FROM segments s
             JOIN files f ON f.id = s.file_id
             WHERE f.folder_id = ?1",
            [id],
            |row| row.get(0),
        )?;

        // Contentless FTS5 has no content table to rebuild from, so delete the
        // postings explicitly before the segment rows disappear.
        tx.execute(
            "DELETE FROM segments_fts WHERE rowid IN (
                 SELECT s.id FROM segments s
                 JOIN files f ON f.id = s.file_id
                 WHERE f.folder_id = ?1
             )",
            [id],
        )?;
        tx.execute(
            "DELETE FROM live_fts WHERE rowid IN (
                 SELECT l.id FROM live_files l WHERE l.folder_id = ?1
             )",
            [id],
        )?;
        tx.execute("DELETE FROM live_files WHERE folder_id = ?1", [id])?;
        // Explicit order; ON DELETE CASCADE also covers these.
        tx.execute(
            "DELETE FROM segments WHERE file_id IN (SELECT id FROM files WHERE folder_id = ?1)",
            [id],
        )?;
        tx.execute(
            "DELETE FROM segment_blobs WHERE file_id IN (SELECT id FROM files WHERE folder_id = ?1)",
            [id],
        )?;
        tx.execute("DELETE FROM files WHERE folder_id = ?1", [id])?;
        tx.execute("DELETE FROM folders WHERE id = ?1", [id])?;
        tx.commit()?;

        // Free freed pages/WAL space.
        self.conn
            .execute_batch("PRAGMA wal_checkpoint(TRUNCATE); VACUUM;")?;

        Ok(RemovedFolder {
            removed: true,
            files,
            segments,
        })
    }

    pub fn stats(&self) -> Result<Stats> {
        self.conn
            .query_row(
                "SELECT
                     (SELECT count(*) FROM folders),
                     (SELECT count(*) FROM files),
                     (SELECT count(*) FROM files WHERE status = 'indexed'),
                     (SELECT count(*) FROM files WHERE status = 'skipped'),
                     (SELECT count(*) FROM files WHERE status = 'error'),
                     (SELECT count(*) FROM segments WHERE seq >= 0)",
                [],
                |row| {
                    Ok(Stats {
                        folders: row.get(0)?,
                        files: row.get(1)?,
                        indexed: row.get(2)?,
                        skipped: row.get(3)?,
                        errors: row.get(4)?,
                        segments: row.get(5)?,
                    })
                },
            )
            .context("could not read index statistics")
    }

    pub fn folders(&self) -> Result<Vec<FolderInfo>> {
        let mut statement = self.conn.prepare(
            "SELECT f.id,
                    f.path,
                    (SELECT count(*) FROM files WHERE folder_id = f.id),
                    f.last_indexed_at,
                    f.exclude_patterns,
                    f.last_event_id
             FROM folders f
             ORDER BY f.path",
        )?;
        let rows = statement.query_map([], |row| {
            Ok(FolderInfo {
                id: row.get(0)?,
                path: row.get(1)?,
                files: row.get(2)?,
                last_indexed_at: row.get(3)?,
                exclude_patterns: split_patterns(&row.get::<_, String>(4)?),
                last_event_id: row.get(5)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Relative paths currently recorded as problems. Used by an explicit
    /// retry pass; a normal pass never asks for this.
    pub fn problem_paths(
        &self,
        folder_id: i64,
        filter: super::ProblemFilter,
    ) -> Result<Vec<String>> {
        let clause = match filter {
            super::ProblemFilter::None => return Ok(Vec::new()),
            super::ProblemFilter::All => "status <> 'indexed'",
            super::ProblemFilter::Errors => "status = 'error'",
            super::ProblemFilter::Skipped => "status = 'skipped'",
        };
        let sql = format!("SELECT path FROM files WHERE folder_id = ?1 AND {clause} ORDER BY path");
        let mut statement = self.conn.prepare(&sql)?;
        let rows = statement.query_map([folder_id], |row| row.get::<_, String>(0))?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Files that could not be indexed, with errors first.
    pub fn problems(&self, limit: usize) -> Result<Vec<Problem>> {
        let mut statement = self.conn.prepare(
            "SELECT d.path, f.path, f.status, f.skip_reason
             FROM files f
             JOIN folders d ON d.id = f.folder_id
             WHERE f.status <> 'indexed'
             ORDER BY CASE f.status WHEN 'error' THEN 0 ELSE 1 END,
                      d.path, f.path
             LIMIT ?1",
        )?;
        let rows = statement.query_map([limit as i64], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
            ))
        })?;

        let mut problems = Vec::new();
        for row in rows {
            let (folder, relative, status, reason) = row?;
            problems.push(Problem {
                path: std::path::Path::new(&folder).join(relative),
                folder,
                status: Status::from_str(&status),
                reason,
            });
        }
        Ok(problems)
    }

    #[cfg(test)]
    fn count_matches(&self, query: &str) -> Result<i64> {
        Ok(self.conn.query_row(
            "SELECT count(*) FROM segments_fts WHERE segments_fts MATCH ?1",
            [query],
            |row| row.get(0),
        )?)
    }
}

/// Upgrade a v1 index in place. The FTS table is rebuilt from stored segments;
/// no file is read or re-extracted.
fn migrate_v1_to_v2(conn: &Connection) -> Result<()> {
    let tx = conn.unchecked_transaction()?;

    // The old triggers reference a one-column FTS table, so remove them before
    // touching the segments table.
    tx.execute_batch(
        "DROP TRIGGER IF EXISTS segments_ai;
         DROP TRIGGER IF EXISTS segments_ad;
         DROP TRIGGER IF EXISTS segments_au;
         ALTER TABLE files ADD COLUMN name TEXT NOT NULL DEFAULT '';
         ALTER TABLE segments ADD COLUMN name TEXT NOT NULL DEFAULT '';",
    )?;

    let paths = {
        let mut statement = tx.prepare("SELECT id, path FROM files")?;
        let rows = statement.query_map([], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    {
        let mut update = tx.prepare("UPDATE files SET name = ?1 WHERE id = ?2")?;
        for (id, path) in &paths {
            update.execute(params![file_name(path), id])?;
        }
    }

    tx.execute(
        "UPDATE segments
         SET name = COALESCE(
             (SELECT name FROM files WHERE files.id = segments.file_id), ''
         )",
        [],
    )?;

    // Names of skipped and failed files stay searchable, even though they have
    // no content rows.
    tx.execute(
        "INSERT INTO segments (file_id, seq, start, name, text)
         SELECT f.id, -1, NULL, f.name, ''
         FROM files f
         WHERE NOT EXISTS (SELECT 1 FROM segments s WHERE s.file_id = f.id)",
        [],
    )?;

    tx.execute_batch("DROP TABLE IF EXISTS segments_fts;")?;
    tx.execute_batch(FTS_SCHEMA)?;
    tx.execute(
        "INSERT INTO segments_fts(segments_fts) VALUES('rebuild')",
        [],
    )?;
    tx.pragma_update(None, "user_version", 2)?;
    tx.commit()?;
    Ok(())
}

/// Upgrade a v2 index with media metadata. Existing files start at extractor
/// version 0, so the next run re-extracts them once without a full rescan.
fn migrate_v2_to_v3(conn: &Connection) -> Result<()> {
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch(
        "ALTER TABLE files ADD COLUMN extractor_version INTEGER NOT NULL DEFAULT 0;
         ALTER TABLE segments ADD COLUMN source TEXT NOT NULL DEFAULT '';",
    )?;
    tx.pragma_update(None, "user_version", 3)?;
    tx.commit()?;
    Ok(())
}

/// Upgrade a v3 index with per-segment source locations. Location-producing
/// extractors (PDF, word, sheets, slides) have a newer version so they are
/// re-extracted once on the next run; text, images, and media keep their rows.
fn migrate_v3_to_v4(conn: &Connection) -> Result<()> {
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch("ALTER TABLE segments ADD COLUMN source_location TEXT NOT NULL DEFAULT '';")?;
    tx.pragma_update(None, "user_version", 4)?;
    tx.commit()?;
    Ok(())
}

/// Remove persisted plain-text segments. Plain text is searched live from the
/// filesystem, so the old copy and its FTS postings are dead weight. Filename
/// matching for text files moves to the live walker as well.
fn migrate_v4_to_v5(conn: &Connection) -> Result<()> {
    let tx = conn.unchecked_transaction()?;
    tx.execute(
        "DELETE FROM segments
         WHERE file_id IN (SELECT id FROM files WHERE kind = 'text')",
        [],
    )?;
    tx.execute(
        "UPDATE files SET extractor_version = ?1 WHERE kind = 'text'",
        params![TEXT_EXTRACTOR_VERSION],
    )?;
    let has_fts: i64 = tx.query_row(
        "SELECT count(*) FROM sqlite_master
         WHERE type = 'table' AND name = 'segments_fts'",
        [],
        |row| row.get(0),
    )?;
    if has_fts == 0 {
        // A hand-built/very old index can lack FTS. Real v3+ indexes have it.
        tx.execute_batch(FTS_SCHEMA)?;
    }
    tx.execute(
        "INSERT INTO segments_fts(segments_fts) VALUES('rebuild')",
        [],
    )?;
    tx.pragma_update(None, "user_version", 5)?;
    tx.commit()?;

    // Deleting rows only moves pages to the freelist. Reclaim them once so
    // existing indexes actually shrink.
    conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE); VACUUM;")?;
    Ok(())
}

fn delete_live_path_sql(conn: &Connection, folder_id: i64, path: &str) -> Result<()> {
    if let Some(id) = conn
        .query_row(
            "SELECT id FROM live_files WHERE folder_id = ?1 AND path = ?2",
            params![folder_id, path],
            |row| row.get::<_, i64>(0),
        )
        .optional()?
    {
        conn.execute("DELETE FROM live_fts WHERE rowid = ?1", [id])?;
        conn.execute("DELETE FROM live_files WHERE id = ?1", [id])?;
    }
    Ok(())
}

/// Remove a file's old segments, blob, and FTS postings. Contentless FTS5 has
/// no triggers, so postings must be deleted while the segment ids still exist.
fn delete_file_text(conn: &Connection, file_id: i64) -> Result<()> {
    conn.execute(
        "DELETE FROM segments_fts WHERE rowid IN (SELECT id FROM segments WHERE file_id = ?1)",
        [file_id],
    )?;
    conn.execute("DELETE FROM segments WHERE file_id = ?1", [file_id])?;
    conn.execute("DELETE FROM segment_blobs WHERE file_id = ?1", [file_id])?;
    Ok(())
}

/// Move all segment text into compressed per-file blobs and rebuild the FTS
/// table as contentless. Snippets are generated in Rust from decoded blobs.
fn migrate_v5_to_v6(conn: &Connection) -> Result<()> {
    let tx = conn.unchecked_transaction()?;

    tx.execute_batch(
        "DROP TRIGGER IF EXISTS segments_ai;
         DROP TRIGGER IF EXISTS segments_ad;
         DROP TRIGGER IF EXISTS segments_au;
         ALTER TABLE segments ADD COLUMN text_start INTEGER;
         ALTER TABLE segments ADD COLUMN text_len INTEGER;
         CREATE TABLE IF NOT EXISTS segment_blobs (
             file_id   INTEGER PRIMARY KEY REFERENCES files(id) ON DELETE CASCADE,
             codec     TEXT NOT NULL,
             raw_bytes INTEGER NOT NULL,
             data      BLOB NOT NULL
         );",
    )?;

    // Read every segment before dropping the old FTS table. Grouping in Rust
    // gives one compression window per file, which matters most for sheets.
    let rows = {
        let mut statement =
            tx.prepare("SELECT id, file_id, name, text FROM segments ORDER BY file_id, id")?;
        let mapped = statement.query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
            ))
        })?;
        mapped.collect::<rusqlite::Result<Vec<_>>>()?
    };

    let mut postings = Vec::with_capacity(rows.len());
    let mut index = 0;
    while index < rows.len() {
        let file_id = rows[index].1;
        let start = index;
        while index < rows.len() && rows[index].1 == file_id {
            index += 1;
        }
        let group = &rows[start..index];
        let texts = group
            .iter()
            .map(|(_, _, _, text)| text.clone())
            .collect::<Vec<_>>();
        let encoded = super::blob::encode(&texts)?;
        tx.execute(
            "INSERT INTO segment_blobs (file_id, codec, raw_bytes, data)
             VALUES (?1, ?2, ?3, ?4)",
            params![file_id, encoded.codec, encoded.raw_bytes, encoded.data],
        )?;

        let mut update =
            tx.prepare("UPDATE segments SET text_start = ?1, text_len = ?2 WHERE id = ?3")?;
        for ((id, _, name, text), (range_start, range_len)) in group.iter().zip(&encoded.ranges) {
            if text.is_empty() {
                update.execute(params![Option::<i64>::None, Option::<i64>::None, id])?;
            } else {
                update.execute(params![range_start, range_len, id])?;
            }
            postings.push((*id, name.clone(), text.clone()));
        }
    }

    // The old external-content table still references `segments.text`; remove
    // it before dropping the column. Text now lives only in segment_blobs.
    tx.execute_batch("DROP TABLE IF EXISTS segments_fts;")?;
    tx.execute_batch("ALTER TABLE segments DROP COLUMN text;")?;
    tx.execute_batch(CONTENTLESS_FTS_SCHEMA)?;
    {
        let mut insert =
            tx.prepare("INSERT INTO segments_fts(rowid, name, text) VALUES (?1, ?2, ?3)")?;
        for (id, name, text) in postings {
            insert.execute(params![id, name, text])?;
        }
    }
    tx.pragma_update(None, "user_version", 6)?;
    tx.commit()?;

    conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE); VACUUM;")?;
    Ok(())
}

/// Drop a leftover `text` column from an early v6 index and release its
/// pages. Current v6 stores text only in `segment_blobs`.
fn repair_legacy_text_column(conn: &Connection) -> Result<()> {
    let has_text: i64 = conn.query_row(
        "SELECT count(*) FROM pragma_table_info('segments') WHERE name = 'text'",
        [],
        |row| row.get(0),
    )?;
    if has_text == 0 {
        return Ok(());
    }
    conn.execute_batch(
        "DROP TRIGGER IF EXISTS segments_ai;
         DROP TRIGGER IF EXISTS segments_ad;
         DROP TRIGGER IF EXISTS segments_au;
         ALTER TABLE segments DROP COLUMN text;
         PRAGMA wal_checkpoint(TRUNCATE);
         VACUUM;",
    )?;
    Ok(())
}

/// Record watcher state and per-folder exclusions.
fn migrate_v6_to_v7(conn: &Connection) -> Result<()> {
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch(
        "ALTER TABLE folders ADD COLUMN exclude_patterns TEXT NOT NULL DEFAULT '';
         ALTER TABLE folders ADD COLUMN last_event_id INTEGER;",
    )?;
    tx.pragma_update(None, "user_version", 7)?;
    tx.commit()?;
    Ok(())
}

fn split_patterns(value: &str) -> Vec<String> {
    value
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect()
}

/// Add the persistent plain-text token index used for very large corpora.
fn migrate_v7_to_v8(conn: &Connection) -> Result<()> {
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch(LIVE_FTS_SCHEMA)?;
    tx.pragma_update(None, "user_version", 8)?;
    tx.commit()?;
    Ok(())
}

fn file_name(path: &str) -> String {
    Path::new(path)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(path)
        .to_string()
}

#[allow(clippy::too_many_arguments)]
fn upsert_file(
    conn: &Connection,
    folder_id: i64,
    path: &str,
    kind: Kind,
    size: i64,
    mtime_ns: i64,
    status: Status,
    reason: Option<&str>,
    indexed_at: Option<i64>,
    extractor_version: i64,
) -> Result<i64> {
    conn.query_row(
        "INSERT INTO files
             (folder_id, path, name, kind, size, mtime_ns, status, skip_reason, indexed_at,
              extractor_version)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
         ON CONFLICT(folder_id, path) DO UPDATE SET
             name = excluded.name,
             kind = excluded.kind,
             size = excluded.size,
             mtime_ns = excluded.mtime_ns,
             status = excluded.status,
             skip_reason = excluded.skip_reason,
             indexed_at = excluded.indexed_at,
             extractor_version = excluded.extractor_version
         RETURNING id",
        params![
            folder_id,
            path,
            file_name(path),
            kind.key(),
            size,
            mtime_ns,
            status.as_str(),
            reason,
            indexed_at,
            extractor_version
        ],
        |row| row.get(0),
    )
    .with_context(|| format!("could not record {path}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn segment(text: &str) -> Segment {
        Segment {
            start: None,
            source: None,
            source_location: None,
            text: text.to_string(),
        }
    }

    fn index(db: &Db, folder: i64, path: &str, text: &str) -> i64 {
        db.record_indexed(folder, path, Kind::Text, 10, 1, &[segment(text)])
            .unwrap()
    }

    fn count_live_matches(db: &Db, query: &str) -> i64 {
        db.conn
            .query_row(
                "SELECT count(*) FROM live_fts WHERE live_fts MATCH ?1",
                [query],
                |row| row.get(0),
            )
            .unwrap()
    }

    #[test]
    fn migrates_v1_index_and_keeps_names_searchable() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "findside-migrate-{}-{nanos}.sqlite",
            std::process::id()
        ));

        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "PRAGMA user_version = 1;
                 CREATE TABLE folders (
                     id INTEGER PRIMARY KEY,
                     path TEXT NOT NULL UNIQUE,
                     added_at INTEGER NOT NULL,
                     last_indexed_at INTEGER
                 );
                 CREATE TABLE files (
                     id INTEGER PRIMARY KEY,
                     folder_id INTEGER NOT NULL REFERENCES folders(id),
                     path TEXT NOT NULL,
                     kind TEXT NOT NULL,
                     size INTEGER NOT NULL,
                     mtime_ns INTEGER NOT NULL,
                     status TEXT NOT NULL,
                     skip_reason TEXT,
                     indexed_at INTEGER,
                     UNIQUE(folder_id, path)
                 );
                 CREATE TABLE segments (
                     id INTEGER PRIMARY KEY,
                     file_id INTEGER NOT NULL REFERENCES files(id),
                     seq INTEGER NOT NULL,
                     start REAL,
                     text TEXT NOT NULL
                 );
                 INSERT INTO folders (id, path, added_at) VALUES (1, '/tmp/old', 0);
                 INSERT INTO files
                     (id, folder_id, path, kind, size, mtime_ns, status)
                 VALUES
                     (1, 1, 'report.pdf', 'pdf', 10, 1, 'indexed'),
                     (2, 1, 'evicted.pdf', 'pdf', 10, 2, 'skipped');
                 INSERT INTO segments (file_id, seq, start, text)
                 VALUES (1, 0, NULL, 'migrated content');",
            )
            .unwrap();
        }

        let db = Db::open(&path).unwrap();
        let version: i64 = db
            .conn
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(version, 8);
        assert_eq!(db.count_matches("migrated").unwrap(), 1);
        assert_eq!(db.count_matches("evicted").unwrap(), 1);
        assert_eq!(db.stats().unwrap().segments, 1);

        drop(db);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(path.with_extension("sqlite-wal"));
        let _ = std::fs::remove_file(path.with_extension("sqlite-shm"));
    }

    #[test]
    fn migrates_v4_index_dropping_plain_text_segments() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "findside-migrate-v4-{}-{nanos}.sqlite",
            std::process::id()
        ));

        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "PRAGMA user_version = 4;
                 CREATE TABLE folders (
                     id INTEGER PRIMARY KEY,
                     path TEXT NOT NULL UNIQUE,
                     added_at INTEGER NOT NULL,
                     last_indexed_at INTEGER
                 );
                 CREATE TABLE files (
                     id INTEGER PRIMARY KEY,
                     folder_id INTEGER NOT NULL REFERENCES folders(id),
                     path TEXT NOT NULL,
                     name TEXT NOT NULL,
                     kind TEXT NOT NULL,
                     size INTEGER NOT NULL,
                     mtime_ns INTEGER NOT NULL,
                     status TEXT NOT NULL,
                     skip_reason TEXT,
                     indexed_at INTEGER,
                     extractor_version INTEGER NOT NULL DEFAULT 0,
                     UNIQUE(folder_id, path)
                 );
                 CREATE TABLE segments (
                     id INTEGER PRIMARY KEY,
                     file_id INTEGER NOT NULL REFERENCES files(id),
                     seq INTEGER NOT NULL,
                     start REAL,
                     source TEXT NOT NULL DEFAULT '',
                     source_location TEXT NOT NULL DEFAULT '',
                     name TEXT NOT NULL,
                     text TEXT NOT NULL
                 );
                 INSERT INTO folders (id, path, added_at) VALUES (1, '/tmp/live', 0);
                 INSERT INTO files
                     (id, folder_id, path, name, kind, size, mtime_ns, status)
                 VALUES
                     (1, 1, 'notes.txt', 'notes.txt', 'text', 10, 1, 'indexed'),
                     (2, 1, 'report.pdf', 'report.pdf', 'pdf', 10, 2, 'indexed');
                 INSERT INTO segments (file_id, seq, start, source, name, text)
                 VALUES
                     (1, 0, NULL, '', 'notes.txt', 'stored needle'),
                     (2, 0, NULL, '', 'report.pdf', 'pdf needle');",
            )
            .unwrap();
        }

        let db = Db::open(&path).unwrap();
        let version: i64 = db
            .conn
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(version, 8);
        assert_eq!(db.stats().unwrap().segments, 1);
        assert_eq!(db.count_matches("stored").unwrap(), 0);
        assert_eq!(db.count_matches("pdf").unwrap(), 1);
        let text_version: i64 = db
            .conn
            .query_row(
                "SELECT extractor_version FROM files WHERE kind = 'text'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(text_version, TEXT_EXTRACTOR_VERSION);
        // The PDF text moved into a compressed blob and still decodes.
        let (codec, raw_bytes, data): (String, i64, Vec<u8>) = db
            .conn
            .query_row(
                "SELECT codec, raw_bytes, data FROM segment_blobs WHERE file_id = 2",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        let (start, len): (i64, i64) = db
            .conn
            .query_row(
                "SELECT text_start, text_len FROM segments WHERE file_id = 2",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(
            super::super::blob::decode_segment(&codec, raw_bytes, &data, start, len).unwrap(),
            "pdf needle"
        );

        drop(db);
        for suffix in ["", "wal", "shm"] {
            let file = if suffix.is_empty() {
                path.clone()
            } else {
                path.with_extension(format!("sqlite-{suffix}"))
            };
            let _ = std::fs::remove_file(file);
        }
    }

    #[test]
    fn migrates_v3_index_adding_location() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "findside-migrate-v3-{}-{nanos}.sqlite",
            std::process::id()
        ));

        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "PRAGMA user_version = 3;
                 CREATE TABLE folders (
                     id INTEGER PRIMARY KEY,
                     path TEXT NOT NULL UNIQUE,
                     added_at INTEGER NOT NULL,
                     last_indexed_at INTEGER
                 );
                 CREATE TABLE files (
                     id INTEGER PRIMARY KEY,
                     folder_id INTEGER NOT NULL REFERENCES folders(id),
                     path TEXT NOT NULL,
                     name TEXT NOT NULL,
                     kind TEXT NOT NULL,
                     size INTEGER NOT NULL,
                     mtime_ns INTEGER NOT NULL,
                     status TEXT NOT NULL,
                     skip_reason TEXT,
                     indexed_at INTEGER,
                     extractor_version INTEGER NOT NULL DEFAULT 0,
                     UNIQUE(folder_id, path)
                 );
                 CREATE TABLE segments (
                     id INTEGER PRIMARY KEY,
                     file_id INTEGER NOT NULL REFERENCES files(id),
                     seq INTEGER NOT NULL,
                     start REAL,
                     source TEXT NOT NULL DEFAULT '',
                     name TEXT NOT NULL,
                     text TEXT NOT NULL
                 );
                 INSERT INTO folders (id, path, added_at) VALUES (1, '/tmp/old', 0);
                 INSERT INTO files
                     (id, folder_id, path, name, kind, size, mtime_ns, status)
                 VALUES (1, 1, 'report.pdf', 'report.pdf', 'pdf', 10, 1, 'indexed');
                 INSERT INTO segments (file_id, seq, start, source, name, text)
                 VALUES (1, 0, NULL, '', 'report.pdf', 'migrated content');",
            )
            .unwrap();
        }

        let db = Db::open(&path).unwrap();
        let version: i64 = db
            .conn
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(version, 8);

        let has_source_location: i64 = db
            .conn
            .query_row(
                "SELECT count(*) FROM pragma_table_info('segments') WHERE name = 'source_location'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(has_source_location, 1);

        let source_location: String = db
            .conn
            .query_row("SELECT source_location FROM segments LIMIT 1", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(source_location, "");

        drop(db);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(path.with_extension("sqlite-wal"));
        let _ = std::fs::remove_file(path.with_extension("sqlite-shm"));
    }

    #[test]
    fn error_with_retained_keeps_searchable_output_and_reason() {
        let db = Db::open_in_memory().unwrap();
        let folder = db.upsert_folder("/tmp/example").unwrap();
        db.record_error_with_retained(
            folder,
            "mixed.pdf",
            Kind::Pdf,
            10,
            1,
            &[segment("native retained"), segment("OCR recovered")],
            Some("page 2: OCR failed; native + recovered output retained"),
        )
        .unwrap();

        assert_eq!(db.count_matches("retained").unwrap(), 1);
        assert_eq!(db.count_matches("recovered").unwrap(), 1);
        let (status, reason): (String, Option<String>) = db
            .conn
            .query_row(
                "SELECT status, skip_reason FROM files WHERE folder_id = ?1 AND path = ?2",
                params![folder, "mixed.pdf"],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(status, "error");
        assert!(reason.unwrap().contains("page 2: OCR failed"));
    }

    #[test]
    fn fts_tracks_segments_through_insert_and_delete() {
        let db = Db::open_in_memory().unwrap();
        let folder = db.upsert_folder("/tmp/example").unwrap();
        let file = index(&db, folder, "a.txt", "the zebracorn lives here");
        db.record_live_file(folder, "a.txt", "a.txt", 10, 1, "live zebracorn")
            .unwrap();

        assert_eq!(db.count_matches("zebracorn").unwrap(), 1);
        assert_eq!(count_live_matches(&db, "zebracorn"), 1);

        db.delete_file(file).unwrap();
        assert_eq!(db.count_matches("zebracorn").unwrap(), 0);
        assert_eq!(
            count_live_matches(&db, "zebracorn"),
            0,
            "deleting a file removes its plain-text postings too"
        );
        assert!(db.live_files(folder).unwrap().is_empty());
    }

    #[test]
    fn recorded_location_is_persisted_on_the_segment() {
        let db = Db::open_in_memory().unwrap();
        let folder = db.upsert_folder("/tmp/example").unwrap();
        db.record_indexed(
            folder,
            "a.pdf",
            Kind::Pdf,
            10,
            1,
            &[Segment {
                start: None,
                source: None,
                source_location: Some("page 3".to_string()),
                text: "the invoice total".to_string(),
            }],
        )
        .unwrap();

        let source_location: String = db
            .conn
            .query_row(
                "SELECT source_location FROM segments WHERE text_len IS NOT NULL",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(source_location, "page 3");
    }

    #[test]
    fn reindex_replaces_old_text() {
        let db = Db::open_in_memory().unwrap();
        let folder = db.upsert_folder("/tmp/example").unwrap();
        index(&db, folder, "a.txt", "alpha beta");
        index(&db, folder, "a.txt", "gamma delta");

        assert_eq!(db.count_matches("alpha").unwrap(), 0);
        assert_eq!(db.count_matches("gamma").unwrap(), 1);
    }

    #[test]
    fn skipped_file_drops_searchable_text() {
        let db = Db::open_in_memory().unwrap();
        let folder = db.upsert_folder("/tmp/example").unwrap();
        index(&db, folder, "a.txt", "searchable");

        db.record_status(
            folder,
            "a.txt",
            Kind::Text,
            10,
            2,
            Status::Skipped,
            Some("no extractable text"),
        )
        .unwrap();

        assert_eq!(db.count_matches("searchable").unwrap(), 0);
        assert_eq!(db.stats().unwrap().skipped, 1);
    }

    #[test]
    fn problems_list_errors_first_with_reasons() {
        let db = Db::open_in_memory().unwrap();
        let folder = db.upsert_folder("/tmp/example").unwrap();
        index(&db, folder, "good.txt", "fine");
        db.record_status(
            folder,
            "slow.mp4",
            Kind::Video,
            10,
            2,
            Status::Skipped,
            Some("speech unavailable"),
        )
        .unwrap();
        db.record_status(
            folder,
            "broken.pdf",
            Kind::Pdf,
            10,
            3,
            Status::Error,
            Some("could not parse"),
        )
        .unwrap();

        let problems = db.problems(10).unwrap();
        assert_eq!(problems.len(), 2);
        assert_eq!(problems[0].status, Status::Error);
        assert!(problems[0].path.ends_with("broken.pdf"));
        assert_eq!(problems[0].reason.as_deref(), Some("could not parse"));
        assert_eq!(problems[1].status, Status::Skipped);
        assert_eq!(db.problems(1).unwrap().len(), 1);
    }

    #[test]
    fn state_round_trips_and_deletion_is_scoped() {
        let db = Db::open_in_memory().unwrap();
        let folder = db.upsert_folder("/tmp/example").unwrap();
        db.record_indexed(folder, "a.txt", Kind::Text, 10, 123, &[segment("hello")])
            .unwrap();
        db.record_status(
            folder,
            "b.txt",
            Kind::Text,
            20,
            456,
            Status::Error,
            Some("boom"),
        )
        .unwrap();

        let state = db.file_state(folder, "a.txt").unwrap().unwrap();
        assert_eq!(state.size, 10);
        assert_eq!(state.mtime_ns, 123);
        assert_eq!(state.status, Status::Indexed);

        let files = db.folder_files(folder).unwrap();
        assert_eq!(files.len(), 2);
        assert_eq!(db.folders().unwrap().len(), 1);
        assert_eq!(db.stats().unwrap().files, 2);
        assert_eq!(db.stats().unwrap().errors, 1);
    }

    #[test]
    fn remove_folder_permanently_deletes_data_and_keeps_others() {
        let db = Db::open_in_memory().unwrap();
        let a = db.upsert_folder("/tmp/findside-a").unwrap();
        let b = db.upsert_folder("/tmp/findside-b").unwrap();
        index(&db, a, "a.txt", "apple alpha");
        index(&db, b, "b.txt", "banana beta");
        db.record_live_file(a, "a.txt", "a.txt", 10, 1, "apple alpha")
            .unwrap();
        db.record_live_file(b, "b.txt", "b.txt", 10, 1, "banana beta")
            .unwrap();
        db.record_status(b, "broken.pdf", Kind::Pdf, 10, 1, Status::Error, Some("x"))
            .unwrap();

        assert_eq!(db.count_matches("apple").unwrap(), 1);
        assert_eq!(db.stats().unwrap().folders, 2);

        let removed = db.remove_folder(Path::new("/tmp/findside-a")).unwrap();
        assert!(removed.removed);
        assert_eq!(removed.files, 1);
        assert!(removed.segments >= 1);

        assert_eq!(db.count_matches("apple").unwrap(), 0, "FTS row removed");
        assert_eq!(
            db.count_matches("banana").unwrap(),
            1,
            "other folder intact"
        );
        assert_eq!(count_live_matches(&db, "apple"), 0, "live posting removed");
        assert_eq!(count_live_matches(&db, "banana"), 1, "live posting intact");
        assert!(db.live_files(a).unwrap().is_empty());
        assert!(db.folder_files(a).unwrap().is_empty());
        assert_eq!(db.stats().unwrap().folders, 1);
        assert_eq!(db.folders().unwrap()[0].path, "/tmp/findside-b");
        // Problem rows inside removed folder are gone; others remain.
        assert_eq!(db.problems(10).unwrap().len(), 1);

        // Unknown folder is a no-op.
        let none = db.remove_folder(Path::new("/tmp/does-not-exist")).unwrap();
        assert!(!none.removed);
        assert_eq!(none.files, 0);
    }
}
