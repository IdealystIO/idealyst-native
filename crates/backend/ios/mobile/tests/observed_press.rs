//! Observers (`TouchResponse::observe`, #683) on real UIKit: a child view
//! whose `on_touch` watches a touch without owning it, inside a row whose
//! `on_touch` owns it — a Tooltip trigger in a tappable table row.
//!
//! The touch phases go to the child's own `touchesBegan:` / `Moved:` /
//! `Ended:` overrides and climb the responder chain through `super`, so the
//! `IdealystTouchView` dispatch (the observer hearing each phase first, the
//! climb to the owner, the takeover) is the code under test. As in
//! `press_down.rs`, a test process can't make UIKit run a real touch through
//! its event system, so the touch is a bare `UITouch` sent to the views
//! directly.
//!
//! `harness = false`: UIKit is main-thread only. Build for the simulator
//! and run the binary there:
//!
//! ```sh
//! cargo test -p backend-ios-mobile --target aarch64-apple-ios-sim \
//!     --test observed_press --no-run
//! xcrun simctl spawn booted target/aarch64-apple-ios-sim/debug/deps/observed_press-<hash>
//! ```

#[cfg(not(target_os = "ios"))]
fn main() {}

#[cfg(target_os = "ios")]
fn main() {
    imp::run();
}

#[cfg(target_os = "ios")]
mod imp {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    use backend_ios::{IosBackend, IosNode};
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send, msg_send_id};
    use objc2_foundation::{CGPoint, CGRect, CGSize, MainThreadMarker};
    use objc2_ui_kit::UIWindow;
    use runtime_shared::accessibility::AccessibilityProps;
    use runtime_shared::{TouchEvent, TouchPhase, TouchResponse};
    use runtime_vocabulary::caps::{InputOps, ViewOps};

    use TouchPhase::{Began, Cancelled, Ended, Moved};

    fn frame(x: f64, y: f64, w: f64, h: f64) -> CGRect {
        CGRect { origin: CGPoint { x, y }, size: CGSize { width: w, height: h } }
    }

    struct Fixture {
        _window: Retained<UIWindow>,
        child: IosNode,
        /// Phases the row (the owner) saw.
        row: Rc<RefCell<Vec<TouchPhase>>>,
        /// Phases the child (the observer) saw.
        observer: Rc<RefCell<Vec<TouchPhase>>>,
        /// Once set, the observer consumes what it hears: it has recognized.
        recognized: Rc<Cell<bool>>,
    }

    /// An observing child inside a row. `row_owns` picks whether the row
    /// consumes the touch or ignores it.
    fn fixture(mtm: MainThreadMarker, backend: &mut IosBackend, row_owns: bool) -> Fixture {
        let a11y = AccessibilityProps::default();
        let child = backend.create_view(&a11y);
        let row = backend.create_view(&a11y);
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
        let window: Retained<UIWindow> =
            unsafe { msg_send_id![mtm.alloc::<UIWindow>(), initWithFrame: frame(0.0, 0.0, 400.0, 800.0)] };
        let _: () = unsafe { msg_send![&window, makeKeyAndVisible] };
        unsafe {
            let _: () = msg_send![row.as_view(), setFrame: frame(0.0, 0.0, 400.0, 200.0)];
            let _: () = msg_send![child.as_view(), setFrame: frame(10.0, 10.0, 100.0, 44.0)];
            let _: () = msg_send![row.as_view(), addSubview: child.as_view()];
            let _: () = msg_send![&window, addSubview: row.as_view()];
        }
        Fixture { _window: window, child, row: row_log, observer, recognized }
    }

    /// One finger: a `UITouch` in a set, reused for every phase of the press
    /// (UIKit keeps one `UITouch` per finger from `Began` to the end).
    fn finger() -> Retained<AnyObject> {
        let touch: Retained<AnyObject> = unsafe { msg_send_id![class!(UITouch), new] };
        unsafe { msg_send_id![class!(NSSet), setWithObject: &*touch] }
    }

    fn send(fx: &Fixture, touches: &AnyObject, phase: TouchPhase) {
        let nil: *mut AnyObject = std::ptr::null_mut();
        let view = fx.child.as_view();
        unsafe {
            match phase {
                Began => msg_send![view, touchesBegan: touches, withEvent: nil],
                Moved => msg_send![view, touchesMoved: touches, withEvent: nil],
                Ended => msg_send![view, touchesEnded: touches, withEvent: nil],
                _ => msg_send![view, touchesCancelled: touches, withEvent: nil],
            }
        }
    }

    /// A short press on an observer still reaches the row that owns it.
    fn regression_683_short_press_on_an_observer_reaches_the_row(mtm: MainThreadMarker, b: &mut IosBackend) {
        let fx = fixture(mtm, b, true);
        let t = finger();
        send(&fx, &t, Began);
        send(&fx, &t, Moved);
        send(&fx, &t, Ended);
        assert_eq!(*fx.observer.borrow(), [Began, Moved, Ended]);
        assert_eq!(*fx.row.borrow(), [Began, Moved, Ended], "the row owns the short press");
    }

    /// An observer that recognizes and consumes a move takes the touch: the
    /// row hears `Cancelled` in its place and nothing after.
    fn regression_683_observer_that_recognizes_takes_the_touch_from_the_row(
        mtm: MainThreadMarker,
        b: &mut IosBackend,
    ) {
        let fx = fixture(mtm, b, true);
        let t = finger();
        send(&fx, &t, Began);
        fx.recognized.set(true);
        send(&fx, &t, Moved);
        send(&fx, &t, Ended);
        assert_eq!(*fx.observer.borrow(), [Began, Moved, Ended]);
        assert_eq!(*fx.row.borrow(), [Began, Cancelled], "the row lost the touch to the observer");
    }

    /// Taking the touch over on the lift cancels the row's touch rather than
    /// ending it; the next touch starts clean.
    fn regression_683_observer_taking_the_lift_cancels_the_row(mtm: MainThreadMarker, b: &mut IosBackend) {
        let fx = fixture(mtm, b, true);
        let t = finger();
        send(&fx, &t, Began);
        fx.recognized.set(true);
        send(&fx, &t, Ended);
        assert_eq!(*fx.row.borrow(), [Began, Cancelled]);
        fx.recognized.set(false);
        let t = finger();
        send(&fx, &t, Began);
        send(&fx, &t, Ended);
        assert_eq!(*fx.row.borrow(), [Began, Cancelled, Began, Ended]);
        assert_eq!(*fx.observer.borrow(), [Began, Ended, Began, Ended]);
    }

    /// With no owner above it an observer still hears the whole touch.
    fn observer_without_an_owner_hears_the_whole_touch(mtm: MainThreadMarker, b: &mut IosBackend) {
        let fx = fixture(mtm, b, false);
        let t = finger();
        send(&fx, &t, Began);
        send(&fx, &t, Moved);
        send(&fx, &t, Ended);
        assert_eq!(*fx.observer.borrow(), [Began, Moved, Ended]);
        assert_eq!(*fx.row.borrow(), [Began], "the ignoring row only heard the touch begin");
    }

    pub fn run() {
        // SAFETY: `harness = false` — `main` IS the main thread.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        backend_ios::install_scheduler();
        let mut backend = IosBackend::new(mtm);
        let tests: [(&str, fn(MainThreadMarker, &mut IosBackend)); 4] = [
            ("regression_683_short_press_on_an_observer_reaches_the_row", regression_683_short_press_on_an_observer_reaches_the_row),
            (
                "regression_683_observer_that_recognizes_takes_the_touch_from_the_row",
                regression_683_observer_that_recognizes_takes_the_touch_from_the_row,
            ),
            ("regression_683_observer_taking_the_lift_cancels_the_row", regression_683_observer_taking_the_lift_cancels_the_row),
            ("observer_without_an_owner_hears_the_whole_touch", observer_without_an_owner_hears_the_whole_touch),
        ];
        for (name, t) in tests {
            t(mtm, &mut backend);
            println!("test {name} ... ok");
        }
        println!("observed_press: {} passed", tests.len());
    }
}
