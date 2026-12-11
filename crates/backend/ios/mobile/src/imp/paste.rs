//! `on_paste` for `text_input` (`IdealystTextField`) and `text_area`
//! (`IdealystTextView`).
//!
//! Both classes override `canPerformAction:withSender:` and `paste:`. A
//! `UITextField` / `UITextView` offers Paste only when the pasteboard holds
//! text, so a field with `on_paste` also offers it while the pasteboard
//! holds an image or a URL ([`runtime_shared::paste::offers_paste`];
//! `clipboard::has_files` only detects, so it shows no "Allow Paste"
//! prompt). Its `paste:` then reads the pasteboard's files and image
//! through the clipboard SDK (`clipboard::files`, the read every backend on
//! iOS shares; a user's Paste is what lets an app read it without the
//! prompt). The handler runs first; UIKit's own paste then inserts the
//! text, unless there is none or the handler skipped it.

use objc2::runtime::{AnyObject, Sel};
use objc2::sel;

use runtime_shared::PasteHandler;

/// Make pastes read `pasteboard` (a `UIPasteboard`, retained by the
/// caller for as long as it is set; null restores the general one). For
/// the simulator tests only: a read of the general pasteboard that isn't a
/// user's Paste asks "Allow Paste", which a headless test process can't
/// answer, so the read never returns. A named pasteboard never asks.
#[doc(hidden)]
pub fn use_pasteboard_for_tests(pasteboard: *mut AnyObject) {
    clipboard::use_pasteboard_for_tests(pasteboard.cast());
}

/// Whether the field offers `action` (`canPerformAction:withSender:`):
/// UIKit's answer, widened for Paste when the field has `on_paste`.
pub(crate) fn offers(native: bool, action: Sel, has_handler: bool) -> bool {
    if action != sel!(paste:) || native || !has_handler {
        return native;
    }
    runtime_shared::paste::offers_paste(native, has_handler, clipboard::has_files())
}

/// Hand the pasteboard's images and files to `handler`; whether UIKit's own
/// `paste:` should still run (to insert the text).
pub(crate) fn deliver(handler: Option<&PasteHandler>) -> bool {
    let Some(handler) = handler else { return true };
    let files = clipboard::files();
    if files.is_empty() {
        // Text only, or a copied web link: UIKit pastes it as text.
        return true;
    }
    let has_text = clipboard::has_text();
    runtime_shared::paste::deliver(&**handler, files, has_text) && has_text
}
