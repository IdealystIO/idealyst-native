//! Apple clipboard backend — iOS `UIPasteboard`, macOS `NSPasteboard`.
//!
//! Both are reached through the Obj-C runtime (`objc2` `msg_send`), no
//! typed framework crate. The general pasteboard is a process-wide
//! singleton, so we hold a raw pointer to it without retaining (the same
//! approach the `storage` SDK uses for `NSUserDefaults`).
//!
//! - **iOS / tvOS**: `[UIPasteboard generalPasteboard]`, read `.string`
//!   (`string` selector → `NSString*`), write `setString:`.
//! - **macOS**: `[NSPasteboard generalPasteboard]`, read
//!   `stringForType:NSPasteboardTypeString`, write by `clearContents`
//!   then `setString:forType:NSPasteboardTypeString`. macOS requires the
//!   clear+declare dance because a pasteboard write replaces *all*
//!   representations and must first reset the change count.
//!
//! Compile-checked only ⚠️ — not hardware-verified on an Apple device.

use objc2::runtime::AnyObject;
use objc2::{class, msg_send};
use objc2_foundation::NSString;
use std::ffi::CStr;
use std::os::raw::c_char;

use crate::ClipboardError;

/// The uniform type a copied web page's HTML is on the pasteboard as.
const HTML_UTI: &str = "public.html";

/// Convert an `NSString*` (id) to a Rust `String` via `UTF8String`.
/// `None` for a null pointer (e.g. an empty pasteboard) — matching the
/// crate's "no text → `None`" contract.
unsafe fn nsstring_to_string(s: *mut AnyObject) -> Option<String> {
    if s.is_null() {
        return None;
    }
    let utf8: *const c_char = msg_send![s, UTF8String];
    if utf8.is_null() {
        return None;
    }
    Some(CStr::from_ptr(utf8).to_string_lossy().into_owned())
}

// --- iOS / tvOS: UIPasteboard --------------------------------------------

#[cfg(any(target_os = "ios", target_os = "tvos"))]
pub(crate) async fn set_text(text: &str) -> Result<(), ClipboardError> {
    let text = text.to_string();
    unsafe {
        let pasteboard: *mut AnyObject =
            msg_send![class!(UIPasteboard), generalPasteboard];
        if pasteboard.is_null() {
            return Err(ClipboardError::Backend(
                "UIPasteboard generalPasteboard was nil".into(),
            ));
        }
        let value = NSString::from_str(&text);
        let _: () = msg_send![pasteboard, setString: &*value];
    }
    Ok(())
}

#[cfg(any(target_os = "ios", target_os = "tvos"))]
pub(crate) async fn text() -> Result<Option<String>, ClipboardError> {
    unsafe {
        let pasteboard: *mut AnyObject =
            msg_send![class!(UIPasteboard), generalPasteboard];
        if pasteboard.is_null() {
            return Err(ClipboardError::Backend(
                "UIPasteboard generalPasteboard was nil".into(),
            ));
        }
        // `string` returns nil when there's no string representation.
        let value: *mut AnyObject = msg_send![pasteboard, string];
        Ok(nsstring_to_string(value))
    }
}

// --- macOS: NSPasteboard --------------------------------------------------

/// `NSPasteboardTypeString` — the UTI for plain-text pasteboard items
/// (`"public.utf8-plain-text"`). We pass the type as an `NSString` to the
/// `forType:` selectors. Using the literal UTI avoids linking the
/// `NSPasteboardTypeString` symbol.
#[cfg(target_os = "macos")]
const NS_PASTEBOARD_TYPE_STRING: &str = "public.utf8-plain-text";

#[cfg(target_os = "macos")]
pub(crate) async fn set_text(text: &str) -> Result<(), ClipboardError> {
    let text = text.to_string();
    unsafe {
        let pasteboard: *mut AnyObject =
            msg_send![class!(NSPasteboard), generalPasteboard];
        if pasteboard.is_null() {
            return Err(ClipboardError::Backend(
                "NSPasteboard generalPasteboard was nil".into(),
            ));
        }
        // A write must first reset the pasteboard (bumps the change count
        // and drops the prior owner's representations) or `setString:` is
        // a no-op. This is the documented NSPasteboard contract.
        let _: i64 = msg_send![pasteboard, clearContents];
        let value = NSString::from_str(&text);
        let ty = NSString::from_str(NS_PASTEBOARD_TYPE_STRING);
        let ok: bool = msg_send![pasteboard, setString: &*value, forType: &*ty];
        if !ok {
            return Err(ClipboardError::Backend(
                "NSPasteboard setString:forType: returned NO".into(),
            ));
        }
    }
    Ok(())
}

#[cfg(target_os = "macos")]
pub(crate) async fn text() -> Result<Option<String>, ClipboardError> {
    unsafe {
        let pasteboard: *mut AnyObject = mac_files::general();
        if pasteboard.is_null() {
            return Err(ClipboardError::Backend(
                "NSPasteboard generalPasteboard was nil".into(),
            ));
        }
        let ty = NSString::from_str(NS_PASTEBOARD_TYPE_STRING);
        // `stringForType:` returns nil when there's no string of that type.
        let value: *mut AnyObject = msg_send![pasteboard, stringForType: &*ty];
        Ok(nsstring_to_string(value))
    }
}

// --- Pasted images and files ---------------------------------------------

/// Bytes of an `NSData*`, `None` for nil or empty data.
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

/// The `path` of each file URL in an `NSArray<NSURL*>` (a web link is not
/// a file and is skipped).
unsafe fn file_paths_of(urls: *mut AnyObject) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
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
        if let Some(path) = nsstring_to_string(path) {
            out.push(std::path::PathBuf::from(path));
        }
    }
    out
}

#[cfg(target_os = "macos")]
pub(crate) use mac_files::{files, has_files, has_text, html, use_pasteboard_for_tests};

/// `NSPasteboard`'s images and files, through the Obj-C runtime. Which
/// flavour wins is [`crate::pasted::pasted_items`].
#[cfg(target_os = "macos")]
pub(crate) mod mac_files {
    use super::{bytes_of, file_paths_of};
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};
    use objc2_foundation::NSString;
    use runtime_shared::DroppedFile;

    // `NSPasteboard` and `NSBitmapImageRep` are AppKit classes. An app
    // links AppKit already; this makes the crate's own test binary link it
    // too, so `class!` finds them there.
    #[link(name = "AppKit", kind = "framework")]
    extern "C" {}

    /// `[NSPasteboard generalPasteboard]`, read at each call.
    pub(crate) struct GeneralPasteboard;

    thread_local! {
        /// The pasteboard a test reads instead of the general one
        /// ([`use_pasteboard_for_tests`]).
        static TEST_PASTEBOARD: std::cell::Cell<*mut AnyObject> = const { std::cell::Cell::new(std::ptr::null_mut()) };
    }

    /// The pasteboard the reads go to: the general one, or a test's.
    pub(crate) unsafe fn general() -> *mut AnyObject {
        let test = TEST_PASTEBOARD.with(|p| p.get());
        if !test.is_null() {
            return test;
        }
        msg_send![class!(NSPasteboard), generalPasteboard]
    }

    pub(crate) fn use_pasteboard_for_tests(pasteboard: *mut AnyObject) {
        TEST_PASTEBOARD.with(|p| p.set(pasteboard));
    }

    /// Whether the general pasteboard offers one of `utis`
    /// (`availableTypeFromArray:`), without reading its data.
    fn offers(utis: &[&str]) -> bool {
        unsafe {
            let pb = general();
            if pb.is_null() {
                return false;
            }
            let types: *mut AnyObject = msg_send![class!(NSMutableArray), array];
            for uti in utis {
                let ty = NSString::from_str(uti);
                let _: () = msg_send![types, addObject: &*ty];
            }
            let found: *mut AnyObject = msg_send![pb, availableTypeFromArray: types];
            !found.is_null()
        }
    }

    pub(crate) fn files() -> Vec<DroppedFile> {
        crate::pasted::pasted_items(&GeneralPasteboard)
    }

    pub(crate) fn has_files() -> bool {
        use crate::pasted::Pasteboard;
        offers(&["public.png", "public.tiff"]) || !GeneralPasteboard.file_paths().is_empty()
    }

    pub(crate) fn has_text() -> bool {
        offers(&[super::NS_PASTEBOARD_TYPE_STRING])
    }

    pub(crate) fn html() -> Option<String> {
        unsafe { html_of(general()) }
    }

    /// `pb`'s `public.html` as a string.
    pub(super) unsafe fn html_of(pb: *mut AnyObject) -> Option<String> {
        if pb.is_null() {
            return None;
        }
        let ty = NSString::from_str(super::HTML_UTI);
        super::nsstring_to_string(msg_send![pb, stringForType: &*ty])
    }

    impl crate::pasted::Pasteboard for GeneralPasteboard {
        fn file_paths(&self) -> Vec<std::path::PathBuf> {
            unsafe {
                let pb = general();
                if pb.is_null() {
                    return Vec::new();
                }
                // readObjectsForClasses:@[NSURL] options:nil → NSArray<NSURL*>.
                let url_class: *const AnyObject = class!(NSURL) as *const _ as *const AnyObject;
                let classes: *mut AnyObject = msg_send![class!(NSArray), arrayWithObject: url_class];
                let nil: *const AnyObject = std::ptr::null();
                let urls: *mut AnyObject = msg_send![pb, readObjectsForClasses: classes, options: nil];
                file_paths_of(urls)
            }
        }

        fn data(&self, uti: &str) -> Option<Vec<u8>> {
            unsafe {
                let pb = general();
                if pb.is_null() {
                    return None;
                }
                let ty = NSString::from_str(uti);
                let data: *mut AnyObject = msg_send![pb, dataForType: &*ty];
                bytes_of(data)
            }
        }

        fn tiff_to_png(&self, tiff: &[u8]) -> Option<Vec<u8>> {
            // `NSBitmapImageFileTypePNG`.
            const PNG: usize = 4;
            unsafe {
                let data: *mut AnyObject =
                    msg_send![class!(NSData), dataWithBytes: tiff.as_ptr() as *const std::ffi::c_void, length: tiff.len()];
                let rep: *mut AnyObject = msg_send![class!(NSBitmapImageRep), imageRepWithData: data];
                if rep.is_null() {
                    return None;
                }
                let props: *mut AnyObject = msg_send![class!(NSDictionary), dictionary];
                let png: *mut AnyObject = msg_send![rep, representationUsingType: PNG, properties: props];
                bytes_of(png)
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::GeneralPasteboard;
        use crate::pasted::{pasted_items, Pasteboard};

        /// The real `NSPasteboard` reads run, and objc2's debug-build
        /// signature checks pass for each message. Reads only: the
        /// person's clipboard is never written, and nothing read is
        /// asserted on.
        #[test]
        fn the_general_pasteboard_reads_without_a_signature_mismatch() {
            let pb = GeneralPasteboard;
            let _ = pb.file_paths();
            let _ = pb.data("public.png");
            assert_eq!(pb.tiff_to_png(b"not a tiff"), None, "garbage doesn't decode");
            let _ = pasted_items(&pb);
            let _ = (super::has_files(), super::has_text(), super::html());
        }

        /// `html()`'s read: a copied web page's `public.html` comes back as
        /// written. On a private pasteboard, so the person's clipboard is
        /// never touched.
        #[test]
        fn html_reads_public_html() {
            use objc2::runtime::AnyObject;
            use objc2::{class, msg_send};
            use objc2_foundation::NSString;
            unsafe {
                let pb: *mut AnyObject = msg_send![class!(NSPasteboard), pasteboardWithUniqueName];
                assert_eq!(super::html_of(pb), None, "an empty pasteboard has no HTML");
                let _: isize = msg_send![pb, clearContents];
                let html = NSString::from_str("<p>caf\u{e9} <b>bold</b></p>");
                let ty = NSString::from_str(crate::apple::HTML_UTI);
                let ok: bool = msg_send![pb, setString: &*html, forType: &*ty];
                assert!(ok, "the pasteboard took the HTML");
                assert_eq!(super::html_of(pb).as_deref(), Some("<p>caf\u{e9} <b>bold</b></p>"));
                let _: () = msg_send![pb, releaseGlobally];
            }
        }

        /// A 1×1 grayscale, uncompressed TIFF: the smallest an
        /// `NSBitmapImageRep` decodes. Little-endian header, one IFD of
        /// nine entries, one pixel.
        fn one_pixel_tiff() -> Vec<u8> {
            let entries: [(u16, u16, u32); 9] = [
                (256, 3, 1),   // ImageWidth
                (257, 3, 1),   // ImageLength
                (258, 3, 8),   // BitsPerSample
                (259, 3, 1),   // Compression: none
                (262, 3, 1),   // Photometric: BlackIsZero
                (273, 4, 122), // StripOffsets: after the IFD (8 + 2 + 9*12 + 4)
                (277, 3, 1),   // SamplesPerPixel
                (278, 3, 1),   // RowsPerStrip
                (279, 4, 1),   // StripByteCounts
            ];
            let mut t = b"II*\0".to_vec();
            t.extend(8u32.to_le_bytes());
            t.extend((entries.len() as u16).to_le_bytes());
            for (tag, ty, value) in entries {
                t.extend(tag.to_le_bytes());
                t.extend(ty.to_le_bytes());
                t.extend(1u32.to_le_bytes());
                t.extend(value.to_le_bytes());
            }
            t.extend(0u32.to_le_bytes());
            t.push(0x80);
            t
        }

        /// A TIFF-only copy (Preview, older apps) is re-encoded as PNG by
        /// `NSBitmapImageRep`.
        #[test]
        fn a_tiff_converts_to_png_through_appkit() {
            let png = GeneralPasteboard.tiff_to_png(&one_pixel_tiff()).expect("the TIFF decodes");
            assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n", "PNG signature");
        }
    }
}

#[cfg(any(target_os = "ios", target_os = "tvos"))]
pub(crate) use ui_files::{files, has_files, has_text, html, use_pasteboard_for_tests};

/// `UIPasteboard`'s images and files. `hasImages` / `hasURLs` /
/// `hasStrings` only detect, so [`has_files`](ui_files::has_files) and
/// [`has_text`](ui_files::has_text) show no "Allow Paste" prompt; reading
/// the data ([`files`](ui_files::files)) does unless it runs inside the
/// user's own Paste.
#[cfg(any(target_os = "ios", target_os = "tvos"))]
pub(crate) mod ui_files {
    use super::{bytes_of, file_paths_of};
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};
    use objc2_foundation::NSString;
    use runtime_shared::DroppedFile;

    #[link(name = "UIKit", kind = "framework")]
    extern "C" {
        /// UIKit's `UIImagePNGRepresentation(UIImage *) -> NSData *`.
        fn UIImagePNGRepresentation(image: *mut AnyObject) -> *mut AnyObject;
    }

    thread_local! {
        /// The pasteboard a test reads instead of the general one
        /// ([`use_pasteboard_for_tests`]).
        static TEST_PASTEBOARD: std::cell::Cell<*mut AnyObject> = const { std::cell::Cell::new(std::ptr::null_mut()) };
    }

    /// The pasteboard the reads go to: the general one, or a test's.
    unsafe fn general() -> *mut AnyObject {
        let test = TEST_PASTEBOARD.with(|p| p.get());
        if !test.is_null() {
            return test;
        }
        msg_send![class!(UIPasteboard), generalPasteboard]
    }

    pub(crate) fn use_pasteboard_for_tests(pasteboard: *mut AnyObject) {
        TEST_PASTEBOARD.with(|p| p.set(pasteboard));
    }

    /// `(hasImages, hasURLs)`.
    fn has_images_urls() -> (bool, bool) {
        unsafe {
            let pb = general();
            if pb.is_null() {
                return (false, false);
            }
            let images: bool = msg_send![pb, hasImages];
            let urls: bool = msg_send![pb, hasURLs];
            (images, urls)
        }
    }

    pub(crate) fn has_files() -> bool {
        let (images, urls) = has_images_urls();
        images || urls
    }

    pub(crate) fn has_text() -> bool {
        unsafe {
            let pb = general();
            !pb.is_null() && msg_send![pb, hasStrings]
        }
    }

    /// `public.html` as UIKit hands it back: a string, or data in UTF-8.
    /// Reading the value asks "Allow Paste" outside the user's own Paste,
    /// as [`files`] does.
    pub(crate) fn html() -> Option<String> {
        unsafe {
            let pb = general();
            if pb.is_null() {
                return None;
            }
            let ty = NSString::from_str(super::HTML_UTI);
            let v: *mut AnyObject = msg_send![pb, valueForPasteboardType: &*ty];
            if v.is_null() {
                return None;
            }
            let is_string: bool = msg_send![v, isKindOfClass: class!(NSString)];
            if is_string {
                return super::nsstring_to_string(v);
            }
            let is_data: bool = msg_send![v, isKindOfClass: class!(NSData)];
            if !is_data {
                return None;
            }
            String::from_utf8(bytes_of(v)?).ok()
        }
    }

    /// File URLs as paths, else the image's PNG or JPEG data as copied,
    /// else the `UIImage` (HEIC from Photos, anything else) re-encoded as
    /// PNG.
    pub(crate) fn files() -> Vec<DroppedFile> {
        let (images, urls) = has_images_urls();
        if !images && !urls {
            return Vec::new();
        }
        unsafe {
            let pb = general();
            let paths = if urls { file_paths_of(msg_send![pb, URLs]) } else { Vec::new() };
            runtime_shared::paste::clipboard_files(paths, || if images { image(pb) } else { None })
        }
    }

    unsafe fn image(pb: *mut AnyObject) -> Option<(&'static str, Vec<u8>)> {
        for (uti, mime) in [("public.png", "image/png"), ("public.jpeg", "image/jpeg")] {
            let ty = NSString::from_str(uti);
            let data: *mut AnyObject = msg_send![pb, dataForPasteboardType: &*ty];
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
}
