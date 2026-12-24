//! `button`'s `leading_icon` / `trailing_icon` on real UIKit (#3982): the
//! icon views either side of the title, as web lays out its row.
//!
//! `harness = false`: UIKit is main-thread only. Build for the simulator
//! and run the binary there:
//!
//! ```sh
//! cargo test -p backend-ios-mobile --target aarch64-apple-ios-sim \
//!     --test button_icons --no-run
//! xcrun simctl spawn booted target/aarch64-apple-ios-sim/debug/deps/button_icons-<hash>
//! ```

#[cfg(not(target_os = "ios"))]
fn main() {}

#[cfg(target_os = "ios")]
fn main() {
    imp::run();
}

#[cfg(target_os = "ios")]
mod imp {
    use backend_ios::IosBackend;
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2::{msg_send, msg_send_id};
    use objc2_foundation::{CGPoint, CGRect, CGSize, MainThreadMarker};
    use runtime_shared::accessibility::AccessibilityProps;
    use runtime_shared::primitives::icon::{FillRule, IconData};
    use runtime_shared::Action;
    use runtime_vocabulary::caps::{ButtonOps, StyleOps};

    const SQUARE: IconData = IconData { view_box: (24, 24), paths: &["M0 0L24 0L24 24L0 24Z"], fill_rule: FillRule::NonZero, filled: true };
    const LINE: IconData = IconData { view_box: (24, 24), paths: &["M2 2 L22 22"], fill_rule: FillRule::NonZero, filled: false };

    /// The backend's icon view tags (`imp/button.rs`).
    const LEADING: isize = 0x1DEA_1001;
    const TRAILING: isize = 0x1DEA_1002;

    fn view(button: &AnyObject, tag: isize) -> Option<Retained<AnyObject>> {
        unsafe { msg_send_id![button, viewWithTag: tag] }
    }

    fn frame(view: &AnyObject) -> CGRect {
        unsafe { msg_send![view, frame] }
    }

    fn lay_out(button: &AnyObject) {
        let size = CGSize { width: 200.0, height: 44.0 };
        let _: () = unsafe { msg_send![button, setFrame: CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size }] };
        let _: () = unsafe { msg_send![button, setNeedsLayout] };
        let _: () = unsafe { msg_send![button, layoutIfNeeded] };
    }

    fn fitting_width(button: &AnyObject) -> f64 {
        let size: CGSize = unsafe { msg_send![button, sizeThatFits: CGSize { width: 1000.0, height: 1000.0 }] };
        size.width
    }

    fn click() -> Action {
        runtime_shared::IntoAction::into_action(|| {})
    }

    fn regression_button_icons_drawn_3982(backend: &mut IosBackend) {
        let a11y = AccessibilityProps::default();
        let node = backend.create_button("Save", &click(), Some(&SQUARE), Some(&LINE), &a11y);
        let button: &AnyObject = node.as_view();
        lay_out(button);

        let label: Retained<AnyObject> = unsafe { msg_send_id![button, titleLabel] };
        let font: Retained<AnyObject> = unsafe { msg_send_id![&label, font] };
        let em: f64 = unsafe { msg_send![&font, pointSize] };
        let gap = em * 0.4;
        let title = frame(&label);
        let leading = frame(&view(button, LEADING).expect("leading icon"));
        let trailing = frame(&view(button, TRAILING).expect("trailing icon"));
        assert!((leading.size.width - em).abs() < 0.5 && (trailing.size.width - em).abs() < 0.5);
        assert!((title.origin.x - (leading.origin.x + em) - gap).abs() < 1.0, "leading, gap, title");
        assert!((trailing.origin.x - (title.origin.x + title.size.width) - gap).abs() < 1.0, "title, gap, trailing");
        let row_mid = (leading.origin.x + trailing.origin.x + em) / 2.0;
        assert!((row_mid - 100.0).abs() < 1.0, "the row is centred, at {row_mid}");

        backend.set_disabled(&node, true);
        lay_out(button);
        assert!(view(button, TRAILING).is_some(), "a disabled button keeps its icons");
        println!("test regression_button_icons_drawn_3982 ... ok");
    }

    fn button_icon_change_swaps_in_place_3982(backend: &mut IosBackend) {
        let a11y = AccessibilityProps::default();
        let node = backend.create_button("Save", &click(), None, None, &a11y);
        let button: &AnyObject = node.as_view();
        let bare = fitting_width(button);
        backend.update_button_icons(&node, Some(&SQUARE), None);
        let first = view(button, LEADING).expect("leading icon");
        let image: Retained<AnyObject> = unsafe { msg_send_id![&first, image] };
        assert!(fitting_width(button) > bare, "the icon takes room");

        backend.update_button_icons(&node, Some(&LINE), None);
        let second = view(button, LEADING).expect("leading icon");
        assert_eq!(Retained::as_ptr(&first), Retained::as_ptr(&second), "swapped in place");
        let swapped: Retained<AnyObject> = unsafe { msg_send_id![&second, image] };
        assert_ne!(Retained::as_ptr(&image), Retained::as_ptr(&swapped));

        backend.update_button_icons(&node, None, None);
        assert!(view(button, LEADING).is_none());
        assert_eq!(fitting_width(button), bare);
        println!("test button_icon_change_swaps_in_place_3982 ... ok");
    }

    pub fn run() {
        // SAFETY: `harness = false` — `main` IS the main thread.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let mut backend = IosBackend::new(mtm);
        regression_button_icons_drawn_3982(&mut backend);
        button_icon_change_swaps_in_place_3982(&mut backend);
    }
}
