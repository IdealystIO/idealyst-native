//! Platform-agnostic logging.
//!
//! [`Logger`] is a single-method trait the active backend implements:
//! "emit a leveled message through whatever the host platform
//! considers its log channel." Hosts register an impl via
//! [`install_logger`] at init.
//!
//! Without an installed logger, [`log`] falls back to [`StderrLogger`]
//! — a platform-agnostic default that writes `[LEVEL] msg` to stderr.
//! There is deliberately **no `#[cfg(target_arch)]` branch** in core:
//! `eprintln!` is a std API and std maps stderr per target, so the
//! same call surfaces in terminal hosts / `cargo test` runs on native
//! and silently discards on `wasm32-unknown-unknown` (whose std stderr
//! is a no-op sink that returns `Ok` on write — it never panics). The
//! web backend installs a `console.{debug,info,warn,error}`-backed
//! logger early during bootstrap, so on web the fallback is never
//! reached from app code.
//!
//! # Pattern parallel
//!
//! Matches [`crate::scheduling`] / [`crate::time`]: trait + `OnceLock`
//! registry + free functions for author code. The Backend trait
//! itself stays free of cross-cutting concerns.

use std::sync::OnceLock;

/// Severity of a log message. Mapped per-backend to whatever native
/// channel matches (`console.debug` vs `console.error` on web, NSLog
/// level on Apple platforms, `__android_log_print` priority on
/// Android, etc.).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum LogLevel {
    Debug,
    Info,
    Warn,
    Error,
}

impl LogLevel {
    /// Short uppercase tag used by the native fallback (`[INFO]
    /// msg`). Backends emitting through a real channel typically
    /// ignore this and dispatch per-level instead.
    pub fn tag(self) -> &'static str {
        match self {
            LogLevel::Debug => "DEBUG",
            LogLevel::Info => "INFO",
            LogLevel::Warn => "WARN",
            LogLevel::Error => "ERROR",
        }
    }
}

/// Backend-supplied log sink. Implementations should be cheap and
/// non-panicking — author code may invoke this from animation
/// callbacks, drop handlers, and error-recovery paths where a panic
/// would compound the original problem.
pub trait Logger: Send + Sync {
    fn log(&self, level: LogLevel, msg: &str);
}

/// Default [`Logger`] for hosts that haven't installed one. Emits
/// `[LEVEL] msg` to stderr via `eprintln!` so terminal hosts and
/// `cargo test` runs still surface messages with zero config.
///
/// Platform-agnostic by construction — this is why core needs no
/// `#[cfg(target_arch)]` to handle it. `eprintln!` is a std API and
/// std maps stderr per target: a real terminal on native, a no-op
/// sink (write returns `Ok`, never panics) on
/// `wasm32-unknown-unknown`. Backends with a richer native channel
/// (web `console.*`, Apple `NSLog`, Android `__android_log_print`)
/// install their own [`Logger`], which wins via the
/// first-install-wins `OnceLock` in [`install_logger`].
pub struct StderrLogger;

impl Logger for StderrLogger {
    fn log(&self, level: LogLevel, msg: &str) {
        eprintln!("[{}] {}", level.tag(), msg);
    }
}

static LOGGER: OnceLock<Box<dyn Logger>> = OnceLock::new();

/// Process-wide fallback used until a backend installs its own
/// [`Logger`]. Routes through [`StderrLogger`] so the no-logger path
/// is expressed via the same `Logger` abstraction backends implement
/// — not an ad-hoc platform branch.
const DEFAULT_LOGGER: StderrLogger = StderrLogger;

/// Register the active backend's logger. First call wins; subsequent
/// calls are silently ignored. Backends typically call this from the
/// same bootstrap sequence as [`crate::scheduling::install_scheduler`]
/// and [`crate::time::install_time_source`].
pub fn install_logger(logger: Box<dyn Logger>) {
    let _ = LOGGER.set(logger);
}

/// Returns `true` if a backend has installed a real logger. Author
/// code rarely needs this — the [`log`] free function handles the
/// uninstalled case — but it's useful for tests that want to assert
/// the bootstrap wired everything up.
pub fn is_logger_installed() -> bool {
    LOGGER.get().is_some()
}

/// Emit `msg` at `level`. Uses the installed [`Logger`] if present;
/// otherwise routes through the [`DEFAULT_LOGGER`] ([`StderrLogger`]).
/// The per-level macros ([`log_debug!`], [`log_info!`], [`log_warn!`],
/// [`log_error!`]) are the ergonomic entry points and support
/// `format!`-style argument lists; call this function directly when
/// you already have a `&str` in hand.
pub fn log(level: LogLevel, msg: &str) {
    match LOGGER.get() {
        Some(l) => l.log(level, msg),
        None => DEFAULT_LOGGER.log(level, msg),
    }
    // Robot builds also record the line for the bridge's `get_logs`.
    // The platform logger alone never reached that buffer: web logs to
    // `console.*`, and no backend installs the stdio capture that would
    // have picked stderr up on native — so `log_info!` from app code was
    // invisible to `get_logs` everywhere (regression:
    // `regression_log_macros_reach_robot_get_logs`). Recorded here, once,
    // rather than per backend logger, so every backend behaves the same.
    #[cfg(feature = "robot")]
    crate::robot::logs::push("log", format!("[{}] {}", level.tag(), msg));
}

/// Hand a panic's report to the framework's log consumers beyond the
/// platform log: in a Robot build, the `get_logs` buffer (source
/// `"panic"`). Every backend's panic hook calls this alongside its own
/// platform output (`console.error` on web, NSLog on Apple). Safe to call
/// from inside a panic hook — it never blocks.
pub fn record_panic(report: &str) {
    #[cfg(feature = "robot")]
    crate::robot::logs::push_panic(report);
    #[cfg(not(feature = "robot"))]
    let _ = report;
}

/// Emit a `Debug`-level message. Accepts `format!`-style arguments.
#[macro_export]
macro_rules! log_debug {
    ($($t:tt)*) => {
        $crate::logging::log($crate::logging::LogLevel::Debug, &format!($($t)*))
    };
}

/// Emit an `Info`-level message. Accepts `format!`-style arguments.
#[macro_export]
macro_rules! log_info {
    ($($t:tt)*) => {
        $crate::logging::log($crate::logging::LogLevel::Info, &format!($($t)*))
    };
}

/// Emit a `Warn`-level message. Accepts `format!`-style arguments.
#[macro_export]
macro_rules! log_warn {
    ($($t:tt)*) => {
        $crate::logging::log($crate::logging::LogLevel::Warn, &format!($($t)*))
    };
}

/// Emit an `Error`-level message. Accepts `format!`-style arguments.
#[macro_export]
macro_rules! log_error {
    ($($t:tt)*) => {
        $crate::logging::log($crate::logging::LogLevel::Error, &format!($($t)*))
    };
}

#[cfg(test)]
mod tests {
    //! `LOGGER` is a process-wide `OnceLock`, so we can only install
    //! one logger per test binary. The tests below share a single
    //! capturing logger; ordering is unspecified, so each assertion
    //! filters by a unique marker rather than relying on absolute
    //! indices.
    //!
    //! The `log()` fallback (`DEFAULT_LOGGER`) cannot be exercised
    //! through `log()` here in the same binary because installing the
    //! capturing logger permanently shadows it. Instead,
    //! `stderr_logger_does_not_panic` drives [`StderrLogger`] directly
    //! — the type the fallback routes through — which is what proves
    //! the no-`#[cfg]` default is safe to call on every target.
    use super::*;
    use std::sync::Mutex;

    static CAPTURED: Mutex<Vec<(LogLevel, String)>> = Mutex::new(Vec::new());

    struct CapturingLogger;
    impl Logger for CapturingLogger {
        fn log(&self, level: LogLevel, msg: &str) {
            CAPTURED.lock().unwrap().push((level, msg.to_string()));
        }
    }

    fn ensure_installed() {
        // First test to run wins; subsequent calls are no-ops.
        install_logger(Box::new(CapturingLogger));
    }

    fn drain_matching(marker: &str) -> Vec<(LogLevel, String)> {
        let mut buf = CAPTURED.lock().unwrap();
        let (matched, rest): (Vec<_>, Vec<_>) =
            buf.drain(..).partition(|(_, m)| m.contains(marker));
        *buf = rest;
        matched
    }

    #[test]
    fn stderr_logger_does_not_panic() {
        // The `log()` no-logger fallback routes through this. It must
        // be callable on every target without a `#[cfg]` guard — on
        // native it writes to stderr, on wasm32 std's stderr sink
        // discards the write (returns `Ok`) rather than panicking.
        // Exercising the type directly sidesteps the OnceLock (which a
        // prior test may have filled with the capturing logger).
        let logger = StderrLogger;
        logger.log(LogLevel::Debug, "logging::tests::stderr_logger_does_not_panic");
        logger.log(LogLevel::Error, "logging::tests::stderr_logger_does_not_panic");
    }

    /// `log_info!` from app code never reached the robot's `get_logs`
    /// buffer on any backend: only the platform logger saw it.
    #[cfg(feature = "robot")]
    #[test]
    fn regression_log_macros_reach_robot_get_logs() {
        ensure_installed();
        crate::log_info!("logging::tests::reach_get_logs marker={}", 7);
        // The buffer is process-wide and other tests push into it, so
        // match by marker instead of clearing.
        let hits: Vec<_> = crate::robot::logs::recent(4096)
            .into_iter()
            .filter(|e| e.text.contains("reach_get_logs marker=7"))
            .collect();
        assert_eq!(hits.len(), 1, "expected one robot log entry, got {hits:?}");
        assert_eq!(hits[0].source, "log");
        assert_eq!(hits[0].text, "[INFO] logging::tests::reach_get_logs marker=7");
        // The platform logger still receives it, unchanged.
        assert_eq!(drain_matching("reach_get_logs").len(), 1);
    }

    #[test]
    fn level_tag_strings() {
        // The fallback path's format helper — uppercase, no padding,
        // no level-specific punctuation.
        assert_eq!(LogLevel::Debug.tag(), "DEBUG");
        assert_eq!(LogLevel::Info.tag(), "INFO");
        assert_eq!(LogLevel::Warn.tag(), "WARN");
        assert_eq!(LogLevel::Error.tag(), "ERROR");
    }

    #[test]
    fn install_logger_is_idempotent_first_wins() {
        ensure_installed();
        assert!(is_logger_installed());

        struct Other;
        impl Logger for Other {
            fn log(&self, _: LogLevel, _: &str) {
                panic!("the second install should be silently ignored");
            }
        }
        install_logger(Box::new(Other));

        // If `Other` had won the race, this would panic.
        log(LogLevel::Info, "logging::tests::install_logger_is_idempotent_first_wins marker");
        let got = drain_matching("install_logger_is_idempotent_first_wins");
        assert_eq!(got.len(), 1, "expected exactly one capture, got {got:?}");
    }

    #[test]
    fn log_free_function_forwards_level_and_message_verbatim() {
        ensure_installed();
        log(LogLevel::Warn, "logging::tests::forwards_verbatim marker payload");
        let got = drain_matching("forwards_verbatim");
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].0, LogLevel::Warn);
        assert_eq!(got[0].1, "logging::tests::forwards_verbatim marker payload");
    }

    #[test]
    fn level_macros_dispatch_to_matching_level() {
        ensure_installed();
        crate::log_debug!("logging::tests::macros_match_level debug={}", 1);
        crate::log_info!("logging::tests::macros_match_level info={}", 2);
        crate::log_warn!("logging::tests::macros_match_level warn={}", 3);
        crate::log_error!("logging::tests::macros_match_level error={}", 4);

        let got = drain_matching("macros_match_level");
        assert_eq!(got.len(), 4, "expected 4 captures, got {got:?}");

        // Order isn't guaranteed across parallel tests but within a
        // single test body all four calls run sequentially on the
        // same thread, so the capture order matches the call order.
        assert_eq!(got[0].0, LogLevel::Debug);
        assert!(got[0].1.ends_with("debug=1"));
        assert_eq!(got[1].0, LogLevel::Info);
        assert!(got[1].1.ends_with("info=2"));
        assert_eq!(got[2].0, LogLevel::Warn);
        assert!(got[2].1.ends_with("warn=3"));
        assert_eq!(got[3].0, LogLevel::Error);
        assert!(got[3].1.ends_with("error=4"));
    }

    #[test]
    fn level_equality_is_value_based() {
        // `LogLevel` is `Copy + Eq` — the macros rely on this so a
        // backend can use `match level { … }` without taking
        // ownership.
        let a = LogLevel::Info;
        let b = LogLevel::Info;
        assert_eq!(a, b);
        assert_ne!(LogLevel::Debug, LogLevel::Info);
    }
}
