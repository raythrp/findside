//! Optional Microsoft Word rendering for accurate DOCX pagination.
//!
//! Findside's AppKit DOCX reader can recover text but approximates rendered
//! page breaks. Microsoft Word, when installed, can render a temporary copy to
//! PDF; Findside then uses its normal PDF text + scanned-page OCR pipeline.
//! Nothing in this module requires Word: `render_docx_to_pdf` returns
//! `Ok(None)` when it is unavailable.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};

const RENDER_TIMEOUT: Duration = Duration::from_secs(300);
const POLL_INTERVAL: Duration = Duration::from_millis(50);
const WORD_APP: &str = "/Applications/Microsoft Word.app";
const WORD_BUNDLE_ID: &str = "com.microsoft.Word";

static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(1);
/// One Microsoft Word instance serves all concurrently indexed folders; keep
/// rendered-document conversions serialized to avoid targeting the wrong doc.
static DOCX_RENDER_MUTEX: Mutex<()> = Mutex::new(());

/// Temporary PDF plus its owned temporary directory.
pub struct RenderedPdf {
    pub pdf_path: PathBuf,
    _temp_dir: TempDir,
}

/// Create + remove a temporary directory. Source documents are never written.
pub(crate) struct TempDir {
    path: PathBuf,
}

impl TempDir {
    pub(crate) fn new(label: &str) -> Result<Self> {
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

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// Render `.docx` to a temporary PDF using local Microsoft Word, if available.
pub fn render_docx_to_pdf(path: &Path) -> Result<Option<RenderedPdf>> {
    if !microsoft_word_installed() {
        return Ok(None);
    }

    let _render_guard = DOCX_RENDER_MUTEX
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let temp = TempDir::new("docx-render")?;
    let source_copy = temp.path().join("input.docx");
    let pdf_path = temp.path().join("rendered.pdf");
    std::fs::copy(path, &source_copy).with_context(|| {
        format!(
            "could not copy {} for rendered document extraction",
            path.display()
        )
    })?;

    render_with_microsoft_word(&source_copy, &pdf_path)?;
    if !pdf_path.is_file() {
        bail!("Microsoft Word did not create rendered PDF output");
    }
    if std::fs::metadata(&pdf_path)?.len() == 0 {
        bail!("Microsoft Word created an empty rendered PDF");
    }

    Ok(Some(RenderedPdf {
        pdf_path,
        _temp_dir: temp,
    }))
}

fn microsoft_word_installed() -> bool {
    if !Path::new("/usr/bin/osascript").is_file() {
        return false;
    }

    let mut locations = vec![PathBuf::from(WORD_APP)];
    if let Some(home) = dirs::home_dir() {
        locations.push(home.join("Applications").join("Microsoft Word.app"));
    }
    if locations.iter().any(|path| path.is_dir()) {
        return true;
    }

    // Resolve by bundle id as a fallback for Office installed in a custom
    // location. LaunchServices check does not require launching Word itself.
    let output = std::process::Command::new("/usr/bin/osascript")
        .arg("-e")
        .arg(format!("id of application id \"{WORD_BUNDLE_ID}\""))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output();
    matches!(output, Ok(output) if output.status.success())
}

fn render_with_microsoft_word(source_copy: &Path, output_pdf: &Path) -> Result<()> {
    const SCRIPT: &str = r#"
on run argv
    set inputPath to item 1 of argv
    set outputPath to item 2 of argv
    set openedDoc to missing value
    try
        with timeout of 300 seconds
            tell application id "com.microsoft.Word"
                set display alerts to alerts none
                open POSIX file inputPath read only true confirm conversions false add to recent files false
                delay 1
                set openedDoc to active document
                save as openedDoc file name outputPath file format format PDF
                close openedDoc saving no
                set openedDoc to missing value
            end tell
        end timeout
    on error errMessage number errNumber
        try
            if openedDoc is not missing value then
                tell application id "com.microsoft.Word" to close openedDoc saving no
            end if
        end try
        error errMessage number errNumber
    end try
end run
"#;

    let source_copy_str = source_copy
        .to_str()
        .with_context(|| format!("non-UTF-8 temporary path: {}", source_copy.display()))?;
    let output_pdf_str = output_pdf
        .to_str()
        .with_context(|| format!("non-UTF-8 temporary path: {}", output_pdf.display()))?;

    let script_path = source_copy
        .parent()
        .context("rendered DOCX temporary source has no parent directory")?
        .join("render-docx.applescript");
    std::fs::write(&script_path, SCRIPT).with_context(|| {
        format!(
            "could not write temporary AppleScript {}",
            script_path.display()
        )
    })?;

    let mut command = std::process::Command::new("/usr/bin/osascript");
    command
        .arg(script_path)
        .arg(source_copy_str)
        .arg(output_pdf_str)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped());

    run_with_timeout(command, RENDER_TIMEOUT).context("Microsoft Word rendering failed")
}

fn run_with_timeout(mut command: std::process::Command, timeout: Duration) -> Result<()> {
    let mut child = command.spawn().context("could not launch osascript")?;
    let started = Instant::now();

    loop {
        if let Some(status) = child.try_wait().context("could not wait for osascript")? {
            let mut message = String::new();
            if let Some(mut stderr) = child.stderr.take() {
                use std::io::Read;
                let _ = stderr.read_to_string(&mut message);
            }
            if status.success() {
                return Ok(());
            }
            let message = message.trim();
            if message.is_empty() {
                bail!("osascript exited with {status}");
            }
            bail!("osascript exited with {status}: {message}");
        }

        if started.elapsed() >= timeout {
            let _ = child.kill();
            let _ = child.wait();
            close_temp_document(); // Best effort; close only renderer-owned input.
            bail!("timed out after {} seconds", timeout.as_secs());
        }

        fn close_temp_document() {
            const CLEANUP_TIMEOUT: Duration = Duration::from_secs(5);
            const SCRIPT: &str = r#"
with timeout of 5 seconds
    tell application id "com.microsoft.Word"
        try
            if exists document "input.docx" then close document "input.docx" saving no
        end try
    end tell
end timeout
"#;

            let Ok(mut child) = std::process::Command::new("/usr/bin/osascript")
                .arg("-e")
                .arg(SCRIPT)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
            else {
                return;
            };

            let started = Instant::now();
            while started.elapsed() < CLEANUP_TIMEOUT {
                match child.try_wait() {
                    Ok(Some(_)) | Err(_) => return,
                    Ok(None) => std::thread::sleep(POLL_INTERVAL),
                }
            }
            let _ = child.kill();
            let _ = child.wait();
        }

        std::thread::sleep(POLL_INTERVAL);
    }
}
