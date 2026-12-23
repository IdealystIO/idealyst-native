//! The live setters on real UIKit: each updates the mounted view in place,
//! as web's does (#3943).
//!
//! `harness = false`: UIKit is main-thread only. Build for the simulator
//! and run the binary there:
//!
//! ```sh
//! cargo test -p backend-ios-mobile --target aarch64-apple-ios-sim \
//!     --test live_setters --no-run
//! xcrun simctl spawn booted target/aarch64-apple-ios-sim/debug/deps/live_setters-<hash>
//! ```

#[cfg(not(target_os = "ios"))]
fn main() {}

#[cfg(target_os = "ios")]
fn main() {
    imp::run();
}

#[cfg(target_os = "ios")]
mod imp {
    use std::rc::Rc;

    use backend_ios::IosBackend;
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send, msg_send_id};
    use objc2_foundation::{CGPoint, CGRect, CGSize, MainThreadMarker};
    use objc2_ui_kit::UIView;
    use runtime_shared::accessibility::AccessibilityProps;
    use runtime_shared::primitives::activity_indicator::ActivityIndicatorSize;
    use runtime_shared::{Color, PressActivation};
    use runtime_vocabulary::caps::{
        ActivityIndicatorOps, InputOps, PressableOps, SliderOps, TextInputOps, TextOps, ViewOps,
    };

    fn recognizers(view: &UIView) -> Vec<Retained<AnyObject>> {
        let arr: *mut AnyObject = unsafe { msg_send![view, gestureRecognizers] };
        if arr.is_null() {
            return Vec::new();
        }
        let n: usize = unsafe { msg_send![arr, count] };
        (0..n).map(|i| unsafe { msg_send_id![arr, objectAtIndex: i] }).collect()
    }

    fn live_preserves_focus(backend: &mut IosBackend) {
        let node = backend.create_view(&AccessibilityProps::default());
        backend.set_preserves_focus(&node, true);
        let on: isize = unsafe { msg_send![node.as_view(), tag] };
        backend.set_preserves_focus(&node, false);
        let off: isize = unsafe { msg_send![node.as_view(), tag] };
        assert_ne!(on, 0);
        assert_eq!(off, 0);
    }

    fn live_pressable_activation(backend: &mut IosBackend) {
        let node = backend.create_pressable(Rc::new(|| {}), &AccessibilityProps::default());
        let is_long = |view: &UIView| -> Vec<bool> {
            recognizers(view)
                .iter()
                .map(|gr| unsafe { msg_send![&**gr, isKindOfClass: class!(UILongPressGestureRecognizer)] })
                .collect()
        };
        assert_eq!(is_long(node.as_view()), [false]);
        backend.set_pressable_activation(&node, Rc::new(|| {}), PressActivation::Down);
        assert_eq!(is_long(node.as_view()), [true], "the tap is replaced, not joined");
        backend.set_pressable_activation(&node, Rc::new(|| {}), PressActivation::Release);
        assert_eq!(is_long(node.as_view()), [false]);
    }

    fn live_slider_range(backend: &mut IosBackend) {
        let node = backend.create_slider(8.0, 0.0, 10.0, None, Rc::new(|_| {}), &AccessibilityProps::default());
        backend.update_slider_range(&node, 0.0, 5.0, None);
        let max: f32 = unsafe { msg_send![node.as_view(), maximumValue] };
        let value: f32 = unsafe { msg_send![node.as_view(), value] };
        assert_eq!((max, value), (5.0, 5.0));
    }

    fn live_activity_indicator_color(backend: &mut IosBackend) {
        let node = backend.create_activity_indicator(
            ActivityIndicatorSize::Small,
            None,
            &AccessibilityProps::default(),
        );
        backend.update_activity_indicator_color(&node, Some(&Color("#ff0000".into())));
        let color: Retained<AnyObject> = unsafe { msg_send_id![node.as_view(), color] };
        let red: Retained<AnyObject> = unsafe {
            msg_send_id![class!(UIColor), colorWithRed: 1.0f64, green: 0.0f64, blue: 0.0f64, alpha: 1.0f64]
        };
        let same: bool = unsafe { msg_send![&color, isEqual: &*red] };
        assert!(same);
    }

    fn live_selectable(backend: &mut IosBackend) {
        let node = backend.create_switchable_text("words", false, &AccessibilityProps::default());
        let view = node.as_view();
        let _: () = unsafe {
            msg_send![view, setFrame: CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: 100.0, height: 30.0 } }]
        };
        let state = |view: &UIView| -> (bool, bool) {
            let nil: *mut AnyObject = std::ptr::null_mut();
            unsafe {
                (
                    msg_send![view, isSelectable],
                    msg_send![view, pointInside: CGPoint { x: 5.0, y: 5.0 }, withEvent: nil],
                )
            }
        };
        assert_eq!(state(view), (false, false), "off: touches pass through, as over a label");
        backend.set_text_selectable(&node, true);
        assert_eq!(state(view), (true, true));
        backend.set_text_selectable(&node, false);
        assert_eq!(state(view), (false, false));
    }

    fn live_text_area(backend: &mut IosBackend) {
        let a11y = AccessibilityProps::default();
        let node = backend.create_text_area("", None, true, None, None, Rc::new(|_| {}), None, &a11y);
        let tracks = |view: &UIView| -> bool {
            unsafe {
                let container: Retained<AnyObject> = msg_send_id![view, textContainer];
                msg_send![&container, widthTracksTextView]
            }
        };
        backend.update_text_area_layout(&node, false, None, None);
        assert!(!tracks(node.as_view()));
        backend.update_text_area_layout(&node, true, Some(2), Some(4));
        assert!(tracks(node.as_view()));
        backend.update_text_area_placeholder(&node, Some("Reply"));
        backend.update_text_area_placeholder(&node, None);
    }

    pub fn run() {
        // SAFETY: `harness = false` — `main` IS the main thread.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        backend_ios::install_scheduler();
        let mut backend = IosBackend::new(mtm);
        let tests: [(&str, fn(&mut IosBackend)); 6] = [
            ("live_preserves_focus", live_preserves_focus),
            ("live_pressable_activation", live_pressable_activation),
            ("live_slider_range", live_slider_range),
            ("live_activity_indicator_color", live_activity_indicator_color),
            ("live_selectable", live_selectable),
            ("live_text_area", live_text_area),
        ];
        for (name, t) in tests {
            t(&mut backend);
            println!("test {name} ... ok");
        }
        println!("live_setters: {} passed", tests.len());
    }
}
