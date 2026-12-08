use std::path::Path;

use anyhow::{Context, Result};
use calamine::{Reader, open_workbook_auto};
use objc2::AnyThread;
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::AnyObject;
use objc2_app_kit::{
    NSAttributedStringDocumentFormats, NSAttributedStringDocumentReadingOptionKey,
};
use objc2_foundation::{NSAttributedString, NSDictionary, NSString, NSURL};

/// Read `.doc`, `.docx`, `.odt`, and `.rtf` through AppKit's native document readers.
pub fn read_word_processing(path: &Path) -> Result<String> {
    autoreleasepool(|_| {
        let url = file_url(path)?;
        let options: Retained<NSDictionary<NSAttributedStringDocumentReadingOptionKey, AnyObject>> =
            NSDictionary::new();

        // SAFETY: AppKit parses the file; a parse failure is returned as NSError.
        let text = unsafe {
            NSAttributedString::initWithURL_options_documentAttributes_error(
                NSAttributedString::alloc(),
                &url,
                &options,
                None,
            )
        }
        .map_err(|err| {
            anyhow::anyhow!(
                "AppKit could not read document: {}",
                err.localizedDescription()
            )
        })?;

        Ok(text.string().to_string())
    })
}

/// One non-empty spreadsheet row, with enough provenance to show where a
/// content match came from.
pub struct SheetRow {
    pub sheet: String,
    /// 1-based row number in the sheet's native coordinates.
    pub row: u32,
    pub text: String,
}

/// Read `.xlsx`, `.xls`, and `.ods` with calamine; macOS has no native text API for these.
pub fn read_spreadsheet(path: &Path) -> Result<Vec<SheetRow>> {
    let mut workbook = open_workbook_auto(path)
        .with_context(|| format!("calamine could not open {}", path.display()))?;

    let mut rows = Vec::new();
    for sheet in workbook.sheet_names().to_owned() {
        let range = workbook
            .worksheet_range(&sheet)
            .map_err(|err| anyhow::anyhow!("sheet {sheet}: {err:?}"))?;
        let start_row = range.start().map(|(row, _)| row).unwrap_or(0);

        for (offset, row) in range.rows().enumerate() {
            let line = row
                .iter()
                .map(|cell| cell.to_string())
                .collect::<Vec<_>>()
                .join("\t");
            if !line.trim().is_empty() {
                rows.push(SheetRow {
                    sheet: sheet.clone(),
                    row: start_row + offset as u32 + 1,
                    text: line,
                });
            }
        }
    }

    Ok(rows)
}

fn file_url(path: &Path) -> Result<Retained<NSURL>> {
    let path = path
        .to_str()
        .with_context(|| format!("path is not valid UTF-8: {}", path.display()))?;
    Ok(NSURL::fileURLWithPath(&NSString::from_str(path)))
}
