//! Indexing orchestration: walk a folder, extract each file, write the index.

pub(crate) mod blob;
pub mod db;
mod ignore;
pub(crate) mod scan;
pub mod watch;

pub use ignore::{DEFAULT_PATTERNS, Excludes};

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};

use crate::extract::Kind;
use crate::macos;
use crate::pipeline;

pub use db::{Db, Status};

const ICLOUD_REASON: &str =
    "iCloud file is not downloaded; download it in Finder to index its contents";

/// `~/Library/Application Support/Findside/index.sqlite`.
pub fn default_db_path() -> Result<PathBuf> {
    let base = dirs::data_dir().context("could not locate Application Support")?;
    Ok(base.join("Findside").join("index.sqlite"))
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ProblemFilter {
    /// Normal pass: process every discovered file.
    #[default]
    None,
    /// Retry every row currently skipped or in error.
    All,
    /// Retry only rows whose extraction failed.
    Errors,
    /// Retry only rows that were skipped (iCloud, Speech, no text, permissions).
    Skipped,
}

#[derive(Clone)]
pub struct Options {
    pub folder: PathBuf,
    pub allow_network: bool,
    pub force: bool,
    pub video_frames: bool,
    pub video_frame_interval: f64,
    pub max_video_frames: usize,
    /// Don't re-process files currently listed as problems (skipped/error).
    pub skip_problems: bool,
    /// App-level exclusion globs, applied before `.findsideignore`.
    pub exclude_patterns: Vec<String>,
    /// Explicit retry mode. Overrides `skip_problems`; never used by the
    /// automatic/background reindex.
    pub only_problems: ProblemFilter,
}

#[derive(Default)]
pub struct Summary {
    pub discovered: usize,
    pub indexed: usize,
    pub unchanged: usize,
    pub skipped: usize,
    pub placeholders: usize,
    pub errors: usize,
    pub removed: usize,
    pub segments: usize,
    pub chars: usize,
    /// Paths skipped by the exclusion rules (directories count as one).
    pub excluded: usize,
    pub duration: Duration,
    pub cancelled: bool,
}

pub enum Progress {
    Discovered {
        total: usize,
    },
    File {
        done: usize,
        total: usize,
        path: String,
        kind: Kind,
    },
    Detail {
        done: usize,
        total: usize,
        path: String,
        unit: &'static str,
    },
    Error {
        path: String,
        message: String,
    },
    Removed {
        path: String,
    },
}

pub const DEFAULT_FRAME_INTERVAL: f64 = 2.0;
pub const DEFAULT_MAX_VIDEO_FRAMES: usize = 600;

#[derive(Default, Debug)]
pub struct KindCounts {
    pub text: usize,
    pub pdf: usize,
    pub word: usize,
    pub sheet: usize,
    pub slides: usize,
    pub image: usize,
    pub audio: usize,
    pub video: usize,
}

#[derive(Default, Debug)]
pub struct Estimate {
    pub folders: usize,
    pub files: usize,
    pub bytes: i64,
    pub kinds: KindCounts,
    pub media_seconds: f64,
    pub audio_tracks: usize,
    pub frames_to_ocr: usize,
    pub skipped_problems: usize,
    pub estimated_segments: usize,
    pub estimated_seconds_min: u64,
    pub estimated_seconds_max: u64,
    pub confidence: &'static str,
}

/// Pre-scan selected folders and estimate indexing time without extracting content.
pub fn estimate(folders: &[PathBuf], exclude_patterns: &[String]) -> Result<Estimate> {
    let mut out = Estimate {
        folders: folders.len(),
        ..Default::default()
    };
    let mut audio_seconds = 0.0;
    let mut video_seconds = 0.0;

    for folder in folders {
        let root = std::fs::canonicalize(folder).unwrap_or_else(|_| folder.clone());
        let loaded = Excludes::load(&root, exclude_patterns);
        let scan = scan::collect(&root, &loaded.excludes);

        out.skipped_problems += scan.errors.len() + scan.placeholders.len();

        for file in scan.files {
            out.files += 1;
            out.bytes += file.size.max(0);
            match file.kind {
                Kind::Text => out.kinds.text += 1,
                Kind::Pdf => out.kinds.pdf += 1,
                Kind::WordProcessing => out.kinds.word += 1,
                Kind::Spreadsheet => out.kinds.sheet += 1,
                Kind::Presentation => out.kinds.slides += 1,
                Kind::Image => out.kinds.image += 1,
                Kind::Audio => out.kinds.audio += 1,
                Kind::Video => out.kinds.video += 1,
            }

            if file.kind == Kind::Audio || file.kind == Kind::Video {
                let duration = media_duration(&file.absolute).unwrap_or(0.0);
                out.media_seconds += duration;
                if file.kind == Kind::Audio {
                    audio_seconds += duration;
                    out.estimated_segments += duration.ceil() as usize / 8 + 1;
                } else {
                    video_seconds += duration;
                    let frames = (duration / DEFAULT_FRAME_INTERVAL).ceil() as usize;
                    out.frames_to_ocr += frames.min(DEFAULT_MAX_VIDEO_FRAMES);
                    out.estimated_segments +=
                        frames.min(DEFAULT_MAX_VIDEO_FRAMES) + duration.ceil() as usize / 8;
                    if macos::media::has_audio_track(&file.absolute).unwrap_or(false) {
                        out.audio_tracks += 1;
                        out.estimated_segments += duration.ceil() as usize / 8;
                    }
                }
            } else {
                out.estimated_segments += 1;
            }
        }
    }

    // Empirical ranges. Speech + OCR dominate; no guarantee.
    let media = audio_seconds * 0.10 + video_seconds * 0.35;
    let frames = out.frames_to_ocr as f64 * 0.08;
    let docs = out.files as f64 * 0.02 + (out.bytes as f64 / 1_000_000.0) * 0.05;
    let seconds = media + frames + docs + out.kinds.image as f64 * 0.15;

    out.estimated_seconds_min = seconds.floor().max(1.0) as u64;
    out.estimated_seconds_max = (seconds * 3.0 + 5.0).ceil() as u64;
    out.confidence = if out.skipped_problems == 0 {
        "medium"
    } else {
        "low"
    };
    Ok(out)
}

fn media_duration(path: &std::path::Path) -> Option<f64> {
    let url = macos::media::file_url(path).ok()?;
    // SAFETY: URL points at an existing media file.
    let asset = unsafe { objc2_av_foundation::AVURLAsset::assetWithURL(&url) };
    macos::media::load_duration(&asset).ok()
}

pub fn run(db: &Db, options: &Options, progress: &mut dyn FnMut(Progress)) -> Result<Summary> {
    run_with_cancel(db, options, progress, None)
}

/// `cancel`, when set, stops before the next file and disables pruning.
pub fn run_with_cancel(
    db: &Db,
    options: &Options,
    progress: &mut dyn FnMut(Progress),
    cancel: Option<&std::sync::atomic::AtomicBool>,
) -> Result<Summary> {
    let started = Instant::now();
    let extract_options = pipeline::Options {
        allow_network: options.allow_network,
        video_frames: options.video_frames,
        video_frame_interval: options.video_frame_interval,
        max_video_frames: options.max_video_frames,
    };

    let folder = std::fs::canonicalize(&options.folder).map_err(|err| {
        anyhow::anyhow!(
            "cannot open folder {}: {}",
            options.folder.display(),
            scan::describe_io_error(&err)
        )
    })?;
    if !folder.is_dir() {
        bail!("not a folder: {}", folder.display());
    }
    let folder_path = folder
        .to_str()
        .context("folder path is not valid UTF-8")?
        .to_string();

    let folder_id = db.upsert_folder(&folder_path)?;
    db.set_folder_excludes(folder_id, &options.exclude_patterns)?;
    let loaded = Excludes::load(&folder, &options.exclude_patterns);
    let mut scan = scan::collect(&folder, &loaded.excludes);
    if let Some((path, message)) = loaded.error {
        // Surface an unreadable ignore file, and let the clean-walk guard
        // below disable pruning so a partial walk cannot look like deletion.
        scan.errors.push((path, message));
    }

    // An explicit retry pass only looks at rows already recorded as problems.
    // Unknown files, healthy rows, and pruning are deliberately left alone so
    // a retry cannot delete or reindex the rest of the folder.
    let retrying = options.only_problems != ProblemFilter::None;
    let problem_paths: Option<HashSet<String>> = if retrying {
        Some(
            db.problem_paths(folder_id, options.only_problems)?
                .into_iter()
                .collect(),
        )
    } else {
        None
    };

    for (path, message) in &scan.errors {
        progress(Progress::Error {
            path: path.display().to_string(),
            message: message.clone(),
        });
    }
    let candidates: Vec<&scan::Candidate> = match &problem_paths {
        Some(paths) => scan
            .files
            .iter()
            .filter(|file| paths.contains(file.relative.to_string_lossy().as_ref()))
            .collect(),
        None => scan.files.iter().collect(),
    };
    let total = candidates.len();
    progress(Progress::Discovered { total });

    let mut seen = HashSet::with_capacity(total);
    let mut summary = Summary {
        errors: if retrying { 0 } else { scan.errors.len() },
        excluded: scan.excluded,
        ..Summary::default()
    };

    // An evicted iCloud file is a hidden stub. Record it as skipped so it
    // shows up in `status --problems` instead of vanishing from the index.
    for placeholder in &scan.placeholders {
        let relative = placeholder.relative.to_string_lossy().into_owned();
        if let Some(paths) = &problem_paths
            && !paths.contains(&relative)
        {
            continue;
        }
        seen.insert(relative.clone());
        db.record_status(
            folder_id,
            &relative,
            placeholder.kind,
            placeholder.size,
            placeholder.mtime_ns,
            Status::Skipped,
            Some(ICLOUD_REASON),
        )?;
        summary.skipped += 1;
        summary.placeholders += 1;
    }

    // Check Speech once per run instead of once per media file. A denied
    // permission or missing locale then skips media with one clear reason.
    let mut media = MediaState::default();

    for (index, file) in candidates.iter().enumerate() {
        if cancel.is_some_and(|c| c.load(std::sync::atomic::Ordering::Relaxed)) {
            summary.cancelled = true;
            break;
        }
        let relative = file.relative.to_string_lossy().into_owned();
        seen.insert(relative.clone());
        summary.discovered += 1;
        progress(Progress::File {
            done: index + 1,
            total,
            path: relative.clone(),
            kind: file.kind,
        });

        if !process_candidate(
            db,
            folder_id,
            file,
            options,
            &extract_options,
            &mut media,
            progress,
            cancel,
            retrying,
            &mut summary,
        )? {
            break;
        }
    }

    // Only prune when the walk completed cleanly: an unreadable directory must
    // not look like a mass deletion. A retry pass sees only problem rows, so it
    // must never prune healthy files it intentionally did not visit.
    if !retrying && scan.errors.is_empty() && !summary.cancelled {
        for (path, id) in db.folder_files(folder_id)? {
            if !seen.contains(&path) {
                db.delete_file(id)?;
                summary.removed += 1;
                progress(Progress::Removed { path });
            }
        }
        for (path, id) in db.live_files(folder_id)? {
            if !seen.contains(&path) {
                db.delete_live_file(id)?;
            }
        }
    }

    // A retry is not a full folder pass; keep the previous last-indexed time.
    if !retrying && !summary.cancelled {
        db.mark_folder_indexed(folder_id, now())?;
    }
    summary.duration = started.elapsed();
    Ok(summary)
}

/// Incrementally reconcile a set of changed or deleted paths. Directory
/// events are handled by the caller with a full pass, because a removed
/// directory does not report each contained file.
pub fn run_paths(
    db: &Db,
    options: &Options,
    paths: &[PathBuf],
    progress: &mut dyn FnMut(Progress),
    cancel: Option<&std::sync::atomic::AtomicBool>,
) -> Result<Summary> {
    let started = Instant::now();
    let extract_options = pipeline::Options {
        allow_network: options.allow_network,
        video_frames: options.video_frames,
        video_frame_interval: options.video_frame_interval,
        max_video_frames: options.max_video_frames,
    };

    let folder = std::fs::canonicalize(&options.folder).map_err(|err| {
        anyhow::anyhow!(
            "cannot open folder {}: {}",
            options.folder.display(),
            scan::describe_io_error(&err)
        )
    })?;
    let folder_path = folder
        .to_str()
        .context("folder path is not valid UTF-8")?
        .to_string();
    let folder_id = db.upsert_folder(&folder_path)?;
    db.set_folder_excludes(folder_id, &options.exclude_patterns)?;
    let loaded = Excludes::load(&folder, &options.exclude_patterns);

    let mut candidates = Vec::new();
    let mut removed = Vec::new();
    let mut seen_relative = HashSet::new();
    for path in paths {
        let absolute = if path.is_absolute() {
            path.clone()
        } else {
            folder.join(path)
        };
        let Ok(relative) = absolute.strip_prefix(&folder) else {
            continue;
        };
        if relative.as_os_str().is_empty() || !seen_relative.insert(relative.to_path_buf()) {
            continue;
        }
        if relative.components().any(|component| {
            component
                .as_os_str()
                .to_str()
                .is_none_or(|name| name.starts_with('.'))
        }) {
            continue;
        }
        if relative
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with("~$"))
        {
            continue;
        }
        if loaded.excludes.is_excluded(relative, false) {
            continue;
        }

        match std::fs::metadata(&absolute) {
            Ok(metadata) if metadata.is_dir() => continue,
            Ok(metadata) => {
                let Some(kind) = crate::extract::classify(&absolute) else {
                    continue;
                };
                let mtime_ns = metadata
                    .modified()
                    .ok()
                    .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                    .map(|duration| duration.as_nanos().min(i64::MAX as u128) as i64)
                    .unwrap_or(0);
                candidates.push(scan::Candidate {
                    absolute: absolute.clone(),
                    relative: relative.to_path_buf(),
                    kind,
                    size: metadata.len().min(i64::MAX as u64) as i64,
                    mtime_ns,
                });
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                removed.push(relative.to_path_buf());
            }
            Err(_) => continue,
        }
    }

    candidates.sort_by(|a, b| a.relative.cmp(&b.relative));
    if !removed.is_empty() {
        let existing = db.folder_files(folder_id)?;
        for relative in &removed {
            let path = relative.to_string_lossy();
            if let Some((_, id)) = existing.iter().find(|(known, _)| known == path.as_ref()) {
                db.delete_file(*id)?;
            }
            db.delete_live_path(folder_id, path.as_ref())?;
        }
    }

    progress(Progress::Discovered {
        total: candidates.len(),
    });
    let mut summary = Summary {
        discovered: candidates.len(),
        removed: removed.len(),
        ..Summary::default()
    };
    let mut media = MediaState::default();
    for (index, file) in candidates.iter().enumerate() {
        if cancel.is_some_and(|c| c.load(std::sync::atomic::Ordering::Relaxed)) {
            summary.cancelled = true;
            break;
        }
        progress(Progress::File {
            done: index + 1,
            total: candidates.len(),
            path: file.relative.to_string_lossy().into_owned(),
            kind: file.kind,
        });
        if !process_candidate(
            db,
            folder_id,
            file,
            options,
            &extract_options,
            &mut media,
            progress,
            cancel,
            false,
            &mut summary,
        )? {
            break;
        }
    }

    if !summary.cancelled {
        db.mark_folder_indexed(folder_id, now())?;
    }
    summary.duration = started.elapsed();
    Ok(summary)
}

#[derive(Default)]
struct MediaState {
    checked: bool,
    reason: Option<String>,
}

/// Index or re-record one candidate file. Returns `false` when cancellation
/// arrived during extraction; callers then stop the pass without pruning.
#[allow(clippy::too_many_arguments)]
fn process_candidate(
    db: &Db,
    folder_id: i64,
    file: &scan::Candidate,
    options: &Options,
    extract_options: &pipeline::Options,
    media: &mut MediaState,
    progress: &mut dyn FnMut(Progress),
    cancel: Option<&std::sync::atomic::AtomicBool>,
    retrying: bool,
    summary: &mut Summary,
) -> Result<bool> {
    let relative = file.relative.to_string_lossy().into_owned();
    let state = db.file_state(folder_id, &relative)?;

    // When requested, leave files that are already listed as problems
    // (skipped/error) untouched instead of re-processing them. An explicit
    // retry is the one path that opts back in.
    if file.kind != Kind::Text
        && !retrying
        && options.skip_problems
        && state
            .as_ref()
            .is_some_and(|state| state.status != Status::Indexed)
    {
        summary.skipped += 1;
        return Ok(true);
    }

    let unchanged = !options.force
        && state.as_ref().is_some_and(|state| {
            state.status == Status::Indexed
                && state.size == file.size
                && state.mtime_ns == file.mtime_ns
                && state.extractor_version == db::extractor_version(file.kind)
        });

    if file.kind != Kind::Text && unchanged {
        summary.unchanged += 1;
        return Ok(true);
    }

    // Plain text is read live at search time. Indexing only records the
    // metadata needed for folder counts and freshness checks. The token index
    // is rebuilt when its size or mtime is stale, so an upgrade backfills it
    // without touching unchanged media.
    if file.kind == Kind::Text {
        if unchanged && db.live_file_current(folder_id, &relative, file.size, file.mtime_ns)? {
            summary.unchanged += 1;
            return Ok(true);
        }
        if unchanged {
            summary.unchanged += 1;
        } else if file.size == 0 {
            db.record_status(
                folder_id,
                &relative,
                file.kind,
                file.size,
                file.mtime_ns,
                Status::Skipped,
                Some("no extractable text"),
            )?;
            summary.skipped += 1;
        } else {
            db.record_indexed(
                folder_id,
                &relative,
                file.kind,
                file.size,
                file.mtime_ns,
                &[],
            )?;
            summary.indexed += 1;
        }
        // Build the optional token index used when a corpus is too large to
        // walk on every query. No text is stored, only FTS postings.
        let text = std::fs::read(&file.absolute)
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
            .unwrap_or_default();
        let name = file
            .relative
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(&relative);
        db.record_live_file(folder_id, &relative, name, file.size, file.mtime_ns, &text)?;
        return Ok(true);
    }

    if matches!(file.kind, Kind::Audio) {
        if !media.checked {
            media.checked = true;
            if let Err(err) = macos::audio::check_available(options.allow_network) {
                media.reason = Some(format!("{err:#}"));
            }
        }
        if let Some(reason) = &media.reason {
            db.record_status(
                folder_id,
                &relative,
                file.kind,
                file.size,
                file.mtime_ns,
                Status::Skipped,
                Some(reason),
            )?;
            summary.skipped += 1;
            return Ok(true);
        }
    }

    let cancelled_before_extraction =
        cancel.is_some_and(|c| c.load(std::sync::atomic::Ordering::Relaxed));
    let extraction_result = {
        let mut subprogress = |done: usize, total: usize| {
            progress(Progress::Detail {
                done,
                total,
                path: relative.clone(),
                unit: "embedded image",
            });
        };
        pipeline::extract_with_progress(
            &file.absolute,
            file.kind,
            extract_options,
            Some(&mut subprogress),
        )
    };
    // Slower extraction (especially DOCX) can occupy native OCR and image
    // rendering for a while. Discard output if cancellation arrived during
    // extraction.
    if !cancelled_before_extraction
        && cancel.is_some_and(|c| c.load(std::sync::atomic::Ordering::Relaxed))
    {
        summary.cancelled = true;
        return Ok(false);
    }

    match extraction_result {
        Ok(extraction) if extraction.partial_reason.is_some() => {
            let message = extraction.partial_reason.clone().unwrap_or_default();
            summary.segments += extraction.segments.len();
            summary.chars += extraction.char_count();
            progress(Progress::Error {
                path: relative.clone(),
                message: message.clone(),
            });
            db.record_error_with_retained(
                folder_id,
                &relative,
                file.kind,
                file.size,
                file.mtime_ns,
                &extraction.segments,
                Some(&message),
            )?;
            summary.errors += 1;
        }
        Ok(extraction) if !extraction.is_empty() => {
            summary.segments += extraction.segments.len();
            summary.chars += extraction.char_count();
            db.record_indexed(
                folder_id,
                &relative,
                file.kind,
                file.size,
                file.mtime_ns,
                &extraction.segments,
            )?;
            summary.indexed += 1;
        }
        Ok(_) => {
            db.record_status(
                folder_id,
                &relative,
                file.kind,
                file.size,
                file.mtime_ns,
                Status::Skipped,
                Some("no extractable text"),
            )?;
            summary.skipped += 1;
        }
        Err(err) => {
            let message = format!("{err:#}");
            progress(Progress::Error {
                path: relative.clone(),
                message: message.clone(),
            });
            db.record_status(
                folder_id,
                &relative,
                file.kind,
                file.size,
                file.mtime_ns,
                Status::Error,
                Some(&message),
            )?;
            summary.errors += 1;
        }
    }
    Ok(true)
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// A unique directory under the system temp root, removed on drop.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0);
            let serial = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "findside-index-test-{}-{nanos}-{serial}",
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

    #[test]
    fn run_indexes_resumes_and_prunes() {
        let temp = TempDir::new();
        let folder = temp.0.join("documents");
        fs::create_dir_all(folder.join("nested")).unwrap();
        fs::write(folder.join("a.txt"), "alpha").unwrap();
        fs::write(folder.join("nested/b.md"), "beta").unwrap();
        fs::write(folder.join(".hidden.txt"), "hidden").unwrap();
        fs::write(folder.join("notes.xyz"), "unsupported").unwrap();

        let db = Db::open_in_memory().unwrap();
        let options = Options {
            folder: folder.clone(),
            allow_network: false,
            force: false,
            video_frames: true,
            video_frame_interval: 2.0,
            max_video_frames: 600,
            skip_problems: false,
            exclude_patterns: Vec::new(),
            only_problems: ProblemFilter::None,
        };
        let mut ignore = |_: Progress| {};

        let first = run(&db, &options, &mut ignore).unwrap();
        assert_eq!(first.discovered, 2, "hidden and unsupported are skipped");
        assert_eq!(first.indexed, 2);
        assert_eq!(first.errors, 0);
        assert_eq!(db.stats().unwrap().indexed, 2);
        assert_eq!(
            db.stats().unwrap().segments,
            0,
            "plain text is searched live, not stored"
        );
        let (live_files, live_bytes) = db.live_stats().unwrap();
        assert_eq!(live_files, 2, "persistent text token index is populated");
        assert!(live_bytes > 0);

        let second = run(&db, &options, &mut ignore).unwrap();
        assert_eq!(second.indexed, 0);
        assert_eq!(second.unchanged, 2);

        fs::remove_file(folder.join("a.txt")).unwrap();
        let third = run(&db, &options, &mut ignore).unwrap();
        assert_eq!(third.removed, 1);
        assert_eq!(db.stats().unwrap().files, 1);
        assert_eq!(db.live_stats().unwrap().0, 1, "live token row pruned");

        // The same reconciliation a filesystem watcher would trigger: a new
        // file appears after the last pass and is picked up incrementally.
        fs::write(folder.join("new.txt"), "gamma").unwrap();
        let fourth = run(&db, &options, &mut ignore).unwrap();
        assert_eq!(fourth.indexed, 1);
        assert_eq!(fourth.unchanged, 1);
        assert_eq!(db.stats().unwrap().files, 2);
        assert_eq!(db.live_stats().unwrap().0, 2);
    }

    #[test]
    fn exclusions_prune_previously_indexed_rows() {
        let temp = TempDir::new();
        let folder = temp.0.join("documents");
        fs::create_dir_all(folder.join("logs")).unwrap();
        fs::write(folder.join("keep.txt"), "alpha").unwrap();
        fs::write(folder.join("old.log"), "beta").unwrap();
        fs::write(folder.join("logs/nested.log"), "gamma").unwrap();

        let db = Db::open_in_memory().unwrap();
        let base = Options {
            folder: folder.clone(),
            allow_network: false,
            force: false,
            video_frames: true,
            video_frame_interval: 2.0,
            max_video_frames: 600,
            skip_problems: false,
            exclude_patterns: Vec::new(),
            only_problems: ProblemFilter::None,
        };
        let mut ignore = |_: Progress| {};

        let first = run(&db, &base, &mut ignore).unwrap();
        assert_eq!(first.indexed, 3);

        // A per-folder ignore file applies on the next pass. Excluded rows are
        // no longer discovered, so the clean-walk prune removes them.
        fs::write(folder.join(".findsideignore"), "*.log\n").unwrap();
        let second = run(&db, &base, &mut ignore).unwrap();
        assert_eq!(second.indexed, 0);
        assert_eq!(second.unchanged, 1);
        assert_eq!(second.removed, 2);
        assert!(second.excluded >= 2, "excluded: {}", second.excluded);
        assert_eq!(db.stats().unwrap().files, 1);

        // App-level patterns behave the same as ignore-file rules.
        fs::write(folder.join("draft.tmp"), "delta").unwrap();
        let with_app = Options {
            exclude_patterns: vec!["*.tmp".to_string()],
            ..base
        };
        let third = run(&db, &with_app, &mut ignore).unwrap();
        assert_eq!(third.indexed, 0);
        assert!(third.excluded >= 1);
        assert_eq!(db.stats().unwrap().files, 1);
    }

    #[test]
    fn run_records_icloud_stubs_as_skipped() {
        let temp = TempDir::new();
        let folder = temp.0.join("documents");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("downloaded.txt"), "alpha").unwrap();
        fs::write(folder.join(".evicted.pdf.icloud"), "stub").unwrap();

        let db = Db::open_in_memory().unwrap();
        let options = Options {
            folder: folder.clone(),
            allow_network: false,
            force: false,
            video_frames: true,
            video_frame_interval: 2.0,
            max_video_frames: 600,
            skip_problems: false,
            exclude_patterns: Vec::new(),
            only_problems: ProblemFilter::None,
        };
        let mut ignore = |_: Progress| {};

        let summary = run(&db, &options, &mut ignore).unwrap();
        assert_eq!(summary.indexed, 1);
        assert_eq!(summary.skipped, 1);
        assert_eq!(summary.placeholders, 1);

        let problems = db.problems(10).unwrap();
        assert_eq!(problems.len(), 1);
        assert!(problems[0].path.ends_with(".evicted.pdf.icloud"));
        assert!(
            problems[0]
                .reason
                .as_deref()
                .unwrap()
                .contains("not downloaded")
        );

        // A clean walk keeps the stub row instead of pruning it as missing.
        let second = run(&db, &options, &mut ignore).unwrap();
        assert_eq!(second.removed, 0);
        assert_eq!(db.stats().unwrap().skipped, 1);
    }

    #[test]
    fn cancel_stops_after_a_committed_file_and_resume_finishes() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};

        let temp = TempDir::new();
        let folder = temp.0.join("documents");
        fs::create_dir_all(&folder).unwrap();
        for i in 0..6 {
            fs::write(folder.join(format!("{i}.txt")), format!("alpha {i}")).unwrap();
        }

        let db = Db::open_in_memory().unwrap();
        let options = Options {
            folder: folder.clone(),
            allow_network: false,
            force: false,
            video_frames: true,
            video_frame_interval: 2.0,
            max_video_frames: 600,
            skip_problems: false,
            exclude_patterns: Vec::new(),
            only_problems: ProblemFilter::None,
        };

        // Cancel as soon as the third file has been reported. Committed files
        // remain; the loop stops before extracting the next one.
        let cancel = Arc::new(AtomicBool::new(false));
        let trigger = cancel.clone();
        let mut progress = |event: Progress| {
            if let Progress::File { done, .. } = event
                && done >= 3
            {
                trigger.store(true, Ordering::Relaxed);
            }
        };
        let first = run_with_cancel(&db, &options, &mut progress, Some(&cancel)).unwrap();
        assert!(first.cancelled, "run stopped at the cancel flag");
        assert_eq!(first.indexed, 3);
        assert_eq!(db.stats().unwrap().indexed, 3);

        // Resume incrementally: the three committed files are unchanged and
        // the remaining three are extracted.
        let mut ignore = |_: Progress| {};
        let second = run(&db, &options, &mut ignore).unwrap();
        assert!(!second.cancelled);
        assert_eq!(second.indexed, 3);
        assert_eq!(second.unchanged, 3);
        assert_eq!(db.stats().unwrap().indexed, 6);
    }

    #[test]
    fn skip_problems_leaves_listed_problems_untouched() {
        let temp = TempDir::new();
        let folder = temp.0.join("documents");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("ok.txt"), "alpha").unwrap();
        fs::write(folder.join("broken.pdf"), "beta").unwrap();

        let db = Db::open_in_memory().unwrap();
        // `index::run` canonicalizes the folder; use the same id.
        let canonical = fs::canonicalize(&folder).unwrap();
        let folder_id = db.upsert_folder(canonical.to_str().unwrap()).unwrap();
        let base = Options {
            folder: folder.clone(),
            allow_network: false,
            force: false,
            video_frames: true,
            video_frame_interval: 2.0,
            max_video_frames: 600,
            skip_problems: false,
            exclude_patterns: Vec::new(),
            only_problems: ProblemFilter::None,
        };
        let mut ignore = |_: Progress| {};

        // Index everything, then mark one file as a problem.
        run(&db, &base, &mut ignore).unwrap();
        db.record_status(
            folder_id,
            "broken.pdf",
            Kind::Pdf,
            4,
            1,
            Status::Error,
            Some("boom"),
        )
        .unwrap();

        // Make the problem file look changed; it still must not be re-indexed.
        fs::write(folder.join("broken.pdf"), "gamma").unwrap();

        let options = Options {
            skip_problems: true,
            ..base
        };
        let summary = run(&db, &options, &mut ignore).unwrap();

        assert_eq!(summary.indexed, 0, "problem files are not re-indexed");
        assert_eq!(summary.unchanged, 1, "clean files are still unchanged");
        assert_eq!(summary.skipped, 1, "problem file counted, not re-extracted");

        // The problem is preserved, not silently cleared.
        let problems = db.problems(10).unwrap();
        assert_eq!(problems.len(), 1);
        assert!(problems[0].path.ends_with("broken.pdf"));
        assert_eq!(problems[0].status, Status::Error);
    }

    #[test]
    fn retry_filters_visit_only_the_requested_problems() {
        let temp = TempDir::new();
        let folder = temp.0.join("documents");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("ok.txt"), "alpha").unwrap();
        fs::write(folder.join("broken.txt"), "beta").unwrap();
        fs::write(folder.join("skipped.txt"), "gamma").unwrap();

        let db = Db::open_in_memory().unwrap();
        let canonical = fs::canonicalize(&folder).unwrap();
        let folder_id = db.upsert_folder(canonical.to_str().unwrap()).unwrap();
        let base = Options {
            folder: folder.clone(),
            allow_network: false,
            force: false,
            video_frames: true,
            video_frame_interval: 2.0,
            max_video_frames: 600,
            skip_problems: false,
            exclude_patterns: Vec::new(),
            only_problems: ProblemFilter::None,
        };
        let mut ignore = |_: Progress| {};
        run(&db, &base, &mut ignore).unwrap();

        db.record_status(
            folder_id,
            "broken.txt",
            Kind::Text,
            4,
            1,
            Status::Error,
            Some("boom"),
        )
        .unwrap();
        db.record_status(
            folder_id,
            "skipped.txt",
            Kind::Text,
            5,
            1,
            Status::Skipped,
            Some("no extractable text"),
        )
        .unwrap();

        // A file that was never indexed is not a problem, so a retry must not
        // discover it even though a normal pass would.
        fs::write(folder.join("later.txt"), "delta").unwrap();

        // Retry failed files only: broken.txt is re-extracted, the skipped row
        // and the never-indexed file are left alone.
        let failed = Options {
            only_problems: ProblemFilter::Errors,
            ..base.clone()
        };
        let summary = run(&db, &failed, &mut ignore).unwrap();
        assert_eq!(summary.discovered, 1);
        assert_eq!(summary.indexed, 1);
        assert_eq!(summary.removed, 0);
        let problems = db.problems(10).unwrap();
        assert_eq!(problems.len(), 1);
        assert!(problems[0].path.ends_with("skipped.txt"));
        assert_eq!(problems[0].status, Status::Skipped);

        // Retry skipped files only: the remaining row is re-extracted.
        let skipped = Options {
            only_problems: ProblemFilter::Skipped,
            ..base.clone()
        };
        let summary = run(&db, &skipped, &mut ignore).unwrap();
        assert_eq!(summary.discovered, 1);
        assert_eq!(summary.indexed, 1);
        assert!(db.problems(10).unwrap().is_empty());

        // With no problems left, "all" is a no-op; it still must not prune or
        // index the untracked file.
        let all = Options {
            only_problems: ProblemFilter::All,
            ..base.clone()
        };
        let summary = run(&db, &all, &mut ignore).unwrap();
        assert_eq!(summary.discovered, 0);
        assert_eq!(summary.removed, 0);
        assert_eq!(db.stats().unwrap().files, 3, "later.txt stays unknown");

        // A normal pass still picks up the new file.
        let summary = run(&db, &base, &mut ignore).unwrap();
        assert_eq!(summary.indexed, 1);
        assert_eq!(db.stats().unwrap().files, 4);
    }
}
