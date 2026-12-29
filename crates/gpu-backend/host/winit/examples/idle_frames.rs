//! A small window for measuring what an idle or lightly animated GPU
//! window costs: how many frames it draws, and the GPU time they take.
//!
//! `cargo run -p host-winit --example idle_frames -- <mode>`, where mode is
//! - `idle`: static text plus a 250 ms timer that changes nothing (an app's
//!   polling pump). Should draw no frames after the first.
//! - `spinner`: one `activity_indicator`.
//! - `pulse`: a 12 px dot whose opacity a `raf_loop` animates.
//! - `fade`: the same dot as an endless keyframe loop
//!   (`install_keyframe_animation`, opacity 1 → 0.25 over 900 ms,
//!   autoreversed), which the host steps only as often as it needs.
//! - `caret`: a focused text input, its caret blinking.
//! - `rate`: the `pulse` dot, printing each second how many times its
//!   `raf_loop` ran (the display's refresh rate for a window in front).
//!   Exits after six seconds.
//!
//! Read the cost from outside: the process's `accumulatedGPUTime` in
//! `ioreg -l` (macOS) and its CPU time in `ps`.

use std::rc::Rc;
use std::time::Instant;

use host_winit::DeviceProfile;
use render_wgpu::NativeSkin;
use runtime_shared::animation::AnimProp;
use runtime_shared::scheduling::{after_ms_detached, raf_loop};
use runtime_shared::{Color, ColorScheme, Length, Platform, StyleRules, Tokenized};
use runtime_vocabulary::{activity_indicator, text, text_input, view};
use runtime_world::signal;

fn idle_pump() {
    after_ms_detached(250, idle_pump);
}

/// A 12 px blue dot.
fn dot_style() -> StyleRules {
    StyleRules {
        width: Some(Tokenized::Literal(Length::Px(12.0))),
        height: Some(Tokenized::Literal(Length::Px(12.0))),
        background: Some(Tokenized::Literal(Color::from("#3380ff"))),
        ..StyleRules::default()
    }
}

fn main() {
    let mode = std::env::args().nth(1).unwrap_or_else(|| "idle".to_string());
    let profile = DeviceProfile {
        logical_size: (480, 320),
        position: Some((40, 40)),
        title: format!("idle_frames: {mode}"),
        color_scheme: ColorScheme::Light,
    };
    let skin = Rc::new(NativeSkin::new(Platform::MacOs));
    let result = host_winit::run(profile, skin, move || {
        let root = view().child(text().content(format!("mode: {mode}")));
        match mode.as_str() {
            "spinner" => root.child(activity_indicator()).build(),
            "pulse" => {
                let opacity = signal(1.0f32);
                let started = Instant::now();
                let anim = raf_loop(move || {
                    let t = started.elapsed().as_secs_f32();
                    opacity.set(0.5 + 0.5 * (t * std::f32::consts::TAU).cos());
                });
                std::mem::forget(anim);
                root.child(view().style(move || StyleRules {
                    opacity: Some(Tokenized::Literal(opacity.get())),
                    ..dot_style()
                }))
                .build()
            }
            "rate" => {
                let opacity = signal(1.0f32);
                let started = Instant::now();
                let (mut since, mut ticks, mut seconds) = (started, 0u32, 0u32);
                let anim = raf_loop(move || {
                    let t = started.elapsed().as_secs_f32();
                    opacity.set(0.5 + 0.5 * (t * std::f32::consts::TAU).cos());
                    ticks += 1;
                    let elapsed = since.elapsed().as_secs_f32();
                    if elapsed >= 1.0 {
                        println!("raf_loop: {:.1} frames/s", ticks as f32 / elapsed);
                        (since, ticks) = (Instant::now(), 0);
                        seconds += 1;
                        if seconds == 6 {
                            std::process::exit(0);
                        }
                    }
                });
                std::mem::forget(anim);
                root.child(view().style(move || StyleRules {
                    opacity: Some(Tokenized::Literal(opacity.get())),
                    ..dot_style()
                }))
                .build()
            }
            "fade" => root
                .child(view().style(dot_style).on_handle(|h| {
                    h.install_keyframe_animation(AnimProp::Opacity, &[(0.0, 1.0), (1.0, 0.25)], 900, true, true);
                }))
                .build(),
            "caret" => root.child(text_input().autofocus(true)).build(),
            _ => {
                idle_pump();
                root.build()
            }
        }
    });
    if let Err(e) = result {
        eprintln!("idle_frames: {e}");
    }
}
