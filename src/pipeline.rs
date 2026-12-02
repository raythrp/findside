//! One extraction pipeline shared by `probe` and the indexer.
//!
//! Each file becomes a list of segments. Text-like files produce a single
//! segment; PDFs produce one segment per page; audio and video produce one
//! segment per recognized chunk. The indexer stores segments individually so
//! FTS5 can rank and snippet them.

use std::path::Path;

use anyhow::{Context, Result};

use crate::extract::Kind;
use crate::macos;

pub struct Segment {
    pub start: Option<f64>,
    pub text: String,
}

pub struct Extraction {
    pub segments: Vec<Segment>,
    pub detail: Detail,
}

pub enum Detail {
    Plain,
    Pdf { pages: usize },
    Image { lines: usize, mean_confidence: f32 },
    Media,
}

impl Extraction {
    pub fn is_empty(&self) -> bool {
        self.segments
            .iter()
            .all(|segment| segment.text.trim().is_empty())
    }

    pub fn char_count(&self) -> usize {
        self.segments
            .iter()
            .map(|segment| segment.text.chars().count())
            .sum()
    }

    pub fn joined_text(&self) -> String {
        self.segments
            .iter()
            .map(|segment| segment.text.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    }
}

pub fn extract(path: &Path, kind: Kind, allow_network: bool) -> Result<Extraction> {
    match kind {
        Kind::Text => {
            let text = std::fs::read_to_string(path)
                .with_context(|| format!("could not read {}", path.display()))?;
            Ok(plain(text, Detail::Plain))
        }
        Kind::Pdf => {
            let pages = macos::pdf::extract(path)?;
            let count = pages.len();
            let segments = pages
                .into_iter()
                .map(|page| Segment {
                    start: None,
                    text: page.text,
                })
                .collect();
            Ok(Extraction {
                segments,
                detail: Detail::Pdf { pages: count },
            })
        }
        Kind::WordProcessing => {
            require_main_thread()?;
            let text = macos::office::read_word_processing(path)?;
            Ok(plain(text, Detail::Plain))
        }
        Kind::Spreadsheet => {
            let text = macos::office::read_spreadsheet(path)?;
            Ok(plain(text, Detail::Plain))
        }
        Kind::Presentation => {
            let text = crate::pptx::extract(path)?;
            Ok(plain(text, Detail::Plain))
        }
        Kind::Image => {
            let lines = macos::ocr::recognize(path)?;
            let count = lines.len();
            let mean_confidence = if count == 0 {
                0.0
            } else {
                lines.iter().map(|line| line.confidence).sum::<f32>() / count as f32
            };
            let text = lines
                .into_iter()
                .map(|line| line.text)
                .collect::<Vec<_>>()
                .join("\n");
            Ok(Extraction {
                segments: vec![Segment { start: None, text }],
                detail: Detail::Image {
                    lines: count,
                    mean_confidence,
                },
            })
        }
        Kind::Audio | Kind::Video => {
            let segments = macos::audio::transcribe(path, allow_network)?;
            Ok(Extraction {
                segments: segments
                    .into_iter()
                    .map(|segment| Segment {
                        start: Some(segment.start),
                        text: segment.text,
                    })
                    .collect(),
                detail: Detail::Media,
            })
        }
    }
}

fn plain(text: String, detail: Detail) -> Extraction {
    Extraction {
        segments: vec![Segment { start: None, text }],
        detail,
    }
}

fn require_main_thread() -> Result<()> {
    objc2::MainThreadMarker::new()
        .context("AppKit document loading must run on the main thread")?;
    Ok(())
}
