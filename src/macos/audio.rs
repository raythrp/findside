//! Audio and video transcription through AVFoundation + Speech.
//!
//! Long media is split into short clips with `AVAssetExportSession`, because
//! `SFSpeechURLRecognitionRequest` is unreliable on multi-minute files.

use std::path::{Path, PathBuf};
use std::sync::mpsc::channel;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use block2::RcBlock;
use objc2::AnyThread;
use objc2::rc::Retained;
use objc2_av_foundation::{
    AVAsset, AVAssetExportPresetAppleM4A, AVAssetExportSession, AVAssetExportSessionStatus,
    AVAssetTrack, AVAsynchronousKeyValueLoading, AVFileTypeAppleM4A, AVMediaTypeAudio, AVURLAsset,
};
use objc2_core_media::{CMTime, CMTimeRange};
use objc2_foundation::{NSArray, NSError, NSString, NSURL};
use objc2_speech::{
    SFSpeechRecognitionResult, SFSpeechRecognizer, SFSpeechRecognizerAuthorizationStatus,
    SFSpeechURLRecognitionRequest,
};

use super::util;

/// Target clip length. On-device Speech can silently return only the last
/// utterance of a longer URL request: a 2-minute file exported in 50-second
/// clips stored only one sentence per clip, while 8-second clips captured the
/// full recording. Keep clips short enough to avoid that truncation.
const CHUNK_SECONDS: f64 = 8.0;
const TIMESCALE: i32 = 600;

pub struct Segment {
    pub start: f64,
    pub text: String,
}

/// Check that Speech can run, before spending time on any media file.
///
/// Indexing calls this once for the whole run so a denied permission or a
/// missing on-device locale skips media instead of prompting per file.
pub fn check_available(allow_network: bool) -> Result<()> {
    ensure_authorization()?;

    // SAFETY: `init` returns nil when the system has no usable recognizer.
    let recognizer = unsafe { SFSpeechRecognizer::init(SFSpeechRecognizer::alloc()) }
        .context("Speech recognizer is unavailable")?;

    // SAFETY: Simple property access on a live recognizer.
    if !unsafe { recognizer.isAvailable() } {
        bail!("Speech recognition services are currently unavailable");
    }
    if !allow_network && !unsafe { recognizer.supportsOnDeviceRecognition() } {
        bail!(
            "on-device speech recognition is unavailable for this locale; \
             enable Dictation or pass --allow-network to allow Apple's servers"
        );
    }
    Ok(())
}

pub fn transcribe(path: &Path, allow_network: bool) -> Result<Vec<Segment>> {
    check_available(allow_network)?;

    // SAFETY: `init` returns nil when the system has no usable recognizer.
    let recognizer = unsafe { SFSpeechRecognizer::init(SFSpeechRecognizer::alloc()) }
        .context("Speech recognizer is unavailable")?;

    let url = file_url(path)?;
    // SAFETY: The URL points at an existing media file.
    let asset = unsafe { AVURLAsset::assetWithURL(&url) };
    ensure_audio_track(&asset)?;
    let duration = load_duration(&asset)?;

    let mut segments = Vec::new();
    let mut start = 0.0;
    while start < duration {
        let length = (duration - start).min(CHUNK_SECONDS);
        let clip = export_clip(&asset, start, length)?;
        let text = recognize_clip(&recognizer, &clip, length, allow_network);
        let _ = std::fs::remove_file(&clip);
        let text = text?;
        if !text.trim().is_empty() {
            segments.push(Segment { start, text });
        }
        start += length;
    }

    Ok(segments)
}

/// Fail early when the file has no audio track.
///
/// A silent video (for example a screen recording without a microphone track)
/// would otherwise fail deep inside the export with an opaque "Operation
/// Stopped" error.
fn ensure_audio_track(asset: &AVAsset) -> Result<()> {
    // SAFETY: This is a framework-provided static.
    let media_type = unsafe { AVMediaTypeAudio }.context("audio media type is unavailable")?;

    let (tx, rx) = channel();
    let block = RcBlock::new(
        move |tracks: *mut NSArray<AVAssetTrack>, error: *mut NSError| {
            if !error.is_null() {
                // SAFETY: The error pointer is valid for the callback.
                let message = unsafe { (*error).localizedDescription().to_string() };
                let _ = tx.send(Err(message));
                return;
            }
            let count = if tracks.is_null() {
                0
            } else {
                // SAFETY: The array pointer is valid for the callback.
                unsafe { (*tracks).count() }
            };
            let _ = tx.send(Ok(count));
        },
    );

    // SAFETY: The block outlives the asynchronous load request.
    unsafe { asset.loadTracksWithMediaType_completionHandler(media_type, &block) };

    let count = util::wait_for(&rx, Duration::from_secs(30))
        .context("timed out inspecting media tracks")?
        .map_err(|message| anyhow::anyhow!("could not inspect media tracks: {message}"))?;

    if count == 0 {
        bail!("file has no audio track to transcribe");
    }
    Ok(())
}

/// Load the asset duration asynchronously.
///
/// Reading `duration` right after creating an `AVURLAsset` can return zero for
/// longer files, because the value has not been loaded yet.
fn load_duration(asset: &AVAsset) -> Result<f64> {
    let key = NSString::from_str("duration");
    let keys = NSArray::from_slice(&[&*key]);

    let (tx, rx) = channel();
    let block = RcBlock::new(move || {
        let _ = tx.send(());
    });
    // SAFETY: The block only sends on a channel and outlives the load request.
    unsafe { asset.loadValuesAsynchronouslyForKeys_completionHandler(&keys, Some(&block)) };

    util::wait_for(&rx, Duration::from_secs(30)).context("timed out loading media duration")?;

    // SAFETY: The completion handler fired, so the value is available.
    let duration = unsafe { asset.duration().seconds() };
    if !duration.is_finite() || duration <= 0.0 {
        bail!("could not determine media duration");
    }
    Ok(duration)
}

fn ensure_authorization() -> Result<()> {
    // SAFETY: Static accessor.
    let status = unsafe { SFSpeechRecognizer::authorizationStatus() };
    if status == SFSpeechRecognizerAuthorizationStatus::Authorized {
        return Ok(());
    }
    if status != SFSpeechRecognizerAuthorizationStatus::NotDetermined {
        bail!("speech recognition permission was not granted");
    }

    let (tx, rx) = channel();
    let block = RcBlock::new(move |status| {
        let _ = tx.send(status);
    });
    // SAFETY: The block outlives the asynchronous authorization request.
    unsafe { SFSpeechRecognizer::requestAuthorization(&block) };

    let status = util::wait_for(&rx, Duration::from_secs(120))
        .context("timed out waiting for speech recognition permission")?;
    if status != SFSpeechRecognizerAuthorizationStatus::Authorized {
        bail!("speech recognition permission was denied");
    }
    Ok(())
}

fn export_clip(asset: &AVAsset, start: f64, length: f64) -> Result<PathBuf> {
    let output = temp_clip_path();
    let output_url = file_url(&output)?;

    // SAFETY: `asset` is a live media asset and the preset is an AppKit constant.
    let session = unsafe {
        AVAssetExportSession::exportSessionWithAsset_presetName(asset, AVAssetExportPresetAppleM4A)
    }
    .context("AVFoundation cannot export an audio track from this file")?;

    // SAFETY: The session is fully configured before starting the export.
    unsafe {
        session.setOutputURL(Some(&output_url));
        session.setOutputFileType(AVFileTypeAppleM4A);
        session.setTimeRange(CMTimeRange::new(
            CMTime::with_seconds(start, TIMESCALE),
            CMTime::with_seconds(length, TIMESCALE),
        ));
    }

    let (tx, rx) = channel();
    let block = RcBlock::new(move || {
        let _ = tx.send(());
    });
    // SAFETY: The block only sends on a channel, and the session is kept alive
    // until the callback has fired.
    unsafe { session.exportAsynchronouslyWithCompletionHandler(&block) };

    let timeout = Duration::from_secs((length * 4.0) as u64 + 60);
    if util::wait_for(&rx, timeout).is_none() {
        unsafe { session.cancelExport() };
        let _ = std::fs::remove_file(&output);
        bail!("timed out exporting audio clip at {start:.1}s");
    }

    // SAFETY: The export has reached a terminal state.
    let status = unsafe { session.status() };
    if status != AVAssetExportSessionStatus::Completed {
        let detail = unsafe { session.error() }
            .map(|err| err.localizedDescription().to_string())
            .unwrap_or_else(|| format!("status {status:?}"));
        let _ = std::fs::remove_file(&output);
        bail!("audio export failed at {start:.1}s: {detail}");
    }

    Ok(output)
}

fn recognize_clip(
    recognizer: &SFSpeechRecognizer,
    clip: &Path,
    length: f64,
    allow_network: bool,
) -> Result<String> {
    let url = file_url(clip)?;
    // SAFETY: The URL points at the exported clip.
    let request = unsafe {
        SFSpeechURLRecognitionRequest::initWithURL(SFSpeechURLRecognitionRequest::alloc(), &url)
    };

    // SAFETY: Configuration before starting the task.
    unsafe {
        request.setShouldReportPartialResults(false);
        request.setRequiresOnDeviceRecognition(!allow_network);
    }

    let (tx, rx) = channel();
    let block = RcBlock::new(
        move |result: *mut SFSpeechRecognitionResult, error: *mut NSError| {
            if !error.is_null() {
                // SAFETY: The error pointer is valid for the duration of the callback.
                let message = unsafe { (*error).localizedDescription().to_string() };
                let _ = tx.send(Err(message));
                return;
            }
            if result.is_null() {
                return;
            }
            // SAFETY: The result pointer is valid for the duration of the callback.
            let result = unsafe { &*result };
            if unsafe { result.isFinal() } {
                let text = unsafe { result.bestTranscription().formattedString().to_string() };
                let _ = tx.send(Ok(text));
            }
        },
    );

    // SAFETY: The request and block outlive the asynchronous task.
    let task = unsafe { recognizer.recognitionTaskWithRequest_resultHandler(&request, &block) };

    let timeout = Duration::from_secs((length * 6.0) as u64 + 60);
    let outcome = util::wait_for(&rx, timeout);
    // SAFETY: Cancelling a finished task is a no-op.
    unsafe { task.cancel() };

    match outcome {
        Some(Ok(text)) => Ok(text),
        Some(Err(message)) => bail!("speech recognition failed: {message}"),
        None => bail!("timed out transcribing clip at {}s", length),
    }
}

fn temp_clip_path() -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);

    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("findside-{}-{nanos}-{seq}.m4a", std::process::id()))
}

fn file_url(path: &Path) -> Result<Retained<NSURL>> {
    let path = path
        .to_str()
        .with_context(|| format!("path is not valid UTF-8: {}", path.display()))?;
    Ok(NSURL::fileURLWithPath(&NSString::from_str(path)))
}
