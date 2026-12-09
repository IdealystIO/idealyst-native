//! Color glyphs (`COLR` v0 and v1) painted to RGBA.
//!
//! skrifa walks the glyph's paint graph and calls [`ColorPainter`]; this
//! painter keeps a stack of clip masks (each one a glyph outline or box
//! rasterized with the coverage rasterizer), a stack of transforms, and a
//! stack of layers, and evaluates each fill per pixel. Solid fills and
//! linear, radial and sweep gradients are drawn; every composite mode
//! merges as source-over, which is what the emoji fonts in use need.
//!
//! The paint graph is in font units, y up; the base transform maps it to
//! the image (px, y down), as the outline path does.

use skrifa::color::{Brush, ColorGlyph, ColorPainter, ColorStop, CompositeMode, Extend, Transform};
use skrifa::instance::Size;
use skrifa::metrics::BoundingBox;
use skrifa::outline::DrawSettings;
use skrifa::raw::types::GlyphId;
use skrifa::MetadataProvider;

use crate::font::Font;
use crate::raster::{Content, GlyphImage, PathCollector, PathEl, PenTransform, Rasterizer};

/// Palette index the paint graph uses for the text's own color. A cached
/// glyph image can't know it, so it draws black, the default text color.
const FOREGROUND_INDEX: u16 = 0xFFFF;

#[derive(Clone, Copy, Debug)]
struct Affine {
    xx: f32,
    yx: f32,
    xy: f32,
    yy: f32,
    dx: f32,
    dy: f32,
}

impl Affine {
    fn apply(&self, x: f32, y: f32) -> (f32, f32) {
        (
            self.xx * x + self.xy * y + self.dx,
            self.yx * x + self.yy * y + self.dy,
        )
    }

    /// `self` after `inner`: points go through `inner` first.
    fn then(&self, inner: &Affine) -> Affine {
        Affine {
            xx: self.xx * inner.xx + self.xy * inner.yx,
            yx: self.yx * inner.xx + self.yy * inner.yx,
            xy: self.xx * inner.xy + self.xy * inner.yy,
            yy: self.yx * inner.xy + self.yy * inner.yy,
            dx: self.xx * inner.dx + self.xy * inner.dy + self.dx,
            dy: self.yx * inner.dx + self.yy * inner.dy + self.dy,
        }
    }

    fn invert(&self) -> Option<Affine> {
        let det = self.xx * self.yy - self.xy * self.yx;
        if det.abs() < 1e-12 {
            return None;
        }
        let inv = 1.0 / det;
        let (xx, xy, yx, yy) = (self.yy * inv, -self.xy * inv, -self.yx * inv, self.xx * inv);
        Some(Affine {
            xx,
            yx,
            xy,
            yy,
            dx: -(xx * self.dx + xy * self.dy),
            dy: -(yx * self.dx + yy * self.dy),
        })
    }
}

impl From<Transform> for Affine {
    fn from(t: Transform) -> Self {
        Affine {
            xx: t.xx,
            yx: t.yx,
            xy: t.xy,
            yy: t.yy,
            dx: t.dx,
            dy: t.dy,
        }
    }
}

/// An outline pen that maps through an affine transform.
struct AffinePen<'a> {
    t: Affine,
    path: &'a mut Vec<PathEl>,
}

impl skrifa::outline::OutlinePen for AffinePen<'_> {
    fn move_to(&mut self, x: f32, y: f32) {
        let (x, y) = self.t.apply(x, y);
        self.path.push(PathEl::Move(x, y));
    }
    fn line_to(&mut self, x: f32, y: f32) {
        let (x, y) = self.t.apply(x, y);
        self.path.push(PathEl::Line(x, y));
    }
    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        let (cx, cy) = self.t.apply(cx, cy);
        let (x, y) = self.t.apply(x, y);
        self.path.push(PathEl::Quad(cx, cy, x, y));
    }
    fn curve_to(&mut self, ax: f32, ay: f32, bx: f32, by: f32, x: f32, y: f32) {
        let (ax, ay) = self.t.apply(ax, ay);
        let (bx, by) = self.t.apply(bx, by);
        let (x, y) = self.t.apply(x, y);
        self.path.push(PathEl::Cubic(ax, ay, bx, by, x, y));
    }
    fn close(&mut self) {
        self.path.push(PathEl::Close);
    }
}

/// The path of glyph `gid`'s outline (font units) under `t`.
fn glyph_path(font: &Font, gid: GlyphId, t: Affine) -> Vec<PathEl> {
    let mut path = Vec::new();
    let font_ref = font.font_ref();
    if let Some(outline) = font_ref.outline_glyphs().get(gid) {
        let _ = outline.draw(
            DrawSettings::unhinted(Size::unscaled(), font.location()),
            &mut AffinePen { t, path: &mut path },
        );
    }
    path
}

fn box_path(b: BoundingBox, t: Affine) -> Vec<PathEl> {
    let corners = [
        (b.x_min, b.y_min),
        (b.x_max, b.y_min),
        (b.x_max, b.y_max),
        (b.x_min, b.y_max),
    ];
    let mut path: Vec<PathEl> = corners
        .iter()
        .enumerate()
        .map(|(i, &(x, y))| {
            let (x, y) = t.apply(x, y);
            if i == 0 {
                PathEl::Move(x, y)
            } else {
                PathEl::Line(x, y)
            }
        })
        .collect();
    path.push(PathEl::Close);
    path
}

fn path_bounds(path: Vec<PathEl>) -> Option<(f32, f32, f32, f32)> {
    let mut c = PathCollector::new(PenTransform {
        scale: 1.0,
        dx: 0.0,
        skew: 0.0,
    });
    c.els = path;
    c.bounds()
}

/// First pass: the union of every clip the graph draws through.
struct BoundsPainter<'a> {
    font: &'a Font,
    transforms: Vec<Affine>,
    bounds: Option<(f32, f32, f32, f32)>,
}

impl BoundsPainter<'_> {
    fn add(&mut self, b: Option<(f32, f32, f32, f32)>) {
        if let Some((x0, y0, x1, y1)) = b {
            self.bounds = Some(match self.bounds {
                None => (x0, y0, x1, y1),
                Some((a0, b0, a1, b1)) => (a0.min(x0), b0.min(y0), a1.max(x1), b1.max(y1)),
            });
        }
    }
}

impl ColorPainter for BoundsPainter<'_> {
    fn push_transform(&mut self, t: Transform) {
        let top = *self.transforms.last().expect("base transform");
        self.transforms.push(top.then(&t.into()));
    }
    fn pop_transform(&mut self) {
        self.transforms.pop();
    }
    fn push_clip_glyph(&mut self, gid: GlyphId) {
        let t = *self.transforms.last().expect("base transform");
        let b = path_bounds(glyph_path(self.font, gid, t));
        self.add(b);
    }
    fn push_clip_box(&mut self, _b: BoundingBox) {}
    fn pop_clip(&mut self) {}
    fn fill(&mut self, _brush: Brush<'_>) {}
    fn push_layer(&mut self, _mode: CompositeMode) {}
}

/// Second pass: paint into premultiplied RGBA layers.
struct RasterPainter<'a> {
    font: &'a Font,
    palette: Vec<[f32; 4]>,
    w: usize,
    h: usize,
    /// Image-space offset of the bounds' top-left.
    ox: f32,
    oy: f32,
    transforms: Vec<Affine>,
    clips: Vec<Vec<f32>>,
    layers: Vec<Vec<[f32; 4]>>,
}

impl RasterPainter<'_> {
    fn mask(&self, path: &[PathEl]) -> Vec<f32> {
        let mut r = Rasterizer::new(self.w, self.h);
        r.fill_path(path, self.ox, self.oy);
        r.coverage()
    }

    fn push_mask(&mut self, mut m: Vec<f32>) {
        if let Some(top) = self.clips.last() {
            for (a, b) in m.iter_mut().zip(top) {
                *a *= b;
            }
        }
        self.clips.push(m);
    }

    fn color(&self, index: u16, alpha: f32) -> [f32; 4] {
        let c = if index == FOREGROUND_INDEX {
            [0.0, 0.0, 0.0, 1.0]
        } else {
            self.palette
                .get(index as usize)
                .copied()
                .unwrap_or([0.0, 0.0, 0.0, 1.0])
        };
        [c[0], c[1], c[2], c[3] * alpha]
    }

    fn stop_color(&self, stops: &[ColorStop], t: f32, extend: Extend) -> [f32; 4] {
        let t = match extend {
            Extend::Repeat => t - t.floor(),
            Extend::Reflect => {
                let m = t.rem_euclid(2.0);
                if m > 1.0 {
                    2.0 - m
                } else {
                    m
                }
            }
            _ => t.clamp(0.0, 1.0),
        };
        let Some(first) = stops.first() else {
            return [0.0; 4];
        };
        if t <= first.offset {
            return self.color(first.palette_index, first.alpha);
        }
        for pair in stops.windows(2) {
            let (a, b) = (&pair[0], &pair[1]);
            if t <= b.offset {
                let span = (b.offset - a.offset).max(1e-6);
                let f = (t - a.offset) / span;
                let (ca, cb) = (
                    self.color(a.palette_index, a.alpha),
                    self.color(b.palette_index, b.alpha),
                );
                // Interpolate premultiplied, then return straight.
                let pa = [ca[0] * ca[3], ca[1] * ca[3], ca[2] * ca[3], ca[3]];
                let pb = [cb[0] * cb[3], cb[1] * cb[3], cb[2] * cb[3], cb[3]];
                let p: [f32; 4] = std::array::from_fn(|i| pa[i] + (pb[i] - pa[i]) * f);
                return if p[3] > 0.0 {
                    [p[0] / p[3], p[1] / p[3], p[2] / p[3], p[3]]
                } else {
                    [0.0; 4]
                };
            }
        }
        let last = stops.last().expect("non-empty");
        self.color(last.palette_index, last.alpha)
    }

    /// The brush's straight color at brush-space point (`x`, `y`).
    fn eval(&self, brush: &Brush<'_>, x: f32, y: f32) -> [f32; 4] {
        match *brush {
            Brush::Solid {
                palette_index,
                alpha,
            } => self.color(palette_index, alpha),
            Brush::LinearGradient {
                p0,
                p1,
                color_stops,
                extend,
            } => {
                let (dx, dy) = (p1.x - p0.x, p1.y - p0.y);
                let len2 = dx * dx + dy * dy;
                let t = if len2 > 0.0 {
                    ((x - p0.x) * dx + (y - p0.y) * dy) / len2
                } else {
                    0.0
                };
                self.stop_color(color_stops, t, extend)
            }
            Brush::RadialGradient {
                c0,
                r0,
                c1,
                r1,
                color_stops,
                extend,
            } => {
                // Largest t whose circle passes through the point with a
                // radius of at least 0 (two-point conical gradient).
                let (cdx, cdy, dr) = (c1.x - c0.x, c1.y - c0.y, r1 - r0);
                let (pdx, pdy) = (x - c0.x, y - c0.y);
                let a = cdx * cdx + cdy * cdy - dr * dr;
                let b = pdx * cdx + pdy * cdy + r0 * dr;
                let c = pdx * pdx + pdy * pdy - r0 * r0;
                let t = if a.abs() < 1e-6 {
                    if b.abs() < 1e-6 {
                        return [0.0; 4];
                    }
                    c / (2.0 * b)
                } else {
                    let disc = b * b - a * c;
                    if disc < 0.0 {
                        return [0.0; 4];
                    }
                    let s = disc.sqrt();
                    let (t1, t2) = ((b + s) / a, (b - s) / a);
                    let (hi, lo) = if t1 > t2 { (t1, t2) } else { (t2, t1) };
                    if r0 + hi * dr >= 0.0 {
                        hi
                    } else if r0 + lo * dr >= 0.0 {
                        lo
                    } else {
                        return [0.0; 4];
                    }
                };
                self.stop_color(color_stops, t, extend)
            }
            Brush::SweepGradient {
                c0,
                start_angle,
                end_angle,
                color_stops,
                extend,
            } => {
                // Font space is y up, so counter-clockwise here is
                // clockwise on the y-down image, the direction skrifa
                // gives the angles in.
                let mut angle = (y - c0.y).atan2(x - c0.x).to_degrees();
                if angle < 0.0 {
                    angle += 360.0;
                }
                let sector = end_angle - start_angle;
                let t = if sector.abs() > 1e-6 {
                    (angle - start_angle) / sector
                } else {
                    0.0
                };
                self.stop_color(color_stops, t, extend)
            }
        }
    }
}

impl ColorPainter for RasterPainter<'_> {
    fn push_transform(&mut self, t: Transform) {
        let top = *self.transforms.last().expect("base transform");
        self.transforms.push(top.then(&t.into()));
    }
    fn pop_transform(&mut self) {
        self.transforms.pop();
    }
    fn push_clip_glyph(&mut self, gid: GlyphId) {
        let t = *self.transforms.last().expect("base transform");
        let m = self.mask(&glyph_path(self.font, gid, t));
        self.push_mask(m);
    }
    fn push_clip_box(&mut self, b: BoundingBox) {
        let t = *self.transforms.last().expect("base transform");
        let m = self.mask(&box_path(b, t));
        self.push_mask(m);
    }
    fn pop_clip(&mut self) {
        self.clips.pop();
    }
    fn fill(&mut self, brush: Brush<'_>) {
        let t = *self.transforms.last().expect("base transform");
        let Some(inv) = t.invert() else { return };
        // No clip pushed yet: the fill covers the whole image.
        let clip = self
            .clips
            .last()
            .cloned()
            .unwrap_or_else(|| vec![1.0; self.w * self.h]);
        let mut colors = Vec::with_capacity(self.w * self.h);
        for py in 0..self.h {
            for px in 0..self.w {
                let i = py * self.w + px;
                if clip[i] <= 0.0 {
                    colors.push([0.0; 4]);
                    continue;
                }
                let (ix, iy) = (px as f32 + 0.5 - self.ox, py as f32 + 0.5 - self.oy);
                let (bx, by) = inv.apply(ix, iy);
                colors.push(self.eval(&brush, bx, by));
            }
        }
        let layer = self.layers.last_mut().expect("base layer");
        for ((dst, c), cov) in layer.iter_mut().zip(colors).zip(clip) {
            let a = c[3] * cov;
            if a <= 0.0 {
                continue;
            }
            let src = [c[0] * a, c[1] * a, c[2] * a, a];
            for k in 0..4 {
                dst[k] = src[k] + dst[k] * (1.0 - a);
            }
        }
    }
    fn push_layer(&mut self, _mode: CompositeMode) {
        self.layers.push(vec![[0.0; 4]; self.w * self.h]);
    }
    fn pop_layer(&mut self) {
        if self.layers.len() < 2 {
            return;
        }
        let top = self.layers.pop().expect("checked");
        let below = self.layers.last_mut().expect("checked");
        for (dst, src) in below.iter_mut().zip(top) {
            let a = src[3];
            for k in 0..4 {
                dst[k] = src[k] + dst[k] * (1.0 - a);
            }
        }
    }
}

/// Paint `glyph` at `size` px through `pen` (the outline path's
/// transform). `None` when it paints nothing or can't be read.
pub(crate) fn render_color_glyph(
    font: &Font,
    glyph: &ColorGlyph<'_>,
    size: f32,
    pen: PenTransform,
) -> Option<GlyphImage> {
    let s = size / font.units_per_em;
    let base = Affine {
        xx: s,
        yx: 0.0,
        xy: s * pen.skew,
        yy: -s,
        dx: pen.dx,
        dy: 0.0,
    };
    let location = font.location();

    let mut bounds = BoundsPainter {
        font,
        transforms: vec![base],
        bounds: None,
    };
    glyph.paint(location, &mut bounds).ok()?;
    let (x0, y0, x1, y1) = bounds.bounds?;
    let (left, top) = (x0.floor() as i32, y0.floor() as i32);
    let (w, h) = (
        (x1.ceil() as i32 - left).max(1) as usize,
        (y1.ceil() as i32 - top).max(1) as usize,
    );

    let font_ref = font.font_ref();
    let palette: Vec<[f32; 4]> = font_ref
        .color_palettes()
        .get(0)
        .map(|p| {
            p.colors()
                .iter()
                .map(|c| {
                    [
                        c.red as f32 / 255.0,
                        c.green as f32 / 255.0,
                        c.blue as f32 / 255.0,
                        c.alpha as f32 / 255.0,
                    ]
                })
                .collect()
        })
        .unwrap_or_default();
    let mut painter = RasterPainter {
        font,
        palette,
        w,
        h,
        ox: -(left as f32),
        oy: -(top as f32),
        transforms: vec![base],
        clips: Vec::new(),
        layers: vec![vec![[0.0; 4]; w * h]],
    };
    glyph.paint(location, &mut painter).ok()?;
    let layer = painter.layers.into_iter().next().expect("base layer");
    let mut data = Vec::with_capacity(w * h * 4);
    for p in layer {
        let a = p[3].clamp(0.0, 1.0);
        let un = |c: f32| {
            if a > 0.0 {
                (c / a * 255.0).round().clamp(0.0, 255.0) as u8
            } else {
                0
            }
        };
        data.extend_from_slice(&[un(p[0]), un(p[1]), un(p[2]), (a * 255.0).round() as u8]);
    }
    Some(GlyphImage {
        left,
        top: -top,
        width: w as u32,
        height: h as u32,
        content: Content::Color,
        data,
    })
}
