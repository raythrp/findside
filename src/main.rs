mod extract;
mod macos;
mod probe;

use std::path::PathBuf;

use anyhow::Result;
use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "findside", version, about = "Local content search for macOS")]
struct Cli {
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
}

fn main() {
    if let Err(err) = run() {
        eprintln!("error: {err:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    macos::init_app()?;
    match Cli::parse().command {
        Command::Pick => match macos::picker::choose_folder()? {
            Some(path) => println!("{}", path.display()),
            None => println!("cancelled"),
        },
        Command::Probe {
            path,
            allow_network,
        } => probe::run(&path, allow_network)?,
    }
    Ok(())
}
