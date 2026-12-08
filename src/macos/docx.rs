//! Native DOCX embedded-image extraction and OCR.
//!
//! Findside reads native Word text separately. For image-only and mixed DOCX,
//! extract supported embedded `word/media/*` images (and PDFs embedded in EMF)
//! and run existing on-device OCR. Recognized image content is reported as
//! `embedded image N`, never mislabeled as a rendered page number.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};

static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Debug)]
pub struct EmbeddedImageText {
    pub number: usize,
    pub text: String,
}

/// Create + remove a temporary directory. Source documents are never written.
struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Result<Self> {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let id = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "findside-{label}-{}-{nanos}-{id}",
            std::process::id()
        ));
        std::fs::create_dir_all(&path)
            .with_context(|| format!("could not create temporary directory {}", path.display()))?;
        Ok(Self { path })
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

pub fn ocr_embedded_images(path: &Path) -> Result<Vec<EmbeddedImageText>> {
    ocr_embedded_images_with_progress(path, |_, _| {})
}

pub fn ocr_embedded_images_with_progress(
    path: &Path,
    mut progress: impl FnMut(usize, usize),
) -> Result<Vec<EmbeddedImageText>> {
    let file = std::fs::File::open(path)
        .with_context(|| format!("could not open DOCX package {}", path.display()))?;
    let mut archive = zip::ZipArchive::new(file)
        .with_context(|| format!("{} is not a valid DOCX package", path.display()))?;

    let mut media_names = Vec::new();
    for index in 0..archive.len() {
        let entry = archive
            .by_index(index)
            .with_context(|| format!("could not read DOCX entry {index}"))?;
        let name = entry.name()?.into_owned();
        if is_supported_embedded_image(&name) {
            media_names.push(name);
        }
    }
    media_names.sort();
    let total = media_names.len();
    progress(0, total);

    let temp = TempDir::new("docx-embedded-ocr")?;
    let mut output = Vec::new();
    for (package_index, name) in media_names.iter().enumerate() {
        let number = package_index + 1;
        let extension = Path::new(name)
            .extension()
            .and_then(|extension| extension.to_str())
            .unwrap_or("png")
            .to_ascii_lowercase();

        let text = if extension == "emf" {
            let mut bytes = Vec::new();
            {
                let mut input = archive
                    .by_name(name)
                    .with_context(|| format!("could not read embedded image {name}"))?;
                std::io::Read::read_to_end(&mut input, &mut bytes)
                    .with_context(|| format!("could not extract embedded image {name}"))?;
            }

            let Some(pdf_bytes) = extract_embedded_pdf_from_emf(&bytes) else {
                progress(package_index + 1, total);
                continue;
            };
            let pdf_path = temp.path().join(format!("image-{number}.pdf"));
            std::fs::write(&pdf_path, pdf_bytes).with_context(|| {
                format!("could not create temporary PDF {}", pdf_path.display())
            })?;
            let pages = crate::macos::pdf::extract(&pdf_path)
                .with_context(|| format!("could not read PDF embedded in EMF {name}"))?;
            pages
                .into_iter()
                .map(|page| page.text)
                .collect::<Vec<_>>()
                .join("\n")
        } else {
            let image_path = temp.path().join(format!("image-{number}.{extension}"));
            {
                let mut input = archive
                    .by_name(name)
                    .with_context(|| format!("could not read embedded image {name}"))?;
                let mut image = std::fs::File::create(&image_path).with_context(|| {
                    format!("could not create temporary image {}", image_path.display())
                })?;
                std::io::copy(&mut input, &mut image)
                    .with_context(|| format!("could not extract embedded image {name}"))?;
            }

            let lines = crate::macos::ocr::recognize_without_language_detection(&image_path)
                .with_context(|| format!("could not OCR embedded image {name}"))?;
            lines
                .into_iter()
                .map(|line| line.text)
                .collect::<Vec<_>>()
                .join("\n")
        };

        if !text.trim().is_empty() {
            output.push(EmbeddedImageText { number, text });
        }
        progress(package_index + 1, total);
    }

    Ok(output)
}

/// Some Office EMF files wrap a complete rendered PDF. Extract it natively;
/// plain EMF vector/raster metafiles without an embedded PDF are skipped.
fn extract_embedded_pdf_from_emf(data: &[u8]) -> Option<Vec<u8>> {
    let start = find_subslice(data, b"%PDF", false)?;
    let relative_end = find_subslice(&data[start..], b"%%EOF", true)?;
    let end = start + relative_end;
    Some(data[start..end + b"%%EOF".len()].to_vec())
}

fn find_subslice(haystack: &[u8], needle: &[u8], reverse: bool) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    if reverse {
        (0..=haystack.len() - needle.len())
            .rev()
            .find(|&index| &haystack[index..index + needle.len()] == needle)
    } else {
        (0..=haystack.len() - needle.len())
            .find(|&index| &haystack[index..index + needle.len()] == needle)
    }
}

fn is_supported_embedded_image(name: &str) -> bool {
    if !name.starts_with("word/media/") || name.ends_with('/') {
        return false;
    }
    let extension = Path::new(name)
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    matches!(
        extension.as_str(),
        "png" | "jpg" | "jpeg" | "tif" | "tiff" | "gif" | "bmp" | "webp" | "heic" | "heif" | "emf"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_docx_images_are_ocrd_without_a_renderer() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/scanned-sample.docx");
        let images = ocr_embedded_images(&path).unwrap();
        assert!(
            images
                .iter()
                .any(|image| image.text.contains("Findside scanned PDF test needle")),
            "embedded image output: {images:?}"
        );
    }

    #[test]
    fn embedded_image_progress_is_reported_in_order() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/scanned-sample.docx");
        let mut events = Vec::new();
        let output = ocr_embedded_images_with_progress(&path, |done, total| {
            events.push((done, total));
        })
        .unwrap();
        assert!(!output.is_empty());
        assert_eq!(events.first(), Some(&(0, 1)));
        assert_eq!(events.last(), Some(&(1, 1)));
        assert!(events.windows(2).all(|pair| pair[0].0 <= pair[1].0));
    }

    #[test]
    fn filters_only_supported_embedded_images() {
        assert!(is_supported_embedded_image("word/media/image1.png"));
        assert!(is_supported_embedded_image("word/media/image2.JPEG"));
        assert!(is_supported_embedded_image("word/media/image3.emf"));
        assert!(!is_supported_embedded_image("word/media/image4.wmf"));
        assert!(!is_supported_embedded_image("ppt/media/image1.png"));
        assert!(!is_supported_embedded_image("word/media/"));
    }

    #[test]
    fn extracts_complete_pdf_payload_from_emf() {
        let mut emf = b"prefix%PDF-1.7\nbody\n%%EOF\0suffix".to_vec();
        let extracted = extract_embedded_pdf_from_emf(&emf).unwrap();
        assert_eq!(extracted, b"%PDF-1.7\nbody\n%%EOF");
        emf.clear();
    }

    #[test]
    fn no_embedded_pdf_returns_none() {
        assert!(extract_embedded_pdf_from_emf(b"plain EMF").is_none());
        assert!(extract_embedded_pdf_from_emf(b"%PDF no EOF").is_none());
    }
}
