//! The system clipboard a window's text fields copy to and paste from:
//! the framework's `clipboard` SDK (`NSPasteboard` on macOS, `arboard`
//! on Linux and Windows), handed to the engine at startup
//! (`Host::set_clipboard`).
//!
//! A field's `on_paste` also reads the clipboard's images and files
//! ([`render_api::Clipboard::read_files`]). The clipboard SDK is text
//! only, so on macOS that reads `NSPasteboard` here ([`mac`]); which
//! flavour wins is [`pasted_items`], kept apart from the Obj-C so it is
//! tested. Linux and Windows hand over no files yet (the default).

use std::future::Future;
use std::task::{Context, Poll, Waker};

pub(crate) struct SystemClipboard;

impl render_api::Clipboard for SystemClipboard {
    fn read_text(&self) -> Option<String> {
        match ready(clipboard::text()) {
            Some(Ok(text)) => text,
            Some(Err(e)) => {
                log::warn!("clipboard read failed: {e}");
                None
            }
            None => None,
        }
    }

    fn write_text(&self, text: &str) {
        if let Some(Err(e)) = ready(clipboard::set_text(text)) {
            log::warn!("clipboard write failed: {e}");
        }
    }

    #[cfg(target_os = "macos")]
    fn read_files(&self) -> Vec<runtime_shared::DroppedFile> {
        pasted_items(&mac::GeneralPasteboard)
    }
}

/// The pasteboard reads [`pasted_items`] needs (macOS's `NSPasteboard`
/// in the app, a fake in tests).
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
pub(crate) trait Pasteboard {
    /// The copied files' paths (`public.file-url` items that are file
    /// URLs; a copied web link is not a file).
    fn file_paths(&self) -> Vec<std::path::PathBuf>;
    /// The bytes of the first item's `uti` flavour.
    fn data(&self, uti: &str) -> Option<Vec<u8>>;
    /// `tiff` re-encoded as PNG, `None` when it can't be decoded.
    fn tiff_to_png(&self, tiff: &[u8]) -> Option<Vec<u8>>;
}

/// The name a pasted image with no file behind it gets: what a browser
/// gives a pasted screenshot, so an app sees one name on every backend.
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
const PASTED_IMAGE_NAME: &str = "image.png";

/// What a paste hands `on_paste`. Copied files win (Finder puts a file's
/// icon on the pasteboard as an image too, which isn't what was copied);
/// else a PNG image; else a TIFF image as PNG (a copy from Preview or an
/// older app is often TIFF only), kept as TIFF when it can't be converted.
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
pub(crate) fn pasted_items(pb: &dyn Pasteboard) -> Vec<runtime_shared::DroppedFile> {
    let paths = pb.file_paths();
    if !paths.is_empty() {
        return paths.into_iter().map(runtime_shared::file_drop::dropped_file_at).collect();
    }
    let image = |name: &str, mime: &str, bytes: Vec<u8>| runtime_shared::DroppedFile {
        name: name.to_string(),
        mime: mime.to_string(),
        size: Some(bytes.len() as u64),
        path: None,
        source: Some(std::rc::Rc::new(runtime_shared::FileBytes(std::sync::Arc::new(bytes)))),
    };
    if let Some(png) = pb.data("public.png") {
        return vec![image(PASTED_IMAGE_NAME, "image/png", png)];
    }
    if let Some(tiff) = pb.data("public.tiff") {
        return vec![match pb.tiff_to_png(&tiff) {
            Some(png) => image(PASTED_IMAGE_NAME, "image/png", png),
            None => image("image.tiff", "image/tiff", tiff),
        }];
    }
    Vec::new()
}

/// `NSPasteboard` through the Obj-C runtime (`msg_send`), as the
/// clipboard SDK reaches it.
#[cfg(target_os = "macos")]
mod mac {
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};
    use std::ffi::{CStr, CString};
    use std::os::raw::c_char;

    /// `[NSPasteboard generalPasteboard]`, read at each call.
    pub(super) struct GeneralPasteboard;

    unsafe fn ns_string(s: &str) -> *mut AnyObject {
        let c = CString::new(s).unwrap_or_default();
        msg_send![class!(NSString), stringWithUTF8String: c.as_ptr()]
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

    unsafe fn general() -> *mut AnyObject {
        msg_send![class!(NSPasteboard), generalPasteboard]
    }

    impl super::Pasteboard for GeneralPasteboard {
        fn file_paths(&self) -> Vec<std::path::PathBuf> {
            let mut out = Vec::new();
            unsafe {
                let pb = general();
                if pb.is_null() {
                    return out;
                }
                // readObjectsForClasses:@[NSURL] options:nil → NSArray<NSURL*>.
                let url_class: *const AnyObject = class!(NSURL) as *const _ as *const AnyObject;
                let classes: *mut AnyObject = msg_send![class!(NSArray), arrayWithObject: url_class];
                let nil: *const AnyObject = std::ptr::null();
                let urls: *mut AnyObject = msg_send![pb, readObjectsForClasses: classes, options: nil];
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
                    if utf8.is_null() {
                        continue;
                    }
                    out.push(std::path::PathBuf::from(CStr::from_ptr(utf8).to_string_lossy().into_owned()));
                }
            }
            out
        }

        fn data(&self, uti: &str) -> Option<Vec<u8>> {
            unsafe {
                let pb = general();
                if pb.is_null() {
                    return None;
                }
                let data: *mut AnyObject = msg_send![pb, dataForType: ns_string(uti)];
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
}

/// A future's output if it is ready at its first poll. The SDK's API is
/// async for the web's sake; its desktop backends do their work inside
/// the first poll, so a key press can read the clipboard while it is
/// handled. `None` for a future that would wait.
fn ready<F: Future>(future: F) -> Option<F::Output> {
    let mut future = std::pin::pin!(future);
    match future.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(output) => Some(output),
        Poll::Pending => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{pasted_items, ready, Pasteboard};

    /// A pasteboard holding `paths`, and `flavours` (UTI → bytes).
    struct Fake {
        paths: Vec<std::path::PathBuf>,
        flavours: Vec<(&'static str, Vec<u8>)>,
        converts: bool,
    }

    impl Pasteboard for Fake {
        fn file_paths(&self) -> Vec<std::path::PathBuf> {
            self.paths.clone()
        }
        fn data(&self, uti: &str) -> Option<Vec<u8>> {
            self.flavours.iter().find(|(u, _)| *u == uti).map(|(_, b)| b.clone())
        }
        fn tiff_to_png(&self, tiff: &[u8]) -> Option<Vec<u8>> {
            self.converts.then(|| [b"png:".as_slice(), tiff].concat())
        }
    }

    fn bytes(f: &runtime_shared::DroppedFile) -> Option<Vec<u8>> {
        f.source.as_ref()?.downcast_ref::<runtime_shared::FileBytes>().map(|b| b.0.as_ref().clone())
    }

    #[test]
    fn copied_files_win_over_their_icon_image() {
        let pb = Fake {
            paths: vec!["/tmp/report.pdf".into()],
            flavours: vec![("public.tiff", vec![1]), ("public.png", vec![2])],
            converts: true,
        };
        let items = pasted_items(&pb);
        assert_eq!(items.len(), 1);
        assert_eq!((items[0].name.as_str(), items[0].mime.as_str()), ("report.pdf", "application/pdf"));
        assert_eq!(items[0].path.as_deref(), Some(std::path::Path::new("/tmp/report.pdf")));
    }

    #[test]
    fn a_screenshot_is_png_bytes() {
        let pb = Fake { paths: vec![], flavours: vec![("public.tiff", vec![1]), ("public.png", vec![2])], converts: true };
        let items = pasted_items(&pb);
        assert_eq!((items[0].name.as_str(), items[0].mime.as_str()), ("image.png", "image/png"));
        assert_eq!(bytes(&items[0]), Some(vec![2]));
        assert!(items[0].path.is_none());
    }

    #[test]
    fn a_tiff_only_image_is_converted_or_kept() {
        let pb = Fake { paths: vec![], flavours: vec![("public.tiff", vec![9])], converts: true };
        assert_eq!(bytes(&pasted_items(&pb)[0]), Some(b"png:\x09".to_vec()));
        let pb = Fake { paths: vec![], flavours: vec![("public.tiff", vec![9])], converts: false };
        let items = pasted_items(&pb);
        assert_eq!((items[0].mime.as_str(), bytes(&items[0])), ("image/tiff", Some(vec![9])));
    }

    /// The real `NSPasteboard` reads run, and objc2's debug-build
    /// signature checks pass for each message. Reads only: the person's
    /// clipboard is never written, and nothing read is asserted on.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_general_pasteboard_reads_without_a_signature_mismatch() {
        let pb = super::mac::GeneralPasteboard;
        let _ = pb.file_paths();
        let _ = pb.data("public.png");
        assert_eq!(pb.tiff_to_png(b"not a tiff"), None, "garbage doesn't decode");
        let _ = pasted_items(&pb);
    }

    /// A 1×1 grayscale, uncompressed TIFF: the smallest an `NSBitmapImageRep`
    /// decodes. Little-endian header, one IFD of nine entries, one pixel.
    #[cfg(target_os = "macos")]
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
    #[cfg(target_os = "macos")]
    #[test]
    fn a_tiff_converts_to_png_through_appkit() {
        let png = super::mac::GeneralPasteboard.tiff_to_png(&one_pixel_tiff()).expect("the TIFF decodes");
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n", "PNG signature");
    }

    #[test]
    fn plain_text_has_no_items() {
        let pb = Fake { paths: vec![], flavours: vec![("public.utf8-plain-text", b"hi".to_vec())], converts: true };
        assert!(pasted_items(&pb).is_empty());
    }

    // The system clipboard itself is not touched here: a test run would
    // overwrite whatever the person running it had copied.

    #[test]
    fn ready_takes_a_future_that_finishes_at_once() {
        assert_eq!(ready(async { 7 }), Some(7));
    }

    #[test]
    fn ready_gives_up_on_a_future_that_waits() {
        assert_eq!(ready(std::future::pending::<u8>()), None);
    }
}
