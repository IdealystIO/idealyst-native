//! An icon's and a spinner's tint from their OWN style's `color` on real
//! UIKit (`src/imp/mod.rs` `paint_glyph_tint`, `runtime_shared::glyph_tint`).
//!
//! REGRESSION: `apply_style` never looked at an icon's or a spinner's `color`,
//! so a sheet tinted text but not a glyph: the icon kept its create-time
//! colour and the spinner UIKit's grey. idea-ui resolved its styles in Rust
//! and passed the colour as a prop to get around it.
//!
//! Read back from the platform views: the icon's `CAShapeLayer` stroke and
//! the spinner's `color`.
//!
//! `harness = false`: UIKit is main-thread only. Build for the simulator and
//! run the binary there:
//!
//! ```sh
//! cargo test -p backend-ios-mobile --target aarch64-apple-ios-sim \
//!     --test glyph_tint --no-run
//! xcrun simctl spawn <udid> target/aarch64-apple-ios-sim/debug/deps/glyph_tint-<hash>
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

    use backend_ios::{IosBackend, IosNode};
    use objc2::encode::{Encoding, RefEncode};
    use objc2::rc::Retained;
    use objc2::{class, msg_send, msg_send_id};
    use objc2_foundation::{CGFloat, MainThreadMarker, NSArray, NSObject};
    use objc2_ui_kit::UIColor;
    use runtime_shared::accessibility::AccessibilityProps;
    use runtime_shared::primitives::activity_indicator::ActivityIndicatorSize;
    use runtime_shared::primitives::icon::{FillRule, IconData};
    use runtime_shared::{Color, StyleRules, Tokenized};
    use runtime_vocabulary::caps::{ActivityIndicatorOps, IconOps, StyleOps};

    const ICON: IconData = IconData { view_box: (24, 24), paths: &["M2 2 L22 22"], fill_rule: FillRule::NonZero, filled: false };

    fn sheet(color: Option<&str>) -> Rc<StyleRules> {
        Rc::new(StyleRules { color: color.map(|c| Tokenized::Literal(Color(c.into()))), ..Default::default() })
    }

    #[repr(C)]
    struct CGColor([u8; 0]);
    unsafe impl RefEncode for CGColor {
        const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct("CGColor", &[]));
    }

    fn rgb(color: &UIColor) -> [u8; 3] {
        let (mut r, mut g, mut b, mut a): (CGFloat, CGFloat, CGFloat, CGFloat) = (0.0, 0.0, 0.0, 0.0);
        let _: bool = unsafe { msg_send![color, getRed: &mut r, green: &mut g, blue: &mut b, alpha: &mut a] };
        let c = |v: CGFloat| (v * 255.0).round() as u8;
        [c(r), c(g), c(b)]
    }

    /// The icon's stroke colour, read from its shape layer.
    fn icon_stroke(node: &IosNode) -> [u8; 3] {
        unsafe {
            let layer: Retained<NSObject> = msg_send_id![node.as_view(), layer];
            let sublayers: Retained<NSArray<NSObject>> = msg_send_id![&layer, sublayers];
            let shape = sublayers.firstObject().expect("the icon's shape layer");
            let cg: *const CGColor = msg_send![&shape, strokeColor];
            let ui: Retained<UIColor> = msg_send_id![class!(UIColor), colorWithCGColor: cg];
            rgb(&ui)
        }
    }

    /// The spinner's `color`, read from the `UIActivityIndicatorView`.
    fn spinner_color(node: &IosNode) -> [u8; 3] {
        let IosNode::ActivityIndicator(indicator) = node else { panic!("not a spinner") };
        rgb(&unsafe { indicator.color() }.expect("a spinner colour"))
    }

    fn regression_icon_ignored_its_own_sheet_color(backend: &mut IosBackend) {
        let a11y = AccessibilityProps::default();
        let icon = backend.create_icon(&ICON, None, &a11y);
        let default = icon_stroke(&icon);
        assert_ne!(default, [255, 0, 0]);
        backend.apply_style(&icon, &sheet(Some("#ff0000")));
        assert_eq!(icon_stroke(&icon), [255, 0, 0], "the sheet's colour tints the icon");
        backend.apply_style(&icon, &sheet(None));
        assert_eq!(icon_stroke(&icon), default, "a style without a colour restores the default");

        let held = backend.create_icon(&ICON, Some(&Color("#00ff00".into())), &a11y);
        backend.apply_style(&held, &sheet(Some("#ff0000")));
        assert_eq!(icon_stroke(&held), [0, 255, 0], "the prop beats the sheet");
    }

    fn regression_spinner_ignored_its_own_sheet_color(backend: &mut IosBackend) {
        let a11y = AccessibilityProps::default();
        let spinner = backend.create_activity_indicator(ActivityIndicatorSize::Small, None, &a11y);
        let default = spinner_color(&spinner);
        backend.apply_style(&spinner, &sheet(Some("#ff0000")));
        assert_eq!(spinner_color(&spinner), [255, 0, 0], "the sheet's colour tints the spinner");
        backend.apply_style(&spinner, &sheet(None));
        assert_eq!(spinner_color(&spinner), default, "a style without a colour restores UIKit's own");

        let held = backend.create_activity_indicator(ActivityIndicatorSize::Small, Some(&Color("#00ff00".into())), &a11y);
        backend.apply_style(&held, &sheet(Some("#ff0000")));
        assert_eq!(spinner_color(&held), [0, 255, 0], "the prop beats the sheet");
    }

    pub fn run() {
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let mut backend = IosBackend::new(mtm);
        regression_icon_ignored_its_own_sheet_color(&mut backend);
        println!("test regression_icon_ignored_its_own_sheet_color ... ok");
        regression_spinner_ignored_its_own_sheet_color(&mut backend);
        println!("test regression_spinner_ignored_its_own_sheet_color ... ok");
        println!("glyph_tint: 2 passed");
    }
}
