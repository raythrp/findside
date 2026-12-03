//! On-screen text from video frames through AVFoundation + Vision.
//!
//! Frames are sampled across the whole duration so long videos still get
//! coverage. Consecutive identical text is stored once, at its first timestamp.

use std::path::Path;

use anyhow::Result;
use objc2::rc::Retained;
use objc2_av_foundation::{AVAssetImageGenerator, AVURLAsset};
use objc2_core_foundation::CGSize;
use objc2_core_graphics::CGImage;
use objc2_core_media::CMTime;

use super::{media, ocr};

/// Downscale before OCR. A full 4K frame costs much more for little accuracy.
const MAX_PIXEL_SIZE: f64 = 1920.0;

/// Let AVFoundation pick a nearby keyframe instead of decoding the exact frame.
const TIME_TOLERANCE_SECONDS: f64 = 0.25;

const MIN_CONFIDENCE: f32 = 0.25;

pub struct FrameOptions {
    pub interval: f64,
    pub max_frames: usize,
}

pub struct Segment {
    pub start: f64,
    pub text: String,
}

pub fn frames(path: &Path, options: &FrameOptions) -> Result<Vec<Segment>> {
    if !media::has_video_track(path)? {
        return Ok(Vec::new());
    }

    let url = media::file_url(path)?;
    // SAFETY: The URL points at an existing video file.
    let asset = unsafe { AVURLAsset::assetWithURL(&url) };
    let duration = media::load_duration(&asset)?;

    // SAFETY: The generator is configured before any frame is requested.
    let generator = unsafe { AVAssetImageGenerator::assetImageGeneratorWithAsset(&asset) };
    // SAFETY: Simple property access on a live generator.
    unsafe {
        generator.setAppliesPreferredTrackTransform(true);
        generator.setMaximumSize(CGSize::new(MAX_PIXEL_SIZE, MAX_PIXEL_SIZE));
        let tolerance = CMTime::with_seconds(TIME_TOLERANCE_SECONDS, media::TIMESCALE);
        generator.setRequestedTimeToleranceBefore(tolerance);
        generator.setRequestedTimeToleranceAfter(tolerance);
    }

    let step = sample_step(duration, options);
    let mut segments = Vec::new();
    let mut last_text = String::new();
    let mut attempts = 0usize;
    let mut failures = 0usize;
    let mut last_error: Option<String> = None;
    let mut start = 0.0;

    while attempts < options.max_frames && start < duration {
        attempts += 1;
        // SAFETY: CMTime is a plain value type.
        let time = unsafe { CMTime::with_seconds(start, media::TIMESCALE) };
        match copy_frame(&generator, time) {
            Ok(image) => {
                // OCR errors on a single busy frame are tolerated; a readable
                // frame with no text is just empty.
                if let Ok(lines) = ocr::recognize_image(&image) {
                    let text = lines_text(&lines);
                    if !text.is_empty() {
                        let normalized = normalize(&text);
                        if normalized != last_text {
                            segments.push(Segment { start, text });
                            last_text = normalized;
                        }
                    } else {
                        // Text that disappears and returns later is a new hit.
                        last_text.clear();
                    }
                }
            }
            Err(message) => {
                failures += 1;
                last_error = Some(message);
            }
        }
        start += step;
    }

    // A file with a video track that yields no frames at all is broken, not
    // empty. Report the framework error so the indexer can surface it.
    if segments.is_empty()
        && attempts > 0
        && failures == attempts
        && let Some(message) = last_error
    {
        return Err(anyhow::anyhow!("could not read video frames: {message}"));
    }

    Ok(segments)
}

/// Keep the requested interval, but spread the cap over the whole duration.
fn sample_step(duration: f64, options: &FrameOptions) -> f64 {
    if options.max_frames == 0 {
        return options.interval.max(0.1);
    }
    let spread = duration / options.max_frames as f64;
    options.interval.max(spread).max(0.1)
}

fn lines_text(lines: &[ocr::OcrLine]) -> String {
    lines
        .iter()
        .filter(|line| line.confidence >= MIN_CONFIDENCE)
        .map(|line| line.text.trim())
        .filter(|text| text.chars().count() >= 2)
        .collect::<Vec<_>>()
        .join(" ")
}

fn normalize(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

#[allow(deprecated)]
fn copy_frame(
    generator: &AVAssetImageGenerator,
    time: CMTime,
) -> Result<Retained<CGImage>, String> {
    // SAFETY: The generator is alive and `actual_time` may be null.
    match unsafe { generator.copyCGImageAtTime_actualTime_error(time, std::ptr::null_mut()) } {
        Ok(image) => Ok(image),
        Err(err) => Err(err.localizedDescription().to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sampling_spreads_the_frame_cap_over_the_duration() {
        let options = FrameOptions {
            interval: 2.0,
            max_frames: 10,
        };
        assert_eq!(sample_step(10.0, &options), 2.0);
        assert_eq!(sample_step(100.0, &options), 10.0);
        assert_eq!(sample_step(1000.0, &options), 100.0);
    }

    #[test]
    fn text_is_joined_and_normalized_for_deduplication() {
        let lines = vec![
            ocr::OcrLine {
                text: "  Open   Settings ".to_string(),
                confidence: 0.9,
            },
            ocr::OcrLine {
                text: "x".to_string(),
                confidence: 0.9,
            },
            ocr::OcrLine {
                text: "low confidence".to_string(),
                confidence: 0.1,
            },
        ];
        assert_eq!(lines_text(&lines), "Open   Settings");
        assert_eq!(normalize("Open   Settings"), "open settings");
    }
}
