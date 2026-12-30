//! Windows: `ShellExecuteW` with the `open` verb, the shell's default
//! handler for the URL (the default browser for `http(s)`, the mail client
//! for `mailto:`).

use windows::core::PCWSTR;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

pub(crate) const SUPPORTED: bool = true;

/// A URL without a scheme has no page to resolve against here, and would
/// reach the system as a file path ([`crate::open`]).
pub(crate) const RESOLVES_RELATIVE: bool = false;

pub(crate) fn open(url: &str) {
    let wide: Vec<u16> = url.encode_utf16().chain(std::iter::once(0)).collect();
    let verb: Vec<u16> = "open".encode_utf16().chain(std::iter::once(0)).collect();
    let r = unsafe {
        ShellExecuteW(None, PCWSTR(verb.as_ptr()), PCWSTR(wide.as_ptr()), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL)
    };
    // A value <= 32 is an error (no handler for the scheme).
    if (r.0 as isize) <= 32 {
        crate::warn(&format!("[url-opener] open: no handler for {url} (ShellExecuteW {})", r.0 as isize));
    }
}
