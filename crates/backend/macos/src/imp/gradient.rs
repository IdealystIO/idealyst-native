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
    const H: usize = 8;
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
        unsafe {
            let _: () = msg_send![layer, setFrame: frame()];
            let root: Retained<NSObject> = objc2::msg_send_id![objc2::class!(CALayer), layer];
            let _: () = msg_send![&root, setFrame: frame()];
            let white = objc2_app_kit::NSColor::colorWithSRGBRed_green_blue_alpha(1.0, 1.0, 1.0, 1.0);
            let white: CGColorRef = msg_send![&white, CGColor];
            let _: () = msg_send![&root, setBackgroundColor: white];
            let _: () = msg_send![&root, addSublayer: layer];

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
            let _: () = msg_send![renderer, setLayer: &*root];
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
            let row = (H / 2) * W * 4;
            (0..W)
                .map(|x| {
                    let i = row + x * 4;
                    [buf[i + 2] as i32, buf[i + 1] as i32, buf[i] as i32]
                })
                .collect()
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
}
