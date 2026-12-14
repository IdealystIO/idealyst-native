//! A host whose scheduler never runs frames (SSR renders one static
//! document) settles every animation at its target at once. Its own test
//! binary: the scheduler is installed process-wide, once.

use std::time::Duration;

use runtime_shared::animation::{AnimatedValue, SpringTo, TweenTo};
use runtime_shared::scheduling::{frames_run, install_scheduler, ScheduleHandle, Scheduler};

struct Inert;
impl ScheduleHandle for Inert {
    fn cancel(&mut self) {}
}

/// SSR's shape: frames and timers are dropped.
struct NoFrames;
impl Scheduler for NoFrames {
    fn schedule_microtask(&self, f: Box<dyn FnOnce() + 'static>) {
        f()
    }
    fn after_animation_frame(&self, _f: Box<dyn FnOnce() + 'static>) -> Box<dyn ScheduleHandle> {
        Box::new(Inert)
    }
    fn after_ms(&self, _ms: i32, _f: Box<dyn FnOnce() + 'static>) -> Box<dyn ScheduleHandle> {
        Box::new(Inert)
    }
    fn raf_loop(&self, _f: Box<dyn FnMut() + 'static>) -> Box<dyn ScheduleHandle> {
        Box::new(Inert)
    }
    fn runs_frames(&self) -> bool {
        false
    }
}

/// Regression (#3047): an overlay's enter fade (`0 → 1` over 200 ms) under
/// SSR stayed at `0` in the rendered page, because its frames never came.
#[test]
fn regression_ssr_enter_animation_stays_at_first_frame() {
    install_scheduler(Box::new(NoFrames));
    assert!(!frames_run());

    let opacity = AnimatedValue::new(0.0_f32);
    let seen = std::rc::Rc::new(std::cell::Cell::new(-1.0_f32));
    let s = seen.clone();
    let _sub = opacity.subscribe(move |v, _| s.set(*v));

    opacity.animate(TweenTo::new(1.0, Duration::from_millis(200)).ease_out());
    assert_eq!(opacity.get(), 1.0, "the tween lands on its target");
    assert_eq!(seen.get(), 1.0, "listeners (a bound view) hear the settled value");
    assert!(!opacity.is_animating(), "nothing is left ticking");

    // A spring settles too (within its rest threshold).
    let slide = AnimatedValue::new(400.0_f32);
    slide.animate(SpringTo::new(0.0));
    assert!(slide.get().abs() < 0.5, "spring settled near its target: {}", slide.get());
    assert!(!slide.is_animating());
}
