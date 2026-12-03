//! Open and reveal search results with the system's default handlers.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use objc2_app_kit::NSWorkspace;
use objc2_foundation::{NSArray, NSString, NSURL};

/// Open a file in whichever application owns its type.
pub fn open(path: &Path) -> Result<()> {
    let url = file_url(path)?;
    let workspace = NSWorkspace::sharedWorkspace();
    if !workspace.openURL(&url) {
        bail!("no application could open {}", path.display());
    }
    Ok(())
}

/// Show files in Finder with all of them selected.
pub fn reveal(paths: &[PathBuf]) -> Result<()> {
    if paths.is_empty() {
        return Ok(());
    }

    let urls = paths
        .iter()
        .map(|path| file_url(path))
        .collect::<Result<Vec<_>>>()?;
    let array = NSArray::from_retained_slice(&urls);
    NSWorkspace::sharedWorkspace().activateFileViewerSelectingURLs(&array);
    Ok(())
}

fn file_url(path: &Path) -> Result<objc2::rc::Retained<NSURL>> {
    let path = path.to_str().context("path is not valid UTF-8 for NSURL")?;
    Ok(NSURL::fileURLWithPath(&NSString::from_str(path)))
}
