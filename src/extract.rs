//! File classification by extension.
//!
//! M0 only needed to route a path to the right extractor. UTI-based
//! classification arrives later, where the scanner needs it for whole-tree
//! walks with files that have no usable extension.

use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Text,
    Pdf,
    WordProcessing,
    Spreadsheet,
    Presentation,
    Image,
    Audio,
    Video,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Text => "text",
            Kind::Pdf => "pdf",
            Kind::WordProcessing | Kind::Spreadsheet | Kind::Presentation => "office",
            Kind::Image => "image",
            Kind::Audio => "audio",
            Kind::Video => "video",
        }
    }

    pub fn is_media(self) -> bool {
        matches!(self, Kind::Audio | Kind::Video)
    }

    /// Stable value stored in the database.
    pub fn key(self) -> &'static str {
        match self {
            Kind::Text => "text",
            Kind::Pdf => "pdf",
            Kind::WordProcessing => "word",
            Kind::Spreadsheet => "sheet",
            Kind::Presentation => "slides",
            Kind::Image => "image",
            Kind::Audio => "audio",
            Kind::Video => "video",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Some(match key {
            "text" => Kind::Text,
            "pdf" => Kind::Pdf,
            "word" => Kind::WordProcessing,
            "sheet" => Kind::Spreadsheet,
            "slides" => Kind::Presentation,
            "image" => Kind::Image,
            "audio" => Kind::Audio,
            "video" => Kind::Video,
            _ => return None,
        })
    }
}

pub fn classify(path: &Path) -> Option<Kind> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    Some(match ext.as_str() {
        "txt" | "md" | "markdown" | "csv" | "tsv" | "json" | "toml" | "yaml" | "yml" | "log"
        | "rs" | "py" | "js" | "ts" | "tsx" | "jsx" | "html" | "htm" | "xml" | "sh" | "swift"
        | "c" | "h" | "cpp" | "hpp" | "go" | "java" | "kt" | "rb" | "php" | "css" | "scss" => {
            Kind::Text
        }
        "pdf" => Kind::Pdf,
        "doc" | "docx" | "odt" | "rtf" | "wordml" => Kind::WordProcessing,
        "xls" | "xlsx" | "ods" => Kind::Spreadsheet,
        "pptx" => Kind::Presentation,
        "png" | "jpg" | "jpeg" | "heic" | "heif" | "tif" | "tiff" | "bmp" | "gif" | "webp" => {
            Kind::Image
        }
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
        assert_eq!(classify(Path::new("a.pptx")), Some(Kind::Presentation));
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

    #[test]
    fn database_keys_are_distinct_and_round_trip() {
        let kinds = [
            Kind::Text,
            Kind::Pdf,
            Kind::WordProcessing,
            Kind::Spreadsheet,
            Kind::Presentation,
            Kind::Image,
            Kind::Audio,
            Kind::Video,
        ];
        let mut keys = kinds.map(Kind::key).to_vec();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), kinds.len());

        for kind in kinds {
            assert_eq!(Kind::from_key(kind.key()), Some(kind));
        }
    }
}
