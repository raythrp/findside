mod extract;
mod index;
mod macos;
mod pipeline;
mod pptx;
mod probe;

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};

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
    Status,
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
        Command::Status => print_status(&db_path)?,
    }

    Ok(())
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
}

fn print_status(db_path: &Path) -> Result<()> {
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
