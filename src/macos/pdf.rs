use std::path::Path;

use anyhow::{Context, Result, bail};
use objc2::AnyThread;
use objc2::rc::{Retained, autoreleasepool};
use objc2_foundation::{NSString, NSURL};
use objc2_pdf_kit::PDFDocument;

pub struct Page {
    pub number: usize,
    pub text: String,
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
            // SAFETY: index is within pageCount.
            let Some(page) = (unsafe { document.pageAtIndex(index) }) else {
                continue;
            };
            let text = unsafe { page.string() }
                .map(|text| text.to_string())
                .unwrap_or_default();
            pages.push(Page {
                number: index + 1,
                text,
            });
        }

        Ok(pages)
    })
}

fn file_url(path: &Path) -> Result<Retained<NSURL>> {
    let path = path
        .to_str()
        .with_context(|| format!("path is not valid UTF-8: {}", path.display()))?;
    Ok(NSURL::fileURLWithPath(&NSString::from_str(path)))
}
