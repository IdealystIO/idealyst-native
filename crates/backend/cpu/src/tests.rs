//! End-to-end smoke tests for the CPU backend.
//!
//! These build a small framework tree directly via the capability
//! traits (no scene realize — we want to drive the backend methods in
//! isolation), render to a `MemSurface`, and assert on pixel-level
//! output.
//!
//! What these tests are checking is the rasterizer pipeline:
//! style→Taffy translation, paint order, alpha composition, and
//! the bitmap-text path. They are NOT regression tests for any of
//! the higher-level framework systems (reactivity, scope wiring,
//! navigators); for those, the per-platform smoke tests in the
//! workspace cover the contract.

use std::rc::Rc;

use runtime_shared::accessibility::AccessibilityProps;
use runtime_shared::animation::AnimProp;
use runtime_shared::{
    Gradient, GradientKind, GradientStop, Length, RadialExtent, StyleRules, Tokenized,
};
// The mechanism lives on the capability traits, so these tests reach
// it through them; `Host` supplies the structural ops.
use runtime_scene::Host;
use runtime_vocabulary::caps::{
    AnimationOps, LifecycleOps, PressableOps, StyleOps, TextOps, ViewOps,
};

use crate::{CpuBackend, ClickOutcome, MemSurface, Surface};

/// Build a style with just a few fields set — convenience for the
/// tests, since `StyleRules` has 40+ optional fields and the
/// `..Default::default()` shape is noisy.
fn style_with(mut f: impl FnMut(&mut StyleRules)) -> Rc<StyleRules> {
    let mut s = StyleRules::default();
    f(&mut s);
    Rc::new(s)
}

#[test]
fn empty_backend_renders_clear_color_only() {
    let mut backend = CpuBackend::new(16, 16);
    backend.set_clear_color([10, 20, 30, 255]);
    let mut surface = MemSurface::new(16, 16);
    backend.render(&mut surface);
    // Every pixel matches the clear color — no root means nothing
    // to paint over it.
    for y in 0..16 {
        for x in 0..16 {
            assert_eq!(
                surface.get_pixel(x, y),
                [10, 20, 30, 255],
                "pixel ({x},{y}) should be clear color"
            );
        }
    }
}

#[test]
fn solid_view_paints_its_background_color() {
    let mut backend = CpuBackend::new(40, 40);
    let a11y = AccessibilityProps::default();
    let mut root = backend.create_view(&a11y);
    // Root takes the full viewport. Give it a recognizable red.
    backend.apply_style(
        &root,
        &style_with(|s| {
            s.background = Some(Tokenized::Literal("rgb(255, 0, 0)".into()));
            s.width = Some(Tokenized::Literal(Length::Px(40.0)));
            s.height = Some(Tokenized::Literal(Length::Px(40.0)));
        }),
    );
    // Inner child: 20x20 blue box at top-left.
    let child = backend.create_view(&a11y);
    backend.apply_style(
        &child,
        &style_with(|s| {
            s.background = Some(Tokenized::Literal("rgb(0, 0, 255)".into()));
            s.width = Some(Tokenized::Literal(Length::Px(20.0)));
            s.height = Some(Tokenized::Literal(Length::Px(20.0)));
        }),
    );
    backend.insert(&mut root, child);
    backend.finish(root);

    let mut surface = MemSurface::new(40, 40);
    backend.render(&mut surface);

    // Inside the child rect → blue.
    assert_eq!(surface.get_pixel(5, 5), [0, 0, 255, 255]);
    assert_eq!(surface.get_pixel(15, 15), [0, 0, 255, 255]);
    // Outside the child but inside the root → red.
    assert_eq!(surface.get_pixel(30, 30), [255, 0, 0, 255]);
    assert_eq!(surface.get_pixel(25, 25), [255, 0, 0, 255]);
}

#[test]
fn rounded_corner_omits_pixels_inside_the_arc() {
    let mut backend = CpuBackend::new(20, 20);
    let a11y = AccessibilityProps::default();
    let root = backend.create_view(&a11y);
    backend.apply_style(
        &root,
        &style_with(|s| {
            s.background = Some(Tokenized::Literal("rgb(0, 255, 0)".into()));
            s.width = Some(Tokenized::Literal(Length::Px(20.0)));
            s.height = Some(Tokenized::Literal(Length::Px(20.0)));
            // Uniform 8px corner radius — the corner square is the
            // top-left 8x8 region, with the included circle of
            // radius 8 centered at (8, 8).
            s.border_top_left_radius = Some(Tokenized::Literal(Length::Px(8.0)));
            s.border_top_right_radius = Some(Tokenized::Literal(Length::Px(8.0)));
            s.border_bottom_left_radius = Some(Tokenized::Literal(Length::Px(8.0)));
            s.border_bottom_right_radius = Some(Tokenized::Literal(Length::Px(8.0)));
        }),
    );
    backend.finish(root);

    // Clear to a recognizable non-match color so we can tell "no
    // paint" from "painted with green by accident".
    let mut surface = MemSurface::new(20, 20);
    backend.set_clear_color([5, 5, 5, 255]);
    backend.render(&mut surface);

    // Pixel (0, 0) is the extreme corner — outside the 8px arc, so
    // it should still be the clear color.
    assert_eq!(surface.get_pixel(0, 0), [5, 5, 5, 255]);
    // Pixel (8, 8) is the corner-circle center; inside the shape.
    assert_eq!(surface.get_pixel(8, 8), [0, 255, 0, 255]);
    // Pixel (10, 10) is well inside the interior.
    assert_eq!(surface.get_pixel(10, 10), [0, 255, 0, 255]);
}

#[test]
fn alpha_blending_against_clear_color() {
    let mut backend = CpuBackend::new(10, 10);
    backend.set_clear_color([200, 200, 200, 255]);
    let a11y = AccessibilityProps::default();
    let root = backend.create_view(&a11y);
    backend.apply_style(
        &root,
        &style_with(|s| {
            // Red at half alpha — should mix toward gray.
            s.background = Some(Tokenized::Literal("rgba(255, 0, 0, 0.5)".into()));
            s.width = Some(Tokenized::Literal(Length::Px(10.0)));
            s.height = Some(Tokenized::Literal(Length::Px(10.0)));
        }),
    );
    backend.finish(root);

    let mut surface = MemSurface::new(10, 10);
    backend.render(&mut surface);

    let p = surface.get_pixel(5, 5);
    // R ≈ 0.5 * 255 + 0.5 * 200 = 227.5 → 227 or 228.
    assert!((p[0] as i32 - 227).abs() <= 2, "got red {}", p[0]);
    // G and B ≈ 0.5 * 0 + 0.5 * 200 = 100.
    assert!((p[1] as i32 - 100).abs() <= 2, "got green {}", p[1]);
    assert!((p[2] as i32 - 100).abs() <= 2, "got blue {}", p[2]);
    assert_eq!(p[3], 255);
}

#[test]
fn text_node_paints_glyph_pixels() {
    let mut backend = CpuBackend::new(80, 16);
    backend.set_clear_color([255, 255, 255, 255]);
    let a11y = AccessibilityProps::default();
    let mut root = backend.create_view(&a11y);
    backend.apply_style(
        &root,
        &style_with(|s| {
            s.width = Some(Tokenized::Literal(Length::Px(80.0)));
            s.height = Some(Tokenized::Literal(Length::Px(16.0)));
        }),
    );
    let text = backend.create_text("HI", &a11y);
    backend.apply_style(
        &text,
        &style_with(|s| {
            s.color = Some(Tokenized::Literal("rgb(0, 0, 0)".into()));
            s.width = Some(Tokenized::Literal(Length::Px(16.0)));
            s.height = Some(Tokenized::Literal(Length::Px(8.0)));
        }),
    );
    backend.insert(&mut root, text);
    backend.finish(root);

    let mut surface = MemSurface::new(80, 16);
    backend.render(&mut surface);

    // The font's glyph for 'H' has a vertical stroke on its left
    // edge — row 0, column 0 of the glyph is bit 0 of byte 0
    // (`0x33`). We just need to assert *some* pixel inside the
    // glyph bounds is black, and the area outside is still white,
    // to prove the text rasterizer fired.
    let mut painted = 0;
    for y in 0..8 {
        for x in 0..16 {
            if surface.get_pixel(x, y) == [0, 0, 0, 255] {
                painted += 1;
            }
        }
    }
    assert!(painted > 0, "expected the text to paint at least one black pixel");

    // Outside the text bounds, the clear-color white should survive.
    assert_eq!(surface.get_pixel(70, 15), [255, 255, 255, 255]);
}

#[test]
fn click_dispatch_returns_handler_for_clicked_button() {
    let mut backend = CpuBackend::new(40, 40);
    let a11y = AccessibilityProps::default();
    let mut root = backend.create_view(&a11y);
    backend.apply_style(
        &root,
        &style_with(|s| {
            s.width = Some(Tokenized::Literal(Length::Px(40.0)));
            s.height = Some(Tokenized::Literal(Length::Px(40.0)));
        }),
    );

    // Button via Pressable (simpler signature — `create_button`
    // requires a full `Action` with a typed payload).
    let counter = Rc::new(std::cell::Cell::new(0u32));
    let counter_inner = counter.clone();
    let press = backend.create_pressable(
        Rc::new(move || counter_inner.set(counter_inner.get() + 1)),
        &a11y,
    );
    backend.apply_style(
        &press,
        &style_with(|s| {
            s.width = Some(Tokenized::Literal(Length::Px(20.0)));
            s.height = Some(Tokenized::Literal(Length::Px(20.0)));
        }),
    );
    backend.insert(&mut root, press);
    backend.finish(root);

    // Render once so the frame cache is populated.
    let mut surface = MemSurface::new(40, 40);
    backend.render(&mut surface);

    // Click inside the pressable (top-left 20x20).
    match backend.dispatch_click(5, 5) {
        ClickOutcome::HandlerFired(h) => h(),
        other => panic!("expected HandlerFired, got {:?}", other),
    }
    assert_eq!(counter.get(), 1);

    // Click outside the pressable.
    match backend.dispatch_click(35, 35) {
        ClickOutcome::Unhandled => {}
        other => panic!("expected Unhandled, got {:?}", other),
    }
    assert_eq!(counter.get(), 1, "outside-click should not fire the handler");
}

/// Regression: `set_disabled` was the trait's no-op default on this
/// backend, so a disabled clickable node still handed its handler back
/// from `dispatch_click`. For a `button` that IS the bug — its mount path
/// relies on the native disable alone (no press-block flag) — so a
/// disabled button fired. The click must also stop at the disabled node
/// instead of falling through to an enclosing clickable card. Fails
/// pre-fix: the inner handler is returned.
#[test]
fn regression_cpu_disabled_button_still_fires() {
    let mut backend = CpuBackend::new(40, 40);
    let a11y = AccessibilityProps::default();
    let card_fired = Rc::new(std::cell::Cell::new(false));
    let cf = card_fired.clone();
    let mut card = backend.create_pressable(Rc::new(move || cf.set(true)), &a11y);
    backend.apply_style(
        &card,
        &style_with(|s| {
            s.width = Some(Tokenized::Literal(Length::Px(40.0)));
            s.height = Some(Tokenized::Literal(Length::Px(40.0)));
        }),
    );
    let inner_fired = Rc::new(std::cell::Cell::new(false));
    let inf = inner_fired.clone();
    let inner = backend.create_pressable(Rc::new(move || inf.set(true)), &a11y);
    backend.apply_style(
        &inner,
        &style_with(|s| {
            s.width = Some(Tokenized::Literal(Length::Px(20.0)));
            s.height = Some(Tokenized::Literal(Length::Px(20.0)));
        }),
    );
    backend.insert(&mut card, inner);
    backend.finish(card);
    let mut surface = MemSurface::new(40, 40);
    backend.render(&mut surface);

    StyleOps::set_disabled(&mut backend, &inner, true);
    match backend.dispatch_click(5, 5) {
        ClickOutcome::Unhandled => {}
        ClickOutcome::HandlerFired(h) => {
            h();
            panic!("a click on a disabled node returned a handler");
        }
    }
    assert!(!inner_fired.get() && !card_fired.get());

    // Re-enabled: the same click fires the inner node again.
    StyleOps::set_disabled(&mut backend, &inner, false);
    match backend.dispatch_click(5, 5) {
        ClickOutcome::HandlerFired(h) => h(),
        other => panic!("expected HandlerFired, got {:?}", other),
    }
    assert!(inner_fired.get() && !card_fired.get());
}

/// `outer` (40×40) containing `inner` (20×20 at the top-left), each
/// pressable built by its own constructor, both logging their fires.
fn nested_pressables(
    outer_on_down: bool,
    inner_on_down: bool,
) -> (CpuBackend, Rc<std::cell::RefCell<Vec<&'static str>>>, crate::CpuNode) {
    let mut backend = CpuBackend::new(40, 40);
    let a11y = AccessibilityProps::default();
    let log: Rc<std::cell::RefCell<Vec<&'static str>>> = Rc::default();
    let mut make = |b: &mut CpuBackend, on_down: bool, name: &'static str| {
        let l = log.clone();
        let f: Rc<dyn Fn()> = Rc::new(move || l.borrow_mut().push(name));
        if on_down {
            b.create_pressable_on_down(f, &a11y)
        } else {
            b.create_pressable(f, &a11y)
        }
    };
    let mut outer = make(&mut backend, outer_on_down, "outer");
    let inner = make(&mut backend, inner_on_down, "inner");
    let sized = |px: f32| {
        style_with(move |s| {
            s.width = Some(Tokenized::Literal(Length::Px(px)));
            s.height = Some(Tokenized::Literal(Length::Px(px)));
        })
    };
    backend.apply_style(&outer, &sized(40.0));
    backend.apply_style(&inner, &sized(20.0));
    backend.insert(&mut outer, inner.clone());
    backend.finish(outer);
    let mut surface = MemSurface::new(40, 40);
    backend.render(&mut surface);
    (backend, log, inner)
}

fn click(backend: &mut CpuBackend, x: u32, y: u32) {
    if let ClickOutcome::HandlerFired(h) = backend.dispatch_click(x, y) {
        h();
    }
}

/// `create_pressable_on_down` builds a pressable `dispatch_click` hits
/// like any other: one discrete activation fires it exactly once (the
/// trait default panics, so this also pins that the backend overrides
/// it). It is a `Pressable` node, sharing `create_pressable`'s shape.
#[test]
fn down_pressable_fires_once_per_click() {
    let (mut backend, log, _) = nested_pressables(true, true);
    click(&mut backend, 5, 5);
    assert_eq!(log.borrow().as_slice(), &["inner"]);
    click(&mut backend, 5, 5);
    assert_eq!(log.borrow().as_slice(), &["inner", "inner"], "one fire per activation");
    click(&mut backend, 30, 30);
    assert_eq!(log.borrow().as_slice(), &["inner", "inner", "outer"]);
}

/// A down-mode pressable nested in a release-mode one: the click fires
/// only the inner (deepest) one, never the enclosing pressable — and the
/// reverse nesting behaves the same.
#[test]
fn down_pressable_nested_in_release_pressable_does_not_fire_the_outer() {
    let (mut backend, log, _) = nested_pressables(false, true);
    click(&mut backend, 5, 5);
    assert_eq!(log.borrow().as_slice(), &["inner"]);

    let (mut backend, log, _) = nested_pressables(true, false);
    click(&mut backend, 5, 5);
    assert_eq!(log.borrow().as_slice(), &["inner"]);
}

/// A disabled down-mode pressable is an inert hit, like a release-mode
/// one: nothing fires and the click does not fall through to the outer.
#[test]
fn disabled_down_pressable_is_inert() {
    let (mut backend, log, inner) = nested_pressables(false, true);
    StyleOps::set_disabled(&mut backend, &inner, true);
    click(&mut backend, 5, 5);
    assert!(log.borrow().is_empty());
}

/// A style with `opacity` flipping to one without it stayed at the old value,
/// while every prop next to it was reassigned: `opacity` alone was only written
/// when stated.
#[test]
fn regression_cpu_dropped_opacity_kept_its_old_value() {
    let mut b = CpuBackend::new(4, 4);
    let n = b.create_view(&AccessibilityProps::default());
    b.apply_style(&n, &Rc::new(StyleRules { opacity: Some(Tokenized::Literal(0.5)), ..Default::default() }));
    assert_eq!(b.nodes[&n.id].opacity, 0.5);
    b.apply_style(&n, &Rc::new(StyleRules::default()));
    assert_eq!(b.nodes[&n.id].opacity, 1.0);
}

#[test]
fn set_animated_f32_opacity_overrides_static() {
    let mut backend = CpuBackend::new(10, 10);
    backend.set_clear_color([0, 0, 0, 255]);
    let a11y = AccessibilityProps::default();
    let root = backend.create_view(&a11y);
    backend.apply_style(
        &root,
        &style_with(|s| {
            // Static opacity 0 — would normally suppress the paint.
            s.background = Some(Tokenized::Literal("rgb(255, 0, 0)".into()));
            s.width = Some(Tokenized::Literal(Length::Px(10.0)));
            s.height = Some(Tokenized::Literal(Length::Px(10.0)));
            s.opacity = Some(Tokenized::Literal(0.0));
        }),
    );
    // Drive opacity back up via the animation hook. The animated
    // override REPLACES the static value (it doesn't multiply).
    backend.set_animated_f32(&root, AnimProp::Opacity, 1.0);
    backend.finish(root);

    let mut surface = MemSurface::new(10, 10);
    backend.render(&mut surface);
    // With opacity now 1.0, the red should be fully visible.
    assert_eq!(surface.get_pixel(5, 5), [255, 0, 0, 255]);
}

#[test]
fn set_animated_f32_translate_shifts_paint_position() {
    let mut backend = CpuBackend::new(40, 20);
    backend.set_clear_color([0, 0, 0, 255]);
    let a11y = AccessibilityProps::default();
    let mut root = backend.create_view(&a11y);
    backend.apply_style(
        &root,
        &style_with(|s| {
            s.width = Some(Tokenized::Literal(Length::Px(40.0)));
            s.height = Some(Tokenized::Literal(Length::Px(20.0)));
        }),
    );
    let child = backend.create_view(&a11y);
    backend.apply_style(
        &child,
        &style_with(|s| {
            s.background = Some(Tokenized::Literal("rgb(0, 255, 0)".into()));
            s.width = Some(Tokenized::Literal(Length::Px(10.0)));
            s.height = Some(Tokenized::Literal(Length::Px(10.0)));
            s.position = Some(runtime_shared::Position::Absolute);
            s.top = Some(Tokenized::Literal(Length::Px(0.0)));
            s.left = Some(Tokenized::Literal(Length::Px(0.0)));
        }),
    );
    backend.set_animated_f32(&child, AnimProp::TranslateX, 20.0);
    backend.insert(&mut root, child);
    backend.finish(root);

    let mut surface = MemSurface::new(40, 20);
    backend.render(&mut surface);
    // Original child position is x=0; with translateX=20 it should
    // paint at x=20..30. Sample inside and outside.
    assert_eq!(surface.get_pixel(5, 5), [0, 0, 0, 255], "pre-translate spot should NOT be green");
    assert_eq!(surface.get_pixel(25, 5), [0, 255, 0, 255], "translated spot SHOULD be green");
}

#[test]
fn set_animated_color_overrides_background() {
    let mut backend = CpuBackend::new(10, 10);
    let a11y = AccessibilityProps::default();
    let root = backend.create_view(&a11y);
    backend.apply_style(
        &root,
        &style_with(|s| {
            s.background = Some(Tokenized::Literal("rgb(255, 0, 0)".into()));
            s.width = Some(Tokenized::Literal(Length::Px(10.0)));
            s.height = Some(Tokenized::Literal(Length::Px(10.0)));
        }),
    );
    // Animate the bg to green via the color hook.
    backend.set_animated_color(&root, AnimProp::BackgroundColor, [0.0, 1.0, 0.0, 1.0]);
    backend.finish(root);

    let mut surface = MemSurface::new(10, 10);
    backend.render(&mut surface);
    // Animated override wins over the static red.
    assert_eq!(surface.get_pixel(5, 5), [0, 255, 0, 255]);
}

#[test]
fn z_index_reorders_paint_order() {
    let mut backend = CpuBackend::new(20, 20);
    let a11y = AccessibilityProps::default();
    let mut root = backend.create_view(&a11y);
    backend.apply_style(
        &root,
        &style_with(|s| {
            s.width = Some(Tokenized::Literal(Length::Px(20.0)));
            s.height = Some(Tokenized::Literal(Length::Px(20.0)));
            s.position = Some(runtime_shared::Position::Relative);
        }),
    );
    // Two overlapping children — red on bottom, blue on top by
    // insertion order. We then push the red ABOVE the blue via
    // ZIndex and confirm red wins the pixel.
    let red = backend.create_view(&a11y);
    backend.apply_style(
        &red,
        &style_with(|s| {
            s.background = Some(Tokenized::Literal("rgb(255, 0, 0)".into()));
            s.width = Some(Tokenized::Literal(Length::Px(20.0)));
            s.height = Some(Tokenized::Literal(Length::Px(20.0)));
            s.position = Some(runtime_shared::Position::Absolute);
            s.top = Some(Tokenized::Literal(Length::Px(0.0)));
            s.left = Some(Tokenized::Literal(Length::Px(0.0)));
        }),
    );
    let blue = backend.create_view(&a11y);
    backend.apply_style(
        &blue,
        &style_with(|s| {
            s.background = Some(Tokenized::Literal("rgb(0, 0, 255)".into()));
            s.width = Some(Tokenized::Literal(Length::Px(20.0)));
            s.height = Some(Tokenized::Literal(Length::Px(20.0)));
            s.position = Some(runtime_shared::Position::Absolute);
            s.top = Some(Tokenized::Literal(Length::Px(0.0)));
            s.left = Some(Tokenized::Literal(Length::Px(0.0)));
        }),
    );
    backend.insert(&mut root, red);
    backend.insert(&mut root, blue);
    // Without z-index, blue (inserted last) would win.
    backend.set_animated_f32(&red, AnimProp::ZIndex, 10.0);
    backend.finish(root);

    let mut surface = MemSurface::new(20, 20);
    backend.render(&mut surface);
    // Red wins because its z (10) > blue's z (default 0).
    assert_eq!(surface.get_pixel(10, 10), [255, 0, 0, 255]);
}

/// Two overlapping 20x20 absolute pressables in a 20x20 root: `red`
/// first in tree order, `blue` second. Each records its clicks in the
/// returned log. `red_z` is red's static `z_index`.
fn overlapping_pressables(
    red_z: Option<i32>,
) -> (CpuBackend, crate::CpuNode, crate::CpuNode, Rc<std::cell::RefCell<Vec<&'static str>>>) {
    let mut backend = CpuBackend::new(20, 20);
    let a11y = AccessibilityProps::default();
    let log = Rc::new(std::cell::RefCell::new(Vec::new()));
    let mut root = backend.create_view(&a11y);
    backend.apply_style(
        &root,
        &style_with(|s| {
            s.width = Some(Tokenized::Literal(Length::Px(20.0)));
            s.height = Some(Tokenized::Literal(Length::Px(20.0)));
            s.position = Some(runtime_shared::Position::Relative);
        }),
    );
    let l = log.clone();
    let red = backend.create_pressable(Rc::new(move || l.borrow_mut().push("red")), &a11y);
    backend.apply_style(&red, &overlap_style("rgb(255, 0, 0)", red_z));
    let l = log.clone();
    let blue = backend.create_pressable(Rc::new(move || l.borrow_mut().push("blue")), &a11y);
    backend.apply_style(&blue, &overlap_style("rgb(0, 0, 255)", None));
    backend.insert(&mut root, red);
    backend.insert(&mut root, blue);
    backend.finish(root);
    (backend, red, blue, log)
}

fn overlap_style(bg: &str, z: Option<i32>) -> Rc<StyleRules> {
    style_with(|s| {
        s.background = Some(Tokenized::Literal(bg.into()));
        s.width = Some(Tokenized::Literal(Length::Px(20.0)));
        s.height = Some(Tokenized::Literal(Length::Px(20.0)));
        s.position = Some(runtime_shared::Position::Absolute);
        s.top = Some(Tokenized::Literal(Length::Px(0.0)));
        s.left = Some(Tokenized::Literal(Length::Px(0.0)));
        s.z_index = z;
    })
}

/// Renders, then returns the pixel at the overlap and which sibling a
/// click there fires.
fn top_pixel_and_click(
    backend: &mut CpuBackend,
    log: &Rc<std::cell::RefCell<Vec<&'static str>>>,
) -> ([u8; 4], &'static str) {
    let mut surface = MemSurface::new(20, 20);
    backend.render(&mut surface);
    match backend.dispatch_click(10, 10) {
        ClickOutcome::HandlerFired(h) => h(),
        other => panic!("expected HandlerFired, got {:?}", other),
    }
    let who = log.borrow_mut().pop().expect("a handler recorded its click");
    (surface.get_pixel(10, 10), who)
}

const RED: [u8; 4] = [255, 0, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];

/// Regression: the CPU backend only sorted by the animated `ZIndex`, so
/// a static `StyleRules::z_index` on the earlier of two overlapping
/// siblings was ignored — the later sibling still painted on top and
/// took the click.
#[test]
fn regression_cpu_static_z_index_raises_earlier_sibling_paint_and_hit() {
    let (mut backend, red, _blue, log) = overlapping_pressables(Some(1));
    assert_eq!(top_pixel_and_click(&mut backend, &log), (RED, "red"));

    // Re-applying the style without `z_index` restores tree order.
    backend.apply_style(&red, &overlap_style("rgb(255, 0, 0)", None));
    assert_eq!(top_pixel_and_click(&mut backend, &log), (BLUE, "blue"));
}

/// #3860: a `display: none` node neither paints nor takes the click, even
/// stacked on top; the sibling under it gets both, and showing it again
/// restores it.
#[test]
fn regression_display_none_neither_paints_nor_hits_3860() {
    let (mut backend, red, _blue, log) = overlapping_pressables(Some(1));
    let mut hidden = (*overlap_style("rgb(255, 0, 0)", Some(1))).clone();
    hidden.display = Some(runtime_shared::DisplayKind::None);
    backend.apply_style(&red, &Rc::new(hidden));
    assert_eq!(top_pixel_and_click(&mut backend, &log), (BLUE, "blue"));
    backend.apply_style(&red, &overlap_style("rgb(255, 0, 0)", Some(1)));
    assert_eq!(top_pixel_and_click(&mut backend, &log), (RED, "red"));
}

/// A static `z_index` and an animated `ZIndex` share units: animated
/// `2.0` against a static `2` is a tie (tree order wins), `3.0` beats
/// it; and a style re-apply doesn't clobber the animated value.
#[test]
fn static_and_animated_z_index_order_identically() {
    let (mut backend, red, blue, log) = overlapping_pressables(None);
    backend.apply_style(&blue, &overlap_style("rgb(0, 0, 255)", Some(2)));
    backend.set_animated_f32(&red, AnimProp::ZIndex, 2.0);
    assert_eq!(top_pixel_and_click(&mut backend, &log), (BLUE, "blue"));

    backend.set_animated_f32(&red, AnimProp::ZIndex, 3.0);
    assert_eq!(top_pixel_and_click(&mut backend, &log), (RED, "red"));

    backend.apply_style(&red, &overlap_style("rgb(255, 0, 0)", None));
    assert_eq!(top_pixel_and_click(&mut backend, &log), (RED, "red"));
}

/// `position: Sticky` with no `z_index` stacks at `STICKY_Z` (1), the
/// same effective z every backend derives from `stacking_z()`.
#[test]
fn sticky_without_z_index_stacks_above_plain_sibling() {
    let (mut backend, red, _blue, log) = overlapping_pressables(None);
    let mut st = (*overlap_style("rgb(255, 0, 0)", None)).clone();
    st.position = Some(runtime_shared::Position::Sticky);
    backend.apply_style(&red, &Rc::new(st));
    let mut surface = MemSurface::new(20, 20);
    backend.render(&mut surface);
    match backend.dispatch_click(10, 10) {
        ClickOutcome::HandlerFired(h) => h(),
        other => panic!("expected HandlerFired, got {:?}", other),
    }
    assert_eq!(log.borrow().as_slice(), ["red"]);
}

#[test]
fn linear_gradient_interpolates_across_axis() {
    let mut backend = CpuBackend::new(100, 10);
    backend.set_clear_color([0, 0, 0, 255]);
    let a11y = AccessibilityProps::default();
    let root = backend.create_view(&a11y);
    backend.apply_style(
        &root,
        &style_with(|s| {
            s.width = Some(Tokenized::Literal(Length::Px(100.0)));
            s.height = Some(Tokenized::Literal(Length::Px(10.0)));
            // Left → right (angle 90) red → green.
            s.background_gradient = Some(Gradient {
                kind: GradientKind::Linear { angle_deg: 90.0 },
                stops: vec![
                    GradientStop { offset: 0.0, color: runtime_shared::Color("rgb(255, 0, 0)".into()).into() },
                    GradientStop { offset: 1.0, color: runtime_shared::Color("rgb(0, 255, 0)".into()).into() },
                ],
            });
        }),
    );
    backend.finish(root);

    let mut surface = MemSurface::new(100, 10);
    backend.render(&mut surface);

    // x=0 → near pure red. x=99 → near pure green. x=50 → mix.
    let left = surface.get_pixel(0, 5);
    assert!(left[0] > 230, "left pixel should be mostly red, got {left:?}");
    assert!(left[1] < 25, "left pixel green channel should be low, got {left:?}");

    let right = surface.get_pixel(99, 5);
    assert!(right[1] > 230, "right pixel should be mostly green, got {right:?}");
    assert!(right[0] < 25, "right pixel red channel should be low, got {right:?}");

    let mid = surface.get_pixel(50, 5);
    assert!(
        (mid[0] as i32 - 127).abs() < 30 && (mid[1] as i32 - 127).abs() < 30,
        "midpoint should be ~50/50 red/green, got {mid:?}"
    );
}

/// #2986: CSS mixes gradient stops premultiplied, so a `transparent`
/// end adds coverage and no black. `transparent → rgb(51,102,204)` over
/// white is rgb(152, 178, 229) at x=50 in Chrome; mixing straight alpha
/// drew about rgb(139, 152, 178).
#[test]
fn regression_2986_gradient_from_transparent_is_not_darkened() {
    let mut backend = CpuBackend::new(100, 10);
    backend.set_clear_color([255, 255, 255, 255]);
    let a11y = AccessibilityProps::default();
    let root = backend.create_view(&a11y);
    backend.apply_style(
        &root,
        &style_with(|s| {
            s.width = Some(Tokenized::Literal(Length::Px(100.0)));
            s.height = Some(Tokenized::Literal(Length::Px(10.0)));
            s.background_gradient = Some(Gradient {
                kind: GradientKind::Linear { angle_deg: 90.0 },
                stops: vec![
                    GradientStop { offset: 0.0, color: runtime_shared::Color("transparent".into()).into() },
                    GradientStop { offset: 1.0, color: runtime_shared::Color("rgb(51, 102, 204)".into()).into() },
                ],
            });
        }),
    );
    backend.finish(root);

    let mut surface = MemSurface::new(100, 10);
    backend.render(&mut surface);

    let mid = surface.get_pixel(50, 5);
    let want = [152, 178, 229];
    let off = (0..3).map(|k| (mid[k] as i32 - want[k]).abs()).max().unwrap();
    assert!(off <= 3, "midpoint drew {mid:?}, the browser draws {want:?}");
}

#[test]
fn radial_gradient_interpolates_with_distance_from_center() {
    let mut backend = CpuBackend::new(40, 40);
    backend.set_clear_color([0, 0, 0, 255]);
    let a11y = AccessibilityProps::default();
    let root = backend.create_view(&a11y);
    backend.apply_style(
        &root,
        &style_with(|s| {
            s.width = Some(Tokenized::Literal(Length::Px(40.0)));
            s.height = Some(Tokenized::Literal(Length::Px(40.0)));
            // White center → black edge.
            s.background_gradient = Some(Gradient {
                kind: GradientKind::Radial {
                    center: (0.5, 0.5),
                    radius: 1.0,
                    extent: RadialExtent::ClosestSide,
                },
                stops: vec![
                    GradientStop {
                        offset: 0.0,
                        color: runtime_shared::Color("rgb(255, 255, 255)".into()).into(),
                    },
                    GradientStop { offset: 1.0, color: runtime_shared::Color("rgb(0, 0, 0)".into()).into() },
                ],
            });
        }),
    );
    backend.finish(root);

    let mut surface = MemSurface::new(40, 40);
    backend.render(&mut surface);

    // Center pixel should be nearly white.
    let center = surface.get_pixel(20, 20);
    assert!(center[0] > 240, "center should be near-white, got {center:?}");

    // Far corner is OUTSIDE the closest-side radius (radius = 20px;
    // corner is at distance sqrt(20^2 + 20^2) ≈ 28px). Sample stops
    // clamp to the last stop, so it'll be (near) black.
    let corner = surface.get_pixel(39, 39);
    assert!(corner[0] < 30, "corner should be near-black, got {corner:?}");
}

#[test]
fn animated_gradient_stop_color_overrides_static() {
    let mut backend = CpuBackend::new(20, 10);
    backend.set_clear_color([0, 0, 0, 255]);
    let a11y = AccessibilityProps::default();
    let root = backend.create_view(&a11y);
    backend.apply_style(
        &root,
        &style_with(|s| {
            s.width = Some(Tokenized::Literal(Length::Px(20.0)));
            s.height = Some(Tokenized::Literal(Length::Px(10.0)));
            // Both stops red — uniform fill.
            s.background_gradient = Some(Gradient {
                kind: GradientKind::Linear { angle_deg: 90.0 },
                stops: vec![
                    GradientStop { offset: 0.0, color: runtime_shared::Color("rgb(255, 0, 0)".into()).into() },
                    GradientStop { offset: 1.0, color: runtime_shared::Color("rgb(255, 0, 0)".into()).into() },
                ],
            });
        }),
    );
    // Animate stop 1 (the right side) to blue.
    backend.set_animated_color(&root, AnimProp::GradientStopColor(1), [0.0, 0.0, 1.0, 1.0]);
    backend.finish(root);

    let mut surface = MemSurface::new(20, 10);
    backend.render(&mut surface);

    // Left edge stays red, right edge becomes blue.
    let left = surface.get_pixel(0, 5);
    let right = surface.get_pixel(19, 5);
    assert!(left[0] > 230 && left[2] < 25, "left should be red, got {left:?}");
    assert!(right[2] > 230 && right[0] < 25, "right should be blue, got {right:?}");
}

#[test]
fn opacity_zero_skips_paint() {
    let mut backend = CpuBackend::new(10, 10);
    backend.set_clear_color([0, 0, 0, 255]);
    let a11y = AccessibilityProps::default();
    let root = backend.create_view(&a11y);
    backend.apply_style(
        &root,
        &style_with(|s| {
            s.background = Some(Tokenized::Literal("rgb(255, 0, 0)".into()));
            s.width = Some(Tokenized::Literal(Length::Px(10.0)));
            s.height = Some(Tokenized::Literal(Length::Px(10.0)));
            s.opacity = Some(Tokenized::Literal(0.0));
        }),
    );
    backend.finish(root);

    let mut surface = MemSurface::new(10, 10);
    backend.render(&mut surface);
    // The red should be entirely suppressed — the framebuffer
    // remains at the clear color.
    assert_eq!(surface.get_pixel(5, 5), [0, 0, 0, 255]);
}

#[test]
fn surface_present_is_called_once_per_render() {
    // A `Surface` impl that counts present calls — proves the
    // backend invokes `present` at the right cadence (once per
    // render, no extras).
    struct CountingSurface {
        inner: MemSurface,
        present_count: u32,
    }
    impl Surface for CountingSurface {
        fn width(&self) -> u32 { self.inner.width() }
        fn height(&self) -> u32 { self.inner.height() }
        fn put_pixel(&mut self, x: u32, y: u32, rgba: [u8; 4]) {
            self.inner.put_pixel(x, y, rgba);
        }
        fn present(&mut self) { self.present_count += 1; }
    }

    let mut backend = CpuBackend::new(4, 4);
    let mut surface = CountingSurface {
        inner: MemSurface::new(4, 4),
        present_count: 0,
    };
    backend.render(&mut surface);
    backend.render(&mut surface);
    backend.render(&mut surface);
    assert_eq!(surface.present_count, 3);
}

// ---------------------------------------------------------------------------
// max_lines — one line cut at the box width with "…"
// ---------------------------------------------------------------------------

/// A 160×8 white surface with one black text in an 80px (ten-glyph) box,
/// styled with `max_lines`. Returns the backend + text node so a test can
/// restyle and render again.
fn limited_text_scene(content: &str, max_lines: Option<u32>) -> (CpuBackend, crate::CpuNode) {
    let mut backend = CpuBackend::new(160, 8);
    backend.set_clear_color([255, 255, 255, 255]);
    let a11y = AccessibilityProps::default();
    let mut root = backend.create_view(&a11y);
    backend.apply_style(
        &root,
        &style_with(|s| {
            s.width = Some(Tokenized::Literal(Length::Px(160.0)));
            s.height = Some(Tokenized::Literal(Length::Px(8.0)));
        }),
    );
    let text = backend.create_text(content, &a11y);
    backend.apply_style(&text, &text_style(max_lines));
    backend.insert(&mut root, text);
    backend.finish(root);
    (backend, text)
}

fn text_style(max_lines: Option<u32>) -> Rc<StyleRules> {
    style_with(|s| {
        s.color = Some(Tokenized::Literal("rgb(0, 0, 0)".into()));
        s.width = Some(Tokenized::Literal(Length::Px(80.0)));
        s.height = Some(Tokenized::Literal(Length::Px(8.0)));
        s.max_lines = max_lines;
    })
}

fn frame(backend: &mut CpuBackend) -> Vec<u8> {
    let mut surface = MemSurface::new(160, 8);
    backend.render(&mut surface);
    surface.pixels().to_vec()
}

#[test]
fn truncate_line_cuts_with_an_ellipsis_only_when_the_line_overflows() {
    use crate::truncate_line;
    assert_eq!(truncate_line("HELLO WORLD AGAIN", 10), "HELLO WOR\u{2026}");
    // A cut right after a word gap trims the space: `word…`, not `word …`.
    assert_eq!(truncate_line("HELLO WORLD", 7), "HELLO\u{2026}");
    assert_eq!(truncate_line("SHORT", 10), "SHORT");
    assert_eq!(truncate_line("EXACTLY10!", 10), "EXACTLY10!");
    // Newlines collapse like CSS `white-space: nowrap`.
    assert_eq!(truncate_line("A\nB", 10), "A B");
    assert_eq!(truncate_line("ANYTHING", 0), "");
}

#[test]
fn ellipsis_has_its_own_glyph_not_tofu() {
    use crate::font_8x8::{glyph_for, ELLIPSIS};
    assert_ne!(glyph_for(ELLIPSIS), glyph_for('\u{2603}'), "… must not render as tofu");
}

/// `max_lines: 1` on a text wider than its box paints exactly what the
/// pre-cut string `HELLO WOR…` paints — nothing past the 80px box.
#[test]
fn max_lines_one_paints_the_line_cut_with_an_ellipsis() {
    let (mut limited, _) = limited_text_scene("HELLO WORLD AGAIN", Some(1));
    let (mut expected, _) = limited_text_scene("HELLO WOR\u{2026}", None);
    let got = frame(&mut limited);
    assert_eq!(got, frame(&mut expected));
    // Nothing right of the box: the unlimited text would run to x = 136.
    for x in 80..160 {
        for y in 0..8 {
            let i = ((y * 160 + x) * 4) as usize;
            assert_eq!(&got[i..i + 4], &[255, 255, 255, 255], "pixel ({x},{y}) painted");
        }
    }
}

/// `None` and `Some(0)` mean no limit: the line runs past its box as before.
#[test]
fn max_lines_none_or_zero_paints_the_full_line() {
    let (mut unlimited, _) = limited_text_scene("HELLO WORLD AGAIN", None);
    let (mut zero, _) = limited_text_scene("HELLO WORLD AGAIN", Some(0));
    let full = frame(&mut unlimited);
    assert_eq!(full, frame(&mut zero));
    let (mut cut, _) = limited_text_scene("HELLO WORLD AGAIN", Some(1));
    assert_ne!(full, frame(&mut cut), "the limit must change the paint");
}

/// A restyle that drops `max_lines` draws the whole line again.
#[test]
fn restyle_without_max_lines_restores_the_full_line() {
    let (mut backend, text) = limited_text_scene("HELLO WORLD AGAIN", Some(1));
    let cut = frame(&mut backend);
    backend.apply_style(&text, &text_style(None));
    let restored = frame(&mut backend);
    let (mut unlimited, _) = limited_text_scene("HELLO WORLD AGAIN", None);
    assert_ne!(cut, restored);
    assert_eq!(restored, frame(&mut unlimited));
}
