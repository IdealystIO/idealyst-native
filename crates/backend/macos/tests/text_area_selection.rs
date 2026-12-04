//! A text area's caret and selection on a real `NSTextView`: UTF-16
//! offsets in and out, `insert_text` leaving the caret after the text, the
//! selection listener hearing typed and programmatic moves
//! (`NSTextViewDidChangeSelectionNotification`), and a caret rect in the
//! window's flipped content space that moves right along a line and down
//! past a line break. The text-entry focus notifier reaches a text area:
//! its text view taking and giving up first responder reports `true` and
//! `false`.
//!
//! `harness = false`: AppKit builds windows only on the main thread (see
//! `focus_attach`). The window is never ordered on screen.
//!
//! ```sh
//! cargo test -p backend-macos --test text_area_selection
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

    use backend_macos::{MacosBackend, MacosNode};
    use objc2::rc::Retained;
        use objc2_app_kit::{NSBackingStoreType, NSView, NSWindow, NSWindowStyleMask};
    use objc2_foundation::{CGPoint, CGRect, CGSize, MainThreadMarker};
    use runtime_shared::accessibility::AccessibilityProps;
    use runtime_vocabulary::caps::TextInputOps;

    pub fn run() {
        extern "C" {
            fn pthread_main_np() -> std::os::raw::c_int;
        }
        assert!(unsafe { pthread_main_np() } != 0, "must run on the main thread (harness = false)");
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        backend_macos::install_scheduler();
        let mut backend = MacosBackend::new(mtm);

        let rect = CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: 400.0, height: 300.0 } };
        let window: Retained<NSWindow> = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                mtm.alloc::<NSWindow>(),
                rect,
                NSWindowStyleMask::Titled,
                NSBackingStoreType::NSBackingStoreBuffered,
                false,
            )
        };
        unsafe { window.setReleasedWhenClosed(false) };
        // The flipped host root an app mounts in: viewport rects are in its
        // top-left space.
        let content: Retained<NSView> = backend.create_host_root().expect("host root");
        let _: () = unsafe { objc2::msg_send![&content, setFrame: rect] };
        window.setContentView(Some(&content));

        let node = backend.create_text_area(
            "ab😀cd\nnext",
            None,
            true,
            None,
            None,
            Rc::new(|_| {}),
            None,
            &AccessibilityProps::default(),
        );
        let heard: Rc<RefCell<Vec<(usize, usize)>>> = Rc::default();
        let h = heard.clone();
        backend.set_text_area_selection_listener(&node, Rc::new(move |a, b| h.borrow_mut().push((a, b))));
        let view = match &node {
            MacosNode::View(v) => v.clone(),
            MacosNode::Label(_) => panic!("a text area is a view"),
        };
        let frame = CGRect { origin: CGPoint { x: 20.0, y: 30.0 }, size: CGSize { width: 300.0, height: 120.0 } };
        unsafe {
            let _: () = objc2::msg_send![&view, setFrame: frame];
            content.addSubview(&view);
        }
        let handle = backend.make_text_area_handle(&node);

        handle.set_selection(2..6);
        assert_eq!(handle.selection(), Some(2..6), "bytes 2..6 are the emoji");
        assert_eq!(heard.borrow().last(), Some(&(2, 4)), "a programmatic move is reported, in UTF-16");

        handle.insert_text("{x}");
        assert_eq!(handle.value(), "ab{x}cd\nnext");
        assert_eq!(handle.selection(), Some(5..5), "the caret lands after the inserted text");
        assert_eq!(heard.borrow().last(), Some(&(5, 5)));
        println!("test selection_round_trips ... ok");

        handle.set_selection(1..1);
        let a = handle.caret_rect().expect("in a window: measurable");
        handle.set_selection(4..4);
        let b = handle.caret_rect().expect("measurable");
        assert!(b.x > a.x && (b.y - a.y).abs() < 0.5, "same line, further right: {a:?} then {b:?}");
        assert!(a.height > 0.0, "one line tall: {a:?}");
        assert!(a.x >= 20.0 && a.y >= 30.0, "inside the text area's frame, top-left space: {a:?}");
        handle.set_selection(9..9);
        let c = handle.caret_rect().expect("measurable");
        assert!(c.y > a.y, "past the line break, a line lower: {a:?} then {c:?}");
        println!("test caret_rect_tracks_the_caret ... ok");

        // Regression: `set_text_input_focus_handler` on a text area node did
        // nothing (it reached only text fields' cells), so an editor built on
        // a text area could not report its focus.
        let focus: Rc<RefCell<Vec<bool>>> = Rc::default();
        let f = focus.clone();
        backend.set_text_input_focus_handler(&node, Rc::new(move |on| f.borrow_mut().push(on)));
        handle.focus();
        handle.blur();
        assert_eq!(focus.borrow().as_slice(), [true, false], "focus and blur both reported");
        println!("test focus_handler_reaches_a_text_area ... ok");

        unsafe { view.removeFromSuperview() };
        window.close();
    }
}
