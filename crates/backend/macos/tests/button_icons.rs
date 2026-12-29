//! `button`'s `leading_icon` / `trailing_icon` (#3982) and its style's
//! `color` / `font_size` (#4074) on real AppKit: read
//! back from the button drawn into a bitmap, against the same button without
//! icons. Web's row is the reference: 1em icons, a 0.4em gap,
//! leading · title · trailing, centred.
//!
//! The window is never ordered front. `harness = false`: AppKit is
//! main-thread only.
//!
//! ```sh
//! cargo test -p backend-macos --test button_icons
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
    use objc2::rc::Retained;
    use objc2::{class, msg_send, msg_send_id};
    use objc2_app_kit::{NSBackingStoreType, NSView, NSWindow, NSWindowStyleMask};
    use objc2_foundation::{CGFloat, CGPoint, CGRect, CGSize, MainThreadMarker, NSObject, NSString};
    use runtime_scene::Host;
    use runtime_shared::accessibility::AccessibilityProps;
    use runtime_shared::primitives::icon::{FillRule, IconData};
    use runtime_shared::{Action, AlignItems, Color, Length, StyleRules};
    use runtime_vocabulary::caps::{ButtonOps, StyleOps, ViewOps};

    /// A solid square filling its box.
    const SQUARE: IconData = IconData {
        view_box: (24, 24),
        paths: &["M0 0L24 0L24 24L0 24Z"],
        fill_rule: FillRule::NonZero,
        filled: true,
    };

    /// The left half of its box.
    const HALF: IconData = IconData {
        view_box: (24, 24),
        paths: &["M0 0L12 0L12 24L0 24Z"],
        fill_rule: FillRule::NonZero,
        filled: true,
    };

    const W: f64 = 120.0;
    const H: f64 = 32.0;

    fn rect(w: f64, h: f64) -> CGRect {
        CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: w, height: h } }
    }

    fn view_of(node: &MacosNode) -> Retained<NSView> {
        match node {
            MacosNode::View(v) => v.clone(),
            MacosNode::Label(l) => Retained::into_super(Retained::into_super(l.clone())),
        }
    }

    /// Every pixel of `view` drawn at `W`×`H`, column by column, and the
    /// scale from points to pixels.
    fn pixels(view: &NSView) -> (Vec<Vec<[f64; 4]>>, f64) {
        let _: () = unsafe { msg_send![view, setFrame: rect(W, H)] };
        let bounds: CGRect = unsafe { msg_send![view, bounds] };
        let rep: Retained<NSObject> =
            unsafe { msg_send_id![view, bitmapImageRepForCachingDisplayInRect: bounds] };
        let _: () = unsafe { msg_send![view, cacheDisplayInRect: bounds, toBitmapImageRep: &*rep] };
        let w: isize = unsafe { msg_send![&rep, pixelsWide] };
        let h: isize = unsafe { msg_send![&rep, pixelsHigh] };
        let columns = (0..w)
            .map(|x| {
                (0..h)
                    .map(|y| {
                        let c: Option<Retained<NSObject>> =
                            unsafe { msg_send_id![&rep, colorAtX: x, y: y] };
                        c.map_or([0.0; 4], |c| unsafe {
                            let r: CGFloat = msg_send![&c, redComponent];
                            let g: CGFloat = msg_send![&c, greenComponent];
                            let b: CGFloat = msg_send![&c, blueComponent];
                            let a: CGFloat = msg_send![&c, alphaComponent];
                            [r, g, b, a]
                        })
                    })
                    .collect()
            })
            .collect();
        (columns, w as f64 / bounds.size.width)
    }

    /// The runs of columns, in points, where `view` differs from `plain`.
    fn drawn(plain: &[Vec<[f64; 4]>], view: &NSView) -> Vec<(f64, f64)> {
        let (with, scale) = pixels(view);
        let mut runs: Vec<(usize, usize)> = Vec::new();
        for (x, (a, b)) in plain.iter().zip(&with).enumerate() {
            let differs = a.iter().zip(b).any(|(p, q)| p.iter().zip(q).any(|(p, q)| (p - q).abs() > 0.2));
            if differs {
                match runs.last_mut() {
                    Some(last) if last.1 == x => last.1 = x + 1,
                    _ => runs.push((x, x + 1)),
                }
            }
        }
        runs.into_iter().map(|(a, b)| (a as f64 / scale, b as f64 / scale)).collect()
    }

    fn assert_near(runs: &[(f64, f64)], want: &[(f64, f64)], what: &str) {
        assert!(
            runs.len() == want.len()
                && runs.iter().zip(want).all(|(r, w)| (r.0 - w.0).abs() <= 1.0 && (r.1 - w.1).abs() <= 1.0),
            "{what}: drawn at {runs:?}, want {want:?}"
        );
    }

    fn click() -> Action {
        runtime_shared::IntoAction::into_action(|| {})
    }

    /// The point size of a system push button's font: the icons' 1em.
    fn em() -> f64 {
        unsafe { msg_send![class!(NSFont), systemFontSize] }
    }

    fn regression_button_icons_drawn_3982(mtm: MainThreadMarker, content: &NSView) {
        let mut b = MacosBackend::new(mtm);
        let a11y = AccessibilityProps::default();
        let button = |b: &mut MacosBackend, leading, trailing| {
            let node = b.create_button("", &click(), leading, trailing, &a11y);
            let view = view_of(&node);
            unsafe { content.addSubview(&view) };
            (node, view)
        };
        let (plain_node, plain_view) = button(&mut b, None, None);
        let (plain, _) = pixels(&plain_view);
        let (em, gap) = (em(), em() * 0.4);

        // An icon, a gap and the empty title, centred.
        let (_, lead) = button(&mut b, Some(&SQUARE), None);
        let left = (W - em - gap) / 2.0;
        assert_near(&drawn(&plain, &lead), &[(left, left + em)], "leading");

        let (_, trail) = button(&mut b, None, Some(&SQUARE));
        assert_near(&drawn(&plain, &trail), &[(left + gap, left + gap + em)], "trailing");

        let (node, both) = button(&mut b, Some(&SQUARE), Some(&HALF));
        let left = (W - 2.0 * (em + gap)) / 2.0;
        let second = left + em + 2.0 * gap;
        assert_near(&drawn(&plain, &both), &[(left, left + em), (second, second + em / 2.0)], "both");

        // A titled button moves its title over for a leading icon, so ink
        // changes well past the icon's own box.
        let titled = |b: &mut MacosBackend, leading| {
            let node = b.create_button("Save", &click(), leading, None, &a11y);
            let view = view_of(&node);
            unsafe { content.addSubview(&view) };
            view
        };
        let (saved, _) = pixels(&titled(&mut b, None));
        let moved = drawn(&saved, &titled(&mut b, Some(&SQUARE)));
        let end = moved.last().expect("something drawn").1;
        assert!(end > W / 2.0 + (em + gap) / 2.0, "the title moved over: {moved:?}");

        // The label stays the button's title, alone.
        let title: Retained<NSString> = unsafe { msg_send_id![&both, title] };
        assert_eq!(title.to_string(), "");

        // Disabled: still drawn, against a disabled button without icons.
        b.set_disabled(&plain_node, true);
        b.set_disabled(&node, true);
        let (plain, _) = pixels(&plain_view);
        assert_eq!(drawn(&plain, &both).len(), 2, "a disabled button keeps its icons");
        println!("test regression_button_icons_drawn_3982 ... ok");
    }

    fn button_icon_change_swaps_in_place_3982(mtm: MainThreadMarker, content: &Retained<NSView>) {
        let mut b = MacosBackend::new(mtm);
        b.set_host_root(content.clone());
        let a11y = AccessibilityProps::default();
        let mut root = b.create_view(&a11y);
        b.apply_style(
            &root,
            &Rc::new(StyleRules { align_items: Some(AlignItems::FlexStart), ..Default::default() }),
        );
        let node = b.create_button("Save", &click(), None, None, &a11y);
        b.insert(&mut root, node.clone());
        runtime_vocabulary::caps::LifecycleOps::finish(&mut b, root);
        let view = view_of(&node);
        let width = |b: &mut MacosBackend| {
            b.run_layout_pass_now();
            let frame: CGRect = unsafe { msg_send![&view, frame] };
            frame.size.width
        };
        let (em, step) = (em(), em() * 1.4);
        let bare = width(&mut b);

        b.update_button_icons(&node, Some(&SQUARE), None);
        let with_one = width(&mut b);
        assert!((with_one - bare - step).abs() <= 1.0, "one icon: {bare} -> {with_one}");

        let (square, _) = pixels(&view);
        b.update_button_icons(&node, Some(&HALF), None);
        let (half, _) = pixels(&view);
        assert!(square != half, "the new glyph is drawn");

        b.update_button_icons(&node, Some(&SQUARE), Some(&SQUARE));
        let with_two = width(&mut b);
        assert!((with_two - bare - 2.0 * step).abs() <= 1.0, "two icons: {bare} -> {with_two} (em {em})");
        b.update_button_icons(&node, None, None);
        assert_eq!(width(&mut b), bare, "removing the icons gives the room back");
        println!("test button_icon_change_swaps_in_place_3982 ... ok");
    }

    /// How many opaque pixels of `view` are close to `want`.
    fn inked(view: &NSView, want: [f64; 3]) -> usize {
        let (columns, _) = pixels(view);
        columns
            .iter()
            .flatten()
            .filter(|p| p[3] > 0.9 && want.iter().zip(p.iter()).all(|(w, c)| (w - c).abs() < 0.25))
            .count()
    }

    fn regression_button_style_color_and_font_size_4074(mtm: MainThreadMarker, content: &NSView) {
        let mut b = MacosBackend::new(mtm);
        let a11y = AccessibilityProps::default();
        let button = |b: &mut MacosBackend, title, icon| {
            let node = b.create_button(title, &click(), icon, None, &a11y);
            let view = view_of(&node);
            unsafe { content.addSubview(&view) };
            (node, view)
        };
        let styled = Rc::new(StyleRules {
            color: Some(Color("#ff0000".into()).into()),
            font_size: Some(Length::Px(20.0).into()),
            ..Default::default()
        });
        const RED: [f64; 3] = [1.0, 0.0, 0.0];
        let point_size = |view: &NSView| -> CGFloat {
            let font: Retained<NSObject> = unsafe { msg_send_id![view, font] };
            unsafe { msg_send![&font, pointSize] }
        };
        let width = |view: &NSView| -> CGFloat {
            let size: CGSize = unsafe { msg_send![view, intrinsicContentSize] };
            size.width
        };

        // The icon alone, then the title alone.
        let (icon_node, icon) = button(&mut b, "", Some(&SQUARE));
        let (title_node, title) = button(&mut b, "Save", None);
        assert_eq!((inked(&icon, RED), inked(&title, RED)), (0, 0), "native colours first");
        let bare = width(&title);

        b.apply_style(&icon_node, &styled);
        b.apply_style(&title_node, &styled);
        // A 20pt square of solid ink: the icon at 1em of the styled font.
        let (_, scale) = pixels(&icon);
        let square = (400.0 * scale * scale) as usize;
        let red = inked(&icon, RED);
        assert!(red.abs_diff(square) <= square / 10, "a red 20pt icon: {red} of {square} pixels");
        assert!(inked(&title, RED) > 0, "a red title");
        assert_eq!(point_size(&title), 20.0);
        assert!(width(&title) > bare, "the title grew: {bare} -> {}", width(&title));

        // The colour is the drawn string's: the title itself stays plain,
        // and a new label keeps the colour.
        b.update_button_label(&title_node, "Done");
        let got: Retained<NSString> = unsafe { msg_send_id![&title, title] };
        assert_eq!(got.to_string(), "Done");
        assert!(inked(&title, RED) > 0, "a new label keeps the colour");

        // A style without them gives AppKit's back.
        b.apply_style(&title_node, &Rc::new(StyleRules::default()));
        assert_eq!(inked(&title, RED), 0, "the native colour is back");
        assert_eq!(point_size(&title), em());
        println!("test regression_button_style_color_and_font_size_4074 ... ok");
    }

    pub fn run() {
        // SAFETY: `harness = false` — `main` IS the main thread.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let frame = rect(400.0, 600.0);
        let window: Retained<NSWindow> = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                mtm.alloc::<NSWindow>(),
                frame,
                NSWindowStyleMask::Titled,
                NSBackingStoreType::NSBackingStoreBuffered,
                false,
            )
        };
        unsafe { window.setReleasedWhenClosed(false) };
        let content: Retained<NSView> = unsafe { msg_send_id![mtm.alloc::<NSView>(), initWithFrame: frame] };
        window.setContentView(Some(&content));
        regression_button_icons_drawn_3982(mtm, &content);
        button_icon_change_swaps_in_place_3982(mtm, &content);
        regression_button_style_color_and_font_size_4074(mtm, &content);
        window.close();
    }
}
