//! Observers (`TouchResponse::observe`, #683) against real AppKit: a child
//! view whose `on_touch` watches a press without owning it, inside a row
//! whose `on_touch` owns it — a Tooltip trigger in a tappable table row.
//!
//! Real `NSEvent`s go to the child's own `mouseDown:` / `mouseDragged:` /
//! `mouseUp:` overrides, so the `FlippedView` dispatch (the observer hearing
//! each event first, the `super` climb to the owner, the takeover) is the
//! code under test.
//!
//! `harness = false`: AppKit builds windows only on the main thread (see
//! `focus_attach.rs`).
//!
//! ```sh
//! cargo test -p backend-macos --test observed_press
//! ```

#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
fn main() {
    imp::run();
}

#[cfg(target_os = "macos")]
mod imp {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    use backend_macos::{MacosBackend, MacosNode};
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send, msg_send_id};
    use objc2_app_kit::{NSBackingStoreType, NSView, NSWindow, NSWindowStyleMask};
    use objc2_foundation::{CGPoint, CGRect, CGSize, MainThreadMarker};
    use runtime_shared::accessibility::AccessibilityProps;
    use runtime_shared::{TouchEvent, TouchPhase, TouchResponse};
    use runtime_vocabulary::caps::{InputOps, ViewOps};

    const LEFT_DOWN: usize = 1;
    const LEFT_UP: usize = 2;
    const LEFT_DRAGGED: usize = 6;
    const SIZE: f64 = 100.0;

    struct Fixture {
        window: Retained<NSWindow>,
        child: Retained<NSView>,
        /// Phases the row (the owner) saw.
        row: Rc<RefCell<Vec<TouchPhase>>>,
        /// Phases the child (the observer) saw.
        observer: Rc<RefCell<Vec<TouchPhase>>>,
        /// Once set, the observer consumes what it hears: it has recognized.
        recognized: Rc<Cell<bool>>,
    }

    fn view_of(node: &MacosNode) -> Retained<NSView> {
        match node {
            MacosNode::View(v) => v.clone(),
            MacosNode::Label(l) => Retained::into_super(Retained::into_super(l.clone())),
        }
    }

    fn frame(v: &NSView) {
        let r = CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: SIZE, height: SIZE } };
        let _: () = unsafe { msg_send![v, setFrame: r] };
    }

    /// An observing child inside a row. `row_owns` picks whether the row
    /// consumes the press or ignores it.
    fn fixture(mtm: MainThreadMarker, backend: &mut MacosBackend, row_owns: bool) -> Fixture {
        let child = backend.create_view(&AccessibilityProps::default());
        let row = backend.create_view(&AccessibilityProps::default());
        let row_log = Rc::new(RefCell::new(Vec::new()));
        let observer = Rc::new(RefCell::new(Vec::new()));
        let recognized = Rc::new(Cell::new(false));
        let r = row_log.clone();
        backend.install_touch_handler(
            &row,
            Rc::new(move |ev: &TouchEvent| {
                r.borrow_mut().push(ev.phase);
                if row_owns {
                    TouchResponse::CONSUMED
                } else {
                    TouchResponse::IGNORED
                }
            }),
        );
        let (o, rec) = (observer.clone(), recognized.clone());
        backend.install_touch_handler(
            &child,
            Rc::new(move |ev: &TouchEvent| {
                o.borrow_mut().push(ev.phase);
                if rec.get() {
                    TouchResponse::CONSUMED
                } else {
                    TouchResponse::OBSERVED
                }
            }),
        );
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
        let child_view = view_of(&child);
        let row_view = view_of(&row);
        frame(&child_view);
        frame(&row_view);
        unsafe {
            row_view.addSubview(&child_view);
            content.addSubview(&row_view);
        }
        Fixture { window, child: child_view, row: row_log, observer, recognized }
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

    fn down(fx: &Fixture) {
        let e = mouse(LEFT_DOWN, &fx.window, 10.0, 10.0);
        let _: () = unsafe { msg_send![&*fx.child, mouseDown: &*e] };
    }
    fn drag(fx: &Fixture) {
        let e = mouse(LEFT_DRAGGED, &fx.window, 12.0, 12.0);
        let _: () = unsafe { msg_send![&*fx.child, mouseDragged: &*e] };
    }
    fn up(fx: &Fixture) {
        let e = mouse(LEFT_UP, &fx.window, 12.0, 12.0);
        let _: () = unsafe { msg_send![&*fx.child, mouseUp: &*e] };
    }

    use TouchPhase::{Began, Cancelled, Ended, Moved};

    /// A short press on an observer still reaches the row that owns it: the
    /// observer hears every phase first and the row gets the whole press.
    fn regression_683_short_press_on_an_observer_reaches_the_row(mtm: MainThreadMarker, b: &mut MacosBackend) {
        let fx = fixture(mtm, b, true);
        down(&fx);
        drag(&fx);
        up(&fx);
        assert_eq!(*fx.observer.borrow(), [Began, Moved, Ended]);
        assert_eq!(*fx.row.borrow(), [Began, Moved, Ended], "the row owns the short press");
        fx.window.close();
    }

    /// An observer that recognizes and consumes a drag takes the press: the
    /// row hears `Cancelled` in its place and nothing after.
    fn regression_683_observer_that_recognizes_takes_the_press_from_the_row(
        mtm: MainThreadMarker,
        b: &mut MacosBackend,
    ) {
        let fx = fixture(mtm, b, true);
        down(&fx);
        fx.recognized.set(true);
        drag(&fx);
        up(&fx);
        assert_eq!(*fx.observer.borrow(), [Began, Moved, Ended]);
        assert_eq!(*fx.row.borrow(), [Began, Cancelled], "the row lost the press to the observer");
        fx.window.close();
    }

    /// Taking the press over on the release cancels the row's press rather
    /// than ending it, so the row's tap never fires.
    fn regression_683_observer_taking_the_release_cancels_the_row(mtm: MainThreadMarker, b: &mut MacosBackend) {
        let fx = fixture(mtm, b, true);
        down(&fx);
        fx.recognized.set(true);
        up(&fx);
        assert_eq!(*fx.row.borrow(), [Began, Cancelled]);
        // The next press starts clean: nobody is left owning or observing.
        fx.recognized.set(false);
        down(&fx);
        up(&fx);
        assert_eq!(*fx.row.borrow(), [Began, Cancelled, Began, Ended]);
        assert_eq!(*fx.observer.borrow(), [Began, Ended, Began, Ended]);
        fx.window.close();
    }

    /// With no owner above it an observer still hears the whole press.
    fn observer_without_an_owner_hears_the_whole_press(mtm: MainThreadMarker, b: &mut MacosBackend) {
        let fx = fixture(mtm, b, false);
        down(&fx);
        drag(&fx);
        up(&fx);
        assert_eq!(*fx.observer.borrow(), [Began, Moved, Ended]);
        assert_eq!(*fx.row.borrow(), [Began], "the ignoring row only heard the down");
        fx.window.close();
    }

    pub fn run() {
        extern "C" {
            fn pthread_main_np() -> std::os::raw::c_int;
        }
        assert!(unsafe { pthread_main_np() } != 0, "observed_press must run on the main thread (harness = false)");
        // SAFETY: checked just above — this is the main thread.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        backend_macos::install_scheduler();
        let mut backend = MacosBackend::new(mtm);
        let tests: [(&str, fn(MainThreadMarker, &mut MacosBackend)); 4] = [
            ("regression_683_short_press_on_an_observer_reaches_the_row", regression_683_short_press_on_an_observer_reaches_the_row),
            (
                "regression_683_observer_that_recognizes_takes_the_press_from_the_row",
                regression_683_observer_that_recognizes_takes_the_press_from_the_row,
            ),
            ("regression_683_observer_taking_the_release_cancels_the_row", regression_683_observer_taking_the_release_cancels_the_row),
            ("observer_without_an_owner_hears_the_whole_press", observer_without_an_owner_hears_the_whole_press),
        ];
        for (name, t) in tests {
            t(mtm, &mut backend);
            println!("test {name} ... ok");
        }
        println!("test result: ok. {} passed", tests.len());
    }
}
