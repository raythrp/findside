mod extract;
mod index;
mod macos;
mod pipeline;
mod pptx;
mod probe;
mod search;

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
    /// Open the native folder picker and print the chosen path.
    Pick,
    /// Extract content from one file using the native pipeline.
    Probe {
        path: PathBuf,
        /// Allow Apple's servers when on-device recognition is unavailable.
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
    },
    /// Show what the index contains.
    Status {
        /// List skipped and failed files with their reasons.
        #[arg(long)]
        problems: bool,
        /// Maximum number of problem rows to show.
        #[arg(long, default_value_t = 20, value_name = "N")]
        limit: usize,
    },
    /// Search indexed file contents.
    Search {
        /// Words to find. Quote a phrase; prefix a term with - to exclude.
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
    },
}

fn main() {
    if let Err(err) = run() {
        eprintln!("error: {err:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    macos::init_app()?;
    let cli = Cli::parse();
    let db_path = match &cli.db {
        Some(path) => path.clone(),
        None => index::default_db_path()?,
    };

    match cli.command {
        Command::Pick => match macos::picker::choose_folder()? {
            Some(path) => println!("{}", path.display()),
            None => println!("cancelled"),
        },
        Command::Probe {
            path,
            allow_network,
        } => probe::run(&path, allow_network)?,
        Command::Index {
            folder,
            force,
            allow_network,
        } => {
            let folder = match folder {
                Some(folder) => folder,
                None => macos::picker::choose_folder()?.context("no folder selected")?,
            };
            let db = index::Db::open(&db_path)?;
            println!("index: {}", db_path.display());
            let options = index::Options {
                folder,
                allow_network,
                force,
            };
            let summary = index::run(&db, &options, &mut print_progress)?;
            print_summary(&summary);
        }
        Command::Status { problems, limit } => print_status(&db_path, problems, limit)?,
        Command::Search {
            query,
            limit,
            json,
            open,
            reveal,
        } => run_search(&db_path, &query, limit, json, open, reveal)?,
    }

    Ok(())
}

#[derive(Serialize)]
struct JsonOutput<'a> {
    query: &'a str,
    count: usize,
    elapsed_ms: u64,
    results: Vec<JsonHit<'a>>,
}

#[derive(Serialize)]
struct JsonHit<'a> {
    path: String,
    kind: &'a str,
    modified: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    start: Option<f64>,
    snippet: &'a str,
    score: f64,
}

fn run_search(
    db_path: &Path,
    query: &str,
    limit: usize,
    json: bool,
    open: bool,
    reveal: bool,
) -> Result<()> {
    if !db_path.exists() {
        bail!(
            "no index at {}; run `findside index` first",
            db_path.display()
        );
    }

    let db = index::Db::open(db_path)?;
    let parsed = search::query::parse(query)?;
    let started = Instant::now();
    let hits = search::run(&db, &parsed, limit)?;
    let elapsed = started.elapsed();

    if json {
        let output = JsonOutput {
            query,
            count: hits.len(),
            elapsed_ms: elapsed.as_millis().min(u64::MAX as u128) as u64,
            results: hits
                .iter()
                .map(|hit| JsonHit {
                    path: hit.path.display().to_string(),
                    kind: hit.kind.key(),
                    modified: &hit.modified,
                    start: hit.start,
                    snippet: &hit.snippet,
                    score: hit.score,
                })
                .collect(),
        };
        let mut stdout = std::io::stdout().lock();
        serde_json::to_writer(&mut stdout, &output)?;
        writeln!(stdout)?;
    } else {
        print_hits(query, &hits, elapsed);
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
        }
        println!("{meta}");
        println!("   {}\n", hit.snippet);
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

fn print_status(db_path: &Path, show_problems: bool, limit: usize) -> Result<()> {
    if show_problems && limit == 0 {
        bail!("--limit must be at least 1");
    }

    println!("index: {}", db_path.display());
    if !db_path.exists() {
        println!("empty (run `findside index`)");
        return Ok(());
    }

    let db = index::Db::open(db_path)?;
    let stats = db.stats()?;

    if let Ok(metadata) = std::fs::metadata(db_path) {
        println!("size: {}", human_bytes(metadata.len()));
    }
    println!("folders: {}", stats.folders);
    println!(
        "files: {} ({} indexed, {} skipped, {} errors)",
        stats.files, stats.indexed, stats.skipped, stats.errors
    );
    println!("segments: {}", stats.segments);

    for folder in db.folders()? {
        let last = if folder.last_indexed_at.is_some() {
            "indexed"
        } else {
            "never"
        };
        println!(
            "  {} — {} files, last run: {last}",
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
