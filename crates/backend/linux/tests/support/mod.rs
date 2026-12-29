//! Main-loop waits shared by the GTK tests.
//!
//! A wait is bounded by time. A count of non-blocking `MainContext::iteration`
//! turns measures no time: an idle loop runs thousands of them in a few
//! milliseconds, less than one frame-clock tick or X round trip, so under
//! machine load the count runs out before GTK has mapped the window or laid it
//! out. The test then fails, or skips without saying anything is wrong.

// Each test binary uses its own subset.
#![allow(dead_code)]

use std::time::{Duration, Instant};

use backend_linux::gtk4;

/// How long [`pump_until`] waits. Only a failing wait spends all of it.
pub const TIMEOUT: Duration = Duration::from_secs(10);

/// Run the default main loop until `done()` holds, for at most [`TIMEOUT`].
/// Returns whether it held.
pub fn pump_until(mut done: impl FnMut() -> bool) -> bool {
    let ctx = gtk4::glib::MainContext::default();
    let deadline = Instant::now() + TIMEOUT;
    loop {
        if done() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        // One source at a time, so `done` is seen as soon as it holds; sleep
        // only when nothing is ready.
        if !ctx.iteration(false) {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

/// Run the default main loop for `time`: for when there is no condition to
/// wait on (asserting that something did NOT happen).
pub fn pump_for(time: Duration) {
    let ctx = gtk4::glib::MainContext::default();
    let end = Instant::now() + time;
    while Instant::now() < end {
        if !ctx.iteration(false) {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}
