//! `findside probe <path>`: run one file through the extraction pipeline and
//! print a summary. This is the harness for validating each backend.

use std::path::Path;

use anyhow::{Context, Result};

use crate::extract;
use crate::pipeline::{self, Detail};

const PREVIEW_CHARS: usize = 600;

pub fn run(path: &Path, allow_network: bool) -> Result<()> {
    let kind = extract::classify(path)
        .with_context(|| format!("unsupported file type: {}", path.display()))?;

    println!("path: {}", path.display());
    println!("kind: {}", kind.label());

    let extraction = pipeline::extract(
        path,
        kind,
        &pipeline::Options {
            allow_network,
            ..pipeline::Options::default()
        },
    )?;

    if let Some(reason) = &extraction.partial_reason {
        println!("partial: true");
        println!("partial_reason:\n{reason}");
    }

    match &extraction.detail {
        Detail::Pdf { pages } => {
            println!("pages: {pages}");
            let text = extraction
                .segments
                .iter()
                .map(|segment| {
                    let location = segment.source_location.as_deref().unwrap_or("page");
                    format!("--- {location} ---\n{}", segment.text)
                })
                .collect::<Vec<_>>()
                .join("\n");
            print_text(&text);
        }
        Detail::Image {
            lines,
            mean_confidence,
        } => {
            println!("lines: {lines} (mean confidence {mean_confidence:.2})");
            print_text(&extraction.joined_text());
        }
        Detail::Media => {
            println!("segments: {}", extraction.segments.len());
            for segment in &extraction.segments {
                let source = segment.source.map(|source| source.label()).unwrap_or("");
                println!(
                    "[{:>7.1}s] {}{}",
                    segment.start.unwrap_or(0.0),
                    if source.is_empty() {
                        String::new()
                    } else {
                        format!("{source}: ")
                    },
                    segment.text
                );
            }
        }
        Detail::Plain => {
            if extraction
                .segments
                .iter()
                .any(|segment| segment.source_location.is_some())
            {
                let text = extraction
                    .segments
                    .iter()
                    .map(|segment| match &segment.source_location {
                        Some(location) => format!("--- {location} ---\n{}", segment.text),
                        None => segment.text.clone(),
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                print_text(&text);
            } else {
                print_text(&extraction.joined_text());
            }
        }
    }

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
