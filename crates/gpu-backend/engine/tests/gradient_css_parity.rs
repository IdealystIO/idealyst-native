//! GPU gradients must paint the same pixels as a browser.
//!
//! CSS Images 4 interpolates gradient stops in sRGB with
//! **premultiplied** alpha: a `transparent` stop (rgba 0,0,0,0)
//! contributes no colour, only coverage. The expected values below are
//! that rule worked out by hand (premultiply each stop, mix, composite
//! source-over a white page). Headless Chrome, drawing the same CSS
//! into 64px boxes, agreed with it to within one 8-bit step at every
//! sample point below.
//!
//! The regression these guard (#2986): the shader mixed straight-alpha
//! stops, so a fade from `transparent` to a colour dragged the middle
//! toward black. ade's chat-bottom fade (`transparent` →
//! `background` at 0.35 → `background`) drew visibly darker on the GPU
//! than on the web.
//!
//! Run with: `cargo test -p render-wgpu --features headless`

#![cfg(feature = "headless")]

use render_wgpu::headless::Screenshotter;
use runtime_scene::Element;
use runtime_shared::{
    Color, Gradient, GradientKind, GradientStop, Length, RadialExtent, StyleRules, Tokenized,
};

const W: u32 = 64;
const H: u32 = 64;
/// Two 8-bit steps either side, for rounding in the rasterizer.
const TOLERANCE: i32 = 2;

fn try_screenshotter() -> Option<Screenshotter> {
    match Screenshotter::new(W, H) {
        Ok(s) => Some(s),
        Err(e) => {
            eprintln!("[gradient parity] skipping — no usable wgpu adapter: {e}");
            None
        }
    }
}

fn full() -> Option<Tokenized<Length>> {
    Some(Tokenized::Literal(Length::Percent(100.0)))
}

/// A white page with one full-bleed view painting `gradient` on top.
fn gradient_over_white(gradient: Gradient) -> Element {
    runtime_vocabulary::view()
        .style(StyleRules {
            width: full(),
            height: full(),
            background: Some(Tokenized::Literal(Color("#ffffff".into()))),
            ..Default::default()
        })
        .child(
            runtime_vocabulary::view()
                .style(StyleRules {
                    width: full(),
                    height: full(),
                    background_gradient: Some(gradient),
                    ..Default::default()
                })
                .build(),
        )
        .build()
}

fn stops(list: &[(f32, &str)]) -> Vec<GradientStop> {
    list.iter()
        .map(|(offset, c)| GradientStop { offset: *offset, color: Color((*c).into()).into() })
        .collect()
}

/// The browser's pixel for straight-alpha sRGB `stops` sampled at `t`:
/// premultiply, mix in sRGB, then composite over white.
fn css_pixel_over_white(stops: &[(f32, [f32; 4])], t: f32) -> [i32; 3] {
    let premul = |[r, g, b, a]: [f32; 4]| [r * a, g * a, b * a, a];
    let t = t.clamp(stops[0].0, stops[stops.len() - 1].0);
    let i = stops.windows(2).position(|w| t <= w[1].0).unwrap_or(stops.len() - 2);
    let (o0, c0) = (stops[i].0, premul(stops[i].1));
    let (o1, c1) = (stops[i + 1].0, premul(stops[i + 1].1));
    let f = if o1 > o0 { (t - o0) / (o1 - o0) } else { 1.0 };
    let m: Vec<f32> = (0..4).map(|k| c0[k] + (c1[k] - c0[k]) * f).collect();
    // Source-over white with premultiplied source: rgb + (1 - a).
    [0, 1, 2].map(|k| ((m[k] + (1.0 - m[3])) * 255.0).round() as i32)
}

fn pixel(rgba: &[u8], x: u32, y: u32) -> [i32; 3] {
    let i = ((y * W + x) * 4) as usize;
    [rgba[i] as i32, rgba[i + 1] as i32, rgba[i + 2] as i32]
}

fn assert_close(label: &str, got: [i32; 3], want: [i32; 3]) {
    let off = (0..3).map(|k| (got[k] - want[k]).abs()).max().unwrap();
    assert!(
        off <= TOLERANCE,
        "{label}: GPU drew {got:?}, the browser draws {want:?} (off by {off})"
    );
}

/// Paint `gradient` and compare rows `ys` of column `x` with the CSS
/// value at each pixel centre's `t`.
fn check(label: &str, gradient: Gradient, srgb: &[(f32, [f32; 4])], samples: &[(u32, u32, f32)]) {
    let Some(mut shot) = try_screenshotter() else {
        return;
    };
    let _app = render_wgpu::newcore::start(shot.backend(), |_| {}, move || gradient_over_white(gradient.clone()));
    let rgba = shot.capture_rgba();
    for &(x, y, t) in samples {
        assert_close(&format!("{label} at ({x},{y}) t={t:.3}"), pixel(&rgba, x, y), css_pixel_over_white(srgb, t));
    }
}

/// `t` of pixel row `y` on a top→bottom (180deg) linear gradient.
fn row_t(y: u32) -> f32 {
    (y as f32 + 0.5) / H as f32
}

fn vertical_samples() -> Vec<(u32, u32, f32)> {
    [8u32, 16, 24, 32, 40, 48].iter().map(|&y| (W / 2, y, row_t(y))).collect()
}

/// `linear-gradient(180deg, transparent, #3366cc)` over white. Chrome
/// draws row 32 as rgb(151, 177, 229): the transparent end adds
/// coverage only. Mixing straight alpha drew about rgb(140, 153, 178).
#[test]
fn regression_2986_gradient_from_transparent_is_not_darkened() {
    check(
        "transparent → #3366cc",
        Gradient {
            kind: GradientKind::Linear { angle_deg: 180.0 },
            stops: stops(&[(0.0, "transparent"), (1.0, "#3366cc")]),
        },
        &[(0.0, [0.0, 0.0, 0.0, 0.0]), (1.0, [0.2, 0.4, 0.8, 1.0])],
        &vertical_samples(),
    );
}

/// ade's chat-bottom fade: `transparent`, then the page colour from
/// 35% down. Over white with a dark page colour the band above 35% must
/// fade straight from white to that colour, never through grey-black.
#[test]
fn regression_2986_ade_chat_fade_matches_browser() {
    check(
        "ade fade",
        Gradient {
            kind: GradientKind::Linear { angle_deg: 180.0 },
            stops: stops(&[(0.0, "transparent"), (0.35, "#1e2430"), (1.0, "#1e2430")]),
        },
        &[
            (0.0, [0.0, 0.0, 0.0, 0.0]),
            (0.35, [30.0 / 255.0, 36.0 / 255.0, 48.0 / 255.0, 1.0]),
            (1.0, [30.0 / 255.0, 36.0 / 255.0, 48.0 / 255.0, 1.0]),
        ],
        &[(32, 4, row_t(4)), (32, 11, row_t(11)), (32, 18, row_t(18)), (32, 40, row_t(40))],
    );
}

/// Two opaque colours mix in gamma-encoded sRGB, as CSS does by
/// default: Chrome draws row 32 of `linear-gradient(180deg, #ff0000,
/// #0000ff)` as rgb(125, 0, 129), not the linear-light ~rgb(188, 0, 188).
#[test]
fn gradient_between_opaque_colors_mixes_in_srgb() {
    check(
        "#ff0000 → #0000ff",
        Gradient {
            kind: GradientKind::Linear { angle_deg: 180.0 },
            stops: stops(&[(0.0, "#ff0000"), (1.0, "#0000ff")]),
        },
        &[(0.0, [1.0, 0.0, 0.0, 1.0]), (1.0, [0.0, 0.0, 1.0, 1.0])],
        &vertical_samples(),
    );
}

/// Semi-transparent stops: each colour counts in proportion to its own
/// alpha. Chrome draws row 32 of `rgba(255,0,0,1) → rgba(0,0,255,0.5)`
/// over white as rgb(190, 64, 129).
#[test]
fn regression_2986_gradient_weights_stops_by_their_alpha() {
    check(
        "red → half-blue",
        Gradient {
            kind: GradientKind::Linear { angle_deg: 180.0 },
            stops: stops(&[(0.0, "rgba(255, 0, 0, 1)"), (1.0, "rgba(0, 0, 255, 0.5)")]),
        },
        &[(0.0, [1.0, 0.0, 0.0, 1.0]), (1.0, [0.0, 0.0, 1.0, 0.5])],
        &vertical_samples(),
    );
}

/// The radial path shares the stop interpolation:
/// `radial-gradient(closest-side, transparent, #3366cc)`.
#[test]
fn regression_2986_radial_gradient_from_transparent_is_not_darkened() {
    // Along the centre row, t = |x + 0.5 - 32| / 32 (closest side of a
    // centred circle in a square box); the row centre is half a pixel
    // off the axis, which the radial distance picks up.
    let radial_t = |x: u32, y: u32| {
        let dx = (x as f32 + 0.5) / W as f32 - 0.5;
        let dy = (y as f32 + 0.5) / H as f32 - 0.5;
        ((dx / 0.5).powi(2) + (dy / 0.5).powi(2)).sqrt()
    };
    let samples: Vec<(u32, u32, f32)> =
        [36u32, 40, 44, 48, 52, 56].iter().map(|&x| (x, 32, radial_t(x, 32))).collect();
    check(
        "radial transparent → #3366cc",
        Gradient {
            kind: GradientKind::Radial {
                center: (0.5, 0.5),
                radius: 1.0,
                extent: RadialExtent::ClosestSide,
            },
            stops: stops(&[(0.0, "transparent"), (1.0, "#3366cc")]),
        },
        &[(0.0, [0.0, 0.0, 0.0, 0.0]), (1.0, [0.2, 0.4, 0.8, 1.0])],
        &samples,
    );
}
