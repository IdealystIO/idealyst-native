//! `rich_text_editor` on real AppKit: each chip is an `NSTextAttachment` on
//! the text view's U+FFFC, the source text never reaches the view, an edit
//! the view makes (typing, deleting a chip) comes back as a source edit,
//! and a reference typed to completion turns into a chip.
//!
//! `harness = false`: AppKit builds windows only on the main thread. The
//! window is never ordered on screen.
//!
//! ```sh
//! cargo test -p rich-text --test macos_chips
//! ```

#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
fn main() {
    imp::run();
}

#[cfg(target_os = "macos")]
mod imp {
    use std::cell::RefCell;
    use std::rc::Rc;

    use backend_macos::MacosBackend;
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2::{msg_send, msg_send_id};
    use objc2_foundation::{CGPoint, CGRect, CGSize, MainThreadMarker, NSRange, NSString};
    use rich_text::{rich_text_editor, ChipStyle, InlineObject, TextAreaHandle};
    use runtime_vocabulary::glue::IntoElement;
    use runtime_world::{signal, Signal};

    #[allow(non_upper_case_globals)]
    extern "C" {
        static kCFRunLoopDefaultMode: *const std::ffi::c_void;
        fn CFRunLoopRunInMode(mode: *const std::ffi::c_void, seconds: f64, return_after: u8) -> i32;
    }

    fn pump() {
        for _ in 0..20 {
            unsafe { CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.005, 1) };
        }
    }

    fn references(text: &str) -> Vec<InlineObject> {
        let mut out = Vec::new();
        let mut from = 0;
        while let Some(open) = text[from..].find('{') {
            let open = from + open;
            let Some(close) = text[open..].find('}') else { break };
            let close = open + close + 1;
            let label = text[open + 1..close - 1].replace('.', " › ");
            out.push(InlineObject::new(open..close, label).style(ChipStyle::default().background("#dbeafe")));
            from = close;
        }
        out
    }

    /// The first `NSTextView` under `view`.
    fn find_text_view(view: &AnyObject) -> Option<Retained<AnyObject>> {
        unsafe {
            let is_tv: bool = msg_send![view, isKindOfClass: objc2::class!(NSTextView)];
            if is_tv {
                return Retained::retain(view as *const AnyObject as *mut AnyObject);
            }
            let subviews: Retained<AnyObject> = msg_send_id![view, subviews];
            let count: usize = msg_send![&subviews, count];
            for i in 0..count {
                let v: Retained<AnyObject> = msg_send_id![&subviews, objectAtIndex: i];
                if let Some(tv) = find_text_view(&v) {
                    return Some(tv);
                }
            }
        }
        None
    }

    fn text_of(tv: &AnyObject) -> String {
        unsafe {
            let s: Retained<NSString> = msg_send_id![tv, string];
            s.to_string()
        }
    }

    fn attachment_at(tv: &AnyObject, index: usize) -> Option<Retained<AnyObject>> {
        unsafe {
            let storage: Retained<AnyObject> = msg_send_id![tv, textStorage];
            let key = NSString::from_str("NSAttachment");
            msg_send_id![&storage, attribute: &*key, atIndex: index, effectiveRange: std::ptr::null_mut::<NSRange>()]
        }
    }

    pub fn run() {
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        backend_macos::install_scheduler();
        let mut backend = MacosBackend::new(mtm);
        let host = backend.create_host_root().expect("host root");
        let rect = CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: 500.0, height: 300.0 } };
        let _: () = unsafe { msg_send![&host, setFrame: rect] };
        let window: Retained<AnyObject> = unsafe {
            let w: Retained<AnyObject> = msg_send_id![msg_send_id![objc2::class!(NSWindow), alloc],
                initWithContentRect: rect, styleMask: 1usize, backing: 2usize, defer: false];
            let _: () = msg_send![&w, setReleasedWhenClosed: false];
            let _: () = msg_send![&w, setContentView: &*host];
            w
        };
        backend.set_host_root(host.clone());
        let backend = Rc::new(std::cell::RefCell::new(backend));
        backend_macos::install_global_self(Rc::downgrade(&backend));

        let source: Rc<RefCell<Option<Signal<String>>>> = Rc::default();
        let handle: Rc<RefCell<Option<TextAreaHandle>>> = Rc::default();
        let history: Rc<RefCell<Option<rich_text::History>>> = Rc::default();
        let (s, hd, hs) = (source.clone(), handle.clone(), history.clone());
        let app = backend_macos::newcore::start(backend, rich_text::register, move || {
            let text = signal(String::from("{qty} * {heading.drift_width}"));
            *s.borrow_mut() = Some(text);
            rich_text_editor(text, move |v| text.set(v))
                .objects(references)
                .on_handle(move |h| *hd.borrow_mut() = Some(h))
                .on_history(move |h| *hs.borrow_mut() = Some(h))
                .into_element()
        });
        pump();
        let text = source.borrow().expect("signal");
        let tv = find_text_view(&host).expect("a text view");

        assert_eq!(text_of(&tv), "\u{FFFC} * \u{FFFC}", "the view holds one character per chip");
        let chip = attachment_at(&tv, 0).expect("an attachment on the first chip");
        let bounds: CGRect = unsafe { msg_send![&chip, bounds] };
        assert!(bounds.size.width > 20.0, "the chip is as wide as its label: {bounds:?}");
        assert!(attachment_at(&tv, 4).is_some(), "and on the second");
        assert!(attachment_at(&tv, 2).is_none(), "plain text carries none");
        println!("test chips_are_attachments ... ok");

        // Delete the second chip as Backspace would: one character in the
        // view, the whole reference in the source.
        unsafe {
            let _: () = msg_send![&tv, setSelectedRange: NSRange { location: 5, length: 0 }];
            let _: () = msg_send![&tv, deleteBackward: std::ptr::null_mut::<AnyObject>()];
        }
        pump();
        assert_eq!(app.world().enter(|| text.get()), "{qty} * ");
        println!("test deleting_a_chip_deletes_the_reference ... ok");

        // Type a reference; once closed it turns into a chip, with the
        // caret after it.
        unsafe {
            let s = NSString::from_str("{rate}");
            let _: () = msg_send![&tv, insertText: &*s];
        }
        pump();
        assert_eq!(app.world().enter(|| text.get()), "{qty} * {rate}");
        assert_eq!(text_of(&tv), "\u{FFFC} * \u{FFFC}");
        assert!(attachment_at(&tv, 4).is_some(), "the new reference is a chip");
        let h = handle.borrow().clone().expect("handle");
        let end = "{qty} * {rate}".len();
        assert_eq!(h.selection(), Some(end..end), "the caret after the new chip, in source bytes");
        println!("test a_typed_reference_becomes_a_chip ... ok");

        // Undo goes to the editor's history: the text view keeps none of its
        // own (its steps would be display edits a redraw invalidated).
        let allows: bool = unsafe { msg_send![&tv, allowsUndo] };
        assert!(!allows, "the text view's own undo is off");
        let hist = history.borrow().clone().expect("history");
        assert!(app.world().enter(|| hist.can_undo()));
        assert!(hist.undo(), "the typed reference comes off");
        pump();
        assert_eq!(app.world().enter(|| text.get()), "{qty} * ");
        assert!(hist.undo(), "and the deleted chip comes back");
        pump();
        assert_eq!(app.world().enter(|| text.get()), "{qty} * {heading.drift_width}");
        assert_eq!(text_of(&tv), "\u{FFFC} * \u{FFFC}");
        assert!(attachment_at(&tv, 4).is_some(), "drawn as a chip again");
        assert!(hist.redo());
        pump();
        assert_eq!(app.world().enter(|| text.get()), "{qty} * ");
        println!("test undo_restores_chips ... ok");

        unsafe {
            let _: () = msg_send![&window, close];
        }
        drop(app);
    }
}
