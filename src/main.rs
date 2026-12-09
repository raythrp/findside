mod extract;
mod index;
mod macos;
mod pipeline;
mod pptx;
mod probe;
mod search;
mod serve;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use serde::Serialize;

#[derive(Parser)]
#[command(name = "findside", version, about = "Local content search for macOS")]
struct Cli {
    /// Override the index database path (useful for tests).
    #[arg(long, global = true, value_name = "PATH")]
    db: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Persistent NDJSON JSON-RPC daemon over stdio.
    Serve,
    /// Permanently delete all local index data. Requires `--yes`.
    Reset {
        /// Confirm permanent reset.
        #[arg(long)]
        yes: bool,
    },
    /// Estimate indexing time for selected folders without extracting.
    Estimate {
        /// Folders to pre-scan.
        #[arg(long, value_name = "PATH", required = true)]
        folder: Vec<PathBuf>,
        /// Emit machine-readable JSON.
        #[arg(long)]
        json: bool,
        /// Exclude paths matching a glob (repeatable).
        #[arg(long, value_name = "GLOB")]
        exclude: Vec<String>,
    },
    /// Open the native folder picker and print the chosen path.
    Pick,
    /// Extract content from one file using the native pipeline.
    Probe {
        path: PathBuf,
        /// Allow Apple's servers when on-device recognition is unavailable.
        #[arg(long)]
        allow_network: bool,
    },
    /// Internal helper: transcribe one media file in a disposable process.
    ///
    /// Speech's local client can keep retrying teardown forever after a bad
    /// request, which pegs a core for the life of the process. Running it in a
    /// child that exits immediately contains that leak to the media file.
    #[command(name = "transcribe-one", hide = true)]
    TranscribeOne {
        path: PathBuf,
        #[arg(long)]
        allow_network: bool,
    },
    /// Walk a folder and add its contents to the index.
    Index {
        /// Folder to index. Opens the picker when omitted.
        #[arg(long, value_name = "PATH")]
        folder: Option<PathBuf>,
        /// Re-extract files even when size and mtime are unchanged.
        #[arg(long)]
        force: bool,
        /// Allow Apple's servers for Speech (testing only).
        #[arg(long)]
        allow_network: bool,
        /// Disable on-screen text extraction for video.
        #[arg(long)]
        no_video_ocr: bool,
        /// Seconds between sampled video frames for on-screen text.
        #[arg(long, default_value_t = 2.0, value_name = "SECONDS")]
        video_frame_interval: f64,
        /// Maximum frames OCR'd per video.
        #[arg(long, default_value_t = 600, value_name = "N")]
        max_video_frames: usize,
        /// Don't re-process files currently listed as problems (skipped/error).
        #[arg(long)]
        skip_problems: bool,
        /// Retry every file currently skipped or in error.
        #[arg(
            long,
            conflicts_with_all = ["skip_problems", "only_failed", "only_skipped"]
        )]
        only_problems: bool,
        /// Retry only files whose extraction failed.
        #[arg(
            long,
            conflicts_with_all = ["skip_problems", "only_problems", "only_skipped"]
        )]
        only_failed: bool,
        /// Retry only files that were skipped (iCloud, Speech, no text, permissions).
        #[arg(
            long,
            conflicts_with_all = ["skip_problems", "only_problems", "only_failed"]
        )]
        only_skipped: bool,
        /// Exclude paths matching a glob (repeatable). Merged with `.findsideignore`.
        #[arg(long, value_name = "GLOB")]
        exclude: Vec<String>,
        /// Emit newline-delimited progress events.
        #[arg(long)]
        json: bool,
    },
    /// Permanently remove a folder and its indexed data, then free storage.
    RemoveFolder {
        /// Added folder to remove from the local index (files on disk are untouched).
        #[arg(long, value_name = "PATH")]
        folder: PathBuf,
        /// Emit machine-readable JSON.
        #[arg(long)]
        json: bool,
    },
    /// Show what the index contains.
    Status {
        /// List skipped and failed files with their reasons.
        #[arg(long)]
        problems: bool,
        /// Maximum number of problem rows to show.
        #[arg(long, default_value_t = 20, value_name = "N")]
        limit: usize,
        /// Exclude paths matching a glob (repeatable).
        #[arg(long, value_name = "GLOB")]
        exclude: Vec<String>,
        /// Emit machine-readable JSON.
        #[arg(long)]
        json: bool,
    },
    /// Search indexed file contents.
    Search {
        /// Words to find. Quote a phrase; prefix a term with - to exclude.
        #[arg(allow_hyphen_values = true)]
        query: String,
        /// Maximum number of files to return.
        #[arg(long, default_value_t = 20, value_name = "N")]
        limit: usize,
        /// Emit machine-readable JSON.
        #[arg(long)]
        json: bool,
        /// Open the best result in its default application.
        #[arg(long, conflicts_with = "reveal")]
        open: bool,
        /// Show every result in Finder.
        #[arg(long, conflicts_with = "open")]
        reveal: bool,
        /// Treat the final search term as a prefix (used while typing).
        #[arg(long)]
        prefix_last: bool,
        /// Exclude paths matching a glob (repeatable). Merged with `.findsideignore`.
        #[arg(long, value_name = "GLOB")]
        exclude: Vec<String>,
        /// Plain-text search mode: auto, walk, or index.
        #[arg(long, default_value = "auto", value_name = "MODE")]
        text_index: String,
    },
}

fn main() {
    if let Err(err) = run() {
        eprintln!("error: {err:#}");
        std::process::exit(1);
    }
}

/// Serialized shape shared with `pipeline`'s media helper.
#[derive(Serialize)]
struct TranscribedSegment {
    start: f64,
    text: String,
}

/// Transcribe in a throwaway process. The child always exits right after it
/// writes its result, so any Speech client that keeps retrying teardown cannot
/// outlive this one media file.
fn run_transcribe_one(path: &Path, allow_network: bool) -> Result<()> {
    let segments = macos::audio::transcribe(path, allow_network)?;
    let output = segments
        .into_iter()
        .map(|segment| TranscribedSegment {
            start: segment.start,
            text: segment.text,
        })
        .collect::<Vec<_>>();
    let mut stdout = std::io::stdout().lock();
    serde_json::to_writer(&mut stdout, &output)?;
    stdout.write_all(b"\n")?;
    stdout.flush()?;
    drop(stdout);
    std::process::exit(0);
}

fn run() -> Result<()> {
    macos::init_app()?;
    let cli = Cli::parse();
    let db_path = match &cli.db {
        Some(path) => path.clone(),
        None => index::default_db_path()?,
    };

    match cli.command {
        Command::Serve => serve::run(&db_path)?,
        Command::Reset { yes } => {
            if !yes {
                anyhow::bail!("refusing to reset without --yes");
            }
            index::db::reset_index(&db_path)?;
            println!("reset local index at {}", db_path.display());
        }
        Command::Estimate {
            folder,
            json,
            exclude,
        } => {
            let estimate = index::estimate(&folder, &exclude)?;
            if json {
                emit_json(serde_json::json!({
                    "folders": estimate.folders, "files": estimate.files, "bytes": estimate.bytes,
                    "kinds": {
                        "text": estimate.kinds.text, "pdf": estimate.kinds.pdf, "word": estimate.kinds.word,
                        "sheet": estimate.kinds.sheet, "slides": estimate.kinds.slides, "image": estimate.kinds.image,
                        "audio": estimate.kinds.audio, "video": estimate.kinds.video,
                    },
                    "media_seconds": estimate.media_seconds, "audio_tracks": estimate.audio_tracks,
                    "frames_to_ocr": estimate.frames_to_ocr, "skipped_problems": estimate.skipped_problems,
                    "estimated_segments": estimate.estimated_segments,
                    "estimated_seconds_min": estimate.estimated_seconds_min,
                    "estimated_seconds_max": estimate.estimated_seconds_max,
                    "confidence": estimate.confidence,
                }));
            } else {
                println!(
                    "files: {} · bytes: {} · media: {:.0}s",
                    estimate.files, estimate.bytes, estimate.media_seconds
                );
                println!(
                    "frames to OCR: {} · segments: ~{}",
                    estimate.frames_to_ocr, estimate.estimated_segments
                );
                println!(
                    "estimated: {}–{}s ({})",
                    estimate.estimated_seconds_min,
                    estimate.estimated_seconds_max,
                    estimate.confidence
                );
            }
        }
        Command::Pick => match macos::picker::choose_folder()? {
            Some(path) => println!("{}", path.display()),
            None => println!("cancelled"),
        },
        Command::Probe {
            path,
            allow_network,
        } => probe::run(&path, allow_network)?,
        Command::TranscribeOne {
            path,
            allow_network,
        } => run_transcribe_one(&path, allow_network)?,
        Command::Index {
            folder,
            force,
            allow_network,
            no_video_ocr,
            video_frame_interval,
            max_video_frames,
            skip_problems,
            only_problems,
            only_failed,
            only_skipped,
            exclude,
            json,
        } => {
            let folder = match folder {
                Some(folder) => folder,
                None => macos::picker::choose_folder()?.context("no folder selected")?,
            };
            let problem_filter = if only_failed {
                index::ProblemFilter::Errors
            } else if only_skipped {
                index::ProblemFilter::Skipped
            } else if only_problems {
                index::ProblemFilter::All
            } else {
                index::ProblemFilter::None
            };
            let db = index::Db::open(&db_path)?;
            let options = index::Options {
                folder,
                allow_network,
                force,
                video_frames: !no_video_ocr,
                video_frame_interval,
                max_video_frames,
                skip_problems,
                exclude_patterns: exclude,
                only_problems: problem_filter,
            };

            if json {
                emit_json(serde_json::json!({
                    "event": "start",
                    "index": db_path.display().to_string(),
                    "folder": options.folder.display().to_string(),
                }));
                let mut progress = print_progress_json;
                let summary = index::run(&db, &options, &mut progress)?;
                emit_json(serde_json::json!({
                    "event": "done",
                    "indexed": summary.indexed,
                    "unchanged": summary.unchanged,
                    "skipped": summary.skipped,
                    "placeholders": summary.placeholders,
                    "errors": summary.errors,
                    "removed": summary.removed,
                    "discovered": summary.discovered,
                    "segments": summary.segments,
                    "chars": summary.chars,
                    "excluded": summary.excluded,
                    "duration_ms": summary.duration.as_millis().min(u64::MAX as u128) as u64,
                }));
            } else {
                println!("index: {}", db_path.display());
                let summary = index::run(&db, &options, &mut print_progress)?;
                print_summary(&summary);
            }
        }
        Command::RemoveFolder { folder, json } => {
            let db = index::Db::open(&db_path)?;
            let removed = db.remove_folder(&folder)?;
            if json {
                emit_json(serde_json::json!({
                    "event": "folder_removed",
                    "removed": removed.removed,
                    "files": removed.files,
                    "segments": removed.segments,
                    "folder": folder.display().to_string(),
                }));
            } else {
                println!(
                    "removed {} · {} files · {} segments",
                    if removed.removed { "folder" } else { "nothing" },
                    removed.files,
                    removed.segments
                );
                if !removed.removed {
                    println!("no indexed folder at {}", folder.display());
                }
            }
        }
        Command::Status {
            problems,
            limit,
            exclude,
            json,
        } => print_status(&db_path, problems, limit, json, &exclude)?,
        Command::Search {
            query,
            limit,
            json,
            open,
            reveal,
            prefix_last,
            exclude,
            text_index,
        } => run_search(
            &db_path,
            &query,
            limit,
            json,
            open,
            reveal,
            prefix_last,
            &exclude,
            &text_index,
        )?,
    }

    Ok(())
}

#[derive(Serialize)]
struct JsonOutput<'a> {
    query: &'a str,
    count: usize,
    elapsed_ms: u64,
    live_text_partial: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    live_text_note: Option<&'a str>,
    live_text_scanned_bytes: u64,
    live_text_candidates: usize,
    results: Vec<JsonHit<'a>>,
}

#[derive(Serialize)]
struct JsonHit<'a> {
    path: String,
    name: &'a str,
    kind: &'a str,
    modified: &'a str,
    #[serde(rename = "match")]
    matched: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    start: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    source: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    source_location: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    snippet: Option<&'a str>,
    name_highlight: &'a str,
    score: f64,
}

#[allow(clippy::too_many_arguments)]
fn run_search(
    db_path: &Path,
    query: &str,
    limit: usize,
    json: bool,
    open: bool,
    reveal: bool,
    prefix_last: bool,
    exclude: &[String],
    text_index: &str,
) -> Result<()> {
    if !db_path.exists() {
        bail!(
            "no index at {}; run `findside index` first",
            db_path.display()
        );
    }

    let db = index::Db::open(db_path)?;
    let parsed = if prefix_last {
        search::query::parse_prefix_last(query)?
    } else {
        search::query::parse(query)?
    };
    let started = Instant::now();
    let mut options = search::live::Options::new(exclude.to_vec());
    options.text_mode = search::live::TextMode::parse(text_index)
        .with_context(|| format!("unknown text index mode: {text_index}"))?;
    let cache = search::live::Cache::default();
    let results = search::run(&db, &parsed, limit, &options, &cache, None)?;
    let hits = results.hits;
    let elapsed = started.elapsed();

    if json {
        let output = JsonOutput {
            query,
            count: hits.len(),
            elapsed_ms: elapsed.as_millis().min(u64::MAX as u128) as u64,
            live_text_partial: results.live.partial,
            live_text_note: results.live.note.as_deref(),
            live_text_scanned_bytes: results.live.scanned_bytes,
            live_text_candidates: results.live.candidates,
            results: hits
                .iter()
                .map(|hit| JsonHit {
                    path: hit.path.display().to_string(),
                    name: &hit.name,
                    kind: hit.kind.key(),
                    modified: &hit.modified,
                    matched: hit.matched.as_str(),
                    start: hit.start,
                    source: hit.source.map(|source| source.as_str()),
                    source_location: hit.source_location.as_deref(),
                    snippet: hit.snippet.as_deref(),
                    name_highlight: &hit.name_highlight,
                    score: hit.score,
                })
                .collect(),
        };
        let mut stdout = std::io::stdout().lock();
        serde_json::to_writer(&mut stdout, &output)?;
        writeln!(stdout)?;
    } else {
        print_hits(query, &hits, elapsed);
        if results.live.partial {
            println!(
                "note: {}",
                results
                    .live
                    .note
                    .as_deref()
                    .unwrap_or("plain-text search was partial")
            );
        }
    }

    if open {
        let first = hits.first().context("no results to open")?;
        macos::actions::open(&first.path)?;
    }
    if reveal {
        let paths = hits.iter().map(|hit| hit.path.clone()).collect::<Vec<_>>();
        macos::actions::reveal(&paths)?;
    }

    Ok(())
}

fn print_hits(query: &str, hits: &[search::Hit], elapsed: std::time::Duration) {
    if hits.is_empty() {
        println!("no matches for `{query}`");
        return;
    }

    let noun = if hits.len() == 1 { "match" } else { "matches" };
    println!(
        "{} {noun} for `{query}` in {:.0} ms\n",
        hits.len(),
        elapsed.as_secs_f64() * 1000.0
    );

    for (index, hit) in hits.iter().enumerate() {
        println!("{}. {}", index + 1, hit.path.display());
        let mut meta = format!("   {} · {}", hit.kind.key(), hit.modified);
        if let Some(start) = hit.start {
            meta.push_str(" · ");
            meta.push_str(&time_label(start));
            if let Some(source) = hit.source {
                meta.push_str(" · ");
                meta.push_str(source.label());
            }
        }
        if let Some(location) = &hit.source_location {
            meta.push_str(" · ");
            meta.push_str(location);
        }
        if hit.matched == search::MatchSource::Name {
            meta.push_str(" · name match");
        }
        println!("{meta}");
        if hit.matched == search::MatchSource::Name {
            println!("   name: {}", search::render_highlight(&hit.name_highlight));
        }
        match &hit.snippet {
            Some(snippet) => println!("   {}\n", search::render_highlight(snippet)),
            None => println!(),
        }
    }
}

fn time_label(seconds: f64) -> String {
    let total = seconds.max(0.0).round() as u64;
    let hours = total / 3600;
    let minutes = (total % 3600) / 60;
    let seconds = total % 60;
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

fn emit_json(value: serde_json::Value) {
    let mut stdout = std::io::stdout().lock();
    if serde_json::to_writer(&mut stdout, &value).is_ok() {
        let _ = writeln!(stdout);
    }
}

fn print_progress_json(event: index::Progress) {
    let value = match event {
        index::Progress::Discovered { total } => {
            serde_json::json!({ "event": "discovered", "total": total })
        }
        index::Progress::File {
            done,
            total,
            path,
            kind,
        } => serde_json::json!({
            "event": "file",
            "done": done,
            "total": total,
            "path": path,
            "kind": kind.key(),
        }),
        index::Progress::Detail {
            done,
            total,
            path,
            unit,
        } => serde_json::json!({
            "event": "subProgress",
            "done": done,
            "total": total,
            "path": path,
            "unit": unit,
        }),
        index::Progress::Error { path, message } => {
            serde_json::json!({ "event": "warning", "path": path, "message": message })
        }
        index::Progress::Removed { path } => {
            serde_json::json!({ "event": "removed", "path": path })
        }
    };
    emit_json(value);
}

fn print_progress(event: index::Progress) {
    match event {
        index::Progress::Discovered { total } => {
            eprintln!("found {total} supported files");
        }
        index::Progress::File {
            done,
            total,
            path,
            kind,
        } => {
            if kind.is_media() || done == total || done % 250 == 0 {
                eprintln!("[{done}/{total}] {path}");
            }
        }
        index::Progress::Detail {
            done,
            total,
            path,
            unit,
        } => {
            // Don't flood terminals; always print completion and milestones.
            if done == total || done == 1 || done % 50 == 0 {
                eprintln!("[{done}/{total} {unit}] {path}");
            }
        }
        index::Progress::Error { path, message } => {
            eprintln!("warning: {path}: {message}");
        }
        index::Progress::Removed { path } => {
            eprintln!("removed: {path}");
        }
    }
}

fn print_summary(summary: &index::Summary) {
    println!(
        "indexed {} · unchanged {} · skipped {} · errors {} · removed {}",
        summary.indexed, summary.unchanged, summary.skipped, summary.errors, summary.removed
    );
    if summary.excluded > 0 {
        println!("{} paths excluded by rules", summary.excluded);
    }
    println!(
        "{} files scanned · {} segments · {} chars · {:.1}s",
        summary.discovered,
        summary.segments,
        summary.chars,
        summary.duration.as_secs_f64()
    );
    if summary.placeholders > 0 {
        println!(
            "{} iCloud placeholder(s) skipped; download them in Finder to index their contents",
            summary.placeholders
        );
    }
}

fn folder_exclusions(
    folders: &[index::db::FolderInfo],
    extra: &[String],
) -> Vec<serde_json::Value> {
    folders
        .iter()
        .map(|folder| {
            let loaded = index::Excludes::load(Path::new(&folder.path), extra);
            let known = index::DEFAULT_PATTERNS.len() + extra.len();
            serde_json::json!({
                "path": folder.path,
                "patterns": loaded.patterns,
                "custom_patterns": loaded.patterns.len().saturating_sub(known),
                "error": loaded.error.map(|(path, message)| serde_json::json!({
                    "path": path.display().to_string(),
                    "message": message,
                })),
            })
        })
        .collect()
}

fn print_status(
    db_path: &Path,
    show_problems: bool,
    limit: usize,
    json: bool,
    exclude: &[String],
) -> Result<()> {
    if show_problems && limit == 0 {
        bail!("--limit must be at least 1");
    }

    if !db_path.exists() {
        if json {
            emit_json(serde_json::json!({
                "index": db_path.display().to_string(),
                "exists": false,
            }));
        } else {
            println!("index: {}", db_path.display());
            println!("empty (run `findside index`)");
        }
        return Ok(());
    }

    let db = index::Db::open(db_path)?;
    let stats = db.stats()?;
    let folders = db.folders()?;
    let size = std::fs::metadata(db_path)
        .ok()
        .map(|metadata| metadata.len());

    if json {
        let problems = if show_problems {
            Some(
                db.problems(limit)?
                    .iter()
                    .map(|problem| {
                        serde_json::json!({
                            "folder": problem.folder,
                            "path": problem.path.display().to_string(),
                            "status": problem.status.as_str(),
                            "reason": problem.reason.as_deref(),
                        })
                    })
                    .collect::<Vec<_>>(),
            )
        } else {
            None
        };
        emit_json(serde_json::json!({
            "index": db_path.display().to_string(),
            "exists": true,
            "size_bytes": size,
            "default_exclude_patterns": index::DEFAULT_PATTERNS,
            "exclude_patterns": exclude,
            "folder_exclusions": folder_exclusions(&folders, exclude),
            "folders": folders.iter().map(|folder| serde_json::json!({
                "path": folder.path.as_str(),
                "files": folder.files,
                "last_indexed_at": folder.last_indexed_at,
            })).collect::<Vec<_>>(),
            "files": {
                "total": stats.files,
                "indexed": stats.indexed,
                "skipped": stats.skipped,
                "errors": stats.errors,
            },
            "segments": stats.segments,
            "problems": problems,
        }));
        return Ok(());
    }

    println!("index: {}", db_path.display());
    if let Some(size) = size {
        println!("size: {}", human_bytes(size));
    }
    println!("folders: {}", stats.folders);
    println!(
        "files: {} ({} indexed, {} skipped, {} errors)",
        stats.files, stats.indexed, stats.skipped, stats.errors
    );
    println!("segments: {}", stats.segments);

    let mut patterns: Vec<&str> = index::DEFAULT_PATTERNS.to_vec();
    patterns.extend(exclude.iter().map(String::as_str));
    println!("exclusions: {}", patterns.join(", "));

    for folder in folders {
        let last = if folder.last_indexed_at.is_some() {
            "indexed"
        } else {
            "never"
        };
        let ignore = Path::new(&folder.path).join(".findsideignore");
        let ignore_note = if ignore.is_file() {
            ", .findsideignore"
        } else {
            ""
        };
        println!(
            "  {} — {} files, last run: {last}{ignore_note}",
            folder.path, folder.files
        );
    }

    if show_problems {
        print_problems(&db, limit)?;
    }

    Ok(())
}

fn print_problems(db: &index::Db, limit: usize) -> Result<()> {
    let stats = db.stats()?;
    let total = stats.errors + stats.skipped;
    if total == 0 {
        println!("\nno skipped or failed files");
        return Ok(());
    }

    let shown = db.problems(limit)?;
    println!(
        "\nproblems: {total} ({} errors, {} skipped)",
        stats.errors, stats.skipped
    );
    for problem in &shown {
        println!(
            "  {:<7} {}",
            problem.status.as_str(),
            problem.path.display()
        );
        if let Some(reason) = &problem.reason {
            println!("          {reason}");
        }
    }

    let total = usize::try_from(total).unwrap_or(usize::MAX);
    if total > shown.len() {
        println!("  … {} more; use --limit", total - shown.len());
    }
    Ok(())
}

fn human_bytes(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}
