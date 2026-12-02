//! `findside probe <path>`: run one file through the extraction pipeline and
//! print a summary. This is the M0 harness for validating each backend.

use std::path::Path;

use anyhow::{Context, Result};

use crate::extract::{self, Kind};
use crate::macos;

const PREVIEW_CHARS: usize = 600;

pub fn run(path: &Path, allow_network: bool) -> Result<()> {
    let kind = extract::classify(path)
        .with_context(|| format!("unsupported file type: {}", path.display()))?;

    println!("path: {}", path.display());
    println!("kind: {}", kind.label());

    match kind {
        Kind::Text => {
            let text = std::fs::read_to_string(path)
                .with_context(|| format!("could not read {}", path.display()))?;
            print_text(&text);
        }
        Kind::Pdf => {
            let pages = macos::pdf::extract(path)?;
            println!("pages: {}", pages.len());
            let text = pages
                .iter()
                .map(|page| format!("--- page {} ---\n{}", page.number, page.text))
                .collect::<Vec<_>>()
                .join("\n");
            print_text(&text);
        }
        Kind::WordProcessing => {
            require_main_thread()?;
            let text = macos::office::read_word_processing(path)?;
            print_text(&text);
        }
        Kind::Spreadsheet => {
            let text = macos::office::read_spreadsheet(path)?;
            print_text(&text);
        }
        Kind::Image => {
            let lines = macos::ocr::recognize(path)?;
            let mean_confidence = if lines.is_empty() {
                0.0
            } else {
                lines.iter().map(|line| line.confidence).sum::<f32>() / lines.len() as f32
            };
            println!(
                "lines: {} (mean confidence {mean_confidence:.2})",
                lines.len()
            );
            let text = lines
                .iter()
                .map(|line| line.text.as_str())
                .collect::<Vec<_>>()
                .join("\n");
            print_text(&text);
        }
        Kind::Audio | Kind::Video => {
            let segments = macos::audio::transcribe(path, allow_network)?;
            println!("segments: {}", segments.len());
            for segment in &segments {
                println!("[{:>7.1}s] {}", segment.start, segment.text);
            }
        }
    }

    Ok(())
}

fn require_main_thread() -> Result<()> {
    objc2::MainThreadMarker::new()
        .context("AppKit document loading must run on the main thread")?;
    Ok(())
}

fn print_text(text: &str) {
    println!("chars: {}", text.chars().count());
    println!("lines: {}", text.lines().count());
    if text.trim().is_empty() {
        println!("(no text)");
        return;
    }

    println!();
    println!("{}", preview(text));
}

fn preview(text: &str) -> String {
    let mut preview: String = text.chars().take(PREVIEW_CHARS).collect();
    if text.chars().count() > PREVIEW_CHARS {
        preview.push('…');
    }
    preview
}
