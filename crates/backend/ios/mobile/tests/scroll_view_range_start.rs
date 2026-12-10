//! A `scroll_view` on real UIKit reports and accepts offsets from the start
//! of its scroll range, so its top reads 0 as on every other backend.
//!
//! The bug (#2852's native check): UIKit insets a scroll view under the
//! status bar by the safe area, and at its top `contentOffset.y` reads
//! minus that inset (-68 on an iPhone with a Dynamic Island). The backend
//! reported and accepted raw `contentOffset`, so a navigator resetting a
//! page to `(0, 0)` scrolled its first 68 points under the status bar, and
//! `on_scroll` / `node_scroll` read -68 at the top where web reads 0. The
//! inset is stood in for here by `contentInset.top` with the automatic
//! adjustment off; `adjustedContentInset` folds both in the same way.
//!
//! `harness = false`: UIKit is main-thread only. Build for the simulator and
//! run the binary there:
//!
//! ```sh
//! cargo test -p backend-ios-mobile --target aarch64-apple-ios-sim \
//!     --test scroll_view_range_start --no-run
//! xcrun simctl spawn <udid> target/aarch64-apple-ios-sim/debug/deps/scroll_view_range_start-<hash>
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

    use backend_ios::IosBackend;
    use objc2::rc::Retained;
    use objc2::{msg_send, msg_send_id};
    use objc2::Encode as _;
    use objc2_foundation::{CGPoint, CGRect, CGSize, MainThreadMarker};
    use objc2_ui_kit::{UIView, UIWindow};
    use runtime_shared::accessibility::AccessibilityProps;
    use runtime_shared::ScrollAxis;
    use runtime_vocabulary::caps::ScrollOps;

    const WIN_W: f64 = 400.0;
    const WIN_H: f64 = 600.0;
    const INSET: f64 = 68.0;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct UIEdgeInsets {
        top: f64,
        left: f64,
        bottom: f64,
        right: f64,
    }

    unsafe impl objc2::Encode for UIEdgeInsets {
        const ENCODING: objc2::Encoding = objc2::Encoding::Struct(
            "UIEdgeInsets",
            &[f64::ENCODING, f64::ENCODING, f64::ENCODING, f64::ENCODING],
        );
    }

    fn spin() {
        #[link(name = "CoreFoundation", kind = "framework")]
        extern "C" {
            static kCFRunLoopDefaultMode: *const std::ffi::c_void;
            fn CFRunLoopRunInMode(mode: *const std::ffi::c_void, seconds: f64, ret: u8) -> i32;
        }
        unsafe { CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.05, 0) };
    }

    fn raw_offset(view: &UIView) -> f64 {
        let p: CGPoint = unsafe { msg_send![view, contentOffset] };
        p.y
    }

    pub fn run() {
        // SAFETY: `harness = false` — `main` IS the main thread.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        backend_ios::install_scheduler();

        let backend = Rc::new(RefCell::new(IosBackend::new(mtm)));
        backend_ios::install_global_self(Rc::downgrade(&backend));
        let frame = CGRect {
            origin: CGPoint { x: 0.0, y: 0.0 },
            size: CGSize { width: WIN_W, height: WIN_H },
        };
        let window: Retained<UIWindow> =
            unsafe { msg_send_id![mtm.alloc::<UIWindow>(), initWithFrame: frame] };
        let _: () = unsafe { msg_send![&window, setHidden: false] };

        let reported: Rc<RefCell<Vec<f32>>> = Rc::default();
        let on_scroll: Rc<dyn Fn(f32, f32)> = {
            let reported = reported.clone();
            Rc::new(move |_, y| reported.borrow_mut().push(y))
        };
        let scroll = backend.borrow_mut().create_scroll_view(
            ScrollAxis::Vertical,
            Some(on_scroll),
            &AccessibilityProps::default(),
        );
        let view: Retained<UIView> = {
            let v: &UIView = scroll.as_view();
            unsafe { Retained::retain(v as *const UIView as *mut UIView) }.expect("retain")
        };
        unsafe { window.addSubview(&view) };
        let _: () = unsafe { msg_send![&view, setFrame: frame] };
        // UIScrollViewContentInsetAdjustmentNever: the inset is exactly ours.
        let _: () = unsafe { msg_send![&view, setContentInsetAdjustmentBehavior: 2i64] };
        let inset = UIEdgeInsets { top: INSET, left: 0.0, bottom: 0.0, right: 0.0 };
        let _: () = unsafe { msg_send![&view, setContentInset: inset] };
        let size = CGSize { width: WIN_W, height: 4000.0 };
        let _: () = unsafe { msg_send![&view, setContentSize: size] };

        // At the top: raw `contentOffset` is minus the inset, and the
        // backend reads 0.
        let _: () = unsafe { msg_send![&view, setContentOffset: CGPoint { x: 0.0, y: -INSET }] };
        let at_top = backend.borrow().node_scroll(&scroll);
        assert_eq!(at_top, (0.0, 0.0), "the top of the range reads 0");

        // Writing 0 goes to the top of the range, not under the inset.
        let _: () = unsafe { msg_send![&view, setContentOffset: CGPoint { x: 0.0, y: 500.0 }] };
        backend.borrow_mut().set_node_scroll(&scroll, 0.0, 0.0);
        assert_eq!(raw_offset(&view), -INSET, "set_node_scroll(0, 0) lands at the top");

        // The handle (the navigator's and the Robot's path) agrees.
        let handle = backend.borrow().make_scroll_view_handle(&scroll);
        handle.scroll_to(0.0, 300.0);
        assert_eq!(raw_offset(&view), 300.0 - INSET, "the handle's 300 is 300 below the top");
        assert_eq!(backend.borrow().node_scroll(&scroll), (0.0, 300.0));

        // `on_scroll` reports in the same frame (delivered on the next turn).
        reported.borrow_mut().clear();
        handle.scroll_to(0.0, 120.0);
        for _ in 0..4 {
            spin();
        }
        assert_eq!(reported.borrow().last().copied(), Some(120.0), "on_scroll: {:?}", reported.borrow());

        drop(scroll);
        drop(window);
        println!("scroll_view_range_start: 1 passed");
    }
}
