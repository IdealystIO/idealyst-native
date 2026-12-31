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
    use runtime_shared::accessibility::{AccessibilityProps, Role};
    use runtime_shared::primitives::activity_indicator::ActivityIndicatorSize;
    use runtime_scene::Host;
    use runtime_shared::primitives::icon::{FillRule, IconData};
    use runtime_shared::primitives::link::LinkConfig;
    use runtime_shared::{Color, PressActivation};
    use runtime_vocabulary::caps::{
        A11yOps, ActivityIndicatorOps, IconOps, InputOps, LinkOps, PressableOps, SliderOps, TextInputOps, TextOps, ViewOps,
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

    /// REGRESSION (#4029): `update_icon_data` kept the trait's silent no-op,
    /// so `icon(data = signal)` drew the first glyph for good.
    fn regression_live_icon_data_swaps_glyph_4029(backend: &mut IosBackend) {
        const LINE: IconData = IconData { view_box: (24, 24), paths: &["M2 2 L22 22"], fill_rule: FillRule::NonZero, filled: false };
        const BOX: IconData = IconData { view_box: (48, 48), paths: &["M8 8 H40 V24 Z"], fill_rule: FillRule::EvenOdd, filled: true };
        let node = backend.create_icon(&LINE, Some(&Color("#ff0000".into())), &AccessibilityProps::default());
        backend.update_icon_stroke(&node, 0.5);
        let layer: Retained<AnyObject> = unsafe { msg_send_id![node.as_view(), layer] };
        let sublayers: Retained<AnyObject> = unsafe { msg_send_id![&layer, sublayers] };
        let shape: Retained<AnyObject> = unsafe { msg_send_id![&sublayers, firstObject] };

        #[repr(C)]
        struct CGColor([u8; 0]);
        unsafe impl objc2::encode::RefEncode for CGColor {
            const ENCODING_REF: objc2::encode::Encoding =
                objc2::encode::Encoding::Pointer(&objc2::encode::Encoding::Struct("CGColor", &[]));
        }
        // Whether the stroke / the fill is the opaque red, or clear.
        let paints = || -> [(f64, f64); 2] {
            let read = |cg: *const CGColor| unsafe {
                let ui: Retained<AnyObject> = msg_send_id![class!(UIColor), colorWithCGColor: cg];
                let (mut r, mut g, mut b, mut a) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
                let _: bool = msg_send![&ui, getRed: &mut r, green: &mut g, blue: &mut b, alpha: &mut a];
                (r.round(), a.round())
            };
            unsafe { [read(msg_send![&shape, strokeColor]), read(msg_send![&shape, fillColor])] }
        };
        let geometry = || -> (f64, f64) {
            unsafe { (msg_send![&shape, lineWidth], msg_send![&shape, strokeEnd]) }
        };

        assert_eq!(paints()[0], (1.0, 1.0));
        assert_eq!(paints()[1].1, 0.0);
        assert_eq!(geometry(), (2.0, 0.5));

        backend.update_icon_data(&node, &BOX);
        assert_eq!(paints()[1], (1.0, 1.0), "filled: the tint moved to the fill");
        assert_eq!(paints()[0].1, 0.0);
        assert_eq!(geometry(), (1.0, 0.5), "new viewBox width, progress kept");

        backend.update_icon_data(&node, &LINE);
        assert_eq!(paints()[0], (1.0, 1.0));
        assert_eq!(paints()[1].1, 0.0);
        assert_eq!(geometry(), (2.0, 0.5));
    }

    /// REGRESSION (#4030): `isAccessibilityElement` was only ever set to
    /// `true`, so VoiceOver kept stopping on a view whose label or role had
    /// been cleared.
    fn regression_cleared_label_or_role_restores_element_default_4030(backend: &mut IosBackend) {
        let none = AccessibilityProps::default();
        let is_element = |view: &UIView| -> bool { unsafe { msg_send![view, isAccessibilityElement] } };

        let node = backend.create_view(&none);
        assert!(!is_element(node.as_view()), "a plain view is walked into");
        let labelled = AccessibilityProps { label: Some("Card".into()), ..Default::default() };
        backend.update_accessibility(&node, &labelled, None);
        assert!(is_element(node.as_view()));
        backend.update_accessibility(&node, &none, None);
        assert!(!is_element(node.as_view()), "the cleared label gives the default back");

        backend.update_accessibility(&node, &none, Some(Role::Button));
        assert!(is_element(node.as_view()));
        backend.update_accessibility(&node, &none, None);
        assert!(!is_element(node.as_view()), "so does the cleared role");

        // A label is an element by default, and stays one.
        let text = backend.create_text("words", &none);
        backend.update_accessibility(&text, &labelled, None);
        backend.update_accessibility(&text, &none, None);
        assert!(is_element(text.as_view()));
    }

    /// LumiTask #4329: a labelled region was an accessibility element, so
    /// VoiceOver read its label and reached nothing inside it. It is a
    /// landmark container named by the label.
    fn regression_4329_a_labelled_region_is_walked_into(backend: &mut IosBackend) {
        let region = |label: Option<&str>| AccessibilityProps {
            role: Some(Role::Region),
            label: label.map(Into::into),
            ..Default::default()
        };
        let is_element = |view: &UIView| -> bool { unsafe { msg_send![view, isAccessibilityElement] } };
        let container = |view: &UIView| -> isize { unsafe { msg_send![view, accessibilityContainerType] } };
        const LANDMARK: isize = 3;

        let node = backend.create_view(&region(Some("Detail")));
        assert!(!is_element(node.as_view()), "walked into");
        assert_eq!(container(node.as_view()), LANDMARK);
        let label: Option<Retained<objc2_foundation::NSString>> =
            unsafe { msg_send_id![node.as_view(), accessibilityLabel] };
        assert_eq!(label.map(|l| l.to_string()).as_deref(), Some("Detail"));

        // The name follows the screen's title, and may not be there yet.
        backend.update_accessibility(&node, &region(None), None);
        assert_eq!(container(node.as_view()), 0, "no landmark without a name");
        backend.update_accessibility(&node, &region(Some("Other")), None);
        assert!(!is_element(node.as_view()));
        assert_eq!(container(node.as_view()), LANDMARK);
    }

    /// LumiTask #4396: a button or row with no label had no
    /// accessible name, whatever its text said.
    fn regression_4396_a_control_is_named_by_its_text(backend: &mut IosBackend) {
        let none = AccessibilityProps::default();
        let labelled = |label: &str| AccessibilityProps { label: Some(label.into()), ..Default::default() };
        let hidden = AccessibilityProps { hidden: true, ..Default::default() };
        let name = |node: &backend_ios::IosNode| -> Option<String> {
            let label: Option<Retained<objc2_foundation::NSString>> =
                unsafe { msg_send_id![node.as_view(), accessibilityLabel] };
            label.map(|l| l.to_string())
        };

        // A row: its label, and a trailing stack with the summary.
        let mut row = backend.create_pressable(Rc::new(|| {}), &none);
        assert_eq!(name(&row), None, "nothing in it yet");
        let title = backend.create_text("Group by", &none);
        let mut trailing = backend.create_view(&none);
        let summary = backend.create_text("Status", &none);
        let glyph = backend.create_text("›", &hidden);
        backend.insert(&mut trailing, summary.clone());
        backend.insert(&mut trailing, glyph);
        backend.insert(&mut row, title);
        backend.insert(&mut row, trailing.clone());
        assert_eq!(name(&row).as_deref(), Some("Group by, Status"));
        assert_eq!(name(&trailing), None, "a plain container is walked into, not named");

        backend.update_text(&summary, "Priority");
        assert_eq!(name(&row).as_deref(), Some("Group by, Priority"), "follows its text");

        // The author's label wins, and clearing it gives the text back.
        backend.update_accessibility(&row, &labelled("Grouping"), Some(Role::Button));
        assert_eq!(name(&row).as_deref(), Some("Grouping"));
        backend.update_accessibility(&row, &none, Some(Role::Button));
        assert_eq!(name(&row).as_deref(), Some("Group by, Priority"));

        // A labelled descendant is named by its label.
        let mut close = backend.create_pressable(Rc::new(|| {}), &none);
        let icon = backend.create_view(&labelled("Close"));
        backend.insert(&mut close, icon);
        assert_eq!(name(&close).as_deref(), Some("Close"));

        // A `view` with an authored control role is a control too.
        let mut tab = backend.create_view(&AccessibilityProps { role: Some(Role::Tab), ..Default::default() });
        let words = backend.create_text("Overlays", &none);
        backend.insert(&mut tab, words);
        assert_eq!(name(&tab).as_deref(), Some("Overlays"));

        // A link is named by its text, and by its route only without one.
        let config = LinkConfig {
            route: "settings",
            url: "/settings".into(),
            external: false,
            on_activate: Rc::new(|| {}),
            new_tab: false,
        };
        let mut link = backend.create_link(config, &none);
        assert_eq!(name(&link).as_deref(), Some("settings"));
        let words = backend.create_text("Your settings", &none);
        backend.insert(&mut link, words);
        assert_eq!(name(&link).as_deref(), Some("Your settings"));
    }

    pub fn run() {
        // SAFETY: `harness = false` — `main` IS the main thread.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        backend_ios::install_scheduler();
        let mut backend = IosBackend::new(mtm);
        let tests: [(&str, fn(&mut IosBackend)); 10] = [
            ("regression_4396_a_control_is_named_by_its_text", regression_4396_a_control_is_named_by_its_text),
            ("regression_4329_a_labelled_region_is_walked_into", regression_4329_a_labelled_region_is_walked_into),
            ("regression_cleared_label_or_role_restores_element_default_4030", regression_cleared_label_or_role_restores_element_default_4030),
            ("live_preserves_focus", live_preserves_focus),
            ("live_pressable_activation", live_pressable_activation),
            ("live_slider_range", live_slider_range),
            ("live_activity_indicator_color", live_activity_indicator_color),
            ("live_selectable", live_selectable),
            ("live_text_area", live_text_area),
            ("regression_live_icon_data_swaps_glyph_4029", regression_live_icon_data_swaps_glyph_4029),
        ];
        for (name, t) in tests {
            t(&mut backend);
            println!("test {name} ... ok");
        }
        println!("live_setters: {} passed", tests.len());
    }
}
