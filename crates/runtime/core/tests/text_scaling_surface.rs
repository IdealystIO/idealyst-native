//! The text-size surface is reachable from `runtime_core` alone, and
//! `font_scale` is an ordinary `stylesheet!` property (the macro passes it
//! through `__rule`, so `FontScale::Max(m)` / `FontScale::Fixed` need no
//! wrapping).

use runtime_core::*;

stylesheet! {
    TabLabelSheet<()> {
        base(_t) {
            font_size: 11.0,
            font_scale: FontScale::Max(1.3),
        }
    }
}

stylesheet! {
    ClockFaceSheet<()> {
        base(_t) {
            font_size: 64.0,
            font_scale: FontScale::Fixed,
        }
    }
}

#[test]
fn the_text_scaling_surface_is_nameable_from_runtime_core() {
    // Compile-time: each name resolves through `runtime_core`.
    let _: fn(TextScaling) = set_text_scaling;
    let _: fn() -> ReadSignal<TextScaler> = text_scale;
    let _: fn() -> ReadSignal<TextScaling> = text_scaling;
    let _: fn(f32, Option<FontScale>) -> f32 = scaled_font_size;
    assert_eq!(TextScaling::default(), TextScaling::follow());
    assert_eq!(TextScaling::follow().max, Some(2.0));
    assert!(TextScaler::NONE.is_identity());
    let _ = (TabLabelSheet, ClockFaceSheet);
}
