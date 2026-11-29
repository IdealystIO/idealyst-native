//! SVG filters on the native painters (iOS, Android): what a filter draws,
//! and the pixel work for its blurred layers.
//!
//! # What is drawn
//!
//! [`plan`] reads a group's `filter` and resolves it to a stack of
//! [`FilterLayer`]s painted bottom to top inside the filter region, or to
//! `None` when the filter uses anything outside this set — the group then
//! renders unfiltered. Drawn:
//!
//! - `feGaussianBlur` (`stdDeviation`, one or two values) on any supported
//!   input — `SourceGraphic`, `SourceAlpha`, or an earlier result that is
//!   one layer;
//! - `feOffset` (`dx` / `dy`);
//! - `feMerge` of supported inputs (the classic glow: a blurred copy merged
//!   under `SourceGraphic`);
//! - `feFlood`, and `feComposite` with `operator="in"` of a flood into one
//!   layer (a coloured silhouette, the drop-shadow recipe) or `"over"`;
//! - `feDropShadow`;
//! - the CSS `blur()` and `drop-shadow()` filter functions, which usvg turns
//!   into the primitives above.
//!
//! Skipped (the group renders unfiltered): every other primitive
//! (`feColorMatrix`, `feComponentTransfer`, `feBlend`, `feMorphology`,
//! `feTurbulence`, lighting, `feImage`, `feTile`, `feConvolveMatrix`,
//! `feDisplacementMap`), `feComposite` operators other than `in` / `over`,
//! a primitive whose subregion (`x`/`y`/`width`/`height` on the primitive)
//! differs from the filter region, a blur of a merged stack, and an element
//! with more than one filter in its `filter` list.
//!
//! # Coordinates
//!
//! The filter region and the primitives' lengths are in the user space of
//! the filtered element; [`plan`] maps them into canvas space (the space
//! the walker's paths are drawn in) through the group's absolute transform,
//! as resvg does: the region becomes its transformed bounding box, a
//! standard deviation is scaled by the transform's scale on each axis, an
//! offset is mapped through its linear part. usvg has already resolved
//! `objectBoundingBox` units and the default region (-10% / -10% / 120% /
//! 120% of the bounding box), so a glow is not clipped at the shape's edge.
//!
//! # Pixels
//!
//! A layer that is the plain source graphic is drawn as vectors, so the
//! sharp copy of a glow stays crisp at any scale. Every other layer is
//! rasterized by the painter (its own offscreen bitmap, at its own pixel
//! density) and reworked here by [`process_layer`]: tinted into a
//! silhouette or flooded, then blurred. The blur is the one SVG specifies
//! (and resvg implements): three box blurs for a deviation of 2 px or more,
//! a true Gaussian kernel below, in linearRGB unless the primitive says
//! `color-interpolation-filters="sRGB"`. It runs here rather than through
//! Core Image or `RenderEffect` so every native backend produces the same
//! pixels: `RenderEffect` (API 31+) applies only to a view or `RenderNode`,
//! not to the `Picture` the Android painter records into, and
//! `BlurMaskFilter` blurs one shape's coverage, not a group.

use std::sync::Arc;

use usvg::filter::{ColorInterpolation, CompositeOperator, Filter, Input, Kind};
use usvg::{Color, Transform};

use crate::tree_walker::Rect;

/// What one layer of a filter's output paints before its blur and offset.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LayerSource {
    /// The filtered group's own rendering (`SourceGraphic`).
    Graphic,
    /// The group's coverage painted in one colour (`SourceAlpha` is black
    /// at opacity 1; a flood composited `in` a layer gives its colour).
    Silhouette {
        /// Paint colour.
        color: Color,
        /// Paint opacity, multiplied into the coverage.
        opacity: f32,
    },
    /// The whole filter region in one colour (`feFlood`).
    Flood {
        /// Flood colour.
        color: Color,
        /// Flood opacity.
        opacity: f32,
    },
}

/// One layer of a filter's output: a source, blurred and moved.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FilterLayer {
    /// What the layer paints.
    pub source: LayerSource,
    /// Gaussian standard deviation per axis, in canvas units. `(0, 0)` is
    /// no blur.
    pub std_dev: (f32, f32),
    /// Translation in canvas units.
    pub offset: (f32, f32),
    /// Blur in linearRGB (the SVG default) rather than sRGB.
    pub linear_rgb: bool,
}

impl FilterLayer {
    fn source(source: LayerSource) -> Self {
        FilterLayer { source, std_dev: (0.0, 0.0), offset: (0.0, 0.0), linear_rgb: true }
    }

    /// The group's own rendering, unblurred and unmoved: the painter can
    /// draw it as vectors instead of through a bitmap.
    pub fn is_plain_source(&self) -> bool {
        self.source == LayerSource::Graphic && self.std_dev == (0.0, 0.0) && self.offset == (0.0, 0.0)
    }

    /// Whether the layer needs the group rendered into its bitmap (a flood
    /// does not).
    pub fn needs_source(&self) -> bool {
        !matches!(self.source, LayerSource::Flood { .. })
    }
}

/// What a group's filter draws: `layers`, bottom to top, clipped to
/// `region`.
#[derive(Clone, Debug, PartialEq)]
pub struct FilterPlan {
    /// The filter region in canvas space.
    pub region: Rect,
    /// The output layers, bottom first.
    pub layers: Vec<FilterLayer>,
}

/// Resolve the filters on a group whose absolute transform is `abs` into
/// what to draw, or `None` when they use anything the native painters
/// don't draw (see the module docs) and the group renders unfiltered.
pub fn plan(filters: &[Arc<Filter>], abs: Transform) -> Option<FilterPlan> {
    let [filter] = filters else { return None };
    let local = evaluate(filter)?;
    let region = filter.rect().transform(abs)?;
    let (sx, sy) = abs.get_scale();
    let layers = local
        .into_iter()
        .map(|l| FilterLayer {
            std_dev: (l.std_dev.0 * sx, l.std_dev.1 * sy),
            offset: (
                abs.sx * l.offset.0 + abs.kx * l.offset.1,
                abs.ky * l.offset.0 + abs.sy * l.offset.1,
            ),
            ..l
        })
        .collect();
    Some(FilterPlan {
        region: Rect { x: region.x(), y: region.y(), width: region.width(), height: region.height() },
        layers,
    })
}

/// Run the primitives in the filter's own user space. Each result is a
/// layer stack; the filter's output is the last one.
fn evaluate(filter: &Filter) -> Option<Vec<FilterLayer>> {
    let region = filter.rect();
    let mut results: Vec<(&str, Vec<FilterLayer>)> = Vec::new();
    let input = |i: &Input, results: &[(&str, Vec<FilterLayer>)]| -> Option<Vec<FilterLayer>> {
        match i {
            Input::SourceGraphic => Some(vec![FilterLayer::source(LayerSource::Graphic)]),
            Input::SourceAlpha => Some(vec![FilterLayer::source(LayerSource::Silhouette {
                color: Color::black(),
                opacity: 1.0,
            })]),
            Input::Reference(name) => {
                results.iter().rev().find(|(n, _)| n == name).map(|(_, v)| v.clone())
            }
        }
    };
    let single = |v: Vec<FilterLayer>| -> Option<FilterLayer> {
        match v.as_slice() {
            [one] => Some(*one),
            _ => None,
        }
    };

    for primitive in filter.primitives() {
        if !same_rect(primitive.rect(), region) {
            return None;
        }
        let linear = primitive.color_interpolation() == ColorInterpolation::LinearRGB;
        let value = match primitive.kind() {
            Kind::GaussianBlur(fe) => {
                let mut layer = single(input(fe.input(), &results)?)?;
                blur(&mut layer, (fe.std_dev_x().get(), fe.std_dev_y().get()), linear)?;
                vec![layer]
            }
            Kind::Offset(fe) => {
                let mut layers = input(fe.input(), &results)?;
                for l in &mut layers {
                    l.offset.0 += fe.dx();
                    l.offset.1 += fe.dy();
                }
                layers
            }
            Kind::Merge(fe) => {
                let mut layers = Vec::new();
                for i in fe.inputs() {
                    layers.extend(input(i, &results)?);
                }
                layers
            }
            Kind::Flood(fe) => vec![FilterLayer::source(LayerSource::Flood {
                color: fe.color(),
                opacity: fe.opacity().get(),
            })],
            Kind::Composite(fe) => {
                let top = input(fe.input1(), &results)?;
                let bottom = input(fe.input2(), &results)?;
                match fe.operator() {
                    CompositeOperator::Over => bottom.into_iter().chain(top).collect(),
                    CompositeOperator::In => vec![flood_in(single(top)?, single(bottom)?)?],
                    _ => return None,
                }
            }
            Kind::DropShadow(fe) => {
                let layer = single(input(fe.input(), &results)?)?;
                let mut shadow = flood_in(
                    FilterLayer::source(LayerSource::Flood {
                        color: fe.color(),
                        opacity: fe.opacity().get(),
                    }),
                    layer,
                )?;
                blur(&mut shadow, (fe.std_dev_x().get(), fe.std_dev_y().get()), linear)?;
                shadow.offset.0 += fe.dx();
                shadow.offset.1 += fe.dy();
                vec![shadow, layer]
            }
            _ => return None,
        };
        results.push((primitive.result(), value));
    }
    results.pop().map(|(_, v)| v).filter(|v| !v.is_empty())
}

/// Blur `layer` by `std_dev` more. Two Gaussians compose into one whose
/// variance is the sum; a layer already blurred in the other colour space
/// can't be expressed as one blur.
fn blur(layer: &mut FilterLayer, std_dev: (f32, f32), linear: bool) -> Option<()> {
    if layer.std_dev != (0.0, 0.0) && layer.linear_rgb != linear {
        return None;
    }
    layer.std_dev = (layer.std_dev.0.hypot(std_dev.0), layer.std_dev.1.hypot(std_dev.1));
    layer.linear_rgb = linear;
    Some(())
}

/// `feComposite operator="in"` of an unblurred, unmoved flood (`top`) into
/// `bottom`: the flood's colour wherever `bottom` has coverage. Blur and
/// offset commute with that, so `bottom`'s carry over.
fn flood_in(top: FilterLayer, bottom: FilterLayer) -> Option<FilterLayer> {
    let LayerSource::Flood { color, opacity } = top.source else { return None };
    if top.std_dev != (0.0, 0.0) || top.offset != (0.0, 0.0) {
        return None;
    }
    let coverage = match bottom.source {
        LayerSource::Graphic => 1.0,
        LayerSource::Silhouette { opacity, .. } => opacity,
        LayerSource::Flood { .. } => return None,
    };
    Some(FilterLayer {
        source: LayerSource::Silhouette { color, opacity: opacity * coverage },
        ..bottom
    })
}

fn same_rect(a: usvg::NonZeroRect, b: usvg::NonZeroRect) -> bool {
    let close = |x: f32, y: f32| (x - y).abs() <= 1e-3 * x.abs().max(y.abs()).max(1.0);
    close(a.x(), b.x()) && close(a.y(), b.y()) && close(a.width(), b.width()) && close(a.height(), b.height())
}

// ----------------------------------------------------------------------------
// Pixels
// ----------------------------------------------------------------------------

/// A painter's offscreen bitmap for one layer: RGBA8, premultiplied alpha,
/// covering the filter region.
pub struct RasterLayer<'a> {
    /// `height` rows of `stride` bytes.
    pub pixels: &'a mut [u8],
    /// Width in pixels.
    pub width: usize,
    /// Height in pixels.
    pub height: usize,
    /// Bytes per row (at least `width * 4`).
    pub stride: usize,
    /// Pixels per canvas unit on each axis.
    pub scale: (f32, f32),
}

/// Turn a layer's rendered source into its output: tint or flood, then
/// blur by the layer's deviation at the bitmap's density.
pub fn process_layer(raster: &mut RasterLayer<'_>, layer: &FilterLayer) {
    match layer.source {
        LayerSource::Graphic => {}
        LayerSource::Silhouette { color, opacity } => tint(raster, color, opacity),
        LayerSource::Flood { color, opacity } => flood(raster, color, opacity),
    }
    let sigma = (layer.std_dev.0 * raster.scale.0, layer.std_dev.1 * raster.scale.1);
    if sigma.0 <= 0.0 && sigma.1 <= 0.0 {
        return;
    }
    if layer.linear_rgb {
        convert(raster, &srgb_to_linear_table());
    }
    gaussian_blur(raster, sigma);
    if layer.linear_rgb {
        convert(raster, &linear_to_srgb_table());
    }
}

fn rows<'r>(raster: &'r mut RasterLayer<'_>) -> impl Iterator<Item = &'r mut [u8]> {
    let (w, stride) = (raster.width * 4, raster.stride);
    raster.pixels.chunks_mut(stride).take(raster.height).map(move |row| &mut row[..w])
}

/// Every pixel becomes `color` at its own coverage times `opacity`.
fn tint(raster: &mut RasterLayer<'_>, color: Color, opacity: f32) {
    let o = opacity.clamp(0.0, 1.0);
    for row in rows(raster) {
        for px in row.chunks_exact_mut(4) {
            let a = px[3] as f32 / 255.0 * o;
            px[0] = (color.red as f32 * a + 0.5) as u8;
            px[1] = (color.green as f32 * a + 0.5) as u8;
            px[2] = (color.blue as f32 * a + 0.5) as u8;
            px[3] = (a * 255.0 + 0.5) as u8;
        }
    }
}

/// Every pixel becomes `color` at `opacity`.
fn flood(raster: &mut RasterLayer<'_>, color: Color, opacity: f32) {
    let a = opacity.clamp(0.0, 1.0);
    let px = [
        (color.red as f32 * a + 0.5) as u8,
        (color.green as f32 * a + 0.5) as u8,
        (color.blue as f32 * a + 0.5) as u8,
        (a * 255.0 + 0.5) as u8,
    ];
    for row in rows(raster) {
        for p in row.chunks_exact_mut(4) {
            p.copy_from_slice(&px);
        }
    }
}

fn srgb_to_linear_table() -> [u8; 256] {
    std::array::from_fn(|i| {
        let c = i as f32 / 255.0;
        let l = if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) };
        (l * 255.0 + 0.5) as u8
    })
}

fn linear_to_srgb_table() -> [u8; 256] {
    std::array::from_fn(|i| {
        let l = i as f32 / 255.0;
        let c = if l <= 0.0031308 { l * 12.92 } else { 1.055 * l.powf(1.0 / 2.4) - 0.055 };
        (c * 255.0 + 0.5) as u8
    })
}

/// Map each colour channel through `table`, on unpremultiplied values.
fn convert(raster: &mut RasterLayer<'_>, table: &[u8; 256]) {
    for row in rows(raster) {
        for px in row.chunks_exact_mut(4) {
            let a = px[3];
            if a == 0 {
                continue;
            }
            let af = a as f32 / 255.0;
            for c in &mut px[..3] {
                let straight = ((*c as f32 / af) + 0.5).min(255.0) as usize;
                *c = (table[straight] as f32 * af + 0.5) as u8;
            }
        }
    }
}

/// Deviations at or above this many pixels use the three-box
/// approximation; below it the box sizes are too coarse to approximate a
/// Gaussian, so a sampled kernel runs instead (resvg's threshold).
const BOX_BLUR_MIN_SIGMA: f32 = 2.0;
/// Deviations below this many pixels are no blur on that axis.
const MIN_SIGMA: f32 = 0.05;

/// Blur premultiplied RGBA in place with deviation `sigma` (pixels) per
/// axis. Pixels outside the bitmap count as transparent.
pub fn gaussian_blur(raster: &mut RasterLayer<'_>, sigma: (f32, f32)) {
    let (w, h, stride) = (raster.width, raster.height, raster.stride);
    if w == 0 || h == 0 {
        return;
    }
    let mut line = Vec::new();
    let mut scratch = Vec::new();
    if sigma.0 >= MIN_SIGMA {
        let passes = passes(sigma.0);
        for y in 0..h {
            let row = &mut raster.pixels[y * stride..y * stride + w * 4];
            line.clear();
            line.extend_from_slice(row);
            blur_line(&mut line, &passes, &mut scratch);
            row.copy_from_slice(&line);
        }
    }
    if sigma.1 >= MIN_SIGMA {
        let passes = passes(sigma.1);
        for x in 0..w {
            line.clear();
            line.extend((0..h).flat_map(|y| {
                let i = y * stride + x * 4;
                raster.pixels[i..i + 4].to_vec()
            }));
            blur_line(&mut line, &passes, &mut scratch);
            for y in 0..h {
                let i = y * stride + x * 4;
                raster.pixels[i..i + 4].copy_from_slice(&line[y * 4..y * 4 + 4]);
            }
        }
    }
}

/// One axis's blur as a list of passes.
enum Pass {
    /// A box covering `left` pixels before and `right` after.
    Box { left: usize, right: usize },
    /// A sampled Gaussian kernel, centred, normalized.
    Kernel(Vec<f32>),
}

fn passes(sigma: f32) -> Vec<Pass> {
    if sigma >= BOX_BLUR_MIN_SIGMA {
        // SVG 1.1 §15.17: d = floor(s · 3·√(2π)/4 + 0.5). Odd d: three
        // centred boxes of d. Even d: two boxes of d, centred between the
        // pixel and its left then right neighbour, and one of d + 1.
        let d = (sigma * 3.0 * (2.0 * std::f32::consts::PI).sqrt() / 4.0 + 0.5).floor() as usize;
        let d = d.max(1);
        if d % 2 == 1 {
            let r = d / 2;
            (0..3).map(|_| Pass::Box { left: r, right: r }).collect()
        } else {
            let r = d / 2;
            vec![
                Pass::Box { left: r, right: r - 1 },
                Pass::Box { left: r - 1, right: r },
                Pass::Box { left: r, right: r },
            ]
        }
    } else {
        let radius = (sigma * 3.0).ceil() as i32;
        let mut k: Vec<f32> = (-radius..=radius)
            .map(|i| (-(i * i) as f32 / (2.0 * sigma * sigma)).exp())
            .collect();
        let sum: f32 = k.iter().sum();
        k.iter_mut().for_each(|v| *v /= sum);
        vec![Pass::Kernel(k)]
    }
}

/// Blur one line of RGBA pixels (`line.len() / 4` of them).
fn blur_line(line: &mut [u8], passes: &[Pass], scratch: &mut Vec<u8>) {
    let n = line.len() / 4;
    for pass in passes {
        scratch.clear();
        scratch.extend_from_slice(line);
        match pass {
            Pass::Box { left, right } => {
                let size = (left + right + 1) as u32;
                for c in 0..4 {
                    // Running sum over [x - left, x + right], zeros outside.
                    let mut sum: u32 = (0..=*right).filter(|&i| i < n).map(|i| scratch[i * 4 + c] as u32).sum();
                    for x in 0..n {
                        line[x * 4 + c] = ((sum + size / 2) / size) as u8;
                        let add = x + right + 1;
                        if add < n {
                            sum += scratch[add * 4 + c] as u32;
                        }
                        if x >= *left {
                            sum -= scratch[(x - left) * 4 + c] as u32;
                        }
                    }
                }
            }
            Pass::Kernel(k) => {
                let radius = (k.len() / 2) as isize;
                for x in 0..n as isize {
                    let mut acc = [0f32; 4];
                    for (j, weight) in k.iter().enumerate() {
                        let src = x + j as isize - radius;
                        if src < 0 || src >= n as isize {
                            continue;
                        }
                        let i = src as usize * 4;
                        for c in 0..4 {
                            acc[c] += scratch[i + c] as f32 * weight;
                        }
                    }
                    for c in 0..4 {
                        line[x as usize * 4 + c] = (acc[c] + 0.5).min(255.0) as u8;
                    }
                }
            }
        }
    }
}

/// LumiTask's launch logo: a check mark with a glow — the stroke blurred
/// (stdDeviation 6) and merged under the sharp stroke. The fixture for the
/// planner and walker tests; `examples/svg-filters` draws the same markup.
#[cfg(test)]
pub(crate) const CHECK_GLOW: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="120" height="120" viewBox="0 0 120 120">
        <defs>
            <filter id="glow">
                <feGaussianBlur in="SourceGraphic" stdDeviation="6" result="blur"/>
                <feMerge>
                    <feMergeNode in="blur"/>
                    <feMergeNode in="SourceGraphic"/>
                </feMerge>
            </filter>
        </defs>
        <path d="M30 62 L52 84 L92 38" fill="none" stroke="#34d399" stroke-width="10"
              stroke-linecap="round" stroke-linejoin="round" filter="url(#glow)"/>
    </svg>"##;

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(svg: &str) -> usvg::Tree {
        usvg::Tree::from_str(svg, &usvg::Options::default()).expect("parses")
    }

    /// The first group carrying a filter, depth first.
    fn filtered_group(g: &usvg::Group) -> Option<&usvg::Group> {
        if !g.filters().is_empty() {
            return Some(g);
        }
        g.children().iter().find_map(|n| match n {
            usvg::Node::Group(c) => filtered_group(c),
            _ => None,
        })
    }

    fn plan_of(svg: &str) -> Option<FilterPlan> {
        let tree = parse(svg);
        let g = filtered_group(tree.root()).expect("a filtered group");
        plan(g.filters(), g.abs_transform())
    }

    fn assert_close(a: f32, b: f32) {
        assert!((a - b).abs() < 1e-3, "{a} != {b}");
    }


    #[test]
    fn glow_resolves_to_a_blurred_copy_under_the_source() {
        let plan = plan_of(CHECK_GLOW).expect("the glow is drawn");
        assert_eq!(plan.layers.len(), 2);
        let glow = plan.layers[0];
        assert_eq!(glow.source, LayerSource::Graphic);
        assert_eq!(glow.std_dev, (6.0, 6.0));
        assert_eq!(glow.offset, (0.0, 0.0));
        assert!(glow.linear_rgb, "SVG filters blur in linearRGB by default");
        assert!(plan.layers[1].is_plain_source(), "the sharp copy is on top");

        // Default region: -10% / 120% of the stroked path's bounding box
        // (x 30..92, y 38..84 — the fill bbox, as SVG's objectBoundingBox).
        assert_close(plan.region.x, 30.0 - 0.1 * 62.0);
        assert_close(plan.region.y, 38.0 - 0.1 * 46.0);
        assert_close(plan.region.width, 1.2 * 62.0);
        assert_close(plan.region.height, 1.2 * 46.0);
    }

    #[test]
    fn deviation_and_region_scale_with_the_drawing_transform() {
        let svg = CHECK_GLOW.replace(
            r#"<path d="M30 62"#,
            r#"<g transform="translate(5 7) scale(2 3)"><path d="M30 62"#,
        ).replace("filter=\"url(#glow)\"/>", "filter=\"url(#glow)\"/></g>");
        let plan = plan_of(&svg).expect("drawn");
        assert_eq!(plan.layers[0].std_dev, (12.0, 18.0));
        assert_close(plan.region.x, 5.0 + 2.0 * (30.0 - 6.2));
        assert_close(plan.region.y, 7.0 + 3.0 * (38.0 - 4.6));
        assert_close(plan.region.width, 2.0 * 74.4);
        assert_close(plan.region.height, 3.0 * 55.2);
    }

    #[test]
    fn source_alpha_blur_is_a_black_silhouette() {
        let plan = plan_of(r##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10">
            <filter id="f"><feGaussianBlur in="SourceAlpha" stdDeviation="2 4"/></filter>
            <rect width="10" height="10" fill="red" filter="url(#f)"/></svg>"##)
        .expect("drawn");
        assert_eq!(
            plan.layers,
            [FilterLayer {
                source: LayerSource::Silhouette { color: Color::black(), opacity: 1.0 },
                std_dev: (2.0, 4.0),
                offset: (0.0, 0.0),
                linear_rgb: true,
            }]
        );
    }

    #[test]
    fn drop_shadow_recipe_resolves_to_a_tinted_offset_blur_under_the_source() {
        let plan = plan_of(r##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10">
            <filter id="f" color-interpolation-filters="sRGB">
                <feGaussianBlur in="SourceAlpha" stdDeviation="3"/>
                <feOffset dx="2" dy="4" result="o"/>
                <feFlood flood-color="#336699" flood-opacity="0.5"/>
                <feComposite in2="o" operator="in"/>
                <feMerge><feMergeNode/><feMergeNode in="SourceGraphic"/></feMerge>
            </filter>
            <rect width="10" height="10" fill="red" filter="url(#f)"/></svg>"##)
        .expect("drawn");
        assert_eq!(plan.layers.len(), 2);
        assert_eq!(
            plan.layers[0],
            FilterLayer {
                source: LayerSource::Silhouette { color: Color::new_rgb(0x33, 0x66, 0x99), opacity: 0.5 },
                std_dev: (3.0, 3.0),
                offset: (2.0, 4.0),
                linear_rgb: false,
            }
        );
        assert!(plan.layers[1].is_plain_source());
    }

    #[test]
    fn fe_drop_shadow_resolves_like_the_recipe() {
        let plan = plan_of(r##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10">
            <filter id="f"><feDropShadow dx="1" dy="2" stdDeviation="3" flood-color="#ff0000"/></filter>
            <rect width="10" height="10" fill="blue" filter="url(#f)"/></svg>"##)
        .expect("drawn");
        assert_eq!(plan.layers.len(), 2);
        assert_eq!(plan.layers[0].source, LayerSource::Silhouette { color: Color::new_rgb(255, 0, 0), opacity: 1.0 });
        assert_eq!(plan.layers[0].std_dev, (3.0, 3.0));
        assert_eq!(plan.layers[0].offset, (1.0, 2.0));
        assert!(plan.layers[1].is_plain_source());
    }

    #[test]
    fn css_blur_function_is_drawn() {
        let plan = plan_of(r##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10">
            <rect width="10" height="10" fill="blue" style="filter: blur(2px)"/></svg>"##)
        .expect("drawn");
        assert_eq!(plan.layers.len(), 1);
        assert_eq!(plan.layers[0].std_dev, (2.0, 2.0));
    }

    #[test]
    fn unsupported_primitives_render_unfiltered() {
        for body in [
            r#"<feColorMatrix type="saturate" values="0"/>"#,
            r#"<feMorphology operator="dilate" radius="2"/>"#,
            r#"<feTurbulence baseFrequency="0.05"/>"#,
            r#"<feGaussianBlur stdDeviation="2"/><feComposite in2="SourceGraphic" operator="xor"/>"#,
            // A blur of a merged stack isn't one layer.
            r#"<feMerge><feMergeNode in="SourceAlpha"/><feMergeNode in="SourceGraphic"/></feMerge><feGaussianBlur stdDeviation="2"/>"#,
            // A primitive subregion other than the filter region.
            r#"<feGaussianBlur stdDeviation="2" x="0" y="0" width="5" height="5"/>"#,
        ] {
            let svg = format!(
                r##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10">
                <filter id="f">{body}</filter>
                <rect width="10" height="10" fill="red" filter="url(#f)"/></svg>"##
            );
            assert_eq!(plan_of(&svg), None, "{body}");
        }
    }

    #[test]
    fn two_filters_in_one_list_render_unfiltered() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10">
            <filter id="a"><feGaussianBlur stdDeviation="1"/></filter>
            <filter id="b"><feOffset dx="1"/></filter>
            <rect width="10" height="10" fill="red" filter="url(#a) url(#b)"/></svg>"##;
        assert_eq!(plan_of(svg), None);
    }

    fn raster(w: usize, h: usize) -> Vec<u8> {
        vec![0u8; w * h * 4]
    }

    #[test]
    fn blur_spreads_a_dot_symmetrically_and_keeps_its_mass() {
        for sigma in [1.0f32, 4.0] {
            let (w, h) = (41, 41);
            let mut px = raster(w, h);
            let c = (20 * w + 20) * 4;
            px[c..c + 4].copy_from_slice(&[255, 255, 255, 255]);
            // A 3×3 white block, so integer rounding doesn't swamp the mass.
            for dy in 0..3 {
                for dx in 0..3 {
                    let i = ((19 + dy) * w + 19 + dx) * 4;
                    px[i..i + 4].copy_from_slice(&[255, 255, 255, 255]);
                }
            }
            let before: u32 = px.iter().skip(3).step_by(4).map(|&a| a as u32).sum();
            let mut layer = RasterLayer { pixels: &mut px, width: w, height: h, stride: w * 4, scale: (1.0, 1.0) };
            gaussian_blur(&mut layer, (sigma, sigma));
            let alpha = |x: usize, y: usize| px[(y * w + x) * 4 + 3];
            assert!(alpha(20, 20) < 255, "the centre spreads (σ {sigma})");
            assert_eq!(alpha(15, 20), alpha(25, 20), "left/right symmetric (σ {sigma})");
            assert_eq!(alpha(20, 15), alpha(20, 25), "up/down symmetric (σ {sigma})");
            let after: u32 = px.iter().skip(3).step_by(4).map(|&a| a as u32).sum();
            let drift = (after as f32 - before as f32).abs() / before as f32;
            assert!(drift < 0.05, "mass kept within 5% (σ {sigma}): {before} → {after}");
        }
    }

    #[test]
    fn process_layer_tints_a_silhouette() {
        let mut px = vec![10, 20, 30, 255, 0, 0, 0, 128, 0, 0, 0, 0];
        let mut layer = RasterLayer { pixels: &mut px, width: 3, height: 1, stride: 12, scale: (1.0, 1.0) };
        let l = FilterLayer::source(LayerSource::Silhouette { color: Color::new_rgb(200, 100, 0), opacity: 0.5 });
        process_layer(&mut layer, &l);
        assert_eq!(&px[..4], &[100, 50, 0, 128]);
        assert_eq!(&px[4..8], &[50, 25, 0, 64]);
        assert_eq!(&px[8..], &[0, 0, 0, 0]);
    }

    #[test]
    fn process_layer_floods() {
        let mut px = raster(2, 2);
        let mut layer = RasterLayer { pixels: &mut px, width: 2, height: 2, stride: 8, scale: (1.0, 1.0) };
        let l = FilterLayer::source(LayerSource::Flood { color: Color::new_rgb(255, 0, 0), opacity: 1.0 });
        process_layer(&mut layer, &l);
        assert!(px.chunks(4).all(|p| p == [255, 0, 0, 255]));
    }

    #[test]
    fn blur_deviation_scales_with_bitmap_density() {
        // The same layer at 3 px per unit spreads three times as far.
        let run = |scale: f32| {
            let w = 61;
            let mut px = raster(w, 1);
            px[30 * 4..30 * 4 + 4].copy_from_slice(&[0, 0, 0, 255]);
            let mut layer = RasterLayer { pixels: &mut px, width: w, height: 1, stride: w * 4, scale: (scale, scale) };
            let mut l = FilterLayer::source(LayerSource::Graphic);
            l.std_dev = (2.0, 0.0);
            l.linear_rgb = false;
            process_layer(&mut layer, &l);
            px.iter().skip(3).step_by(4).filter(|&&a| a > 0).count()
        };
        assert!(run(3.0) > 2 * run(1.0));
    }

    #[test]
    fn linear_rgb_round_trip_keeps_opaque_colours() {
        let to = srgb_to_linear_table();
        let from = linear_to_srgb_table();
        for c in [0u8, 128, 200, 255] {
            let back = from[to[c as usize] as usize] as i32;
            // 8-bit linear storage loses the darkest steps; resvg's tables do too.
            assert!((back - c as i32).abs() <= 13, "{c} → {back}");
        }
    }
}
