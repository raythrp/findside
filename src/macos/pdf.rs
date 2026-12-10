use std::path::Path;

use anyhow::{Context, Result, bail};
use objc2::AnyThread;
use objc2::rc::{Retained, autoreleasepool};
use objc2_core_foundation::{CFRetained, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGBitmapContextCreateImage, CGColorSpace, CGContext, CGImage,
    CGImageAlphaInfo,
};
use objc2_foundation::{NSString, NSURL};
use objc2_pdf_kit::{PDFDisplayBox, PDFDocument, PDFPage};
use unicode_normalization::UnicodeNormalization;

pub struct Page {
    pub text: String,
    /// Supplemental OCR failed; any native + recovered output is retained,
    /// but this page/file must not be reported as complete.
    pub partial_reason: Option<String>,
}

pub fn extract(path: &Path) -> Result<Vec<Page>> {
    autoreleasepool(|_| {
        let url = file_url(path)?;

        // SAFETY: PDFDocument returns nil for unreadable URLs, which is handled below.
        let document = unsafe { PDFDocument::initWithURL(PDFDocument::alloc(), &url) }
            .context("PDFKit could not open the file")?;

        // SAFETY: Accessors are called on a live PDFDocument instance.
        if unsafe { document.isLocked() } {
            bail!("PDF is password-protected");
        }

        let count = unsafe { document.pageCount() };
        let mut pages = Vec::with_capacity(count);

        for index in 0..count {
            let page_number = index + 1;
            // SAFETY: index is within pageCount.
            let Some(page) = (unsafe { document.pageAtIndex(index) }) else {
                pages.push(Page {
                    text: String::new(),
                    partial_reason: Some(
                        "PDFKit could not vend this page; native + image content not checked"
                            .to_string(),
                    ),
                });
                continue;
            };
            let mut text = unsafe { page.string() }
                .map(|text| text.to_string())
                .unwrap_or_default();

            // Render + OCR every page. On image-only pages OCR replaces empty
            // native text; on mixed pages missing OCR-only lines are appended.
            let native_was_empty = text.trim().is_empty();
            let rendered = match render_page_image(&page)
                .with_context(|| format!("could not render PDF page {page_number}"))
            {
                Ok(Some(image)) => Ok(image),
                Ok(None) => Err(format!(
                    "could not render PDF page {page_number}: invalid bounds"
                )),
                Err(err) => Err(format!("could not render PDF page {page_number}: {err:#}")),
            };

            let mut partial_reason = None;
            match rendered {
                Ok(image) => match crate::macos::ocr::recognize_image(&image)
                    .with_context(|| format!("could not OCR PDF page {page_number}"))
                {
                    Ok(lines) => {
                        let ocr_lines = lines.into_iter().map(|line| line.text).collect::<Vec<_>>();
                        if native_was_empty {
                            text = ocr_lines.join("\n");
                        } else {
                            text = append_missing_ocr(&text, ocr_lines);
                        }
                    }
                    Err(err) => {
                        partial_reason = Some(format!("rendering succeeded; OCR failed: {err:#}"));
                    }
                },
                Err(message) => {
                    partial_reason = Some(message);
                }
            }

            pages.push(Page {
                text,
                partial_reason,
            });
        }

        Ok(pages)
    })
}

/// Append OCR-only lines after existing native text. Native output is never
/// replaced; ordering within appended lines follows Vision. Conservative
/// duplicate filtering checks exact, normalized, wrapped + one-edit duplicates.
fn append_missing_ocr(native: &str, ocr_lines: Vec<String>) -> String {
    let native_keys = native
        .lines()
        .map(ocr_key)
        .filter(|key| !key.is_empty())
        .collect::<Vec<_>>();
    let native_compact = ocr_key(native);
    let mut appended = Vec::new();
    let mut appended_keys: Vec<String> = Vec::new();

    for raw in ocr_lines {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        let key = ocr_key(line);
        if key.is_empty() {
            continue;
        }
        if native_keys
            .iter()
            .any(|native_key| key_duplicate(&key, native_key))
            || native_compact.contains(&key)
            || appended_keys
                .iter()
                .any(|seen_key| key_duplicate(&key, seen_key))
        {
            continue;
        }
        appended_keys.push(key);
        appended.push(line.to_string());
    }

    if appended.is_empty() {
        return native.to_string();
    }
    let separator = if native.ends_with('\n') || native.ends_with('\r') {
        "\n"
    } else {
        "\n\n"
    };
    format!("{native}{separator}{}", appended.join("\n"))
}

fn key_duplicate(left: &str, right: &str) -> bool {
    left == right
        || (left.len() >= 8 && right.len() >= 8 && levenshtein_distance_at_most_one(left, right))
}

fn levenshtein_distance_at_most_one(left: &str, right: &str) -> bool {
    let left = left.chars().collect::<Vec<_>>();
    let right = right.chars().collect::<Vec<_>>();
    if left.len().abs_diff(right.len()) > 1 {
        return false;
    }
    if left == right {
        return true;
    }

    let mut edits = 0;
    let (mut i, mut j) = (0, 0);
    while i < left.len() && j < right.len() {
        if left[i] == right[j] {
            i += 1;
            j += 1;
            continue;
        }
        edits += 1;
        if edits > 1 {
            return false;
        }
        match left.len().cmp(&right.len()) {
            std::cmp::Ordering::Greater => i += 1,
            std::cmp::Ordering::Less => j += 1,
            std::cmp::Ordering::Equal => {
                i += 1;
                j += 1;
            }
        }
    }
    edits += usize::from(i < left.len() || j < right.len());
    edits <= 1
}

fn ocr_key(value: &str) -> String {
    value
        .nfkd()
        .flat_map(char::to_lowercase)
        .filter(|character| character.is_alphanumeric())
        .collect()
}

const PDF_OCR_DPI: f64 = 200.0;
const PDF_OCR_MAX_DIMENSION_PX: usize = 5_000;

/// Render one page-image PDF page at a bounded OCR-friendly resolution.
fn render_page_image(page: &PDFPage) -> Result<Option<CFRetained<CGImage>>> {
    let display_box = PDFDisplayBox::CropBox;
    // SAFETY: `page` is live and `display_box` is a valid PDFKit box.
    let bounds = unsafe { page.boundsForBox(display_box) };
    let page_width = bounds.size.width;
    let page_height = bounds.size.height;
    if !page_width.is_finite()
        || !page_height.is_finite()
        || page_width <= 0.0
        || page_height <= 0.0
    {
        return Ok(None);
    }

    let preferred_scale = PDF_OCR_DPI / 72.0;
    let render_scale = preferred_scale
        .min(PDF_OCR_MAX_DIMENSION_PX as f64 / page_width)
        .min(PDF_OCR_MAX_DIMENSION_PX as f64 / page_height);
    let pixel_width = ((page_width * render_scale).ceil() as usize).max(1);
    let pixel_height = ((page_height * render_scale).ceil() as usize).max(1);

    let color_space =
        CGColorSpace::new_device_rgb().context("could not create PDF render color space")?;
    // SAFETY: Core Graphics allocates the bitmap when `data` is null. The
    // color space is live, dimensions are bounded, and `bitmap_info` is valid.
    let context = unsafe {
        CGBitmapContextCreate(
            std::ptr::null_mut(),
            pixel_width,
            pixel_height,
            8,
            0,
            Some(&color_space),
            CGImageAlphaInfo::PremultipliedFirst.0,
        )
    }
    .context("could not create PDF page render bitmap")?;

    // Transparent source pages otherwise OCR as transparent/dark artwork.
    CGContext::set_rgb_fill_color(Some(&context), 1.0, 1.0, 1.0, 1.0);
    CGContext::fill_rect(
        Some(&context),
        CGRect::new(
            CGPoint::new(0.0, 0.0),
            CGSize::new(pixel_width as f64, pixel_height as f64),
        ),
    );

    CGContext::save_g_state(Some(&context));
    CGContext::scale_ctm(Some(&context), render_scale, render_scale);
    CGContext::translate_ctm(Some(&context), -bounds.origin.x, -bounds.origin.y);
    // SAFETY: `context` is a live bitmap context; PDFKit renders `page` in
    // `display_box` coordinates. Graphics state is restored afterward.
    unsafe { page.transformContext_forBox(&context, display_box) };
    unsafe { page.drawWithBox_toContext(display_box, &context) };
    CGContext::restore_g_state(Some(&context));

    let image = CGBitmapContextCreateImage(Some(&context))
        .context("could not create rendered PDF page image")?;
    Ok(Some(image))
}

fn file_url(path: &Path) -> Result<Retained<NSURL>> {
    let path = path
        .to_str()
        .with_context(|| format!("path is not valid UTF-8: {}", path.display()))?;
    Ok(NSURL::fileURLWithPath(&NSString::from_str(path)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_only_pdf_pages_use_on_device_ocr() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/scanned-sample.pdf");
        let pages = extract(&path).unwrap();
        let text = pages
            .into_iter()
            .map(|page| page.text)
            .collect::<Vec<_>>()
            .join("\n");

        assert!(
            text.contains("Findside scanned PDF test needle"),
            "scanned page OCR output: {text:?}"
        );
    }

    #[test]
    fn append_missing_ocr_preserves_native_and_adds_only_new_lines() {
        let native = "Sabtu, 8 November 2025\nNative body";
        let ocr = vec![
            "Sabtu, 8 November 2025".to_string(),
            "sabtu, & november 2025".to_string(),
            "Native body".to_string(),
            "Sekretariat: Sebelah Kantin PPBS".to_string(),
            "Sekretariat: Sebelah Kantin PPBS".to_string(),
            "Sekretariat: Sebelah Kantin PPBS!".to_string(),
            "   ".to_string(),
        ];
        let output = append_missing_ocr(native, ocr);
        assert!(output.starts_with(native));
        assert_eq!(output.matches("Sekretariat:").count(), 1);
        assert!(output.contains("Sekretariat: Sebelah Kantin PPBS"));
        assert!(!output.to_lowercase().contains("& november"));
    }

    #[test]
    fn append_missing_ocr_handles_punctuation_case_and_line_wraps() {
        let native = "Some native header\nAnother native line";
        let output = append_missing_ocr(
            native,
            vec!["some native header".into(), "Some native header!".into()],
        );
        assert_eq!(output, native);
    }
}
