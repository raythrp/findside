//! One extraction pipeline shared by `probe` and the indexer.
//!
//! Each file becomes a list of segments. Text-like files produce a single
//! segment; PDFs, documents, slides, and spreadsheets produce one segment per
//! page, slide, or row; audio, video, and video frames produce one segment per
//! recognized chunk or distinct on-screen text.

use std::path::Path;

use anyhow::{Context, Result, bail};
#[cfg(not(test))]
use serde::Deserialize;

use crate::extract::Kind;
use crate::macos;

/// Shape printed by the hidden `transcribe-one` helper.
#[cfg(not(test))]
#[derive(Deserialize)]
struct HelperSegment {
    start: f64,
    text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Audio,
    Screen,
}

impl Source {
    pub fn as_str(self) -> &'static str {
        match self {
            Source::Audio => "audio",
            Source::Screen => "screen",
        }
    }

    pub fn from_str(value: &str) -> Option<Self> {
        match value {
            "audio" => Some(Source::Audio),
            "screen" => Some(Source::Screen),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Source::Audio => "spoken",
            Source::Screen => "on screen",
        }
    }
}

pub struct Segment {
    pub start: Option<f64>,
    pub source: Option<Source>,
    /// Human-readable location within the file, such as `page 12`, `slide 3`,
    /// or `Sheet1, row 42`. Timed media uses `start` and `source` instead.
    pub source_location: Option<String>,
    pub text: String,
}

pub struct Extraction {
    pub segments: Vec<Segment>,
    pub detail: Detail,
    /// Whole-file incomplete reason. Native + recovered segments are retained.
    pub partial_reason: Option<String>,
}

pub enum Detail {
    Plain,
    Pdf { pages: usize },
    Image { lines: usize, mean_confidence: f32 },
    Media,
}

#[derive(Clone, Debug)]
pub struct Options {
    pub allow_network: bool,
    pub video_frames: bool,
    pub video_frame_interval: f64,
    pub max_video_frames: usize,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            allow_network: false,
            video_frames: true,
            video_frame_interval: 2.0,
            max_video_frames: 600,
        }
    }
}

impl Options {
    pub fn validate(&self) -> Result<()> {
        if self.video_frames
            && self.video_frame_interval.partial_cmp(&0.0) != Some(std::cmp::Ordering::Greater)
        {
            bail!("video frame interval must be greater than zero");
        }
        if self.video_frames && self.max_video_frames == 0 {
            bail!("maximum video frames must be at least 1");
        }
        Ok(())
    }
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

pub fn extract(path: &Path, kind: Kind, options: &Options) -> Result<Extraction> {
    extract_with_progress(path, kind, options, None)
}

/// Like `extract`, but report `(done, total)` inside long embedded-image DOCX
/// extraction. `subprogress` does not alter which content is read or emitted.
pub fn extract_with_progress(
    path: &Path,
    kind: Kind,
    options: &Options,
    subprogress: Option<&mut dyn FnMut(usize, usize)>,
) -> Result<Extraction> {
    options.validate()?;
    match kind {
        Kind::Text => {
            let text = std::fs::read_to_string(path)
                .with_context(|| format!("could not read {}", path.display()))?;
            let extension = path
                .extension()
                .and_then(|extension| extension.to_str())
                .map(str::to_ascii_lowercase);
            match extension.as_deref() {
                Some("csv") => Ok(Extraction {
                    segments: delimited_segments(&text, ','),
                    detail: Detail::Plain,
                    partial_reason: None,
                }),
                Some("tsv") => Ok(Extraction {
                    segments: delimited_segments(&text, '\t'),
                    detail: Detail::Plain,
                    partial_reason: None,
                }),
                _ => Ok(plain(text, Detail::Plain)),
            }
        }
        Kind::Pdf => {
            let pages = macos::pdf::extract(path)?;
            let count = pages.len();
            let incomplete = pages
                .iter()
                .enumerate()
                .filter_map(|(index, page)| {
                    page.partial_reason
                        .as_ref()
                        .map(|reason| format!("page {}: {reason}", index + 1))
                })
                .collect::<Vec<_>>();
            let partial_reason = if incomplete.is_empty() {
                None
            } else {
                Some(incomplete.join("\n"))
            };
            let segments = pages
                .into_iter()
                .enumerate()
                .filter(|(_, page)| !page.text.trim().is_empty())
                .map(|(index, page)| Segment {
                    start: None,
                    source: None,
                    source_location: Some(format!("page {}", index + 1)),
                    text: page.text,
                })
                .collect();
            Ok(Extraction {
                segments,
                detail: Detail::Pdf { pages: count },
                partial_reason,
            })
        }
        Kind::WordProcessing => extract_word_processing(path, subprogress),
        Kind::Spreadsheet => {
            let rows = macos::office::read_spreadsheet(path)?;
            let segments = rows
                .into_iter()
                .map(|row| Segment {
                    start: None,
                    source: None,
                    source_location: Some(format!("{}, row {}", row.sheet, row.row)),
                    text: row.text,
                })
                .collect();
            Ok(Extraction {
                segments,
                detail: Detail::Plain,
                partial_reason: None,
            })
        }
        Kind::Presentation => {
            let slides = crate::pptx::extract(path)?;
            let segments = slides
                .into_iter()
                .map(|slide| Segment {
                    start: None,
                    source: None,
                    source_location: Some(format!("slide {}", slide.number)),
                    text: slide.text,
                })
                .collect();
            Ok(Extraction {
                segments,
                detail: Detail::Plain,
                partial_reason: None,
            })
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
                segments: vec![Segment {
                    start: None,
                    source: None,
                    source_location: None,
                    text,
                }],
                detail: Detail::Image {
                    lines: count,
                    mean_confidence,
                },
                partial_reason: None,
            })
        }
        Kind::Audio => {
            let segments = transcribe_media(path, options.allow_network)?;
            Ok(media(segments, Source::Audio))
        }
        Kind::Video => extract_video(path, options),
    }
}

/// Transcribe through a disposable helper process.
///
/// macOS Speech's local client can keep retrying a failed teardown forever,
/// logging `kAFAssistantErrorDomain 1101` at tens of thousands of lines per
/// second and pegging multiple cores for the life of the process. The helper
/// does the Speech work and calls `exit` the moment it has results, so those
/// framework threads cannot outlive the media file. Unit tests run in-process
/// because the test harness cannot re-enter itself as the helper.
#[cfg(test)]
fn transcribe_media(path: &Path, allow_network: bool) -> Result<Vec<macos::audio::Segment>> {
    macos::audio::transcribe(path, allow_network)
}

#[cfg(not(test))]
fn transcribe_media(path: &Path, allow_network: bool) -> Result<Vec<macos::audio::Segment>> {
    use std::io::Read;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    let exe = std::env::current_exe()
        .context("could not locate the findside executable for transcription")?;
    let mut command = Command::new(exe);
    command
        .arg("transcribe-one")
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if allow_network {
        command.arg("--allow-network");
    }
    let mut child = command.spawn().with_context(|| {
        format!(
            "could not start the transcription helper for {}",
            path.display()
        )
    })?;

    let mut stdout = child
        .stdout
        .take()
        .context("transcription helper stdout was not captured")?;
    let stdout_reader = std::thread::spawn(move || {
        let mut buffer = Vec::new();
        stdout.read_to_end(&mut buffer).map(|_| buffer)
    });
    let mut stderr = child
        .stderr
        .take()
        .context("transcription helper stderr was not captured")?;
    let stderr_reader = std::thread::spawn(move || {
        let mut buffer = Vec::new();
        stderr.read_to_end(&mut buffer).map(|_| buffer)
    });

    let deadline = Instant::now() + media_deadline(path);
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            bail!(
                "timed out transcribing {} (Speech did not finish)",
                path.display()
            );
        }
        std::thread::sleep(Duration::from_millis(100));
    };

    let output = stdout_reader
        .join()
        .map_err(|_| anyhow::anyhow!("transcription helper reader failed"))??;
    let errors = stderr_reader
        .join()
        .map_err(|_| anyhow::anyhow!("transcription helper reader failed"))??;
    if !status.success() {
        let detail = String::from_utf8_lossy(&errors);
        bail!(
            "speech transcription failed for {}: {}",
            path.display(),
            detail.trim()
        );
    }
    let parsed: Vec<HelperSegment> = serde_json::from_slice(&output).with_context(|| {
        format!(
            "transcription helper returned invalid output for {}",
            path.display()
        )
    })?;
    Ok(parsed
        .into_iter()
        .map(|segment| macos::audio::Segment {
            start: segment.start,
            text: segment.text,
        })
        .collect())
}

/// Generous upper bound for one media file. Normal on-device recognition runs
/// well below this; the cap only stops a wedged Speech request.
#[cfg(not(test))]
fn media_deadline(path: &Path) -> std::time::Duration {
    let seconds = macos::media::duration(path).unwrap_or(600.0);
    let bounded = (seconds * 8.0 + 300.0).min(30.0 * 60.0);
    std::time::Duration::from_secs_f64(bounded.max(300.0))
}

fn extract_video(path: &Path, options: &Options) -> Result<Extraction> {
    let mut segments = Vec::new();
    let mut audio_error = None;

    if macos::media::has_audio_track(path).unwrap_or(false) {
        match transcribe_media(path, options.allow_network) {
            Ok(audio) => segments.extend(audio_segments(audio)),
            Err(err) => audio_error = Some(err),
        }
    }

    if options.video_frames {
        let frames = macos::video::frames(
            path,
            &macos::video::FrameOptions {
                interval: options.video_frame_interval,
                max_frames: options.max_video_frames,
            },
        );
        match frames {
            Ok(frames) => segments.extend(screen_segments(frames)),
            // Keep a usable audio transcript when frame extraction fails.
            Err(_) if !segments.is_empty() => {}
            Err(err) => return Err(err),
        }
    }

    if segments.is_empty() {
        // With frame OCR disabled, surface the audio failure. With it enabled,
        // an empty result is just a video with no recognizable content.
        if !options.video_frames
            && let Some(err) = audio_error
        {
            return Err(err);
        }
        return Ok(Extraction {
            segments,
            detail: Detail::Media,
            partial_reason: None,
        });
    }

    segments.sort_by(|a, b| {
        a.start
            .unwrap_or(0.0)
            .partial_cmp(&b.start.unwrap_or(0.0))
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    Ok(Extraction {
        segments,
        detail: Detail::Media,
        partial_reason: None,
    })
}

fn audio_segments(segments: Vec<macos::audio::Segment>) -> Vec<Segment> {
    segments
        .into_iter()
        .map(|segment| Segment {
            start: Some(segment.start),
            source: Some(Source::Audio),
            source_location: None,
            text: segment.text,
        })
        .collect()
}

fn screen_segments(segments: Vec<macos::video::Segment>) -> Vec<Segment> {
    segments
        .into_iter()
        .map(|segment| Segment {
            start: Some(segment.start),
            source: Some(Source::Screen),
            source_location: None,
            text: segment.text,
        })
        .collect()
}

fn media(segments: Vec<macos::audio::Segment>, source: Source) -> Extraction {
    Extraction {
        segments: segments
            .into_iter()
            .map(|segment| Segment {
                start: Some(segment.start),
                source: Some(source),
                source_location: None,
                text: segment.text,
            })
            .collect(),
        detail: Detail::Media,
        partial_reason: None,
    }
}

fn extract_word_processing(
    path: &Path,
    subprogress: Option<&mut dyn FnMut(usize, usize)>,
) -> Result<Extraction> {
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase);

    if extension.as_deref() == Some("docx") {
        extract_docx_native(path, subprogress)
    } else {
        let text = macos::office::read_word_processing(path)?;
        Ok(Extraction {
            segments: document_segments_approximate_pages(text),
            detail: Detail::Plain,
            partial_reason: None,
        })
    }
}

fn extract_docx_native(
    path: &Path,
    subprogress: Option<&mut dyn FnMut(usize, usize)>,
) -> Result<Extraction> {
    let mut segments = Vec::new();
    let mut first_error = None;

    match macos::office::read_word_processing(path) {
        Ok(text) => segments.extend(document_segments_approximate_pages(text)),
        Err(err) => {
            eprintln!(
                "findside: native DOCX text extraction failed for {}; trying embedded images: {err:#}",
                path.display()
            );
            first_error = Some(err);
        }
    }

    let embedded_result = match subprogress {
        Some(callback) => macos::docx::ocr_embedded_images_with_progress(path, |done, total| {
            callback(done, total)
        }),
        None => macos::docx::ocr_embedded_images(path),
    };
    match embedded_result {
        Ok(embedded) => {
            segments.extend(embedded.into_iter().map(|image| Segment {
                start: None,
                source: None,
                source_location: Some(format!("embedded image {}", image.number)),
                text: image.text,
            }));
        }
        Err(err) => {
            eprintln!(
                "findside: embedded DOCX image OCR failed for {}: {err:#}",
                path.display()
            );
            if first_error.is_none() {
                first_error = Some(err);
            }
        }
    }

    if segments.is_empty()
        && let Some(err) = first_error
    {
        return Err(err);
    }

    Ok(Extraction {
        segments,
        detail: Detail::Plain,
        partial_reason: None,
    })
}

/// AppKit form-feeds approximate rendered page boundaries. Do not claim they
/// are native Word page numbers unless a rendered-layout backend verified them.
fn document_segments_approximate_pages(text: String) -> Vec<Segment> {
    document_segments_inner(text, |index| format!("page {index} (approx.)"))
}

/// Split document text on the form feeds AppKit inserts at page boundaries.
/// A single-page document keeps one unlabeled segment so a lone `page 1` badge
/// does not appear for every word-processing file.
#[cfg(test)]
fn document_segments(text: String, label: &str) -> Vec<Segment> {
    document_segments_inner(text, |index| format!("{label} {index}"))
}

fn document_segments_inner(text: String, location_for: impl Fn(usize) -> String) -> Vec<Segment> {
    let raw = text.split('\u{0C}').collect::<Vec<_>>();
    let simple_single_page = !raw.is_empty()
        && !raw[0].trim().is_empty()
        && raw[1..].iter().all(|page| page.trim().is_empty());
    let numbered = !simple_single_page;
    raw.into_iter()
        .enumerate()
        .filter_map(|(index, page)| {
            let page = page.trim();
            if page.is_empty() {
                return None;
            }
            Some(Segment {
                start: None,
                source: None,
                source_location: numbered.then(|| location_for(index + 1)),
                text: page.to_string(),
            })
        })
        .collect()
}

/// CSV and TSV are plain-text files, but each non-empty row is a spreadsheet
/// row with a `Sheet1, row N` location. Native blank rows still count.
fn delimited_segments(text: &str, delimiter: char) -> Vec<Segment> {
    parse_delimited_rows(text, delimiter)
        .into_iter()
        .enumerate()
        .filter(|(_, cells)| cells.iter().any(|cell| !cell.trim().is_empty()))
        .map(|(index, cells)| Segment {
            start: None,
            source: None,
            source_location: Some(format!("Sheet1, row {}", index + 1)),
            text: cells.join("\t"),
        })
        .collect()
}

fn parse_delimited_rows(text: &str, delimiter: char) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut chars = text.chars().peekable();

    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    field.push('"');
                    chars.next();
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(ch);
            }
        } else if ch == '"' && field.is_empty() {
            in_quotes = true;
        } else if ch == delimiter {
            row.push(std::mem::take(&mut field));
        } else if ch == '\n' || ch == '\r' {
            if ch == '\r' && chars.peek() == Some(&'\n') {
                chars.next();
            }
            row.push(std::mem::take(&mut field));
            rows.push(std::mem::take(&mut row));
        } else {
            field.push(ch);
        }
    }

    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }

    rows
}

fn plain(text: String, detail: Detail) -> Extraction {
    Extraction {
        segments: vec![Segment {
            start: None,
            source: None,
            source_location: None,
            text,
        }],
        detail,
        partial_reason: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn locations(segments: &[Segment]) -> Vec<Option<String>> {
        segments.iter().map(|s| s.source_location.clone()).collect()
    }

    #[test]
    fn scanned_docx_embedded_images_are_extracted() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/scanned-sample.docx");
        let extraction = extract(&path, Kind::WordProcessing, &Options::default()).unwrap();

        assert!(
            extraction
                .joined_text()
                .contains("Findside scanned PDF test needle"),
            "scanned DOCX output: {:?}",
            extraction.joined_text()
        );
        let location = extraction
            .segments
            .iter()
            .find(|segment| !segment.text.trim().is_empty())
            .and_then(|segment| segment.source_location.as_deref());
        assert_eq!(location, Some("embedded image 1"), "source location");
    }

    #[test]
    fn mixed_docx_keeps_native_and_embedded_image_text() {
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/scanned-sample.docx");
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let output = std::env::temp_dir().join(format!(
            "findside-mixed-docx-{}-{nanos}.docx",
            std::process::id()
        ));
        add_native_docx_paragraph(&source, &output, "Findside native mixed test needle");

        let extraction = extract(&output, Kind::WordProcessing, &Options::default()).unwrap();
        let text = extraction.joined_text();
        let _ = std::fs::remove_file(&output);

        assert!(text.contains("Findside native mixed test needle"), "{text}");
        assert!(text.contains("Findside scanned PDF test needle"), "{text}");
    }

    fn add_native_docx_paragraph(source: &Path, output: &Path, native_text: &str) {
        let input = std::fs::File::open(source).unwrap();
        let mut archive = zip::ZipArchive::new(input).unwrap();
        let output_file = std::fs::File::create(output).unwrap();
        let mut writer = zip::ZipWriter::new(output_file);
        let options = zip::write::SimpleFileOptions::default();

        for index in 0..archive.len() {
            let mut entry = archive.by_index(index).unwrap();
            let name = entry.name().unwrap().to_string();
            let mut bytes = Vec::new();
            std::io::Read::read_to_end(&mut entry, &mut bytes).unwrap();
            if name == "word/document.xml" {
                let mut document = String::from_utf8(bytes).unwrap();
                let insertion = format!("<w:p><w:r><w:t>{native_text}</w:t></w:r></w:p>");
                document = document.replacen("<w:body>", &format!("<w:body>{insertion}"), 1);
                bytes = document.into_bytes();
            }
            writer.start_file(name, options).unwrap();
            std::io::Write::write_all(&mut writer, &bytes).unwrap();
        }
        writer.finish().unwrap();
    }

    #[test]
    fn docx_fallback_pages_are_marked_approximate() {
        let segments = document_segments_approximate_pages("one\u{0C}two".to_string());
        assert_eq!(
            locations(&segments),
            vec![
                Some("page 1 (approx.)".to_string()),
                Some("page 2 (approx.)".to_string()),
            ]
        );
    }

    #[test]
    fn word_processing_extraction_works_off_the_main_thread() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "findside-word-thread-{}-{nanos}.rtf",
            std::process::id()
        ));
        std::fs::write(&path, "{\\rtf1\\ansi Off-main document test}").unwrap();

        let worker = std::thread::spawn({
            let path = path.clone();
            move || extract(&path, Kind::WordProcessing, &Options::default())
        });
        let extraction = worker.join().unwrap().unwrap();
        let _ = std::fs::remove_file(&path);

        assert!(!extraction.is_empty());
        assert!(extraction.joined_text().contains("Off-main document test"));
    }

    #[test]
    fn delimited_segments_number_csv_rows_and_skip_blank_rows() {
        let segments = delimited_segments(
            "name,notes\r\nAlice,\"hello, world\"\n\nBob,\"multi\nline\"\n",
            ',',
        );
        assert_eq!(segments.len(), 3);
        assert_eq!(
            segments[0].source_location.as_deref(),
            Some("Sheet1, row 1")
        );
        assert_eq!(segments[0].text, "name\tnotes");
        assert_eq!(
            segments[1].source_location.as_deref(),
            Some("Sheet1, row 2")
        );
        assert_eq!(segments[1].text, "Alice\thello, world");
        assert_eq!(
            segments[2].source_location.as_deref(),
            Some("Sheet1, row 4")
        );
        assert_eq!(segments[2].text, "Bob\tmulti\nline");
    }

    #[test]
    fn delimited_segments_handle_escaped_quotes() {
        let segments = delimited_segments("a,b\n\"x\"\"y\",z", ',');
        assert_eq!(segments[1].text, "x\"y\tz");
    }

    #[test]
    fn document_segments_split_on_form_feeds_and_number_pages() {
        let segments = document_segments(
            "first page\u{0C}second page\u{0C}third page\u{0C}".to_string(),
            "page",
        );
        assert_eq!(segments.len(), 3);
        assert_eq!(
            locations(&segments),
            vec![
                Some("page 1".to_string()),
                Some("page 2".to_string()),
                Some("page 3".to_string()),
            ]
        );
        assert_eq!(segments[1].text, "second page");
    }

    #[test]
    fn document_segments_keep_single_page_documents_unlabeled() {
        let segments = document_segments("only page".to_string(), "page");
        assert_eq!(segments.len(), 1);
        assert_eq!(segments[0].source_location, None);
    }

    #[test]
    fn document_segments_label_the_only_content_page_on_a_later_page() {
        let segments = document_segments("\u{0C}two".to_string(), "page");
        assert_eq!(segments.len(), 1);
        assert_eq!(segments[0].source_location.as_deref(), Some("page 2"));
    }

    #[test]
    fn document_segments_keep_native_page_numbers_without_renumbering() {
        let segments = document_segments("\u{0C}two\u{0C}   \u{0C}four".to_string(), "page");
        assert_eq!(segments.len(), 2);
        assert_eq!(
            locations(&segments),
            vec![Some("page 2".to_string()), Some("page 4".to_string())]
        );
    }
}
