//! A focusable `view` on a real UIKit window (`src/imp/focus_view.rs`,
//! LumiTask #3034): attach-safe `ViewHandle::focus`, first responder and
//! `on_focus_change`, `UIKeyInput` only while the view takes text, typed
//! text, the soft keyboard's return and delete as keys, Paste through a
//! named pasteboard, and `focusable = false` giving focus up.
//!
//! REGRESSION (LumiTask #4335): a tap on a focusable view with no press
//! handler focused it and blurred it at once, because the tap that dismisses
//! the keyboard ended editing in the whole window. A test process can't send
//! UIKit a real touch, so the test makes UIKit's calls in UIKit's order: the
//! recognizer's delegate, `touchesBegan:` on the view and up its responder
//! chain, the recognizer's action. The hit-slop demo's section 12 is the
//! check with a finger.
//!
//! A test process can't make a hardware key press (UIKit has no public way
//! to build a `UIPress`), so the press routing (the view's handler, then the
//! app's listeners, then Escape) is tested on the host in
//! `src/focus_view_policy.rs`; here the `UIKeyInput` entry points UIKit
//! calls are sent directly.
//!
//! `harness = false`: UIKit is main-thread only. Build for the simulator
//! and run the binary there:
//!
//! ```sh
//! cargo test -p backend-ios-mobile --target aarch64-apple-ios-sim \
//!     --test focusable_view --no-run
//! xcrun simctl spawn <udid> target/aarch64-apple-ios-sim/debug/deps/focusable_view-<hash>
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
    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, AnyProtocol};
    use objc2::{class, declare_class, msg_send, msg_send_id, mutability, sel, ClassType, DeclaredClass};
    use objc2_foundation::{CGPoint, CGRect, CGSize, MainThreadMarker, NSObject, NSString};
    use objc2_ui_kit::{UIView, UIWindow};
    use runtime_scene::Host;
    use runtime_shared::accessibility::AccessibilityProps;
    use runtime_shared::primitives::key::{KeyEvent, KeyOutcome, KeySource};
    use runtime_shared::{TextEvent, TextEventSource};
    use runtime_vocabulary::caps::{InputOps, LifecycleOps, ViewOps};

    fn spin_runloop() {
        #[link(name = "CoreFoundation", kind = "framework")]
        extern "C" {
            static kCFRunLoopDefaultMode: *const std::ffi::c_void;
            fn CFRunLoopRunInMode(mode: *const std::ffi::c_void, seconds: f64, ret: u8) -> i32;
        }
        for _ in 0..4 {
            unsafe { CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.05, 0) };
        }
    }

    #[derive(Default)]
    struct Log {
        downs: RefCell<Vec<KeyEvent>>,
        text: RefCell<Vec<TextEvent>>,
        focus: RefCell<Vec<bool>>,
    }

    fn wire(backend: &mut IosBackend, node: &IosNode, log: &Rc<Log>, text: bool) {
        let down = {
            let log = log.clone();
            Rc::new(move |e: &KeyEvent| {
                log.downs.borrow_mut().push(e.clone());
                KeyOutcome::Default
            }) as runtime_shared::primitives::key::KeyDownHandler
        };
        let focus = {
            let log = log.clone();
            Rc::new(move |f: bool| log.focus.borrow_mut().push(f)) as runtime_shared::FocusWithinHandler
        };
        backend.install_own_focus_handler(node, focus);
        backend.install_key_handlers(node, Some(down), None);
        if text {
            let log = log.clone();
            backend.install_text_handler(node, Rc::new(move |e: &TextEvent| log.text.borrow_mut().push(e.clone())));
        }
        backend.set_focusable(node, true);
    }

    fn is_first_responder(view: &UIView) -> bool {
        unsafe { msg_send![view, isFirstResponder] }
    }

    fn conforms_to_key_input(view: &UIView) -> bool {
        let protocol = AnyProtocol::get("UIKeyInput").expect("UIKit defines UIKeyInput");
        unsafe { msg_send![view, conformsToProtocol: protocol] }
    }

    fn texts(log: &Log) -> Vec<(String, TextEventSource)> {
        log.text.borrow().iter().map(|e| (e.text.clone(), e.source)).collect()
    }

    pub fn run() {
        let mtm = MainThreadMarker::new().expect("main thread");
        backend_ios::install_scheduler();
        let mut backend = IosBackend::new(mtm);
        let frame = CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: 400.0, height: 800.0 } };
        let window: Retained<UIWindow> = unsafe { msg_send_id![mtm.alloc::<UIWindow>(), initWithFrame: frame] };
        let _: () = unsafe { msg_send![&window, makeKeyAndVisible] };
        let host: Retained<UIView> = unsafe { msg_send_id![mtm.alloc::<UIView>(), initWithFrame: frame] };
        unsafe { window.addSubview(&host) };
        backend.set_host_root(host.clone());

        let a11y = AccessibilityProps::default();
        let mut root = backend.create_view(&a11y);
        let term = backend.create_view(&a11y);
        let board = backend.create_view(&a11y);
        let plain = backend.create_view(&a11y);
        // A plain child of the keys-only view, to tap inside it.
        let label = backend.create_view(&a11y);
        let term_log: Rc<Log> = Rc::default();
        let board_log: Rc<Log> = Rc::default();
        wire(&mut backend, &term, &term_log, true);
        wire(&mut backend, &board, &board_log, false);

        // Attach-safe: focus asked for before the view has a window.
        backend.make_view_handle(&term).focus();
        backend.insert(&mut root, term.clone());
        let mut board_parent = board.clone();
        backend.insert(&mut board_parent, label.clone());
        backend.insert(&mut root, board.clone());
        backend.insert(&mut root, plain.clone());
        backend.finish(root);
        spin_runloop();

        let term_view: &UIView = term.as_view();
        let board_view: &UIView = board.as_view();
        assert!(is_first_responder(term_view), "focus() before attach focused the view once attached");
        assert_eq!(*term_log.focus.borrow(), [true], "on_focus_change heard it");

        // UIKeyInput only while the view takes text; a plain view or a
        // keys-only one never raises a keyboard.
        assert!(conforms_to_key_input(term_view), "a text-taking view is a UIKeyInput");
        assert!(!conforms_to_key_input(board_view), "a keys-only view is not");
        assert!(!conforms_to_key_input(plain.as_view()), "a plain view is not");
        let plain_can: bool = unsafe { msg_send![plain.as_view(), canBecomeFirstResponder] };
        assert!(!plain_can, "a plain view can't take focus");

        // Soft keyboard: characters are Typed text; return is Enter and
        // delete is Backspace, both keys from the soft keyboard.
        for s in ["l", "s", "\n"] {
            let ns = NSString::from_str(s);
            let _: () = unsafe { msg_send![term_view, insertText: &*ns] };
        }
        let _: () = unsafe { msg_send![term_view, deleteBackward] };
        assert_eq!(
            texts(&term_log),
            [("l".into(), TextEventSource::Typed), ("s".into(), TextEventSource::Typed)],
            "a newline is never text"
        );
        let keys: Vec<(String, KeySource)> = term_log.downs.borrow().iter().map(|e| (e.key.clone(), e.source)).collect();
        assert_eq!(
            keys,
            [("Enter".into(), KeySource::SoftKeyboard), ("Backspace".into(), KeySource::SoftKeyboard)],
            "the soft keyboard's return and delete are keys"
        );
        let has_text: bool = unsafe { msg_send![term_view, hasText] };
        assert!(has_text, "delete stays live: the view keeps no text");
        term_log.text.borrow_mut().clear();

        paste_reaches_the_view(term_view, &term_log);

        // Focus moves to the keys-only view; the terminal hears it leave.
        let _: bool = unsafe { msg_send![board_view, becomeFirstResponder] };
        spin_runloop();
        assert!(is_first_responder(board_view));
        assert_eq!(term_log.focus.borrow().last(), Some(&false));
        assert_eq!(board_log.focus.borrow().last(), Some(&true));
        let ns = NSString::from_str("t");
        let _: () = unsafe { msg_send![board_view, insertText: &*ns] };
        assert!(board_log.text.borrow().is_empty() && term_log.text.borrow().is_empty(), "no text without on_text");

        // focusable = false while focused gives focus up; focus() then does
        // nothing.
        backend.set_focusable(&board, false);
        spin_runloop();
        assert!(!is_first_responder(board_view), "focusable = false resigned");
        assert_eq!(board_log.focus.borrow().last(), Some(&false));
        backend.make_view_handle(&board).focus();
        spin_runloop();
        assert!(!is_first_responder(board_view), "focus() on a view that isn't focusable does nothing");

        // blur() from code.
        backend.make_view_handle(&term).focus();
        spin_runloop();
        assert!(is_first_responder(term_view));
        backend.make_view_handle(&term).blur();
        spin_runloop();
        assert!(!is_first_responder(term_view), "blur() resigned");

        backend.set_focusable(&board, true);
        board_log.focus.borrow_mut().clear();
        regression_4335_tapping_a_focusable_view_does_not_blur_it(
            &host,
            board_view,
            label.as_view(),
            plain.as_view(),
            &board_log,
        );
        println!("focusable_view: ok");
    }

    declare_class!(
        /// What the dismiss recognizer's delegate reads of a `UITouch`.
        struct TouchOn;

        unsafe impl ClassType for TouchOn {
            type Super = NSObject;
            type Mutability = mutability::MainThreadOnly;
            const NAME: &'static str = "IdealystTestTouchOn";
        }

        impl DeclaredClass for TouchOn {
            type Ivars = Retained<UIView>;
        }

        unsafe impl TouchOn {
            #[method(view)]
            fn view(&self) -> *const UIView {
                Retained::as_ptr(self.ivars())
            }
        }
    );

    /// The host root's keyboard-dismiss recognizer and its delegate.
    fn dismiss_recognizer(host: &UIView) -> (Retained<NSObject>, Retained<NSObject>) {
        unsafe {
            let all: Retained<NSObject> = msg_send_id![host, gestureRecognizers];
            let count: usize = msg_send![&all, count];
            (0..count)
                .find_map(|i| {
                    let gesture: Retained<NSObject> = msg_send_id![&all, objectAtIndex: i];
                    let delegate: Option<Retained<NSObject>> = msg_send_id![&gesture, delegate];
                    let delegate = delegate?;
                    (delegate.class().name() == "IdealystKeyboardDismissTarget").then_some((gesture, delegate))
                })
                .expect("the host root has the dismiss recognizer")
        }
    }

    /// A tap on `view`, as UIKit runs it: the delegate is asked, the view
    /// gets the touch and passes it up to `host`, then the recognizer fires.
    ///
    /// The climb is made here. A view that doesn't consume a touch calls
    /// `super`, and `UIResponder` passes the touches in the set to the next
    /// responder; this set is empty, so `super` passes nothing on and a
    /// focusable parent of `view` would never hear the tap. No view here
    /// consumes a touch, so every responder up to `host` gets it.
    fn tap(host: &UIView, view: &UIView) {
        let mtm = MainThreadMarker::new().expect("main thread");
        let (gesture, delegate) = dismiss_recognizer(host);
        unsafe {
            let on = Retained::retain(view as *const UIView as *mut UIView).expect("a live view");
            let touch = mtm.alloc::<TouchOn>().set_ivars(on);
            let touch: Retained<TouchOn> = msg_send_id![super(touch), init];
            let receives: bool = msg_send![&delegate, gestureRecognizer: &*gesture, shouldReceiveTouch: &*touch];
            let touches: Retained<NSObject> = msg_send_id![class!(NSSet), set];
            let nil: *mut AnyObject = std::ptr::null_mut();
            let mut responder = Retained::retain(view as *const UIView as *mut UIView)
                .map(|v| Retained::cast::<NSObject>(v));
            while let Some(current) = responder {
                let _: () = msg_send![&current, touchesBegan: &*touches, withEvent: nil];
                if std::ptr::eq(Retained::as_ptr(&current).cast::<UIView>(), host) {
                    break;
                }
                responder = msg_send_id![&current, nextResponder];
            }
            if receives {
                let _: () = msg_send![&delegate, dismiss: &*gesture];
            }
        }
        spin_runloop();
    }

    fn regression_4335_tapping_a_focusable_view_does_not_blur_it(
        host: &UIView,
        board: &UIView,
        inside: &UIView,
        blank: &UIView,
        log: &Log,
    ) {
        tap(host, board);
        assert!(is_first_responder(board), "the tap that focused the view leaves it focused");
        tap(host, board);
        tap(host, inside);
        assert!(is_first_responder(board), "so does a tap on it, or in it, while it has focus");
        assert_eq!(*log.focus.borrow(), [true], "and it never heard a blur");
        tap(host, blank);
        assert!(!is_first_responder(board), "a tap on blank space still takes focus away");
        assert_eq!(*log.focus.borrow(), [true, false]);
        tap(host, inside);
        assert!(is_first_responder(board), "a tap on a plain child focuses the view and leaves it focused");
    }

    /// The edit menu's Paste: offered while the pasteboard has text, and
    /// read through the clipboard SDK from the test's own pasteboard (a
    /// read of the general one outside a user's Paste would ask "Allow
    /// Paste", which a test process can't answer).
    fn paste_reaches_the_view(view: &UIView, log: &Log) {
        let pb: *mut AnyObject = unsafe { msg_send![class!(UIPasteboard), pasteboardWithUniqueName] };
        let _: *mut AnyObject = unsafe { msg_send![pb, retain] };
        backend_ios::use_pasteboard_for_tests(pb);
        let s = NSString::from_str("echo hi");
        let _: () = unsafe { msg_send![pb, setString: &*s] };
        let nil: *mut AnyObject = std::ptr::null_mut();
        let offers: bool = unsafe { msg_send![view, canPerformAction: sel!(paste:), withSender: nil] };
        assert!(offers, "Paste is offered with text on the pasteboard");
        let _: () = unsafe { msg_send![view, paste: nil] };
        backend_ios::use_pasteboard_for_tests(std::ptr::null_mut());
        unsafe {
            let name: *mut AnyObject = msg_send![pb, name];
            let _: () = msg_send![class!(UIPasteboard), removePasteboardWithName: name];
        }
        assert_eq!(texts(log), [("echo hi".into(), TextEventSource::Paste)]);
        log.text.borrow_mut().clear();
    }
}
