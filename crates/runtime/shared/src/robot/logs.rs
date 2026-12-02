//! Log capture for the robot.
//!
//! Four sources feed a shared ring buffer:
//!
//! 1. **The framework log macros** — `log_debug!` / `log_info!` /
//!    `log_warn!` / `log_error!` (and `logging::log`) record every
//!    line here with source `"log"` and text `"[LEVEL] msg"`, on every
//!    backend, in addition to the platform logger (`console.*` on web).
//!
//! 2. **Panics** — each backend's panic hook passes its report to
//!    [`crate::logging::record_panic`], recorded with source `"panic"`
//!    ([`push_panic`]). On web a panic aborts the wasm call but the page
//!    keeps running, so without this an agent driving it saw a click do
//!    nothing and no error anywhere `get_logs` reaches.
//!
//!    On web, uncaught JS errors and unhandled promise rejections are
//!    recorded too (source `js-error`, `backend_web::install_panic_hook`).
//!
//! 3. **Direct calls** — framework / backend code calls
//!    [`push`] (or the [`robot_log!`] macro) to record a structured
//!    log entry under its own source label.
//!
//! 4. **Stdout / stderr capture** — opt-in, and no backend installs a
//!    [`LogCapture`] today, so raw `println!` / `eprintln!` output is NOT
//!    captured anywhere. When [`start_stdio_capture`] is
//!    called early in startup, the platform's stdout and stderr file
//!    descriptors are spliced through a pipe. A background thread
//!    reads from the pipe, splits on newlines, pushes each line into
//!    the ring buffer, AND writes the bytes back to the original
//!    fd (so the Xcode console / terminal still shows them).
//!
//!    This catches anything that goes through stdio — Rust's
//!    `eprintln!` / `println!`, C `printf`, iOS `NSLog`'s mirror to
//!    stderr on the simulator, etc.
//!
//! The bridge dispatches `get_logs` to [`recent`] / [`since`].

use std::collections::VecDeque;
use std::sync::Mutex;

const MAX_ENTRIES: usize = 4096;

/// A single captured log line.
#[derive(Clone, Debug)]
pub struct LogEntry {
    /// Milliseconds since UNIX epoch.
    pub timestamp_ms: u64,
    /// Where the entry came from: "stdout", "stderr", or a label
    /// supplied by [`push`] (e.g. "ios", "framework", "robot").
    pub source: String,
    /// The line content (no trailing newline).
    pub text: String,
}

static BUFFER: Mutex<VecDeque<LogEntry>> = Mutex::new(VecDeque::new());

/// The first panic's report, kept apart from the ring buffer so neither
/// `clear_logs` nor 4096 later lines lose it: the app's state is suspect
/// from that panic on, and the bridge's `health` verb says so.
static FIRST_PANIC: Mutex<Option<String>> = Mutex::new(None);

/// The first panic this process reported (see [`push_panic`]), if any.
pub fn first_panic() -> Option<String> {
    FIRST_PANIC.lock().ok().and_then(|p| p.clone())
}

/// Push a structured log entry into the buffer. The framework /
/// backend uses this to record events that aren't otherwise emitted
/// via stdout / stderr.
pub fn push(source: impl Into<String>, text: impl Into<String>) {
    let entry = LogEntry {
        timestamp_ms: now_ms(),
        source: source.into(),
        text: text.into(),
    };
    if let Ok(mut buf) = BUFFER.lock() {
        buf.push_back(entry);
        while buf.len() > MAX_ENTRIES {
            buf.pop_front();
        }
    }
    // Live-update subscribers should see the new log line.
    super::bump_revision();
}

/// Record a panic's report under source `"panic"`, so `get_logs` shows
/// why the app stopped answering. Called from inside a panic hook: it
/// takes the buffer with `try_lock`, because the panic may have been
/// raised while this thread held it (a `push` mid-way), and blocking
/// there would hang the hook instead of reporting. A report that finds
/// the buffer held is dropped — the platform log still has it.
pub fn push_panic(report: &str) {
    if let Ok(mut first) = FIRST_PANIC.try_lock() {
        if first.is_none() {
            *first = Some(report.to_string());
        }
    }
    push_nonblocking("panic", report);
}

/// [`push`] for a caller that must never block: a panic hook, or a JS
/// listener that can run after a wasm abort left the buffer locked. Drops
/// the entry if the buffer is held. Not for ordinary logging — on a native
/// backend another thread holding the buffer would drop the line.
pub fn push_nonblocking(source: &str, text: &str) {
    let entry = LogEntry { timestamp_ms: now_ms(), source: source.into(), text: text.to_string() };
    if let Ok(mut buf) = BUFFER.try_lock() {
        buf.push_back(entry);
        while buf.len() > MAX_ENTRIES {
            buf.pop_front();
        }
    }
    super::bump_revision();
}

/// Return the N most recent entries.
pub fn recent(limit: usize) -> Vec<LogEntry> {
    let buf = match BUFFER.lock() {
        Ok(b) => b,
        Err(_) => return Vec::new(),
    };
    let start = buf.len().saturating_sub(limit);
    buf.iter().skip(start).cloned().collect()
}

/// Return all entries with `timestamp_ms > since`. Useful for
/// polling: pass the last seen timestamp to get just new lines.
pub fn since(since_ms: u64) -> Vec<LogEntry> {
    let buf = match BUFFER.lock() {
        Ok(b) => b,
        Err(_) => return Vec::new(),
    };
    buf.iter()
        .filter(|e| e.timestamp_ms > since_ms)
        .cloned()
        .collect()
}

/// Drop all entries from the buffer.
pub fn clear() {
    if let Ok(mut buf) = BUFFER.lock() {
        buf.clear();
    }
}

/// Convenience macro: `robot_log!(source, "fmt {}", arg)`.
#[macro_export]
macro_rules! robot_log {
    ($source:expr, $($arg:tt)*) => {{
        $crate::robot::logs::push($source, format!($($arg)*));
    }};
}

// =============================================================================
// Stdio capture — backend-provided
// =============================================================================

/// Backend-supplied stdio capturer. The active backend implements
/// this against its platform's stdio facility (POSIX pipe + dup2 on
/// unix-derived backends; equivalent mechanisms elsewhere) and
/// registers an instance via [`install_log_capture`] at init.
///
/// Implementations should call [`push`] with `"stdout"` / `"stderr"`
/// as the source for each captured line. They are also responsible
/// for mirroring bytes back to the original fd so the platform's
/// console (Xcode, adb logcat, terminal) still shows them.
pub trait LogCapture: Send + Sync {
    /// Begin capturing stdout and stderr. Idempotent — backends
    /// should make repeated calls no-ops.
    fn start_stdio_capture(&self);
}

static LOG_CAPTURE: std::sync::OnceLock<Box<dyn LogCapture>> =
    std::sync::OnceLock::new();

/// Register the active backend's log capturer. First call wins;
/// subsequent calls are silently ignored.
pub fn install_log_capture(capture: Box<dyn LogCapture>) {
    let _ = LOG_CAPTURE.set(capture);
}

/// Begin capturing stdout and stderr through the installed
/// [`LogCapture`] backend. Without one, this is a no-op — direct
/// [`push`] calls still work, but `eprintln!` / `println!` output
/// won't reach the robot buffer.
///
/// Call this once at app startup, BEFORE any logging happens, so
/// the redirection is in place before the first write.
pub fn start_stdio_capture() {
    if let Some(c) = LOG_CAPTURE.get() {
        c.start_stdio_capture();
    }
}

/// Entry timestamp, ms since the Unix epoch.
///
/// wasm32 reads the core wall clock (`js Date`, installed by the web
/// backend's bootstrap before the robot relay dials out):
/// `SystemTime::now()` panics on `wasm32-unknown-unknown`, so the
/// first `push` / `robot_log!` in a web robot build would abort the app
/// (regression: `tests/robot_logs_web.rs`). Native keeps
/// `SystemTime`, which is real there and — unlike the core wall clock,
/// which reads 0 until `mount` installs a source — already correct for
/// lines captured before mount.
fn now_ms() -> u64 {
    #[cfg(target_arch = "wasm32")]
    {
        crate::time::epoch_millis().max(0) as u64
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        use std::time::{SystemTime, UNIX_EPOCH};
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A panic raised while this thread holds the buffer (mid-`push`) must
    /// not hang the panic hook that reports it: `push_panic` gives up on a
    /// held buffer instead of blocking.
    #[test]
    fn push_panic_never_blocks_on_a_held_buffer() {
        {
            let _held = BUFFER.lock().unwrap();
            push_panic("logs::tests::held marker");
        }
        assert!(recent(MAX_ENTRIES).iter().all(|e| e.text != "logs::tests::held marker"));
        push_panic("logs::tests::free marker");
        let hit = recent(MAX_ENTRIES).into_iter().find(|e| e.text == "logs::tests::free marker");
        assert_eq!(hit.map(|e| e.source), Some("panic".to_string()));
        // The first panic outlives clearing the log.
        clear();
        assert!(first_panic().is_some(), "the first panic is kept");
        let first = first_panic().unwrap();
        push_panic("logs::tests::later marker");
        assert_eq!(first_panic().unwrap(), first, "a later panic does not replace it");
    }
}
