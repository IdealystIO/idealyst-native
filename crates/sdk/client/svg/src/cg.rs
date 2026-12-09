//! The Core Graphics painter shared by the iOS and macOS leaves.
//!
//! [`CgPainter`] implements [`SvgPainter`] with Core Graphics C calls only:
//! `CGPath` for geometry, `CGContext` fill / stroke / clip, `CGGradient`,
//! transparency layers for group opacity, bitmap contexts for masks and
//! filter layers, ImageIO for embedded rasters. Nothing goes through UIKit
//! or AppKit, so the same code draws on both platforms, and every call
//! names the context it draws into. (`UIBezierPath` and `NSBezierPath` draw
//! into the toolkit's *current* context, so an offscreen pass had to be
//! made current first or its paint landed on the view; a `CGPath` drawn
//! with `CGContextAddPath` has no such trap.)
//!
//! Each leaf owns only its view: a `UIView` / `NSView` subclass whose draw
//! method fetches the context and calls [`paint_fitted`]. Both views are
//! flipped (y down, origin top-left), the coordinate system the walker's
//! paths are in.
//!
//! Colours, gradients and offscreen bitmaps are in sRGB, the space SVG
//! colours are defined in (and what web, Android and resvg draw in).
//!
//! The tests at the bottom paint into a `CGBitmapContext` and read pixels
//! back. They run on the macOS host (`cargo test -p svg --lib`) and on the
//! iOS simulator.

use crate::tree_walker::{map_point, render_tree, MaskKind, Rect as SvgRect, StrokeParams, SvgPainter};
use usvg::tiny_skia_path::{PathSegment, Point as SvgPoint};
use usvg::{Color as SvgColor, FillRule, LineCap, LineJoin, Transform};

use std::ffi::c_void;

/// `CGFloat` — `double` on every 64-bit Apple target this crate builds for.
pub(crate) type CGFloat = f64;

#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq)]
pub(crate) struct CGPoint {
    pub x: CGFloat,
    pub y: CGFloat,
}

#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq)]
pub(crate) struct CGSize {
    pub width: CGFloat,
    pub height: CGFloat,
}

#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq)]
pub(crate) struct CGRect {
    pub origin: CGPoint,
    pub size: CGSize,
}

impl CGRect {
    fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        CGRect {
            origin: CGPoint { x: x as CGFloat, y: y as CGFloat },
            size: CGSize { width: w as CGFloat, height: h as CGFloat },
        }
    }
}

/// Core Graphics's affine transform. Same six numbers as a usvg
/// `Transform`, renamed: sx→a, ky→b, kx→c, sy→d.
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub(crate) struct CGAffineTransform {
    a: CGFloat,
    b: CGFloat,
    c: CGFloat,
    d: CGFloat,
    tx: CGFloat,
    ty: CGFloat,
}

impl CGAffineTransform {
    fn from_usvg(t: Transform) -> Self {
        CGAffineTransform {
            a: t.sx as CGFloat,
            b: t.ky as CGFloat,
            c: t.kx as CGFloat,
            d: t.sy as CGFloat,
            tx: t.tx as CGFloat,
            ty: t.ty as CGFloat,
        }
    }

    /// The length the transform gives a unit vector on each axis — the
    /// pixel density an offscreen buffer needs to match this context.
    fn axis_scales(&self) -> (f32, f32) {
        (
            (self.a * self.a + self.b * self.b).sqrt() as f32,
            (self.c * self.c + self.d * self.d).sqrt() as f32,
        )
    }
}

/// An opaque `CGContextRef`.
pub(crate) type CGContextRef = *mut c_void;
type CGMutablePathRef = *mut c_void;
type CGGradientRef = *mut c_void;
type CGColorSpaceRef = *mut c_void;
type CGColorRef = *mut c_void;
type CGImageRef = *mut c_void;
type CFDataRef = *const c_void;
type CFStringRef = *const c_void;
type CGImageSourceRef = *mut c_void;

/// `kCGGradientDrawsBeforeStartLocation | kCGGradientDrawsAfterEndLocation`:
/// a gradient covers the whole clipped region, padding past its ends with
/// the end stops' colours (SVG's `spreadMethod="pad"`).
const CG_GRADIENT_DRAWS_EXTEND: u32 = 1 | 2;

/// `kCGImageAlphaPremultipliedLast` with the default (big-endian) byte
/// order: bytes R, G, B, A in memory — the layout `filter::process_layer`
/// reads.
pub(crate) const CG_BITMAP_INFO_RGBA8_BYTES: u32 = 1;

/// Longest side of a filter layer's bitmap, in pixels. A larger region
/// renders at a lower density (the blur is scaled to match), so one filter
/// can't allocate hundreds of megabytes.
const MAX_FILTER_LAYER_PX: f32 = 2048.0;

/// Longest side of a mask's bitmap, in pixels — the same bound for masks.
const MAX_MASK_LAYER_PX: f32 = 4096.0;

/// `CGPathDrawingMode`: `kCGPathFill`, `kCGPathEOFill`, `kCGPathStroke`.
const CG_PATH_FILL: i32 = 0;
const CG_PATH_EO_FILL: i32 = 1;
const CG_PATH_STROKE: i32 = 2;

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    static kCGColorSpaceSRGB: CFStringRef;
    fn CGColorSpaceCreateWithName(name: CFStringRef) -> CGColorSpaceRef;
    fn CGColorSpaceRelease(cs: CGColorSpaceRef);
    fn CGColorCreate(space: CGColorSpaceRef, components: *const CGFloat) -> CGColorRef;
    fn CGColorRelease(c: CGColorRef);

    fn CGPathCreateMutable() -> CGMutablePathRef;
    fn CGPathRelease(p: CGMutablePathRef);
    fn CGPathMoveToPoint(p: CGMutablePathRef, m: *const CGAffineTransform, x: CGFloat, y: CGFloat);
    fn CGPathAddLineToPoint(p: CGMutablePathRef, m: *const CGAffineTransform, x: CGFloat, y: CGFloat);
    fn CGPathAddQuadCurveToPoint(
        p: CGMutablePathRef,
        m: *const CGAffineTransform,
        cpx: CGFloat,
        cpy: CGFloat,
        x: CGFloat,
        y: CGFloat,
    );
    fn CGPathAddCurveToPoint(
        p: CGMutablePathRef,
        m: *const CGAffineTransform,
        cp1x: CGFloat,
        cp1y: CGFloat,
        cp2x: CGFloat,
        cp2y: CGFloat,
        x: CGFloat,
        y: CGFloat,
    );
    fn CGPathCloseSubpath(p: CGMutablePathRef);
    fn CGPathIsEmpty(p: CGMutablePathRef) -> bool;

    fn CGContextSaveGState(c: CGContextRef);
    fn CGContextRestoreGState(c: CGContextRef);
    fn CGContextConcatCTM(c: CGContextRef, transform: CGAffineTransform);
    fn CGContextScaleCTM(c: CGContextRef, sx: CGFloat, sy: CGFloat);
    fn CGContextTranslateCTM(c: CGContextRef, tx: CGFloat, ty: CGFloat);
    fn CGContextGetCTM(c: CGContextRef) -> CGAffineTransform;

    fn CGContextAddPath(c: CGContextRef, path: CGMutablePathRef);
    fn CGContextDrawPath(c: CGContextRef, mode: i32);
    fn CGContextClip(c: CGContextRef);
    fn CGContextEOClip(c: CGContextRef);
    fn CGContextSetFillColorWithColor(c: CGContextRef, color: CGColorRef);
    fn CGContextSetStrokeColorWithColor(c: CGContextRef, color: CGColorRef);
    fn CGContextSetLineWidth(c: CGContextRef, width: CGFloat);
    fn CGContextSetLineCap(c: CGContextRef, cap: i32);
    fn CGContextSetLineJoin(c: CGContextRef, join: i32);
    fn CGContextSetMiterLimit(c: CGContextRef, limit: CGFloat);
    fn CGContextSetLineDash(c: CGContextRef, phase: CGFloat, lengths: *const CGFloat, count: usize);

    fn CGContextDrawLinearGradient(
        c: CGContextRef,
        gradient: CGGradientRef,
        start_point: CGPoint,
        end_point: CGPoint,
        options: u32,
    );
    fn CGContextDrawRadialGradient(
        c: CGContextRef,
        gradient: CGGradientRef,
        start_center: CGPoint,
        start_radius: CGFloat,
        end_center: CGPoint,
        end_radius: CGFloat,
        options: u32,
    );
    fn CGGradientCreateWithColorComponents(
        space: CGColorSpaceRef,
        components: *const CGFloat,
        locations: *const CGFloat,
        count: usize,
    ) -> CGGradientRef;
    fn CGGradientRelease(g: CGGradientRef);

    fn CGContextBeginTransparencyLayer(c: CGContextRef, aux_info: *const c_void);
    fn CGContextEndTransparencyLayer(c: CGContextRef);
    fn CGContextSetAlpha(c: CGContextRef, alpha: CGFloat);

    pub(crate) fn CGBitmapContextCreate(
        data: *mut c_void,
        width: usize,
        height: usize,
        bits_per_component: usize,
        bytes_per_row: usize,
        space: CGColorSpaceRef,
        bitmap_info: u32,
    ) -> CGContextRef;
    fn CGBitmapContextCreateImage(c: CGContextRef) -> CGImageRef;
    fn CGBitmapContextGetData(c: CGContextRef) -> *mut c_void;
    fn CGBitmapContextGetBytesPerRow(c: CGContextRef) -> usize;
    pub(crate) fn CGContextRelease(c: CGContextRef);
    fn CGImageRelease(img: CGImageRef);
    fn CGContextClipToMask(c: CGContextRef, rect: CGRect, mask: CGImageRef);
    fn CGContextDrawImage(c: CGContextRef, rect: CGRect, image: CGImageRef);
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFDataCreate(allocator: *const c_void, bytes: *const u8, length: isize) -> CFDataRef;
    fn CFRelease(cf: *const c_void);
}

#[link(name = "ImageIO", kind = "framework")]
extern "C" {
    fn CGImageSourceCreateWithData(data: CFDataRef, options: *const c_void) -> CGImageSourceRef;
    fn CGImageSourceCreateImageAtIndex(
        src: CGImageSourceRef,
        index: usize,
        options: *const c_void,
    ) -> CGImageRef;
}

/// A new sRGB colour space. The caller releases it.
pub(crate) fn srgb() -> CGColorSpaceRef {
    unsafe { CGColorSpaceCreateWithName(kCGColorSpaceSRGB) }
}

// ============================================================================
// Fitting the document into the view
// ============================================================================

/// Where a document of `svg` size lands in a view of `bounds` size: one
/// scale on both axes, centred — `preserveAspectRatio="xMidYMid meet"`,
/// the SVG default and the `image()` `Contain` fit. Returns
/// `(scale, offset_x, offset_y)`.
pub(crate) fn aspect_fit(bounds: (f32, f32), svg: (f32, f32)) -> (f32, f32, f32) {
    let svg_w = svg.0.max(1e-6);
    let svg_h = svg.1.max(1e-6);
    let scale = (bounds.0 / svg_w).min(bounds.1 / svg_h).max(0.0);
    let offset_x = (bounds.0 - svg_w * scale) * 0.5;
    let offset_y = (bounds.1 - svg_h * scale) * 0.5;
    (scale, offset_x, offset_y)
}

/// Paint `tree` into `ctx` aspect-fit into a `bounds`-sized box at the
/// origin. `ctx` is y-down (a flipped view's context). The context's
/// graphics state is unchanged on return.
pub(crate) fn paint_fitted(ctx: CGContextRef, tree: &usvg::Tree, bounds: (f32, f32)) {
    let size = tree.size();
    let (scale, ox, oy) = aspect_fit(bounds, (size.width(), size.height()));
    unsafe {
        CGContextSaveGState(ctx);
        CGContextTranslateCTM(ctx, ox as CGFloat, oy as CGFloat);
        CGContextScaleCTM(ctx, scale as CGFloat, scale as CGFloat);
    }
    let mut painter = CgPainter { ctx };
    render_tree(&mut painter, tree);
    unsafe { CGContextRestoreGState(ctx) };
}

/// Parse markup the way every Core Graphics leaf does.
pub(crate) fn parse(markup: &str) -> Result<usvg::Tree, String> {
    usvg::Tree::from_str(markup, &usvg::Options::default()).map_err(|e| e.to_string())
}

// ============================================================================
// The painter
// ============================================================================

/// An owned `CGMutablePathRef`, released on drop.
pub(crate) struct CgPath(CGMutablePathRef);

impl Drop for CgPath {
    fn drop(&mut self) {
        unsafe { CGPathRelease(self.0) };
    }
}

impl CgPath {
    fn new() -> Self {
        CgPath(unsafe { CGPathCreateMutable() })
    }

    /// Append `segments`, each point mapped through `t`.
    fn append<I: Iterator<Item = PathSegment>>(&mut self, segments: I, t: Transform) {
        let p = self.0;
        let n = std::ptr::null();
        let f = |q: SvgPoint| {
            let q = map_point(t, q);
            (q.x as CGFloat, q.y as CGFloat)
        };
        for seg in segments {
            unsafe {
                match seg {
                    PathSegment::MoveTo(a) => {
                        let (x, y) = f(a);
                        CGPathMoveToPoint(p, n, x, y);
                    }
                    PathSegment::LineTo(a) => {
                        let (x, y) = f(a);
                        CGPathAddLineToPoint(p, n, x, y);
                    }
                    PathSegment::QuadTo(c, a) => {
                        let (cx, cy) = f(c);
                        let (x, y) = f(a);
                        CGPathAddQuadCurveToPoint(p, n, cx, cy, x, y);
                    }
                    PathSegment::CubicTo(c1, c2, a) => {
                        let (c1x, c1y) = f(c1);
                        let (c2x, c2y) = f(c2);
                        let (x, y) = f(a);
                        CGPathAddCurveToPoint(p, n, c1x, c1y, c2x, c2y, x, y);
                    }
                    PathSegment::Close => CGPathCloseSubpath(p),
                }
            }
        }
    }

    fn is_empty(&self) -> bool {
        unsafe { CGPathIsEmpty(self.0) }
    }
}

/// The Core Graphics [`SvgPainter`]: draws into `ctx`, which an offscreen
/// pass swaps for its bitmap context while it runs.
pub(crate) struct CgPainter {
    pub(crate) ctx: CGContextRef,
}

impl CgPainter {
    /// Set the fill (`stroke == false`) or stroke colour to `c` at `opacity`.
    fn set_color(&self, c: SvgColor, opacity: f32, stroke: bool) {
        let comps = [
            c.red as CGFloat / 255.0,
            c.green as CGFloat / 255.0,
            c.blue as CGFloat / 255.0,
            opacity.clamp(0.0, 1.0) as CGFloat,
        ];
        unsafe {
            let cs = srgb();
            let color = CGColorCreate(cs, comps.as_ptr());
            if stroke {
                CGContextSetStrokeColorWithColor(self.ctx, color);
            } else {
                CGContextSetFillColorWithColor(self.ctx, color);
            }
            CGColorRelease(color);
            CGColorSpaceRelease(cs);
        }
    }

    /// Clip the context to `path`. Pair with a save before and a restore
    /// after.
    fn clip_to(&self, path: &CgPath, rule: FillRule) {
        unsafe {
            CGContextAddPath(self.ctx, path.0);
            if rule == FillRule::EvenOdd {
                CGContextEOClip(self.ctx);
            } else {
                CGContextClip(self.ctx);
            }
        }
    }

    /// Run `f` with `ctx` as the drawing target, then switch back.
    fn draw_into<R>(&mut self, ctx: CGContextRef, f: impl FnOnce(&mut Self) -> R) -> R {
        let parent = std::mem::replace(&mut self.ctx, ctx);
        let result = f(self);
        self.ctx = parent;
        result
    }

    /// Fill `path` with `gradient` via `draw` (which issues the gradient
    /// call), clipped to the path.
    fn fill_gradient(
        &mut self,
        path: &CgPath,
        rule: FillRule,
        stops: &[usvg::Stop],
        opacity: f32,
        draw: impl FnOnce(CGContextRef, CGGradientRef),
    ) {
        if path.is_empty() {
            return;
        }
        unsafe { CGContextSaveGState(self.ctx) };
        self.clip_to(path, rule);
        let mut components: Vec<CGFloat> = Vec::with_capacity(stops.len() * 4);
        let mut locations: Vec<CGFloat> = Vec::with_capacity(stops.len());
        for s in stops {
            let c = s.color();
            components.push(c.red as CGFloat / 255.0);
            components.push(c.green as CGFloat / 255.0);
            components.push(c.blue as CGFloat / 255.0);
            components.push((s.opacity().get() * opacity).clamp(0.0, 1.0) as CGFloat);
            locations.push(s.offset().get() as CGFloat);
        }
        unsafe {
            let cs = srgb();
            let gradient = CGGradientCreateWithColorComponents(
                cs,
                components.as_ptr(),
                locations.as_ptr(),
                stops.len(),
            );
            if !gradient.is_null() {
                draw(self.ctx, gradient);
                CGGradientRelease(gradient);
            }
            CGColorSpaceRelease(cs);
            CGContextRestoreGState(self.ctx);
        }
    }

    /// `SvgPainter::draw_raster_layer`.
    fn raster_layer(
        &mut self,
        region: SvgRect,
        offset: (f32, f32),
        render: &mut dyn FnMut(&mut Self),
        process: &mut dyn FnMut(&mut crate::filter::RasterLayer<'_>),
    ) {
        // Pixel density: the current CTM's scale on each axis (the view's
        // aspect-fit scale times the screen's backing scale).
        let (mut scale_x, mut scale_y) = unsafe { CGContextGetCTM(self.ctx) }.axis_scales();
        let longest = (region.width * scale_x).max(region.height * scale_y);
        if longest > MAX_FILTER_LAYER_PX {
            let k = MAX_FILTER_LAYER_PX / longest;
            scale_x *= k;
            scale_y *= k;
        }
        let buf_w = (region.width * scale_x).ceil() as usize;
        let buf_h = (region.height * scale_y).ceil() as usize;
        if buf_w == 0 || buf_h == 0 {
            return;
        }
        let layer_ctx = unsafe {
            let cs = srgb();
            let c = CGBitmapContextCreate(
                std::ptr::null_mut(),
                buf_w,
                buf_h,
                8,
                buf_w * 4,
                cs,
                CG_BITMAP_INFO_RGBA8_BYTES,
            );
            CGColorSpaceRelease(cs);
            c
        };
        if layer_ctx.is_null() {
            return;
        }
        // Canvas space → bitmap pixels. No y-flip: the bitmap's rows come
        // out mirrored, and drawing it back through the flipped view CTM
        // below mirrors them again.
        unsafe {
            CGContextScaleCTM(layer_ctx, scale_x as CGFloat, scale_y as CGFloat);
            CGContextTranslateCTM(layer_ctx, -region.x as CGFloat, -region.y as CGFloat);
        }
        self.draw_into(layer_ctx, |painter| render(painter));

        let data = unsafe { CGBitmapContextGetData(layer_ctx) } as *mut u8;
        let stride = unsafe { CGBitmapContextGetBytesPerRow(layer_ctx) };
        if !data.is_null() {
            // SAFETY: the bitmap context owns `stride * buf_h` bytes at
            // `data` until it is released below, and nothing else draws
            // into it meanwhile.
            let pixels = unsafe { std::slice::from_raw_parts_mut(data, stride * buf_h) };
            process(&mut crate::filter::RasterLayer {
                pixels,
                width: buf_w,
                height: buf_h,
                stride,
                scale: (scale_x, scale_y),
            });
        }
        let image = unsafe { CGBitmapContextCreateImage(layer_ctx) };
        unsafe { CGContextRelease(layer_ctx) };
        if image.is_null() {
            return;
        }
        unsafe {
            CGContextDrawImage(
                self.ctx,
                CGRect::new(
                    region.x + offset.0,
                    region.y + offset.1,
                    buf_w as f32 / scale_x,
                    buf_h as f32 / scale_y,
                ),
                image,
            );
            CGImageRelease(image);
        }
    }
}

impl SvgPainter for CgPainter {
    type Path = CgPath;

    fn build_path<I: Iterator<Item = PathSegment>>(&mut self, segments: I) -> CgPath {
        let mut path = CgPath::new();
        path.append(segments, Transform::identity());
        path
    }

    fn extend_path<I: Iterator<Item = PathSegment>>(&mut self, dest: &mut CgPath, segments: I, t: Transform) {
        dest.append(segments, t);
    }

    fn fill_solid(&mut self, path: &CgPath, color: SvgColor, opacity: f32, rule: FillRule) {
        if path.is_empty() {
            return;
        }
        self.set_color(color, opacity, false);
        unsafe {
            CGContextAddPath(self.ctx, path.0);
            CGContextDrawPath(
                self.ctx,
                if rule == FillRule::EvenOdd { CG_PATH_EO_FILL } else { CG_PATH_FILL },
            );
        }
    }

    fn fill_linear_gradient(
        &mut self,
        path: &CgPath,
        gradient: &usvg::LinearGradient,
        opacity: f32,
        rule: FillRule,
    ) {
        // Gradient endpoints are in user space, through the gradient's own
        // transform.
        let t = gradient.transform();
        let start = map_point(t, SvgPoint { x: gradient.x1(), y: gradient.y1() });
        let end = map_point(t, SvgPoint { x: gradient.x2(), y: gradient.y2() });
        self.fill_gradient(path, rule, gradient.stops(), opacity, |ctx, g| unsafe {
            CGContextDrawLinearGradient(
                ctx,
                g,
                CGPoint { x: start.x as CGFloat, y: start.y as CGFloat },
                CGPoint { x: end.x as CGFloat, y: end.y as CGFloat },
                CG_GRADIENT_DRAWS_EXTEND,
            );
        });
    }

    fn fill_radial_gradient(
        &mut self,
        path: &CgPath,
        gradient: &usvg::RadialGradient,
        opacity: f32,
        rule: FillRule,
    ) {
        let t = gradient.transform();
        let focal = map_point(t, SvgPoint { x: gradient.fx(), y: gradient.fy() });
        let center = map_point(t, SvgPoint { x: gradient.cx(), y: gradient.cy() });
        // The radius takes the gradient transform's scale: the mean of the
        // two axis scales — exact without skew, close with it (gradients are
        // rarely skewed).
        let scale_avg =
            ((t.sx * t.sx + t.ky * t.ky).sqrt() + (t.kx * t.kx + t.sy * t.sy).sqrt()) * 0.5;
        let radius = gradient.r().get() * scale_avg;
        self.fill_gradient(path, rule, gradient.stops(), opacity, |ctx, g| unsafe {
            CGContextDrawRadialGradient(
                ctx,
                g,
                CGPoint { x: focal.x as CGFloat, y: focal.y as CGFloat },
                0.0,
                CGPoint { x: center.x as CGFloat, y: center.y as CGFloat },
                radius as CGFloat,
                CG_GRADIENT_DRAWS_EXTEND,
            );
        });
    }

    fn stroke_solid(&mut self, path: &CgPath, color: SvgColor, opacity: f32, params: StrokeParams) {
        if path.is_empty() {
            return;
        }
        // Line state is context state: save / restore keeps one stroke's
        // dash or cap off the next.
        unsafe {
            CGContextSaveGState(self.ctx);
            CGContextSetLineWidth(self.ctx, params.width as CGFloat);
            CGContextSetLineCap(self.ctx, cg_line_cap(params.linecap));
            CGContextSetLineJoin(self.ctx, cg_line_join(params.linejoin));
            CGContextSetMiterLimit(self.ctx, params.miter_limit as CGFloat);
            if let Some(dash) = params.dasharray {
                let pattern: Vec<CGFloat> = dash.iter().map(|v| *v as CGFloat).collect();
                CGContextSetLineDash(self.ctx, params.dashoffset as CGFloat, pattern.as_ptr(), pattern.len());
            }
        }
        self.set_color(color, opacity, true);
        unsafe {
            CGContextAddPath(self.ctx, path.0);
            CGContextDrawPath(self.ctx, CG_PATH_STROKE);
            CGContextRestoreGState(self.ctx);
        }
    }

    fn draw_image(&mut self, kind: &usvg::ImageKind, dst: SvgRect) {
        let bytes: &[u8] = match kind {
            usvg::ImageKind::JPEG(b) | usvg::ImageKind::PNG(b) | usvg::ImageKind::GIF(b) => b.as_slice(),
            // The walker draws nested SVG itself.
            usvg::ImageKind::SVG(_) => return,
        };
        // ImageIO decodes PNG, JPEG and GIF (and more). Malformed data
        // draws nothing.
        let image = unsafe {
            let data = CFDataCreate(std::ptr::null(), bytes.as_ptr(), bytes.len() as isize);
            if data.is_null() {
                return;
            }
            let source = CGImageSourceCreateWithData(data, std::ptr::null());
            CFRelease(data);
            if source.is_null() {
                return;
            }
            let image = CGImageSourceCreateImageAtIndex(source, 0, std::ptr::null());
            CFRelease(source);
            image
        };
        if image.is_null() {
            return;
        }
        // `CGContextDrawImage` draws an image upright in a y-up space. The
        // context is y-down, so flip around the destination rect first or
        // the picture lands upside down.
        unsafe {
            CGContextSaveGState(self.ctx);
            CGContextTranslateCTM(self.ctx, dst.x as CGFloat, (dst.y + dst.height) as CGFloat);
            CGContextScaleCTM(self.ctx, 1.0, -1.0);
            CGContextDrawImage(self.ctx, CGRect::new(0.0, 0.0, dst.width, dst.height), image);
            CGContextRestoreGState(self.ctx);
            CGImageRelease(image);
        }
    }

    fn with_transform<R>(&mut self, transform: Transform, f: impl FnOnce(&mut Self) -> R) -> R {
        unsafe {
            CGContextSaveGState(self.ctx);
            CGContextConcatCTM(self.ctx, CGAffineTransform::from_usvg(transform));
        }
        let result = f(self);
        unsafe { CGContextRestoreGState(self.ctx) };
        result
    }

    fn with_clip<R>(&mut self, clip: &CgPath, rule: FillRule, f: impl FnOnce(&mut Self) -> R) -> R {
        unsafe { CGContextSaveGState(self.ctx) };
        if clip.is_empty() {
            // An empty clip path clips everything away; `CGContextClip`
            // with no current path would leave the clip unchanged instead.
            unsafe {
                CGContextAddPath(self.ctx, CgPath::rect(0.0, 0.0, 0.0, 0.0).0);
                CGContextClip(self.ctx);
            }
        } else {
            self.clip_to(clip, rule);
        }
        let result = f(self);
        unsafe { CGContextRestoreGState(self.ctx) };
        result
    }

    fn with_opacity<R>(&mut self, alpha: f32, f: impl FnOnce(&mut Self) -> R) -> R {
        // Children draw at full strength into a transparency layer, which
        // composites once at `alpha`; per-child alpha would double up where
        // children overlap.
        unsafe {
            CGContextSaveGState(self.ctx);
            CGContextSetAlpha(self.ctx, alpha.clamp(0.0, 1.0) as CGFloat);
            CGContextBeginTransparencyLayer(self.ctx, std::ptr::null());
        }
        let result = f(self);
        unsafe {
            CGContextEndTransparencyLayer(self.ctx);
            CGContextRestoreGState(self.ctx);
        }
        result
    }

    fn with_mask<R>(
        &mut self,
        _kind: MaskKind,
        dst: SvgRect,
        render_mask: impl FnOnce(&mut Self),
        f: impl FnOnce(&mut Self) -> R,
    ) -> R {
        // The mask content renders into an offscreen bitmap at this
        // context's pixel density, covering `dst`; the snapshot then clips
        // the content through `CGContextClipToMask`. Quartz reads a colour
        // image's luminance as the mask, multiplied by its alpha — the
        // luminance mask SVG defaults to, and (on the transparent-black
        // offscreen) the alpha mask too.
        let (scale_x, scale_y) = unsafe { CGContextGetCTM(self.ctx) }.axis_scales();
        let buf_w = (dst.width * scale_x).ceil().clamp(1.0, MAX_MASK_LAYER_PX) as usize;
        let buf_h = (dst.height * scale_y).ceil().clamp(1.0, MAX_MASK_LAYER_PX) as usize;
        let mask_ctx = unsafe {
            let cs = srgb();
            let c = CGBitmapContextCreate(
                std::ptr::null_mut(),
                buf_w,
                buf_h,
                8,
                buf_w * 4,
                cs,
                CG_BITMAP_INFO_RGBA8_BYTES,
            );
            CGColorSpaceRelease(cs);
            c
        };
        if mask_ctx.is_null() {
            // Allocation failed: draw unmasked rather than drop the subtree.
            return f(self);
        }
        unsafe {
            CGContextScaleCTM(
                mask_ctx,
                (buf_w as f32 / dst.width.max(1e-6)) as CGFloat,
                (buf_h as f32 / dst.height.max(1e-6)) as CGFloat,
            );
            CGContextTranslateCTM(mask_ctx, -dst.x as CGFloat, -dst.y as CGFloat);
        }
        self.draw_into(mask_ctx, render_mask);
        let mask_image = unsafe { CGBitmapContextCreateImage(mask_ctx) };
        unsafe { CGContextRelease(mask_ctx) };
        if mask_image.is_null() {
            return f(self);
        }
        unsafe {
            CGContextSaveGState(self.ctx);
            CGContextClipToMask(self.ctx, CGRect::new(dst.x, dst.y, dst.width, dst.height), mask_image);
            CGImageRelease(mask_image);
        }
        let result = f(self);
        unsafe { CGContextRestoreGState(self.ctx) };
        result
    }

    fn draw_raster_layer(
        &mut self,
        region: SvgRect,
        offset: (f32, f32),
        render: &mut dyn FnMut(&mut Self),
        process: &mut dyn FnMut(&mut crate::filter::RasterLayer<'_>),
    ) {
        self.raster_layer(region, offset, render, process);
    }
}

impl CgPath {
    fn rect(x: f32, y: f32, w: f32, h: f32) -> Self {
        let mut p = CgPath::new();
        p.append(
            [
                PathSegment::MoveTo(SvgPoint { x, y }),
                PathSegment::LineTo(SvgPoint { x: x + w, y }),
                PathSegment::LineTo(SvgPoint { x: x + w, y: y + h }),
                PathSegment::LineTo(SvgPoint { x, y: y + h }),
                PathSegment::Close,
            ]
            .into_iter(),
            Transform::identity(),
        );
        p
    }
}

/// `CGLineCap` (`int32_t`).
fn cg_line_cap(c: LineCap) -> i32 {
    match c {
        LineCap::Butt => 0,
        LineCap::Round => 1,
        LineCap::Square => 2,
    }
}

/// `CGLineJoin` (`int32_t`). Core Graphics has no miter-clip join; a miter
/// clamped by the miter limit is the nearest.
fn cg_line_join(j: LineJoin) -> i32 {
    match j {
        LineJoin::Miter | LineJoin::MiterClip => 0,
        LineJoin::Round => 1,
        LineJoin::Bevel => 2,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: usize = 120;

    /// Paint `svg` aspect-fit into a `SIZE`² sRGB bitmap the way a view's
    /// draw method does — a y-down CTM, as a flipped view's context has — at
    /// `backing` pixels per point, and return RGBA bytes, row 0 at the top.
    fn paint_at(svg: &str, backing: usize) -> Vec<u8> {
        let tree = parse(svg).expect("parses");
        let px = SIZE * backing;
        let mut pixels = vec![0u8; px * px * 4];
        unsafe {
            let cs = srgb();
            let ctx = CGBitmapContextCreate(
                pixels.as_mut_ptr() as *mut c_void,
                px,
                px,
                8,
                px * 4,
                cs,
                CG_BITMAP_INFO_RGBA8_BYTES,
            );
            CGColorSpaceRelease(cs);
            assert!(!ctx.is_null());
            CGContextTranslateCTM(ctx, 0.0, px as CGFloat);
            CGContextScaleCTM(ctx, backing as CGFloat, -(backing as CGFloat));
            paint_fitted(ctx, &tree, (SIZE as f32, SIZE as f32));
            CGContextRelease(ctx);
        }
        pixels
    }

    fn paint(svg: &str) -> Vec<u8> {
        paint_at(svg, 1)
    }

    fn rgba(px: &[u8], x: usize, y: usize) -> [u8; 4] {
        let i = (y * SIZE + x) * 4;
        [px[i], px[i + 1], px[i + 2], px[i + 3]]
    }

    fn alpha(px: &[u8], x: usize, y: usize) -> u8 {
        rgba(px, x, y)[3]
    }

    fn doc(body: &str) -> String {
        format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="120" height="120">{body}</svg>"#)
    }

    #[test]
    fn aspect_fit_centres_a_wide_document() {
        // 200×100 into 100×100: scale ½, 25 px bands above and below.
        assert_eq!(aspect_fit((100.0, 100.0), (200.0, 100.0)), (0.5, 0.0, 25.0));
        // Zero-size bounds draw nothing rather than divide by zero.
        assert_eq!(aspect_fit((0.0, 0.0), (10.0, 10.0)).0, 0.0);
    }

    #[test]
    fn solid_fill_is_srgb_exact_and_y_down() {
        // The rect is in the top half; y-down means the top rows are red.
        let px = paint(&doc(r##"<rect width="120" height="60" fill="#ff0000"/>"##));
        assert_eq!(rgba(&px, 60, 30), [255, 0, 0, 255]);
        assert_eq!(alpha(&px, 60, 90), 0, "bottom half empty");
        let px = paint(&doc(r##"<rect width="120" height="120" fill="#336699"/>"##));
        assert_eq!(rgba(&px, 60, 60), [0x33, 0x66, 0x99, 255], "sRGB colours draw unchanged");
    }

    #[test]
    fn even_odd_fill_leaves_the_hole() {
        let px = paint(&doc(
            r##"<path fill-rule="evenodd" fill="#000" d="M10 10H110V110H10Z M40 40H80V80H40Z"/>"##,
        ));
        assert_eq!(alpha(&px, 20, 20), 255);
        assert_eq!(alpha(&px, 60, 60), 0, "the inner square is a hole");
    }

    #[test]
    fn linear_gradient_runs_left_to_right() {
        let px = paint(&doc(
            r##"<linearGradient id="g"><stop offset="0" stop-color="#f00"/><stop offset="1" stop-color="#00f"/></linearGradient>
            <rect width="120" height="120" fill="url(#g)"/>"##,
        ));
        let left = rgba(&px, 2, 60);
        let right = rgba(&px, 117, 60);
        assert!(left[0] > 240 && left[2] < 15, "left is red: {left:?}");
        assert!(right[2] > 240 && right[0] < 15, "right is blue: {right:?}");
    }

    #[test]
    fn radial_gradient_is_brightest_at_the_centre() {
        let px = paint(&doc(
            r##"<radialGradient id="g"><stop offset="0" stop-color="#fff"/><stop offset="1" stop-color="#000"/></radialGradient>
            <rect width="120" height="120" fill="url(#g)"/>"##,
        ));
        assert!(rgba(&px, 60, 60)[0] > 240);
        assert!(rgba(&px, 2, 60)[0] < 15, "pads past the radius with the end stop");
    }

    #[test]
    fn stroke_width_and_dashes() {
        let px = paint(&doc(
            r##"<line x1="0" y1="20" x2="120" y2="20" stroke="#000" stroke-width="10"/>
            <line x1="0" y1="80" x2="120" y2="80" stroke="#000" stroke-width="10" stroke-dasharray="20 20"/>"##,
        ));
        assert_eq!(alpha(&px, 60, 16), 255, "inside the 10-unit width");
        assert_eq!(alpha(&px, 60, 30), 0, "outside it");
        assert_eq!(alpha(&px, 10, 80), 255, "first dash");
        assert_eq!(alpha(&px, 30, 80), 0, "first gap");
        // The dash did not leak into a later stroke.
        assert_eq!(alpha(&px, 30, 20), 255);
    }

    #[test]
    fn group_opacity_composites_once() {
        // Two overlapping 50%-group children: the overlap is 50%, not 75%.
        let px = paint(&doc(
            r##"<g opacity="0.5"><rect width="80" height="120" fill="#000"/><rect x="40" width="80" height="120" fill="#000"/></g>"##,
        ));
        let a = alpha(&px, 60, 60) as i32;
        assert!((a - 128).abs() <= 2, "overlap alpha {a}");
    }

    #[test]
    fn clip_path_clips() {
        let px = paint(&doc(
            r##"<clipPath id="c"><circle cx="60" cy="60" r="30"/></clipPath>
            <rect width="120" height="120" fill="#000" clip-path="url(#c)"/>"##,
        ));
        assert_eq!(alpha(&px, 60, 60), 255);
        assert_eq!(alpha(&px, 5, 5), 0);
    }

    #[test]
    fn embedded_png_draws_upright() {
        // A 4×4 opaque red PNG stretched over the top half only.
        let png = "iVBORw0KGgoAAAANSUhEUgAAAAQAAAAECAYAAACp8Z5+AAAAEklEQVR4nGP4z8DwHxkzkC4AADxAH+HggXe0AAAAAElFTkSuQmCC";
        let px = paint(&doc(&format!(
            r##"<image width="120" height="60" preserveAspectRatio="none" href="data:image/png;base64,{png}"/>"##
        )));
        assert_eq!(rgba(&px, 60, 30), [255, 0, 0, 255], "top half is the image");
        assert_eq!(alpha(&px, 60, 90), 0, "bottom half empty (not flipped down)");
    }

    /// REGRESSION (LumiTask): the glow under a check mark drew nothing on
    /// iOS — the filter layer's offscreen got no paint, because the path
    /// drew into the toolkit's current context instead. (78, 66) sits 8
    /// units off the stroke's long leg (outside its 5-unit half-width) and
    /// inside the filter region, where only the glow reaches.
    #[test]
    fn regression_filter_glow_is_drawn() {
        let px = paint(crate::filter::CHECK_GLOW);
        assert!(alpha(&px, 52, 84) > 200, "the sharp stroke draws");
        assert!(alpha(&px, 78, 66) > 20, "the glow draws: alpha {}", alpha(&px, 78, 66));
        assert_eq!(alpha(&px, 2, 2), 0, "nothing far outside");
    }

    /// The shadow (dy = +8) lands below the square, not above it: the
    /// offscreen's rows come back the right way up.
    #[test]
    fn drop_shadow_points_down() {
        let px = paint(&doc(
            r##"<filter id="s" x="-50%" y="-50%" width="200%" height="200%">
                <feDropShadow dx="0" dy="8" stdDeviation="2" flood-color="#000"/>
            </filter>
            <rect x="40" y="40" width="40" height="40" fill="#ff0000" filter="url(#s)"/>"##,
        ));
        assert!(alpha(&px, 60, 85) > 100, "shadow below: {}", alpha(&px, 60, 85));
        assert_eq!(alpha(&px, 60, 35), 0, "nothing above");
    }

    /// A mask's offscreen gets its content: a white mask over the left half
    /// keeps the left half only, in the content's colour.
    #[test]
    fn mask_content_reaches_the_mask() {
        let px = paint(&doc(
            r##"<mask id="m"><rect width="60" height="120" fill="#fff"/></mask>
            <rect width="120" height="120" fill="#0000ff" mask="url(#m)"/>"##,
        ));
        let p = rgba(&px, 30, 60);
        assert!(p[0] < 20 && p[2] > 200 && p[3] > 200, "masked-in half is the blue content: {p:?}");
        assert_eq!(alpha(&px, 90, 60), 0, "masked-out half hidden");
    }

    /// At 2× backing scale the edge stays sharp: a filter layer and the
    /// vectors both render at device pixels, so a pixel just inside the
    /// rect edge is full and one just outside is empty.
    #[test]
    fn retina_backing_scale_stays_crisp() {
        let px = paint_at(&doc(r##"<rect x="30" y="30" width="60" height="60" fill="#000"/>"##), 2);
        let w = SIZE * 2;
        let a = |x: usize, y: usize| px[(y * w + x) * 4 + 3];
        assert_eq!(a(60, 120), 255, "device pixel 60 = point 30, inside");
        assert_eq!(a(59, 120), 0, "device pixel 59, outside");
    }
}
