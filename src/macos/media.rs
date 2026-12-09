//! Shared AVFoundation helpers for audio and video extraction.

use std::path::Path;
use std::sync::mpsc::channel;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use block2::RcBlock;
use objc2::rc::Retained;
use objc2_av_foundation::{
    AVAsset, AVAssetTrack, AVAsynchronousKeyValueLoading, AVMediaTypeAudio, AVMediaTypeVideo,
    AVURLAsset,
};
use objc2_foundation::{NSArray, NSError, NSString, NSURL};

use super::util;

pub const TIMESCALE: i32 = 600;

pub fn file_url(path: &Path) -> Result<Retained<NSURL>> {
    let path = path
        .to_str()
        .with_context(|| format!("path is not valid UTF-8: {}", path.display()))?;
    Ok(NSURL::fileURLWithPath(&NSString::from_str(path)))
}

/// Load the asset duration asynchronously.
///
/// Reading `duration` right after creating an `AVURLAsset` can return zero for
/// longer files, because the value has not been loaded yet.
pub fn load_duration(asset: &AVAsset) -> Result<f64> {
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

pub fn track_count(asset: &AVAsset, media_type: &NSString) -> Result<usize> {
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

    util::wait_for(&rx, Duration::from_secs(30))
        .context("timed out inspecting media tracks")?
        .map_err(|message| anyhow::anyhow!("could not inspect media tracks: {message}"))
}

/// Duration in seconds for a media file.
#[cfg(not(test))]
pub fn duration(path: &Path) -> Result<f64> {
    let url = file_url(path)?;
    // SAFETY: The URL points at an existing media file.
    let asset = unsafe { AVURLAsset::assetWithURL(&url) };
    load_duration(&asset)
}

pub fn has_audio_track(path: &Path) -> Result<bool> {
    // SAFETY: This is a framework-provided static.
    let media_type = unsafe { AVMediaTypeAudio }.context("audio media type is unavailable")?;
    has_track(path, media_type)
}

pub fn has_video_track(path: &Path) -> Result<bool> {
    // SAFETY: This is a framework-provided static.
    let media_type = unsafe { AVMediaTypeVideo }.context("video media type is unavailable")?;
    has_track(path, media_type)
}

fn has_track(path: &Path, media_type: &NSString) -> Result<bool> {
    let url = file_url(path)?;
    // SAFETY: The URL points at an existing media file.
    let asset = unsafe { AVURLAsset::assetWithURL(&url) };
    Ok(track_count(&asset, media_type)? > 0)
}
