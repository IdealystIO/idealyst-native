//! Open a URL in the system's default handler.
//!
//! [`open`] hands `url` to whatever the platform routes it to (the default
//! browser for `http(s)`, the mail client for `mailto:`, the app registered
//! for a custom scheme) and returns at once. There is no success signal:
//! not every platform reports one, so none does.
//!
//! This is the OS service behind `open_url`. Each backend's
//! `AppEnvOps::url_opener` calls [`open`], so the native backends and the
//! GPU shells running on the same OS open URLs the same way. Apps call
//! `open_url` / `open_url_in_place`, which also honour a test's capture
//! of external opens; this crate does not.
//!
//! | Target | Mechanism |
//! | --- | --- |
//! | macOS | `NSWorkspace openURL:` |
//! | iOS, tvOS | `UIApplication openURL:options:completionHandler:` |
//! | Android | an `ACTION_VIEW` intent on the `ndk-context` Context |
//! | Windows | `ShellExecuteW` with the `open` verb |
//! | Linux | `xdg-open` |
//! | web | `window.open(url, "_blank", "noopener")`; `location.assign` for `mailto:`, `tel:`, `sms:` |
//! | anything else | nothing: [`is_supported`] is false |

#![deny(missing_docs)]

#[cfg(target_arch = "wasm32")]
#[path = "web.rs"]
mod imp;

#[cfg(all(not(target_arch = "wasm32"), target_os = "macos"))]
#[path = "macos.rs"]
mod imp;

#[cfg(all(not(target_arch = "wasm32"), any(target_os = "ios", target_os = "tvos")))]
#[path = "ios.rs"]
mod imp;

#[cfg(all(not(target_arch = "wasm32"), target_os = "android"))]
#[path = "android.rs"]
mod imp;

#[cfg(all(not(target_arch = "wasm32"), target_os = "windows"))]
#[path = "windows.rs"]
mod imp;

#[cfg(all(not(target_arch = "wasm32"), target_os = "linux"))]
#[path = "linux.rs"]
mod imp;

#[cfg(all(
    not(target_arch = "wasm32"),
    not(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "tvos",
        target_os = "android",
        target_os = "windows",
        target_os = "linux"
    ))
))]
#[path = "unsupported.rs"]
mod imp;

/// Open `url` in the system's default handler for it. Fire-and-forget: a
/// URL nothing handles is logged as a warning where the platform says so,
/// and otherwise ignored. On Apple platforms and Android, call it on the main
/// thread, as every event handler runs.
///
/// A URL with no scheme (`/terms`, `\\host\share\setup.exe`, `C:\setup.exe`)
/// opens only on web, where the browser resolves it against the page. Everywhere else it
/// is refused with a warning: there is no page to resolve it against, and
/// `ShellExecuteW` and `xdg-open` take it for a file path and open, or run,
/// that file. A link's target reaches here as written (a link opens a
/// relative URL by default, for web), so this is the native half of that
/// rule.
pub fn open(url: &str) {
    if !opens(url) {
        warn(&format!("[url-opener] open: not opening `{url}`: without a scheme the system would take it for a file path"));
        return;
    }
    imp::open(url)
}

/// Whether [`open`] hands `url` to the system: one with a scheme, or any on
/// a target that resolves relative URLs (web). A one-letter scheme is a
/// drive letter (`C:\setup.exe`): no URI scheme is that short, and
/// `ShellExecuteW` runs the file.
fn opens(url: &str) -> bool {
    imp::RESOLVES_RELATIVE || runtime_shared::primitives::link::url_scheme(url).is_some_and(|s| s.len() > 1)
}

/// Report an open that did not happen, through the framework's logger
/// (stderr is lost on Android and in a browser).
fn warn(msg: &str) {
    runtime_shared::log(runtime_shared::LogLevel::Warn, msg);
}

/// Whether this target has a system handler to open URLs with.
pub const fn is_supported() -> bool {
    imp::SUPPORTED
}

#[cfg(test)]
mod tests {
    /// Every platform a backend runs on has an opener; a target without
    /// one would leave `open_url` a silent no-op there.
    #[test]
    fn every_backend_platform_has_an_opener() {
        let backend_os = cfg!(any(
            target_arch = "wasm32",
            target_os = "macos",
            target_os = "ios",
            target_os = "tvos",
            target_os = "android",
            target_os = "windows",
            target_os = "linux"
        ));
        assert_eq!(super::is_supported(), backend_os);
    }

    /// #4250: a markdown link to `\\host\share\setup.exe` reached
    /// `ShellExecuteW`, which ran it (and `xdg-open` opens a path it is
    /// given). A URL without a scheme is refused off the web; one with a
    /// scheme, any scheme an app opens on purpose, still goes through.
    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn regression_a_path_is_never_handed_to_the_system_as_a_url() {
        for path in ["\\\\host\\share\\setup.exe", "C:\\setup.exe", "c:/x", "/Applications/X.app", "terms", "", "./a:b"] {
            assert!(!super::opens(path), "{path:?}");
        }
        for url in ["https://x.dev", "mailto:a@b.co", "ms-settings:privacy", "myapp://open/x"] {
            assert!(super::opens(url), "{url:?}");
        }
    }
}
