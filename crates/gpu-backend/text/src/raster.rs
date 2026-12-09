//! Glyph images: outlines to coverage masks, color glyphs and bitmap
//! emoji to RGBA.
//!
//! The coverage rasterizer accumulates each edge's signed area into the
//! pixels it crosses and sums each row (the approach of font-rs). That
//! gives exact area coverage with no supersampling. Overlapping contours
//! of one winding (variable fonts keep them) sum past 1 and clamp, which
//! is the nonzero rule for every glyph shape fonts use.
//!
//! Outlines are drawn unhinted, as browsers on macOS draw them: hinting
//! moves stems to whole pixels and changes widths web never does.

use skrifa::bitmap::{BitmapData, BitmapFormat, BitmapStrikes, Origin};
use skrifa::instance::Size;
use skrifa::outline::{DrawSettings, OutlinePen};
use skrifa::raw::types::GlyphId;
use skrifa::MetadataProvider;

use crate::font::FontSystem;
use crate::layout::GlyphKey;

/// How a glyph image's bytes read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Content {
    /// One byte per pixel: coverage, drawn in the text's color.
    Mask,
    /// Four bytes per pixel: straight-alpha sRGB RGBA, drawn as is.
    Color,
}

/// A rasterized glyph.
#[derive(Clone, Debug)]
pub struct GlyphImage {
    /// Px from the pen position to the image's left edge.
    pub left: i32,
    /// Px from the baseline up to the image's top edge.
    pub top: i32,
    pub width: u32,
    pub height: u32,
    pub content: Content,
    pub data: Vec<u8>,
}

/// The slant of a synthesized italic: what browsers and FreeType use.
const SYNTHETIC_ITALIC_DEGREES: f32 = 14.0;

/// Rasterize the glyph `key` names. `None` for a face that can't be read;
/// an empty image (no ink, like a space) has zero width and height.
pub fn render_glyph(fs: &mut FontSystem, key: GlyphKey) -> Option<GlyphImage> {
    let font = fs.font_for_key(key.font)?;
    let font_ref = font.font_ref();
    let size = f32::from_bits(key.size_bits);
    let gid = GlyphId::new(key.glyph_id as u32);
    let skew = if key.synthetic_italic {
        SYNTHETIC_ITALIC_DEGREES.to_radians().tan()
    } else {
        0.0
    };
    let transform = PenTransform {
        scale: 1.0,
        dx: key.x_bin as f32 / 4.0,
        skew,
    };

    if let Some(color) = font_ref.color_glyphs().get(gid) {
        if let Some(image) = crate::color::render_color_glyph(&font, &color, size, transform) {
            return Some(image);
        }
    }
    if let Some(image) = render_bitmap(&font_ref, gid, size, transform.dx) {
        return Some(image);
    }
    let outline = font_ref.outline_glyphs().get(gid)?;
    let mut path = PathCollector::new(transform);
    outline
        .draw(
            DrawSettings::unhinted(Size::new(size), font.location()),
            &mut path,
        )
        .ok()?;
    Some(path.into_mask())
}

/// Maps outline coordinates (y up, px) to image space (y down) before
/// the image's own offset: scale, a slant for synthetic italic, and the
/// subpixel offset.
#[derive(Clone, Copy)]
pub(crate) struct PenTransform {
    pub scale: f32,
    pub dx: f32,
    pub skew: f32,
}

impl PenTransform {
    fn apply(&self, x: f32, y: f32) -> (f32, f32) {
        let (x, y) = (x * self.scale, y * self.scale);
        (x + y * self.skew + self.dx, -y)
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum PathEl {
    Move(f32, f32),
    Line(f32, f32),
    Quad(f32, f32, f32, f32),
    Cubic(f32, f32, f32, f32, f32, f32),
    Close,
}

/// An outline pen that records the path in image space.
pub(crate) struct PathCollector {
    t: PenTransform,
    pub els: Vec<PathEl>,
}

impl PathCollector {
    pub fn new(t: PenTransform) -> Self {
        Self { t, els: Vec::new() }
    }

    /// The bounding box of every point, control points included.
    pub fn bounds(&self) -> Option<(f32, f32, f32, f32)> {
        let mut b: Option<(f32, f32, f32, f32)> = None;
        let mut add = |x: f32, y: f32| {
            b = Some(match b {
                None => (x, y, x, y),
                Some((x0, y0, x1, y1)) => (x0.min(x), y0.min(y), x1.max(x), y1.max(y)),
            });
        };
        for el in &self.els {
            match *el {
                PathEl::Move(x, y) | PathEl::Line(x, y) => add(x, y),
                PathEl::Quad(a, b2, x, y) => {
                    add(a, b2);
                    add(x, y);
                }
                PathEl::Cubic(a, b2, c, d, x, y) => {
                    add(a, b2);
                    add(c, d);
                    add(x, y);
                }
                PathEl::Close => {}
            }
        }
        b
    }

    /// The coverage mask of the path, its image placed on whole pixels.
    pub fn into_mask(self) -> GlyphImage {
        let Some((x0, y0, x1, y1)) = self.bounds() else {
            return GlyphImage {
                left: 0,
                top: 0,
                width: 0,
                height: 0,
                content: Content::Mask,
                data: Vec::new(),
            };
        };
        let (left, top) = (x0.floor() as i32, y0.floor() as i32);
        let (w, h) = (
            (x1.ceil() as i32 - left).max(1) as usize,
            (y1.ceil() as i32 - top).max(1) as usize,
        );
        let mut r = Rasterizer::new(w, h);
        r.fill_path(&self.els, -(left as f32), -(top as f32));
        GlyphImage {
            left,
            top: -top,
            width: w as u32,
            height: h as u32,
            content: Content::Mask,
            data: r
                .coverage()
                .into_iter()
                .map(|c| (c * 255.0 + 0.5) as u8)
                .collect(),
        }
    }
}

impl OutlinePen for PathCollector {
    fn move_to(&mut self, x: f32, y: f32) {
        let (x, y) = self.t.apply(x, y);
        self.els.push(PathEl::Move(x, y));
    }
    fn line_to(&mut self, x: f32, y: f32) {
        let (x, y) = self.t.apply(x, y);
        self.els.push(PathEl::Line(x, y));
    }
    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        let (cx, cy) = self.t.apply(cx, cy);
        let (x, y) = self.t.apply(x, y);
        self.els.push(PathEl::Quad(cx, cy, x, y));
    }
    fn curve_to(&mut self, c0x: f32, c0y: f32, c1x: f32, c1y: f32, x: f32, y: f32) {
        let (c0x, c0y) = self.t.apply(c0x, c0y);
        let (c1x, c1y) = self.t.apply(c1x, c1y);
        let (x, y) = self.t.apply(x, y);
        self.els.push(PathEl::Cubic(c0x, c0y, c1x, c1y, x, y));
    }
    fn close(&mut self) {
        self.els.push(PathEl::Close);
    }
}

/// Signed-area coverage accumulation over a `w` x `h` image.
pub(crate) struct Rasterizer {
    w: usize,
    h: usize,
    /// One extra column per row: an edge's area spills one pixel right.
    acc: Vec<f32>,
}

/// Flattening tolerance, in squared px of control-polygon deviation.
const FLATTEN_TOLERANCE: f32 = 3.0;

impl Rasterizer {
    pub fn new(w: usize, h: usize) -> Self {
        Self {
            w,
            h,
            acc: vec![0.0; (w + 2) * h],
        }
    }

    /// Add `els`, offset by (`ox`, `oy`), to the accumulation. Every
    /// subpath closes back to its start.
    pub fn fill_path(&mut self, els: &[PathEl], ox: f32, oy: f32) {
        let (mut sx, mut sy, mut cx, mut cy) = (0.0, 0.0, 0.0, 0.0);
        let mut open = false;
        for el in els {
            match *el {
                PathEl::Move(x, y) => {
                    if open {
                        self.line(cx, cy, sx, sy);
                    }
                    (sx, sy, cx, cy) = (x + ox, y + oy, x + ox, y + oy);
                    open = true;
                }
                PathEl::Line(x, y) => {
                    self.line(cx, cy, x + ox, y + oy);
                    (cx, cy) = (x + ox, y + oy);
                }
                PathEl::Quad(qx, qy, x, y) => {
                    self.quad(cx, cy, qx + ox, qy + oy, x + ox, y + oy);
                    (cx, cy) = (x + ox, y + oy);
                }
                PathEl::Cubic(ax, ay, bx, by, x, y) => {
                    self.cubic(cx, cy, ax + ox, ay + oy, bx + ox, by + oy, x + ox, y + oy);
                    (cx, cy) = (x + ox, y + oy);
                }
                PathEl::Close => {
                    if open {
                        self.line(cx, cy, sx, sy);
                        (cx, cy) = (sx, sy);
                        open = false;
                    }
                }
            }
        }
        if open {
            self.line(cx, cy, sx, sy);
        }
    }

    fn quad(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, x2: f32, y2: f32) {
        let (dx, dy) = (x0 - 2.0 * x1 + x2, y0 - 2.0 * y1 + y2);
        let dd = dx * dx + dy * dy;
        let n = 1 + (FLATTEN_TOLERANCE * dd).sqrt().sqrt().floor() as usize;
        let (mut px, mut py) = (x0, y0);
        for i in 1..=n {
            let t = i as f32 / n as f32;
            let mt = 1.0 - t;
            let x = mt * mt * x0 + 2.0 * mt * t * x1 + t * t * x2;
            let y = mt * mt * y0 + 2.0 * mt * t * y1 + t * t * y2;
            self.line(px, py, x, y);
            (px, py) = (x, y);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn cubic(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, x2: f32, y2: f32, x3: f32, y3: f32) {
        let d1 = (x0 - 2.0 * x1 + x2).powi(2) + (y0 - 2.0 * y1 + y2).powi(2);
        let d2 = (x1 - 2.0 * x2 + x3).powi(2) + (y1 - 2.0 * y2 + y3).powi(2);
        let n = 1 + (FLATTEN_TOLERANCE * 2.0 * d1.max(d2)).sqrt().sqrt().floor() as usize;
        let (mut px, mut py) = (x0, y0);
        for i in 1..=n {
            let t = i as f32 / n as f32;
            let mt = 1.0 - t;
            let (a, b, c, d) = (mt * mt * mt, 3.0 * mt * mt * t, 3.0 * mt * t * t, t * t * t);
            let x = a * x0 + b * x1 + c * x2 + d * x3;
            let y = a * y0 + b * y1 + c * y2 + d * y3;
            self.line(px, py, x, y);
            (px, py) = (x, y);
        }
    }

    /// Accumulate the signed area one straight edge adds to each pixel.
    fn line(&mut self, x0: f32, y0: f32, x1: f32, y1: f32) {
        if (y0 - y1).abs() <= f32::EPSILON {
            return;
        }
        let (dir, (x0, y0), (x1, y1)) = if y0 < y1 {
            (1.0, (x0, y0), (x1, y1))
        } else {
            (-1.0, (x1, y1), (x0, y0))
        };
        let dxdy = (x1 - x0) / (y1 - y0);
        let stride = self.w + 2;
        let max_x = (self.w + 1) as f32;
        let mut x = x0;
        if y0 < 0.0 {
            x -= y0 * dxdy;
        }
        let y_start = y0.max(0.0) as usize;
        let y_end = (y1.ceil().max(0.0) as usize).min(self.h);
        for y in y_start..y_end {
            let row = y * stride;
            let dy = ((y + 1) as f32).min(y1) - (y as f32).max(y0);
            let xnext = x + dxdy * dy;
            let d = dy * dir;
            let (xa, xb) = if x < xnext { (x, xnext) } else { (xnext, x) };
            let (xa, xb) = (xa.clamp(0.0, max_x - 1.0), xb.clamp(0.0, max_x - 1.0));
            let xa_floor = xa.floor();
            let xa_i = xa_floor as usize;
            let xb_ceil = xb.ceil();
            let xb_i = xb_ceil as usize;
            if xb_i <= xa_i + 1 {
                // The edge stays within one pixel column on this row.
                let xm = 0.5 * (xa + xb) - xa_floor;
                self.acc[row + xa_i] += d - d * xm;
                self.acc[row + xa_i + 1] += d * xm;
            } else {
                let s = (xb - xa).recip();
                let xa_f = xa - xa_floor;
                let a0 = 0.5 * s * (1.0 - xa_f) * (1.0 - xa_f);
                let xb_f = xb - xb_ceil + 1.0;
                let am = 0.5 * s * xb_f * xb_f;
                self.acc[row + xa_i] += d * a0;
                if xb_i == xa_i + 2 {
                    self.acc[row + xa_i + 1] += d * (1.0 - a0 - am);
                } else {
                    let a1 = s * (1.5 - xa_f);
                    self.acc[row + xa_i + 1] += d * (a1 - a0);
                    for xi in xa_i + 2..xb_i - 1 {
                        self.acc[row + xi] += d * s;
                    }
                    let a2 = a1 + (xb_i - xa_i - 3) as f32 * s;
                    self.acc[row + xb_i - 1] += d * (1.0 - a2 - am);
                }
                self.acc[row + xb_i] += d * am;
            }
            x = xnext;
        }
    }

    /// Per-pixel coverage, 0 to 1, row-major `w` x `h`.
    pub fn coverage(&self) -> Vec<f32> {
        let stride = self.w + 2;
        let mut out = Vec::with_capacity(self.w * self.h);
        for y in 0..self.h {
            let mut sum = 0.0;
            for x in 0..self.w {
                sum += self.acc[y * stride + x];
                out.push(sum.abs().min(1.0));
            }
        }
        out
    }
}

/// An embedded bitmap (sbix, CBDT) for `gid`, scaled to `size` px.
fn render_bitmap(
    font: &skrifa::FontRef<'_>,
    gid: GlyphId,
    size: f32,
    dx: f32,
) -> Option<GlyphImage> {
    let strikes = BitmapStrikes::new(font);
    if strikes.format() == Some(BitmapFormat::Ebdt) {
        // Monochrome strikes are for one exact size; the outline draws
        // every other size better.
        return None;
    }
    let glyph = strikes.glyph_for_size(Size::new(size), gid)?;
    let (w, h, rgba) = match glyph.data {
        BitmapData::Png(bytes) => decode_png(bytes)?,
        BitmapData::Bgra(bytes) => {
            let (w, h) = (glyph.width, glyph.height);
            let mut rgba = Vec::with_capacity(bytes.len());
            for px in bytes.chunks_exact(4) {
                let a = px[3];
                let un = |c: u8| {
                    if a == 0 {
                        0
                    } else {
                        ((c as u32 * 255 + a as u32 / 2) / a as u32).min(255) as u8
                    }
                };
                rgba.extend_from_slice(&[un(px[2]), un(px[1]), un(px[0]), a]);
            }
            (w, h, rgba)
        }
        BitmapData::Mask(_) => return None,
    };
    let scale = size / glyph.ppem_y.max(1.0);
    let upem = {
        use skrifa::raw::TableProvider;
        font.head().ok()?.units_per_em().max(1) as f32
    };
    let (dw, dh) = (
        ((w as f32 * scale).round() as u32).max(1),
        ((h as f32 * scale).round() as u32).max(1),
    );
    let data = resample(&rgba, w, h, dw, dh);
    let (left, top) = match glyph.placement_origin {
        // sbix: the image's bottom-left sits at the glyph's left bearing and
        // bottom (font units) plus the strike's origin offset (strike px),
        // the placement Skia and CoreText use.
        Origin::BottomLeft => {
            let units = size / upem;
            let left = glyph.bearing_x * units + glyph.inner_bearing_x * scale + dx;
            let bottom = glyph.bearing_y * units + glyph.inner_bearing_y * scale;
            (left.round() as i32, bottom.round() as i32 + dh as i32)
        }
        // CBDT: bearings in strike px from the pen position, y up.
        Origin::TopLeft => (
            (glyph.inner_bearing_x * scale + dx).round() as i32,
            (glyph.inner_bearing_y * scale).round() as i32,
        ),
    };
    Some(GlyphImage {
        left,
        top,
        width: dw,
        height: dh,
        content: Content::Color,
        data,
    })
}

fn decode_png(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    let (w, h) = (info.width, info.height);
    let px = (w * h) as usize;
    let rgba = match info.color_type {
        png::ColorType::Rgba => buf[..px * 4].to_vec(),
        png::ColorType::Rgb => buf[..px * 3]
            .chunks_exact(3)
            .flat_map(|c| [c[0], c[1], c[2], 255])
            .collect(),
        png::ColorType::GrayscaleAlpha => buf[..px * 2]
            .chunks_exact(2)
            .flat_map(|c| [c[0], c[0], c[0], c[1]])
            .collect(),
        png::ColorType::Grayscale => buf[..px].iter().flat_map(|&g| [g, g, g, 255]).collect(),
        png::ColorType::Indexed => return None,
    };
    Some((w, h, rgba))
}

/// Resize straight-alpha RGBA by area averaging (box filter), weighting
/// color by alpha so transparent pixels don't darken edges.
fn resample(src: &[u8], sw: u32, sh: u32, dw: u32, dh: u32) -> Vec<u8> {
    let (sx, sy) = (sw as f32 / dw as f32, sh as f32 / dh as f32);
    let mut out = Vec::with_capacity((dw * dh * 4) as usize);
    for y in 0..dh {
        let (fy0, fy1) = (y as f32 * sy, (y + 1) as f32 * sy);
        for x in 0..dw {
            let (fx0, fx1) = (x as f32 * sx, (x + 1) as f32 * sx);
            let mut acc = [0.0f32; 4];
            let mut area = 0.0;
            let mut iy = fy0.floor() as u32;
            while (iy as f32) < fy1 && iy < sh {
                let wy = ((iy + 1) as f32).min(fy1) - (iy as f32).max(fy0);
                let mut ix = fx0.floor() as u32;
                while (ix as f32) < fx1 && ix < sw {
                    let wx = ((ix + 1) as f32).min(fx1) - (ix as f32).max(fx0);
                    let wgt = wx * wy;
                    let p = &src[((iy * sw + ix) * 4) as usize..][..4];
                    let a = p[3] as f32 / 255.0;
                    acc[0] += p[0] as f32 * a * wgt;
                    acc[1] += p[1] as f32 * a * wgt;
                    acc[2] += p[2] as f32 * a * wgt;
                    acc[3] += a * wgt;
                    area += wgt;
                    ix += 1;
                }
                iy += 1;
            }
            let a = if area > 0.0 { acc[3] / area } else { 0.0 };
            let un = |c: f32| {
                if acc[3] > 0.0 {
                    (c / acc[3]).round().clamp(0.0, 255.0) as u8
                } else {
                    0
                }
            };
            out.extend_from_slice(&[
                un(acc[0]),
                un(acc[1]),
                un(acc[2]),
                (a * 255.0).round() as u8,
            ]);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A unit square covering pixel (1,1) of a 4x4 image fills exactly it.
    #[test]
    fn square_covers_its_pixel_exactly() {
        let mut r = Rasterizer::new(4, 4);
        let sq = [
            PathEl::Move(1.0, 1.0),
            PathEl::Line(2.0, 1.0),
            PathEl::Line(2.0, 2.0),
            PathEl::Line(1.0, 2.0),
            PathEl::Close,
        ];
        r.fill_path(&sq, 0.0, 0.0);
        let c = r.coverage();
        for (i, v) in c.iter().enumerate() {
            let want = if i == 5 { 1.0 } else { 0.0 };
            assert!((v - want).abs() < 1e-5, "pixel {i}: {v}");
        }
    }

    /// Half a pixel's area: a square offset by half a pixel splits its
    /// coverage over two columns.
    #[test]
    fn half_pixel_offset_splits_coverage() {
        let mut r = Rasterizer::new(4, 2);
        let sq = [
            PathEl::Move(1.5, 0.0),
            PathEl::Line(2.5, 0.0),
            PathEl::Line(2.5, 1.0),
            PathEl::Line(1.5, 1.0),
            PathEl::Close,
        ];
        r.fill_path(&sq, 0.0, 0.0);
        let c = r.coverage();
        assert!(
            (c[1] - 0.5).abs() < 1e-5 && (c[2] - 0.5).abs() < 1e-5,
            "{c:?}"
        );
    }

    /// A diagonal edge covers half of each pixel it halves.
    #[test]
    fn triangle_area_matches() {
        let mut r = Rasterizer::new(2, 2);
        let tri = [
            PathEl::Move(0.0, 0.0),
            PathEl::Line(2.0, 2.0),
            PathEl::Line(0.0, 2.0),
            PathEl::Close,
        ];
        r.fill_path(&tri, 0.0, 0.0);
        let total: f32 = r.coverage().iter().sum();
        assert!((total - 2.0).abs() < 1e-4, "area {total}");
    }
}
