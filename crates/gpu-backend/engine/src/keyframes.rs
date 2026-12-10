//! Keyframe loops (`ViewOps::install_keyframe_animation`) on the GPU
//! backend.
//!
//! macOS hands these to Core Animation and web to CSS `@keyframes`; the
//! GPU renderer has no compositor to hand them to, so the host steps them
//! itself. A frame costs the whole window, so a loop books only the frames
//! it needs to look smooth: [`KeyframeAnim::step`] is how long its value
//! takes, at its fastest, to move by [`visible_change`], and the host draws
//! one frame per step. A fast sweep still draws every display frame; ade's
//! status dot (opacity 1 → 0.25 over 900 ms, eased) draws about 27 a second
//! instead of the display's 60 to 120.
//!
//! The timing matches the other backends: each segment between two
//! keyframes eases in and out, as macOS's `easeInEaseOut` and web's
//! `ease-in-out` do. With `autoreverse` a cycle plays forward then back, as
//! Core Animation's `autoreverses` does; a finite animation holds its last
//! value.

use std::rc::{Rc, Weak};
use std::time::Duration;

use runtime_shared::animation::{apply_easing, AnimProp};
use runtime_shared::Easing;

use crate::node::{AnimatedOverrides, NodeData, WgpuNode};
use crate::time::Instant;

/// A step shorter than this is drawn every display frame instead: booking
/// a wake per frame would cost more than the display's own pacing.
pub(crate) const EVERY_FRAME_BELOW: Duration = Duration::from_millis(12);

/// The smallest change in `prop` worth a frame: opacity by 0.05 (about 13
/// of 255 levels), a translate by one logical pixel, a scale by 1 %, a
/// rotation by one degree. A slower-moving value gets fewer frames.
fn visible_change(prop: AnimProp) -> f32 {
    match prop {
        AnimProp::Opacity => 0.05,
        AnimProp::TranslateX | AnimProp::TranslateY => 1.0,
        AnimProp::Scale | AnimProp::ScaleX | AnimProp::ScaleY => 0.01,
        AnimProp::RotateZ => 1.0,
        AnimProp::ZIndex => 1.0,
        // Not scalar render props; `install` refuses them.
        AnimProp::MaxHeight
        | AnimProp::BackgroundColor
        | AnimProp::ForegroundColor
        | AnimProp::GradientStopColor(_) => f32::INFINITY,
    }
}

/// Whether the GPU renderer draws `prop` from [`AnimatedOverrides`].
pub(crate) fn supported(prop: AnimProp) -> bool {
    matches!(
        prop,
        AnimProp::Opacity
            | AnimProp::TranslateX
            | AnimProp::TranslateY
            | AnimProp::Scale
            | AnimProp::ScaleX
            | AnimProp::ScaleY
            | AnimProp::RotateZ
            | AnimProp::ZIndex
    )
}

/// Write `value` for `prop` into a node's animated overrides.
pub(crate) fn write_override(ov: &mut AnimatedOverrides, prop: AnimProp, value: f32) {
    match prop {
        AnimProp::Opacity => ov.opacity = Some(value),
        AnimProp::TranslateX => ov.translate_x = Some(value),
        AnimProp::TranslateY => ov.translate_y = Some(value),
        AnimProp::Scale => {
            ov.scale_x = Some(value);
            ov.scale_y = Some(value);
        }
        AnimProp::ScaleX => ov.scale_x = Some(value),
        AnimProp::ScaleY => ov.scale_y = Some(value),
        AnimProp::RotateZ => ov.rotate_z = Some(value),
        AnimProp::ZIndex => ov.z_index = Some(value),
        AnimProp::MaxHeight
        | AnimProp::BackgroundColor
        | AnimProp::ForegroundColor
        | AnimProp::GradientStopColor(_) => {}
    }
}

/// One installed loop.
pub(crate) struct KeyframeAnim {
    node: Weak<std::cell::RefCell<NodeData>>,
    prop: AnimProp,
    /// `(time 0..=1, value)`, sorted by time, at least two.
    keyframes: Vec<(f32, f32)>,
    duration: Duration,
    repeat_forever: bool,
    autoreverse: bool,
    started: Instant,
    /// How often the value needs a new frame (see the module docs).
    step: Duration,
    /// The value last written, so an unchanged one asks for no frame.
    last: Option<f32>,
}

impl KeyframeAnim {
    /// `None` when there is nothing to animate (fewer than two keyframes,
    /// no duration).
    pub(crate) fn new(
        node: &WgpuNode,
        prop: AnimProp,
        keyframes: &[(f32, f32)],
        duration_ms: u32,
        repeat_forever: bool,
        autoreverse: bool,
        now: Instant,
    ) -> Option<Self> {
        if keyframes.len() < 2 || duration_ms == 0 {
            return None;
        }
        let mut keyframes: Vec<(f32, f32)> = keyframes.iter().map(|&(t, v)| (t.clamp(0.0, 1.0), v)).collect();
        keyframes.sort_by(|a, b| a.0.total_cmp(&b.0));
        let duration = Duration::from_millis(duration_ms as u64);
        let step = step_for(prop, &keyframes, duration);
        Some(Self {
            node: Rc::downgrade(node),
            prop,
            keyframes,
            duration,
            repeat_forever,
            autoreverse,
            started: now,
            step,
            last: None,
        })
    }

    #[cfg(test)]
    pub(crate) fn step(&self) -> Duration {
        self.step
    }

    fn targets(&self, node: &WgpuNode, prop: AnimProp) -> bool {
        self.prop == prop && self.node.upgrade().is_some_and(|n| Rc::ptr_eq(&n, node))
    }

    /// Where in one forward pass (0..=1) the animation is at `now`, and
    /// whether it has finished.
    fn progress(&self, now: Instant) -> (f32, bool) {
        let elapsed = now.saturating_duration_since(self.started).as_secs_f64();
        let pass = self.duration.as_secs_f64();
        let passes_per_cycle = if self.autoreverse { 2.0 } else { 1.0 };
        let passes = elapsed / pass;
        if !self.repeat_forever && passes >= passes_per_cycle {
            let end = if self.autoreverse { 0.0 } else { 1.0 };
            return (end, true);
        }
        let in_cycle = passes % passes_per_cycle;
        let p = if in_cycle <= 1.0 { in_cycle } else { 2.0 - in_cycle };
        (p as f32, false)
    }

    /// The value at `now`, and whether the animation has finished.
    pub(crate) fn sample(&self, now: Instant) -> (f32, bool) {
        let (p, done) = self.progress(now);
        (value_at(&self.keyframes, p), done)
    }
}

/// The value of `keyframes` at pass position `p`, each segment eased in
/// and out.
fn value_at(keyframes: &[(f32, f32)], p: f32) -> f32 {
    let first = keyframes[0];
    if p <= first.0 {
        return first.1;
    }
    for w in keyframes.windows(2) {
        let (t0, v0) = w[0];
        let (t1, v1) = w[1];
        if p <= t1 {
            let span = t1 - t0;
            if span <= f32::EPSILON {
                return v1;
            }
            let e = apply_easing((p - t0) / span, Easing::EaseInOut);
            return v0 + (v1 - v0) * e;
        }
    }
    keyframes[keyframes.len() - 1].1
}

/// How long the value takes, where it moves fastest, to change by
/// [`visible_change`]. Measured on the eased curve: a segment eased in
/// and out moves at its peak about twice its average speed.
fn step_for(prop: AnimProp, keyframes: &[(f32, f32)], duration: Duration) -> Duration {
    // Samples per pass: fine enough that no eased segment's peak is missed.
    const SAMPLES: usize = 512;
    let pass_ms = duration.as_secs_f64() * 1000.0;
    let dt_ms = pass_ms / SAMPLES as f64;
    let mut peak = 0.0f64; // value units per ms
    let mut prev = value_at(keyframes, 0.0);
    for i in 1..=SAMPLES {
        let v = value_at(keyframes, i as f32 / SAMPLES as f32);
        peak = peak.max(((v - prev).abs() as f64) / dt_ms);
        prev = v;
    }
    if peak <= 0.0 {
        // Nothing moves: one frame for the value, then none.
        return Duration::MAX;
    }
    // At most one pass: a value that barely moves still gets a frame per
    // pass, and the booking never overflows an `Instant`.
    let ms = (visible_change(prop) as f64 / peak).min(pass_ms);
    Duration::from_secs_f64(ms / 1000.0)
}

/// What a tick of the installed loops asks of the host.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct KeyframeTick {
    /// A loop moves fast enough to need every display frame.
    pub every_frame: bool,
    /// The next frame a slower loop needs.
    pub next: Option<Instant>,
    /// A value changed (or a loop finished) and the change is not yet
    /// drawn.
    pub changed: bool,
}

/// The installed loops of one backend.
#[derive(Default)]
pub(crate) struct Keyframes {
    anims: Vec<KeyframeAnim>,
}

impl Keyframes {
    /// Install a loop, replacing one already driving the same node and
    /// property (a re-install restarts it, as on macOS and web).
    pub(crate) fn install(&mut self, anim: KeyframeAnim, node: &WgpuNode) {
        let prop = anim.prop;
        self.anims.retain(|a| !a.targets(node, prop) && a.node.strong_count() > 0);
        self.anims.push(anim);
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.anims.is_empty()
    }

    pub(crate) fn clear(&mut self) {
        self.anims.clear();
    }

    /// Write every loop's value for the frame about to be drawn and say
    /// when the next is needed. A loop's value is sampled for its NEXT
    /// booked frame, so the frame drawn then shows the value for its own
    /// time rather than one step late.
    pub(crate) fn tick(&mut self, now: Instant) -> KeyframeTick {
        let mut out = KeyframeTick::default();
        self.anims.retain_mut(|a| {
            let Some(node) = a.node.upgrade() else { return false };
            let fast = a.step < EVERY_FRAME_BELOW;
            let at = if fast || a.step == Duration::MAX { now } else { now + a.step };
            let (value, done) = a.sample(at);
            if a.last != Some(value) {
                a.last = Some(value);
                let mut data = node.borrow_mut();
                let ov = data.animated.get_or_insert_with(|| Box::new(AnimatedOverrides::default()));
                write_override(ov, a.prop, value);
                out.changed = true;
            }
            // A loop that finished or never moves asks for no more frames;
            // it is dropped and its last value stays in the overrides.
            if done || a.step == Duration::MAX {
                return false;
            }
            if fast {
                out.every_frame = true;
            } else {
                out.next = Some(out.next.map_or(at, |n: Instant| n.min(at)));
            }
            true
        });
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node() -> WgpuNode {
        let mut tree = runtime_layout::LayoutTree::new();
        crate::node::new_node(crate::node::NodeKind::View, tree.new_node())
    }

    fn opacity(n: &WgpuNode) -> Option<f32> {
        n.borrow().animated.as_ref().and_then(|o| o.opacity)
    }

    /// ade's status dot.
    fn dot(n: &WgpuNode, now: Instant) -> KeyframeAnim {
        KeyframeAnim::new(n, AnimProp::Opacity, &[(0.0, 1.0), (1.0, 0.25)], 900, true, true, now).unwrap()
    }

    /// Regression for #2862: a slow endless fade drew every display frame.
    /// It needs a frame only as often as its value visibly changes.
    #[test]
    fn regression_slow_fade_drew_every_display_frame() {
        let n = node();
        let t0 = Instant::now();
        let a = dot(&n, t0);
        // 0.75 over 900 ms, eased: peak speed is about 1.6 × 0.75 / 900
        // per ms, so a 0.05 change takes about 37 ms (~27 frames/s).
        let step = a.step();
        assert!(step > Duration::from_millis(30) && step < Duration::from_millis(45), "step {step:?}");
        let mut k = Keyframes::default();
        k.install(a, &n);
        let tick = k.tick(t0);
        assert!(!tick.every_frame, "a slow fade must not hold every display frame");
        assert_eq!(tick.next, Some(t0 + step));
        assert!(tick.changed);
        assert_eq!(opacity(&n), Some(value_at(&[(0.0, 1.0), (1.0, 0.25)], (step.as_secs_f32() / 0.9).min(1.0))));
    }

    #[test]
    fn a_fast_sweep_draws_every_frame() {
        let n = node();
        let t0 = Instant::now();
        // The indeterminate Progress sweep: 600 px in 1.2 s.
        let a = KeyframeAnim::new(&n, AnimProp::TranslateX, &[(0.0, -300.0), (1.0, 300.0)], 1200, true, false, t0).unwrap();
        assert!(a.step() < EVERY_FRAME_BELOW);
        let mut k = Keyframes::default();
        k.install(a, &n);
        let tick = k.tick(t0);
        assert!(tick.every_frame);
        assert_eq!(tick.next, None);
    }

    #[test]
    fn a_barely_moving_value_steps_once_a_pass() {
        let n = node();
        let a = KeyframeAnim::new(&n, AnimProp::Opacity, &[(0.0, 1.0), (1.0, 0.999)], 2000, true, true, Instant::now()).unwrap();
        assert_eq!(a.step(), Duration::from_secs(2));
    }

    #[test]
    fn autoreverse_plays_forward_then_back() {
        let n = node();
        let t0 = Instant::now();
        let a = dot(&n, t0);
        assert_eq!(a.sample(t0).0, 1.0);
        assert!((a.sample(t0 + Duration::from_millis(900)).0 - 0.25).abs() < 1e-4);
        assert!((a.sample(t0 + Duration::from_millis(1800)).0 - 1.0).abs() < 1e-4);
        assert!(!a.sample(t0 + Duration::from_secs(60)).1, "an endless loop never finishes");
    }

    #[test]
    fn a_finite_animation_ends_on_its_last_value_and_stops() {
        let n = node();
        let t0 = Instant::now();
        let a = KeyframeAnim::new(&n, AnimProp::Opacity, &[(0.0, 0.0), (1.0, 1.0)], 300, false, false, t0).unwrap();
        let mut k = Keyframes::default();
        k.install(a, &n);
        k.tick(t0);
        let end = k.tick(t0 + Duration::from_millis(400));
        assert!(end.changed, "the final value still needs its frame");
        assert_eq!(end.next, None);
        assert!(!end.every_frame);
        assert_eq!(opacity(&n), Some(1.0));
        assert!(k.is_empty(), "a finished animation is dropped");
    }

    #[test]
    fn reinstall_replaces_and_a_dropped_node_ends_its_loop() {
        let n = node();
        let t0 = Instant::now();
        let mut k = Keyframes::default();
        k.install(dot(&n, t0), &n);
        k.install(dot(&n, t0), &n);
        assert_eq!(k.anims.len(), 1);
        drop(n);
        assert_eq!(k.tick(t0), KeyframeTick::default());
        assert!(k.is_empty());
    }
}
