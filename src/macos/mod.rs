pub mod actions;
pub mod audio;
pub mod docx;
pub mod docx_render;
pub mod media;
pub mod ocr;
pub mod office;
pub mod pdf;
pub mod picker;
pub mod util;
pub mod video;

use anyhow::{Context, Result};
use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};

/// Initialize AppKit once on the main thread.
///
/// TCC prompts (Speech) and `NSOpenPanel` both need a live `NSApplication`;
/// a plain CLI process has none unless it asks for the shared instance.
pub fn init_app() -> Result<()> {
    let mtm = MainThreadMarker::new().context("AppKit must be initialized on the main thread")?;
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    Ok(())
}
