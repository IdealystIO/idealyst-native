//! The idealyst logo: a cursive "i" writes itself, a cube pops up on its
//! tail, crouches, and jumps to the top to become the dot.
//!
//! The stem is a one-path icon drawn by the stroke animation. The cube is a
//! rounded `view` moved by `AnimatedValue`s. Coordinates are on the logo's
//! 64-unit grid; `U` turns them into points.

use std::time::Duration;

use idea_theme::IdeaThemeRef;
use idealyst::animation::{AnimProp, KeyframesTo, SequenceFactory, SnapTo, TweenTo};
use idealyst::{
    after_ms_scoped, animated, component, component_styles, effect, reduce_motion, signal, timeline, ui, Easing,
    Element, FillRule, IconData, Overflow, Position, ReadSignal, Ref, Signal, ViewHandle,
};

use crate::theme::{mark, on_mark};

/// The tile's size, in points.
const SIZE: f32 = 28.0;
const U: f32 = SIZE / 64.0;
/// The cube's resting tilt, in degrees.
const TILT: f32 = 14.0;
/// Where the cube lands, on the grid.
const CUBE_TOP: f32 = 9.4;
/// Where the cube sits on the tail, from where it lands.
const TAIL_X: f32 = 7.4 * U;
const TAIL_Y: f32 = 20.2 * U;
/// Corners. They belong to the drawing, so they scale with it and not with
/// the theme's radii.
const TILE_CORNER: f32 = 14.0 * U;
const CUBE_CORNER: f32 = 2.4 * U;

// Milliseconds from when the intro starts.
const WRITE: u32 = 840;
const POP: u32 = WRITE - 40;
const CROUCH: u32 = POP + 240;
/// When the cube leaves the tail.
pub(crate) const LEAP: u32 = CROUCH + DOWN;

// How long each part of the jump takes, in milliseconds.
const DOWN: u32 = 180;
const RISE: u32 = 360;
const FALL: u32 = 240;
/// From leaving the tail to landing on the stem.
pub(crate) const IN_THE_AIR: u32 = RISE + FALL;

fn ms(n: u32) -> Duration {
    Duration::from_millis(u64::from(n))
}

/// The stem as one stroke. Icons are stroked 2 units wide, so a 19-unit box
/// gives the line its weight.
const STEM: IconData = IconData {
    view_box: (19, 19),
    paths: &["M6.65 9.03C7.9 8.97 9.08 8.43 9.92 7.72C9.86 9.98 8.31 12.77 9.2 14.25C9.92 15.26 11.58 14.37 12.59 12.94"],
    fill_rule: FillRule::NonZero,
    filled: false,
};

/// The logo's intro, and that of the name beside it.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Intro {
    /// Not started. A prerendered page stays here until the app runs.
    Waiting,
    Plays,
    /// The reader asked for less motion, so everything is just there.
    Skipped,
}

/// Starts an intro right after its component appears.
///
/// Whether the reader wants less motion is read then too: on the web the
/// first build still sees `false`.
pub(crate) fn intro() -> ReadSignal<Intro> {
    let intro = signal(Intro::Waiting);
    let less_motion = reduce_motion();
    after_ms_scoped(0, move || start(intro, less_motion));
    intro.read_only()
}

fn start(intro: Signal<Intro>, less_motion: ReadSignal<bool>) {
    intro.set(if less_motion.peek() { Intro::Skipped } else { Intro::Plays });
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
                left: 0.0,
                top: 0.0,
                width: SIZE,
                height: SIZE,
            }
        }
        // Laid out where it lands, and invisible until it pops up on the tail.
        slot cube {
            base(_t) {
                position: Position::Absolute,
                left: 33.0 * U,
                top: CUBE_TOP * U,
                width: 10.0 * U,
                height: 10.0 * U,
                border_radius: CUBE_CORNER,
                background: on_mark(),
                opacity: 0.0,
            }
        }
    }
}

/// Crouch, leap past the top, drop onto the stem, one small bounce.
fn jump_y() -> SequenceFactory<f32> {
    SequenceFactory::new()
        // A view scales about its center, so it sinks by half the height it
        // loses, to keep its foot on the tail.
        .then(TweenTo::new(TAIL_Y + 1.5 * U, ms(DOWN)).ease_in_out())
        .then(TweenTo::new(-7.0 * U, ms(RISE)).ease_out())
        .then(TweenTo::new(0.0, ms(FALL)).ease_in())
        .then(TweenTo::new(-2.2 * U, ms(120)).ease_out())
        .then(TweenTo::new(0.0, ms(120)).ease_in())
}

/// Hold through the crouch, then travel for as long as the cube is in the air.
fn in_the_air(from: f32, to: f32) -> SequenceFactory<f32> {
    SequenceFactory::new()
        .then(TweenTo::new(from, ms(DOWN)).linear())
        .then(TweenTo::new(to, ms(IN_THE_AIR)).linear())
}

/// One axis of the squash: `low` in the crouch, `high` on the way up.
fn squash(low: f32, high: f32) -> KeyframesTo<f32> {
    const LASTS: u32 = 420;
    KeyframesTo::new(ms(LASTS))
        .stop(0.0, 1.0)
        .stop(DOWN as f32 / LASTS as f32, low)
        .stop(0.68, high)
        .stop(1.0, 1.0)
        .curve(Easing::EaseInOut)
}

/// The logo's tile. Decoration: whatever holds it says what it is.
#[component]
pub(crate) fn Logo(#[prop(required)] intro: ReadSignal<Intro>) -> Element {
    let cube: Ref<ViewHandle> = Ref::new();

    let x = animated!(TAIL_X);
    let y = animated!(TAIL_Y);
    let turn = animated!(0.0_f32);
    let size = animated!(0.0_f32);
    let wide = animated!(1.0_f32);
    let tall = animated!(1.0_f32);
    let show = animated!(0.0_f32);

    x.bind(cube, AnimProp::TranslateX);
    y.bind(cube, AnimProp::TranslateY);
    turn.bind(cube, AnimProp::RotateZ);
    size.bind(cube, AnimProp::Scale);
    wide.bind(cube, AnimProp::ScaleX);
    tall.bind(cube, AnimProp::ScaleY);
    show.bind(cube, AnimProp::Opacity);

    effect!({
        match intro.get() {
            Intro::Waiting => {}
            Intro::Plays => timeline! {
                POP => {
                    show: SnapTo::new(1.0),
                    size: KeyframesTo::new(ms(220)).stop(0.0, 0.0).stop(0.55, 1.15).stop(1.0, 1.0),
                },
                CROUCH => {
                    y: jump_y(),
                    x: in_the_air(TAIL_X, 0.0),
                    turn: in_the_air(0.0, 360.0 + TILT),
                    wide: squash(1.18, 0.9),
                    tall: squash(0.7, 1.12),
                },
            },
            Intro::Skipped => {
                x.animate(SnapTo::new(0.0));
                y.animate(SnapTo::new(0.0));
                turn.animate(SnapTo::new(TILT));
                size.animate(SnapTo::new(1.0));
                show.animate(SnapTo::new(1.0));
            }
        }
    });

    ui! {
        view(style = LogoStyles::tile(), a11y_hidden = true) {
            view(style = LogoStyles::stem()) {
                match intro.get() {
                    Intro::Waiting => {}
                    Intro::Plays => {
                        icon(data = STEM, size = SIZE, color = || on_mark().resolve(), draw_in = (WRITE, Easing::EaseInOut))
                    }
                    Intro::Skipped => { icon(data = STEM, size = SIZE, color = || on_mark().resolve()) }
                }
            }
            view(style = LogoStyles::cube(), bind = cube) {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use idealyst::animation::AnimatorFactory;
    use idealyst::runtime_vocabulary::backend::runtime_shared::app_state::{set_overrides, Overrides};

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

    /// On the web the setting arrives after the first build.
    #[test]
    fn regression_less_motion_reported_after_the_first_build_skips_the_intro() {
        let started = |less: bool| {
            set_overrides(Overrides { reduce_motion: Some(false), ..Default::default() });
            let world = idealyst::__World::new();
            let (intro, less_motion) = world.enter(|| (signal(Intro::Waiting), reduce_motion()));
            set_overrides(Overrides { reduce_motion: Some(less), ..Default::default() });
            world.flush();
            // Timers don't run here, and this is what the first one does.
            world.enter(|| start(intro, less_motion));
            world.flush();
            set_overrides(Overrides::default());
            intro.peek()
        };
        assert_eq!(started(false), Intro::Plays);
        assert_eq!(started(true), Intro::Skipped);
    }

    #[test]
    fn the_cube_lands_on_top_tilted() {
        assert!(run(TAIL_Y, jump_y()).last().unwrap().abs() < 1e-3);
        assert!(run(TAIL_X, in_the_air(TAIL_X, 0.0)).last().unwrap().abs() < 1e-3);
        let turn = *run(0.0, in_the_air(0.0, 360.0 + TILT)).last().unwrap();
        assert!((turn - 374.0).abs() < 1e-3);
        assert!((run(1.0, squash(0.7, 1.12)).last().unwrap() - 1.0).abs() < 1e-3);
    }

    #[test]
    fn the_cube_goes_down_then_over_the_top_inside_the_tile() {
        let y = run(TAIL_Y, jump_y());
        let low = y.iter().cloned().fold(f32::MIN, f32::max);
        let high = y.iter().cloned().fold(f32::MAX, f32::min);
        assert!(low > TAIL_Y, "no crouch");
        assert!(high < -5.0 * U, "no leap: {high}");
        assert!(CUBE_TOP * U + high >= 0.0, "leaves the tile: {high}");
    }

    #[test]
    fn it_waits_for_the_crouch_before_moving_sideways() {
        for v in run(TAIL_X, in_the_air(TAIL_X, 0.0)).iter().take(10) {
            assert!((v - TAIL_X).abs() < 1e-3);
        }
    }
}
