//! Separate test process so this deterministic clock owns the time source.
#![cfg(feature = "headless")]

use render_wgpu::headless::Screenshotter;
use runtime_shared::{Color, Easing, Length, StyleRules, Tokenized, Transition};
use runtime_vocabulary::caps::IntrospectionOps;
use std::sync::atomic::{AtomicU64, Ordering};

static MICROS: AtomicU64 = AtomicU64::new(0);
struct Clock;
impl runtime_shared::time::TimeSource for Clock {
    fn now_micros(&self) -> u64 {
        MICROS.load(Ordering::Relaxed)
    }
}

#[test]
fn stylesheet_opacity_animates_and_holds_robot_settle_until_finished() {
    runtime_shared::time::install_time_source(Box::new(Clock));
    let Ok(mut shot) = Screenshotter::new(32, 32) else {
        eprintln!("skipping headless opacity test without an adapter");
        return;
    };
    let backend = shot.backend();
    let slot = std::cell::Cell::new(None);
    let app = render_wgpu::newcore::start(
        backend.clone(),
        |_| {},
        || {
            let state = runtime_world::signal((0.25, 180));
            slot.set(Some(state));
            runtime_vocabulary::view()
                .style(move || {
                    let (alpha, ms) = state.get();
                    StyleRules {
                        width: Some(Tokenized::Literal(Length::Px(32.0))),
                        height: Some(Tokenized::Literal(Length::Px(32.0))),
                        background: Some(Tokenized::Literal(Color("#ff0000".into()))),
                        opacity: Some(Tokenized::Literal(alpha)),
                        opacity_transition: Some(Transition::new(ms, Easing::Linear)),
                        ..Default::default()
                    }
                })
                .build()
        },
    );
    let node = backend.borrow().root().unwrap();
    let active = || backend.borrow().style_transition_active(&node);
    let set = |alpha, ms| {
        app.world().enter(|| slot.get().unwrap().set((alpha, ms)));
        app.world().flush();
    };
    let mut pixel = || shot.capture_rgba()[0..4].to_vec();
    let initial = pixel();
    assert!(!active(), "mount snaps");
    set(1.0, 180);
    MICROS.store(90_000, Ordering::Relaxed);
    assert!(active(), "a half-finished fade must block robot settle");
    let mid = pixel();
    set(0.25, 180);
    assert_eq!(pixel(), mid, "retarget from the displayed opacity");
    MICROS.store(270_000, Ordering::Relaxed);
    assert!(!active());
    assert_eq!(pixel(), initial);
    set(1.0, 180);
    MICROS.store(450_000, Ordering::Relaxed);
    assert!(!active());
    let end = pixel();
    assert!(
        initial != mid && mid != end && initial != end,
        "{initial:?} {mid:?} {end:?}"
    );
    set(0.25, 180);
    set(1.0, 0);
    assert!(!active(), "a zero duration cancels the running transition");
    assert_eq!(pixel(), end);
}
