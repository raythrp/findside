//! Native-free-pagination fallback for DOCX embedded images.
//!
//! Word-rendered DOCX extraction remains preferred because it knows actual
//! rendered page numbers. When rendering is unavailable, extract embedded
//! images and OCR them in package order. Recognized image content is reported
//! as `embedded image N`, never mislabeled as a rendered page number.

use std::path::Path;

use anyhow::{Context, Result};

use super::docx_render::TempDir;

#[derive(Debug)]
pub struct EmbeddedImageText {
    pub number: usize,
    pub text: String,
}

pub fn ocr_embedded_images(path: &Path) -> Result<Vec<EmbeddedImageText>> {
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

    let temp = TempDir::new("docx-embedded-ocr")?;
    let mut output = Vec::new();
    for (package_index, name) in media_names.iter().enumerate() {
        let number = package_index + 1;
        let extension = Path::new(name)
            .extension()
            .and_then(|extension| extension.to_str())
            .unwrap_or("png")
            .to_ascii_lowercase();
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

        let lines = crate::macos::ocr::recognize(&image_path)
            .with_context(|| format!("could not OCR embedded image {name}"))?;
        let text = lines
            .into_iter()
            .map(|line| line.text)
            .collect::<Vec<_>>()
            .join("\n");
        if !text.trim().is_empty() {
            output.push(EmbeddedImageText { number, text });
        }
    }

    Ok(output)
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
        "png" | "jpg" | "jpeg" | "tif" | "tiff" | "gif" | "bmp" | "webp" | "heic" | "heif"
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
    fn filters_only_supported_embedded_images() {
        assert!(is_supported_embedded_image("word/media/image1.png"));
        assert!(is_supported_embedded_image("word/media/image2.JPEG"));
        assert!(!is_supported_embedded_image("word/media/image3.emf"));
        assert!(!is_supported_embedded_image("word/media/image4.wmf"));
        assert!(!is_supported_embedded_image("ppt/media/image1.png"));
        assert!(!is_supported_embedded_image("word/media/"));
    }
}
