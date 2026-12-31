//! How a stylesheet [`Transition`] is handed to UIKit. Everything the iOS
//! backends animate for one (stylesheet transitions, presence, transform and
//! layout transitions) goes through `style::animate`, which plays the
//! [`Timing`] chosen here, so no two of them can drift apart.
//!
//! **The views stay touchable.** Without `AllowUserInteraction` UIKit makes every
//! view inside the animation block untouchable for the whole duration.
//! Button carries a 200 ms opacity transition, so a Button REBUILT by a
//! press (a pin pad's backspace the moment its live `disabled` flips)
//! would ignore every tap for 200 ms after it appeared, and anything
//! mid-fade or mid-colour-change would do the same. CSS transitions never block hit
//! testing, and neither may these (Rule 7).
//!
//! Cross-target (no UIKit calls) so the mapping is host-tested.

use runtime_shared::{Easing, Transition};

/// `UIViewAnimationOptionAllowUserInteraction`.
pub const ALLOW_USER_INTERACTION: u64 = 1 << 1;

/// Which UIKit animation plays a transition's curve.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Timing {
    /// `+[UIView animateWithDuration:…]` with this options mask: the curves
    /// UIKit has a name for.
    Options(u64),
    /// A `UIViewPropertyAnimator` on `UICubicTimingParameters` with these
    /// control points `[x1, y1, x2, y2]`: every other curve. The options
    /// mask cannot carry one.
    ControlPoints([f32; 4]),
}

/// The [`Timing`] for `transition`. One with no duration has no curve to
/// play and takes the plain block, which applies the change at once.
pub fn timing(transition: &Transition) -> Timing {
    match transition.easing {
        easing @ (Easing::Ease | Easing::CubicBezier(..)) if transition.duration_ms > 0 => {
            Timing::ControlPoints(easing.control_points())
        }
        easing => Timing::Options(animation_options(easing)),
    }
}

/// The curve bits (16–19) for `easing`. `Ease` and `CubicBezier` have no
/// UIKit named curve and come back as ease-in-out: [`timing`] plays those
/// exactly.
pub fn curve_bits(easing: Easing) -> u64 {
    match easing {
        Easing::EaseInOut | Easing::Ease | Easing::CubicBezier(..) => 0 << 16,
        Easing::EaseIn => 1 << 16,
        Easing::EaseOut => 2 << 16,
        Easing::Linear => 3 << 16,
    }
}

/// The full options mask: `easing`'s curve, plus [`ALLOW_USER_INTERACTION`].
pub fn animation_options(easing: Easing) -> u64 {
    curve_bits(easing) | ALLOW_USER_INTERACTION
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Easing; 6] = [
        Easing::Linear,
        Easing::Ease,
        Easing::EaseIn,
        Easing::EaseOut,
        Easing::EaseInOut,
        Easing::CubicBezier(0.1, 0.2, 0.3, 0.4),
    ];

    /// REGRESSION (kiosk pin pad): stylesheet and
    /// presence transitions animated without `AllowUserInteraction`, so a
    /// view mid-transition — a Button just rebuilt by a press, running its
    /// 200 ms opacity transition — ignored taps. Reproduced in the iOS
    /// simulator: a backspace tap 100–150 ms after the digit that rebuilt
    /// it never reached any view. Every easing must keep views touchable.
    /// (A property animator says so itself: see `style::animate`.)
    #[test]
    fn regression_every_transition_keeps_views_touchable() {
        for easing in ALL {
            assert_ne!(
                animation_options(easing) & ALLOW_USER_INTERACTION,
                0,
                "{easing:?} must not block touches while it animates"
            );
        }
    }

    /// Regression (LumiTask #4365): `CubicBezier` and `Ease` played as
    /// UIKit's ease-in-out, so no stylesheet could ask iOS for a steeper
    /// curve. They keep their own control points.
    #[test]
    fn regression_a_cubic_bezier_plays_its_own_curve() {
        let play = |easing| timing(&Transition::new(280, easing));
        assert_eq!(
            play(Easing::CubicBezier(0.32, 0.72, 0.0, 1.0)),
            Timing::ControlPoints([0.32, 0.72, 0.0, 1.0])
        );
        assert_eq!(play(Easing::Ease), Timing::ControlPoints([0.25, 0.1, 0.25, 1.0]));
        for named in [Easing::Linear, Easing::EaseIn, Easing::EaseOut, Easing::EaseInOut] {
            assert_eq!(play(named), Timing::Options(animation_options(named)), "{named:?}");
        }
    }

    #[test]
    fn a_transition_of_no_length_applies_at_once() {
        let none = Transition::new(0, Easing::CubicBezier(0.32, 0.72, 0.0, 1.0));
        assert!(matches!(timing(&none), Timing::Options(_)));
    }

    /// The curve bits are UIKit's stable ABI; a slip here would silently
    /// flip every transition to the wrong curve on device.
    #[test]
    fn curve_bits_match_uikit() {
        assert_eq!(curve_bits(Easing::EaseInOut), 0);
        assert_eq!(curve_bits(Easing::EaseIn), 1 << 16);
        assert_eq!(curve_bits(Easing::EaseOut), 2 << 16);
        assert_eq!(curve_bits(Easing::Linear), 3 << 16);
    }
}
