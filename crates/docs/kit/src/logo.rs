//! The idealyst logo: a cube writes a cursive "i", then jumps up from the end
//! of the line to become its dot.
//!
//! The stem is a one-path icon drawn by the stroke animation. The cube is a
//! rounded `view` that follows the same path on the same clock and easing, so
//! it always covers the tip of the line. Coordinates are on the logo's
//! 64-unit grid; `U` turns them into points.

use std::time::Duration;

use idea_theme::IdeaThemeRef;
use idealyst::animation::{apply_easing, AnimProp, KeyframesTo, SequenceFactory, SnapTo, TweenTo};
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
/// Where the cube lands, and its side, on the grid.
const CUBE_LEFT: f32 = 33.0;
const CUBE_TOP: f32 = 9.4;
const CUBE: f32 = 10.0;

/// Points along the stem at equal distances: offset from where the cube lands,
/// on the grid, and the line's direction there in degrees.
///
/// A square looks the same every quarter turn, so the directions are unwrapped
/// by quarter turns and smoothed. The cube leans through the sharp corner at
/// the top of the stem instead of snapping round it, and only ever turns one
/// way. The table is made from [`STEM`], so it changes with it.
const PEN: [(f32, f32, f32); 33] = [
    (-15.60, 16.00, -8.0),
    (-14.09, 15.86, -10.0),
    (-12.59, 15.59, -14.0),
    (-11.13, 15.19, -18.0),
    (-9.70, 14.68, -22.0),
    (-8.32, 14.05, -27.0),
    (-6.99, 13.32, -35.0),
    (-5.72, 12.48, -46.0),
    (-4.60, 11.69, -61.0),
    (-4.71, 13.21, -73.0),
    (-4.91, 14.71, -78.0),
    (-5.19, 16.21, -79.0),
    (-5.52, 17.69, -77.0),
    (-5.87, 19.16, -76.0),
    (-6.25, 20.64, -76.0),
    (-6.63, 22.11, -76.0),
    (-7.00, 23.58, -77.0),
    (-7.34, 25.06, -79.0),
    (-7.63, 26.55, -82.0),
    (-7.84, 28.05, -86.0),
    (-7.93, 29.57, -92.0),
    (-7.84, 31.08, -102.0),
    (-7.49, 32.56, -115.0),
    (-6.78, 33.89, -134.0),
    (-5.57, 34.78, -155.0),
    (-4.08, 35.06, -175.0),
    (-2.59, 34.81, -192.0),
    (-1.18, 34.24, -204.0),
    (0.12, 33.47, -213.0),
    (1.33, 32.55, -219.0),
    (2.45, 31.52, -224.0),
    (3.47, 30.40, -227.0),
    (4.40, 29.20, -230.0),
];
/// Square to the page for the crouch: the next quarter turn on.
const FLAT: f32 = -270.0;
/// Almost a full turn further. It looks like [`TILT`], a whole number of
/// quarter turns away.
const LANDED: f32 = FLAT - 360.0 + TILT;

/// Corners. They belong to the drawing, so they scale with it and not with
/// the theme's radii.
const TILE_CORNER: f32 = 14.0 * U;
const CUBE_CORNER: f32 = 2.4 * U;

/// How long writing the stem takes, in milliseconds.
const WRITE: u32 = 1000;
const WRITE_EASING: Easing = Easing::EaseInOut;
// And each part of the jump after it.
const DOWN: u32 = 170;
const RISE: u32 = 370;
const FALL: u32 = 230;
/// When the cube leaves the line, from when the intro starts.
pub(crate) const LEAP: u32 = WRITE + DOWN;
/// From leaving the line to landing on the stem.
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
        // Laid out where it lands, and invisible until it starts to write.
        slot cube {
            base(_t) {
                position: Position::Absolute,
                left: CUBE_LEFT * U,
                top: CUBE_TOP * U,
                width: CUBE * U,
                height: CUBE * U,
                border_radius: CUBE_CORNER,
                background: on_mark(),
                opacity: 0.0,
            }
        }
    }
}

/// The pen after `done` (0 to 1) of the line: x and y in points, and its angle.
fn pen(done: f32) -> (f32, f32, f32) {
    let at = done.clamp(0.0, 1.0) * (PEN.len() - 1) as f32;
    let i = (at as usize).min(PEN.len() - 2);
    let (a, b, f) = (PEN[i], PEN[i + 1], at - i as f32);
    let mix = |a: f32, b: f32| a + (b - a) * f;
    (mix(a.0, b.0) * U, mix(a.1, b.1) * U, mix(a.2, b.2))
}

/// Follow the line. The easing is baked into the stops, to match `draw_in`.
fn write(axis: fn((f32, f32, f32)) -> f32) -> KeyframesTo<f32> {
    let last = PEN.len() - 1;
    (0..=last).fold(KeyframesTo::new(ms(WRITE)).curve(Easing::Linear), |line, i| {
        let t = i as f32 / last as f32;
        line.stop(t, axis(pen(apply_easing(t, WRITE_EASING))))
    })
}

/// Write, swing out clear of the stem, then come in over the top.
fn path_x() -> SequenceFactory<f32> {
    const OUT: u32 = 260;
    let end = pen(1.0).0;
    SequenceFactory::new()
        .then(write(|p| p.0))
        .then(TweenTo::new(end - 0.8 * U, ms(DOWN)).ease_in_out())
        .then(TweenTo::new(end + 4.4 * U, ms(OUT)).ease_out())
        .then(TweenTo::new(0.0, ms(IN_THE_AIR - OUT)).ease_in_out())
}

/// Write, crouch, leap past the top, drop onto the stem, one small bounce.
fn path_y() -> SequenceFactory<f32> {
    SequenceFactory::new()
        .then(write(|p| p.1))
        .then(TweenTo::new(pen(1.0).1 + 0.4 * U, ms(DOWN)).ease_in_out())
        .then(TweenTo::new(-7.0 * U, ms(RISE)).ease_out())
        .then(TweenTo::new(0.0, ms(FALL)).ease_in())
        .then(TweenTo::new(-2.2 * U, ms(120)).ease_out())
        .then(TweenTo::new(0.0, ms(120)).ease_in())
}

/// Turn with the line, square up in the crouch, keep turning in the air.
fn spin() -> SequenceFactory<f32> {
    SequenceFactory::new()
        .then(write(|p| p.2))
        .then(TweenTo::new(FLAT, ms(DOWN)).ease_in_out())
        .then(TweenTo::new(LANDED, ms(IN_THE_AIR)).linear())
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

    let (from_x, from_y, from_turn) = pen(0.0);
    let x = animated!(from_x);
    let y = animated!(from_y);
    let turn = animated!(from_turn);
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
            Intro::Plays => {
                // Now, with no timer, to leave on the same frame as the line.
                show.animate(SnapTo::new(1.0));
                size.animate(KeyframesTo::new(ms(230)).stop(0.0, 0.0).stop(0.6, 1.15).stop(1.0, 1.0));
                x.animate(path_x());
                y.animate(path_y());
                turn.animate(spin());
                timeline! {
                    WRITE => {
                        wide: squash(1.18, 0.9),
                        tall: squash(0.82, 1.14),
                    },
                }
            }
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
                        icon(data = STEM, size = SIZE, color = || on_mark().resolve(), draw_in = (WRITE, WRITE_EASING))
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
    fn the_cube_ends_on_top_tilted() {
        let (x, y, turn) = pen(0.0);
        assert!(run(x, path_x()).last().unwrap().abs() < 1e-3);
        assert!(run(y, path_y()).last().unwrap().abs() < 1e-3);
        let turn = *run(turn, spin()).last().unwrap();
        assert!(((turn - TILT) / 90.0).fract().abs() < 1e-4, "ends at {turn}");
        assert!((run(1.0, squash(0.82, 1.14)).last().unwrap() - 1.0).abs() < 1e-3);
    }

    #[test]
    fn it_leaps_over_the_top_and_stays_inside_the_tile() {
        let high = run(pen(0.0).1, path_y()).into_iter().fold(f32::MAX, f32::min);
        assert!(high < -5.0 * U && CUBE_TOP * U + high >= 0.0, "apex {high}");
        let right = run(pen(0.0).0, path_x()).into_iter().fold(f32::MIN, f32::max);
        assert!((CUBE_LEFT + CUBE) * U + right < SIZE, "reaches {right}");
    }

    /// The cube covers the tip of the line at every frame: the distance along
    /// the path that `draw_in`'s easing has reached.
    #[test]
    fn the_cube_stays_on_the_tip_of_the_line() {
        let (xs, ys) = (run(pen(0.0).0, write(|p| p.0)), run(pen(0.0).1, write(|p| p.1)));
        for (i, (x, y)) in xs.iter().zip(&ys).enumerate() {
            let t = (i as f32 * 16.667 / WRITE as f32).min(1.0);
            let tip = pen(apply_easing(t, WRITE_EASING));
            let off = ((x - tip.0).powi(2) + (y - tip.1).powi(2)).sqrt();
            assert!(off < 1.0 * U, "{off} off the tip at {t}");
        }
    }

    #[test]
    fn it_only_ever_turns_one_way_and_never_snaps() {
        let turn = run(pen(0.0).2, spin());
        for (a, b) in turn.iter().zip(&turn[1..]) {
            // A small wobble is fine on the near-straight part of the stem.
            assert!(b - a < 1.5, "turned back: {a} to {b}");
            assert!(a - b < 25.0, "snapped: {a} to {b}");
        }
    }
}
