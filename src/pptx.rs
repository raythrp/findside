//! PPTX text extraction.
//!
//! A `.pptx` is a ZIP of XML parts. Slide text lives in `<a:t>` runs inside the
//! `ppt/slides/slideN.xml` parts, which is simple enough to read with a small
//! streaming parser instead of pulling in an Office suite.

use std::fs::File;
use std::io::Read;
use std::path::Path;

use anyhow::{Context, Result};
use quick_xml::Reader;
use quick_xml::events::Event;
use zip::ZipArchive;

pub fn extract(path: &Path) -> Result<String> {
    let file = File::open(path).with_context(|| format!("could not open {}", path.display()))?;
    let mut archive = ZipArchive::new(file)
        .with_context(|| format!("{} is not a valid PPTX package", path.display()))?;

    let mut slides = Vec::new();
    for index in 0..archive.len() {
        let mut entry = archive
            .by_index(index)
            .with_context(|| format!("could not read entry {index} of {}", path.display()))?;
        let name = entry.name()?.into_owned();
        let Some(number) = slide_number(&name) else {
            continue;
        };

        let mut xml = String::new();
        entry
            .read_to_string(&mut xml)
            .with_context(|| format!("could not read {name}"))?;
        let text = slide_text(&xml)?;
        if !text.trim().is_empty() {
            slides.push((number, text));
        }
    }

    slides.sort_by_key(|(number, _)| *number);
    let mut output = String::new();
    for (number, text) in slides {
        output.push_str(&format!("## Slide {number}\n{text}\n\n"));
    }
    Ok(output)
}

/// Return the slide number for `ppt/slides/slideN.xml`, ignoring related parts.
fn slide_number(name: &str) -> Option<u32> {
    let rest = name.strip_prefix("ppt/slides/slide")?;
    let digits = rest.strip_suffix(".xml")?;
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

/// Collect text runs, one line per paragraph.
fn slide_text(xml: &str) -> Result<String> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(false);

    let mut output = String::new();
    let mut in_text = false;
    let mut buffer = Vec::new();

    loop {
        match reader.read_event_into(&mut buffer) {
            Ok(Event::Start(event)) => {
                if event.name().as_ref() == "a:t" {
                    in_text = true;
                }
            }
            Ok(Event::Text(event)) if in_text => {
                output.push_str(&event.xml10_content());
            }
            Ok(Event::GeneralRef(event)) if in_text => {
                if let Some(character) = event.resolve_char_ref()? {
                    output.push(character);
                } else if let Some(value) = quick_xml::escape::resolve_predefined_entity(&event) {
                    output.push_str(value);
                }
            }
            Ok(Event::End(event)) => match event.name().as_ref() {
                "a:t" => in_text = false,
                "a:p" => output.push('\n'),
                _ => {}
            },
            Ok(Event::Eof) => break,
            Err(err) => {
                return Err(anyhow::anyhow!("invalid slide XML: {err}"));
            }
            _ => {}
        }
        buffer.clear();
    }

    Ok(output.trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_runs_and_paragraph_breaks() {
        let xml = r#"<p:sld><a:p><a:r><a:t>Hello</a:t></a:r><a:r><a:t> world</a:t></a:r></a:p>
            <a:p><a:r><a:t>Second &amp; last</a:t></a:r></a:p></p:sld>"#;
        assert_eq!(slide_text(xml).unwrap(), "Hello world\nSecond & last");
    }

    #[test]
    fn numbers_only_direct_slide_parts() {
        assert_eq!(slide_number("ppt/slides/slide12.xml"), Some(12));
        assert_eq!(slide_number("ppt/slides/_rels/slide1.xml.rels"), None);
        assert_eq!(slide_number("ppt/slides/slide.xml"), None);
        assert_eq!(slide_number("ppt/slideMasters/slideMaster1.xml"), None);
    }
}
