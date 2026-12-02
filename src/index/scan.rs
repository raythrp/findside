//! Directory walking for the indexer.

use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use walkdir::WalkDir;

use crate::extract::{self, Kind};

pub struct Candidate {
    pub absolute: PathBuf,
    pub relative: PathBuf,
    pub kind: Kind,
    pub size: i64,
    pub mtime_ns: i64,
}

pub struct Scan {
    pub files: Vec<Candidate>,
    pub errors: Vec<(PathBuf, String)>,
}

/// Collect supported files under `root`, skipping hidden entries.
///
/// Hidden files and directories are excluded so metadata like `.git` and
/// `.DS_Store` do not dominate the index. Symlinks are not followed.
pub fn collect(root: &Path) -> Scan {
    let mut files = Vec::new();
    let mut errors = Vec::new();

    let walker = WalkDir::new(root)
        .follow_links(false)
        .into_iter()
        .filter_entry(|entry| entry.depth() == 0 || !is_hidden(entry.path()));

    for entry in walker {
        let entry = match entry {
            Ok(entry) => entry,
            Err(err) => {
                let path = err
                    .path()
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| root.to_path_buf());
                errors.push((path, err.to_string()));
                continue;
            }
        };

        if !entry.file_type().is_file() {
            continue;
        }

        let path = entry.path();
        let Some(kind) = extract::classify(path) else {
            continue;
        };

        let metadata = match entry.metadata() {
            Ok(metadata) => metadata,
            Err(err) => {
                errors.push((path.to_path_buf(), err.to_string()));
                continue;
            }
        };

        let mtime_ns = metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map(|duration| duration.as_nanos().min(i64::MAX as u128) as i64)
            .unwrap_or(0);

        files.push(Candidate {
            absolute: path.to_path_buf(),
            relative: path.strip_prefix(root).unwrap_or(path).to_path_buf(),
            kind,
            size: metadata.len().min(i64::MAX as u64) as i64,
            mtime_ns,
        });
    }

    files.sort_by(|a, b| a.relative.cmp(&b.relative));
    Scan { files, errors }
}

fn is_hidden(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.starts_with('.'))
}
