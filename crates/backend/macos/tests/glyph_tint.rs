//! An icon's and a spinner's tint from their OWN style's `color` on real
//! AppKit (`src/imp/glyph_tint.rs`, `runtime_shared::glyph_tint`).
//!
//! REGRESSION: `apply_style` never looked at an icon's or a spinner's `color`,
//! so a sheet tinted text but not a glyph: the icon kept its create-time
//! colour and the spinner AppKit's grey. idea-ui resolved its styles in Rust
//! and passed the colour as a prop to get around it.
//!
//! The icon is read back from its `CAShapeLayer`'s stroke. The spinner's tint
//! is a Core Image filter on its layer: the test reads the filter back and runs
//! AppKit's own drawing of the spinner through it (see the spinner case for
//! what that leaves to a visual check). No window is ordered front.
//!
//! `harness = false`: AppKit views are main-thread only, and libtest runs
//! cases on worker threads.
//!
//! ```sh
//! cargo test -p backend-macos --test glyph_tint
//! ```

#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
fn main() {
    imp::run();
}

#[cfg(target_os = "macos")]
mod imp {
    use std::rc::Rc;

    use backend_macos::{MacosBackend, MacosNode};
    use objc2::encode::{Encoding, RefEncode};
    use objc2::rc::Retained;
    use objc2::{class, msg_send, msg_send_id};
    use objc2_app_kit::NSView;
    use objc2_foundation::{CGFloat, CGPoint, CGRect, CGSize, MainThreadMarker, NSArray, NSObject};
    use runtime_shared::accessibility::AccessibilityProps;
    use runtime_shared::primitives::activity_indicator::ActivityIndicatorSize;
    use runtime_shared::primitives::icon::{FillRule, IconData};
    use runtime_shared::{Color, StyleRules, Tokenized};
    use runtime_vocabulary::caps::{ActivityIndicatorOps, IconOps, StyleOps};

    const ICON: IconData = IconData { view_box: (24, 24), paths: &["M2 2 L22 22"], fill_rule: FillRule::NonZero, filled: false };
    const SIDE: f64 = 48.0;

    fn frame() -> CGRect {
        CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: SIDE, height: SIDE } }
    }

    fn view_of(node: &MacosNode) -> Retained<NSView> {
        match node {
            MacosNode::View(v) => v.clone(),
            MacosNode::Label(l) => Retained::into_super(Retained::into_super(l.clone())),
        }
    }

    fn sheet(color: Option<&str>) -> Rc<StyleRules> {
        Rc::new(StyleRules { color: color.map(|c| Tokenized::Literal(Color(c.into()))), ..Default::default() })
    }

    #[repr(C)]
    struct CGColor([u8; 0]);
    unsafe impl RefEncode for CGColor {
        const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct("CGColor", &[]));
    }

    /// The icon's stroke colour in sRGB 0–255, read from its shape layer.
    fn icon_stroke(node: &MacosNode) -> [u8; 3] {
        let view = view_of(node);
        unsafe {
            let layer: Retained<NSObject> = msg_send_id![&view, layer];
            let sublayers: Retained<NSArray<NSObject>> = msg_send_id![&layer, sublayers];
            let shape = sublayers.firstObject().expect("the icon's shape layer");
            let cg: *const CGColor = msg_send![&shape, strokeColor];
            let ns: Retained<NSObject> = msg_send_id![class!(NSColor), colorWithCGColor: cg];
            let srgb: Retained<NSObject> = msg_send_id![class!(NSColorSpace), sRGBColorSpace];
            let ns: Retained<NSObject> = msg_send_id![&ns, colorUsingColorSpace: &*srgb];
            let c = |v: CGFloat| (v * 255.0).round() as u8;
            [c(msg_send![&ns, redComponent]), c(msg_send![&ns, greenComponent]), c(msg_send![&ns, blueComponent])]
        }
    }

    /// Regression: an icon took no colour from its own sheet.
    fn regression_icon_ignored_its_own_sheet_color(backend: &mut MacosBackend) {
        let a11y = AccessibilityProps::default();
        let icon = backend.create_icon(&ICON, None, &a11y);
        let default = icon_stroke(&icon);
        assert_ne!(default, [255, 0, 0]);

        backend.apply_style(&icon, &sheet(Some("#ff0000")));
        assert_eq!(icon_stroke(&icon), [255, 0, 0], "the sheet's colour tints the icon");
        backend.apply_style(&icon, &sheet(Some("#0000ff")));
        assert_eq!(icon_stroke(&icon), [0, 0, 255], "a state arm's colour replaces it");
        backend.apply_style(&icon, &sheet(None));
        assert_eq!(icon_stroke(&icon), default, "a style without a colour restores the default");

        // The prop beats the sheet, set at creation or later.
        let held = backend.create_icon(&ICON, Some(&Color("#00ff00".into())), &a11y);
        backend.apply_style(&held, &sheet(Some("#ff0000")));
        assert_eq!(icon_stroke(&held), [0, 255, 0], "a create-time prop owns the tint");
        backend.apply_style(&icon, &sheet(Some("#ff0000")));
        backend.update_icon_color(&icon, &Color("#00ff00".into()));
        backend.apply_style(&icon, &sheet(Some("#0000ff")));
        assert_eq!(icon_stroke(&icon), [0, 255, 0], "a later prop write owns it too");
    }

    /// The filters installed on the spinner's layer (`contentFilters`).
    fn installed_filters(view: &NSView) -> Vec<Retained<NSObject>> {
        let filters: Option<Retained<NSArray<NSObject>>> = unsafe { msg_send_id![view, contentFilters] };
        filters.map(|f| f.to_vec_retained()).unwrap_or_default()
    }

    /// `inputColor0` of a `CIFalseColor`, as sRGB 0–255.
    fn filter_tint(filter: &NSObject) -> [u8; 3] {
        let key = objc2_foundation::NSString::from_str("inputColor0");
        let ci: Retained<NSObject> = unsafe { msg_send_id![filter, valueForKey: &*key] };
        let c = |v: CGFloat| (v * 255.0).round() as u8;
        unsafe { [c(msg_send![&ci, red]), c(msg_send![&ci, green]), c(msg_send![&ci, blue])] }
    }

    /// AppKit's own drawing of the spinner (`cacheDisplayInRect:`, which
    /// applies no layer filter), in an offscreen window that is never
    /// ordered front: AppKit draws a spinning indicator only inside one.
    fn appkit_drawing(mtm: MainThreadMarker, view: &NSView) -> Retained<NSObject> {
        use objc2_app_kit::{NSBackingStoreType, NSWindow, NSWindowStyleMask};
        let window: Retained<NSWindow> = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                mtm.alloc::<NSWindow>(),
                frame(),
                NSWindowStyleMask::Borderless,
                NSBackingStoreType::NSBackingStoreBuffered,
                false,
            )
        };
        unsafe { window.setReleasedWhenClosed(false) };
        let content: Retained<NSView> = unsafe { msg_send_id![mtm.alloc::<NSView>(), initWithFrame: frame()] };
        window.setContentView(Some(&content));
        let _: () = unsafe { msg_send![view, setFrame: frame()] };
        unsafe { content.addSubview(view) };
        let rep: Retained<NSObject> = unsafe {
            let bounds: CGRect = msg_send![view, bounds];
            let rep: Retained<NSObject> = msg_send_id![view, bitmapImageRepForCachingDisplayInRect: bounds];
            let _: () = msg_send![view, cacheDisplayInRect: bounds, toBitmapImageRep: &*rep];
            rep
        };
        unsafe { view.removeFromSuperview() };
        rep
    }

    /// Every pixel of a bitmap rep as sRGB `[r, g, b, a]` in 0–1.
    fn pixels(rep: &NSObject) -> Vec<[f64; 4]> {
        let w: isize = unsafe { msg_send![rep, pixelsWide] };
        let h: isize = unsafe { msg_send![rep, pixelsHigh] };
        let srgb: Retained<NSObject> = unsafe { msg_send_id![class!(NSColorSpace), sRGBColorSpace] };
        let mut out = Vec::with_capacity((w * h) as usize);
        for y in 0..h {
            for x in 0..w {
                let c: Option<Retained<NSObject>> = unsafe { msg_send_id![rep, colorAtX: x, y: y] };
                let Some(c) = c else { continue };
                let c: Retained<NSObject> = unsafe { msg_send_id![&c, colorUsingColorSpace: &*srgb] };
                unsafe {
                    out.push([
                        msg_send![&c, redComponent],
                        msg_send![&c, greenComponent],
                        msg_send![&c, blueComponent],
                        msg_send![&c, alphaComponent],
                    ]);
                }
            }
        }
        out
    }

    /// `drawing` run through `filter` by Core Image. A copy of the filter
    /// (same class and parameters): the installed one is live on the layer,
    /// so the test doesn't set an input image on it.
    fn filtered(filter: &NSObject, drawing: &NSObject) -> Retained<NSObject> {
        unsafe {
            let filter: Retained<NSObject> = msg_send_id![filter, copy];
            let image: Retained<NSObject> = msg_send_id![msg_send_id![class!(CIImage), alloc], initWithBitmapImageRep: drawing];
            let key = objc2_foundation::NSString::from_str("inputImage");
            let _: () = msg_send![&filter, setValue: &*image, forKey: &*key];
            let output: Retained<NSObject> = msg_send_id![&filter, outputImage];
            msg_send_id![msg_send_id![class!(NSBitmapImageRep), alloc], initWithCIImage: &*output]
        }
    }

    /// Regression: a spinner took no colour from its own sheet (and none from
    /// its prop either: `NSProgressIndicator` has no tint API).
    ///
    /// Pixels: AppKit's own drawing of the indicator through the filter read
    /// back from its layer, rendered by Core Image. Not covered: the window
    /// server applying a view's `contentFilters` when it composites, which is
    /// documented AppKit behaviour. `cacheDisplayInRect:` and `renderInContext:`
    /// skip layer filters, and `CARenderer` can't take a window's layer tree
    /// or draw AppKit's spinner contents detached, so the compositor frame is
    /// a one-window visual check (`src/imp/glyph_tint.rs` names it).
    fn regression_spinner_ignored_its_own_sheet_color(mtm: MainThreadMarker, backend: &mut MacosBackend) {
        let a11y = AccessibilityProps::default();
        let spinner = backend.create_activity_indicator(ActivityIndicatorSize::Large, None, &a11y);
        let view = view_of(&spinner);
        assert!(installed_filters(&view).is_empty(), "AppKit's own spinner carries no filter");

        backend.apply_style(&spinner, &sheet(Some("#00c000")));
        let filters = installed_filters(&view);
        assert_eq!(filters.len(), 1, "the sheet's colour installs one filter");
        assert_eq!(filter_tint(&filters[0]), [0, 192, 0], "with the sheet's colour");

        let drawing = appkit_drawing(mtm, &view);
        let before = pixels(&drawing);
        let after = pixels(&filtered(&filters[0], &drawing));
        assert_eq!(before.len(), after.len());
        // AppKit's spokes are translucent grey (alpha up to ~0.27 at rest).
        let spokes: Vec<usize> = (0..before.len()).filter(|&i| before[i][3] > 0.1).collect();
        assert!(!spokes.is_empty(), "AppKit draws the spinner's spokes");
        assert!(
            spokes.iter().all(|&i| before[i][1] < before[i][0] + 0.1),
            "AppKit's own spokes are grey, not green"
        );
        for &i in &spokes {
            let [r, g, b, a] = after[i];
            assert!((a - before[i][3]).abs() < 0.02, "alpha kept at {i}: {} -> {a}", before[i][3]);
            // `colorAtX:y:` gives unpremultiplied components: the tint itself.
            assert!((g - 192.0 / 255.0).abs() < 0.05 && r < 0.05 && b < 0.05, "a spoke takes the tint at {i}: {:?}", after[i]);
        }

        backend.apply_style(&spinner, &sheet(None));
        assert!(installed_filters(&view).is_empty(), "a style without a colour removes the filter");

        let held = backend.create_activity_indicator(ActivityIndicatorSize::Large, Some(&Color("#00c000".into())), &a11y);
        backend.apply_style(&held, &sheet(Some("#ff0000")));
        let filters = installed_filters(&view_of(&held));
        assert_eq!(filters.len(), 1);
        assert_eq!(filter_tint(&filters[0]), [0, 192, 0], "the prop tints the spinner and beats the sheet");
    }

    pub fn run() {
        extern "C" {
            fn pthread_main_np() -> std::os::raw::c_int;
        }
        assert!(unsafe { pthread_main_np() } != 0, "glyph_tint must run on the main thread (harness = false)");
        // SAFETY: checked just above: this is the main thread.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        backend_macos::install_scheduler();
        let _app = objc2_app_kit::NSApplication::sharedApplication(mtm);
        let mut backend = MacosBackend::new(mtm);
        regression_icon_ignored_its_own_sheet_color(&mut backend);
        println!("test regression_icon_ignored_its_own_sheet_color ... ok");
        regression_spinner_ignored_its_own_sheet_color(mtm, &mut backend);
        println!("test regression_spinner_ignored_its_own_sheet_color ... ok");
        println!("glyph_tint: 2 passed");
    }
}
