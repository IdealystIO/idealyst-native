//! A focusable `view` against real AppKit (`src/imp/focus_view.rs`,
//! LumiTask #3034): attach-safe `ViewHandle::focus`, a press focusing it,
//! its own focus reports, its key handlers running in the key monitor
//! before the app-level sinks, unprevented keys becoming `on_text` through
//! the input context, an input method's commit, Paste through the
//! responder chain, and a keys-only view staying out of text input.
//!
//! Keys are posted as the NSEvents a keyboard produces (the robot's
//! `native_key`) and delivered by `-[NSApplication sendEvent:]`, so they
//! take the real path: local monitor, then the first responder's
//! `keyDown:`, then `interpretKeyEvents:`.
//!
//! `harness = false`: AppKit windows and the event queue are main-thread
//! only, and libtest runs cases on worker threads. It opens one window.
//!
//! ```sh
//! cargo test -p backend-macos --test focusable_view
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
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send, msg_send_id, sel};
    use objc2_app_kit::{NSBackingStoreType, NSView, NSWindow, NSWindowStyleMask};
    use objc2_foundation::{CGPoint, CGRect, CGSize, MainThreadMarker, NSRange, NSString};
    use runtime_scene::Host;
    use runtime_shared::accessibility::AccessibilityProps;
    use runtime_shared::primitives::key::{AppKeyEvent, KeyEvent, KeyOutcome, KeyPhase, KeyboardSink};
    use runtime_shared::{TextEvent, TextEventSource};
    use runtime_vocabulary::caps::{AppEnvOps, InputOps, IntrospectionOps, KeyChord, LifecycleOps, TextInputOps, ViewOps};

    const LEFT_DOWN: usize = 1;
    const LEFT_UP: usize = 2;

    /// Pull every queued event and send it, as `-[NSApplication run]` does,
    /// for `turns` × 10 ms. Deferred focus reports run in the same turns.
    fn pump(app: &AnyObject, turns: usize) {
        let mode = NSString::from_str("kCFRunLoopDefaultMode");
        for _ in 0..turns {
            loop {
                let until: Retained<AnyObject> =
                    unsafe { msg_send_id![class!(NSDate), dateWithTimeIntervalSinceNow: 0.01f64] };
                let event: *mut AnyObject = unsafe {
                    msg_send![app, nextEventMatchingMask: usize::MAX, untilDate: &*until, inMode: &*mode, dequeue: true]
                };
                if event.is_null() {
                    break;
                }
                let _: () = unsafe { msg_send![app, sendEvent: event] };
            }
        }
    }

    fn view_of(node: &MacosNode) -> Retained<NSView> {
        match node {
            MacosNode::View(v) => v.clone(),
            MacosNode::Label(l) => Retained::into_super(Retained::into_super(l.clone())),
        }
    }

    fn first_responder(window: &NSWindow) -> *mut AnyObject {
        unsafe { msg_send![window, firstResponder] }
    }

    fn is(responder: *mut AnyObject, view: &NSView) -> bool {
        std::ptr::eq(responder as *const NSView, view as *const NSView)
    }

    fn set_frame(view: &NSView, x: f64, y: f64, w: f64, h: f64) {
        let r = CGRect { origin: CGPoint { x, y }, size: CGSize { width: w, height: h } };
        let _: () = unsafe { msg_send![view, setFrame: r] };
    }

    /// Recorded traffic of one focusable view.
    #[derive(Default)]
    struct Log {
        downs: RefCell<Vec<KeyEvent>>,
        ups: RefCell<Vec<KeyEvent>>,
        text: RefCell<Vec<TextEvent>>,
        focus: RefCell<Vec<bool>>,
    }

    /// Make `node` focusable with every handler: Enter, "x" and anything
    /// composing are prevented; other keys are not.
    fn wire(backend: &mut MacosBackend, node: &MacosNode, log: &Rc<Log>, text: bool) {
        let down = {
            let log = log.clone();
            Rc::new(move |e: &KeyEvent| {
                log.downs.borrow_mut().push(e.clone());
                if e.key == "Enter" || e.key == "x" || e.composing {
                    KeyOutcome::PreventDefault
                } else {
                    KeyOutcome::Default
                }
            }) as runtime_shared::primitives::key::KeyDownHandler
        };
        let up = {
            let log = log.clone();
            Rc::new(move |e: &KeyEvent| {
                log.ups.borrow_mut().push(e.clone());
                KeyOutcome::Default
            }) as runtime_shared::KeyUpHandler
        };
        let focus = {
            let log = log.clone();
            Rc::new(move |f: bool| log.focus.borrow_mut().push(f)) as runtime_shared::FocusWithinHandler
        };
        backend.install_own_focus_handler(node, focus);
        backend.install_key_handlers(node, Some(down), Some(up));
        if text {
            let log = log.clone();
            backend.install_text_handler(node, Rc::new(move |e: &TextEvent| log.text.borrow_mut().push(e.clone())));
        }
        backend.set_focusable(node, true);
    }

    fn texts(log: &Log) -> Vec<(String, TextEventSource)> {
        log.text.borrow().iter().map(|e| (e.text.clone(), e.source)).collect()
    }

    /// Whether `want` appears in `got` in order. The window is key while
    /// the test runs, so a real key someone types then lands in it too;
    /// the posted keys are checked as a subsequence so that can't fail it.
    fn in_order<T: PartialEq>(got: &[T], want: &[T]) -> bool {
        let mut it = got.iter();
        want.iter().all(|w| it.any(|g| g == w))
    }

    fn mouse(kind: usize, window: &NSWindow, x: f64, y: f64) -> Retained<AnyObject> {
        let ctx: *mut AnyObject = std::ptr::null_mut();
        let number: isize = unsafe { msg_send![window, windowNumber] };
        unsafe {
            msg_send_id![
                class!(NSEvent),
                mouseEventWithType: kind,
                location: CGPoint { x, y },
                modifierFlags: 0usize,
                timestamp: 0.0f64,
                windowNumber: number,
                context: ctx,
                eventNumber: 0isize,
                clickCount: 1isize,
                pressure: 1.0f32,
            ]
        }
    }

    pub fn run() {
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        backend_macos::install_scheduler();
        let app: Retained<AnyObject> = unsafe { msg_send_id![class!(NSApplication), sharedApplication] };
        // A regular app, so its window can become key.
        let _: bool = unsafe { msg_send![&*app, setActivationPolicy: 0isize] };
        let rect = CGRect { origin: CGPoint { x: 100.0, y: 100.0 }, size: CGSize { width: 400.0, height: 300.0 } };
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

        // The terminal: focusable with on_text. A text field beside it, and
        // a keys-only focusable view (a game board).
        let mut root = backend.create_view(&a11y);
        let term = backend.create_view(&a11y);
        let board = backend.create_view(&a11y);
        let field = backend.create_text_input("", None, Rc::new(|_s: String| {}), None, None, false, &a11y);
        let term_log: Rc<Log> = Rc::default();
        let board_log: Rc<Log> = Rc::default();
        wire(&mut backend, &term, &term_log, true);
        wire(&mut backend, &board, &board_log, false);

        // Attach-safe: a focus asked for before the view has a window lands
        // once it has one.
        backend.make_view_handle(&term).focus();
        backend.insert(&mut root, term.clone());
        backend.insert(&mut root, board.clone());
        backend.insert(&mut root, field.clone());
        backend.finish(root);

        let app_keys: Rc<RefCell<Vec<AppKeyEvent>>> = Rc::default();
        {
            let app_keys = app_keys.clone();
            backend.set_keyboard_sink(Some(KeyboardSink::new(
                move |e| {
                    app_keys.borrow_mut().push(e.clone());
                    KeyOutcome::Default
                },
                || {},
            )));
        }

        let _: () = unsafe { msg_send![&*app, activateIgnoringOtherApps: true] };
        window.makeKeyAndOrderFront(None);
        pump(&app, 5);
        let term_view = view_of(&term);
        let board_view = view_of(&board);
        let field_view = view_of(&field);
        assert!(is(first_responder(&window), &term_view), "focus() before attach focused the view once attached");
        assert_eq!(*term_log.focus.borrow(), [true], "on_focus_change heard the focus");

        let press = |node: &MacosNode, spec: &str| {
            let p = KeyChord::parse(spec).unwrap().resolve(backend.shortcut_modifier_is_meta());
            let inject = backend.native_key(node, &p).expect("a window to send keys to");
            inject().expect("posted");
            pump(&app, 5);
        };

        keys_and_typed_text(&term, &term_log, &app_keys, &press);
        input_method_commit(&term_view, &term_log, &term, &press);
        paste_reaches_the_view(&app, &term_log);
        keys_only_view_is_no_text_client(&window, &app, &board, &board_view, &board_log, &term_log, &press);
        press_focuses_and_turning_off_blurs(&mut backend, &app, &window, &term, &term_view, &field_view, &term_log);

        backend.set_keyboard_sink(None);
        println!("focusable_view: ok");
    }

    /// The view's key handlers run first; the app sinks still hear a key the
    /// view prevented; an unprevented character becomes `Typed` text, a
    /// prevented one (and Enter, which makes no text) doesn't; key-ups reach
    /// `on_key_up`.
    fn keys_and_typed_text(
        term: &MacosNode,
        log: &Log,
        app_keys: &RefCell<Vec<AppKeyEvent>>,
        press: &dyn Fn(&MacosNode, &str),
    ) {
        for k in ["h", "i", "x", "Enter", "!"] {
            press(term, k);
        }
        let downs: Vec<String> = log.downs.borrow().iter().map(|e| e.key.clone()).collect();
        assert!(in_order(&downs, &["h", "i", "x", "Enter", "!"].map(String::from)), "on_key_down heard every key: {downs:?}");
        assert!(log.downs.borrow().iter().all(|e| e.selection_start == 0 && e.selection_end == 0));
        assert!(log.downs.borrow().iter().any(|e| e.key == "!" && e.shift), "! carries shift");
        let ups: Vec<String> = log.ups.borrow().iter().map(|e| e.key.clone()).collect();
        assert!(ups.contains(&"h".to_string()) && ups.contains(&"Enter".to_string()), "on_key_up: {ups:?}");
        let got = texts(log);
        let typed = |t: &str| (t.to_string(), TextEventSource::Typed);
        assert!(in_order(&got, &[typed("h"), typed("i"), typed("!")]), "unprevented characters typed: {got:?}");
        assert!(!got.iter().any(|(t, _)| t == "x" || t.contains('\r') || t.contains('\n')), "x and Enter prevented: {got:?}");
        let heard = |k: &str| app_keys.borrow().iter().any(|e| e.phase == KeyPhase::Down && e.key == k);
        assert!(heard("x") && heard("Enter"), "the app sinks hear keys the view prevented");
        log.text.borrow_mut().clear();
    }

    /// An input method's composition is held (keys go to it, `composing`),
    /// and its commit arrives as one `Ime` event; text inserted outside a
    /// key press (the character viewer) is `Ime` too.
    fn input_method_commit(view: &NSView, log: &Log, term: &MacosNode, press: &dyn Fn(&MacosNode, &str)) {
        let marked = NSString::from_str("ni");
        let none = NSRange { location: usize::MAX >> 1, length: 0 };
        let _: () = unsafe {
            msg_send![view, setMarkedText: &*marked, selectedRange: NSRange { location: 2, length: 0 }, replacementRange: none]
        };
        let has: bool = unsafe { msg_send![view, hasMarkedText] };
        assert!(has, "the composition is held");
        let range: NSRange = unsafe { msg_send![view, markedRange] };
        assert_eq!((range.location, range.length), (0, 2));
        // A key while composing: on_key_down sees `composing` (and here
        // prevents it, as an app that ignores composing keys would not).
        press(term, "a");
        assert!(log.downs.borrow().last().unwrap().composing, "a key during a composition is composing");
        log.text.borrow_mut().clear();
        let committed = NSString::from_str("日本");
        let _: () = unsafe { msg_send![view, insertText: &*committed, replacementRange: none] };
        assert_eq!(texts(log).last(), Some(&("日本".into(), TextEventSource::Ime)), "the commit is one Ime event");
        let has: bool = unsafe { msg_send![view, hasMarkedText] };
        assert!(!has, "the commit ends the composition");
        let emoji = NSString::from_str("🙂");
        let _: () = unsafe { msg_send![view, insertText: &*emoji, replacementRange: none] };
        assert_eq!(texts(log).last(), Some(&("🙂".into(), TextEventSource::Ime)), "inserted outside a key press");
        log.text.borrow_mut().clear();
    }

    /// The Edit menu's Paste is a `paste:` sent down the responder chain:
    /// it reaches the focused view and reads the pasteboard through the
    /// clipboard SDK. A named pasteboard, so the run doesn't touch what the
    /// person running it copied.
    fn paste_reaches_the_view(app: &AnyObject, log: &Log) {
        let pb: Retained<AnyObject> = unsafe { msg_send_id![class!(NSPasteboard), pasteboardWithUniqueName] };
        let _: isize = unsafe { msg_send![&*pb, clearContents] };
        let ty = NSString::from_str("public.utf8-plain-text");
        let s = NSString::from_str("ls -la\n");
        let _: bool = unsafe { msg_send![&*pb, setString: &*s, forType: &*ty] };
        clipboard::use_pasteboard_for_tests(Retained::as_ptr(&pb) as *mut std::ffi::c_void);
        let nil: *mut AnyObject = std::ptr::null_mut();
        let handled: bool = unsafe { msg_send![app, sendAction: sel!(paste:), to: nil, from: nil] };
        clipboard::use_pasteboard_for_tests(std::ptr::null_mut());
        let _: () = unsafe { msg_send![&*pb, releaseGlobally] };
        assert!(handled, "a focused text-taking view answers Paste");
        assert_eq!(texts(log).last(), Some(&("ls -la\n".into(), TextEventSource::Paste)));
        log.text.borrow_mut().clear();
    }

    /// A focusable view without `on_text` hears keys but is no text client:
    /// no input context, no Paste, and its unprevented characters type
    /// nothing anywhere.
    fn keys_only_view_is_no_text_client(
        window: &NSWindow,
        app: &AnyObject,
        board: &MacosNode,
        board_view: &NSView,
        board_log: &Log,
        term_log: &Log,
        press: &dyn Fn(&MacosNode, &str),
    ) {
        let _: bool = unsafe { msg_send![window, makeFirstResponder: board_view] };
        pump(app, 5);
        assert!(is(first_responder(window), board_view));
        let ctx: *mut AnyObject = unsafe { msg_send![board_view, inputContext] };
        assert!(ctx.is_null(), "a keys-only view has no input context");
        let pastes: bool = unsafe { msg_send![board_view, respondsToSelector: sel!(paste:)] };
        assert!(!pastes, "a keys-only view doesn't offer Paste");
        press(board, "t");
        assert_eq!(board_log.downs.borrow().last().map(|e| e.key.as_str()), Some("t"));
        assert!(!term_log.text.borrow().iter().any(|e| e.text == "t"), "the terminal lost focus and heard nothing");
        assert_eq!(term_log.focus.borrow().last(), Some(&false), "on_focus_change(false) when focus moved away");
        assert_eq!(board_log.focus.borrow().last(), Some(&true));
    }

    /// A press on the focusable view takes focus from a text field, and
    /// turning `focusable` off while it holds focus gives focus up.
    fn press_focuses_and_turning_off_blurs(
        backend: &mut MacosBackend,
        app: &AnyObject,
        window: &NSWindow,
        term: &MacosNode,
        term_view: &NSView,
        field_view: &NSView,
        log: &Log,
    ) {
        let content: Retained<NSView> = window.contentView().unwrap();
        set_frame(term_view, 0.0, 0.0, 200.0, 100.0);
        let _: () = unsafe { msg_send![&*content, setNeedsLayout: false] };
        let _: bool = unsafe { msg_send![window, makeFirstResponder: field_view] };
        pump(app, 5);
        // Window base coordinates: the view's centre.
        let centre: CGPoint = unsafe {
            let local = CGPoint { x: 100.0, y: 50.0 };
            let nil: *mut AnyObject = std::ptr::null_mut();
            msg_send![term_view, convertPoint: local, toView: nil]
        };
        let down = mouse(LEFT_DOWN, window, centre.x, centre.y);
        let _: () = unsafe { msg_send![term_view, mouseDown: &*down] };
        let up = mouse(LEFT_UP, window, centre.x, centre.y);
        let _: () = unsafe { msg_send![term_view, mouseUp: &*up] };
        pump(app, 5);
        assert!(is(first_responder(window), term_view), "a press focused the view");
        assert_eq!(log.focus.borrow().last(), Some(&true));
        backend.set_focusable(term, false);
        pump(app, 5);
        assert!(!is(first_responder(window), term_view), "focusable = false gave focus up");
        assert_eq!(log.focus.borrow().last(), Some(&false));
        let accepts: bool = unsafe { msg_send![term_view, acceptsFirstResponder] };
        assert!(!accepts);
        backend.make_view_handle(term).focus();
        pump(app, 5);
        assert!(!is(first_responder(window), term_view), "focus() on a view that isn't focusable does nothing");
    }
}
