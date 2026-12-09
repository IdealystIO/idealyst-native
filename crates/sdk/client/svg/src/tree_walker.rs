//! Shared usvg-tree-to-native-vector walker.
//!
//! Parses SVG markup with `usvg` and replays the resulting tree
//! against an [`SvgPainter`] implementation that knows how to talk to
//! a single backend's vector primitives.
//!
//! # Coverage
//!
//! - Paths with solid / linear / radial gradient fills, solid strokes
//! - Group opacity (offscreen-composited via `with_opacity`)
//! - ClipPaths (accumulated into one native path, then `with_clip`)
//! - Masks (luminance + alpha, offscreen-rendered via `with_mask`)
//! - Embedded raster images (PNG / JPEG / GIF — `draw_image`)
//! - Embedded nested SVG (recursive walk via the image's own Tree)
//! - Text (when usvg's `text` feature is on, we walk
//!   `Text::flattened()` like any other group)
//!
//! - Filters: `feGaussianBlur`, `feOffset`, `feMerge`, `feFlood`,
//!   `feComposite` (`in` / `over`) and `feDropShadow` — the glow and
//!   drop-shadow shapes. [`crate::filter::plan`] resolves a group's filter
//!   into layers; a layer that is the plain source draws as vectors
//!   (clipped to the filter region), the rest go through
//!   [`SvgPainter::draw_raster_layer`] and [`crate::filter::process_layer`].
//!   A filter using anything else renders its children unfiltered — the
//!   exact list is in the `filter` module docs.
//!
//! # What's pre-resolved by usvg
//!
//! - Each `Path` carries `abs_transform()`, the full ancestor-chain
//!   composed transform. The walker applies that *per path* —
//!   group transforms are NOT pushed/popped during walk.
//! - Gradient coordinates are pre-resolved into user-space.
//! - Mask + clipPath transforms are baked into the child paths'
//!   `abs_transform()` too.

use usvg::tiny_skia_path::{PathSegment, Point};
use usvg::{Color, FillRule, LineCap, LineJoin, Node, Paint, Transform};

/// Per-backend painter that the walker drives. Implementations bridge
/// trait calls to UIBezierPath/CGContext (iOS) or
/// `android.graphics.Path`/Canvas (Android). The trait surface is
/// designed so adding a new SVG feature == adding one method here
/// plus one impl per backend — no walker rewrite.
pub trait SvgPainter {
    /// Native path type. iOS = `UIBezierPath`; Android = a `GlobalRef`
    /// to `android.graphics.Path`.
    type Path;

    /// Build a fresh native path object from `segments`. The walker
    /// calls this once per `usvg::Path`. An empty iterator must
    /// produce an empty-but-valid path (used as the seed for clip
    /// accumulation).
    fn build_path<I: Iterator<Item = PathSegment>>(&mut self, segments: I) -> Self::Path;

    /// Append `segments` (each point transformed by `t`) to `dest`.
    /// Used by the walker to merge multiple child paths of a
    /// `clipPath` into a single native path before pushing it as
    /// the clip region.
    fn extend_path<I: Iterator<Item = PathSegment>>(
        &mut self,
        dest: &mut Self::Path,
        segments: I,
        t: Transform,
    );

    fn fill_solid(&mut self, path: &Self::Path, color: Color, opacity: f32, rule: FillRule);
    fn fill_linear_gradient(
        &mut self,
        path: &Self::Path,
        gradient: &usvg::LinearGradient,
        opacity: f32,
        rule: FillRule,
    );
    fn fill_radial_gradient(
        &mut self,
        path: &Self::Path,
        gradient: &usvg::RadialGradient,
        opacity: f32,
        rule: FillRule,
    );
    fn stroke_solid(
        &mut self,
        path: &Self::Path,
        color: Color,
        opacity: f32,
        params: StrokeParams,
    );

    /// Decode + draw an embedded raster image. The destination rect
    /// is in canvas (post-transform) coordinates — usvg's
    /// `Image::abs_bounding_box()`. The backend handles aspect
    /// preservation (the image is already laid out in `dst_rect` by
    /// usvg's parser per the `<image>` element's preserveAspectRatio).
    fn draw_image(&mut self, kind: &usvg::ImageKind, dst_rect: Rect);

    fn with_transform<R>(&mut self, transform: Transform, f: impl FnOnce(&mut Self) -> R) -> R;

    /// Clip subsequent drawing to `clip` (with the given fill rule)
    /// for the duration of `f`. On `f` return the clip is removed.
    /// `clip` was built by the walker via `build_path` + repeated
    /// `extend_path` over a `usvg::ClipPath`'s contents.
    fn with_clip<R>(
        &mut self,
        clip: &Self::Path,
        rule: FillRule,
        f: impl FnOnce(&mut Self) -> R,
    ) -> R;

    /// Wrap `f` in an offscreen layer composited at `alpha` at end.
    /// Required for group opacity to render correctly — applying
    /// opacity per-child instead of via a layer would double up
    /// alpha on overlapping children.
    fn with_opacity<R>(&mut self, alpha: f32, f: impl FnOnce(&mut Self) -> R) -> R;

    /// SVG `mask` element. The mask is rendered first (via
    /// `render_mask` — a closure the painter invokes inside its
    /// offscreen pass), then `f` runs against the masked
    /// destination. `kind` selects whether luminance or alpha
    /// channel of the mask is the source. `dst_rect` is the mask's
    /// user-space extent (from `usvg::Mask::rect()`); the painter
    /// uses it to size the offscreen buffer correctly.
    ///
    /// Two-callback shape is intentional: the painter controls the
    /// offscreen render order (push offscreen → render_mask → capture
    /// → push masked-content → f → composite), and the walker doesn't
    /// need to know any of that machinery — it just provides what to
    /// paint for each role.
    fn with_mask<R>(
        &mut self,
        kind: MaskKind,
        dst_rect: Rect,
        render_mask: impl FnOnce(&mut Self),
        f: impl FnOnce(&mut Self) -> R,
    ) -> R;

    /// One rasterized layer of a filter's output. Paint `render` into an
    /// offscreen RGBA8 premultiplied bitmap covering `region` (canvas
    /// coordinates) at the painter's own pixel density, hand the pixels
    /// to `process` (which tints and blurs them in place), then draw the
    /// bitmap over `region` moved by `offset` (canvas units). The walker
    /// has already clipped to the filter region.
    ///
    /// `render` and `process` are trait objects for the reason
    /// [`apply_mask`]'s callback is: `render` walks children, which may
    /// hold another filtered group.
    fn draw_raster_layer(
        &mut self,
        region: Rect,
        offset: (f32, f32),
        render: &mut dyn FnMut(&mut Self),
        process: &mut dyn FnMut(&mut crate::filter::RasterLayer<'_>),
    );
}

/// Stroke parameters extracted from a `usvg::Stroke` so the painter
/// trait can stay agnostic of the usvg type.
#[derive(Clone)]
pub struct StrokeParams<'a> {
    pub width: f32,
    pub linecap: LineCap,
    pub linejoin: LineJoin,
    pub miter_limit: f32,
    pub dasharray: Option<&'a [f32]>,
    pub dashoffset: f32,
}

/// Axis-aligned rectangle in canvas (user-space) coordinates. Used
/// for image destination rects.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// Mask source channel — selects how the offscreen-rendered mask
/// content becomes an alpha value for the masked content.
#[derive(Clone, Copy, Debug)]
pub enum MaskKind {
    /// Use the perceptual luminance of the mask's RGB output (default
    /// per SVG spec). A white mask region = fully visible content,
    /// black region = fully hidden.
    Luminance,
    /// Use the alpha channel of the mask's output directly. Opaque
    /// mask regions = visible content.
    Alpha,
}

impl From<usvg::MaskType> for MaskKind {
    fn from(t: usvg::MaskType) -> Self {
        match t {
            usvg::MaskType::Luminance => MaskKind::Luminance,
            usvg::MaskType::Alpha => MaskKind::Alpha,
        }
    }
}

/// Walk a parsed SVG tree, painting it into `painter`.
pub fn render_tree<P: SvgPainter>(painter: &mut P, tree: &usvg::Tree) {
    walk_group(painter, tree.root());
}

fn walk_group<P: SvgPainter>(painter: &mut P, group: &usvg::Group) {
    let opacity = group.opacity().get();
    let clip = group.clip_path();
    let mask = group.mask();

    // Composition order (per the SVG spec): the masked-and-clipped
    // children render at the group's alpha. So opacity wraps clip
    // wraps mask wraps the child walk.
    // The filter is innermost (SVG: filter, then clip, then mask, then
    // opacity). A filter the painters can't draw is `None`, and the
    // children render unfiltered.
    let filter_plan = if group.filters().is_empty() {
        None
    } else {
        crate::filter::plan(group.filters(), group.abs_transform())
    };
    let paint_children = |painter: &mut P| match &filter_plan {
        Some(plan) => apply_filter(painter, plan, group),
        None => walk_group_children(painter, group),
    };
    let paint_with_mask = |painter: &mut P| {
        if let Some(m) = mask {
            apply_mask(painter, m, &mut |painter: &mut P| paint_children(painter));
        } else {
            paint_children(painter);
        }
    };
    let paint_with_clip = |painter: &mut P| {
        if let Some(c) = clip {
            apply_clip(painter, c, paint_with_mask);
        } else {
            paint_with_mask(painter);
        }
    };

    if opacity < 1.0 {
        painter.with_opacity(opacity, paint_with_clip);
    } else {
        paint_with_clip(painter);
    }
}

/// Paint `group`'s children through `plan`: each layer bottom to top,
/// all clipped to the filter region.
fn apply_filter<P: SvgPainter>(painter: &mut P, plan: &crate::filter::FilterPlan, group: &usvg::Group) {
    let r = plan.region;
    let clip = painter.build_path(
        [
            PathSegment::MoveTo(Point { x: r.x, y: r.y }),
            PathSegment::LineTo(Point { x: r.x + r.width, y: r.y }),
            PathSegment::LineTo(Point { x: r.x + r.width, y: r.y + r.height }),
            PathSegment::LineTo(Point { x: r.x, y: r.y + r.height }),
            PathSegment::Close,
        ]
        .into_iter(),
    );
    painter.with_clip(&clip, FillRule::NonZero, |painter| {
        for layer in &plan.layers {
            if layer.is_plain_source() {
                walk_group_children(painter, group);
                continue;
            }
            let needs_source = layer.needs_source();
            painter.draw_raster_layer(
                r,
                layer.offset,
                &mut |painter: &mut P| {
                    if needs_source {
                        walk_group_children(painter, group);
                    }
                },
                &mut |raster| crate::filter::process_layer(raster, layer),
            );
        }
    });
}

fn walk_group_children<P: SvgPainter>(painter: &mut P, group: &usvg::Group) {
    for node in group.children() {
        walk_node(painter, node);
    }
}

fn walk_node<P: SvgPainter>(painter: &mut P, node: &Node) {
    match node {
        Node::Group(g) => walk_group(painter, g),
        Node::Path(p) => paint_path(painter, p),
        Node::Image(img) => paint_image(painter, img),
        // `Text::flattened()` is a `Group` of paths that usvg
        // pre-computed during parsing (when the `text` feature is on).
        // Walking it is identical to walking any other group — no
        // text-specific code lives in the painter.
        Node::Text(t) => walk_group(painter, t.flattened()),
    }
}

fn paint_path<P: SvgPainter>(painter: &mut P, path: &usvg::Path) {
    if !path.is_visible() {
        return;
    }
    let segments = path.data().segments();
    let abs_transform = path.abs_transform();

    painter.with_transform(abs_transform, |painter| {
        let native = painter.build_path(segments);
        match path.paint_order() {
            usvg::PaintOrder::FillAndStroke => {
                if let Some(fill) = path.fill() {
                    apply_fill(painter, &native, fill);
                }
                if let Some(stroke) = path.stroke() {
                    apply_stroke(painter, &native, stroke);
                }
            }
            usvg::PaintOrder::StrokeAndFill => {
                if let Some(stroke) = path.stroke() {
                    apply_stroke(painter, &native, stroke);
                }
                if let Some(fill) = path.fill() {
                    apply_fill(painter, &native, fill);
                }
            }
        }
    });
}

fn paint_image<P: SvgPainter>(painter: &mut P, img: &usvg::Image) {
    if !img.is_visible() {
        return;
    }
    match img.kind() {
        // Nested SVG: render via the same walker. usvg's parser
        // already placed the inner tree at the right transform via
        // the wrapping group, so we just recurse.
        usvg::ImageKind::SVG(inner) => {
            render_tree(painter, inner);
        }
        // Raster image: the bitmap fills `(0, 0, size)` in the image's
        // own space, which `abs_transform` maps to the canvas (usvg folds
        // `x`/`y`, the `<image>` size and `preserveAspectRatio` into it).
        // Not `abs_bounding_box`: usvg 0.42 applies the transform to an
        // already-transformed box there, so a scaled image drew that many
        // times too large.
        _ => {
            let size = img.size();
            let rect = Rect {
                x: 0.0,
                y: 0.0,
                width: size.width(),
                height: size.height(),
            };
            painter.with_transform(img.abs_transform(), |painter| {
                painter.draw_image(img.kind(), rect);
            });
        }
    }
}

fn apply_fill<P: SvgPainter>(painter: &mut P, native: &P::Path, fill: &usvg::Fill) {
    let opacity = fill.opacity().get();
    let rule = fill.rule();
    match fill.paint() {
        Paint::Color(c) => painter.fill_solid(native, *c, opacity, rule),
        Paint::LinearGradient(g) => painter.fill_linear_gradient(native, g, opacity, rule),
        Paint::RadialGradient(g) => painter.fill_radial_gradient(native, g, opacity, rule),
        Paint::Pattern(_) => painter.fill_solid(native, Color::black(), opacity, rule),
    }
}

fn apply_stroke<P: SvgPainter>(painter: &mut P, native: &P::Path, stroke: &usvg::Stroke) {
    let opacity = stroke.opacity().get();
    let params = StrokeParams {
        width: stroke.width().get(),
        linecap: stroke.linecap(),
        linejoin: stroke.linejoin(),
        miter_limit: stroke.miterlimit().get(),
        dasharray: stroke.dasharray(),
        dashoffset: stroke.dashoffset(),
    };
    let color = match stroke.paint() {
        Paint::Color(c) => *c,
        Paint::LinearGradient(g) => first_stop_color(g.stops()).unwrap_or(Color::black()),
        Paint::RadialGradient(g) => first_stop_color(g.stops()).unwrap_or(Color::black()),
        Paint::Pattern(_) => Color::black(),
    };
    painter.stroke_solid(native, color, opacity, params);
}

fn first_stop_color(stops: &[usvg::Stop]) -> Option<Color> {
    stops.first().map(|s| s.color())
}

// ----------------------------------------------------------------------------
// ClipPath + Mask machinery
// ----------------------------------------------------------------------------

/// Build a native path from a `usvg::ClipPath` (the union of its
/// child paths, each at its own `abs_transform`) and run `f` inside
/// the clip region.
fn apply_clip<P: SvgPainter>(
    painter: &mut P,
    clip: &usvg::ClipPath,
    f: impl FnOnce(&mut P),
) {
    let clip_path = build_clip_geometry(painter, clip.root());
    // SVG spec: clipPath uses non-zero fill rule by default. The
    // individual children's `fill-rule` is ignored here — the clip
    // is a single union. Honoring per-child fill rules would need
    // multiple successive intersected clips, which is rare enough
    // in practice that the simpler union behavior matches resvg's
    // output on every test SVG.
    let rule = FillRule::NonZero;

    // ClipPaths can themselves carry a `clip_path` attribute (nested
    // clipping). Apply the outer clip first, then the inner. The
    // intersection is what the masked content sees.
    if let Some(inner_clip) = clip.clip_path() {
        painter.with_clip(&clip_path, rule, |painter| {
            apply_clip(painter, inner_clip, f);
        });
    } else {
        painter.with_clip(&clip_path, rule, f);
    }
}

/// Accumulate all paths inside a clipPath's content group (recursing
/// through nested groups) into a single native path.
fn build_clip_geometry<P: SvgPainter>(painter: &mut P, group: &usvg::Group) -> P::Path {
    let mut acc = painter.build_path(std::iter::empty());
    extend_clip_geometry(painter, &mut acc, group);
    acc
}

fn extend_clip_geometry<P: SvgPainter>(
    painter: &mut P,
    acc: &mut P::Path,
    group: &usvg::Group,
) {
    for node in group.children() {
        match node {
            Node::Path(p) => {
                painter.extend_path(acc, p.data().segments(), p.abs_transform());
            }
            Node::Group(g) => extend_clip_geometry(painter, acc, g),
            // `<text>` inside `<clipPath>` is technically supported
            // by SVG (text outlines as clip region). For v2 we can
            // walk text.flattened() the same way; for now skip
            // (text-as-clip is exceedingly rare).
            Node::Text(_) => {}
            // `<image>` inside `<clipPath>` is spec-invalid — skip.
            Node::Image(_) => {}
        }
    }
}

/// Paint `f` through `mask`.
///
/// `f` is a trait object because this recurses: a chained mask paints its
/// content with a closure of its own, so a generic `f` would be a new type at
/// every level and rustc would instantiate it forever. Only a build finds that
/// (`cargo check` does not instantiate).
fn apply_mask<P: SvgPainter>(painter: &mut P, mask: &usvg::Mask, f: &mut dyn FnMut(&mut P)) {
    let kind = MaskKind::from(mask.kind());
    let r = mask.rect();
    let rect = Rect {
        x: r.x(),
        y: r.y(),
        width: r.width(),
        height: r.height(),
    };
    // Masks can chain to another mask (`<mask mask="...">`). usvg
    // 0.42 exposes the chained mask but not a `clip-path` attribute
    // on Mask (which is rare in real SVGs — `clip-path` on a mask
    // is uncommon; chained masks cover the same need).
    let mask_root = mask.root();
    let inner_mask = mask.mask();

    let render_mask_content = move |painter: &mut P| {
        if let Some(inner) = inner_mask {
            apply_mask(painter, inner, &mut |painter: &mut P| {
                walk_group_children(painter, mask_root);
            });
        } else {
            walk_group_children(painter, mask_root);
        }
    };

    painter.with_mask(kind, rect, render_mask_content, f);
}

// ----------------------------------------------------------------------------
// Helpers shared with backends
// ----------------------------------------------------------------------------

/// Apply a `tiny_skia_path::Transform` to a point. Mirrors
/// `Transform::map_point` on newer tiny-skia, which doesn't ship in
/// the 0.11 path crate we depend on.
pub fn map_point(t: Transform, p: Point) -> Point {
    Point {
        x: t.sx * p.x + t.kx * p.y + t.tx,
        y: t.ky * p.x + t.sy * p.y + t.ty,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Records what the walker asks for, in order. `.1` is the transform
    /// stack the walker has pushed.
    #[derive(Default)]
    struct Recorder(Vec<String>, Vec<Transform>);

    impl SvgPainter for Recorder {
        type Path = ();
        fn build_path<I: Iterator<Item = PathSegment>>(&mut self, _: I) {}
        fn extend_path<I: Iterator<Item = PathSegment>>(&mut self, _: &mut (), _: I, _: Transform) {}
        fn fill_solid(&mut self, _: &(), c: Color, _: f32, _: FillRule) {
            self.0.push(format!("fill #{:02x}{:02x}{:02x}", c.red, c.green, c.blue));
        }
        fn fill_linear_gradient(&mut self, _: &(), _: &usvg::LinearGradient, _: f32, _: FillRule) {}
        fn fill_radial_gradient(&mut self, _: &(), _: &usvg::RadialGradient, _: f32, _: FillRule) {}
        fn stroke_solid(&mut self, _: &(), _: Color, _: f32, _: StrokeParams) {
            self.0.push("stroke".into());
        }
        fn draw_image(&mut self, _: &usvg::ImageKind, r: Rect) {
            let t = self.1.last().copied().unwrap_or_default();
            self.0.push(format!(
                "image {}x{} at scale {},{} offset {},{}",
                r.width, r.height, t.sx, t.sy, t.tx, t.ty
            ));
        }
        fn with_transform<R>(&mut self, t: Transform, f: impl FnOnce(&mut Self) -> R) -> R {
            self.1.push(t);
            let r = f(self);
            self.1.pop();
            r
        }
        fn with_clip<R>(&mut self, _: &(), _: FillRule, f: impl FnOnce(&mut Self) -> R) -> R {
            self.0.push("clip(".into());
            let r = f(self);
            self.0.push(")".into());
            r
        }
        fn with_opacity<R>(&mut self, _: f32, f: impl FnOnce(&mut Self) -> R) -> R {
            f(self)
        }
        fn with_mask<R>(
            &mut self,
            _: MaskKind,
            _: Rect,
            render_mask: impl FnOnce(&mut Self),
            f: impl FnOnce(&mut Self) -> R,
        ) -> R {
            self.0.push("mask(".into());
            render_mask(self);
            self.0.push(")".into());
            f(self)
        }
        fn draw_raster_layer(
            &mut self,
            _: Rect,
            offset: (f32, f32),
            render: &mut dyn FnMut(&mut Self),
            _: &mut dyn FnMut(&mut crate::filter::RasterLayer<'_>),
        ) {
            self.0.push(format!("raster@{},{}(", offset.0, offset.1));
            render(self);
            self.0.push(")".into());
        }
    }

    /// REGRESSION: `apply_mask` took its callback by type, so an app using
    /// `svg` did not build for iOS ("reached the recursion limit while
    /// instantiating `apply_mask`"). Building this test is the check; it also
    /// pins the order a chained mask paints in.
    #[test]
    fn regression_a_chained_mask_builds_and_masks_the_mask() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10">
            <mask id="outer"><rect width="10" height="10" fill="#111111"/></mask>
            <mask id="inner" mask="url(#outer)"><rect width="10" height="10" fill="#222222"/></mask>
            <g mask="url(#inner)"><rect width="10" height="10" fill="#333333"/></g>
        </svg>"##;
        let tree = usvg::Tree::from_str(svg, &usvg::Options::default())
            .expect("parses");
        let mut painter = Recorder::default();
        render_tree(&mut painter, &tree);
        assert_eq!(
            painter.0,
            ["mask(", "mask(", "fill #111111", ")", "fill #222222", ")", "fill #333333"]
        );
    }

    /// The LumiTask logo's glow: a blurred raster copy of the check mark,
    /// then the sharp vector copy on top, both inside the filter region's
    /// clip.
    #[test]
    fn glow_paints_a_raster_blur_under_the_vector_source() {
        let tree = usvg::Tree::from_str(crate::filter::CHECK_GLOW, &usvg::Options::default())
            .expect("parses");
        let mut painter = Recorder::default();
        render_tree(&mut painter, &tree);
        assert_eq!(painter.0, ["clip(", "raster@0,0(", "stroke", ")", "stroke", ")"]);
    }

    /// REGRESSION (LumiTask): a filter the painters can't draw keeps the
    /// documented behaviour — the children render, unfiltered.
    #[test]
    fn unsupported_filter_renders_children_unfiltered() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10">
            <filter id="f"><feColorMatrix type="saturate" values="0"/></filter>
            <rect width="10" height="10" fill="#ff0000" filter="url(#f)"/></svg>"##;
        let tree = usvg::Tree::from_str(svg, &usvg::Options::default()).expect("parses");
        let mut painter = Recorder::default();
        render_tree(&mut painter, &tree);
        assert_eq!(painter.0, ["fill #ff0000"]);
    }

    /// REGRESSION: a raster `<image>` drawn at any size other than its
    /// bitmap's drew many times too large on iOS and Android (a 4×4 PNG
    /// shown at 120×60 covered 3600×900) — the walker took usvg's
    /// `abs_bounding_box`, which applies the image transform twice. The
    /// bitmap now fills its own size under the image's transform.
    #[test]
    fn regression_scaled_image_fills_its_box_once() {
        let png = "iVBORw0KGgoAAAANSUhEUgAAAAQAAAAECAYAAACp8Z5+AAAAEklEQVR4nGP4z8DwHxkzkC4AADxAH+HggXe0AAAAAElFTkSuQmCC";
        let svg = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="120" height="120">
            <image x="10" y="20" width="120" height="60" preserveAspectRatio="none" href="data:image/png;base64,{png}"/></svg>"##
        );
        let tree = usvg::Tree::from_str(&svg, &usvg::Options::default()).expect("parses");
        let mut painter = Recorder::default();
        render_tree(&mut painter, &tree);
        assert_eq!(painter.0, ["image 4x4 at scale 30,15 offset 10,20"]);
    }
}
