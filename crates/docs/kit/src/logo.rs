//! The idealyst logo: an "i" whose dot springs off and lands beside the stem,
//! tilted. It plays when it appears, and again when it is pointed at.
//!
//! Every part is a rounded `view` moved by `AnimatedValue`s. Coordinates are
//! on the logo's 64-unit grid; `U` turns them into points.

use std::time::Duration;

use idea_theme::IdeaThemeRef;
use idealyst::animation::{AnimProp, KeyframesTo, SequenceFactory, SnapTo, TweenTo, Wait};
use idealyst::{
    animated, component, component_styles, reduce_motion, ui, untrack, Easing, Element, Overflow, Position, Ref,
    ViewHandle,
};

use crate::theme::{mark, on_mark};

/// The tile's size, in points.
const SIZE: f32 = 28.0;
const U: f32 = SIZE / 64.0;
/// The dot's resting tilt, in degrees.
const TILT: f32 = 14.0;
/// The stem's height, on the grid.
const STEM_H: f32 = 26.4;
/// The dot's top while it sits straight on the stem, on the grid.
const DOT_TOP: f32 = 10.2;
/// Where the dot lands, from sitting straight on the stem.
const HOP_X: f32 = 5.6;
const HOP_Y: f32 = -1.6;
/// Corners. They belong to the drawing, so they scale with it and not with
/// the theme's radii.
const TILE_CORNER: f32 = 14.0 * U;
const STEM_CORNER: f32 = 1.8 * U;
const DOT_CORNER: f32 = 2.6 * U;

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

component_styles! {
    pub(crate) Logo<IdeaThemeRef> {
        slot tile {
            base(_t) {
                // The parts are placed against this box.
                position: Position::Relative,
                width: SIZE,
                height: SIZE,
                flex_shrink: 0.0,
                border_radius: TILE_CORNER,
                background: mark(),
                overflow: Overflow::Hidden,
            }
        }
        slot stem {
            base(_t) {
                position: Position::Absolute,
                left: 24.6 * U,
                top: 26.6 * U,
                width: 13.8 * U,
                height: STEM_H * U,
                border_radius: STEM_CORNER,
                background: on_mark(),
            }
        }
        // Laid out sitting straight on the stem, so the first frame, and a
        // page read before the app runs, show an ordinary "i".
        slot dot {
            base(_t) {
                position: Position::Absolute,
                left: 25.0 * U,
                top: DOT_TOP * U,
                width: 13.0 * U,
                height: 13.0 * U,
                border_radius: DOT_CORNER,
                background: on_mark(),
            }
        }
    }
}

/// Squash, stretch, settle.
fn stem_scale() -> KeyframesTo<f32> {
    KeyframesTo::new(ms(560))
        .stop(0.0, 1.0)
        .stop(0.36, 0.84)
        .stop(0.64, 1.05)
        .stop(1.0, 1.0)
        .curve(Easing::EaseInOut)
}

/// A view scales about its center, so this moves the stem by half of what it
/// lost, to keep its foot on the ground.
fn stem_shift() -> KeyframesTo<f32> {
    let mut shift = stem_scale();
    for (_, v) in shift.stops.iter_mut() {
        *v = STEM_H * (1.0 - *v) / 2.0 * U;
    }
    shift
}

/// Down with the squash, up, fall, one small bounce.
fn hop_y() -> SequenceFactory<f32> {
    SequenceFactory::new()
        .then(TweenTo::new(4.2 * U, ms(200)).ease_in_out())
        .then(TweenTo::new(-8.2 * U, ms(400)).ease_out())
        .then(TweenTo::new(HOP_Y * U, ms(360)).ease_in())
        .then(TweenTo::new((HOP_Y - 2.0) * U, ms(130)).ease_out())
        .then(TweenTo::new(HOP_Y * U, ms(130)).ease_in())
}

fn after_squash(to: f32) -> SequenceFactory<f32> {
    SequenceFactory::new().then(Wait::new(ms(200))).then(TweenTo::new(to, ms(760)).linear())
}

/// The logo's tile. Decoration: whatever holds it says what it is.
#[component]
pub(crate) fn Logo() -> Element {
    let stem: Ref<ViewHandle> = Ref::new();
    let dot: Ref<ViewHandle> = Ref::new();

    let scale = animated!(1.0_f32);
    let shift = animated!(0.0_f32);
    let x = animated!(0.0_f32);
    let y = animated!(0.0_f32);
    let turn = animated!(0.0_f32);

    scale.bind(stem, AnimProp::ScaleY);
    shift.bind(stem, AnimProp::TranslateY);
    x.bind(dot, AnimProp::TranslateX);
    y.bind(dot, AnimProp::TranslateY);
    turn.bind(dot, AnimProp::RotateZ);

    let play = move || {
        if untrack(|| reduce_motion().get()) {
            x.animate(SnapTo::new(HOP_X * U));
            y.animate(SnapTo::new(HOP_Y * U));
            turn.animate(SnapTo::new(TILT));
            return;
        }
        // Back to a plain "i", then go.
        x.set(0.0);
        y.set(0.0);
        turn.set(0.0);
        scale.animate(stem_scale());
        shift.animate(stem_shift());
        x.animate(after_squash(HOP_X * U));
        y.animate(hop_y());
        turn.animate(after_squash(360.0 + TILT));
    };
    play();

    ui! {
        view(style = LogoStyles::tile(), a11y_hidden = true, on_hover = move |over: bool| if over { play() }) {
            view(style = LogoStyles::stem(), bind = stem) {}
            view(style = LogoStyles::dot(), bind = dot) {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use idealyst::animation::AnimatorFactory;

    /// Runs a factory at 60 frames a second, and returns every value.
    fn run<F: AnimatorFactory<f32>>(from: f32, factory: F) -> Vec<f32> {
        let mut animator = factory.build(from, 0.0);
        let mut out = vec![from];
        for _ in 0..600 {
            let sample = animator.sample(Duration::from_micros(16_667));
            out.push(sample.value);
            if sample.finished {
                return out;
            }
        }
        panic!("never finished");
    }

    #[test]
    fn the_dot_lands_tilted_beside_the_stem() {
        let y = run(0.0, hop_y());
        assert!((y.last().unwrap() - HOP_Y * U).abs() < 1e-3);
        let apex = y.iter().cloned().fold(f32::MAX, f32::min);
        assert!(DOT_TOP * U + apex >= 0.0, "it leaves the tile: {apex}");
        assert!((run(0.0, after_squash(HOP_X * U)).last().unwrap() - HOP_X * U).abs() < 1e-3);
        assert!((run(0.0, after_squash(360.0 + TILT)).last().unwrap() - 374.0).abs() < 1e-3);
    }

    #[test]
    fn the_stem_keeps_its_foot_down() {
        for (scale, shift) in run(1.0, stem_scale()).iter().zip(run(0.0, stem_shift())) {
            let foot = STEM_H * U / 2.0 * scale + shift;
            assert!((foot - STEM_H * U / 2.0).abs() < 1e-3, "its foot moved: {foot}");
        }
    }
}
