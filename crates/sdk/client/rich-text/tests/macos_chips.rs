//! `rich_text_editor` on real AppKit: each chip is an `NSTextAttachment` on
//! the text view's U+FFFC, the source text never reaches the view, an edit
//! the view makes (typing, deleting a chip) comes back as a source edit,
//! and a reference typed to completion turns into a chip. In Markdown mode
//! the view holds the text without its markup and draws its styles as
//! attributes: a bold run in a bold font, a heading larger, a task box as
//! an attachment, and text typed after a bold word in the plain font.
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

    /// Every `NSTextView` under `view`, in order.
    fn find_text_views(view: &AnyObject, out: &mut Vec<Retained<AnyObject>>) {
        unsafe {
            let is_tv: bool = msg_send![view, isKindOfClass: objc2::class!(NSTextView)];
            if is_tv {
                out.extend(Retained::retain(view as *const AnyObject as *mut AnyObject));
                return;
            }
            let subviews: Retained<AnyObject> = msg_send_id![view, subviews];
            let count: usize = msg_send![&subviews, count];
            for i in 0..count {
                let v: Retained<AnyObject> = msg_send_id![&subviews, objectAtIndex: i];
                find_text_views(&v, out);
            }
        }
    }

    /// The font at `index` of the view's text: (point size, bold).
    fn font_at(tv: &AnyObject, index: usize) -> (f64, bool) {
        unsafe {
            let storage: Retained<AnyObject> = msg_send_id![tv, textStorage];
            let key = NSString::from_str("NSFont");
            let font: Retained<AnyObject> =
                msg_send_id![&storage, attribute: &*key, atIndex: index, effectiveRange: std::ptr::null_mut::<NSRange>()];
            let size: f64 = msg_send![&font, pointSize];
            let manager: Retained<AnyObject> = msg_send_id![objc2::class!(NSFontManager), sharedFontManager];
            let traits: usize = msg_send![&manager, traitsOfFont: &*font];
            (size, traits & 2 != 0)
        }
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
        let notes: Rc<RefCell<Option<Signal<String>>>> = Rc::default();
        let focus: Rc<RefCell<Vec<bool>>> = Rc::default();
        let (s, hd, hs, ns, fc) = (source.clone(), handle.clone(), history.clone(), notes.clone(), focus.clone());
        let app = backend_macos::newcore::start(backend, rich_text::register, move || {
            let text = signal(String::from("{qty} * {heading.drift_width}"));
            *s.borrow_mut() = Some(text);
            let md = signal(String::from("# Big **bold**\na **b**\n- [ ] t"));
            *ns.borrow_mut() = Some(md);
            runtime_vocabulary::builders::view()
                .children(vec![
                    rich_text_editor(text, move |v| text.set(v))
                        .objects(references)
                        .on_handle(move |h| *hd.borrow_mut() = Some(h))
                        .on_history(move |h| *hs.borrow_mut() = Some(h))
                        .into_element(),
                    rich_text_editor(md, move |v| md.set(v))
                        .markdown()
                        // An app's style sets the view's font over all its
                        // text; the runs must survive it.
                        .with_style(runtime_shared::StyleRules {
                            font_size: Some(runtime_shared::Tokenized::Literal(runtime_shared::Length::Px(15.0))),
                            ..Default::default()
                        })
                        .on_focus_change(move |f| fc.borrow_mut().push(f))
                        .into_element(),
                ])
                .build()
        });
        pump();
        let text = source.borrow().expect("signal");
        let mut views = Vec::new();
        find_text_views(&host, &mut views);
        let tv = views.first().cloned().expect("a text view");
        let md_tv = views.get(1).cloned().expect("the markdown editor's text view");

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

        // Markdown mode: the markup never reaches the view, and its styles
        // are the text's attributes.
        let md = notes.borrow().expect("notes signal");
        assert_eq!(text_of(&md_tv), "Big bold\na b\n\u{FFFC}t");
        let (body, body_bold) = font_at(&md_tv, 9);
        let (heading, heading_bold) = font_at(&md_tv, 0);
        assert!(!body_bold, "plain text is not bold");
        assert!(heading > body && heading_bold, "the heading is larger and bold: {heading} vs {body}");
        let (b_size, b_bold) = font_at(&md_tv, 11);
        assert!(b_bold && (b_size - body).abs() < 0.01, "the bold run is bold at the text size");
        assert!(attachment_at(&md_tv, 13).is_some(), "the task box is a chip");
        println!("test markdown_styles_are_attributes ... ok");

        // Typing straight after the bold word: AppKit gives the new text
        // the bold run's attributes, and the Markdown puts it outside the
        // bold, so the editor redraws it plain.
        unsafe {
            let _: () = msg_send![&md_tv, setSelectedRange: NSRange { location: 12, length: 0 }];
            let s = NSString::from_str("c");
            let _: () = msg_send![&md_tv, insertText: &*s];
        }
        pump();
        assert_eq!(app.world().enter(|| md.get()), "# Big **bold**\na **b**c\n- [ ] t");
        assert!(!font_at(&md_tv, 12).1, "text typed after a bold word is not bold");
        let (after_size, after_bold) = font_at(&md_tv, 10);
        assert!(!after_bold && (after_size - body).abs() < 0.01, "a redraw keeps the body at the view's own font, not the heading's");
        println!("test typing_after_a_bold_word_is_plain ... ok");

        unsafe {
            let _: bool = msg_send![&window, makeFirstResponder: &*md_tv];
            let _: bool = msg_send![&window, makeFirstResponder: std::ptr::null_mut::<AnyObject>()];
        }
        pump();
        assert_eq!(focus.borrow().as_slice(), [true, false], "on_focus_change hears focus and blur");
        println!("test focus_changes_are_reported ... ok");

        unsafe {
            let _: () = msg_send![&window, close];
        }
        drop(app);
    }
}
