//! GPU icon strokes must be as heavy as a browser's (#2994).
//!
//! A browser strokes an SVG `<path>` as one outline and antialiases its
//! edge once. The GPU used to stroke every flattened segment as its own
//! capsule, each with its own soft edge, and composited them: wherever
//! capsules overlap — every joint, and all along a curve, flattened
//! into segments far shorter than the stroke is wide — the edge pixels
//! stacked up. Lucide's `eye` came out 1.15–1.32× the ink of headless
//! Chrome's render and `circle-dashed` 1.19–1.80× at 14–20px; straight
//! single-segment lines already matched.
//!
//! Two checks:
//! - Every pixel against the union model: the coverage of one stroked
//!   outline is `clamp(0.5 - (d - w/2) / px)`, `d` the distance to the
//!   nearest point of the path. This is what the stroke must paint, and
//!   it agrees with Chrome's render of the same SVGs to a mean of 0.01
//!   per pixel. A stacked edge breaks it by up to 0.6, a pixel no
//!   segment paints (a hole at a joint) by 1.
//! - Total ink against headless Chrome: the `CHROME_INK` values are the
//!   summed coverage of Chrome's render (`--headless=new
//!   --force-device-scale-factor={1,2}`, each icon as an inline
//!   `<svg width=N viewBox="0 0 24 24" stroke-width=2
//!   stroke-linecap=round stroke-linejoin=round>` at (2, 2) on white).
//!
//! Set `ICON_DUMP_DIR` to also write each render's red channel there,
//! for comparing against a fresh browser render.
//!
//! Run with: `cargo test -p render-wgpu --features headless`

#![cfg(feature = "headless")]

use render_wgpu::headless::Screenshotter;
use runtime_scene::Element;
use runtime_shared::{Color, FillRule, IconData, Length, StyleRules, Tokenized};

/// Where every icon sits, in points from the top-left.
const INSET: f32 = 2.0;
const SIZES: [f32; 3] = [14.0, 16.0, 20.0];
const SCALES: [u32; 2] = [1, 2];

const EYE: &[&str] = &[
    "M2.062 12.348a1 1 0 0 1 0-.696 10.75 10.75 0 0 1 19.876 0 1 1 0 0 1 0 .696 10.75 10.75 0 0 1-19.876 0",
    "M15 12a3 3 0 1 1-6 0a3 3 0 1 1 6 0",
];
const CIRCLE_DASHED: &[&str] = &[
    "M10.1 2.182a10 10 0 0 1 3.8 0",
    "M13.9 21.818a10 10 0 0 1-3.8 0",
    "M17.609 3.721a10 10 0 0 1 2.69 2.7",
    "M2.182 13.9a10 10 0 0 1 0-3.8",
    "M20.279 17.609a10 10 0 0 1-2.7 2.69",
    "M21.818 10.1a10 10 0 0 1 0 3.8",
    "M3.721 6.391a10 10 0 0 1 2.7-2.69",
    "M6.391 20.279a10 10 0 0 1-2.69-2.7",
];
const CHECK: &[&str] = &["M4 12L9 17L20 6"];
const TRIANGLE: &[&str] = &["M4 18L12 4L20 18Z"];

/// Summed coverage of headless Chrome's render, per size in [`SIZES`]:
/// `(1x, 2x)`.
const CHROME_INK: &[(&str, &[&str], [(f32, f32); 3])] = &[
    ("eye", EYE, [(49.7, 190.9), (63.8, 237.1), (97.1, 397.6)]),
    ("circle-dashed", CIRCLE_DASHED, [(28.7, 117.3), (37.3, 154.6), (60.1, 234.8)]),
    ("check", CHECK, [(16.8, 64.9), (22.0, 85.6), (32.6, 134.5)]),
];

/// One render may differ from Chrome's ink by this fraction. A single
/// straight segment, which never overlapped anything, already differs
/// by up to 0.2 at 1x: where a sub-pixel stroke lands decides how the
/// two antialiasing models (a one-pixel ramp here, area coverage in
/// Skia) split its edge.
const INK_TOLERANCE: f32 = 0.15;
/// An icon's ink summed over every size and scale, which averages out
/// that placement, may differ from Chrome's by this fraction.
const TOTAL_INK_TOLERANCE: f32 = 0.05;
/// Largest per-pixel difference from the union model: the curves are
/// flattened into chords, which sit up to 0.05 device px inside the arc.
const MODEL_TOLERANCE: f32 = 0.1;

fn px(v: f32) -> Option<Tokenized<Length>> {
    Some(Tokenized::Literal(Length::Px(v)))
}

/// A black `size`-point icon at ([`INSET`], [`INSET`]) on white.
fn icon_on_white(paths: &'static [&'static str], size: f32) -> Element {
    let data = IconData { view_box: (24, 24), paths, fill_rule: FillRule::NonZero, filled: false };
    runtime_vocabulary::view()
        .style(StyleRules {
            width: Some(Tokenized::Literal(Length::Percent(100.0))),
            height: Some(Tokenized::Literal(Length::Percent(100.0))),
            background: Some(Tokenized::Literal(Color("#ffffff".into()))),
            padding_top: px(INSET),
            padding_left: px(INSET),
            align_items: Some(runtime_shared::AlignItems::FlexStart),
            ..Default::default()
        })
        .child(
            runtime_vocabulary::builders::icon()
                .data(data)
                .color(Color("#000000".into()))
                .style(StyleRules {
                    width: px(size),
                    height: px(size),
                    flex_shrink: Some(Tokenized::Literal(0.0)),
                    ..Default::default()
                })
                .build(),
        )
        .build()
}

/// Per-pixel ink coverage (0 white, 1 black) of `paths` drawn at `size`
/// points and `scale`, on a square of `size + 2 * INSET` points. `None`
/// without a usable adapter.
fn render(name: &str, paths: &'static [&'static str], size: f32, scale: u32) -> Option<Vec<f32>> {
    let side = (size + 2.0 * INSET) as u32 * scale;
    let mut shot = match Screenshotter::new(side, side) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("[icon stroke parity] skipping — no usable wgpu adapter: {e}");
            return None;
        }
    };
    shot.set_scale(scale as f32);
    let _app = render_wgpu::newcore::start(shot.backend(), |_| {}, move || icon_on_white(paths, size));
    let red: Vec<u8> = shot.capture_rgba().chunks(4).map(|p| p[0]).collect();
    if let Ok(dir) = std::env::var("ICON_DUMP_DIR") {
        std::fs::write(format!("{dir}/gpu_{name}_{size}_{scale}x.gray"), &red).expect("dump");
    }
    Some(red.iter().map(|&r| 1.0 - r as f32 / 255.0).collect())
}

type Pt = (f32, f32);

/// A piece of an icon's outline in viewBox units.
enum Piece {
    Line(Pt, Pt),
    /// The minor arc from `.2` to `.3` on the circle about `.0` of
    /// radius `.1`.
    Arc(Pt, f32, Pt, Pt),
    Circle(Pt, f32),
}

fn sub(a: Pt, b: Pt) -> Pt {
    (a.0 - b.0, a.1 - b.1)
}
fn len(a: Pt) -> f32 {
    a.0.hypot(a.1)
}

impl Piece {
    fn distance(&self, p: Pt) -> f32 {
        match *self {
            Piece::Line(a, b) => {
                let (ab, ap) = (sub(b, a), sub(p, a));
                let l2 = ab.0 * ab.0 + ab.1 * ab.1;
                let t = if l2 > 0.0 { ((ap.0 * ab.0 + ap.1 * ab.1) / l2).clamp(0.0, 1.0) } else { 0.0 };
                len((ap.0 - ab.0 * t, ap.1 - ab.1 * t))
            }
            Piece::Circle(c, r) => (len(sub(p, c)) - r).abs(),
            Piece::Arc(c, r, a, b) => {
                let (ca, cb, cp) = (sub(a, c), sub(b, c), sub(p, c));
                let mid = (ca.0 + cb.0, ca.1 + cb.1);
                let cos = |u: Pt, v: Pt| (u.0 * v.0 + u.1 * v.1) / (len(u) * len(v));
                if len(cp) > 0.0 && cos(cp, mid) >= cos(ca, mid) {
                    (len(cp) - r).abs()
                } else {
                    len(sub(p, a)).min(len(sub(p, b)))
                }
            }
        }
    }
}

/// The centre of the circle of radius `r` through `a` and `b`, on the
/// side `toward` points to from the chord's midpoint.
fn centre(a: Pt, b: Pt, r: f32, toward: Pt) -> Pt {
    let m = ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
    let half = len(sub(b, a)) / 2.0;
    let off = (r * r - half * half).sqrt();
    let n = (toward.0 / len(toward), toward.1 / len(toward));
    (m.0 + n.0 * off, m.1 + n.1 * off)
}

/// Lucide `eye`: two corner arcs of radius 1, two lid arcs of radius
/// 10.75, and the pupil.
fn eye_pieces() -> Vec<Piece> {
    let (lb, lt, rt, rb) = ((2.062, 12.348), (2.062, 11.652), (21.938, 11.652), (21.938, 12.348));
    vec![
        Piece::Arc(centre(lb, lt, 1.0, (1.0, 0.0)), 1.0, lb, lt),
        Piece::Arc(centre(lt, rt, 10.75, (0.0, 1.0)), 10.75, lt, rt),
        Piece::Arc(centre(rt, rb, 1.0, (-1.0, 0.0)), 1.0, rt, rb),
        Piece::Arc(centre(rb, lb, 10.75, (0.0, -1.0)), 10.75, rb, lb),
        Piece::Circle((12.0, 12.0), 3.0),
    ]
}

/// Lucide `circle-dashed`: eight arcs of the circle of radius 10 about
/// the centre.
fn circle_dashed_pieces() -> Vec<Piece> {
    let dashes = [
        ((10.1, 2.182), (13.9, 2.182)),
        ((13.9, 21.818), (10.1, 21.818)),
        ((17.609, 3.721), (20.299, 6.421)),
        ((2.182, 13.9), (2.182, 10.1)),
        ((20.279, 17.609), (17.579, 20.299)),
        ((21.818, 10.1), (21.818, 13.9)),
        ((3.721, 6.391), (6.421, 3.701)),
        ((6.391, 20.279), (3.701, 17.579)),
    ];
    dashes.iter().map(|&(a, b)| Piece::Arc((12.0, 12.0), 10.0, a, b)).collect()
}

fn polyline_pieces(points: &[Pt]) -> Vec<Piece> {
    points.windows(2).map(|w| Piece::Line(w[0], w[1])).collect()
}

/// The coverage one stroked outline of `pieces` gives each pixel: the
/// renderer's one-device-pixel ramp centred on the stroke's edge.
fn union_model(pieces: &[Piece], size: f32, scale: u32) -> Vec<f32> {
    let side = (size + 2.0 * INSET) as u32 * scale;
    let points_per_unit = size / 24.0;
    let half_width = 1.0; // stroke-width 2, in viewBox units
    let mut out = Vec::with_capacity((side * side) as usize);
    for y in 0..side {
        for x in 0..side {
            // The pixel centre, in viewBox units.
            let to_vb = |c: u32| ((c as f32 + 0.5) / scale as f32 - INSET) / points_per_unit;
            let p = (to_vb(x), to_vb(y));
            let d = pieces.iter().map(|piece| piece.distance(p)).fold(f32::INFINITY, f32::min);
            let device_px = points_per_unit * scale as f32;
            out.push((0.5 - (d - half_width) * device_px).clamp(0.0, 1.0));
        }
    }
    out
}

#[test]
fn regression_gpu_icon_strokes_paint_their_edge_once() {
    let check: Vec<Pt> = vec![(4.0, 12.0), (9.0, 17.0), (20.0, 6.0)];
    let triangle: Vec<Pt> = vec![(4.0, 18.0), (12.0, 4.0), (20.0, 18.0), (4.0, 18.0)];
    let cases: [(&str, &'static [&'static str], Vec<Piece>); 4] = [
        ("eye", EYE, eye_pieces()),
        ("circle-dashed", CIRCLE_DASHED, circle_dashed_pieces()),
        ("check", CHECK, polyline_pieces(&check)),
        ("triangle", TRIANGLE, polyline_pieces(&triangle)),
    ];
    let mut failures = Vec::new();
    for (name, paths, pieces) in &cases {
        for size in SIZES {
            for scale in SCALES {
                let Some(gpu) = render(name, paths, size, scale) else { return };
                let model = union_model(pieces, size, scale);
                let side = (size + 2.0 * INSET) as usize * scale as usize;
                let (worst, at) = gpu
                    .iter()
                    .zip(&model)
                    .map(|(g, m)| (g - m).abs())
                    .enumerate()
                    .fold((0.0f32, 0usize), |acc, (i, d)| if d > acc.0 { (d, i) } else { acc });
                if worst > MODEL_TOLERANCE {
                    failures.push(format!(
                        "{name} {size}pt {scale}x: pixel ({}, {}) is {:.2}, one outline gives {:.2}",
                        at % side,
                        at / side,
                        gpu[at],
                        model[at],
                    ));
                }
            }
        }
    }
    assert!(failures.is_empty(), "strokes must antialias their edge once:\n{}", failures.join("\n"));
}

#[test]
fn regression_gpu_curved_icon_strokes_heavier_than_chrome() {
    let mut failures = Vec::new();
    for (name, paths, chrome) in CHROME_INK {
        let (mut gpu_total, mut chrome_total) = (0.0f32, 0.0f32);
        for (size, &(one, two)) in SIZES.iter().zip(chrome) {
            for (scale, expected) in [(1u32, one), (2, two)] {
                let Some(gpu) = render(name, paths, *size, scale) else { return };
                let ink: f32 = gpu.iter().sum();
                gpu_total += ink;
                chrome_total += expected;
                let ratio = ink / expected;
                if (ratio - 1.0).abs() > INK_TOLERANCE {
                    failures.push(format!("{name} {size}pt {scale}x: ink {ink:.1}, Chrome {expected:.1} ({ratio:.2}×)"));
                }
            }
        }
        let ratio = gpu_total / chrome_total;
        if (ratio - 1.0).abs() > TOTAL_INK_TOLERANCE {
            failures.push(format!("{name} over every size: ink {gpu_total:.1}, Chrome {chrome_total:.1} ({ratio:.2}×)"));
        }
    }
    assert!(failures.is_empty(), "icon strokes must weigh what Chrome's do:\n{}", failures.join("\n"));
}
