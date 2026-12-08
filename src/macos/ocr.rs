use std::path::Path;

use anyhow::{Context, Result};
use objc2::AnyThread;
use objc2::rc::{Retained, autoreleasepool};
use objc2_core_graphics::CGImage;
use objc2_foundation::{NSArray, NSDictionary, NSString, NSURL};
use objc2_vision::{
    VNImageRequestHandler, VNRecognizeTextRequest, VNRecognizedTextObservation, VNRequest,
    VNRequestTextRecognitionLevel,
};

pub struct OcrLine {
    pub text: String,
    pub confidence: f32,
}

pub fn recognize(path: &Path) -> Result<Vec<OcrLine>> {
    autoreleasepool(|_| {
        let url = file_url(path)?;

        // SAFETY: The handler reads from a valid file URL.
        let handler = unsafe {
            VNImageRequestHandler::initWithURL_options(
                VNImageRequestHandler::alloc(),
                &url,
                &NSDictionary::new(),
            )
        };

        recognize_with(&handler)
    })
}

/// OCR a standalone DOCX embedded image without paying Vision's per-image
/// automatic language-detection cost. Recognition remains accurate + corrected;
/// this does not disable or weaken OCR, only automatic per-page language guessing.
pub fn recognize_without_language_detection(path: &Path) -> Result<Vec<OcrLine>> {
    autoreleasepool(|_| {
        let url = file_url(path)?;

        // SAFETY: The handler reads from a valid file URL.
        let handler = unsafe {
            VNImageRequestHandler::initWithURL_options(
                VNImageRequestHandler::alloc(),
                &url,
                &NSDictionary::new(),
            )
        };

        recognize_with_mode(&handler, false)
    })
}

/// OCR a frame that AVFoundation already decoded.
pub fn recognize_image(image: &CGImage) -> Result<Vec<OcrLine>> {
    autoreleasepool(|_| {
        // SAFETY: The handler reads from a live Core Graphics image.
        let handler = unsafe {
            VNImageRequestHandler::initWithCGImage_options(
                VNImageRequestHandler::alloc(),
                image,
                &NSDictionary::new(),
            )
        };

        recognize_with(&handler)
    })
}

fn recognize_with(handler: &VNImageRequestHandler) -> Result<Vec<OcrLine>> {
    recognize_with_mode(handler, true)
}

fn recognize_with_mode(
    handler: &VNImageRequestHandler,
    automatically_detect_language: bool,
) -> Result<Vec<OcrLine>> {
    let request = VNRecognizeTextRequest::new();
    request.setRecognitionLevel(VNRequestTextRecognitionLevel::Accurate);
    request.setUsesLanguageCorrection(true);
    request.setAutomaticallyDetectsLanguage(automatically_detect_language);

    let requests = NSArray::from_slice(&[&*request as &VNRequest]);
    handler
        .performRequests_error(&requests)
        .map_err(|err| anyhow::anyhow!("Vision failed: {}", err.localizedDescription()))?;

    let Some(results) = request.results() else {
        return Ok(Vec::new());
    };

    let mut lines = Vec::with_capacity(results.count());
    for index in 0..results.count() {
        let observation: Retained<VNRecognizedTextObservation> = results.objectAtIndex(index);
        let candidates = observation.topCandidates(1);
        if candidates.count() == 0 {
            continue;
        }

        let candidate = candidates.objectAtIndex(0);
        // SAFETY: Vision observations always carry a bounding box.
        let bbox = unsafe { observation.boundingBox() };
        lines.push((
            bbox.origin.y + bbox.size.height,
            bbox.origin.x,
            OcrLine {
                text: candidate.string().to_string(),
                confidence: candidate.confidence(),
            },
        ));
    }

    // Vision uses a bottom-left origin; sort top-to-bottom, then left-to-right.
    lines.sort_by(|a, b| {
        b.0.partial_cmp(&a.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
    });

    Ok(lines.into_iter().map(|(_, _, line)| line).collect())
}

fn file_url(path: &Path) -> Result<Retained<NSURL>> {
    let path = path
        .to_str()
        .with_context(|| format!("path is not valid UTF-8: {}", path.display()))?;
    Ok(NSURL::fileURLWithPath(&NSString::from_str(path)))
}
