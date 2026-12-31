//! The update ops behind props that became live (spec 3868 §9.5), on real
//! AppKit: each mounts a widget, changes the value and reads the native view.
//!
//! The sections from `live_a11y` on mount a real tree and change a signal,
//! for the props the vocabulary drives through styles and caps rather than
//! through one backend call. `safe_area` and `bounces` have no AppKit side
//! (no insets, no override) and `trap_focus` none either (the macOS portal
//! traps no focus), so they have no section.
//!
//! The window is never ordered front. `harness = false`: AppKit views and
//! windows are main-thread only, and libtest runs cases on worker threads.
//!
//! ```sh
//! cargo test -p backend-macos --test live_setters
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
    use std::time::{Duration, Instant};

    use backend_macos::{MacosBackend, MacosNode};
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send, msg_send_id, ClassType};
    use objc2_app_kit::{NSBackingStoreType, NSView, NSWindow, NSWindowStyleMask};
    use objc2_foundation::{CGPoint, CGRect, CGSize, MainThreadMarker, NSArray, NSObject};
    use runtime_scene::Host;
    use runtime_shared::accessibility::{AccessibilityProps, AccessibilityTraits, Role};
    use runtime_shared::primitives::overlay::BackdropMode;
    use runtime_shared::primitives::presence::{PresenceAnim, PresenceState};
    use runtime_shared::Easing;
    use runtime_vocabulary::glue::{self, primitives::overlay::overlay, primitives::presence::presence, IntoElement};
    use runtime_world::{signal, Signal};
    use runtime_scene::Element;
    use runtime_shared::primitives::activity_indicator::ActivityIndicatorSize;
    use runtime_shared::primitives::icon::{FillRule, IconData};
    use runtime_shared::primitives::link::LinkConfig;
    use runtime_shared::primitives::portal::{PortalTarget, ViewportPlacement};
    use runtime_shared::primitives::virtualizer::VirtualLayout;
    use runtime_shared::{
        Color, Gradient, GradientKind, GradientStop, Length, PressActivation, StyleRules, Tokenized,
        VirtualizerCallbacks,
    };
    use runtime_vocabulary::caps::IntrospectionOps;
    use runtime_vocabulary::caps::{
        A11yOps, ActivityIndicatorOps, IconOps, InputOps, LifecycleOps, PortalOps, PressableOps, ScrollOps, SliderOps,
        LinkOps, StyleOps, TextInputOps, TextOps, ViewOps, VirtualizerOps,
    };

    #[allow(non_upper_case_globals)]
    extern "C" {
        static kCFRunLoopDefaultMode: *const std::ffi::c_void;
        fn CFRunLoopRunInMode(mode: *const std::ffi::c_void, seconds: f64, return_after: u8) -> i32;
    }

    const LEFT_DOWN: usize = 1;
    const LEFT_UP: usize = 2;

    fn pump_for(secs: f64) {
        let end = Instant::now() + Duration::from_secs_f64(secs);
        while Instant::now() < end {
            unsafe { CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.01, 1) };
        }
    }

    fn view_of(node: &MacosNode) -> Retained<NSView> {
        match node {
            MacosNode::View(v) => v.clone(),
            MacosNode::Label(l) => Retained::into_super(Retained::into_super(l.clone())),
        }
    }

    fn rect(w: f64, h: f64) -> CGRect {
        CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: w, height: h } }
    }

    fn set_frame(v: &NSView, r: CGRect) {
        let _: () = unsafe { msg_send![v, setFrame: r] };
    }

    fn window(mtm: MainThreadMarker) -> (Retained<NSWindow>, Retained<NSView>) {
        let r = rect(400.0, 600.0);
        let window: Retained<NSWindow> = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                mtm.alloc::<NSWindow>(),
                r,
                NSWindowStyleMask::Titled,
                NSBackingStoreType::NSBackingStoreBuffered,
                false,
            )
        };
        unsafe { window.setReleasedWhenClosed(false) };
        let content: Retained<NSView> = unsafe { msg_send_id![mtm.alloc::<NSView>(), initWithFrame: r] };
        window.setContentView(Some(&content));
        (window, content)
    }

    fn mouse(kind: usize, window: &NSWindow, view: &NSView) {
        let number: isize = unsafe { msg_send![window, windowNumber] };
        let ctx: *mut AnyObject = std::ptr::null_mut();
        let event: Retained<AnyObject> = unsafe {
            msg_send_id![
                class!(NSEvent),
                mouseEventWithType: kind,
                location: CGPoint { x: 10.0, y: 10.0 },
                modifierFlags: 0usize,
                timestamp: 0.0f64,
                windowNumber: number,
                context: ctx,
                eventNumber: 0isize,
                clickCount: 1isize,
                pressure: 1.0f32,
            ]
        };
        match kind {
            LEFT_DOWN => {
                let _: () = unsafe { msg_send![view, mouseDown: &*event] };
            }
            _ => {
                let _: () = unsafe { msg_send![view, mouseUp: &*event] };
            }
        }
    }

    fn live_preserves_focus(mtm: MainThreadMarker, backend: &mut MacosBackend) {
        let (window, content) = window(mtm);
        let a11y = AccessibilityProps::default();
        let input = backend.create_text_input("", None, Rc::new(|_| {}), None, None, false, &a11y);
        let pressed = backend.create_view(&a11y);
        let (field, view) = (view_of(&input), view_of(&pressed));
        set_frame(&field, rect(100.0, 30.0));
        set_frame(&view, CGRect { origin: CGPoint { x: 0.0, y: 100.0 }, size: CGSize { width: 100.0, height: 100.0 } });
        unsafe {
            content.addSubview(&field);
            content.addSubview(&view);
        }
        let editing = || -> bool {
            let _: bool = unsafe { msg_send![&window, makeFirstResponder: &*field] };
            mouse(LEFT_DOWN, &window, &view);
            let first: *mut AnyObject = unsafe { msg_send![&window, firstResponder] };
            unsafe { msg_send![first, isKindOfClass: class!(NSText)] }
        };
        assert!(!editing(), "an ordinary press ends field editing");
        backend.set_preserves_focus(&pressed, true);
        assert!(editing(), "a live `true` keeps the field editing");
        backend.set_preserves_focus(&pressed, false);
        assert!(!editing(), "a live `false` takes the mark off");
        window.close();
        println!("test live_preserves_focus ... ok");
    }

    fn live_pressable_activation(mtm: MainThreadMarker, backend: &mut MacosBackend) {
        let (window, content) = window(mtm);
        let a11y = AccessibilityProps::default();
        let presses = Rc::new(Cell::new(0u32));
        let p = presses.clone();
        let on_press: Rc<dyn Fn()> = Rc::new(move || p.set(p.get() + 1));
        let node = backend.create_pressable(on_press.clone(), &a11y);
        let view = view_of(&node);
        set_frame(&view, rect(100.0, 100.0));
        unsafe { content.addSubview(&view) };

        backend.set_pressable_activation(&node, on_press.clone(), PressActivation::Down);
        mouse(LEFT_DOWN, &window, &view);
        assert_eq!(presses.get(), 1, "fires at the down");
        mouse(LEFT_UP, &window, &view);
        assert_eq!(presses.get(), 1);

        backend.set_pressable_activation(&node, on_press, PressActivation::Release);
        mouse(LEFT_DOWN, &window, &view);
        assert_eq!(presses.get(), 1, "waits for the release");
        mouse(LEFT_UP, &window, &view);
        assert_eq!(presses.get(), 2);
        window.close();
        println!("test live_pressable_activation ... ok");
    }

    fn live_scroll_end_threshold(mtm: MainThreadMarker, backend: &mut MacosBackend) {
        let (window, content) = window(mtm);
        let a11y = AccessibilityProps::default();
        let node = backend.create_scroll_view(runtime_shared::ScrollAxis::Vertical, None, &a11y);
        let fired = Rc::new(Cell::new(0u32));
        let f = fired.clone();
        backend.observe_scroll_end(&node, false, 0.0, Rc::new(move || f.set(f.get() + 1)));
        let scroll = view_of(&node);
        set_frame(&scroll, rect(100.0, 100.0));
        unsafe { content.addSubview(&scroll) };
        let document: Retained<NSView> = unsafe { msg_send_id![&scroll, documentView] };
        set_frame(&document, rect(100.0, 1000.0));
        let clip: Retained<NSView> = unsafe { msg_send_id![&scroll, contentView] };
        let to = |y: f64| {
            let _: () = unsafe { msg_send![&clip, scrollToPoint: CGPoint { x: 0.0, y }] };
            pump_for(0.05);
        };
        to(500.0);
        assert_eq!(fired.get(), 0, "400pt from the end, threshold 0");
        backend.update_scroll_end_threshold(&node, 450.0);
        to(501.0);
        assert_eq!(fired.get(), 1, "inside the new threshold");
        window.close();
        println!("test live_scroll_end_threshold ... ok");
    }

    fn live_slider_range(_mtm: MainThreadMarker, backend: &mut MacosBackend) {
        let a11y = AccessibilityProps::default();
        let node = backend.create_slider(0.5, 0.0, 1.0, None, Rc::new(|_| {}), &a11y);
        backend.update_slider_range(&node, 10.0, 40.0, Some(5.0));
        backend.update_slider_value(&node, 25.0);
        let view = view_of(&node);
        let (min, max, value): (f64, f64, f64) = unsafe {
            (msg_send![&view, minValue], msg_send![&view, maxValue], msg_send![&view, doubleValue])
        };
        assert_eq!((min, max, value), (10.0, 40.0, 25.0));
        println!("test live_slider_range ... ok");
    }

    fn live_activity_indicator_color(_mtm: MainThreadMarker, backend: &mut MacosBackend) {
        let a11y = AccessibilityProps::default();
        let node = backend.create_activity_indicator(ActivityIndicatorSize::Small, None, &a11y);
        let view = view_of(&node);
        let filters = || -> usize {
            let filters: Retained<NSArray<NSObject>> = unsafe { msg_send_id![&view, contentFilters] };
            filters.count()
        };
        assert_eq!(filters(), 0);
        backend.update_activity_indicator_color(&node, Some(&Color("#ff0000".into())));
        assert_eq!(filters(), 1, "tinted");
        backend.update_activity_indicator_color(&node, None);
        assert_eq!(filters(), 0, "back to AppKit's own");
        println!("test live_activity_indicator_color ... ok");
    }

    /// REGRESSION (#4029): `update_icon_data` kept the trait's silent no-op,
    /// so `icon(data = signal)` drew the first glyph for good.
    fn regression_live_icon_data_swaps_glyph_4029(mtm: MainThreadMarker) {
        const LINE: IconData = IconData { view_box: (24, 24), paths: &["M2 2 L22 22"], fill_rule: FillRule::NonZero, filled: false };
        const BOX: IconData = IconData { view_box: (48, 48), paths: &["M8 8 H40 V24 Z"], fill_rule: FillRule::EvenOdd, filled: true };
        let (window, content) = window(mtm);
        let mut backend = MacosBackend::new(mtm);
        backend.set_host_root(content.clone());
        let a11y = AccessibilityProps::default();
        let mut root = backend.create_view(&a11y);
        let icon = backend.create_icon(&LINE, Some(&Color("#ff0000".into())), &a11y);
        backend.apply_style(
            &icon,
            &Rc::new(StyleRules {
                width: Some(Length::Px(48.0).into()),
                height: Some(Length::Px(48.0).into()),
                // A gradient sits below the glyph layer, at index 0.
                background_gradient: Some(Gradient {
                    kind: GradientKind::Linear { angle_deg: 90.0 },
                    stops: [(0.0, "#000000"), (1.0, "#ffffff")]
                        .map(|(offset, c)| GradientStop { offset, color: Tokenized::Literal(Color(c.into())) })
                        .to_vec(),
                }),
                ..Default::default()
            }),
        );
        backend.insert(&mut root, icon.clone());
        backend.finish(root);
        backend.run_layout_pass_now();

        let view = view_of(&icon);
        let layer: Retained<NSObject> = unsafe { msg_send_id![&view, layer] };
        let sublayers: Retained<NSArray<NSObject>> = unsafe { msg_send_id![&layer, sublayers] };
        let shape = sublayers
            .to_vec_retained()
            .into_iter()
            .find(|l| {
                let is: bool = unsafe { msg_send![l, isKindOfClass: class!(CAShapeLayer)] };
                is
            })
            .expect("the glyph layer");
        // The draw-on state: half drawn.
        let _: () = unsafe { msg_send![&shape, setStrokeEnd: 0.5f64] };

        #[repr(C)]
        struct CGColor([u8; 0]);
        unsafe impl objc2::encode::RefEncode for CGColor {
            const ENCODING_REF: objc2::encode::Encoding =
                objc2::encode::Encoding::Pointer(&objc2::encode::Encoding::Struct("CGColor", &[]));
        }
        // (red, alpha) of the stroke and of the fill.
        let paints = || -> [(f64, f64); 2] {
            let read = |cg: *const CGColor| unsafe {
                let ns: Retained<NSObject> = msg_send_id![class!(NSColor), colorWithCGColor: cg];
                let srgb: Retained<NSObject> = msg_send_id![class!(NSColorSpace), sRGBColorSpace];
                let ns: Retained<NSObject> = msg_send_id![&ns, colorUsingColorSpace: &*srgb];
                let red: f64 = msg_send![&ns, redComponent];
                let alpha: f64 = msg_send![&ns, alphaComponent];
                (red.round(), alpha.round())
            };
            unsafe { [read(msg_send![&shape, strokeColor]), read(msg_send![&shape, fillColor])] }
        };
        let geometry = || -> (f64, f64, f64, f64) {
            let width: f64 = unsafe { msg_send![&shape, lineWidth] };
            let end: f64 = unsafe { msg_send![&shape, strokeEnd] };
            let key = objc2_foundation::NSString::from_str("transform.scale.x");
            let scale: Retained<NSObject> = unsafe { msg_send_id![&shape, valueForKeyPath: &*key] };
            let scale: f64 = unsafe { msg_send![&scale, doubleValue] };
            #[repr(C)]
            struct CGPath([u8; 0]);
            unsafe impl objc2::encode::RefEncode for CGPath {
                const ENCODING_REF: objc2::encode::Encoding =
                    objc2::encode::Encoding::Pointer(&objc2::encode::Encoding::Struct("CGPath", &[]));
            }
            #[link(name = "CoreGraphics", kind = "framework")]
            extern "C" {
                fn CGPathGetBoundingBox(path: *const CGPath) -> CGRect;
            }
            let path: *const CGPath = unsafe { msg_send![&shape, path] };
            (unsafe { CGPathGetBoundingBox(path) }.size.height, width, end, scale)
        };

        assert_eq!(paints()[0], (1.0, 1.0), "outlined: red stroke");
        assert_eq!(paints()[1].1, 0.0);
        assert_eq!(geometry(), (20.0, 2.0, 0.5, 2.0));

        backend.update_icon_data(&icon, &BOX);
        assert_eq!(paints()[1], (1.0, 1.0), "filled: the tint moved to the fill");
        assert_eq!(paints()[0].1, 0.0);
        // Path and line width in the new viewBox; progress and size kept.
        assert_eq!(geometry(), (8.0, 1.0, 0.5, 2.0));

        backend.update_icon_color(&icon, &Color("#000000".into()));
        backend.update_icon_data(&icon, &LINE);
        assert_eq!(paints()[0], (0.0, 1.0), "back to a stroke, in the later colour");
        assert_eq!(paints()[1].1, 0.0);
        assert_eq!(geometry(), (20.0, 2.0, 0.5, 2.0));
        window.close();
        println!("test regression_live_icon_data_swaps_glyph_4029 ... ok");
    }

    fn live_text_area(mtm: MainThreadMarker, backend: &mut MacosBackend) {
        let (window, content) = window(mtm);
        backend.set_host_root(content.clone());
        let a11y = AccessibilityProps::default();
        let mut root = backend.create_view(&a11y);
        let area = backend.create_text_area("", None, true, None, None, Rc::new(|_| {}), None, &a11y);
        backend.apply_style(
            &area,
            &Rc::new(StyleRules { width: Some(Length::Px(140.0).into()), ..Default::default() }),
        );
        backend.insert(&mut root, area.clone());
        backend.finish(root);
        backend.run_layout_pass_now();
        let height = |b: &MacosBackend| b.frame(&area).expect("laid out").height;
        let one_line = height(backend);

        backend.update_text_area_placeholder(
            &area,
            Some("Reply here: Enter sends the message and Shift+Enter starts a new line"),
        );
        backend.run_layout_pass_now();
        assert!(height(backend) > one_line * 1.8, "the new placeholder wraps: {}", height(backend));
        backend.update_text_area_placeholder(&area, None);
        backend.run_layout_pass_now();
        assert_eq!(height(backend), one_line);

        backend.update_text_area_layout(&area, true, Some(4), None);
        backend.run_layout_pass_now();
        assert!(height(backend) > one_line * 3.0, "min_rows = 4: {}", height(backend));
        backend.update_text_area_layout(&area, true, None, None);
        backend.run_layout_pass_now();
        assert_eq!(height(backend), one_line);

        backend.update_text_area_layout(&area, false, Some(4), None);
        backend.run_layout_pass_now();
        assert!(height(backend) < one_line, "without wrapping the style alone sizes it: {}", height(backend));
        window.close();
        println!("test live_text_area ... ok");
    }

    fn live_portal_placement(mtm: MainThreadMarker) {
        let (window, content) = window(mtm);
        let mut backend = MacosBackend::new(mtm);
        backend.set_host_root(content.clone());
        let a11y = AccessibilityProps::default();
        let app_root = backend.create_view(&a11y);
        backend.finish(app_root);
        let mut portal = backend.create_portal(PortalTarget::Viewport(ViewportPlacement::Center), None, false, &a11y);
        let strip = backend.create_view(&a11y);
        backend.apply_style(
            &strip,
            &Rc::new(StyleRules {
                width: Some(Length::Px(100.0).into()),
                height: Some(Length::Px(50.0).into()),
                ..Default::default()
            }),
        );
        let strip_view = view_of(&strip);
        backend.insert(&mut portal, strip);
        let mut place = |backend: &mut MacosBackend, placement| -> CGRect {
            backend.update_portal_target(&portal, PortalTarget::Viewport(placement));
            backend.run_layout_pass_now();
            unsafe { msg_send![&strip_view, frame] }
        };
        let bottom = place(&mut backend, ViewportPlacement::Bottom);
        assert_eq!(bottom.origin.y, 550.0, "{bottom:?}");
        let full = place(&mut backend, ViewportPlacement::FullScreen);
        assert_eq!((full.origin.x, full.origin.y), (0.0, 0.0), "{full:?}");
        let centre = place(&mut backend, ViewportPlacement::Center);
        assert_eq!((centre.origin.x, centre.origin.y), (150.0, 275.0), "{centre:?}");
        window.close();
        println!("test live_portal_placement ... ok");
    }

    fn live_virtualizer_lanes(mtm: MainThreadMarker) {
        let (window, content) = window(mtm);
        let backend = Rc::new(RefCell::new(MacosBackend::new(mtm)));
        backend_macos::install_global_self(Rc::downgrade(&backend));
        let a11y = AccessibilityProps::default();
        let rows = backend.clone();
        let mounted = RefCell::new(Vec::new());
        let callbacks = VirtualizerCallbacks {
            item_count: Rc::new(|| 4),
            item_key: Rc::new(|i| i as u64),
            item_size: Rc::new(|_| 50.0),
            measure_sizes: false,
            mount_item: Rc::new(move |i| {
                let node = rows.borrow_mut().create_view(&AccessibilityProps::default());
                mounted.borrow_mut().push(i);
                (node, i as u64)
            }),
            release_item: Rc::new(|_| {}),
            set_measured_size: Rc::new(|_, _| {}),
            on_scroll: None,
            item_changed: None,
        };
        let list = backend.borrow_mut().create_virtualizer(callbacks, 0.0, VirtualLayout::default(), &a11y);
        let scroll = view_of(&list);
        set_frame(&scroll, rect(400.0, 600.0));
        unsafe { content.addSubview(&scroll) };
        let cv: Retained<NSView> = unsafe { msg_send_id![&scroll, documentView] };
        let settle = || {
            for _ in 0..4 {
                let _: () = unsafe { msg_send![&cv, layoutSubtreeIfNeeded] };
                pump_for(0.05);
            }
        };
        settle();
        let slot = |idx: isize| -> CGRect {
            let layout: Retained<AnyObject> = unsafe { msg_send_id![&cv, collectionViewLayout] };
            let path: Retained<AnyObject> =
                unsafe { msg_send_id![class!(NSIndexPath), indexPathForItem: idx, inSection: 0isize] };
            let attrs: Retained<AnyObject> =
                unsafe { msg_send_id![&layout, layoutAttributesForItemAtIndexPath: &*path] };
            unsafe { msg_send![&attrs, frame] }
        };
        assert!(slot(1).origin.y > slot(0).origin.y, "one lane stacks rows");

        let mut two = VirtualLayout::default();
        two.lanes = runtime_shared::primitives::virtualizer::Lanes::Fixed(2);
        two.main_spacing = 10.0;
        backend.borrow_mut().update_virtualizer_layout(&list, 0.0, two);
        settle();
        assert_eq!(slot(1).origin.y, slot(0).origin.y, "two lanes side by side");
        assert_eq!(slot(2).origin.y, 60.0, "the new line spacing");
        backend.borrow_mut().release_virtualizer(&list);
        window.close();
        println!("test live_virtualizer_lanes ... ok");
    }

    /// A tree mounted the way an app's is, in a window never ordered front.
    struct Mounted {
        window: Retained<NSWindow>,
        content: Retained<NSView>,
        backend: Rc<RefCell<MacosBackend>>,
        app: backend_macos::newcore::NewCoreApp,
    }

    impl Mounted {
        /// Change signals the way a handler does, then commit and lay out.
        fn write(&self, f: impl FnOnce()) {
            self.app.world().enter(f);
            self.app.world().flush();
            self.backend.borrow_mut().run_layout_pass_now();
        }

        fn close(self) {
            self.app.stop();
            self.window.close();
        }

        /// Whether a click at `(x, y)` from the window's top-left reaches
        /// `page`.
        fn reaches(&self, page: &NSView, x: f64, y: f64) -> bool {
            let bounds: CGRect = unsafe { msg_send![&self.content, bounds] };
            let flipped: bool = unsafe { msg_send![&self.content, isFlipped] };
            let y = if flipped { y } else { bounds.size.height - y };
            // `hitTest:` takes a point in the superview's coordinates.
            let in_super: CGPoint = match unsafe { self.content.superview() } {
                Some(sup) => unsafe {
                    msg_send![&sup, convertPoint: CGPoint { x, y }, fromView: &*self.content]
                },
                None => CGPoint { x, y },
            };
            let hit: Option<Retained<NSView>> = unsafe { msg_send_id![&self.content, hitTest: in_super] };
            hit.is_some_and(|v| std::ptr::eq(Retained::as_ptr(&v), page))
        }
    }

    fn mounted(mtm: MainThreadMarker, build: impl FnOnce() -> Element) -> Mounted {
        let (window, content) = window(mtm);
        let backend = Rc::new(RefCell::new(MacosBackend::new(mtm)));
        backend.borrow_mut().set_host_root(content.clone());
        backend_macos::install_global_self(Rc::downgrade(&backend));
        let app = backend_macos::newcore::start(backend.clone(), |_| {}, build);
        backend.borrow_mut().run_layout_pass_now();
        Mounted { window, content, backend, app }
    }

    /// The first view at or under `view` whose accessibility label is `label`.
    fn labelled(view: &NSView, label: &str) -> Option<Retained<NSView>> {
        if ax_string(view, "accessibilityLabel").as_deref() == Some(label) {
            return Some(view.retain());
        }
        let subviews: Retained<NSArray<NSView>> = unsafe { msg_send_id![view, subviews] };
        subviews.iter().find_map(|v| labelled(v, label))
    }

    fn ax_string(view: &NSView, getter: &str) -> Option<String> {
        let sel = objc2::runtime::Sel::register(getter);
        let value: *const objc2_foundation::NSString = unsafe { msg_send![view, performSelector: sel] };
        unsafe { value.as_ref() }.map(|s| s.to_string())
    }

    fn live_a11y(mtm: MainThreadMarker) {
        let handle: Rc<Cell<Option<Signal<u8>>>> = Rc::default();
        let out = handle.clone();
        let named = |label: &str| AccessibilityProps { label: Some(label.into()), ..Default::default() };
        // `AccessibilityProps` has no equality, so a signal picks which.
        let props_at = move |step: u8| match step {
            0 => named("before"),
            1 => AccessibilityProps {
                hint: Some("hint".into()),
                hidden: true,
                traits: AccessibilityTraits::DISABLED | AccessibilityTraits::SELECTED,
                ..named("after")
            },
            _ => AccessibilityProps::default(),
        };
        let m = mounted(mtm, move || {
            let step = signal(0u8);
            out.set(Some(step));
            let view = glue::view(vec![]).accessibility(move || props_at(step.get()));
            glue::view(vec![view.into_element()]).into_element()
        });
        let step = handle.get().expect("built");
        let view = labelled(&m.content, "before").expect("mounted");
        let flags = || -> (bool, bool, bool) {
            unsafe {
                (
                    msg_send![&view, isAccessibilityElement],
                    msg_send![&view, isAccessibilityEnabled],
                    msg_send![&view, isAccessibilitySelected],
                )
            }
        };
        assert_eq!(flags(), (true, true, false));

        m.write(|| step.set(1));
        assert_eq!(ax_string(&view, "accessibilityLabel").as_deref(), Some("after"));
        assert_eq!(ax_string(&view, "accessibilityHelp").as_deref(), Some("hint"));
        assert_eq!(flags(), (false, false, true));

        m.write(|| step.set(2));
        assert_eq!(ax_string(&view, "accessibilityLabel"), None, "cleared");
        assert_eq!(ax_string(&view, "accessibilityHelp"), None);
        assert_eq!(flags(), (true, true, false));
        m.close();
        println!("test live_a11y ... ok");
    }

    /// REGRESSION (#4034): a cleared live role was never written, so the view
    /// kept the old role, subrole and expanded state. Needs no window.
    fn regression_cleared_live_a11y_restores_default_4034(mtm: MainThreadMarker) {
        let mut backend = MacosBackend::new(mtm);
        let none = AccessibilityProps::default();
        let authored = AccessibilityProps {
            label: Some("Card".into()),
            hint: Some("Opens the card".into()),
            role: Some(Role::Tab),
            traits: AccessibilityTraits::EXPANDED,
            ..Default::default()
        };
        let read = |view: &NSView| {
            let expanded: bool = unsafe { msg_send![view, isAccessibilityExpanded] };
            (
                ax_string(view, "accessibilityLabel"),
                ax_string(view, "accessibilityHelp"),
                ax_string(view, "accessibilityRole"),
                ax_string(view, "accessibilitySubrole"),
                expanded,
            )
        };

        let plain = backend.create_view(&none);
        let press: Rc<dyn Fn()> = Rc::new(|| {});
        let pressable = backend.create_pressable(press, &none);
        // The role each primitive's update path infers.
        for (node, inferred) in [(plain, None), (pressable, Some(Role::Button))] {
            let view = view_of(&node);
            let fresh = read(&view);
            backend.update_accessibility(&node, &authored, inferred);
            assert_ne!(read(&view).2, fresh.2, "the live role lands");
            backend.update_accessibility(&node, &none, inferred);
            assert_eq!(read(&view), fresh, "cleared, inferred {inferred:?}");
        }
        println!("test regression_cleared_live_a11y_restores_default_4034 ... ok");
    }

    fn live_overlay_backdrop_and_click_through(mtm: MainThreadMarker) {
        let handles: Rc<Cell<Option<(Signal<BackdropMode>, Signal<bool>)>>> = Rc::default();
        let out = handles.clone();
        let m = mounted(mtm, move || {
            let backdrop = signal(BackdropMode::None);
            let through = signal(false);
            out.set(Some((backdrop, through)));
            let sized = |w: f32, h: f32| {
                Rc::new(StyleRules {
                    width: Some(Length::Px(w).into()),
                    height: Some(Length::Px(h).into()),
                    ..Default::default()
                })
            };
            let page = glue::view(vec![])
                .with_style(sized(400.0, 600.0))
                .a11y_label("page".to_string())
                .into_element();
            let card = glue::view(vec![]).with_style(sized(100.0, 100.0)).into_element();
            let open = overlay(vec![card]).backdrop(backdrop).click_through(through).into_element();
            glue::view(vec![page, open]).with_style(sized(400.0, 600.0)).into_element()
        });
        let (backdrop, through) = handles.get().expect("built");
        let page = labelled(&m.content, "page").expect("mounted");
        // The window is 400 x 600: its centre is the card, its corner is not.
        let at_card = || m.reaches(&page, 200.0, 300.0);
        let at_corner = || m.reaches(&page, 10.0, 10.0);
        assert!(!at_card(), "the card takes its own clicks");
        assert!(at_corner(), "no backdrop: the page stays interactive");

        m.write(|| backdrop.set(BackdropMode::Opaque));
        assert!(!at_corner(), "a live backdrop covers the viewport");
        m.write(|| backdrop.set(BackdropMode::None));
        assert!(at_corner());

        m.write(|| through.set(true));
        assert!(at_card(), "a live click_through lets the click past");
        m.write(|| through.set(false));
        assert!(!at_card());
        m.close();
        println!("test live_overlay_backdrop_and_click_through ... ok");
    }

    fn live_presence_anims(mtm: MainThreadMarker) {
        let handles: Rc<Cell<Option<(Signal<bool>, Signal<f32>)>>> = Rc::default();
        let out = handles.clone();
        let m = mounted(mtm, move || {
            let shown = signal(false);
            let faded = signal(0.75f32);
            out.set(Some((shown, faded)));
            let anim = move |duration_ms| PresenceAnim {
                state: PresenceState::rest().opacity(faded.get()),
                duration_ms,
                easing: Easing::Linear,
            };
            let child = presence(|| glue::view(vec![]).a11y_label("child".to_string()))
                .present(shown)
                // With no scheduler installed the tween never ticks, so an
                // enter stays on its first frame; an exit of 0ms snaps.
                .enter(move || anim(100))
                .exit(move || anim(0))
                .into_element();
            glue::view(vec![child]).into_element()
        });
        let (shown, faded) = handles.get().expect("built");
        let alpha = |v: &NSView| -> f64 { unsafe { msg_send![v, alphaValue] } };

        m.write(|| faded.set(0.25));
        m.write(|| shown.set(true));
        let child = labelled(&m.content, "child").expect("present");
        assert_eq!(alpha(&child), 0.25, "the enter the signal holds now");

        m.write(|| faded.set(0.5));
        m.write(|| shown.set(false));
        assert_eq!(alpha(&child), 0.5, "the exit the signal holds now");
        m.close();
        println!("test live_presence_anims ... ok");
    }

    /// LumiTask #4396: a button or row with no label had no
    /// accessible name, whatever its text said. Needs no window.
    fn regression_4396_a_control_is_named_by_its_text(mtm: MainThreadMarker) {
        let none = AccessibilityProps::default();
        let labelled = |label: &str| AccessibilityProps { label: Some(label.into()), ..Default::default() };
        let hidden = AccessibilityProps { hidden: true, ..Default::default() };
        let mut backend = MacosBackend::new(mtm);
        let name = |node: &MacosNode| ax_string(&view_of(node), "accessibilityLabel");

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
        println!("test regression_4396_a_control_is_named_by_its_text ... ok");
    }

    pub fn run() {
        // SAFETY: `harness = false` — `main` IS the main thread.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        // `-- 4034` and `-- 4396` run that regression alone, which opens no window.
        if std::env::args().any(|a| a == "4396") {
            return regression_4396_a_control_is_named_by_its_text(mtm);
        }
        if std::env::args().any(|a| a == "4034") {
            return regression_cleared_live_a11y_restores_default_4034(mtm);
        }
        regression_4396_a_control_is_named_by_its_text(mtm);
        regression_cleared_live_a11y_restores_default_4034(mtm);
        let mut backend = MacosBackend::new(mtm);
        live_preserves_focus(mtm, &mut backend);
        live_pressable_activation(mtm, &mut backend);
        live_scroll_end_threshold(mtm, &mut backend);
        live_slider_range(mtm, &mut backend);
        live_activity_indicator_color(mtm, &mut backend);
        live_text_area(mtm, &mut MacosBackend::new(mtm));
        live_portal_placement(mtm);
        live_virtualizer_lanes(mtm);
        regression_live_icon_data_swaps_glyph_4029(mtm);
        live_a11y(mtm);
        live_overlay_backdrop_and_click_through(mtm);
        live_presence_anims(mtm);
    }
}
