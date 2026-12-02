//! Web `Logger` and panic hook on web-glue: messages go to the browser's
//! `console`, each [`LogLevel`] mapped to the matching method (`debug` /
//! `info` / `warn` / `error`) so DevTools surfaces the native level
//! styling, filter chips and stack traces.

use runtime_shared::logging::{LogLevel, Logger};
use web_glue::string;

web_glue::import! {
    // level: 0 debug, 1 info, 2 warn, 3 error.
    fn js_console(level: u32, p: usize, l: usize) =
        "(v, p, l) => { const m = G.str(p, l); \
           if (v === 0) console.debug(m); else if (v === 1) console.info(m); \
           else if (v === 2) console.warn(m); else console.error(m); }";
    // What `console_error_panic_hook` printed: the message plus a JS stack,
    // which names the wasm frames (with the `name` section, their Rust
    // symbols) the panic unwound from.
    fn js_console_panic(p: usize, l: usize) =
        "(p, l) => { console.error(G.str(p, l) + '\\n\\nStack:\\n\\n' + new Error().stack + '\\n\\n'); }";
}

// Robot builds: uncaught JS errors and unhandled promise rejections, as one
// line each, for the Robot's `get_logs` (source `js-error`). `f` is a Rust
// closure taking that line. Each listener guards its own call: after a wasm
// abort the call can throw, and an error thrown from an `error` listener
// would be reported again.
#[cfg(feature = "robot")]
web_glue::import! {
    fn js_forward_errors(f: u32) =
        "(f) => { const cb = G.get(f); \
           const send = (m) => { try { cb(m); } catch (_) {} }; \
           window.addEventListener('error', (e) => send((e.message || 'error') + \
             (e.filename ? ' at ' + e.filename + ':' + e.lineno + ':' + e.colno : ''))); \
           window.addEventListener('unhandledrejection', (e) => { const r = e.reason; \
             send('unhandled rejection: ' + (r && r.stack ? r.stack : String(r))); }); }";
}

/// Forward the page's uncaught JS errors to the Robot's `get_logs`
/// (source `js-error`). An agent driving the page reads `get_logs`, not the
/// browser console, and a failure in JS glue or a rejected `fetch` promise
/// otherwise left no trace there.
#[cfg(feature = "robot")]
fn install_js_error_forwarding() {
    let forward = web_glue::Closure::new(|line: web_glue::JsValue| {
        if let Some(line) = line.as_string() {
            runtime_shared::robot::logs::push_nonblocking("js-error", &line);
        }
    })
    .into_js_value();
    unsafe { js_forward_errors(forward.raw()) }
}

/// Register this backend's logger with `runtime-core`. Idempotent —
/// first install wins. Hosts typically call this from the same
/// bootstrap that installs the scheduler and time source.
pub fn install_logger() {
    runtime_shared::logging::install_logger(Box::new(WebLogger));
}

/// Route Rust panics to `console.error` with a JS stack, and to the
/// Robot's `get_logs` (`runtime_shared::logging::record_panic`); in a Robot
/// build, forward uncaught JS errors there too — the boot's
/// replacement for `console_error_panic_hook::set_once`. Without a hook a
/// wasm32 panic message goes to the no-op stderr and the page only sees
/// `RuntimeError: unreachable`. Idempotent: installs once per thread.
pub fn install_panic_hook() {
    use std::sync::Once;
    static SET: Once = Once::new();
    SET.call_once(|| {
        std::panic::set_hook(Box::new(|info| {
            let msg = info.to_string();
            // Before the console: the Robot's `get_logs` is where an agent
            // driving the page looks, and the page keeps running after.
            runtime_shared::logging::record_panic(&msg);
            let (p, l) = string::abi(&msg);
            unsafe { js_console_panic(p, l) }
        }));
        #[cfg(feature = "robot")]
        install_js_error_forwarding();
    });
}

struct WebLogger;

impl Logger for WebLogger {
    fn log(&self, level: LogLevel, msg: &str) {
        let level = match level {
            LogLevel::Debug => 0,
            LogLevel::Info => 1,
            LogLevel::Warn => 2,
            LogLevel::Error => 3,
        };
        let (p, l) = string::abi(msg);
        unsafe { js_console(level, p, l) }
    }
}
