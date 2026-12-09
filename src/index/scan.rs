//! Directory walking for the indexer.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Instant, UNIX_EPOCH};

use walkdir::WalkDir;

use crate::extract::{self, Kind};

use super::Excludes;

pub struct Candidate {
    pub absolute: PathBuf,
    pub relative: PathBuf,
    pub kind: Kind,
    pub size: i64,
    pub mtime_ns: i64,
}

/// An iCloud file that exists only as a hidden `.<name>.icloud` stub.
///
/// The real file is not on disk until it is downloaded, so it is recorded as
/// skipped instead of being read or silently ignored.
pub struct Placeholder {
    pub relative: PathBuf,
    pub kind: Kind,
    pub size: i64,
    pub mtime_ns: i64,
}

pub struct Scan {
    pub files: Vec<Candidate>,
    pub placeholders: Vec<Placeholder>,
    pub errors: Vec<(PathBuf, String)>,
    /// Entries skipped by exclusion rules. A pruned directory counts as one.
    pub excluded: usize,
    /// A walk stopped by cancellation, time, or entry limits. Callers must not
    /// treat a truncated walk as a complete view of the folder.
    pub truncated: bool,
}

/// Optional guard for a bounded walk. A stopped guard prunes the walk and
/// marks the scan as truncated.
pub struct WalkControl<'a> {
    pub deadline: Option<Instant>,
    pub cancel: Option<&'a AtomicBool>,
    pub max_entries: Option<usize>,
}

impl WalkControl<'_> {
    fn stopped(&self) -> bool {
        self.cancel
            .is_some_and(|cancel| cancel.load(Ordering::Relaxed))
            || self
                .deadline
                .is_some_and(|deadline| Instant::now() >= deadline)
    }
}

/// Collect supported files under `root`, skipping hidden and excluded entries.
///
/// Hidden files and directories are excluded so metadata like `.git` and
/// `.DS_Store` do not dominate the index. Symlinks are not followed. iCloud
/// placeholders are the one exception: they are reported as skipped files so
/// the user can see why content is missing. Excluded directories are pruned
/// before walking inside them, so `node_modules` stays cheap to skip.
pub fn collect(root: &Path, excludes: &Excludes) -> Scan {
    collect_with(root, excludes, |_| true, None)
}

/// Collect only plain-text files. Used by live search, which never reads
/// stored text segments.
pub fn collect_text(root: &Path, excludes: &Excludes, control: Option<&WalkControl<'_>>) -> Scan {
    collect_with(root, excludes, |kind| kind == Kind::Text, control)
}

fn collect_with(
    root: &Path,
    excludes: &Excludes,
    keep: impl Fn(Kind) -> bool,
    control: Option<&WalkControl<'_>>,
) -> Scan {
    let mut files = Vec::new();
    let mut placeholders = Vec::new();
    let mut errors = Vec::new();
    let mut excluded = 0;
    let mut truncated = false;

    let walker = WalkDir::new(root)
        .follow_links(false)
        .into_iter()
        .filter_entry(|entry| {
            if control.is_some_and(WalkControl::stopped) {
                return false;
            }
            if entry.depth() == 0 {
                return true;
            }
            if is_office_temp_lock(entry.path()) {
                excluded += 1;
                return false;
            }
            let hidden = is_hidden(entry.path());
            if hidden && !is_icloud_placeholder(entry.path()) {
                return false;
            }
            let relative = entry.path().strip_prefix(root).unwrap_or(entry.path());
            if excludes.is_excluded(relative, entry.file_type().is_dir()) {
                excluded += 1;
                return false;
            }
            true
        });

    for (index, entry) in walker.enumerate() {
        if let Some(control) = control
            && (control.stopped() || control.max_entries.is_some_and(|max| index >= max))
        {
            truncated = true;
            break;
        }

        let entry = match entry {
            Ok(entry) => entry,
            Err(err) => {
                let path = err
                    .path()
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| root.to_path_buf());
                let message = err
                    .io_error()
                    .map(describe_io_error)
                    .unwrap_or_else(|| err.to_string());
                errors.push((path, message));
                continue;
            }
        };

        if !entry.file_type().is_file() {
            continue;
        }

        let path = entry.path();
        let kind = if is_icloud_placeholder(path) {
            let Some(kind) = placeholder_kind(path) else {
                continue;
            };
            if !keep(kind) {
                continue;
            }
            let (size, mtime_ns) = match file_info(&entry) {
                Ok(info) => info,
                Err(err) => {
                    errors.push((path.to_path_buf(), describe_io_error(&err)));
                    continue;
                }
            };
            placeholders.push(Placeholder {
                relative: path.strip_prefix(root).unwrap_or(path).to_path_buf(),
                kind,
                size,
                mtime_ns,
            });
            continue;
        } else {
            let Some(kind) = extract::classify(path) else {
                continue;
            };
            if !keep(kind) {
                continue;
            }
            kind
        };

        let (size, mtime_ns) = match file_info(&entry) {
            Ok(info) => info,
            Err(err) => {
                errors.push((path.to_path_buf(), describe_io_error(&err)));
                continue;
            }
        };

        files.push(Candidate {
            absolute: path.to_path_buf(),
            relative: path.strip_prefix(root).unwrap_or(path).to_path_buf(),
            kind,
            size,
            mtime_ns,
        });
    }

    if control.is_some_and(WalkControl::stopped) {
        truncated = true;
    }

    files.sort_by(|a, b| a.relative.cmp(&b.relative));
    placeholders.sort_by(|a, b| a.relative.cmp(&b.relative));
    Scan {
        files,
        placeholders,
        errors,
        excluded,
        truncated,
    }
}

fn file_info(entry: &walkdir::DirEntry) -> std::io::Result<(i64, i64)> {
    let metadata = entry.metadata()?;
    let mtime_ns = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_nanos().min(i64::MAX as u128) as i64)
        .unwrap_or(0);
    Ok((metadata.len().min(i64::MAX as u64) as i64, mtime_ns))
}

fn is_hidden(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.starts_with('.'))
}

/// Microsoft Office temporary owner-lock files (`~$Report.docx`,
/// `~$Report.xlsx`, …), which are never source documents.
fn is_office_temp_lock(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.starts_with("~$"))
}

fn is_icloud_placeholder(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.starts_with('.') && name.ends_with(".icloud") && name.len() > 8)
}

/// Map `.<name>.<ext>.icloud` back to the extension of `<name>.<ext>`.
fn placeholder_kind(path: &Path) -> Option<Kind> {
    let name = path.file_name()?.to_str()?;
    let original = name.strip_prefix('.')?.strip_suffix(".icloud")?;
    if original.is_empty() {
        return None;
    }
    extract::classify(Path::new(original))
}

/// Add an actionable hint to permission failures. The responsible process may
/// be Terminal or the app bundle, so the wording covers both.
pub(crate) fn describe_io_error(err: &std::io::Error) -> String {
    if err.kind() == std::io::ErrorKind::PermissionDenied {
        format!(
            "{err} (grant access in System Settings → Privacy & Security → \
             Files and Folders, or Full Access for protected folders)"
        )
    } else {
        err.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let nanos = std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0);
            let path = std::env::temp_dir()
                .join(format!("findside-scan-test-{}-{nanos}", std::process::id()));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn office_temporary_lock_files_are_skipped() {
        let temp = TempDir::new();
        let root = temp.0.join("documents");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("~$Report.docx"), "owner lock").unwrap();
        fs::write(root.join("~$Report.xlsx"), "owner lock").unwrap();
        fs::write(root.join("~$Report.pptx"), "owner lock").unwrap();
        fs::write(root.join("Report.docx"), "document").unwrap();

        let scan = collect(&root, &Excludes::load(&root, &[]).excludes);
        assert_eq!(scan.files.len(), 1);
        assert_eq!(scan.files[0].relative, Path::new("Report.docx"));
        assert!(scan.errors.is_empty());
    }

    #[test]
    fn hidden_entries_are_skipped_but_icloud_stubs_are_reported() {
        let temp = TempDir::new();
        let root = temp.0.join("documents");
        fs::create_dir_all(root.join(".git")).unwrap();
        fs::write(root.join(".git/config"), "ignored").unwrap();
        fs::write(root.join("visible.txt"), "hello").unwrap();
        fs::write(root.join(".hidden.txt"), "ignored").unwrap();
        fs::write(root.join(".report.pdf.icloud"), "stub").unwrap();
        fs::write(root.join("notes.xyz"), "unsupported").unwrap();

        let scan = collect(&root, &Excludes::load(&root, &[]).excludes);
        assert_eq!(scan.files.len(), 1);
        assert_eq!(scan.files[0].relative, Path::new("visible.txt"));
        assert_eq!(scan.placeholders.len(), 1);
        assert_eq!(scan.placeholders[0].kind, Kind::Pdf);
        assert_eq!(
            scan.placeholders[0].relative,
            Path::new(".report.pdf.icloud")
        );
        assert!(scan.errors.is_empty());
    }

    #[test]
    fn exclusions_prune_project_directories_and_ignore_files() {
        let temp = TempDir::new();
        let root = temp.0.join("project");
        for dir in [
            "node_modules/pkg",
            "target/debug",
            "dist",
            "DerivedData",
            ".build",
        ] {
            fs::create_dir_all(root.join(dir)).unwrap();
            fs::write(root.join(dir).join("artifact.txt"), "ignored").unwrap();
        }
        fs::create_dir_all(root.join("private")).unwrap();
        fs::write(root.join("private/secret.txt"), "ignored").unwrap();
        fs::write(root.join("keep.txt"), "hello").unwrap();
        fs::write(root.join("notes.tmp"), "ignored").unwrap();
        fs::write(root.join(".findsideignore"), "*.tmp\nprivate/\n").unwrap();

        let scan = collect(&root, &Excludes::load(&root, &[]).excludes);

        assert_eq!(scan.files.len(), 1);
        assert_eq!(scan.files[0].relative, Path::new("keep.txt"));
        assert!(scan.errors.is_empty());
        assert!(
            scan.excluded >= 6,
            "pruned directories and files are counted: {}",
            scan.excluded
        );
    }

    #[test]
    fn permission_errors_explain_where_to_grant_access() {
        let err = std::io::Error::new(std::io::ErrorKind::PermissionDenied, "denied");
        let message = describe_io_error(&err);
        assert!(message.contains("denied"));
        assert!(message.contains("System Settings"));
    }
}
