//! `Svg` on the GPU backend (`render-wgpu`), mounted through
//! `svg::register` and captured with the engine's offscreen screenshotter.
//!
//! ## The bug this pins
//!
//! `register` had no GPU arm, so an `Svg` on the GPU backend mounted the
//! External placeholder and drew nothing. With the `gpu` feature it is one
//! image node fed the markup as an SVG `data:` URI, which the engine
//! rasterizes with resvg at the surface's pixel scale.
//!
//! Needs a wgpu adapter (Metal on macOS); with none the tests skip.
//!
//! Run with:
//! `cargo test -p svg --features gpu,render-wgpu/headless --test gpu_svg`

#![cfg(all(feature = "gpu", not(target_arch = "wasm32")))]

use std::cell::Cell;
use std::rc::Rc;

use render_wgpu::headless::Screenshotter;
use runtime_shared::Ref;
use runtime_vocabulary::glue::{self, IntoElement};
use svg::prelude::*;

/// A 200×100 document: red left half, blue right half.
const HALVES: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100">
    <rect width="100" height="100" fill="#ff0000"/>
    <rect x="100" width="100" height="100" fill="#0000ff"/></svg>"##;

fn try_shot(w: u32, h: u32) -> Option<Screenshotter> {
    match Screenshotter::new(w, h) {
        Ok(s) => Some(s),
        Err(e) => {
            eprintln!("[gpu_svg] skipping — no usable wgpu adapter: {e}");
            None
        }
    }
}

fn px(rgba: &[u8], w: u32, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * w + x) * 4) as usize;
    [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
}

fn is_red(p: [u8; 4]) -> bool {
    p[0] > 200 && p[1] < 40 && p[2] < 40
}

fn is_blue(p: [u8; 4]) -> bool {
    p[2] > 200 && p[0] < 40 && p[1] < 40
}

/// Mount one unsized `Svg` of `markup`; returns the app (keep it alive),
/// the load count and the bound handle.
fn mount(shot: &Screenshotter, markup: &'static str) -> (render_wgpu::newcore::NewCoreApp, Rc<Cell<u32>>, Ref<SvgHandle>) {
    let loads = Rc::new(Cell::new(0));
    let handle: Ref<SvgHandle> = Ref::new();
    let (l, h) = (loads.clone(), handle.clone());
    let app = render_wgpu::newcore::start(shot.backend(), svg::register, move || {
        glue::view(vec![Svg(SvgProps {
            markup: svg::markup(markup),
            on_load: Some(Rc::new({
                let l = l.clone();
                move || l.set(l.get() + 1)
            })),
            ..Default::default()
        })
        .bind(h.clone())
        .into_element()])
        .into_element()
    });
    (app, loads, handle)
}

/// Classify each pixel of row `y`: `r` red, `b` blue, `.` anything else.
fn row(rgba: &[u8], w: u32, y: u32) -> String {
    (0..w)
        .map(|x| {
            let p = px(rgba, w, x, y);
            if is_red(p) {
                'r'
            } else if is_blue(p) {
                'b'
            } else {
                '.'
            }
        })
        .collect()
}

/// The runs of a classified row, as `(class, length)`.
fn runs(row: &str) -> Vec<(char, usize)> {
    let mut out: Vec<(char, usize)> = Vec::new();
    for c in row.chars() {
        match out.last_mut() {
            Some((k, n)) if *k == c => *n += 1,
            _ => out.push((c, 1)),
        }
    }
    out
}

/// The svg's red and blue halves as the runs of a row through it: exactly
/// one red run of `half` pixels then one blue run of `half`, with no
/// blended pixel between them.
fn halves(row: &str) -> Vec<(char, usize)> {
    runs(row).into_iter().filter(|(c, _)| *c != '.').collect()
}

#[test]
fn regression_gpu_svg_draws_its_markup() {
    let (w, h) = (300u32, 200u32);
    let Some(mut shot) = try_shot(w, h) else { return };
    let (_app, loads, handle) = mount(&shot, HALVES);
    let rgba = shot.capture_rgba();

    assert_eq!(loads.get(), 1, "on_load fires");
    assert_eq!(handle.with(|h| h.intrinsic_size()).flatten(), Some((200.0, 100.0)));
    // Laid out at its intrinsic 200×100: 100 red then 100 blue pixels across.
    let mid = row(&rgba, w, 50);
    assert_eq!(halves(&mid), [('r', 100), ('b', 100)], "{mid}");
    assert!(mid.contains("rb"), "the halves meet without a blended pixel");
    // And 100 tall: nothing red or blue below it.
    assert_eq!(halves(&row(&rgba, w, 150)), []);
}

/// At a 2× pixel scale the document is rasterized at device pixels, not
/// stretched from a 1× bitmap: each half is 200 device pixels and the
/// red/blue edge falls between two adjacent device pixels.
#[test]
fn gpu_svg_is_crisp_at_retina_scale() {
    let (w, h) = (600u32, 400u32);
    let Some(mut shot) = try_shot(w, h) else { return };
    shot.set_scale(2.0);
    let (_app, _loads, _handle) = mount(&shot, HALVES);
    let rgba = shot.capture_rgba();
    let mid = row(&rgba, w, 100);
    assert_eq!(halves(&mid), [('r', 200), ('b', 200)], "{mid}");
    assert!(mid.contains("rb"), "a one-device-pixel edge");
}
