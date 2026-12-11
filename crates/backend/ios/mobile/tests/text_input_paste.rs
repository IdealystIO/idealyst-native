//! `on_paste` on real UIKit: a PNG on the pasteboard reaches a
//! `text_input`'s and a `text_area`'s handler through their `paste:`
//! override, Paste is offered for an image-only pasteboard only when the
//! field has `on_paste`, and `has_text` reports text beside the image.
//!
//! The fields read a uniquely named pasteboard
//! (`backend_ios::use_pasteboard_for_tests`): a read of the general one
//! that isn't a user's Paste waits on an "Allow Paste" prompt a test
//! process can't answer. Everything else is the real `paste:` path.
//! `harness = false`: UIKit is main-thread only.
//! Build for the simulator and run the binary there:
//!
//! ```sh
//! cargo test -p backend-ios-mobile --target aarch64-apple-ios-sim \
//!     --test text_input_paste --no-run
//! xcrun simctl spawn <udid> target/aarch64-apple-ios-sim/debug/deps/text_input_paste-<hash>
//! ```

#[cfg(not(target_os = "ios"))]
fn main() {}

#[cfg(target_os = "ios")]
fn main() {
    imp::run();
}

#[cfg(target_os = "ios")]
mod imp {
    use std::cell::RefCell;
    use std::rc::Rc;

    use backend_ios::{IosBackend, IosNode};
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send, sel};
    use objc2_foundation::{MainThreadMarker, NSString};
    use runtime_shared::accessibility::AccessibilityProps;
    use runtime_shared::{FileBytes, PasteEvent};
    use runtime_vocabulary::caps::TextInputOps;

    /// A valid 1×1 RGBA PNG.
    const PNG: [u8; 70] = [
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52, 0x00, 0x00,
        0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4, 0x89, 0x00, 0x00, 0x00,
        0x0d, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0xf8, 0xcf, 0xc0, 0xf0, 0x1f, 0x00, 0x05, 0x00, 0x01, 0xff,
        0x89, 0x99, 0x3d, 0x1d, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ];

    thread_local! {
        static PASTEBOARD: std::cell::Cell<*mut AnyObject> = const { std::cell::Cell::new(std::ptr::null_mut()) };
    }

    /// The test's own named pasteboard, made (and retained) on first use and
    /// handed to the backend.
    fn pasteboard() -> *mut AnyObject {
        PASTEBOARD.with(|p| {
            if p.get().is_null() {
                let pb: *mut AnyObject = unsafe { msg_send![class!(UIPasteboard), pasteboardWithUniqueName] };
                let _: *mut AnyObject = unsafe { msg_send![pb, retain] };
                backend_ios::use_pasteboard_for_tests(pb);
                p.set(pb);
            }
            p.get()
        })
    }

    /// Put one item on the pasteboard: the PNG, and `text` beside it.
    fn copy_png(text: Option<&str>) {
        unsafe {
            let data: *mut AnyObject =
                msg_send![class!(NSData), dataWithBytes: PNG.as_ptr() as *const std::ffi::c_void, length: PNG.len()];
            let item: *mut AnyObject = msg_send![class!(NSMutableDictionary), dictionary];
            let png_key = NSString::from_str("public.png");
            let _: () = msg_send![item, setObject: data, forKey: &*png_key];
            if let Some(t) = text {
                let text_key = NSString::from_str("public.utf8-plain-text");
                let value = NSString::from_str(t);
                let _: () = msg_send![item, setObject: &*value, forKey: &*text_key];
            }
            let items: *mut AnyObject = msg_send![class!(NSArray), arrayWithObject: item];
            let _: () = msg_send![pasteboard(), setItems: items];
        }
    }

    /// Drop the test's pasteboard and point the backend back at the general one.
    fn remove_pasteboard() {
        let pb = pasteboard();
        backend_ios::use_pasteboard_for_tests(std::ptr::null_mut());
        unsafe {
            let name: *mut AnyObject = msg_send![pb, name];
            let _: () = msg_send![class!(UIPasteboard), removePasteboardWithName: name];
        }
    }

    type Seen = Rc<RefCell<Vec<(String, String, Option<Vec<u8>>, bool)>>>;

    fn recorder(seen: &Seen, skip: bool) -> runtime_shared::PasteHandler {
        let seen = seen.clone();
        Rc::new(move |e: &PasteEvent| {
            for f in &e.files {
                let bytes = f.source.as_ref().and_then(|s| s.downcast_ref::<FileBytes>()).map(|b| b.0.to_vec());
                seen.borrow_mut().push((f.name.clone(), f.mime.clone(), bytes, e.has_text()));
            }
            if skip {
                e.skip_text();
            }
        })
    }

    fn offers_paste(view: &AnyObject) -> bool {
        unsafe { msg_send![view, canPerformAction: sel!(paste:), withSender: std::ptr::null::<AnyObject>()] }
    }

    fn paste(view: &AnyObject) {
        unsafe { msg_send![view, paste: std::ptr::null::<AnyObject>()] }
    }

    /// Regression (#2890): a pasted screenshot never reached the app; a
    /// stock field offered no Paste for an image-only pasteboard and pasted
    /// nothing. With `on_paste` it offers Paste and hands the PNG over.
    fn regression_a_pasted_png_reaches_a_text_inputs_on_paste(mtm: MainThreadMarker) {
        let mut backend = IosBackend::new(mtm);
        let a11y = AccessibilityProps::default();
        let node = backend.create_text_input("", None, Rc::new(|_| {}), None, None, false, &a11y);
        let IosNode::TextField(field) = &node else { panic!("a text input mounts a UITextField") };
        copy_png(None);
        assert!(!offers_paste(field), "no on_paste: an image alone offers no Paste, as before");
        let seen: Seen = Rc::default();
        backend.set_text_input_paste_handler(&node, recorder(&seen, false));
        assert!(offers_paste(field), "on_paste: Paste is offered for the image");
        paste(field);
        assert_eq!(
            *seen.borrow(),
            vec![("image.png".to_string(), "image/png".to_string(), Some(PNG.to_vec()), false)],
            "the PNG reaches on_paste byte for byte"
        );
    }

    /// The text area too, and `has_text` reports a caption beside the image.
    fn a_text_areas_on_paste_hears_the_text_beside_the_image(mtm: MainThreadMarker) {
        let mut backend = IosBackend::new(mtm);
        let a11y = AccessibilityProps::default();
        let node = backend.create_text_area("", None, true, None, None, Rc::new(|_| {}), None, &a11y);
        let IosNode::TextView(view) = &node else { panic!("a text area mounts a UITextView") };
        let seen: Seen = Rc::default();
        backend.set_text_input_paste_handler(&node, recorder(&seen, true));
        copy_png(Some("caption"));
        paste(view);
        let seen = seen.borrow();
        assert_eq!(seen.len(), 1);
        assert_eq!((seen[0].0.as_str(), seen[0].3), ("image.png", true), "has_text sees the caption");
        let text: objc2::rc::Retained<NSString> = unsafe { objc2::msg_send_id![&**view, text] };
        assert_eq!(text.to_string(), "", "skip_text kept the caption out");
    }

    pub fn run() {
        // SAFETY: `harness = false` — `main` IS the main thread.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        backend_ios::install_scheduler();
        regression_a_pasted_png_reaches_a_text_inputs_on_paste(mtm);
        println!("test regression_a_pasted_png_reaches_a_text_inputs_on_paste ... ok");
        a_text_areas_on_paste_hears_the_text_beside_the_image(mtm);
        println!("test a_text_areas_on_paste_hears_the_text_beside_the_image ... ok");
        remove_pasteboard();
        println!("text_input_paste: 2 passed");
    }
}
