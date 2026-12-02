//! File classification by extension.
//!
//! M0 only needs to route a path to the right extractor. UTI-based classification
//! arrives in M1, where the scanner needs it for whole-tree walks.

use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Text,
    Pdf,
    WordProcessing,
    Spreadsheet,
    Image,
    Audio,
    Video,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Text => "text",
            Kind::Pdf => "pdf",
            Kind::WordProcessing => "office",
            Kind::Spreadsheet => "office",
            Kind::Image => "image",
            Kind::Audio => "audio",
            Kind::Video => "video",
        }
    }
}

pub fn classify(path: &Path) -> Option<Kind> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    Some(match ext.as_str() {
        "txt" | "md" | "markdown" | "csv" | "json" | "toml" | "yaml" | "yml" | "log" | "rs"
        | "py" | "js" | "ts" | "html" | "htm" | "xml" | "sh" | "swift" | "c" | "h" | "cpp"
        | "go" | "java" => Kind::Text,
        "pdf" => Kind::Pdf,
        "doc" | "docx" | "odt" | "rtf" | "wordml" => Kind::WordProcessing,
        "xls" | "xlsx" | "ods" => Kind::Spreadsheet,
        "png" | "jpg" | "jpeg" | "heic" | "tif" | "tiff" | "bmp" | "gif" | "webp" => Kind::Image,
        "m4a" | "mp3" | "wav" | "aiff" | "aif" | "caf" | "flac" | "ogg" => Kind::Audio,
        "mp4" | "mov" | "m4v" => Kind::Video,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_known_extensions_case_insensitively() {
        assert_eq!(classify(Path::new("a.TXT")), Some(Kind::Text));
        assert_eq!(classify(Path::new("a.Pdf")), Some(Kind::Pdf));
        assert_eq!(classify(Path::new("a.docx")), Some(Kind::WordProcessing));
        assert_eq!(classify(Path::new("a.xlsx")), Some(Kind::Spreadsheet));
        assert_eq!(classify(Path::new("a.HEIC")), Some(Kind::Image));
        assert_eq!(classify(Path::new("a.m4a")), Some(Kind::Audio));
        assert_eq!(classify(Path::new("a.MOV")), Some(Kind::Video));
    }

    #[test]
    fn rejects_unknown_and_extensionless_paths() {
        assert_eq!(classify(Path::new("README")), None);
        assert_eq!(classify(Path::new("archive.zip")), None);
        assert_eq!(classify(Path::new("notes.ppt")), None);
    }
}
