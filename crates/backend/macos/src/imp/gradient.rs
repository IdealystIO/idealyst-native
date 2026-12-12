//! Gradient backgrounds for the macOS backend.
//!
//! Same shape as `backend_ios_core::style::install_gradient`
//! — install a `CAGradientLayer` as the view's lowest sublayer
//! and let Core Animation render it on every paint. Layer-level
//! code is identical across UIKit and AppKit; only the
//! `Color → CGColor` adapter (UIColor vs NSColor) differs.
//!
//! Layout-pass sync (`sync_gradient_sublayer`) is required because
//! CALayer's `autoresizingMask` doesn't drive automatic sublayer
//! resizing on iOS in practice, and the same constraint applies on macOS — we drive the
//! resize explicitly during the frame-apply walk.

use runtime_shared::gradient::GradientStops;
use runtime_shared::Gradient;
use objc2::msg_send;
use objc2::rc::Retained;
use objc2_app_kit::NSView;
use objc2_foundation::{CGFloat, CGPoint, CGRect, NSObject, NSString};

use crate::imp::CGColorRef;

/// Per-view gradient state. Held in `MacosBackend::gradient_states`
/// keyed by view pointer; lets `AnimProp::GradientStopColor(idx)`
/// rewrite a single stop without rebuilding the sublayer.
pub(crate) struct GradientState {
    /// Retained handle to the `CAGradientLayer` sublayer.
    pub(crate) layer: Retained<NSObject>,
    /// The authored stops (sorted by offset; what
    /// `GradientStopColor(idx)` indexes) and the CSS-premultiplied
    /// rewrite the layer paints. CAGradientLayer mixes straight alpha,
    /// so it is handed the rewrite (see `runtime_shared::gradient`).
    pub(crate) stops: GradientStops,
}

/// Install (or refresh) a `CAGradientLayer` sublayer on `view` that
/// fills its bounds with `gradient`. Removes any previous
/// `idealyst_gradient` sublayer so re-applies don't stack layers.
///
/// Returns the new [`GradientState`] (sublayer + per-stop sRGB
/// cache) so the caller can stash it for animated-stop writes.
/// Returns `None` if the view's backing layer is unavailable or is
/// a `CAMetalLayer` (Graphics-primitive views — we don't paint
/// gradients onto a render surface).
pub(crate) fn install_gradient(view: &NSView, gradient: &Gradient) -> Option<GradientState> {
    // Ensure the view is layer-backed. AppKit defers layer creation
    // until `setWantsLayer:true`; without this, `view.layer` returns
    // nil and the gradient can't be inserted.
    let _: () = unsafe { msg_send![view, setWantsLayer: true] };
    let layer: Retained<NSObject> = unsafe { objc2::msg_send_id![view, layer] };

    // Don't paint a gradient on a Metal-backed view; the GPU layer
    // owns its own content and our sublayer would be hidden / fight
    // with frame swapping.
    let is_metal: bool = unsafe {
        msg_send![&layer, isKindOfClass: objc2::class!(CAMetalLayer)]
    };
    if is_metal {
        return None;
    }

    // Remove any previously installed `idealyst_gradient` sublayer.
    remove_existing(&layer);

    let state = new_gradient_layer(gradient);
    let gradient_layer = &state.layer;


    // Initial frame matches view bounds; the layout pass keeps it
    // in sync via `sync_gradient_sublayer`.
    let bounds: CGRect = unsafe { msg_send![view, bounds] };
    let _: () = unsafe { msg_send![gradient_layer, setFrame: bounds] };
    let _: () = unsafe { msg_send![gradient_layer, setNeedsDisplayOnBoundsChange: true] };

    // Insert at index 0 — beneath any author-managed sublayers but
    // above the layer's solid `backgroundColor` fill (so a solid
    // background set by `apply_style_to_view` shows through where
    // the gradient is fully transparent).
    // A sublayer takes no shape from its parent without a mask, and web's gradient is
    // the rounded box's own background.
    let radius: CGFloat = unsafe { msg_send![&layer, cornerRadius] };
    let _: () = unsafe { msg_send![gradient_layer, setCornerRadius: radius] };
    let _: () = unsafe {
        msg_send![&layer, insertSublayer: &**gradient_layer, atIndex: 0u32]
    };

    Some(state)
}

/// A detached `CAGradientLayer` painting `gradient`, named
/// `idealyst_gradient`, with no frame yet. Split from
/// [`install_gradient`] so the stop/geometry setup can be rendered
/// offscreen in tests without a view or a window.
fn new_gradient_layer(gradient: &Gradient) -> GradientState {
    // Sort stops by ascending offset.
    let mut stops = gradient.stops.clone();
    stops.sort_by(|a, b| {
        a.offset.partial_cmp(&b.offset).unwrap_or(std::cmp::Ordering::Equal)
    });

    // Snapshot the resolved sRGB stops so animated-stop writes can
    // mutate one entry and re-apply without re-parsing colors.
    let stops = GradientStops::new(
        stops.iter().map(|s| (s.offset.clamp(0.0, 1.0), color_to_srgb(&s.color.resolve()))).collect(),
    );

    let gradient_class = objc2::class!(CAGradientLayer);
    let gradient_layer: Retained<NSObject> =
        unsafe { objc2::msg_send_id![gradient_class, layer] };

    write_stops(&gradient_layer, &stops);

    // Linear vs. radial setup. Same math the iOS backend uses; see
    // `backend_ios_core::style::build_gradient_layer` for the
    // derivation of the start/end-point formulas (CSS angle →
    // unit-square coords; `radius * 0.5` for ClosestSide,
    // `radius * 1/√2` for FarthestCorner).
    match gradient.kind {
        runtime_shared::GradientKind::Linear { angle_deg } => {
            let theta_rad = (angle_deg as f64).to_radians();
            let dx = theta_rad.sin();
            let dy = -theta_rad.cos();
            let start = CGPoint {
                x: 0.5 - dx * 0.5,
                y: 0.5 - dy * 0.5,
            };
            let end = CGPoint {
                x: 0.5 + dx * 0.5,
                y: 0.5 + dy * 0.5,
            };
            let axial = NSString::from_str("axial");
            let _: () = unsafe { msg_send![&gradient_layer, setType: &*axial] };
            let _: () = unsafe { msg_send![&gradient_layer, setStartPoint: start] };
            let _: () = unsafe { msg_send![&gradient_layer, setEndPoint: end] };
        }
        runtime_shared::GradientKind::Radial {
            center,
            radius,
            extent,
        } => {
            let radial = NSString::from_str("radial");
            let _: () = unsafe { msg_send![&gradient_layer, setType: &*radial] };
            let start = CGPoint {
                x: center.0 as f64,
                y: center.1 as f64,
            };
            let axis_offset = match extent {
                runtime_shared::RadialExtent::ClosestSide => radius * 0.5,
                runtime_shared::RadialExtent::FarthestCorner => {
                    radius * std::f32::consts::FRAC_1_SQRT_2
                }
            };
            let end = CGPoint {
                x: (center.0 + axis_offset) as f64,
                y: (center.1 + axis_offset) as f64,
            };
            let _: () = unsafe { msg_send![&gradient_layer, setStartPoint: start] };
            let _: () = unsafe { msg_send![&gradient_layer, setEndPoint: end] };
        }
    }

    // Tag so the layout pass can find this sublayer for resize.
    let marker = NSString::from_str("idealyst_gradient");
    let _: () = unsafe { msg_send![&gradient_layer, setName: &*marker] };

    GradientState {
        layer: gradient_layer,
        stops,
    }
}

/// Per-frame writer for `AnimProp::GradientStopColor(idx)`. Updates
/// authored stop `idx` and re-applies colors and locations on the cached
/// gradient layer — no sublayer walk, no rebuild. (Locations too: the
/// CSS rewrite can change how many stops the layer paints.) No-op if
/// `idx` is out of range (which can happen mid-build when an author
/// animates a stop that doesn't exist).
pub(crate) fn set_animated_gradient_stop(
    state: &mut GradientState,
    idx: usize,
    value: [f32; 4],
) {
    if state.stops.set_color(idx, value) {
        write_stops(&state.layer, &state.stops);
    }
}

fn color_to_srgb(color: &runtime_shared::Color) -> [f32; 4] {
    runtime_shared::color::parse_or(&color.0, runtime_shared::color::Rgba::BLACK).to_srgb_f32()
}

/// Write the painted (CSS-rewritten) stops onto the layer.
fn write_stops(layer: &NSObject, stops: &GradientStops) {
    write_painted(layer, stops.painted());
}

/// Set the layer's `colors` (NSArray of CGColorRef) and `locations`
/// (NSArray of NSNumber) to exactly `painted`.
fn write_painted(layer: &NSObject, painted: &[runtime_shared::gradient::SrgbStop]) {
    unsafe {
        let arr: Retained<NSObject> =
            objc2::msg_send_id![objc2::class!(NSMutableArray), array];
        for &(_, c) in painted {
            let ns_color = objc2_app_kit::NSColor::colorWithSRGBRed_green_blue_alpha(
                c[0] as f64,
                c[1] as f64,
                c[2] as f64,
                c[3] as f64,
            );
            let cg: CGColorRef = msg_send![&ns_color, CGColor];
            let id_ptr = cg.0 as *mut NSObject;
            let _: () = msg_send![&arr, addObject: id_ptr];
        }
        let _: () = msg_send![layer, setColors: &*arr];

        let locations: Retained<NSObject> =
            objc2::msg_send_id![objc2::class!(NSMutableArray), array];
        for &(offset, _) in painted {
            let n: Retained<NSObject> =
                objc2::msg_send_id![objc2::class!(NSNumber), numberWithDouble: offset as f64];
            let _: () = msg_send![&locations, addObject: &*n];
        }
        let _: () = msg_send![layer, setLocations: &*locations];
    }
}

/// Resize any installed `idealyst_gradient` sublayer to match the
/// view's current bounds. Called from the layout pass after Taffy
/// has computed and applied frames — CALayer's autoresizingMask
/// doesn't drive automatic sublayer resizing in practice, so we
/// mirror the resize here.
pub(crate) fn sync_gradient_sublayer(view: &NSView) {
    // NSView is layer-optional on AppKit (unlike UIView, which is
    // layer-mandatory). `[view layer]` returns nil unless something
    // earlier set `wantsLayer=true` — and views without a layer can't
    // own an `idealyst_gradient` sublayer in the first place, so the
    // sync is a no-op for them. Use raw `msg_send!` + null-check
    // instead of `msg_send_id!` (which asserts non-nil and panics
    // when this function runs against an unstyled NSView in the
    // layout pass).
    let layer_ptr: *mut NSObject = unsafe { msg_send![view, layer] };
    if layer_ptr.is_null() {
        return;
    }
    let sublayers_ptr: *mut NSObject = unsafe { msg_send![layer_ptr, sublayers] };
    if sublayers_ptr.is_null() {
        return;
    }
    let count: usize = unsafe { msg_send![sublayers_ptr, count] };
    if count == 0 {
        return;
    }
    for i in 0..count {
        let sub_ptr: *mut NSObject = unsafe { msg_send![sublayers_ptr, objectAtIndex: i] };
        if sub_ptr.is_null() {
            continue;
        }
        let name_ptr: *mut NSString = unsafe { msg_send![sub_ptr, name] };
        if name_ptr.is_null() {
            continue;
        }
        let name_ref = unsafe { &*name_ptr };
        if name_ref.to_string() == "idealyst_gradient" {
            let bounds: CGRect = unsafe { msg_send![view, bounds] };
            let _: () = unsafe { msg_send![sub_ptr, setFrame: bounds] };
        }
    }
}

/// Remove the gradient a style has dropped.
pub(crate) fn remove_gradient(view: &NSView) {
    let layer: *mut NSObject = unsafe { msg_send![view, layer] };
    if !layer.is_null() {
        remove_existing(unsafe { &*layer });
    }
}

fn remove_existing(layer: &NSObject) {
    // Two-phase (see `backend_apple_core::sublayers`): `sublayers` is a live
    // array, so removing inside an index walk aborts on a re-apply.
    backend_apple_core::sublayers::remove_named_sublayers(layer, "idealyst_gradient");
}

// ---------------------------------------------------------------------------
// Snapshot rasterization
// ---------------------------------------------------------------------------

/// The gradient parameter at layer-unit point `p` (the space a
/// `CAGradientLayer`'s `startPoint` / `endPoint` live in), the way the
/// compositor reads them: an axial gradient
/// projects onto start → end in unit space (so on a non-square layer its
/// isolines are not perpendicular to the axis in points); a radial one
/// measures the ellipse whose centre is `start` and whose radii are
/// `end - start` per axis. Clamped to `[0, 1]`: both pad with their end
/// colours.
fn gradient_t(radial: bool, start: CGPoint, end: CGPoint, p: (f64, f64)) -> f32 {
    let t = if radial {
        let rx = (end.x - start.x).abs();
        let ry = (end.y - start.y).abs();
        if rx <= 0.0 || ry <= 0.0 {
            return 1.0;
        }
        let dx = (p.0 - start.x) / rx;
        let dy = (p.1 - start.y) / ry;
        (dx * dx + dy * dy).sqrt()
    } else {
        let (ax, ay) = (end.x - start.x, end.y - start.y);
        let len2 = ax * ax + ay * ay;
        if len2 <= 0.0 {
            return 0.0;
        }
        ((p.0 - start.x) * ax + (p.1 - start.y) * ay) / len2
    };
    t.clamp(0.0, 1.0) as f32
}

/// Premultiplied sRGB RGBA8 pixels, first row first, of a gradient layer
/// `px` pixels big: the CSS colour at each pixel centre. Image row 0 is unit
/// y 0: Core Animation lays a layer's `contents` out in the same space as
/// its gradient, whichever way the layer is flipped (checked against the
/// compositor under a flipped and an unflipped parent).
fn rasterize_css(
    stops: &[runtime_shared::gradient::SrgbStop],
    radial: bool,
    start: CGPoint,
    end: CGPoint,
    px: (usize, usize),
) -> Vec<u8> {
    let (pw, ph) = px;
    let mut out = vec![0u8; pw * ph * 4];
    for row in 0..ph {
        let uy = (row as f64 + 0.5) / ph as f64;
        for col in 0..pw {
            let ux = (col as f64 + 0.5) / pw as f64;
            let t = gradient_t(radial, start, end, (ux, uy));
            let c = runtime_shared::gradient::css_color_at(stops, t);
            let i = (row * pw + col) * 4;
            for k in 0..3 {
                out[i + k] = (c[k] * c[3] * 255.0).round().clamp(0.0, 255.0) as u8;
            }
            out[i + 3] = (c[3] * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    }
    out
}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    static kCGColorSpaceSRGB: *const std::ffi::c_void;
    fn CGColorSpaceCreateWithName(name: *const std::ffi::c_void) -> *mut std::ffi::c_void;
    fn CGColorSpaceRelease(cs: *mut std::ffi::c_void);
    fn CGColorCreateCopyByMatchingToColorSpace(
        space: *mut std::ffi::c_void,
        intent: i32,
        color: *const std::ffi::c_void,
        options: *const std::ffi::c_void,
    ) -> *const std::ffi::c_void;
    fn CGColorGetNumberOfComponents(color: *const std::ffi::c_void) -> usize;
    fn CGColorGetComponents(color: *const std::ffi::c_void) -> *const CGFloat;
    fn CGColorRelease(color: *const std::ffi::c_void);
}

use super::screenshot::{CGBitmapContextCreate, CGBitmapContextCreateImage, CGContextRelease, CGImageRelease};

/// The stops `layer` paints, read back from its `colors` and `locations`
/// as sRGB. Locations default to an even spread, as Core Animation's do.
fn painted_stops_of(layer: &NSObject) -> Vec<runtime_shared::gradient::SrgbStop> {
    unsafe {
        let colors: *mut NSObject = msg_send![layer, colors];
        if colors.is_null() {
            return Vec::new();
        }
        let n: usize = msg_send![colors, count];
        let locations: *mut NSObject = msg_send![layer, locations];
        let srgb = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
        let stops = (0..n)
            .map(|i| {
                let cg: *mut NSObject = msg_send![colors, objectAtIndex: i];
                let m = CGColorCreateCopyByMatchingToColorSpace(srgb, 0, cg.cast(), std::ptr::null());
                let mut c = [0.0f32, 0.0, 0.0, 1.0];
                if !m.is_null() {
                    let comps = std::slice::from_raw_parts(CGColorGetComponents(m), CGColorGetNumberOfComponents(m));
                    if comps.len() >= 4 {
                        c = [comps[0] as f32, comps[1] as f32, comps[2] as f32, comps[3] as f32];
                    }
                    CGColorRelease(m);
                }
                let offset = if locations.is_null() {
                    if n > 1 { i as f32 / (n - 1) as f32 } else { 0.0 }
                } else {
                    let num: *mut NSObject = msg_send![locations, objectAtIndex: i];
                    let v: f64 = msg_send![num, doubleValue];
                    v as f32
                };
                (offset, c)
            })
            .collect();
        CGColorSpaceRelease(srgb);
        stops
    }
}

/// Every `idealyst_gradient` layer in the trees under `roots`.
fn gradient_layers(roots: &[&NSObject]) -> Vec<Retained<NSObject>> {
    fn walk(layer: &NSObject, out: &mut Vec<Retained<NSObject>>) {
        unsafe {
            let name: *mut NSString = msg_send![layer, name];
            if !name.is_null() && (*name).to_string() == "idealyst_gradient" {
                if let Some(l) = Retained::retain(layer as *const NSObject as *mut NSObject) {
                    out.push(l);
                }
            }
            let subs: *mut NSObject = msg_send![layer, sublayers];
            if subs.is_null() {
                return;
            }
            let n: usize = msg_send![subs, count];
            for i in 0..n {
                let sub: *mut NSObject = msg_send![subs, objectAtIndex: i];
                if !sub.is_null() {
                    walk(&*sub, out);
                }
            }
        }
    }
    let mut out = Vec::new();
    for r in roots {
        walk(r, &mut out);
    }
    out
}

/// What a swapped gradient layer had, to put back.
struct SavedGradient {
    layer: Retained<NSObject>,
    colors: Option<Retained<NSObject>>,
    contents: Option<Retained<NSObject>>,
    contents_scale: CGFloat,
    masks: bool,
}

/// Run `f` (a `renderInContext:` capture) with each gradient layer under
/// `roots` painting a CSS-exact image of itself instead of its gradient,
/// then restore every layer.
///
/// `renderInContext:` draws a `CAGradientLayer` unlike the compositor: an
/// opaque white → black ramp comes out 144 at the middle where the screen
/// (and CSS) show 126, and `#ff0000` comes out `[255, 38, 0]` (#3009). The
/// image is the layer's own painted stops through the CSS arithmetic at
/// `scale` pixels per point, so the shot shows what the screen does. The
/// layer's `colors` go to nil for the duration so only the image draws, and
/// `masksToBounds` goes on so the image follows the layer's `cornerRadius`
/// as the gradient did. Implicit animations are off and everything is put
/// back inside the same main-thread call, so the screen never sees it.
pub(crate) fn with_gradients_as_css_images<R>(roots: &[&NSObject], scale: f64, f: impl FnOnce() -> R) -> R {
    let layers = gradient_layers(roots);
    if layers.is_empty() {
        return f();
    }
    let _quiet = backend_apple_core::implicit_animations::NoImplicitAnimations::begin();
    let mut saved = Vec::with_capacity(layers.len());
    for layer in layers {
        let bounds: CGRect = unsafe { msg_send![&layer, bounds] };
        let (w, h) = (bounds.size.width, bounds.size.height);
        let (pw, ph) = ((w * scale).round() as usize, (h * scale).round() as usize);
        if pw == 0 || ph == 0 {
            continue;
        }
        let stops = painted_stops_of(&layer);
        if stops.is_empty() {
            continue;
        }
        let type_name: Retained<NSString> = unsafe { objc2::msg_send_id![&layer, type] };
        let radial = type_name.to_string() == "radial";
        let start: CGPoint = unsafe { msg_send![&layer, startPoint] };
        let end: CGPoint = unsafe { msg_send![&layer, endPoint] };
        let mut pixels = rasterize_css(&stops, radial, start, end, (pw, ph));
        let image = unsafe {
            let cs = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
            // kCGImageAlphaPremultipliedLast: RGBA8, premultiplied.
            let ctx = CGBitmapContextCreate(pixels.as_mut_ptr().cast(), pw, ph, 8, pw * 4, cs, 1);
            CGColorSpaceRelease(cs);
            if ctx.0.is_null() {
                continue;
            }
            let image = CGBitmapContextCreateImage(ctx);
            CGContextRelease(ctx);
            image
        };
        if image.0.is_null() {
            continue;
        }
        unsafe {
            saved.push(SavedGradient {
                colors: objc2::msg_send_id![&layer, colors],
                contents: objc2::msg_send_id![&layer, contents],
                contents_scale: msg_send![&layer, contentsScale],
                masks: msg_send![&layer, masksToBounds],
                layer: layer.clone(),
            });
            let none: *mut NSObject = std::ptr::null_mut();
            let _: () = msg_send![&layer, setColors: none];
            let _: () = msg_send![&layer, setContents: image.0 as *mut NSObject];
            let _: () = msg_send![&layer, setContentsScale: scale];
            let _: () = msg_send![&layer, setMasksToBounds: true];
            CGImageRelease(image);
        }
    }
    let result = f();
    for s in saved {
        unsafe {
            let colors = s.colors.as_deref().map_or(std::ptr::null(), |c| c as *const NSObject);
            let contents = s.contents.as_deref().map_or(std::ptr::null(), |c| c as *const NSObject);
            let _: () = msg_send![&s.layer, setColors: colors];
            let _: () = msg_send![&s.layer, setContents: contents];
            let _: () = msg_send![&s.layer, setContentsScale: s.contents_scale];
            let _: () = msg_send![&s.layer, setMasksToBounds: s.masks];
        }
    }
    result
}


#[cfg(test)]
mod tests {
    //! Real Core Animation pixels: a detached `CAGradientLayer` over a white
    //! layer, composited by `CARenderer` (Core Animation's own compositor,
    //! the one the window server runs) into a 64px sRGB Metal texture,
    //! against the CSS arithmetic (premultiply, mix, composite over white).
    //! Headless Chrome agrees with that arithmetic to within one 8-bit step
    //! (render-wgpu's `gradient_css_parity`). The gradients run left→right
    //! (90°), so the texture's y-flip can't move a sample.
    //!
    //! Not `renderInContext:`: Core Animation's software path draws a
    //! gradient differently from its compositor (an opaque white → black
    //! ramp is 144 at the middle where the screen and CSS show 126, and a
    //! flat `#ff0000` comes out `[255, 38, 0]`; #2991), so it measures
    //! the snapshot path rather than the screen.
    use super::*;
    use objc2::{Encode, Encoding, RefEncode};
    use runtime_shared::gradient::SrgbStop;
    use runtime_shared::{Color, GradientKind, GradientStop};
    use std::ffi::c_void;

    const W: usize = 64;
    const H: usize = 32;
    /// One 8-bit step for the browser's own rounding and one for blending a
    /// translucent layer over white in 8 bits.
    const TOLERANCE: i32 = 2;

    #[link(name = "Metal", kind = "framework")]
    extern "C" {
        fn MTLCreateSystemDefaultDevice() -> *mut NSObject;
    }
    #[link(name = "QuartzCore", kind = "framework")]
    extern "C" {
        static kCARendererMetalCommandQueue: *mut NSObject;
        static kCARendererColorSpace: *mut NSObject;
    }
    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        static kCGColorSpaceSRGB: *const c_void;
        fn CGColorSpaceCreateWithName(name: *const c_void) -> *mut c_void;
        fn CGColorSpaceRelease(cs: *mut c_void);
        fn CGBitmapContextGetData(ctx: *mut c_void) -> *mut u8;
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct MTLRegion {
        origin: [usize; 3],
        size: [usize; 3],
    }
    unsafe impl Encode for MTLRegion {
        const ENCODING: Encoding = Encoding::Struct(
            "?",
            &[
                Encoding::Struct("?", &[usize::ENCODING, usize::ENCODING, usize::ENCODING]),
                Encoding::Struct("?", &[usize::ENCODING, usize::ENCODING, usize::ENCODING]),
            ],
        );
    }

    /// `CVTimeStamp`, passed only as a null pointer; it carries the
    /// encoding objc2 checks against `beginFrameAtTime:timeStamp:`.
    #[repr(C)]
    struct CVTimeStamp([u8; 0]);
    unsafe impl RefEncode for CVTimeStamp {
        const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct(
            "?",
            &[
                Encoding::UInt,
                Encoding::Int,
                Encoding::LongLong,
                Encoding::ULongLong,
                Encoding::Double,
                Encoding::LongLong,
                Encoding::Struct(
                    "CVSMPTETime",
                    &[
                        Encoding::Short,
                        Encoding::Short,
                        Encoding::UInt,
                        Encoding::UInt,
                        Encoding::UInt,
                        Encoding::Short,
                        Encoding::Short,
                        Encoding::Short,
                        Encoding::Short,
                    ],
                ),
                Encoding::ULongLong,
                Encoding::ULongLong,
            ],
        ));
    }

    fn frame() -> CGRect {
        CGRect {
            origin: CGPoint { x: 0.0, y: 0.0 },
            size: objc2_foundation::CGSize { width: W as f64, height: H as f64 },
        }
    }

    /// The layer's pixels over a white page, one per column of row `H / 2`,
    /// as the compositor draws them.
    fn render_over_white(layer: &NSObject) -> Vec<[i32; 3]> {
        let grid = composite(&scene(layer, false));
        grid[(H / 2) * W..(H / 2 + 1) * W].to_vec()
    }

    /// A white root layer holding `layer` over its whole frame;
    /// `flipped` sets the root's `geometryFlipped`, as a flipped NSView's
    /// layer has it.
    fn scene(layer: &NSObject, flipped: bool) -> Retained<NSObject> {
        unsafe {
            let _: () = msg_send![layer, setFrame: frame()];
            let root: Retained<NSObject> = objc2::msg_send_id![objc2::class!(CALayer), layer];
            let _: () = msg_send![&root, setFrame: frame()];
            let _: () = msg_send![&root, setGeometryFlipped: flipped];
            let white = objc2_app_kit::NSColor::colorWithSRGBRed_green_blue_alpha(1.0, 1.0, 1.0, 1.0);
            let white: CGColorRef = msg_send![&white, CGColor];
            let _: () = msg_send![&root, setBackgroundColor: white];
            let _: () = msg_send![&root, addSublayer: layer];
            root
        }
    }

    /// `root`'s pixels as the compositor draws them, top row first.
    fn composite(root: &NSObject) -> Vec<[i32; 3]> {
        unsafe {
            let device = MTLCreateSystemDefaultDevice();
            assert!(!device.is_null(), "no Metal device to composite on");
            const BGRA8_UNORM: usize = 80;
            let desc: *mut NSObject = msg_send![
                objc2::class!(MTLTextureDescriptor),
                texture2DDescriptorWithPixelFormat: BGRA8_UNORM,
                width: W,
                height: H,
                mipmapped: false
            ];
            // MTLTextureUsageShaderRead | MTLTextureUsageRenderTarget, shared
            // storage so the CPU reads it without a blit.
            let _: () = msg_send![desc, setUsage: 5usize];
            let _: () = msg_send![desc, setStorageMode: 0usize];
            let tex: *mut NSObject = msg_send![device, newTextureWithDescriptor: desc];
            let queue: *mut NSObject = msg_send![device, newCommandQueue];
            let cs = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
            let keys = [kCARendererMetalCommandQueue, kCARendererColorSpace];
            let values = [queue, cs as *mut NSObject];
            let options: *mut NSObject = msg_send![
                objc2::class!(NSDictionary),
                dictionaryWithObjects: values.as_ptr(),
                forKeys: keys.as_ptr(),
                count: 2usize
            ];
            let renderer: *mut NSObject =
                msg_send![objc2::class!(CARenderer), rendererWithMTLTexture: tex, options: options];
            assert!(!renderer.is_null(), "no CARenderer");
            // The tree is built off the main thread, so commit it explicitly
            // or the renderer sees an empty layer.
            let _: () = msg_send![objc2::class!(CATransaction), begin];
            let _: () = msg_send![renderer, setLayer: root];
            let _: () = msg_send![objc2::class!(CATransaction), commit];
            let _: () = msg_send![objc2::class!(CATransaction), flush];
            let _: () = msg_send![renderer, setBounds: frame()];
            let now: f64 = msg_send![objc2::class!(NSDate), timeIntervalSinceReferenceDate];
            let no_timestamp: *const CVTimeStamp = std::ptr::null();
            let _: () = msg_send![renderer, beginFrameAtTime: now, timeStamp: no_timestamp];
            let _: () = msg_send![renderer, addUpdateRect: frame()];
            let _: () = msg_send![renderer, render];
            let _: () = msg_send![renderer, endFrame];
            // A command buffer behind the renderer's on the same queue: once
            // it completes, so has the frame.
            let cb: *mut NSObject = msg_send![queue, commandBuffer];
            let _: () = msg_send![cb, commit];
            let _: () = msg_send![cb, waitUntilCompleted];
            let mut buf = vec![0u8; W * H * 4];
            let region = MTLRegion { origin: [0, 0, 0], size: [W, H, 1] };
            let _: () = msg_send![
                tex,
                getBytes: buf.as_mut_ptr() as *mut c_void,
                bytesPerRow: W * 4,
                fromRegion: region,
                mipmapLevel: 0usize
            ];
            CGColorSpaceRelease(cs);
            buf.chunks(4).map(|p| [p[2] as i32, p[1] as i32, p[0] as i32]).collect()
        }
    }

    /// `root`'s pixels through the screenshot path: `renderInContext:` with
    /// the gradients swapped for their CSS images, top row first.
    fn snapshot(root: &NSObject) -> Vec<[i32; 3]> {
        unsafe {
            let cs = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
            let ctx = CGBitmapContextCreate(std::ptr::null_mut(), W, H, 8, W * 4, cs, 1);
            CGColorSpaceRelease(cs);
            assert!(!ctx.0.is_null());
            with_gradients_as_css_images(&[root], 1.0, || {
                let _: () = msg_send![root, renderInContext: ctx];
            });
            let data = std::slice::from_raw_parts(CGBitmapContextGetData(ctx.0), W * H * 4);
            let out = data.chunks(4).map(|p| [p[0] as i32, p[1] as i32, p[2] as i32]).collect();
            CGContextRelease(ctx);
            out
        }
    }

    /// Worst pixel gap between two grids, with where.
    fn worst_grid_gap(a: &[[i32; 3]], b: &[[i32; 3]]) -> (i32, usize, usize) {
        (0..a.len()).map(|i| (gap(a[i], b[i]), i % W, i / W)).max().unwrap()
    }

    /// The browser's pixel at `t` for straight sRGB `stops`.
    fn css_over_white(stops: &[SrgbStop], t: f32) -> [i32; 3] {
        let c = runtime_shared::gradient::css_color_at(stops, t);
        [0, 1, 2].map(|k| ((c[k] * c[3] + (1.0 - c[3])) * 255.0).round() as i32)
    }

    fn gap(a: [i32; 3], b: [i32; 3]) -> i32 {
        (0..3).map(|k| (a[k] - b[k]).abs()).max().unwrap()
    }

    /// Worst column-by-column gap between the layer and the browser.
    fn worst_gap(pixels: &[[i32; 3]], stops: &[SrgbStop]) -> (i32, usize) {
        (0..W)
            .map(|x| (gap(pixels[x], css_over_white(stops, (x as f32 + 0.5) / W as f32)), x))
            .max()
            .unwrap()
    }

    fn gradient(list: &[(f32, &str)]) -> Gradient {
        Gradient {
            kind: GradientKind::Linear { angle_deg: 90.0 },
            stops: list
                .iter()
                .map(|(o, c)| GradientStop { offset: *o, color: Color((*c).into()).into() })
                .collect(),
        }
    }

    fn srgb(list: &[(f32, &str)]) -> Vec<SrgbStop> {
        list.iter().map(|(o, c)| (*o, color_to_srgb(&Color((*c).into())))).collect()
    }

    fn assert_matches_browser(label: &str, list: &[(f32, &str)], tolerance: i32) {
        let state = new_gradient_layer(&gradient(list));
        let pixels = render_over_white(&state.layer);
        let (off, x) = worst_gap(&pixels, &srgb(list));
        assert!(
            off <= tolerance,
            "{label}: column {x} drew {:?}, the browser draws {:?}",
            pixels[x],
            css_over_white(&srgb(list), (x as f32 + 0.5) / W as f32),
        );
    }

    /// #2987: CAGradientLayer mixes straight alpha, so `transparent →
    /// #3366cc` handed over as authored draws its middle greyer than the
    /// browser. Through the CSS rewrite it matches.
    #[test]
    fn regression_2987_core_animation_fade_from_transparent_matches_browser() {
        let list = [(0.0, "transparent"), (1.0, "#3366cc")];
        assert_matches_browser("transparent → #3366cc", &list, TOLERANCE);

        // The bug itself, on this machine's Core Animation: the authored
        // stops as they are drift far from the browser.
        let state = new_gradient_layer(&gradient(&list));
        write_painted(&state.layer, &srgb(&list));
        let (off, _) = worst_gap(&render_over_white(&state.layer), &srgb(&list));
        assert!(off > 10, "authored stops mixed straight should be the bug, off by only {off}");
    }

    /// A transparent stop between two colours, and ade's chat-bottom
    /// fade. Each side of the transparent stop holds one colour while
    /// alpha ramps, which is what the rewrite makes exact.
    #[test]
    fn regression_2987_core_animation_transparent_stops_match_browser() {
        let list = [(0.0, "#3366cc"), (0.5, "transparent"), (1.0, "#cc6633")];
        assert_matches_browser("#3366cc → transparent → #cc6633", &list, TOLERANCE);
        let state = new_gradient_layer(&gradient(&list));
        write_painted(&state.layer, &srgb(&list));
        let (off, _) = worst_gap(&render_over_white(&state.layer), &srgb(&list));
        assert!(off > 10, "authored stops mixed straight should be the bug, off by only {off}");

        let fade = [(0.0, "transparent"), (0.35, "#1e2430"), (1.0, "#1e2430")];
        assert_matches_browser("ade fade", &fade, TOLERANCE);
    }

    /// #2991: opaque colour-to-colour ramps and saturated stops. Through
    /// `renderInContext:` Core Animation bends a white → black ramp (144 at
    /// the middle, CSS 126) and turns `#ff0000` into `[255, 38, 0]`; the
    /// compositor, which is what the screen shows, interpolates in plain
    /// sRGB like CSS, so the layer needs no rewrite for opaque stops.
    #[test]
    fn regression_2991_compositor_mixes_opaque_stops_in_srgb_like_the_browser() {
        const OPAQUE_TOLERANCE: i32 = 1;
        for list in [
            &[(0.0, "#ffffff"), (1.0, "#000000")][..],
            &[(0.0, "#ff0000"), (1.0, "#ff0000")],
            &[(0.0, "#00ff00"), (1.0, "#00ff00")],
            &[(0.0, "#ff0000"), (1.0, "#0000ff")],
            &[(0.0, "#3366cc"), (1.0, "#cc6633")],
            &[(0.0, "#ffffff"), (0.35, "#000000"), (1.0, "#000000")],
        ] {
            assert_matches_browser(&format!("{list:?}"), list, OPAQUE_TOLERANCE);
        }
    }

    /// `GradientStopColor(idx)` writes the authored stop and repaints
    /// through the rewrite: stop 1 of `transparent → #3366cc` turned
    /// `#cc6633` draws the browser's `transparent → #cc6633`.
    #[test]
    fn animated_stop_write_hits_the_authored_stop_and_stays_css() {
        let mut state = new_gradient_layer(&gradient(&[(0.0, "transparent"), (1.0, "#3366cc")]));
        let orange = color_to_srgb(&Color("#cc6633".into()));
        set_animated_gradient_stop(&mut state, 1, orange);
        let want = [(0.0, [0.0, 0.0, 0.0, 0.0]), (1.0, orange)];
        let pixels = render_over_white(&state.layer);
        let (off, x) = worst_gap(&pixels, &want);
        assert!(off <= TOLERANCE, "column {x} drew {:?}, want {:?}", pixels[x], css_over_white(&want, (x as f32 + 0.5) / W as f32));
    }

    /// #3009: the Robot screenshot's `renderInContext:` drew a gradient
    /// unlike the screen (white → black 144 at the middle where the screen
    /// shows 126, `#ff0000` as `[255, 38, 0]`). Through the swap it draws
    /// what the compositor does: across directions, a flipped and an
    /// unflipped parent, a non-square box, translucent stops, a radial
    /// gradient and rounded corners.
    #[test]
    fn regression_3009_snapshot_gradients_match_the_compositor() {
        let linear = |angle_deg: f32, list: &[(f32, &str)]| Gradient {
            kind: GradientKind::Linear { angle_deg },
            ..gradient(list)
        };
        let cases: Vec<(String, Gradient, f64)> = vec![
            ("white → black 90°".into(), linear(90.0, &[(0.0, "#ffffff"), (1.0, "#000000")]), 0.0),
            ("flat red".into(), linear(90.0, &[(0.0, "#ff0000"), (1.0, "#ff0000")]), 0.0),
            ("red → blue 180°".into(), linear(180.0, &[(0.0, "#ff0000"), (1.0, "#0000ff")]), 0.0),
            ("blue → orange 0°".into(), linear(0.0, &[(0.0, "#3366cc"), (1.0, "#cc6633")]), 0.0),
            ("black → white 45°".into(), linear(45.0, &[(0.0, "#000000"), (1.0, "#ffffff")]), 0.0),
            ("fade 180°".into(), linear(180.0, &[(0.0, "transparent"), (0.35, "#1e2430"), (1.0, "#1e2430")]), 0.0),
            (
                "radial".into(),
                Gradient {
                    kind: GradientKind::Radial {
                        center: (0.3, 0.6),
                        radius: 1.0,
                        extent: runtime_shared::RadialExtent::FarthestCorner,
                    },
                    ..gradient(&[(0.0, "#ffffff"), (1.0, "#cc0033")])
                },
                0.0,
            ),
            ("rounded".into(), linear(90.0, &[(0.0, "#000000"), (1.0, "#3366cc")]), 12.0),
        ];
        let mut failures = Vec::new();
        for (label, g, radius) in cases {
            for flipped in [false, true] {
                let screen = {
                    let st = new_gradient_layer(&g);
                    let _: () = unsafe { msg_send![&st.layer, setCornerRadius: radius as CGFloat] };
                    composite(&scene(&st.layer, flipped))
                };
                let shot = {
                    let st = new_gradient_layer(&g);
                    let _: () = unsafe { msg_send![&st.layer, setCornerRadius: radius as CGFloat] };
                    snapshot(&scene(&st.layer, flipped))
                };
                // Rounded corners: the edge pixels are antialiased by two
                // different rasterizers, so the corners are compared loosely.
                let (off, x, y) = worst_grid_gap(&shot, &screen);
                let tolerance = if radius > 0.0 { 64 } else { TOLERANCE };
                if off > tolerance {
                    failures.push(format!(
                        "{label}, flipped {flipped}: ({x}, {y}) shot {:?}, screen {:?}; top-left shot {:?} screen {:?}",
                        shot[y * W + x],
                        screen[y * W + x],
                        shot[W / 2],
                        screen[W / 2],
                    ));
                    continue;
                }
                if radius > 0.0 {
                    let mid = (H / 2) * W;
                    let (off, x) = (W / 4..3 * W / 4).map(|x| (gap(shot[mid + x], screen[mid + x]), x)).max().unwrap();
                    assert!(off <= TOLERANCE, "{label} interior, flipped {flipped}: column {x} off by {off}");
                    // The corner itself is page, not gradient, in both.
                    assert!(gap(shot[0], [255, 255, 255]) <= 8, "{label}: shot corner {:?} not clipped", shot[0]);
                }
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    /// The swap is undone: after the shot the layer has its colours back
    /// and no image.
    #[test]
    fn snapshot_swap_restores_the_gradient_layer() {
        let st = new_gradient_layer(&gradient(&[(0.0, "#ffffff"), (1.0, "#000000")]));
        let root = scene(&st.layer, false);
        let before = painted_stops_of(&st.layer);
        let _ = snapshot(&root);
        assert_eq!(painted_stops_of(&st.layer), before);
        let contents: *mut NSObject = unsafe { msg_send![&st.layer, contents] };
        assert!(contents.is_null());
        let masks: bool = unsafe { msg_send![&st.layer, masksToBounds] };
        assert!(!masks);
    }
}
