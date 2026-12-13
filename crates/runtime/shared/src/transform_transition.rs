//! `transform_transition` for a backend that draws transforms itself: a
//! node's `transform` folded to the parts every backend draws
//! ([`FoldedTransform`]), and the tween between two of them over a
//! [`Transition`] ([`TransformTransition`]).
//!
//! Web hands the transition to CSS and the Apple and Android backends to
//! their platform animators. The GPU engine, GTK and Win32 draw the
//! transform themselves each frame, so they keep a [`TransformTransition`]
//! per node: on every restyle they pass it the new transform, and while
//! [`TransformTransition::running`] they redraw with
//! [`TransformTransition::shown`]. One implementation of the math, so the
//! three converge (CLAUDE.md §7).
//!
//! The interpolation is CSS's for two transform lists of the same shape:
//! translate (px and percent apart), scale per axis and rotation in
//! degrees, each linear in the eased progress. A change mid-tween starts
//! from the transform on screen, so reversing a hover turns back from
//! where it is.

use crate::animation::curve::apply_easing;
use crate::style::{AxisTranslate, StaticTranslate, Transform, Transition};

/// A `transform` list folded to a translate, a per-axis scale and a
/// rotation, as the backends that draw it themselves compose it: the
/// translate, then scale and rotation about the box's centre. Skew is
/// dropped (no such backend draws it).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FoldedTransform {
    pub translate: StaticTranslate,
    pub scale: [f32; 2],
    /// Clockwise degrees.
    pub rotate: f32,
}

impl Default for FoldedTransform {
    fn default() -> Self {
        FoldedTransform::IDENTITY
    }
}

impl FoldedTransform {
    /// No transform.
    pub const IDENTITY: FoldedTransform =
        FoldedTransform { translate: StaticTranslate { x: None, y: None }, scale: [1.0, 1.0], rotate: 0.0 };

    /// Fold `ops`: translates add up per axis ([`StaticTranslate::of`]),
    /// scales multiply, rotations add.
    pub fn of(ops: Option<&[Transform]>) -> Self {
        let mut out = FoldedTransform { translate: StaticTranslate::of(ops), ..FoldedTransform::IDENTITY };
        for op in ops.unwrap_or(&[]) {
            match op {
                Transform::Scale(v) => {
                    out.scale[0] *= v;
                    out.scale[1] *= v;
                }
                Transform::ScaleXY { x, y } => {
                    out.scale[0] *= x;
                    out.scale[1] *= y;
                }
                Transform::Rotate(deg) => out.rotate += deg,
                Transform::TranslateX(_) | Transform::TranslateY(_) | Transform::SkewX(_) | Transform::SkewY(_) => {}
            }
        }
        out
    }

    /// The transform `t` of the way from `self` to `to` (`t` already
    /// eased): each part linearly, a translate's px and percent apart, an
    /// axis one side leaves unstated counting as zero there.
    pub fn lerp(self, to: Self, t: f32) -> Self {
        let mix = |a: f32, b: f32| a + (b - a) * t;
        let axis = |a: Option<AxisTranslate>, b: Option<AxisTranslate>| {
            if a.is_none() && b.is_none() {
                return None;
            }
            let (a, b) = (a.unwrap_or_default(), b.unwrap_or_default());
            Some(AxisTranslate { px: mix(a.px, b.px), percent: mix(a.percent, b.percent) })
        };
        FoldedTransform {
            translate: StaticTranslate { x: axis(self.translate.x, to.translate.x), y: axis(self.translate.y, to.translate.y) },
            scale: [mix(self.scale[0], to.scale[0]), mix(self.scale[1], to.scale[1])],
            rotate: mix(self.rotate, to.rotate),
        }
    }

    /// The list that draws this transform, for a backend that composes a
    /// `transform` list in order: the translate (px, then percent), then
    /// the scale, then the rotation. Parts at rest are left out.
    pub fn to_ops(self) -> Vec<Transform> {
        use crate::Length;
        let mut ops = Vec::new();
        for (axis, x) in [(self.translate.x, true), (self.translate.y, false)] {
            let Some(a) = axis else { continue };
            for len in [Length::Px(a.px), Length::Percent(a.percent)] {
                let zero = matches!(len, Length::Px(v) | Length::Percent(v) if v == 0.0);
                if !zero {
                    ops.push(if x { Transform::TranslateX(len) } else { Transform::TranslateY(len) });
                }
            }
        }
        if self.scale != [1.0, 1.0] {
            ops.push(Transform::ScaleXY { x: self.scale[0], y: self.scale[1] });
        }
        if self.rotate != 0.0 {
            ops.push(Transform::Rotate(self.rotate));
        }
        ops
    }
}

/// One tween from a transform to another.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Tween {
    from: FoldedTransform,
    started_us: u64,
    duration_us: u64,
    easing: crate::style::Easing,
}

/// A node's transform over its restyles: what it rests at, and the tween
/// toward it while a `transform_transition` runs. Times are microseconds
/// on the framework clock (`crate::time::now_micros`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TransformTransition {
    target: FoldedTransform,
    tween: Option<Tween>,
}

impl TransformTransition {
    /// The node's style now folds to `to`. A changed transform tweens over
    /// `transition` from where it stands at `now_us`, or jumps without
    /// one; an unchanged one leaves a tween in flight to finish. Whether a
    /// tween is running now (the backend then redraws each frame until
    /// [`Self::running`] is false).
    pub fn restyle(&mut self, to: FoldedTransform, transition: Option<&Transition>, now_us: u64) -> bool {
        if to != self.target {
            let from = self.shown(now_us);
            self.tween = transition.filter(|t| t.duration_ms > 0).map(|t| Tween {
                from,
                started_us: now_us,
                duration_us: u64::from(t.duration_ms) * 1000,
                easing: t.easing,
            });
            self.target = to;
        }
        self.running(now_us)
    }

    /// The transform the style rests at.
    pub fn target(&self) -> FoldedTransform {
        self.target
    }

    /// The transform to draw at `now_us`.
    pub fn shown(&self, now_us: u64) -> FoldedTransform {
        match self.tween {
            Some(tw) if now_us < tw.started_us + tw.duration_us => {
                let t = now_us.saturating_sub(tw.started_us) as f32 / tw.duration_us as f32;
                tw.from.lerp(self.target, apply_easing(t, tw.easing))
            }
            _ => self.target,
        }
    }

    /// Whether a tween is still moving at `now_us`.
    pub fn running(&self, now_us: u64) -> bool {
        self.tween.is_some_and(|tw| now_us < tw.started_us + tw.duration_us)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::Easing;
    use crate::Length;

    fn rotated(deg: f32) -> FoldedTransform {
        FoldedTransform::of(Some(&[Transform::Rotate(deg)]))
    }

    const LINEAR_100MS: Transition = Transition { duration_ms: 100, easing: Easing::Linear };

    #[test]
    fn folds_a_list_as_the_backends_draw_it() {
        let f = FoldedTransform::of(Some(&[
            Transform::TranslateX(Length::Px(10.0)),
            Transform::TranslateX(Length::Percent(50.0)),
            Transform::Scale(2.0),
            Transform::ScaleXY { x: 1.0, y: 3.0 },
            Transform::Rotate(30.0),
            Transform::Rotate(15.0),
        ]));
        assert_eq!(f.translate.x, Some(AxisTranslate { px: 10.0, percent: 50.0 }));
        assert_eq!(f.translate.y, None);
        assert_eq!(f.scale, [2.0, 6.0]);
        assert_eq!(f.rotate, 45.0);
        assert_eq!(FoldedTransform::of(None), FoldedTransform::IDENTITY);
    }

    /// #3027: a backend that draws its own transforms jumped to a new one.
    /// Over the transition the shown transform passes through the values
    /// between, and rests at the new one after.
    #[test]
    fn regression_transform_transition_passes_through_the_values_between() {
        let mut tt = TransformTransition::default();
        tt.restyle(rotated(0.0), None, 0);
        assert!(tt.restyle(rotated(90.0), Some(&LINEAR_100MS), 1_000_000), "a changed transform tweens");
        assert_eq!(tt.shown(1_050_000).rotate, 45.0, "halfway");
        assert!(tt.running(1_099_000));
        assert!(!tt.running(1_100_000));
        assert_eq!(tt.shown(1_200_000).rotate, 90.0, "at rest at the new transform");
    }

    #[test]
    fn without_a_transition_it_jumps_and_an_unchanged_style_lets_a_tween_finish() {
        let mut tt = TransformTransition::default();
        assert!(!tt.restyle(rotated(30.0), None, 0));
        assert_eq!(tt.shown(0).rotate, 30.0, "jumps");
        tt.restyle(rotated(90.0), Some(&LINEAR_100MS), 0);
        assert!(tt.restyle(rotated(90.0), None, 50_000), "the same transform restyled: the tween runs on");
        assert_eq!(tt.shown(50_000).rotate, 60.0);
    }

    #[test]
    fn a_change_mid_tween_starts_from_the_transform_on_screen() {
        let mut tt = TransformTransition::default();
        tt.restyle(rotated(0.0), None, 0);
        tt.restyle(rotated(90.0), Some(&LINEAR_100MS), 0);
        tt.restyle(rotated(0.0), Some(&LINEAR_100MS), 50_000);
        assert_eq!(tt.shown(50_000).rotate, 45.0, "turns back from where it stood");
        assert_eq!(tt.shown(100_000).rotate, 22.5);
    }

    #[test]
    fn eases_and_interpolates_percent_translates_and_scale() {
        let to = FoldedTransform::of(Some(&[Transform::TranslateX(Length::Percent(100.0)), Transform::Scale(3.0)]));
        let mid = FoldedTransform::IDENTITY.lerp(to, 0.5);
        assert_eq!(mid.translate.x, Some(AxisTranslate { px: 0.0, percent: 50.0 }));
        assert_eq!(mid.scale, [2.0, 2.0]);

        let mut tt = TransformTransition::default();
        tt.restyle(rotated(0.0), None, 0);
        tt.restyle(rotated(100.0), Some(&Transition { duration_ms: 100, easing: Easing::EaseIn }), 0);
        assert!(tt.shown(50_000).rotate < 50.0, "ease-in is behind linear halfway");
    }

    #[test]
    fn to_ops_draws_the_same_transform() {
        let f = FoldedTransform::of(Some(&[
            Transform::TranslateY(Length::Px(4.0)),
            Transform::TranslateY(Length::Percent(-50.0)),
            Transform::ScaleXY { x: 2.0, y: 0.5 },
            Transform::Rotate(12.0),
        ]));
        assert_eq!(FoldedTransform::of(Some(&f.to_ops())), f);
        assert!(FoldedTransform::IDENTITY.to_ops().is_empty());
    }
}
