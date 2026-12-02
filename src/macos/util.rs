//! Small helpers shared by the macOS extractors.

use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

use objc2_foundation::{NSDate, NSDefaultRunLoopMode, NSRunLoop};

/// Wait for a message while pumping the current run loop.
///
/// Speech callbacks are delivered on the main queue by default, so a plain
/// `recv()` would deadlock. Pumping also keeps temporary UI (TCC prompts) alive.
pub fn wait_for<T>(rx: &Receiver<T>, timeout: Duration) -> Option<T> {
    let deadline = Instant::now() + timeout;
    let run_loop = NSRunLoop::currentRunLoop();

    loop {
        match rx.try_recv() {
            Ok(value) => return Some(value),
            Err(TryRecvError::Disconnected) => return None,
            Err(TryRecvError::Empty) => {}
        }

        if Instant::now() >= deadline {
            return None;
        }

        let until = NSDate::dateWithTimeIntervalSinceNow(0.02);
        // SAFETY: The constant is a valid run loop mode provided by Foundation.
        run_loop.runMode_beforeDate(unsafe { NSDefaultRunLoopMode }, &until);
    }
}
