use std::path::PathBuf;

use anyhow::{Context, Result};
use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy, NSModalResponseOK, NSOpenPanel};
use objc2_foundation::NSString;

/// Present the system folder picker and return the selected directory.
pub fn choose_folder() -> Result<Option<PathBuf>> {
    let mtm = MainThreadMarker::new().context("the folder picker must run on the main thread")?;
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    app.activate();

    let panel = NSOpenPanel::openPanel(mtm);
    panel.setCanChooseFiles(false);
    panel.setCanChooseDirectories(true);
    panel.setAllowsMultipleSelection(false);
    panel.setResolvesAliases(true);
    panel.setMessage(Some(&NSString::from_str(
        "Choose a folder for findside to index",
    )));
    panel.setPrompt(Some(&NSString::from_str("Index")));

    if panel.runModal() != NSModalResponseOK {
        return Ok(None);
    }

    let urls = panel.URLs();
    if urls.count() == 0 {
        return Ok(None);
    }

    let url = urls.objectAtIndex(0);
    let path = url
        .path()
        .context("the selected folder has no filesystem path")?;
    Ok(Some(PathBuf::from(path.to_string())))
}
