//! `on_paste` for `text_input` (`IdealystTextField`) and `text_area`
//! (`IdealystTextView`).
//!
//! Both classes override `canPerformAction:withSender:` and `paste:`. A
//! `UITextField` / `UITextView` offers Paste only when the pasteboard holds
//! text, so a field with `on_paste` also offers it while the pasteboard
//! holds an image or a URL ([`runtime_shared::paste::offers_paste`];
//! `hasImages` / `hasURLs` only detect, so they show no "Allow Paste"
//! prompt). Its `paste:` then reads `UIPasteboard` (a user's Paste is what
//! lets an app read it without the prompt): file URLs as paths, else the
//! image's PNG or JPEG data, else `UIImage` re-encoded as PNG
//! ([`runtime_shared::paste::clipboard_files`]). The handler runs first;
//! UIKit's own paste then inserts the text, unless there is none or the
//! handler skipped it.

use objc2::runtime::{AnyObject, Sel};
use objc2::{class, msg_send, sel};
use std::ffi::CStr;
use std::os::raw::c_char;

use runtime_shared::PasteHandler;

extern "C" {
    /// UIKit's `UIImagePNGRepresentation(UIImage *) -> NSData *`.
    fn UIImagePNGRepresentation(image: *mut AnyObject) -> *mut AnyObject;
}

thread_local! {
    /// The pasteboard a test reads instead of the general one
    /// ([`use_pasteboard_for_tests`]).
    static TEST_PASTEBOARD: std::cell::Cell<*mut AnyObject> = const { std::cell::Cell::new(std::ptr::null_mut()) };
}

/// The pasteboard a paste reads: the general one, or a test's.
unsafe fn general() -> *mut AnyObject {
    let test = TEST_PASTEBOARD.with(|p| p.get());
    if !test.is_null() {
        return test;
    }
    msg_send![class!(UIPasteboard), generalPasteboard]
}

/// Make pastes read `pasteboard` (a `UIPasteboard`, retained by the
/// caller for as long as it is set; null restores the general one). For
/// the simulator tests only: a read of the general pasteboard that isn't a
/// user's Paste asks "Allow Paste", which a headless test process can't
/// answer, so the read never returns. A named pasteboard never asks.
#[doc(hidden)]
pub fn use_pasteboard_for_tests(pasteboard: *mut AnyObject) {
    TEST_PASTEBOARD.with(|p| p.set(pasteboard));
}

/// Whether the field offers `action` (`canPerformAction:withSender:`):
/// UIKit's answer, widened for Paste when the field has `on_paste`.
pub(crate) fn offers(native: bool, action: Sel, has_handler: bool) -> bool {
    if action != sel!(paste:) || native || !has_handler {
        return native;
    }
    let has_files = unsafe {
        let pb = general();
        if pb.is_null() {
            false
        } else {
            let images: bool = msg_send![pb, hasImages];
            let urls: bool = msg_send![pb, hasURLs];
            images || urls
        }
    };
    runtime_shared::paste::offers_paste(native, has_handler, has_files)
}

/// Hand the pasteboard's images and files to `handler`; whether UIKit's own
/// `paste:` should still run (to insert the text).
pub(crate) fn deliver(handler: Option<&PasteHandler>) -> bool {
    let Some(handler) = handler else { return true };
    unsafe {
        let pb = general();
        if pb.is_null() {
            return true;
        }
        let images: bool = msg_send![pb, hasImages];
        let urls: bool = msg_send![pb, hasURLs];
        if !images && !urls {
            return true;
        }
        let paths = if urls { file_paths(pb) } else { Vec::new() };
        let files = runtime_shared::paste::clipboard_files(paths, || if images { image(pb) } else { None });
        if files.is_empty() {
            // A copied web link: UIKit pastes it as text.
            return true;
        }
        let has_text: bool = msg_send![pb, hasStrings];
        runtime_shared::paste::deliver(&**handler, files, has_text) && has_text
    }
}

unsafe fn file_paths(pb: *mut AnyObject) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    let urls: *mut AnyObject = msg_send![pb, URLs];
    if urls.is_null() {
        return out;
    }
    let count: usize = msg_send![urls, count];
    for i in 0..count {
        let url: *mut AnyObject = msg_send![urls, objectAtIndex: i];
        if url.is_null() {
            continue;
        }
        let is_file: bool = msg_send![url, isFileURL];
        if !is_file {
            continue;
        }
        let path: *mut AnyObject = msg_send![url, path];
        if path.is_null() {
            continue;
        }
        let utf8: *const c_char = msg_send![path, UTF8String];
        if !utf8.is_null() {
            out.push(std::path::PathBuf::from(CStr::from_ptr(utf8).to_string_lossy().into_owned()));
        }
    }
    out
}

unsafe fn ns_string(s: &CStr) -> *mut AnyObject {
    msg_send![class!(NSString), stringWithUTF8String: s.as_ptr()]
}

unsafe fn bytes_of(data: *mut AnyObject) -> Option<Vec<u8>> {
    if data.is_null() {
        return None;
    }
    let len: usize = msg_send![data, length];
    let ptr: *const std::ffi::c_void = msg_send![data, bytes];
    if ptr.is_null() || len == 0 {
        return None;
    }
    Some(std::slice::from_raw_parts(ptr as *const u8, len).to_vec())
}

/// The pasteboard image: its PNG or JPEG data as copied, else the `UIImage`
/// (HEIC from Photos, anything else) re-encoded as PNG.
unsafe fn image(pb: *mut AnyObject) -> Option<(&'static str, Vec<u8>)> {
    for (uti, mime) in [(c"public.png", "image/png"), (c"public.jpeg", "image/jpeg")] {
        let data: *mut AnyObject = msg_send![pb, dataForPasteboardType: ns_string(uti)];
        if let Some(bytes) = bytes_of(data) {
            return Some((mime, bytes));
        }
    }
    let image: *mut AnyObject = msg_send![pb, image];
    if image.is_null() {
        return None;
    }
    bytes_of(UIImagePNGRepresentation(image)).map(|b| ("image/png", b))
}
