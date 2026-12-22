//! An icon's and a spinner's tint from their OWN style's `color`
//! (`runtime_shared::glyph_tint`), in rendered pixels.
//!
//! REGRESSION: the renderer handed the skin only a spinner's `color` prop, so
//! a sheet's `color` never reached it and the spinner kept the skin's own
//! colour. The icon already painted `color.unwrap_or(style colour)`; it is
//! pinned here too, so the two glyphs keep one rule.
//!
//! A signal flips the style, so a style that drops its colour runs the real
//! reactive path. Skips without a wgpu adapter, like `headless_screenshot.rs`.
//! Run with: `cargo test -p render-wgpu --features headless --test glyph_tint`

#![cfg(feature = "headless")]

use std::cell::Cell;
use std::rc::Rc;

use render_wgpu::headless::Screenshotter;
use runtime_scene::Element;
use runtime_shared::primitives::activity_indicator::ActivityIndicatorSize;
use runtime_shared::{Color, FillRule, IconData, Length, StyleRules, Tokenized};

const SIDE: u32 = 48;
const ICON: IconData = IconData { view_box: (24, 24), paths: &["M2 2 L22 22", "M22 2 L2 22"], fill_rule: FillRule::NonZero, filled: false };

fn sheet(color: Option<&str>) -> StyleRules {
    let px = |v| Some(Tokenized::Literal(Length::Px(v)));
    StyleRules {
        width: px(32.0),
        height: px(32.0),
        color: color.map(|c| Tokenized::Literal(Color(c.into()))),
        ..Default::default()
    }
}

/// Pixels that are clearly red.
fn red_pixels(rgba: &[u8]) -> usize {
    rgba.chunks(4).filter(|p| p[0] > 180 && p[1] < 90 && p[2] < 90).count()
}

/// Mount the glyph `build` makes with a style flipped through `steps`, and
/// return the red pixel count after each step. `None` without an adapter.
fn red_after(steps: &[Option<&'static str>], build: impl Fn(Rc<dyn Fn() -> StyleRules>) -> Element + 'static) -> Option<Vec<usize>> {
    let mut shot = match Screenshotter::new(SIDE, SIDE) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("[glyph_tint] skipping, no usable wgpu adapter: {e}");
            return None;
        }
    };
    let slot: Rc<Cell<Option<runtime_world::Signal<Option<&'static str>>>>> = Rc::new(Cell::new(None));
    let slot_in = slot.clone();
    let first = steps[0];
    let _app = render_wgpu::newcore::start(shot.backend(), |_| {}, move || {
        let color = runtime_world::signal(first);
        slot_in.set(Some(color));
        build(Rc::new(move || sheet(color.get())))
    });
    let color = slot.get().expect("the build ran");
    let mut out = Vec::new();
    for step in steps {
        color.set(*step);
        render_wgpu::newcore::flush_sync();
        out.push(red_pixels(&shot.capture_rgba()));
    }
    Some(out)
}

#[test]
fn regression_gpu_spinner_ignored_its_own_sheet_color() {
    let Some(red) = red_after(&[None, Some("#ff0000"), None], |style| {
        runtime_vocabulary::builders::activity_indicator()
            .size(ActivityIndicatorSize::Large)
            .style(move || style())
            .build()
    }) else {
        return;
    };
    assert_eq!(red[0], 0, "the skin's own spinner is not red");
    assert!(red[1] > 0, "the sheet's colour tints the spinner");
    assert_eq!(red[2], 0, "a style without a colour restores the skin's");
}

#[test]
fn gpu_spinner_prop_beats_its_sheet() {
    let Some(red) = red_after(&[Some("#ff0000")], |style| {
        runtime_vocabulary::builders::activity_indicator()
            .size(ActivityIndicatorSize::Large)
            .color(Color("#0000ff".into()))
            .style(move || style())
            .build()
    }) else {
        return;
    };
    assert_eq!(red[0], 0, "the prop owns the tint");
}

#[test]
fn gpu_icon_takes_its_own_sheet_color() {
    let Some(red) = red_after(&[None, Some("#ff0000"), None], |style| {
        runtime_vocabulary::builders::icon().data(ICON).style(move || style()).build()
    }) else {
        return;
    };
    assert_eq!(red[0], 0, "the default icon is not red");
    assert!(red[1] > 0, "the sheet's colour tints the icon");
    assert_eq!(red[2], 0, "a style without a colour restores the default");
}
