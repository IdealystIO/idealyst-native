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

#[cfg(test)]
mod tests {
    //! Real Core Animation pixels: a detached `CAGradientLayer` rendered
    //! with `renderInContext:` into a 64px sRGB bitmap filled white,
    //! against the CSS arithmetic (premultiply, mix, composite over
    //! white). Headless Chrome agrees with that arithmetic to within one
    //! 8-bit step (render-wgpu's `gradient_css_parity`). The gradients run
    //! left→right (90°), so the bitmap's y-flip can't move a sample.
    use super::*;
    use objc2::{Encode, Encoding, RefEncode};
    use runtime_shared::gradient::SrgbStop;
    use runtime_shared::{Color, GradientKind, GradientStop};
    use std::ffi::c_void;

    const W: usize = 64;
    const H: usize = 8;
    const TOLERANCE: i32 = 2;

    #[repr(transparent)]
    #[derive(Clone, Copy)]
    struct CGContextRef(*mut c_void);
    unsafe impl Encode for CGContextRef {
        const ENCODING: Encoding = Encoding::Pointer(&Encoding::Struct("CGContext", &[]));
    }
    unsafe impl RefEncode for CGContextRef {
        const ENCODING_REF: Encoding = Encoding::Pointer(&<Self as Encode>::ENCODING);
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        static kCGColorSpaceSRGB: *const c_void;
        fn CGColorSpaceCreateWithName(name: *const c_void) -> *mut c_void;
        fn CGColorSpaceRelease(cs: *mut c_void);
        fn CGBitmapContextCreate(
            data: *mut c_void,
            width: usize,
            height: usize,
            bits_per_component: usize,
            bytes_per_row: usize,
            space: *mut c_void,
            bitmap_info: u32,
        ) -> CGContextRef;
        fn CGBitmapContextGetData(ctx: CGContextRef) -> *mut u8;
        fn CGContextSetRGBFillColor(ctx: CGContextRef, r: CGFloat, g: CGFloat, b: CGFloat, a: CGFloat);
        fn CGContextFillRect(ctx: CGContextRef, rect: CGRect);
        fn CGContextRelease(ctx: CGContextRef);
    }

    /// `kCGImageAlphaPremultipliedLast`: an RGBA8 buffer that indexes directly.
    const ALPHA_PREMULTIPLIED_LAST: u32 = 1;

    fn frame() -> CGRect {
        CGRect {
            origin: CGPoint { x: 0.0, y: 0.0 },
            size: objc2_foundation::CGSize { width: W as f64, height: H as f64 },
        }
    }

    /// The layer's pixels over a white page, one per column of row `H / 2`.
    fn render_over_white(layer: &NSObject) -> Vec<[i32; 3]> {
        let _: () = unsafe { msg_send![layer, setFrame: frame()] };
        unsafe {
            let cs = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
            let ctx = CGBitmapContextCreate(std::ptr::null_mut(), W, H, 8, W * 4, cs, ALPHA_PREMULTIPLIED_LAST);
            assert!(!ctx.0.is_null(), "no bitmap context");
            CGContextSetRGBFillColor(ctx, 1.0, 1.0, 1.0, 1.0);
            CGContextFillRect(ctx, frame());
            let _: () = msg_send![layer, renderInContext: ctx];
            let data = std::slice::from_raw_parts(CGBitmapContextGetData(ctx), W * H * 4);
            let row = (H / 2) * W * 4;
            let out = (0..W)
                .map(|x| {
                    let i = row + x * 4;
                    [data[i] as i32, data[i + 1] as i32, data[i + 2] as i32]
                })
                .collect();
            CGContextRelease(ctx);
            CGColorSpaceRelease(cs);
            out
        }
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
    ///
    /// Core Animation's own ramp is not plain sRGB-linear: it bends an
    /// opaque white → black ramp (144 at the middle where CSS draws 126)
    /// and rounds a ramp that spans only part of the gradient (up to 5
    /// steps just before ade's 0.35 stop, on a flat colour where straight
    /// and premultiplied mixing agree). That is separate from alpha, so
    /// ramps over part of the gradient get `SUBRANGE_TOLERANCE` (the bug
    /// itself was off by 10+), and colour-to-colour ramps are covered by
    /// runtime-shared's arithmetic tests instead of here.
    #[test]
    fn regression_2987_core_animation_transparent_stops_match_browser() {
        const SUBRANGE_TOLERANCE: i32 = 6;
        let list = [(0.0, "#3366cc"), (0.5, "transparent"), (1.0, "#cc6633")];
        assert_matches_browser("#3366cc → transparent → #cc6633", &list, SUBRANGE_TOLERANCE);
        let state = new_gradient_layer(&gradient(&list));
        write_painted(&state.layer, &srgb(&list));
        let (off, _) = worst_gap(&render_over_white(&state.layer), &srgb(&list));
        assert!(off > 10, "authored stops mixed straight should be the bug, off by only {off}");

        let fade = [(0.0, "transparent"), (0.35, "#1e2430"), (1.0, "#1e2430")];
        let state = new_gradient_layer(&gradient(&fade));
        let pixels = render_over_white(&state.layer);
        let (off, x) = worst_gap(&pixels, &srgb(&fade));
        assert!(off <= SUBRANGE_TOLERANCE, "ade fade: column {x} drew {:?}", pixels[x]);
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
}
