//! Minimal FSEvents wrapper.
//!
//! One stream and one run-loop thread per watched folder. Events are coalesced
//! by FSEvents itself (latency) and forwarded to the daemon's refresh worker.
//! This module is the only place in the codebase with `unsafe`.

use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_void};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use fsevent_sys::core_foundation::{
    CFArrayAppendValue, CFArrayCreateMutable, CFRelease, CFRunLoopGetCurrent, CFRunLoopRef,
    CFRunLoopRun, CFRunLoopStop, CFStringCreateWithCString, kCFAllocatorDefault,
    kCFRunLoopDefaultMode, kCFStringEncodingUTF8, kCFTypeArrayCallBacks,
};
use fsevent_sys::{
    FSEventStreamContext, FSEventStreamCreate, FSEventStreamCreateFlags, FSEventStreamInvalidate,
    FSEventStreamRelease, FSEventStreamScheduleWithRunLoop, FSEventStreamStart, FSEventStreamStop,
    kFSEventStreamCreateFlagFileEvents, kFSEventStreamCreateFlagNoDefer,
    kFSEventStreamCreateFlagWatchRoot, kFSEventStreamEventFlagEventIdsWrapped,
    kFSEventStreamEventFlagItemIsDir, kFSEventStreamEventFlagKernelDropped,
    kFSEventStreamEventFlagMustScanSubDirs, kFSEventStreamEventFlagRootChanged,
    kFSEventStreamEventFlagUserDropped, kFSEventStreamEventIdSinceNow,
};

pub const LATENCY_SECONDS: f64 = 0.5;

/// A coalesced refresh request. `full_scan` means FSEvents dropped or wrapped
/// events, or a directory changed, so per-path reconciliation is unsafe.
#[derive(Debug)]
pub struct Batch {
    pub folder: PathBuf,
    pub paths: Vec<PathBuf>,
    pub event_id: u64,
    pub full_scan: bool,
}

struct StreamContext {
    folder: PathBuf,
    sender: Sender<Batch>,
    stop: Arc<AtomicBool>,
}

pub struct Watcher {
    stop: Arc<AtomicBool>,
    run_loop: Arc<Mutex<Option<usize>>>,
    handle: Option<JoinHandle<()>>,
}

impl Watcher {
    pub fn start(folder: &Path, since: Option<u64>, sender: Sender<Batch>) -> Result<Self> {
        let folder = folder.to_path_buf();
        let stop = Arc::new(AtomicBool::new(false));
        let run_loop = Arc::new(Mutex::new(None));
        let stop_thread = Arc::clone(&stop);
        let run_loop_thread = Arc::clone(&run_loop);
        let (ready_tx, ready_rx) = mpsc::channel();
        let handle = std::thread::spawn(move || {
            let ready = ready_tx.clone();
            if let Err(err) = run_stream(
                &folder,
                since.unwrap_or(kFSEventStreamEventIdSinceNow),
                sender,
                stop_thread,
                run_loop_thread,
                ready_tx,
            ) {
                let _ = ready.send(Err(format!("{err:#}")));
            }
        });

        match ready_rx.recv_timeout(Duration::from_secs(5)) {
            Ok(Ok(())) => Ok(Self {
                stop,
                run_loop,
                handle: Some(handle),
            }),
            Ok(Err(err)) => {
                let _ = handle.join();
                bail!("could not watch folder: {err}");
            }
            Err(_) => {
                stop.store(true, Ordering::Relaxed);
                bail!("timed out starting the folder watcher");
            }
        }
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(pointer) = *self.run_loop.lock().unwrap() {
            // CFRunLoopStop is safe from another thread.
            unsafe { CFRunLoopStop(pointer as CFRunLoopRef) };
        }
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.stop();
    }
}

fn run_stream(
    folder: &Path,
    since: u64,
    sender: Sender<Batch>,
    stop: Arc<AtomicBool>,
    run_loop_slot: Arc<Mutex<Option<usize>>>,
    ready: Sender<Result<(), String>>,
) -> Result<()> {
    let path = CString::new(folder.to_string_lossy().as_bytes())
        .context("watched folder path is not valid C string")?;
    let cf_path = unsafe {
        CFStringCreateWithCString(kCFAllocatorDefault, path.as_ptr(), kCFStringEncodingUTF8)
    };
    if cf_path.is_null() {
        bail!("could not create CFString for {}", folder.display());
    }

    let paths =
        unsafe { CFArrayCreateMutable(kCFAllocatorDefault, 1, &kCFTypeArrayCallBacks as *const _) };
    if paths.is_null() {
        unsafe { CFRelease(cf_path) };
        bail!("could not create CFArray for {}", folder.display());
    }
    unsafe {
        CFArrayAppendValue(paths, cf_path);
        CFRelease(cf_path);
    }

    let mut context = Box::new(StreamContext {
        folder: folder.to_path_buf(),
        sender,
        stop: Arc::clone(&stop),
    });
    let stream_context = FSEventStreamContext {
        version: 0,
        info: &mut *context as *mut StreamContext as *mut c_void,
        retain: None,
        release: None,
        copy_description: None,
    };
    let flags = kFSEventStreamCreateFlagFileEvents
        | kFSEventStreamCreateFlagWatchRoot
        | kFSEventStreamCreateFlagNoDefer;
    let stream = unsafe {
        FSEventStreamCreate(
            kCFAllocatorDefault,
            callback,
            &stream_context,
            paths,
            since,
            LATENCY_SECONDS,
            flags as FSEventStreamCreateFlags,
        )
    };
    if stream.is_null() {
        unsafe { CFRelease(paths) };
        bail!("could not create FSEvents stream for {}", folder.display());
    }

    let run_loop = unsafe { CFRunLoopGetCurrent() };
    *run_loop_slot.lock().unwrap() = Some(run_loop as usize);
    unsafe {
        FSEventStreamScheduleWithRunLoop(stream, run_loop, kCFRunLoopDefaultMode);
    }
    if unsafe { FSEventStreamStart(stream) } == 0 {
        unsafe {
            FSEventStreamInvalidate(stream);
            FSEventStreamRelease(stream);
            CFRelease(paths);
        }
        bail!("could not start FSEvents stream for {}", folder.display());
    }

    // FSEventStreamStart succeeded; the caller may now return the watcher.
    let _ = ready.send(Ok(()));
    if !stop.load(Ordering::Relaxed) {
        unsafe { CFRunLoopRun() };
    }

    unsafe {
        FSEventStreamStop(stream);
        FSEventStreamInvalidate(stream);
        FSEventStreamRelease(stream);
        CFRelease(paths);
    }
    Ok(())
}

/// Ignore noisy events from hidden files and directories that the indexer
/// always excludes. `.findsideignore` changes are handled before this check.
fn ignored_event_path(path: &Path) -> bool {
    path.components().any(|component| {
        let Some(name) = component.as_os_str().to_str() else {
            return false;
        };
        name.starts_with('.')
            || name.starts_with("~$")
            || matches!(name, "node_modules" | "target" | "dist" | "DerivedData")
    })
}

extern "C" fn callback(
    _stream: fsevent_sys::FSEventStreamRef,
    info: *mut c_void,
    count: usize,
    paths: *mut c_void,
    flags: *const fsevent_sys::FSEventStreamEventFlags,
    ids: *const fsevent_sys::FSEventStreamEventId,
) {
    if info.is_null() || paths.is_null() || flags.is_null() || ids.is_null() {
        return;
    }
    let context = unsafe { &*(info as *const StreamContext) };
    if context.stop.load(Ordering::Relaxed) {
        return;
    }

    let paths = paths as *const *const c_char;
    let mut changed = Vec::with_capacity(count);
    let mut full_scan = false;
    let mut event_id = 0;
    for index in 0..count {
        let event_flags = unsafe { *flags.add(index) };
        let dropped = event_flags
            & (kFSEventStreamEventFlagMustScanSubDirs
                | kFSEventStreamEventFlagUserDropped
                | kFSEventStreamEventFlagKernelDropped
                | kFSEventStreamEventFlagEventIdsWrapped
                | kFSEventStreamEventFlagRootChanged)
            != 0;
        if dropped {
            full_scan = true;
        }

        let pointer = unsafe { *paths.add(index) };
        if pointer.is_null() {
            continue;
        }
        let path = PathBuf::from(
            unsafe { CStr::from_ptr(pointer) }
                .to_string_lossy()
                .as_ref(),
        );
        if path.as_os_str().is_empty() {
            continue;
        }
        if path.file_name().and_then(|name| name.to_str()) == Some(".findsideignore") {
            full_scan = true;
            changed.push(path);
            continue;
        }
        if ignored_event_path(&path) {
            continue;
        }
        if event_flags & kFSEventStreamEventFlagItemIsDir != 0 {
            full_scan = true;
        }
        changed.push(path);
        event_id = event_id.max(unsafe { *ids.add(index) });
    }

    let _ = context.sender.send(Batch {
        folder: context.folder.clone(),
        paths: changed,
        event_id,
        full_scan,
    });
}
