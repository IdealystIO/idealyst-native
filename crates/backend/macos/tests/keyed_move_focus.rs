//! A keyed row moved with `Host::insert_at` keeps keyboard focus inside it
//! (#3350, the web bug, checked on AppKit).
//!
//! The keyed reconciler moves an already-mounted row with `insert_at`
//! (DOM `insertBefore` semantics). On AppKit that is
//! `addSubview:positioned:relativeTo:` on a view already in the parent; a
//! move that took the view out of the window would end the field
//! editor's session and leave the window as first responder, so a list
//! reordered from the keyboard would lose its focused row.
//!
//! `harness = false`: AppKit windows are main-thread only, and this
//! binary's `main` is the main thread. The window is never ordered front.
//!
//! ```sh
//! cargo test -p backend-macos --test keyed_move_focus
//! ```

#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
fn main() {
    imp::run();
}

#[cfg(target_os = "macos")]
mod imp {
    use std::rc::Rc;

    use backend_macos::{MacosBackend, MacosNode};
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2::{msg_send, msg_send_id, ClassType};
    use objc2_app_kit::{NSBackingStoreType, NSTextField, NSView, NSWindow, NSWindowStyleMask};
    use objc2_foundation::{CGPoint, CGRect, CGSize, MainThreadMarker};
    use runtime_scene::Host;
    use runtime_shared::accessibility::AccessibilityProps;
    use runtime_vocabulary::caps::{LifecycleOps, TextInputOps, ViewOps};

    #[allow(non_upper_case_globals)]
    extern "C" {
        static kCFRunLoopDefaultMode: *const std::ffi::c_void;
        fn CFRunLoopRunInMode(mode: *const std::ffi::c_void, seconds: f64, return_after: u8) -> i32;
    }

    fn pump(turns: usize) {
        for _ in 0..turns {
            unsafe { CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.01, 1) };
        }
    }

    fn pump_until(mut done: impl FnMut() -> bool) -> bool {
        for _ in 0..50 {
            if done() {
                return true;
            }
            pump(1);
        }
        done()
    }

    fn view_of(node: &MacosNode) -> Retained<NSView> {
        match node {
            MacosNode::View(v) => v.clone(),
            MacosNode::Label(l) => Retained::into_super(Retained::into_super(l.clone())),
        }
    }

    /// The window's first responder is `field`'s field editor (or the field).
    fn focused(window: &NSWindow, field: &NSView) -> bool {
        let fr: *mut AnyObject = unsafe { msg_send![window, firstResponder] };
        if fr.is_null() {
            return false;
        }
        if std::ptr::eq(fr as *const AnyObject, field as *const NSView as *const AnyObject) {
            return true;
        }
        let is_field: bool = unsafe { msg_send![field, isKindOfClass: NSTextField::class()] };
        if !is_field {
            return false;
        }
        let editor: *mut AnyObject = unsafe { msg_send![field, currentEditor] };
        !editor.is_null() && std::ptr::eq(editor, fr)
    }

    fn index_in(parent: &NSView, child: &NSView) -> usize {
        let subs = unsafe { parent.subviews() };
        (0..subs.len())
            .find(|&i| std::ptr::eq(&*unsafe { subs.objectAtIndex(i) }, child))
            .expect("child of parent")
    }

    fn regression_keyed_row_move_keeps_first_responder(mtm: MainThreadMarker) {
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
        let content: Retained<NSView> = unsafe { msg_send_id![mtm.alloc::<NSView>(), initWithFrame: rect] };
        window.setContentView(Some(&content));
        let mut backend = MacosBackend::new(mtm);
        backend.set_host_root(content.clone());
        let a11y = AccessibilityProps::default();

        let mut root = backend.create_view(&a11y);
        let mut rows = Vec::new();
        let mut fields = Vec::new();
        for _ in 0..3 {
            let mut row = backend.create_view(&a11y);
            let field = backend.create_text_input("", None, Rc::new(|_s: String| {}), None, None, false, &a11y);
            backend.insert(&mut row, field.clone());
            backend.insert(&mut root, row.clone());
            rows.push(row);
            fields.push(field);
        }
        let root_view = view_of(&root);
        backend.finish(root.clone());
        pump(2);

        let field = view_of(&fields[1]);
        let row = view_of(&rows[1]);
        backend.make_text_input_handle(&fields[1]).focus();
        assert!(pump_until(|| focused(&window, &field)), "row 1's field focused before the move");

        // Move row 1 to the front, then to the end: both directions.
        for (to, at) in [(0usize, 0usize), (3, 2)] {
            Host::insert_at(&mut backend, &mut root, rows[1].clone(), to);
            pump(2);
            assert_eq!(index_in(&root_view, &row), at, "the row moved to index {at}");
            assert!(focused(&window, &field), "row 1's field keeps first responder across a move to {at}");
        }
        window.close();
    }

    pub fn run() {
        extern "C" {
            fn pthread_main_np() -> std::os::raw::c_int;
        }
        assert!(unsafe { pthread_main_np() } != 0, "keyed_move_focus must run on the main thread (harness = false)");
        // SAFETY: checked just above — this is the main thread.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        backend_macos::install_scheduler();
        regression_keyed_row_move_keeps_first_responder(mtm);
        println!("test regression_keyed_row_move_keeps_first_responder ... ok");
        println!("test result: ok. 1 passed");
    }
}
