//! Headless screenshot pipeline tests.
//!
//! Proves the offscreen path end-to-end: spin up a windowless wgpu
//! device, mount a real tree, render to an offscreen texture, read the
//! pixels back, and assert the content actually rasterized. Runs the
//! SAME `Renderer` + shaders the windowed host uses.
//!
//! The tree is a `runtime_scene::Element` built with the vocabulary
//! builders and mounted with
//! `render_wgpu::newcore::start(shot.backend(), register, build)` — the
//! same offscreen idiom `newcore-gpu-smoke`'s `NEWCORE_SMOKE_HEADLESS`
//! mode and `idea-ui-docs-gpu`'s render test use.
//!
//! Requires a usable wgpu adapter. On macOS Metal is always available;
//! on a GPU-less Linux box it needs a software adapter (Mesa lavapipe).
//! If no adapter exists at all, the tests **skip** (print + return)
//! rather than fail — a screenshot test can't run without a renderer,
//! and we don't want green CI to hinge on the runner having a GPU.
//!
//! Run with: `cargo test -p render-wgpu --features headless`

#![cfg(feature = "headless")]

use render_wgpu::headless::Screenshotter;
use runtime_scene::Element;
use runtime_shared::{Color, Length, StyleRules, Tokenized};

/// A root View that fills the whole viewport with a solid background
/// color. `hex` like `"#2255cc"`.
fn colored_fill(hex: &'static str) -> Element {
    runtime_vocabulary::view()
        .style(StyleRules {
            width: Some(Tokenized::Literal(Length::Percent(100.0))),
            height: Some(Tokenized::Literal(Length::Percent(100.0))),
            background: Some(Tokenized::Literal(Color(hex.to_string()))),
            ..Default::default()
        })
        .build()
}

/// `Some(shot)` if a wgpu adapter is available, else `None` (test skips).
fn try_screenshotter(w: u32, h: u32) -> Option<Screenshotter> {
    match Screenshotter::new(w, h) {
        Ok(s) => Some(s),
        Err(e) => {
            eprintln!("[headless test] skipping — no usable wgpu adapter: {e}");
            None
        }
    }
}

fn center_pixel(rgba: &[u8], w: u32, h: u32) -> [u8; 4] {
    let (cx, cy) = (w / 2, h / 2);
    let i = ((cy * w + cx) * 4) as usize;
    [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
}

#[test]
fn headless_renders_full_bleed_color_to_pixels() {
    let (w, h) = (96u32, 64u32);
    let Some(mut shot) = try_screenshotter(w, h) else {
        return;
    };
    let _app = render_wgpu::newcore::start(shot.backend(), |_| {}, || colored_fill("#2255cc")); // blue-dominant

    let rgba = shot.capture_rgba();
    assert_eq!(
        rgba.len(),
        (w * h * 4) as usize,
        "readback must be tightly-packed w*h*4 RGBA"
    );

    let [r, g, b, a] = center_pixel(&rgba, w, h);
    // Robust to sRGB/linear color-management differences: a #2255cc
    // fill must come back blue-dominant and opaque. (Exact channel
    // values depend on the blend/encoding path; dominance does not.)
    assert!(a > 200, "filled view must be opaque (alpha={a})");
    assert!(
        b > 120 && b > r && b > g,
        "center pixel must be blue-dominant for a #2255cc fill, got ({r},{g},{b},{a}). \
         If this is all-zero, the tree didn't render (layout/style/shader/readback broke)."
    );
}

/// A backdrop shows only where the frame's alpha lets it: a see-through
/// window (`runtime_shared::host::set_window_transparent`) clears to nothing
/// where the app draws nothing, and the default clear stays opaque white.
#[test]
fn a_see_through_window_clears_to_transparent_where_nothing_draws() {
    let (w, h) = (32u32, 32u32);
    let Some(mut shot) = try_screenshotter(w, h) else {
        return;
    };
    let _app = render_wgpu::newcore::start(shot.backend(), |_| {}, || runtime_vocabulary::view().build());
    runtime_shared::host::set_window_transparent(false);
    assert_eq!(center_pixel(&shot.capture_rgba(), w, h), [255, 255, 255, 255], "opaque white by default");
    runtime_shared::host::set_window_transparent(true);
    assert_eq!(center_pixel(&shot.capture_rgba(), w, h)[3], 0, "nothing drawn: see-through");
    runtime_shared::host::set_window_transparent(false);
}

/// The GPU engine cleared every frame to white whatever the theme said
/// (`set_app_background` was the trait's no-op), so a dark theme showed
/// white wherever its tree painted nothing: the letterbox, the safe-area
/// edges, a root with no background. The frame now clears to the theme's
/// app background, and follows a swap.
#[test]
fn regression_gpu_dark_theme_showed_white_edges() {
    use runtime_vocabulary::caps::AppEnvOps;
    let (w, h) = (32u32, 32u32);
    let Some(mut shot) = try_screenshotter(w, h) else {
        return;
    };
    let _app = render_wgpu::newcore::start(shot.backend(), |_| {}, || runtime_vocabulary::view().build());
    runtime_shared::host::set_window_transparent(false);
    let theme = |hex: &str| Tokenized::Token { name: "background", fallback: Color(hex.to_string()) };
    shot.backend().borrow_mut().set_app_background(&theme("#102030"));
    assert_eq!(center_pixel(&shot.capture_rgba(), w, h), [0x10, 0x20, 0x30, 255], "the theme's background");
    shot.backend().borrow_mut().set_app_background(&theme("#f0e0d0"));
    assert_eq!(center_pixel(&shot.capture_rgba(), w, h), [0xf0, 0xe0, 0xd0, 255], "a swap re-themes it");
}

#[test]
fn headless_distinguishes_distinct_colors() {
    let (w, h) = (64u32, 64u32);
    let Some(mut blue) = try_screenshotter(w, h) else {
        return;
    };
    let _blue_app = render_wgpu::newcore::start(blue.backend(), |_| {}, || colored_fill("#2233dd"));
    let blue_px = center_pixel(&blue.capture_rgba(), w, h);

    let Some(mut red) = try_screenshotter(w, h) else {
        return;
    };
    let _red_app = render_wgpu::newcore::start(red.backend(), |_| {}, || colored_fill("#dd3322"));
    let red_px = center_pixel(&red.capture_rgba(), w, h);

    // Proves the renderer paints the actual content, not a constant
    // clear color: blue fill is blue-dominant, red fill is red-dominant.
    assert!(
        blue_px[2] > blue_px[0],
        "blue fill center should be blue-dominant, got {blue_px:?}"
    );
    assert!(
        red_px[0] > red_px[2],
        "red fill center should be red-dominant, got {red_px:?}"
    );
}

#[test]
fn headless_encodes_png() {
    let (w, h) = (48u32, 48u32);
    let Some(mut shot) = try_screenshotter(w, h) else {
        return;
    };
    let _app = render_wgpu::newcore::start(shot.backend(), |_| {}, || colored_fill("#33aa55"));
    let png = shot.capture_png().expect("PNG encode");
    // PNG magic number.
    assert!(
        png.starts_with(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]),
        "output must be a PNG (magic header)"
    );
    assert!(
        png.len() > 67,
        "PNG must carry more than just the header/IHDR"
    );
}

// ---------------------------------------------------------------------------
// Patterned borders
// ---------------------------------------------------------------------------

/// A black root holding a `bw`-px white-bordered box of `w × h` at the
/// origin, with corner `radius` and border `style`.
fn bordered_box(
    w: f32,
    h: f32,
    bw: f32,
    radius: f32,
    style: Option<runtime_shared::BorderStyle>,
) -> Element {
    let white = || Some(Tokenized::Literal(Color("#ffffff".to_string())));
    let px = |v: f32| Some(Tokenized::Literal(Length::Px(v)));
    runtime_vocabulary::view()
        .style(StyleRules {
            width: Some(Tokenized::Literal(Length::Percent(100.0))),
            height: Some(Tokenized::Literal(Length::Percent(100.0))),
            background: Some(Tokenized::Literal(Color("#000000".to_string()))),
            ..Default::default()
        })
        .child(
            runtime_vocabulary::view()
                .style(StyleRules {
                    width: px(w),
                    height: px(h),
                    border_top_width: Some(Tokenized::Literal(bw)),
                    border_right_width: Some(Tokenized::Literal(bw)),
                    border_bottom_width: Some(Tokenized::Literal(bw)),
                    border_left_width: Some(Tokenized::Literal(bw)),
                    border_top_color: white(),
                    border_right_color: white(),
                    border_bottom_color: white(),
                    border_left_color: white(),
                    border_top_left_radius: px(radius),
                    border_top_right_radius: px(radius),
                    border_bottom_right_radius: px(radius),
                    border_bottom_left_radius: px(radius),
                    border_style: style,
                    ..Default::default()
                })
                .build(),
        )
        .build()
}

/// Ink flags along row `y` for x in `x0..x1` (bright = inked).
fn row_ink(rgba: &[u8], w: u32, y: u32, x0: u32, x1: u32) -> Vec<bool> {
    (x0..x1)
        .map(|x| {
            let i = ((y * w + x) * 4) as usize;
            rgba[i] > 128 && rgba[i + 1] > 128 && rgba[i + 2] > 128
        })
        .collect()
}

/// Optional eyeballing: `DASHED_BORDER_PNG_DIR=/some/dir` writes each
/// patterned-border capture there as a PNG.
fn maybe_dump(shot: &mut Screenshotter, name: &str) {
    if let Ok(dir) = std::env::var("DASHED_BORDER_PNG_DIR") {
        let png = shot.capture_png().expect("PNG encode");
        std::fs::write(std::path::Path::new(&dir).join(name), png).expect("write PNG");
    }
}

/// Bug: `border_style: Dashed` was ignored by the GPU engine — the rect
/// shader drew its unbroken SDF ring. The top edge of a dashed box must
/// show gaps where the solid box's edge is continuous.
#[test]
fn regression_gpu_dashed_border_not_painted_as_solid_ring() {
    let (w, h) = (96u32, 64u32);
    let Some(mut solid) = try_screenshotter(w, h) else {
        return;
    };
    let _a = render_wgpu::newcore::start(solid.backend(), |_| {}, || {
        bordered_box(62.0, 42.0, 2.0, 0.0, None)
    });
    let solid_rgba = solid.capture_rgba();
    maybe_dump(&mut solid, "gpu_solid_box.png");
    let solid_row = row_ink(&solid_rgba, w, 1, 4, 58);
    assert!(solid_row.iter().all(|&on| on), "solid top edge is continuous: {solid_row:?}");

    let Some(mut dashed) = try_screenshotter(w, h) else {
        return;
    };
    let _b = render_wgpu::newcore::start(dashed.backend(), |_| {}, || {
        bordered_box(62.0, 42.0, 2.0, 0.0, Some(runtime_shared::BorderStyle::Dashed))
    });
    let rgba = dashed.capture_rgba();
    maybe_dump(&mut dashed, "gpu_dashed_box.png");
    let row = row_ink(&rgba, w, 1, 4, 58);
    assert!(row.iter().any(|&on| on), "dashed edge has ink: {row:?}");
    assert!(row.iter().any(|&on| !on), "dashed edge has gaps: {row:?}");
    // The interior stays unpainted (the ring is gone, not just broken).
    assert_eq!(row_ink(&rgba, w, 10, 10, 50).iter().filter(|&&on| on).count(), 0);
}

/// A dotted pill: the straight top edge alternates dot / gap, and the
/// rounded ends carry ink too (the marks follow the arc).
#[test]
fn headless_dotted_pill_has_dots_on_edges_and_arcs() {
    let (w, h) = (128u32, 48u32);
    let Some(mut shot) = try_screenshotter(w, h) else {
        return;
    };
    let _app = render_wgpu::newcore::start(shot.backend(), |_| {}, || {
        bordered_box(100.0, 24.0, 2.0, 12.0, Some(runtime_shared::BorderStyle::Dotted))
    });
    let rgba = shot.capture_rgba();
    maybe_dump(&mut shot, "gpu_dotted_pill.png");
    let top = row_ink(&rgba, w, 1, 14, 86);
    let transitions = top.windows(2).filter(|p| p[0] != p[1]).count();
    assert!(transitions > 20, "dots alternate along the top edge: {top:?}");
    // The right-hand arc's outermost column (x ≈ 99, y = 12) is inked
    // somewhere near its middle.
    let arc_ink = (8..17).any(|y| row_ink(&rgba, w, y, 97, 100).iter().any(|&on| on));
    assert!(arc_ink, "the rounded end carries dots");
}


/// Bug: `rect.wgsl` computed the solid ring's coverage with the SDF sign
/// inverted (`-d`), which placed the ring OUTSIDE the quad — a solid
/// border painted nothing (a square box lit 0 pixels; rounded boxes lit
/// only slivers past their corners). The ring must be exactly the
/// border band: 62×42 minus the 58×38 interior = 400 pixels.
#[test]
fn regression_gpu_solid_border_ring_painted_nothing() {
    let (w, h) = (96u32, 64u32);
    let Some(mut shot) = try_screenshotter(w, h) else {
        return;
    };
    let _app = render_wgpu::newcore::start(shot.backend(), |_| {}, || {
        bordered_box(62.0, 42.0, 2.0, 0.0, None)
    });
    let rgba = shot.capture_rgba();
    let lit = rgba.chunks_exact(4).filter(|p| p[0] > 128).count();
    assert_eq!(lit, 400, "solid 2px ring on a 62×42 box");
    assert_eq!(row_ink(&rgba, w, 10, 10, 50).iter().filter(|&&on| on).count(), 0);
}

/// The border fades with its node: at `opacity: 0.5` a white ring over
/// black comes out mid-grey, dashed marks included.
#[test]
fn headless_border_fades_with_node_opacity() {
    let (w, h) = (96u32, 64u32);
    for style in [None, Some(runtime_shared::BorderStyle::Dashed)] {
        let Some(mut shot) = try_screenshotter(w, h) else {
            return;
        };
        let _app = render_wgpu::newcore::start(shot.backend(), |_| {}, move || {
            let root = bordered_box(62.0, 42.0, 2.0, 0.0, style);
            runtime_vocabulary::view()
                .style(StyleRules {
                    width: Some(Tokenized::Literal(Length::Percent(100.0))),
                    height: Some(Tokenized::Literal(Length::Percent(100.0))),
                    opacity: Some(Tokenized::Literal(0.5)),
                    ..Default::default()
                })
                .child(root)
                .build()
        });
        let rgba = shot.capture_rgba();
        // (4, 1): inside the first dash / on the solid ring.
        let i = ((1 * w + 4) * 4) as usize;
        let r = rgba[i];
        assert!((60..=200).contains(&r), "{style:?}: half-faded white, got {r}");
    }
}

// ---------------------------------------------------------------------------
// image() sources (docs/image-src.md)
// ---------------------------------------------------------------------------

/// A black root holding a 100%×100% `image(src)` with `fit: Fill`.
fn full_bleed_image(src: &'static str) -> Element {
    runtime_vocabulary::view()
        .style(StyleRules {
            width: Some(Tokenized::Literal(Length::Percent(100.0))),
            height: Some(Tokenized::Literal(Length::Percent(100.0))),
            background: Some(Tokenized::Literal(Color("#000000".to_string()))),
            ..Default::default()
        })
        .child(
            runtime_vocabulary::image()
                .src(src)
                .style(StyleRules {
                    width: Some(Tokenized::Literal(Length::Percent(100.0))),
                    height: Some(Tokenized::Literal(Length::Percent(100.0))),
                    object_fit: Some(runtime_shared::ObjectFit::Fill),
                    ..Default::default()
                })
                .build(),
        )
        .build()
}

/// Bug: the renderer treated every non-`asset://` src as a file path, so
/// an SVG `data:` URI (CrewForge's `BrandLockup` logo) drew the gray
/// missing-image placeholder. It now decodes in place and rasterizes
/// through resvg: a red SVG fills the frame red.
#[test]
fn regression_svg_data_uri_renders() {
    let (w, h) = (64u32, 32u32);
    let Some(mut shot) = try_screenshotter(w, h) else {
        return;
    };
    let src = runtime_shared::image_src::vectors::SVG_2X1_PERCENT;
    let _app = render_wgpu::newcore::start(shot.backend(), |_| {}, move || full_bleed_image(src));
    let [r, g, b, a] = center_pixel(&shot.capture_rgba(), w, h);
    assert!(
        a > 200 && r > 200 && g < 60 && b < 60,
        "a red SVG data: URI must paint red, got ({r},{g},{b},{a})"
    );
}

/// Same path for a bitmap `data:` URI (1×1 red PNG stretched).
#[test]
fn png_data_uri_renders() {
    let (w, h) = (32u32, 32u32);
    let Some(mut shot) = try_screenshotter(w, h) else {
        return;
    };
    let src = runtime_shared::image_src::vectors::PNG_1X1_BASE64;
    let _app = render_wgpu::newcore::start(shot.backend(), |_| {}, move || full_bleed_image(src));
    let [r, g, b, a] = center_pixel(&shot.capture_rgba(), w, h);
    assert!(
        a > 200 && r > 200 && g < 60 && b < 60,
        "a red PNG data: URI must paint red, got ({r},{g},{b},{a})"
    );
}

// ---------------------------------------------------------------------------
// Two-axis scroll + sticky
// ---------------------------------------------------------------------------

/// A full-bleed black `scroll_view(axis = Both)` whose 300×300 content
/// holds a 20×20 red `Position::Sticky` box (`top: 0`, `left: 0`) laid
/// out at (40, 40).
fn two_axis_scroller_with_sticky_corner() -> Element {
    let px = |v: f32| Some(Tokenized::Literal(Length::Px(v)));
    let pct = |v: f32| Some(Tokenized::Literal(Length::Percent(v)));
    let black = || Some(Tokenized::Literal(Color("#000000".to_string())));
    runtime_vocabulary::scroll_view()
        .axis(runtime_shared::ScrollAxis::Both)
        .style(StyleRules { width: pct(100.0), height: pct(100.0), background: black(), ..Default::default() })
        .child(
            runtime_vocabulary::view()
                .style(StyleRules { width: px(300.0), height: px(300.0), background: black(), ..Default::default() })
                .child(
                    runtime_vocabulary::view()
                        .style(StyleRules {
                            position: Some(runtime_shared::Position::Sticky),
                            top: px(0.0),
                            left: px(0.0),
                            margin_top: px(40.0),
                            margin_left: px(40.0),
                            width: px(20.0),
                            height: px(20.0),
                            background: Some(Tokenized::Literal(Color("#ff0000".to_string()))),
                            ..Default::default()
                        })
                        .build(),
                )
                .build(),
        )
        .build()
}

fn pixel(rgba: &[u8], w: u32, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * w + x) * 4) as usize;
    [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
}

fn is_red([r, g, b, _]: [u8; 4]) -> bool {
    r > 200 && g < 60 && b < 60
}

/// `Position::Sticky` with `top` + `left` inside a two-axis scroller
/// pins on BOTH axes: scrolled past it on X and Y, the box parks at the
/// scrollport's top-left corner; scrolled past it on X only, it parks
/// at the left edge and keeps its laid-out row. Drives the real render
/// walk (the scroll offsets the sticky hook reads, the clip, the draw
/// origin) rather than the pin arithmetic alone.
#[test]
fn headless_sticky_top_left_pins_on_both_axes_of_a_two_axis_scroller() {
    use render_wgpu::NodeKind;
    let (w, h) = (100u32, 100u32);
    let Some(mut shot) = try_screenshotter(w, h) else {
        return;
    };
    let app = render_wgpu::newcore::start(shot.backend(), |_| {}, two_axis_scroller_with_sticky_corner);
    let sv = {
        let mut nodes = app.with_realized(|r| r.collect_nodes());
        assert_eq!(nodes.len(), 1, "single-root contract");
        nodes.pop().expect("len checked")
    };
    assert!(matches!(sv.borrow().kind, NodeKind::ScrollView { .. }), "root is the scroller");
    let scroll_to = |x: f32, y: f32| {
        if let NodeKind::ScrollView { offset_x, offset_y, .. } = &mut sv.borrow_mut().kind {
            *offset_x = x;
            *offset_y = y;
        }
    };

    // Unscrolled: the box sits at its laid-out (40, 40).
    let rgba = shot.capture_rgba();
    assert!(is_red(pixel(&rgba, w, 50, 50)), "laid-out box at (40,40)");
    assert!(!is_red(pixel(&rgba, w, 10, 10)), "nothing at the corner yet");

    // Scrolled 100 past it on both axes: pinned to the corner.
    scroll_to(100.0, 100.0);
    let rgba = shot.capture_rgba();
    assert!(
        is_red(pixel(&rgba, w, 10, 10)),
        "top+left sticky must pin at the scrollport's top-left on both axes, got {:?}",
        pixel(&rgba, w, 10, 10),
    );

    // Scrolled on X only: pinned to the left edge, still at row 40.
    scroll_to(100.0, 0.0);
    let rgba = shot.capture_rgba();
    assert!(is_red(pixel(&rgba, w, 10, 50)), "left pin keeps the laid-out row");
    assert!(!is_red(pixel(&rgba, w, 10, 10)), "no vertical pin without vertical scroll");
}

// ---------------------------------------------------------------------------
// z_index paint order
// ---------------------------------------------------------------------------

/// A 40×40 absolute box at (20, 12) filled `hex` — two overlap exactly.
fn stacked_box(hex: &'static str, z_index: Option<i32>) -> Element {
    let px = |v| Some(Tokenized::Literal(Length::Px(v)));
    runtime_vocabulary::view()
        .style(StyleRules {
            width: px(40.0),
            height: px(40.0),
            position: Some(runtime_shared::Position::Absolute),
            left: px(20.0),
            top: px(12.0),
            z_index,
            background: Some(Tokenized::Literal(Color(hex.to_string()))),
            ..Default::default()
        })
        .build()
}

/// The overlap's center pixel for a red-then-blue pair where red (the
/// FIRST sibling) carries `red_z`.
fn overlap_pixel(red_z: Option<i32>) -> Option<[u8; 4]> {
    let (w, h) = (96u32, 64u32);
    let mut shot = try_screenshotter(w, h)?;
    let _app = render_wgpu::newcore::start(shot.backend(), |_| {}, move || {
        runtime_vocabulary::view()
            .style(StyleRules {
                width: Some(Tokenized::Literal(Length::Percent(100.0))),
                height: Some(Tokenized::Literal(Length::Percent(100.0))),
                ..Default::default()
            })
            .child(stacked_box("#ff0000", red_z))
            .child(stacked_box("#0000ff", None))
            .build()
    });
    let rgba = shot.capture_rgba();
    let i = ((32 * w + 40) * 4) as usize;
    Some([rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]])
}

/// Regression: the renderer sorted siblings by the animated `ZIndex`
/// (and sticky) only, so a static `z_index` on the FIRST of two
/// overlapping siblings left the later one painted on top. Without the
/// `z_index`, tree order paints the later sibling on top.
#[test]
fn regression_gpu_static_z_index_paints_earlier_sibling_on_top() {
    let Some([r, _, b, _]) = overlap_pixel(Some(1)) else { return };
    assert!(r > 200 && b < 50, "raised first sibling (red) must win, got r={r} b={b}");
    let Some([r, _, b, _]) = overlap_pixel(None) else { return };
    assert!(b > 200 && r < 50, "tree order: later sibling (blue) wins, got r={r} b={b}");
}

// ---------------------------------------------------------------------------
// z_index across a virtualizer's rows
// ---------------------------------------------------------------------------

const ROW_COLORS: [&str; 3] = ["#ff0000", "#00ff00", "#0000ff"];

/// Which of the red/green/blue rows covers the overlap's center pixel.
fn top_row(shot: &mut Screenshotter) -> &'static str {
    let w = shot.size().0;
    let rgba = shot.capture_rgba();
    let i = ((32 * w + 40) * 4) as usize;
    match [rgba[i], rgba[i + 1], rgba[i + 2]] {
        [r, g, b] if r > 200 && g < 50 && b < 50 => "red",
        [r, g, b] if g > 200 && r < 50 && b < 50 => "green",
        [r, g, b] if b > 200 && r < 50 && g < 50 => "blue",
        px => panic!("overlap pixel is no row's color: {px:?}"),
    }
}

/// The virtualizer's mounted row roots, in row order.
fn virtualizer_rows(shot: &Screenshotter) -> Vec<render_wgpu::WgpuNode> {
    fn find(n: &render_wgpu::WgpuNode) -> Option<render_wgpu::WgpuNode> {
        if matches!(n.borrow().kind, render_wgpu::NodeKind::Virtualizer { .. }) {
            return Some(n.clone());
        }
        let children = n.borrow().children.clone();
        children.iter().find_map(find)
    }
    let root = shot.backend().borrow().root().expect("mounted");
    let virt = find(&root).expect("a virtualizer node");
    let rows = virt.borrow().children.clone();
    rows
}

/// `z_index` on a virtualizer item's root orders that ROW against the
/// neighbouring rows, as on web where rows are plain siblings in one
/// container: rows mounted through the vocabulary's virtualizer handler
/// paint by the item root's effective z, ties in row order; a reactive
/// restyle and an animated `ZIndex` re-order them; a data refill's fresh
/// rows take the new items' z.
#[test]
fn virtualizer_row_z_index_paints_row_over_neighbouring_rows() {
    let (w, h) = (96u32, 64u32);
    let Some(mut shot) = try_screenshotter(w, h) else { return };
    type Signals = (runtime_world::Signal<Vec<Option<i32>>>, runtime_world::Signal<Option<i32>>);
    let slot: std::rc::Rc<std::cell::Cell<Option<Signals>>> = Default::default();
    let out = slot.clone();
    let app = render_wgpu::newcore::start(shot.backend(), |_| {}, move || {
        let zs = runtime_world::signal(vec![Some(1), None, None]);
        let lift = runtime_world::signal(None::<i32>);
        out.set(Some((zs, lift)));
        let px = |v| Some(Tokenized::Literal(Length::Px(v)));
        let row_rules = move |i: usize, z_index: Option<i32>| {
            std::rc::Rc::new(StyleRules {
                width: px(40.0),
                height: px(40.0),
                position: Some(runtime_shared::Position::Absolute),
                left: px(20.0),
                top: px(12.0),
                z_index,
                background: Some(Tokenized::Literal(Color(ROW_COLORS[i].to_string()))),
                ..Default::default()
            })
        };
        runtime_vocabulary::builders::virtualizer(
            move || zs.get().len(),
            |i| i as u64,
            runtime_shared::primitives::virtualizer::ItemSize::Known(std::rc::Rc::new(|_| 40.0)),
            move |i| {
                let z = zs.get()[i];
                if i == 1 {
                    // The middle row's z follows `lift` reactively.
                    runtime_vocabulary::view().style(move || row_rules(1, lift.get().or(z))).build()
                } else {
                    runtime_vocabulary::view().style(row_rules(i, z)).build()
                }
            },
        )
        .style(StyleRules {
            width: Some(Tokenized::Literal(Length::Percent(100.0))),
            height: Some(Tokenized::Literal(Length::Percent(100.0))),
            ..Default::default()
        })
        .build()
    });
    let (zs, lift) = slot.get().expect("build ran");
    let settle = || {
        app.world().flush();
        runtime_shared::scheduling::drain_buffered_microtasks();
    };
    // Rows mount from the frame: the first capture lays them out.
    assert_eq!(top_row(&mut shot), "red", "the raised first row paints over later rows");
    assert_eq!(virtualizer_rows(&shot).len(), 3, "rows mounted");

    lift.set(Some(2));
    settle();
    assert_eq!(top_row(&mut shot), "green", "restyled middle row rises");
    lift.set(None);
    settle();
    assert_eq!(top_row(&mut shot), "red", "dropping the raise restores the order");

    zs.set(vec![None, None, None]);
    settle();
    assert_eq!(top_row(&mut shot), "blue", "refilled rows carry no stale z: row order");

    let rows = virtualizer_rows(&shot);
    render_wgpu::set_animated_f32(&rows[0], runtime_shared::animation::AnimProp::ZIndex, 1.0);
    assert_eq!(top_row(&mut shot), "red", "animated ZIndex raises the first row");
    drop(app);
}

// ---------------------------------------------------------------------------
// Text density
// ---------------------------------------------------------------------------

/// Black text on a white root, at 20 logical px.
fn black_label(s: &'static str) -> Element {
    runtime_vocabulary::view()
        .style(StyleRules {
            width: Some(Tokenized::Literal(Length::Percent(100.0))),
            height: Some(Tokenized::Literal(Length::Percent(100.0))),
            background: Some(Tokenized::Literal(Color("#ffffff".to_string()))),
            ..Default::default()
        })
        .child(
            runtime_vocabulary::builders::text()
                .content(s)
                .style(StyleRules {
                    color: Some(Tokenized::Literal(Color("#000000".to_string()))),
                    font_size: Some(Tokenized::Literal(Length::Px(20.0))),
                    ..Default::default()
                })
                .build(),
        )
        .build()
}

/// Of the 2×2 physical-pixel blocks that touch ink, the share whose four
/// pixels differ by more than `spread`. A glyph drawn at 1x and stretched
/// to 2x has each logical pixel cover a whole 2×2 block, so its blocks are
/// near-flat; a glyph rasterized at 2x has edges inside blocks.
fn split_block_share(rgba: &[u8], w: u32, h: u32, spread: u8) -> f32 {
    let lum = |x: u32, y: u32| pixel(rgba, w, x, y)[1];
    let (mut inked, mut split) = (0u32, 0u32);
    for by in (0..h - 1).step_by(2) {
        for bx in (0..w - 1).step_by(2) {
            let px = [
                lum(bx, by),
                lum(bx + 1, by),
                lum(bx, by + 1),
                lum(bx + 1, by + 1),
            ];
            let (lo, hi) = (*px.iter().min().unwrap(), *px.iter().max().unwrap());
            if lo < 250 {
                inked += 1;
                if hi - lo > spread {
                    split += 1;
                }
            }
        }
    }
    assert!(inked > 20, "the label drew no ink ({inked} blocks)");
    split as f32 / inked as f32
}

/// Bug: on a 2x surface text was rasterized at the logical size and the
/// render pass stretched it, so every glyph came out pixelated while
/// rects and borders stayed sharp. Glyphs must be rasterized at the
/// surface's density.
#[test]
fn regression_gpu_text_rasterized_at_logical_size_on_a_2x_surface() {
    let (w, h) = (320u32, 64u32);
    let Some(mut shot) = try_screenshotter(w, h) else {
        return;
    };
    shot.set_scale(2.0);
    let _app =
        render_wgpu::newcore::start(shot.backend(), |_| {}, || black_label("Hamburgefonstiv"));
    maybe_dump(&mut shot, "text_2x.png");
    let share = split_block_share(&shot.capture_rgba(), w, h, 60);
    eprintln!("split 2x2 block share at 2x: {share}");
    assert!(
        share > 0.25,
        "glyph edges must fall inside 2x2 blocks on a 2x surface; only {share} of inked blocks do (stretched 1x bitmap)"
    );
}

// ---------------------------------------------------------------------------
// Color contract: sRGB numbers stored as-is, like CSS
// ---------------------------------------------------------------------------

/// `#737373` as a byte. Every paint path must store it unchanged: the
/// target holds sRGB numbers and the renderer blends in that space.
const GRAY: u8 = 0x73;

/// Large gray text on white, so stem interiors are fully covered.
fn gray_label() -> Element {
    runtime_vocabulary::view()
        .style(StyleRules {
            width: Some(Tokenized::Literal(Length::Percent(100.0))),
            height: Some(Tokenized::Literal(Length::Percent(100.0))),
            background: Some(Tokenized::Literal(Color("#ffffff".to_string()))),
            ..Default::default()
        })
        .child(
            runtime_vocabulary::builders::text()
                .content("IIII")
                .style(StyleRules {
                    color: Some(Tokenized::Literal(Color("#737373".to_string()))),
                    font_size: Some(Tokenized::Literal(Length::Px(80.0))),
                    ..Default::default()
                })
                .build(),
        )
        .build()
}

/// Bug: the text pass converted glyph colors to linear before
/// writing them to a target that stores sRGB numbers, so
/// every non-black text came out far darker than on web (#737373 drew
/// as ~44 instead of 115) while rects of the same color were exact.
#[test]
fn regression_gpu_text_color_darkened_by_linear_conversion() {
    let (w, h) = (240u32, 120u32);
    let Some(mut shot) = try_screenshotter(w, h) else {
        return;
    };
    let _app = render_wgpu::newcore::start(shot.backend(), |_| {}, gray_label);
    maybe_dump(&mut shot, "text_gray.png");
    let rgba = shot.capture_rgba();
    let darkest = (0..h)
        .flat_map(|y| (0..w).map(move |x| (x, y)))
        .map(|(x, y)| pixel(&rgba, w, x, y)[1])
        .min()
        .unwrap();
    assert!(
        darkest.abs_diff(GRAY) <= 4,
        "a #737373 stem must store {GRAY}, got {darkest}"
    );
}

/// Bug: images were uploaded as `Rgba8UnormSrgb`, so sampling decoded
/// their bytes to linear and the non-sRGB target stored those linear
/// numbers: every image drew darker than on web.
#[test]
fn regression_gpu_image_darkened_by_srgb_decode() {
    let (w, h) = (32u32, 32u32);
    let Some(mut shot) = try_screenshotter(w, h) else {
        return;
    };
    let src = "data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='4' height='4'%3E%3Crect width='4' height='4' fill='%23737373'/%3E%3C/svg%3E";
    let _app = render_wgpu::newcore::start(shot.backend(), |_| {}, move || full_bleed_image(src));
    let [r, g, b, _] = center_pixel(&shot.capture_rgba(), w, h);
    for c in [r, g, b] {
        assert!(
            c.abs_diff(GRAY) <= 2,
            "a #737373 image must store {GRAY}, got ({r},{g},{b})"
        );
    }
}

// ---------------------------------------------------------------------------
// overflow: hidden
// ---------------------------------------------------------------------------

/// A 100×100 card on black: white 4px border, 20px radius,
/// `overflow: hidden`, holding `child`.
fn clipping_card(child: Element) -> Element {
    let white = || Some(Tokenized::Literal(Color("#ffffff".to_string())));
    let px = |v: f32| Some(Tokenized::Literal(Length::Px(v)));
    let full = || Some(Tokenized::Literal(Length::Percent(100.0)));
    runtime_vocabulary::view()
        .style(StyleRules {
            width: full(),
            height: full(),
            background: Some(Tokenized::Literal(Color("#000000".to_string()))),
            ..Default::default()
        })
        .child(
            runtime_vocabulary::view()
                .style(StyleRules {
                    width: px(100.0),
                    height: px(100.0),
                    border_top_width: Some(Tokenized::Literal(4.0)),
                    border_right_width: Some(Tokenized::Literal(4.0)),
                    border_bottom_width: Some(Tokenized::Literal(4.0)),
                    border_left_width: Some(Tokenized::Literal(4.0)),
                    border_top_color: white(),
                    border_right_color: white(),
                    border_bottom_color: white(),
                    border_left_color: white(),
                    border_top_left_radius: px(20.0),
                    border_top_right_radius: px(20.0),
                    border_bottom_right_radius: px(20.0),
                    border_bottom_left_radius: px(20.0),
                    overflow: Some(runtime_shared::Overflow::Hidden),
                    ..Default::default()
                })
                .child(child)
                .build(),
        )
        .build()
}

/// The border shows over the child, the rounded corner stays black,
/// and the child fills the padding box.
fn assert_clipped_to_card(rgba: &[u8], w: u32) {
    let [r, g, b, _] = pixel(rgba, w, 50, 1);
    assert!(r > 230 && g > 230 && b > 230, "the top border must show over the child, got ({r},{g},{b})");
    let [r, g, b, _] = pixel(rgba, w, 2, 2);
    assert!(r < 30 && g < 30 && b < 30, "outside the rounded corner must stay black, got ({r},{g},{b})");
    let [r, g, b, _] = pixel(rgba, w, 50, 50);
    assert!(r > 230 && g < 30 && b < 30, "the child fills the padding box, got ({r},{g},{b})");
}

/// Bug: `overflow: hidden` clipped nothing, so a full-bleed child
/// painted over its parent's border and past its rounded corners (the
/// docs' raised content card lost both). Children clip to the padding
/// box, rounded by the inner radius, as on web.
#[test]
fn regression_gpu_overflow_hidden_did_not_clip_children() {
    let (w, h) = (100u32, 100u32);
    let Some(mut shot) = try_screenshotter(w, h) else {
        return;
    };
    let _app =
        render_wgpu::newcore::start(shot.backend(), |_| {}, || clipping_card(colored_fill("#ff0000")));
    maybe_dump(&mut shot, "overflow_hidden.png");
    assert_clipped_to_card(&shot.capture_rgba(), w);
}

/// Same bug for an image: an avatar inside a rounded `overflow:
/// hidden` frame drew square, over the frame's border.
#[test]
fn regression_gpu_overflow_hidden_did_not_clip_images() {
    let (w, h) = (100u32, 100u32);
    let Some(mut shot) = try_screenshotter(w, h) else {
        return;
    };
    let src = runtime_shared::image_src::vectors::PNG_1X1_BASE64;
    let _app = render_wgpu::newcore::start(shot.backend(), |_| {}, move || {
        clipping_card(full_bleed_image(src))
    });
    assert_clipped_to_card(&shot.capture_rgba(), w);
}

// ---------------------------------------------------------------------------
// Border over a transparent fill
// ---------------------------------------------------------------------------

/// Bug: the ring was mixed into the fill's color, so where the fill is
/// transparent black (an outline button) a partly covered edge pixel
/// took a share of black: dark specks at the rounded corners. No pixel
/// of a light border on a light page may come out darker than both.
#[test]
fn regression_gpu_border_on_transparent_fill_drew_dark_corners() {
    let (w, h) = (64u32, 64u32);
    let Some(mut shot) = try_screenshotter(w, h) else {
        return;
    };
    let px = |v: f32| Some(Tokenized::Literal(Length::Px(v)));
    let gray = || Some(Tokenized::Literal(Color("#c8c8c8".to_string())));
    let _app = render_wgpu::newcore::start(shot.backend(), |_| {}, move || {
        runtime_vocabulary::view()
            .style(StyleRules {
                width: Some(Tokenized::Literal(Length::Percent(100.0))),
                height: Some(Tokenized::Literal(Length::Percent(100.0))),
                background: Some(Tokenized::Literal(Color("#ffffff".to_string()))),
                padding_top: px(8.0),
                padding_left: px(8.0),
                ..Default::default()
            })
            .child(
                runtime_vocabulary::view()
                    .style(StyleRules {
                        width: px(40.0),
                        height: px(30.0),
                        border_top_width: Some(Tokenized::Literal(1.0)),
                        border_right_width: Some(Tokenized::Literal(1.0)),
                        border_bottom_width: Some(Tokenized::Literal(1.0)),
                        border_left_width: Some(Tokenized::Literal(1.0)),
                        border_top_color: gray(),
                        border_right_color: gray(),
                        border_bottom_color: gray(),
                        border_left_color: gray(),
                        border_top_left_radius: px(9.0),
                        border_top_right_radius: px(9.0),
                        border_bottom_right_radius: px(9.0),
                        border_bottom_left_radius: px(9.0),
                        ..Default::default()
                    })
                    .build(),
            )
            .build()
    });
    maybe_dump(&mut shot, "outline_corners.png");
    let rgba = shot.capture_rgba();
    let darkest = (0..h)
        .flat_map(|y| (0..w).map(move |x| (x, y)))
        .map(|(x, y)| pixel(&rgba, w, x, y)[1])
        .min()
        .unwrap();
    assert!(darkest >= 0xc8 - 2, "a #c8c8c8 border on white must never go below 0xc8, got {darkest}");
}

/// Bug: a solid border was drawn as the shader's uniform ring in the
/// TOP side's width and colour, so a border on one side only (the docs
/// header's bottom rule, the sidebar's right edge) drew nothing.
#[test]
fn regression_gpu_one_sided_solid_border_drew_nothing() {
    let (w, h) = (64u32, 40u32);
    let Some(mut shot) = try_screenshotter(w, h) else {
        return;
    };
    let px = |v: f32| Some(Tokenized::Literal(Length::Px(v)));
    let red = || Some(Tokenized::Literal(Color("#ff0000".to_string())));
    let _app = render_wgpu::newcore::start(shot.backend(), |_| {}, move || {
        runtime_vocabulary::view()
            .style(StyleRules {
                width: Some(Tokenized::Literal(Length::Percent(100.0))),
                height: Some(Tokenized::Literal(Length::Percent(100.0))),
                background: Some(Tokenized::Literal(Color("#ffffff".to_string()))),
                ..Default::default()
            })
            .child(
                runtime_vocabulary::view()
                    .style(StyleRules {
                        width: px(64.0),
                        height: px(20.0),
                        border_bottom_width: Some(Tokenized::Literal(2.0)),
                        border_bottom_color: red(),
                        border_right_width: Some(Tokenized::Literal(2.0)),
                        border_right_color: red(),
                        ..Default::default()
                    })
                    .build(),
            )
            .build()
    });
    maybe_dump(&mut shot, "one_sided_border.png");
    let rgba = shot.capture_rgba();
    for (x, y, what) in [(30, 19, "bottom"), (63, 8, "right")] {
        let [r, g, b, _] = pixel(&rgba, w, x, y);
        assert!(r > 230 && g < 30 && b < 30, "the {what} border must paint red, got ({r},{g},{b})");
    }
    let [r, g, b, _] = pixel(&rgba, w, 30, 1);
    assert!(r > 230 && g > 230 && b > 230, "no top border was set, got ({r},{g},{b})");
}

/// A white page holding `child` at its top-left corner.
fn on_white_page(child: Element) -> Element {
    runtime_vocabulary::view()
        .style(StyleRules {
            width: Some(Tokenized::Literal(Length::Percent(100.0))),
            height: Some(Tokenized::Literal(Length::Percent(100.0))),
            background: Some(Tokenized::Literal(Color("#ffffff".to_string()))),
            align_items: Some(runtime_shared::AlignItems::FlexStart),
            ..Default::default()
        })
        .child(child)
        .build()
}

/// A 300px-wide black-text input holding `value`, at `font_size` when given.
fn black_input(value: &'static str, font_size: Option<f32>) -> Element {
    runtime_vocabulary::builders::text_input()
        .value(value.to_string())
        .style(StyleRules {
            width: Some(Tokenized::Literal(Length::Px(300.0))),
            color: Some(Tokenized::Literal(Color("#000000".to_string()))),
            font_size: font_size.map(|px| Tokenized::Literal(Length::Px(px))),
            ..Default::default()
        })
        .build()
}

/// The rows of `rgba` holding dark (text) pixels between columns `x0..x1`.
fn inked_rows(rgba: &[u8], w: u32, h: u32, x0: u32, x1: u32) -> Vec<u32> {
    (0..h)
        .filter(|&y| (x0..x1).any(|x| pixel(rgba, w, x, y)[0] < 100))
        .collect()
}

/// The desktop and headless skins had no-op form widgets, and the renderer
/// skipped a text field's own box: an input drew nothing at all, neither
/// its text nor its border.
#[test]
fn regression_gpu_desktop_skin_drew_an_empty_text_input() {
    let (w, h) = (400u32, 100u32);
    let Some(mut shot) = try_screenshotter(w, h) else { return };
    let _app = render_wgpu::newcore::start(shot.backend(), |_| {}, || on_white_page(black_input("MMMM", None)));
    let rgba = shot.capture_rgba();
    maybe_dump(&mut shot, "text_input_drawn");

    let ink = inked_rows(&rgba, w, h, 4, 296);
    assert!(!ink.is_empty(), "the input's text was drawn");
    let [r, ..] = pixel(&rgba, w, 150, 0);
    assert!(r < 240, "an unstyled input has a border along its top, got {r}");
    let [r, ..] = pixel(&rgba, w, 150, 60);
    assert_eq!(r, 255, "nothing is drawn below the field");
}

/// A text field kept the 17px font it was created with whatever its style
/// said, so a field styled at 30px drew the same small text; and it was
/// pinned 36px tall, so a larger font would have been clipped by it.
#[test]
fn regression_gpu_text_input_ignored_font_size() {
    let (w, h) = (400u32, 100u32);
    if try_screenshotter(w, h).is_none() {
        return;
    }
    let ink_height = |font_size: f32| {
        let mut shot = try_screenshotter(w, h).expect("an adapter was found above");
        let _app =
            render_wgpu::newcore::start(shot.backend(), |_| {}, move || on_white_page(black_input("MMMM", Some(font_size))));
        let rgba = shot.capture_rgba();
        let ink = inked_rows(&rgba, w, h, 4, 296);
        let (first, last) = ink.first().zip(ink.last()).unwrap_or_else(|| panic!("a {font_size}px input draws its text"));
        last - first + 1
    };
    let (small, large) = (ink_height(12.0), ink_height(30.0));
    assert!(large as f32 > small as f32 * 2.0, "30px caps stand over twice as tall as 12px ones: {large} vs {small}");
}

/// A toggle drew nothing on the desktop and headless skins.
#[test]
fn regression_gpu_desktop_skin_drew_an_empty_toggle() {
    let (w, h) = (120u32, 60u32);
    let Some(mut shot) = try_screenshotter(w, h) else { return };
    let _app = render_wgpu::newcore::start(shot.backend(), |_| {}, || {
        on_white_page(runtime_vocabulary::builders::toggle().value(true).build())
    });
    let rgba = shot.capture_rgba();
    let blue = (0..h)
        .flat_map(|y| (0..w).map(move |x| (x, y)))
        .filter(|&(x, y)| {
            let [r, g, b, _] = pixel(&rgba, w, x, y);
            b > 180 && r < 120 && g < 160
        })
        .count();
    assert!(blue > 100, "an ON toggle draws its accent track, got {blue} accent pixels");
}

// ---------------------------------------------------------------------------
// Color glyphs
// ---------------------------------------------------------------------------

/// Emoji draw from the color atlas in their own colors, not as a mask
/// tinted with the text color: black text with an emoji must put
/// saturated pixels on screen. Skips where no color emoji font is
/// installed.
#[test]
fn headless_emoji_draws_in_color() {
    let (w, h) = (160u32, 48u32);
    let Some(mut shot) = try_screenshotter(w, h) else {
        return;
    };
    if !render_text::FontSystem::new().db().faces().any(|f| f.families.iter().any(|(n, _)| n.contains("Emoji"))) {
        eprintln!("[headless test] skipping — no emoji font");
        return;
    }
    let _app = render_wgpu::newcore::start(shot.backend(), |_| {}, || black_label("a 🍎 b"));
    maybe_dump(&mut shot, "emoji.png");
    let rgba = shot.capture_rgba();
    let saturated = rgba
        .chunks(4)
        .filter(|p| {
            let (hi, lo) = (p[0].max(p[1]).max(p[2]), p[0].min(p[1]).min(p[2]));
            hi - lo > 80
        })
        .count();
    assert!(saturated > 20, "the emoji drew {saturated} colored pixels");
}

// ---------------------------------------------------------------------------
// One submit per frame
// ---------------------------------------------------------------------------

fn px_len(v: f32) -> Option<Tokenized<Length>> {
    Some(Tokenized::Literal(Length::Px(v)))
}

fn mmmm_label(hex: &str) -> Element {
    runtime_vocabulary::builders::text()
        .content("MMMMMMMM")
        .style(StyleRules {
            color: Some(Tokenized::Literal(Color(hex.to_string()))),
            font_size: px_len(40.0),
            ..Default::default()
        })
        .build()
}

/// An absolute layer at the top-left corner holding `child`.
fn at_origin(width: f32, background: Option<&str>, child: Option<Element>) -> Element {
    let v = runtime_vocabulary::view().style(StyleRules {
        position: Some(runtime_shared::Position::Absolute),
        left: px_len(0.0),
        top: px_len(0.0),
        width: px_len(width),
        height: px_len(80.0),
        background: background.map(|c| Tokenized::Literal(Color(c.to_string()))),
        ..Default::default()
    });
    match child {
        Some(c) => v.child(c).build(),
        None => v.build(),
    }
}

/// Bug: the renderer made a queue submit, with its own render pass
/// and buffer upload, for every run of rects followed by text. A
/// docs page has hundreds, and they cost 15–20 ms of main-thread
/// time on every frame, idle ones included. A frame is one submit,
/// and tree-order layering between rects and text survives in it:
/// here black text, a red box over its left part, blue text over
/// the box.
#[test]
fn regression_frame_is_one_submit_with_tree_order_layering() {
    let (w, h) = (400u32, 80u32);
    let Some(mut shot) = try_screenshotter(w, h) else {
        return;
    };
    let _app = render_wgpu::newcore::start(shot.backend(), |_| {}, || {
        runtime_vocabulary::view()
            .style(StyleRules {
                width: Some(Tokenized::Literal(Length::Percent(100.0))),
                height: Some(Tokenized::Literal(Length::Percent(100.0))),
                background: Some(Tokenized::Literal(Color("#ffffff".to_string()))),
                ..Default::default()
            })
            .child(at_origin(400.0, None, Some(mmmm_label("#000000"))))
            .child(at_origin(100.0, Some("#ff0000"), None))
            .child(at_origin(400.0, None, Some(mmmm_label("#0000ff"))))
            .build()
    });
    let rgba = shot.capture_rgba();
    assert_eq!(shot.last_frame_submits(), 1, "the frame is one submit");

    let count = |x0: u32, x1: u32, f: &dyn Fn([u8; 3]) -> bool| {
        let mut n = 0;
        for y in 0..h {
            for x in x0..x1 {
                let i = ((y * w + x) * 4) as usize;
                if f([rgba[i], rgba[i + 1], rgba[i + 2]]) {
                    n += 1;
                }
            }
        }
        n
    };
    let black = |[r, g, b]: [u8; 3]| r < 60 && g < 60 && b < 60;
    let red = |[r, g, b]: [u8; 3]| r > 200 && g < 60 && b < 60;
    let blue = |[r, g, b]: [u8; 3]| b > 200 && r < 60 && g < 60;
    assert_eq!(count(0, 100, &black), 0, "the red box covers the black text under it");
    assert!(count(0, 100, &red) > 100, "the red box is drawn");
    assert!(count(0, 100, &blue) > 20, "the blue text is drawn over the red box");
    assert!(count(100, w, &blue) > 20, "the blue text is drawn past the box");
}

// ---------------------------------------------------------------------------
// Edges on a 2x surface: one device pixel of antialiasing, not one point
// ---------------------------------------------------------------------------

fn px_of(v: f32) -> Option<Tokenized<Length>> {
    Some(Tokenized::Literal(Length::Px(v)))
}

/// A white page with a 10-point inset holding `child`.
fn inset_on_white(child: Element) -> Element {
    runtime_vocabulary::view()
        .style(StyleRules {
            width: Some(Tokenized::Literal(Length::Percent(100.0))),
            height: Some(Tokenized::Literal(Length::Percent(100.0))),
            background: Some(Tokenized::Literal(Color("#ffffff".to_string()))),
            padding_top: px_of(10.0),
            padding_left: px_of(10.0),
            align_items: Some(runtime_shared::AlignItems::FlexStart),
            ..Default::default()
        })
        .child(child)
        .build()
}

fn red_box(size: f32) -> Element {
    runtime_vocabulary::view()
        .style(StyleRules {
            width: px_of(size),
            height: px_of(size),
            flex_shrink: Some(Tokenized::Literal(0.0)),
            background: Some(Tokenized::Literal(Color("#ff0000".to_string()))),
            ..Default::default()
        })
        .build()
}

fn rgb(rgba: &[u8], w: u32, x: u32, y: u32) -> [u8; 3] {
    let i = ((y * w + x) * 4) as usize;
    [rgba[i], rgba[i + 1], rgba[i + 2]]
}

/// Asserts the box spanning points 10..30 covers device pixels 20..60 on
/// both axes exactly: solid red inside, untouched white just outside.
fn assert_crisp_box(rgba: &[u8], w: u32) {
    for (x, y) in [(20, 40), (40, 20), (59, 40), (40, 59)] {
        assert_eq!(rgb(rgba, w, x, y), [255, 0, 0], "edge pixel ({x},{y}) inside the box");
    }
    for (x, y) in [(19, 40), (40, 19), (60, 40), (40, 60)] {
        assert_eq!(rgb(rgba, w, x, y), [255, 255, 255], "pixel ({x},{y}) just outside the box");
    }
}

/// Bug: rect and clip edges ramped over one point, which is two device
/// pixels at 2x, so an edge lying on a pixel boundary left its first
/// device row and column a quarter uncovered: a red box's edge pixels
/// came out [255, 64, 64]. (Reported on an `image()` whose top row
/// blended with the background.)
#[test]
fn regression_gpu_edges_blended_a_quarter_on_a_2x_surface() {
    let (w, h) = (96u32, 96u32);
    let Some(mut shot) = try_screenshotter(w, h) else {
        return;
    };
    shot.set_scale(2.0);
    let _app = render_wgpu::newcore::start(shot.backend(), |_| {}, || inset_on_white(red_box(20.0)));
    assert_crisp_box(&shot.capture_rgba(), w);
}

/// The same for a clip: a larger red box inside a 20-point `overflow:
/// hidden` parent shows exactly the parent's box.
#[test]
fn regression_gpu_clip_edges_blended_a_quarter_on_a_2x_surface() {
    let (w, h) = (96u32, 96u32);
    let Some(mut shot) = try_screenshotter(w, h) else {
        return;
    };
    shot.set_scale(2.0);
    let _app = render_wgpu::newcore::start(shot.backend(), |_| {}, || {
        inset_on_white(
            runtime_vocabulary::view()
                .style(StyleRules {
                    width: px_of(20.0),
                    height: px_of(20.0),
                    flex_shrink: Some(Tokenized::Literal(0.0)),
                    overflow: Some(runtime_shared::Overflow::Hidden),
                    ..Default::default()
                })
                .child(red_box(40.0))
                .build(),
        )
    });
    assert_crisp_box(&shot.capture_rgba(), w);
}

// ---------------------------------------------------------------------------
// 1x displays: macOS font smoothing and soft rotated edges
// ---------------------------------------------------------------------------

/// A 14 pt line, `fg` on `bg`, at 1x.
fn line_on(bg: &'static str, fg: &'static str) -> Element {
    runtime_vocabulary::view()
        .style(StyleRules {
            width: Some(Tokenized::Literal(Length::Percent(100.0))),
            height: Some(Tokenized::Literal(Length::Percent(100.0))),
            background: Some(Tokenized::Literal(Color(bg.to_string()))),
            padding_top: px_of(8.0),
            padding_left: px_of(8.0),
            ..Default::default()
        })
        .child(
            runtime_vocabulary::builders::text()
                .content("The GPU-host worker has started bumping ade")
                .style(StyleRules {
                    color: Some(Tokenized::Literal(Color(fg.to_string()))),
                    font_size: Some(Tokenized::Literal(Length::Px(14.0))),
                    ..Default::default()
                })
                .build(),
        )
        .build()
}

/// Total coverage of `fg` over `bg` (red channel), in pixels.
fn ink(rgba: &[u8], bg: u8, fg: u8) -> f32 {
    rgba.chunks(4)
        .map(|p| (p[0] as f32 - bg as f32).abs() / (fg as f32 - bg as f32).abs())
        .sum()
}

/// Bug: text on a 1x display looked thinner and softer than a browser's
/// on the same screen. Core Text's font smoothing thickens stems, light
/// text on dark more than dark text on light; the GPU drew the bare
/// outline, so both came out equally thin. Light text must now carry
/// clearly more ink than dark text of the same line.
#[test]
fn regression_gpu_text_lacked_macos_font_smoothing_at_1x() {
    let (w, h) = (360u32, 32u32);
    let measure = |bg: &'static str, fg: &'static str, b: u8, f: u8| {
        let mut shot = try_screenshotter(w, h)?;
        let _app = render_wgpu::newcore::start(shot.backend(), |_| {}, move || line_on(bg, fg));
        Some(ink(&shot.capture_rgba(), b, f))
    };
    let Some(light) = measure("#1e1e1e", "#e6e6e6", 0x1e, 0xe6) else {
        return;
    };
    let dark = measure("#ffffff", "#1a1a1a", 0xff, 0x1a).unwrap();
    assert!(
        light > dark * 1.08,
        "light text on dark must be smoothed heavier than dark on light: {light} vs {dark}"
    );
}

/// Bug: a rect's quad covered exactly the rect, so the outer half of an
/// edge's antialiasing ramp was never drawn. Axis-aligned edges on the
/// pixel grid didn't show it; a rotated one (every icon stroke is a
/// rotated capsule) came out stair-stepped, nearly every inked pixel
/// solid. A diagonal stroke at 1x must have soft edge pixels.
#[test]
fn regression_gpu_rotated_edges_lost_their_outer_antialiasing() {
    const DIAGONAL: runtime_shared::IconData = runtime_shared::IconData {
        view_box: (24, 24),
        paths: &["M4 4 L20 20"],
        fill_rule: runtime_shared::FillRule::NonZero,
        filled: false,
    };
    let (w, h) = (40u32, 40u32);
    let Some(mut shot) = try_screenshotter(w, h) else {
        return;
    };
    let _app = render_wgpu::newcore::start(shot.backend(), |_| {}, || {
        inset_on_white(
            runtime_vocabulary::builders::icon()
                .data(DIAGONAL)
                .color(Color("#000000".into()))
                .style(StyleRules { width: px_of(16.0), height: px_of(16.0), ..Default::default() })
                .build(),
        )
    });
    let rgba = shot.capture_rgba();
    let cov: Vec<f32> = rgba.chunks(4).map(|p| 1.0 - p[0] as f32 / 255.0).collect();
    let solid = cov.iter().filter(|c| **c > 0.9).count();
    let soft = cov.iter().filter(|c| **c > 0.1 && **c <= 0.9).count();
    assert!(solid > 0, "the stroke drew nothing");
    assert!(
        soft as f32 > solid as f32 * 0.6,
        "a diagonal stroke's edges must be antialiased: {soft} soft pixels, {solid} solid"
    );
}

/// A struck run draws a line through itself, in its own color, as web's
/// `line-through` and Core Text's `NSStrikethrough` do. Spaces have no
/// ink of their own, so a struck run of spaces is all line: the struck
/// render must carry ink where the plain one has none, and the line must
/// sit above the baseline, inside the text's line box.
#[test]
fn gpu_struck_run_draws_a_line_through_it() {
    use runtime_shared::{TextRun, TextRunStyle};
    let (w, h) = (200u32, 40u32);
    let render = |struck: bool| {
        let mut shot = try_screenshotter(w, h)?;
        let _app = render_wgpu::newcore::start(shot.backend(), |_| {}, move || {
            let style = TextRunStyle { strikethrough: Some(struck), ..Default::default() };
            inset_on_white(
                runtime_vocabulary::builders::text()
                .runs(vec![TextRun::styled("                    ", style)])
                .style(StyleRules {
                    color: Some(Tokenized::Literal(Color("#000000".to_string()))),
                    font_size: Some(Tokenized::Literal(Length::Px(20.0))),
                    ..Default::default()
                })
                .build(),
            )
        });
        Some(shot.capture_rgba())
    };
    let Some(plain) = render(false) else {
        return;
    };
    let struck = render(true).unwrap();
    assert_eq!(ink(&plain, 0xff, 0x00), 0.0, "spaces alone draw nothing");
    let rows: Vec<u32> = (0..h)
        .filter(|&y| (0..w).any(|x| rgb(&struck, w, x, y)[0] < 128))
        .collect();
    assert!(!rows.is_empty(), "a struck run draws a line");
    assert!(rows.len() <= 3, "one thin line: rows {rows:?}");
    // Padding 10 + a 20px font's line box: the line is in its middle
    // band, well clear of both the top and the baseline area.
    assert!(rows.iter().all(|&y| (16..=26).contains(&y)), "line mid-text: rows {rows:?}");
}

// ---------------------------------------------------------------------------
// An app rooted in a reactive region
// ---------------------------------------------------------------------------

/// Bug: an app whose root is a reactive region (`switch`, `if`, `for`)
/// hands the engine a contents node as its root, and the engine never gave
/// that root a box (`LayoutTree::blockify_root`, which every native backend
/// calls as it mounts). Nothing laid its children out: every frame was
/// 0×0, the glyphs clipped to nothing, and the window stayed blank (the
/// markdown demo, rooted in `switch` over its theme). The root must be the
/// window's box, as an element root is.
#[test]
fn regression_gpu_reactive_region_root_laid_out_at_zero_size() {
    let (w, h) = (320u32, 64u32);
    let Some(mut shot) = try_screenshotter(w, h) else {
        return;
    };
    let _app = render_wgpu::newcore::start(shot.backend(), |_| {}, || {
        runtime_vocabulary::glue::switch(|| 0u8, |_| black_label("Hamburgefonstiv"))
    });
    let rgba = shot.capture_rgba();
    let inked = rgba.chunks_exact(4).filter(|p| p[1] < 128).count();
    assert!(inked > 50, "a region-rooted app drew no text ({inked} dark pixels)");
    let center = center_pixel(&rgba, w, h);
    assert!(center[0] > 200 && center[1] > 200, "the region's white page fills the window, got {center:?}");
}

/// The same root after the region swaps its child (the markdown demo's
/// theme toggle rebuilds its page through the root `switch`): the new
/// child is laid out in the window's box too.
#[test]
fn regression_gpu_reactive_region_root_swapped_child_laid_out_at_zero_size() {
    use std::cell::Cell;
    use std::rc::Rc;
    let (w, h) = (320u32, 64u32);
    let Some(mut shot) = try_screenshotter(w, h) else {
        return;
    };
    let slot: Rc<Cell<Option<runtime_world::Signal<u8>>>> = Rc::default();
    let fill = slot.clone();
    let _app = render_wgpu::newcore::start(shot.backend(), |_| {}, move || {
        let which = runtime_world::signal(0u8);
        fill.set(Some(which));
        runtime_vocabulary::glue::switch(move || which.get(), |n| {
            black_label(if *n == 0 { "Hamburgefonstiv" } else { "Swapped page" })
        })
    });
    shot.capture_rgba();
    slot.get().expect("signal").set(1);
    render_wgpu::newcore::flush_sync();
    let rgba = shot.capture_rgba();
    let inked = rgba.chunks_exact(4).filter(|p| p[1] < 128).count();
    assert!(inked > 50, "the swapped-in page drew no text ({inked} dark pixels)");
}

// ---------------------------------------------------------------------------
// A scroll view's handle
// ---------------------------------------------------------------------------

/// Bug: the engine had no scroll-view handle, so `scroll_ref.scroll_to`
/// and the Robot's `set_scroll` did nothing on a plain `scroll_view`. The
/// handle moves the content, clamped to the scroller's range, and
/// `on_scroll` hears the move.
#[test]
fn regression_gpu_scroll_view_handle_was_a_no_op() {
    use std::cell::RefCell;
    use std::rc::Rc;
    let (w, h) = (200u32, 100u32);
    let Some(mut shot) = try_screenshotter(w, h) else {
        return;
    };
    let handle: Rc<RefCell<Option<runtime_shared::ScrollViewHandle>>> = Rc::default();
    let heard: Rc<RefCell<Vec<(f32, f32)>>> = Rc::default();
    let (fill, seen) = (handle.clone(), heard.clone());
    let _app = render_wgpu::newcore::start(shot.backend(), |_| {}, move || {
        let block = |hex: &'static str| {
            runtime_vocabulary::view()
                .style(StyleRules {
                    height: Some(Tokenized::Literal(Length::Px(100.0))),
                    background: Some(Tokenized::Literal(Color(hex.to_string()))),
                    ..Default::default()
                })
                .build()
        };
        let (fill, seen) = (fill.clone(), seen.clone());
        runtime_vocabulary::builders::scroll_view()
            .style(StyleRules {
                width: Some(Tokenized::Literal(Length::Percent(100.0))),
                height: Some(Tokenized::Literal(Length::Percent(100.0))),
                ..Default::default()
            })
            .on_scroll(move |x, y| seen.borrow_mut().push((x, y)))
            .on_handle(move |hd| *fill.borrow_mut() = Some(hd))
            .child(block("#ff0000"))
            .child(block("#0000ff"))
            .build()
    });
    assert!(is_red(center_pixel(&shot.capture_rgba(), w, h)), "the red block shows first");
    let handle = handle.borrow().clone().expect("the handle is filled at mount");
    handle.scroll_to(0.0, 100.0);
    let center = center_pixel(&shot.capture_rgba(), w, h);
    assert!(center[2] > 200 && center[0] < 40, "scrolled to the blue block, got {center:?}");
    assert_eq!(heard.borrow().last(), Some(&(0.0, 100.0)), "on_scroll hears the move");
    {
        use runtime_vocabulary::caps::ScrollOps;
        let backend = shot.backend();
        let b = backend.borrow();
        let root = b.root().expect("mounted");
        assert_eq!(b.node_scroll(&root), (0.0, 100.0), "node_scroll reads the offset back (the Robot's scroll state)");
    }
    handle.scroll_to(0.0, 5000.0);
    assert_eq!(heard.borrow().last(), Some(&(0.0, 100.0)), "the offset clamps to the scroller's range");
}

// ---------------------------------------------------------------------------
// max_lines
// ---------------------------------------------------------------------------

/// A 120 px column holding one text, `max_lines` as given.
fn narrow_text(max_lines: Option<u32>) -> Element {
    runtime_vocabulary::view()
        .style(StyleRules {
            width: Some(Tokenized::Literal(Length::Percent(100.0))),
            height: Some(Tokenized::Literal(Length::Percent(100.0))),
            background: Some(Tokenized::Literal(Color("#ffffff".to_string()))),
            ..Default::default()
        })
        .child(
            runtime_vocabulary::view()
                .style(StyleRules { width: Some(Tokenized::Literal(Length::Px(120.0))), ..Default::default() })
                .child(
                    runtime_vocabulary::builders::text()
                        .content("A session title far too long to fit on one line of the sidebar")
                        .style(StyleRules {
                            color: Some(Tokenized::Literal(Color("#000000".to_string()))),
                            font_size: Some(Tokenized::Literal(Length::Px(14.0))),
                            max_lines,
                            ..Default::default()
                        })
                        .build(),
                )
                .build(),
        )
        .build()
}

/// The lowest row with ink, and the text's laid-out height.
fn ink_bottom_and_text_height(max_lines: Option<u32>) -> Option<(u32, f32, String)> {
    let (w, h) = (200u32, 200u32);
    let mut shot = try_screenshotter(w, h)?;
    let _app = render_wgpu::newcore::start(shot.backend(), |_| {}, move || narrow_text(max_lines));
    let rgba = shot.capture_rgba();
    let bottom = (0..h).rev().find(|&y| (0..w).any(|x| pixel(&rgba, w, x, y)[1] < 128)).unwrap_or(0);
    let backend = shot.backend();
    let b = backend.borrow();
    let text = b.root()?.borrow().children[0].borrow().children[0].clone();
    let height = b.layout_frame(&text).height;
    let layout = text.borrow().layout;
    let shown: String = shot
        .host_mut()
        .text_store()
        .borrow()
        .buffers
        .get(&layout)
        .map(|e| {
            let run = e.buffer.layout_runs().last().unwrap();
            run.glyphs.iter().map(|g| if g.start == g.end { '…' } else { 'x' }).collect()
        })
        .unwrap_or_default();
    Some((bottom, height, shown))
}

/// Bug (#2926): the GPU host ignored `max_lines`, so a one-line sidebar
/// title wrapped onto several lines. One line is laid out and drawn, it
/// ends in "…", and the text measures one line tall.
#[test]
fn regression_gpu_max_lines_ignored_text_wrapped() {
    let Some((free_bottom, free_h, _)) = ink_bottom_and_text_height(None) else { return };
    let Some((one_bottom, one_h, shown)) = ink_bottom_and_text_height(Some(1)) else { return };
    assert!(free_h > 40.0, "without a limit the text wraps to several lines ({free_h})");
    assert!(one_h < 25.0, "max_lines 1 measures one line ({one_h})");
    assert!(one_bottom < 25 && free_bottom > 40, "ink stays on one line ({one_bottom} vs {free_bottom})");
    assert!(shown.ends_with('…'), "the line ends in an ellipsis ({shown})");
}

// ---------------------------------------------------------------------------
// Opacity reaches icons, images and graphics
// ---------------------------------------------------------------------------

/// A filled square glyph: its fill covers the whole icon box.
const SQUARE_GLYPH: runtime_shared::IconData = runtime_shared::IconData {
    view_box: (24, 24),
    paths: &["M0 0L24 0L24 24L0 24Z"],
    fill_rule: runtime_shared::FillRule::NonZero,
    filled: true,
};

/// A black 96×48 root holding a full-size wrapper (at `opacity`, when
/// given) whose two 48×48 children are a white filled icon (left) and
/// a red PNG image (right).
fn icon_and_image_in_wrapper(opacity: Option<f32>) -> Element {
    let square = |w: f32| StyleRules {
        width: Some(Tokenized::Literal(Length::Px(w))),
        height: Some(Tokenized::Literal(Length::Px(48.0))),
        ..Default::default()
    };
    runtime_vocabulary::view()
        .style(StyleRules {
            width: Some(Tokenized::Literal(Length::Percent(100.0))),
            height: Some(Tokenized::Literal(Length::Percent(100.0))),
            background: Some(Tokenized::Literal(Color("#000000".to_string()))),
            ..Default::default()
        })
        .child(
            runtime_vocabulary::view()
                .style(StyleRules {
                    width: Some(Tokenized::Literal(Length::Percent(100.0))),
                    height: Some(Tokenized::Literal(Length::Percent(100.0))),
                    flex_direction: Some(runtime_shared::FlexDirection::Row),
                    opacity: opacity.map(Tokenized::Literal),
                    ..Default::default()
                })
                .child(
                    runtime_vocabulary::icon()
                        .data(SQUARE_GLYPH)
                        .color(Color("#ffffff".to_string()))
                        .style(square(48.0))
                        .build(),
                )
                .child(
                    runtime_vocabulary::image()
                        .src(runtime_shared::image_src::vectors::PNG_1X1_BASE64)
                        .style(StyleRules {
                            object_fit: Some(runtime_shared::ObjectFit::Fill),
                            ..square(48.0)
                        })
                        .build(),
                )
                .build(),
        )
        .build()
}

/// `(icon red channel, image red channel)` at the centre of each box.
fn icon_and_image_red(shot: &mut Screenshotter) -> (u8, u8) {
    let w = shot.size().0;
    let rgba = shot.capture_rgba();
    (pixel(&rgba, w, 24, 24)[0], pixel(&rgba, w, 72, 24)[0])
}

/// Bug (#2934): the GPU walk folded ancestor and animated opacity into
/// fills, borders and text but not icons (tint painted as is) or images
/// and graphics (the node's own static opacity only), so an idea-ui
/// modal's dismiss fade left its icons fully opaque. Under a wrapper at
/// opacity 0.5, statically and as an in-flight animated value, a white
/// icon and a red image over black come out half bright.
#[test]
fn regression_gpu_icon_and_image_ignore_parent_opacity() {
    let (w, h) = (96u32, 48u32);
    let half = 60..=200u8;

    // Opaque baseline: both paint at full strength.
    let Some(mut shot) = try_screenshotter(w, h) else { return };
    let app = render_wgpu::newcore::start(shot.backend(), |_| {}, || icon_and_image_in_wrapper(None));
    let (icon, image) = icon_and_image_red(&mut shot);
    assert!(icon > 230 && image > 230, "opaque baseline, got icon {icon} image {image}");

    // Mid-fade: the animator writes the wrapper's opacity.
    let wrapper = shot.backend().borrow().root().expect("mounted").borrow().children[0].clone();
    render_wgpu::set_animated_f32(&wrapper, runtime_shared::animation::AnimProp::Opacity, 0.5);
    let (icon, image) = icon_and_image_red(&mut shot);
    assert!(half.contains(&icon), "icon fades with an animated parent, got {icon}");
    assert!(half.contains(&image), "image fades with an animated parent, got {image}");
    drop(app);

    // Static style opacity on the wrapper.
    let Some(mut shot) = try_screenshotter(w, h) else { return };
    let _app = render_wgpu::newcore::start(shot.backend(), |_| {}, || icon_and_image_in_wrapper(Some(0.5)));
    let (icon, image) = icon_and_image_red(&mut shot);
    assert!(half.contains(&icon), "icon fades with a translucent parent, got {icon}");
    assert!(half.contains(&image), "image fades with a translucent parent, got {image}");
}

// ---------------------------------------------------------------------------
// Paint order of pictures
// ---------------------------------------------------------------------------

/// idealyst #3093: a chat list's image, then a later absolutely
/// positioned dock with a background over the list's bottom. Every image
/// drew after every rect, so the picture covered the dock. It must draw
/// in walk order: under the dock, over the bubble it sits in.
#[test]
fn regression_3093_image_drew_over_a_later_absolute_sibling() {
    let (w, h) = (40u32, 40u32);
    let Some(mut shot) = try_screenshotter(w, h) else {
        return;
    };
    let px = |v: f32| Some(Tokenized::Literal(Length::Px(v)));
    let fill = |c: &str| Some(Tokenized::Literal(Color(c.to_string())));
    let src = "data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='4' height='4'%3E%3Crect width='4' height='4' fill='%23737373'/%3E%3C/svg%3E";
    let _app = render_wgpu::newcore::start(shot.backend(), |_| {}, move || {
        runtime_vocabulary::view()
            .style(StyleRules {
                position: Some(runtime_shared::Position::Relative),
                width: px(40.0),
                height: px(40.0),
                background: fill("#000000"),
                ..Default::default()
            })
            .child(
                // The bubble: the image fills it.
                runtime_vocabulary::view()
                    .style(StyleRules { width: px(40.0), height: px(40.0), background: fill("#0000ff"), ..Default::default() })
                    .child(
                        runtime_vocabulary::image()
                            .src(src)
                            .style(StyleRules {
                                width: px(40.0),
                                height: px(40.0),
                                object_fit: Some(runtime_shared::ObjectFit::Fill),
                                ..Default::default()
                            })
                            .build(),
                    )
                    .build(),
            )
            .child(
                // The dock over the bottom half.
                runtime_vocabulary::view()
                    .style(StyleRules {
                        position: Some(runtime_shared::Position::Absolute),
                        left: px(0.0),
                        right: px(0.0),
                        bottom: px(0.0),
                        height: px(20.0),
                        background: fill("#ffffff"),
                        ..Default::default()
                    })
                    .build(),
            )
            .build()
    });
    let rgba = shot.capture_rgba();
    maybe_dump(&mut shot, "image_under_dock.png");
    let top = pixel(&rgba, w, 20, 5);
    assert!(top[0].abs_diff(GRAY) <= 2 && top[2].abs_diff(GRAY) <= 2, "the image shows above the dock, got {top:?}");
    let bottom = pixel(&rgba, w, 20, 35);
    assert_eq!(&bottom[..3], &[255, 255, 255], "the dock covers the image");
}

/// The GPU engine's overlay scrollbar thumb takes the theme's thumb color
/// (`set_scrollbar_theme`). Its own thumb is translucent black, which all
/// but disappears on a dark theme's surface.
#[test]
fn the_scrollbar_thumb_takes_the_theme_color() {
    use runtime_vocabulary::caps::AppEnvOps;
    let (w, h) = (64u32, 64u32);
    let Some(mut shot) = try_screenshotter(w, h) else {
        return;
    };
    let px = |v: f32| Some(Tokenized::Literal(Length::Px(v)));
    let pct = |v: f32| Some(Tokenized::Literal(Length::Percent(v)));
    let white = || Some(Tokenized::Literal(Color("#ffffff".to_string())));
    let _app = render_wgpu::newcore::start(shot.backend(), |_| {}, move || {
        runtime_vocabulary::scroll_view()
            .style(StyleRules { width: pct(100.0), height: pct(100.0), background: white(), ..Default::default() })
            .child(
                runtime_vocabulary::view()
                    .style(StyleRules { width: pct(100.0), height: px(640.0), background: white(), ..Default::default() })
                    .build(),
            )
            .build()
    });
    // The vertical thumb runs down the trailing edge from the top.
    let (x, y) = (w - 3, 8);
    let default = pixel(&shot.capture_rgba(), w, x, y);
    assert!(default[0] < 230 && default[0] == default[2], "the default thumb: a gray over white, got {default:?}");
    let theme = |hex: &str| Tokenized::Token { name: "scrollbar-thumb", fallback: Color(hex.to_string()) };
    shot.backend().borrow_mut().set_scrollbar_theme(&theme("#ff0000"), &theme("#00ff00"));
    let [r, g, b, _] = pixel(&shot.capture_rgba(), w, x, y);
    assert!(r > 200 && g < 80 && b < 80, "the theme's thumb, got {:?}", [r, g, b]);
}
