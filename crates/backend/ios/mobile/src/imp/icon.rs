//! The `icon` primitive — vector icon rendering on iOS.
//!
//! Two rendering strategies depending on context:
//!
//! 1. **Standalone `icon()` primitive** → `CAShapeLayer` in a UIView.
//!    Vector, resolution-independent, instant color changes via
//!    `strokeColor`, animatable, zero rasterization cost.
//!
//! 2. **Native UIKit controls** (nav bar, tab bar, UIButton) →
//!    `UIImage` rendered from paths via `UIGraphicsImageRenderer`.
//!    Cached by icon identity + size so repeated use is free.
//!    Template rendering mode lets UIKit apply tintColor.
//!
//! `create_icon` uses strategy 1. Strategy 2 is exposed as
//! `render_to_uiimage` for use by the navigator/tab implementations.
//!
//! Both strategies share the same SVG-path parser from
//! [`backend_apple_core::icon_path`]; the iOS-specific code here
//! is just the UIBezierPath adapter for the parser's emitter trait
//! plus the CAShapeLayer / UIGraphicsImageRenderer wiring.

use runtime_shared::primitives::icon::{FillRule, IconData};
use runtime_shared::Color;
use objc2::encode::{Encode, Encoding};
use objc2::msg_send;
use objc2::msg_send_id;
use objc2::rc::Retained;
use objc2_foundation::{CGFloat, CGPoint, CGRect, CGSize, MainThreadMarker, NSObject, NSString};
use objc2_ui_kit::{UIColor, UIView};

use backend_apple_core::icon_path::{parse_svg_path, PathEmitter};
use backend_ios_core::style::{color_to_uicolor, CGColorRef};
use super::IosNode;

/// Opaque-pointer wrapper for CoreGraphics' `CGPathRef`. objc2 0.5+
/// validates `msg_send!` return types against the runtime ObjC
/// signature; a bare `*const c_void` encodes as `^v` while the
/// real signature for `-[UIBezierPath CGPath]` is `^{CGPath=}`, so
/// the runtime check panics. Mirrors `CGColorRef` in
/// `backend-ios-core::style`.
#[repr(transparent)]
#[derive(Clone, Copy)]
struct CGPathRef(*const std::ffi::c_void);

unsafe impl Encode for CGPathRef {
    const ENCODING: Encoding = Encoding::Pointer(&Encoding::Struct("CGPath", &[]));
}

// =========================================================================
// UIBezierPath PathEmitter adapter — bridges the shared
// apple/core SVG parser to UIKit's path-construction selectors.
// macOS uses a parallel CGPath emitter (see backend-macos/imp/icon.rs);
// the parser itself is identical for both.
// =========================================================================

/// Wraps a `UIBezierPath` (held by-reference) so the shared SVG
/// parser can append path commands by calling `PathEmitter` trait
/// methods. The lifetime mirrors a `&'a NSObject` borrow — the
/// emitter doesn't outlive the bezier path's owning scope.
struct UIBezierEmitter<'a> {
    bezier: &'a NSObject,
}

impl<'a> UIBezierEmitter<'a> {
    fn new(bezier: &'a NSObject) -> Self {
        Self { bezier }
    }
}

impl<'a> PathEmitter for UIBezierEmitter<'a> {
    fn move_to(&mut self, x: f64, y: f64) {
        let pt = CGPoint::new(x as CGFloat, y as CGFloat);
        let _: () = unsafe { msg_send![self.bezier, moveToPoint: pt] };
    }

    fn line_to(&mut self, x: f64, y: f64) {
        let pt = CGPoint::new(x as CGFloat, y as CGFloat);
        let _: () = unsafe { msg_send![self.bezier, addLineToPoint: pt] };
    }

    fn curve_to(&mut self, c1x: f64, c1y: f64, c2x: f64, c2y: f64, x: f64, y: f64) {
        let cp1 = CGPoint::new(c1x as CGFloat, c1y as CGFloat);
        let cp2 = CGPoint::new(c2x as CGFloat, c2y as CGFloat);
        let pt = CGPoint::new(x as CGFloat, y as CGFloat);
        let _: () = unsafe {
            msg_send![
                self.bezier,
                addCurveToPoint: pt
                controlPoint1: cp1
                controlPoint2: cp2
            ]
        };
    }

    fn quad_to(&mut self, cx: f64, cy: f64, x: f64, y: f64) {
        // UIBezierPath has a native quadratic — route through
        // `addQuadCurveToPoint:controlPoint:` so we skip the
        // parser's default cubic lift and let UIKit handle the
        // curve directly.
        let cp = CGPoint::new(cx as CGFloat, cy as CGFloat);
        let pt = CGPoint::new(x as CGFloat, y as CGFloat);
        let _: () = unsafe {
            msg_send![self.bezier, addQuadCurveToPoint: pt controlPoint: cp]
        };
    }

    fn close(&mut self) {
        let _: () = unsafe { msg_send![self.bezier, closePath] };
    }
}

// ==========================================================================
// Strategy 1: CAShapeLayer (standalone icon primitive)
// ==========================================================================

/// Create a UIView with a CAShapeLayer sublayer rendering the icon paths.
/// Color is applied via `strokeColor` — instant, no rasterization.
/// Default icon edge length (points) when the author sets no explicit
/// `width`/`height`. The CAShapeLayer is built at this size and the
/// Taffy `measure_fn` (see `install_icon_measure`) reports the same, so
/// flex layout reserves a real box for the glyph instead of collapsing
/// it to 0×0 (which let row siblings overlap it) or stretching it.
/// Defined from the core constant, not repeated: this is the size the path
/// is BAKED at, and `style_diff::icon_scale` divides by the same number to
/// size the glyph at layout. Two independent 24s would drift and render
/// every icon at the wrong scale.
pub(crate) const DEFAULT_SIZE: CGFloat = backend_ios_core::style_diff::ICON_NATURAL;

pub(crate) fn create_icon(
    mtm: MainThreadMarker,
    data: &IconData,
    color: Option<&Color>,
) -> IosNode {
    let size: CGFloat = DEFAULT_SIZE;
    let view = unsafe { UIView::new(mtm) };
    // Manual-frame layout, like every other framework view: the layout
    // pass (`apply_frames`) writes this view's frame (origin AND size)
    // from the Taffy node — its size comes from `install_icon_measure`'s
    // 24×24 default (or an author width/height). We must NOT set
    // `translatesAutoresizingMaskIntoConstraints = false` + Auto Layout
    // size constraints here: that hands frame control to Auto Layout,
    // which has only size constraints (no position), so it pins the icon
    // to its origin and DISCARDS the centered frame Taffy computed (e.g.
    // an icon centered in a 36×36 button rendered hard against the
    // top-left corner). `translatesAutoresizingMaskIntoConstraints`
    // defaults to `true`, which is exactly the manual-frame behavior we
    // want, so leave it untouched.

    // Create CAShapeLayer.
    let shape_layer: Retained<NSObject> = unsafe {
        let cls = objc2::class!(CAShapeLayer);
        msg_send_id![cls, new]
    };
    // Render the vector path at the SCREEN scale. A manually-created sublayer
    // does NOT inherit `contentsScale` from the view's backing layer — it
    // defaults to 1.0, so on a 2×/3× Retina display the path is rasterized at 1×
    // and scaled up, making the curves blocky/"boxy" (web's SVG stays vector-
    // crisp). Setting it to the screen scale fixes the rasterization resolution.
    let screen_scale: CGFloat = unsafe {
        let screen: *mut NSObject = msg_send![objc2::class!(UIScreen), mainScreen];
        if screen.is_null() {
            2.0
        } else {
            msg_send![screen, scale]
        }
    };
    let _: () = unsafe { msg_send![&shape_layer, setContentsScale: screen_scale] };
    // Name it so the layout pass can recenter it within the view's
    // bounds (`sync_icon_sublayer`). The path is built at a fixed 24×24
    // origin; when flex sizes the icon view larger than the glyph (e.g.
    // a row stretches it on the cross axis, or it sits centered in a
    // bigger pressable), a fixed top-left layer renders the glyph
    // off-center. Recentering on every apply_frames keeps it centered.
    let icon_marker = NSString::from_str("idealyst_icon");
    let _: () = unsafe { msg_send![&shape_layer, setName: &*icon_marker] };

    // Resolve the icon color (falls back to the label color).
    let icon_color = match color {
        Some(c) => color_to_uicolor(c),
        None => unsafe {
            let cls = objc2::class!(UIColor);
            msg_send_id![cls, labelColor]
        },
    };
    let cg_icon: CGColorRef = unsafe { msg_send![&icon_color, CGColor] };
    set_glyph(&shape_layer, data, cg_icon);

    // Round line caps and joins.
    let round = NSString::from_str("round");
    let _: () = unsafe { msg_send![&shape_layer, setLineCap: &*round] };
    let _: () = unsafe { msg_send![&shape_layer, setLineJoin: &*round] };

    // Layer frame.
    let frame = CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(size, size));
    let _: () = unsafe { msg_send![&shape_layer, setFrame: frame] };

    // Add as sublayer.
    let layer: Retained<NSObject> = unsafe { msg_send_id![&view, layer] };
    let _: () = unsafe { msg_send![&layer, addSublayer: &*shape_layer] };

    IosNode::View(view)
}

/// Write `data`'s glyph onto the shape layer: path, line width, fill rule
/// and which paint carries `tint` (outlined icons stroke it, filled icons
/// fill it). Creation and the live swap both go through here.
fn set_glyph(shape: &NSObject, data: &IconData, tint: CGColorRef) {
    let (vw, vh) = data.view_box;
    let sx = DEFAULT_SIZE / vw as CGFloat;
    let sy = DEFAULT_SIZE / vh as CGFloat;

    // Build UIBezierPath from icon path data via the shared
    // apple/core SVG parser. The same parser drives macOS's
    // CGPath-backed path so iOS + macOS render identical icons
    // without parser duplication.
    let bezier: Retained<NSObject> = unsafe {
        let cls = objc2::class!(UIBezierPath);
        msg_send_id![cls, bezierPath]
    };
    {
        let mut emitter = UIBezierEmitter::new(&bezier);
        for path_d in data.paths {
            parse_svg_path(path_d, sx as f64, sy as f64, &mut emitter);
        }
    }
    let cg_path: CGPathRef = unsafe { msg_send![&bezier, CGPath] };
    let _: () = unsafe { msg_send![shape, setPath: cg_path] };

    let clear: Retained<UIColor> = unsafe { UIColor::clearColor() };
    let cg_clear: CGColorRef = unsafe { msg_send![&clear, CGColor] };
    // The painted property is written FIRST: on a swap `tint` is borrowed
    // from the layer's other paint, which clearing would release.
    if data.filled {
        let _: () = unsafe { msg_send![shape, setFillColor: tint] };
        let _: () = unsafe { msg_send![shape, setStrokeColor: cg_clear] };
    } else {
        let _: () = unsafe { msg_send![shape, setStrokeColor: tint] };
        let _: () = unsafe { msg_send![shape, setFillColor: cg_clear] };
    }

    // Stroke width scaled to target size.
    let line_width: CGFloat = 2.0 * sx;
    let _: () = unsafe { msg_send![shape, setLineWidth: line_width] };

    let rule = NSString::from_str(match data.fill_rule {
        FillRule::EvenOdd => "even-odd",
        FillRule::NonZero => "non-zero",
    });
    let _: () = unsafe { msg_send![shape, setFillRule: &*rule] };
}

/// Swap the glyph on an existing icon view. The layer is kept, so its tint,
/// its size transform, `strokeEnd` and any running stroke animation carry
/// over.
pub(crate) fn update_icon_data(node: &IosNode, data: &IconData) {
    let Some(shape) = get_shape_layer(node) else { return };
    let paint: CGColorRef = unsafe {
        if shape_layer_is_filled(&shape) {
            msg_send![&shape, fillColor]
        } else {
            msg_send![&shape, strokeColor]
        }
    };
    unsafe {
        let _: () = msg_send![objc2::class!(CATransaction), begin];
        let _: () = msg_send![objc2::class!(CATransaction), setDisableActions: true];
    }
    set_glyph(&shape, data, paint);
    unsafe {
        let _: () = msg_send![objc2::class!(CATransaction), commit];
    }
}

/// Update the icon's color. Rewrites whichever paint is active: a filled icon has a non-clear
/// `fillColor` (set at create time) so we update `fillColor`; an outlined
/// icon has a clear fill so we update `strokeColor`.
pub(crate) fn update_icon_color(node: &IosNode, color: &Color) {
    paint(node, &color_to_uicolor(color));
}

/// Paint the icon in its default colour, the label colour it was created
/// with when it had no `color` prop: what a style that stops setting
/// `color` returns to (`runtime_shared::glyph_tint`).
pub(crate) fn paint_default_color(node: &IosNode) {
    let label: Retained<UIColor> = unsafe { msg_send_id![objc2::class!(UIColor), labelColor] };
    paint(node, &label);
}

fn paint(node: &IosNode, ui_color: &UIColor) {
    if let Some(shape) = get_shape_layer(node) {
        let cg_color: CGColorRef = unsafe { msg_send![ui_color, CGColor] };
        if shape_layer_is_filled(&shape) {
            let _: () = unsafe { msg_send![&shape, setFillColor: cg_color] };
        } else {
            let _: () = unsafe { msg_send![&shape, setStrokeColor: cg_color] };
        }
    }
}

/// Returns true if the shape layer's `fillColor` is opaque (non-clear),
/// meaning the icon was created in `filled` mode. A clear/null fillColor
/// has alpha 0.
fn shape_layer_is_filled(shape: &Retained<NSObject>) -> bool {
    let cg_fill: CGColorRef = unsafe { msg_send![shape, fillColor] };
    if cg_fill.0.is_null() {
        return false;
    }
    let alpha: CGFloat = unsafe { CGColorGetAlpha(cg_fill) };
    alpha > 0.0
}

extern "C" {
    fn CGColorGetAlpha(color: CGColorRef) -> CGFloat;
}

/// Set stroke progress immediately (no animation).
/// Maps to `CAShapeLayer.strokeEnd`.
pub(crate) fn update_icon_stroke(node: &IosNode, progress: f32) {
    if let Some(shape) = get_shape_layer(node) {
        let val = progress.clamp(0.0, 1.0) as CGFloat;
        let _: () = unsafe { msg_send![&shape, setStrokeEnd: val] };
    }
}

/// Animate strokeEnd from→to using CABasicAnimation.
pub(crate) fn animate_icon_stroke(
    node: &IosNode,
    from: f32,
    to: f32,
    duration_ms: u32,
    easing: runtime_shared::Easing,
    infinite: bool,
    autoreverses: bool,
) {
    let Some(shape) = get_shape_layer(node) else { return };

    let from_val = from.clamp(0.0, 1.0) as CGFloat;
    let to_val = to.clamp(0.0, 1.0) as CGFloat;
    let duration = duration_ms as CGFloat / 1000.0;

    // Create CABasicAnimation for "strokeEnd".
    let key_path = NSString::from_str("strokeEnd");
    let anim: Retained<NSObject> = unsafe {
        let cls = objc2::class!(CABasicAnimation);
        msg_send_id![cls, animationWithKeyPath: &*key_path]
    };

    // Set from/to values.
    let from_num: Retained<NSObject> = unsafe {
        let cls = objc2::class!(NSNumber);
        msg_send_id![cls, numberWithDouble: from_val as f64]
    };
    let to_num: Retained<NSObject> = unsafe {
        let cls = objc2::class!(NSNumber);
        msg_send_id![cls, numberWithDouble: to_val as f64]
    };
    let _: () = unsafe { msg_send![&anim, setFromValue: &*from_num] };
    let _: () = unsafe { msg_send![&anim, setToValue: &*to_num] };
    let _: () = unsafe { msg_send![&anim, setDuration: duration] };

    // Timing function.
    let timing = easing_to_timing_function(easing);
    let _: () = unsafe { msg_send![&anim, setTimingFunction: &*timing] };

    if infinite {
        let _: () = unsafe { msg_send![&anim, setRepeatCount: f32::INFINITY] };
        let _: () = unsafe { msg_send![&anim, setAutoreverses: autoreverses] };
    }

    // Keep the final value after animation completes.
    let _: () = unsafe { msg_send![&anim, setFillMode: &*NSString::from_str("both")] };
    let _: () = unsafe { msg_send![&anim, setRemovedOnCompletion: false] };

    // Begin time: use CACurrentMediaTime so the animation starts on
    // the next commit even if the layer was just added to the tree.
    extern "C" { fn CACurrentMediaTime() -> f64; }
    let now: f64 = unsafe { CACurrentMediaTime() };
    let _: () = unsafe { msg_send![&anim, setBeginTime: now] };

    // Set the model value to `to` so it persists after animation removal.
    let _: () = unsafe { msg_send![&shape, setStrokeEnd: to_val] };

    // Add animation.
    let anim_key = NSString::from_str("strokeEndAnim");
    let _: () = unsafe { msg_send![&shape, addAnimation: &*anim forKey: &*anim_key] };
}

/// Get the CAShapeLayer from an icon node.
fn get_shape_layer(node: &IosNode) -> Option<Retained<NSObject>> {
    shape_layer_of(node.as_view())
}

/// The icon view's `idealyst_icon` sublayer. Found by name: a background
/// gradient is inserted at index 0, ahead of the glyph.
fn shape_layer_of(view: &UIView) -> Option<Retained<NSObject>> {
    let layer: Retained<NSObject> = unsafe { msg_send_id![view, layer] };
    let sublayers: *const NSObject = unsafe { msg_send![&layer, sublayers] };
    if sublayers.is_null() {
        return None;
    }
    let count: usize = unsafe { msg_send![sublayers, count] };
    (0..count)
        .map(|i| -> Retained<NSObject> { unsafe { msg_send_id![sublayers, objectAtIndex: i] } })
        .find(|sub| {
            let name: *mut NSString = unsafe { msg_send![sub, name] };
            !name.is_null() && unsafe { &*name }.to_string() == "idealyst_icon"
        })
}

fn easing_to_timing_function(easing: runtime_shared::Easing) -> Retained<NSObject> {
    let name = match easing {
        runtime_shared::Easing::Linear => "linear",
        runtime_shared::Easing::Ease => "default",
        runtime_shared::Easing::EaseIn => "easeIn",
        runtime_shared::Easing::EaseOut => "easeOut",
        runtime_shared::Easing::EaseInOut => "easeInEaseOut",
        runtime_shared::Easing::CubicBezier(_, _, _, _) => "default",
    };
    let ns_name = NSString::from_str(name);
    unsafe {
        let cls = objc2::class!(CAMediaTimingFunction);
        msg_send_id![cls, functionWithName: &*ns_name]
    }
}

// ==========================================================================
// IconHandle / IconOps for iOS
// ==========================================================================

use runtime_shared::primitives::icon::{IconHandle, IconOps};

pub(crate) fn make_handle(node: &IosNode) -> IconHandle {
    let view: Retained<UIView> = Retained::clone(match node {
        IosNode::View(v) => v,
        _ => return IconHandle::new(Rc::new(()), &IosIconOps),
    });
    IconHandle::new(Rc::new(view), &IosIconOps)
}

struct IosIconOps;
impl IconOps for IosIconOps {
    fn set_stroke_progress(&self, node: &dyn std::any::Any, progress: f32) {
        let Some(view) = node.downcast_ref::<Retained<UIView>>() else { return };
        let Some(shape) = shape_layer_of(view) else { return };
        let val = progress.clamp(0.0, 1.0) as CGFloat;
        // Remove any running animation so the snap is immediate.
        let _: () = unsafe { msg_send![&shape, removeAllAnimations] };
        let _: () = unsafe { msg_send![&shape, setStrokeEnd: val] };
    }

    fn animate_stroke(
        &self,
        node: &dyn std::any::Any,
        from: f32,
        to: f32,
        duration_ms: u32,
        easing: runtime_shared::Easing,
    ) {
        let Some(view) = node.downcast_ref::<Retained<UIView>>() else { return };
        // Build a temporary IosNode to reuse the existing function.
        let ios_node = IosNode::View(Retained::clone(view));
        animate_icon_stroke(&ios_node, from, to, duration_ms, easing, false, false);
    }
}

use std::rc::Rc;

// ==========================================================================
// Strategy 2: UIImage rasterization (for native UIKit controls)
// ==========================================================================

/// Render icon paths into a template-mode `UIImage` at the given point
/// size, with caching. Use this when feeding icons into UIKit APIs that
/// require `UIImage` (UIBarButtonItem, UITabBarItem, UIButton.setImage).
///
/// Cache key = (pointer address of `data.paths` slice, size as u16).
/// Same icon at same size returns the cached UIImage — no re-rasterization.
///
/// Returns a `UIImage` with rendering mode `.alwaysTemplate` so the
/// host control applies its own `tintColor`.
#[allow(dead_code)]
pub(crate) fn render_to_uiimage(
    data: &IconData,
    size: CGFloat,
    cache: &mut std::collections::HashMap<(usize, u16), Retained<NSObject>>,
) -> Retained<NSObject> {
    let key = (data.paths.as_ptr() as usize, size as u16);
    if let Some(cached) = cache.get(&key) {
        return cached.clone();
    }
    let image = render_to_uiimage_uncached(data, size);
    cache.insert(key, image.clone());
    image
}

/// Uncached rasterization — builds the UIImage from scratch.
fn render_to_uiimage_uncached(data: &IconData, size: CGFloat) -> Retained<NSObject> {
    let (vw, vh) = data.view_box;
    let sx = size / vw as CGFloat;
    let sy = size / vh as CGFloat;

    let cg_size = CGSize::new(size, size);

    // UIGraphicsImageRenderer.
    let renderer: Retained<NSObject> = unsafe {
        let cls = objc2::class!(UIGraphicsImageRenderer);
        msg_send_id![msg_send_id![cls, alloc], initWithSize: cg_size]
    };

    // Build bezier path via the shared SVG parser.
    let bezier: Retained<NSObject> = unsafe {
        let cls = objc2::class!(UIBezierPath);
        msg_send_id![cls, bezierPath]
    };
    {
        let mut emitter = UIBezierEmitter::new(&bezier);
        for path_d in data.paths {
            parse_svg_path(path_d, sx as f64, sy as f64, &mut emitter);
        }
    }

    let line_width: CGFloat = 2.0 * sx;
    let _: () = unsafe { msg_send![&bezier, setLineWidth: line_width] };
    // Line cap round = 1, line join round = 1.
    let _: () = unsafe { msg_send![&bezier, setLineCapStyle: 1i32] };
    let _: () = unsafe { msg_send![&bezier, setLineJoinStyle: 1i32] };

    if data.fill_rule == FillRule::EvenOdd {
        let _: () = unsafe { msg_send![&bezier, setUsesEvenOddFillRule: true] };
    }

    // Render in black (template mode ignores source color). Filled icons
    // fill the path; outlined icons stroke it.
    let bezier_clone = bezier.clone();
    let filled = data.filled;
    let block = block2::StackBlock::new(move |_ctx: *const NSObject| {
        let black: Retained<UIColor> = unsafe { UIColor::blackColor() };
        if filled {
            let _: () = unsafe { msg_send![&black, setFill] };
            let _: () = unsafe { msg_send![&bezier_clone, fill] };
        } else {
            let _: () = unsafe { msg_send![&black, setStroke] };
            let _: () = unsafe { msg_send![&bezier_clone, stroke] };
        }
    });

    let image: Retained<NSObject> = unsafe {
        msg_send_id![&renderer, imageWithActions: &*block]
    };

    // Set template rendering mode (2 = alwaysTemplate).
    let template: Retained<NSObject> = unsafe {
        msg_send_id![&image, imageWithRenderingMode: 2isize]
    };

    template
}
