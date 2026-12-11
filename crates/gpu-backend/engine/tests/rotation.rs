//! A rotated view turns its whole subtree on the GPU engine, as a CSS
//! `rotate` does on web: its children's boxes, borders and icon strokes
//! are carried round the view's centre, for an animated `RotateZ` and a
//! static `Transform::Rotate` alike.
//!
//! Requires a usable wgpu adapter (Metal on macOS); with none the tests skip.
//!
//! Run with: `cargo test -p render-wgpu --features headless --test rotation`

#![cfg(feature = "headless")]

use std::cell::RefCell;
use std::rc::Rc;

use render_wgpu::headless::Screenshotter;
use runtime_scene::Element;
use runtime_shared::animation::AnimProp;
use runtime_shared::{Color, FillRule, IconData, Length, StyleRules, Tokenized, Transform, ViewHandle};

const SIDE: u32 = 60;
/// The rotated view: `BOX` points square at (`INSET`, `INSET`).
const INSET: f32 = 10.0;
const BOX: f32 = 40.0;
/// A horizontal stroke across the top of the icon's 24-unit viewBox.
const TOP_LINE: &[&str] = &["M4 4L20 4"];

fn px(v: f32) -> Option<Tokenized<Length>> {
    Some(Tokenized::Literal(Length::Px(v)))
}

fn color(hex: &str) -> Option<Tokenized<Color>> {
    Some(Tokenized::Literal(Color(hex.into())))
}

fn try_screenshotter() -> Option<Screenshotter> {
    match Screenshotter::new(SIDE, SIDE) {
        Ok(s) => Some(s),
        Err(e) => {
            eprintln!("[rotation] skipping — no usable wgpu adapter: {e}");
            None
        }
    }
}

/// A white page holding the `BOX`-square view at (`INSET`, `INSET`), styled
/// `view_style`, with `child` inside it.
fn page(view_style: StyleRules, child: Element, handle: Rc<RefCell<Option<ViewHandle>>>) -> Element {
    runtime_vocabulary::view()
        .style(StyleRules {
            width: Some(Tokenized::Literal(Length::Percent(100.0))),
            height: Some(Tokenized::Literal(Length::Percent(100.0))),
            background: color("#ffffff"),
            padding_top: px(INSET),
            padding_left: px(INSET),
            align_items: Some(runtime_shared::AlignItems::FlexStart),
            ..Default::default()
        })
        .child(
            runtime_vocabulary::view()
                .style(StyleRules { width: px(BOX), height: px(BOX), ..view_style })
                .on_handle(move |h| *handle.borrow_mut() = Some(h))
                .child(child)
                .build(),
        )
        .build()
}

/// A black icon filling the view, its stroke along the top.
fn top_line_icon() -> Element {
    let data = IconData { view_box: (24, 24), paths: TOP_LINE, fill_rule: FillRule::NonZero, filled: false };
    runtime_vocabulary::builders::icon()
        .data(data)
        .color(Color("#000000".into()))
        .style(StyleRules { width: px(BOX), height: px(BOX), ..Default::default() })
        .build()
}

/// The red channel at (`x`, `y`) points (scale 1).
fn red_at(rgba: &[u8], x: u32, y: u32) -> u8 {
    rgba[((y * SIDE + x) * 4) as usize]
}

fn inked(rgba: &[u8], x: u32, y: u32) -> bool {
    red_at(rgba, x, y) < 128
}

/// Where the icon's stroke is: the top middle of the view unturned; its
/// right middle once turned a quarter clockwise round the view's centre.
const TOP_MIDDLE: (u32, u32) = (30, 16);
const RIGHT_MIDDLE: (u32, u32) = (43, 30);

/// #2984: an `AnimatedValue` on `RotateZ` bound to a view (idea-ui's
/// `Select` chevron, ade's fold chevrons) turned nothing on the GPU host —
/// the rotation landed only on the view's own (invisible) rect, and the
/// icon inside it drew unturned. A quarter turn now carries the icon's
/// stroke from the view's top to its right side.
#[test]
fn regression_gpu_rotate_z_did_not_turn_a_views_children() {
    let Some(mut shot) = try_screenshotter() else { return };
    let handle: Rc<RefCell<Option<ViewHandle>>> = Rc::default();
    let h = handle.clone();
    let _app = render_wgpu::newcore::start(shot.backend(), |_| {}, move || {
        page(StyleRules::default(), top_line_icon(), h)
    });
    let before = shot.capture_rgba();
    assert!(inked(&before, TOP_MIDDLE.0, TOP_MIDDLE.1), "unturned: the stroke runs along the top");
    assert!(!inked(&before, RIGHT_MIDDLE.0, RIGHT_MIDDLE.1));

    handle.borrow().as_ref().expect("view handle").set_animated_f32(AnimProp::RotateZ, 90.0);
    let after = shot.capture_rgba();
    assert!(inked(&after, RIGHT_MIDDLE.0, RIGHT_MIDDLE.1), "a quarter turn carries the stroke to the right side");
    assert!(!inked(&after, TOP_MIDDLE.0, TOP_MIDDLE.1), "…and off the top");
}

/// A static `Transform::Rotate` turns the subtree the same way: a red bar
/// along the view's top lands down its right side. (The wgpu backend
/// dropped static rotations.)
#[test]
fn static_rotate_turns_a_views_children() {
    let Some(mut shot) = try_screenshotter() else { return };
    let bar = runtime_vocabulary::view()
        .style(StyleRules { width: px(BOX), height: px(6.0), background: color("#ff0000"), ..Default::default() })
        .build();
    let turned = StyleRules { transform: Some(vec![Transform::Rotate(90.0)]), ..Default::default() };
    let _app = render_wgpu::newcore::start(shot.backend(), |_| {}, move || page(turned, bar, Rc::default()));
    let rgba = shot.capture_rgba();
    let pixel = |x: u32, y: u32| {
        let i = ((y * SIDE + x) * 4) as usize;
        [rgba[i], rgba[i + 1], rgba[i + 2]]
    };
    let [r, g, b] = pixel(47, 30);
    assert!(r > 200 && g < 60 && b < 60, "the bar runs down the right side: ({r},{g},{b})");
    let [r, g, b] = pixel(30, 12);
    assert!(r > 200 && g > 200 && b > 200, "…not along the top: ({r},{g},{b})");
}
