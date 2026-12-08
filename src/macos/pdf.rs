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

pub struct Page {
    pub text: String,
}

pub fn extract(path: &Path) -> Result<Vec<Page>> {
    extract_inner(path, false)
}

/// Rendered DOCX can contain native Word text *and* embedded images on the
/// same page. Check every rendered page for additional image text, retaining
/// PDFKit text and appending newly recognized lines.
pub fn extract_all_pages_with_ocr(path: &Path) -> Result<Vec<Page>> {
    extract_inner(path, true)
}

fn extract_inner(path: &Path, include_ocr_on_text_pages: bool) -> Result<Vec<Page>> {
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
            // SAFETY: index is within pageCount.
            let Some(page) = (unsafe { document.pageAtIndex(index) }) else {
                // Keep native numbering intact if PDFKit cannot vend a page.
                // Pipeline skips empty pages, but cannot skip a missing number.
                pages.push(Page {
                    text: String::new(),
                });
                continue;
            };
            let mut text = unsafe { page.string() }
                .map(|text| text.to_string())
                .unwrap_or_default();

            // Scanned pages have no PDFKit text layer. Render only those
            // pages and reuse Findside's on-device Vision OCR fallback.
            // Rendered DOCX can request OCR on text pages too, for images
            // alongside native Word text.
            if text.trim().is_empty() || include_ocr_on_text_pages {
                let image = render_page_image(&page)
                    .with_context(|| format!("could not render PDF page {}", index + 1))?;
                if let Some(image) = image {
                    let lines = crate::macos::ocr::recognize_image(&image)
                        .with_context(|| format!("could not OCR PDF page {}", index + 1))?;
                    let ocr_lines = lines.into_iter().map(|line| line.text).collect::<Vec<_>>();
                    if text.trim().is_empty() {
                        text = ocr_lines.join("\n");
                    } else {
                        append_new_ocr_lines(&mut text, ocr_lines);
                    }
                }
            }

            pages.push(Page { text });
        }

        Ok(pages)
    })
}

fn append_new_ocr_lines(text: &mut String, ocr_lines: Vec<String>) {
    for line in ocr_lines {
        let trimmed = line.trim();
        if trimmed.is_empty() || text.contains(trimmed) {
            continue;
        }
        if !text.ends_with('\n') && !text.is_empty() {
            text.push('\n');
        }
        text.push_str(trimmed);
    }
}

const PDF_OCR_DPI: f64 = 200.0;
const PDF_OCR_MAX_DIMENSION_PX: usize = 5_000;

/// Render one PDF page at a bounded OCR-friendly resolution.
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
    fn rendered_docx_appends_only_new_ocr_lines() {
        let mut text = "Native heading\nFindside native".to_string();
        append_new_ocr_lines(
            &mut text,
            vec![
                "Findside native".to_string(),
                "  ".to_string(),
                "Findside scanned image needle".to_string(),
                "Findside scanned image needle".to_string(),
            ],
        );
        assert_eq!(
            text,
            "Native heading\nFindside native\nFindside scanned image needle"
        );
    }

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
}
