use runtime_shared::{Color, Length, StyleRules};
use runtime_shared::gradient::GradientStops;
use objc2::encode::{Encode, Encoding};
use objc2::rc::Retained;
use objc2::{msg_send, msg_send_id};
use objc2_foundation::{CGFloat, CGPoint, CGRect, CGSize, MainThreadMarker, NSObject, NSString};
use objc2_ui_kit::{UIColor, UIView};
use backend_apple_core::cg::CATransform3D;
use crate::style_diff::{icon_scale, ICON_NATURAL};
use std::rc::Rc;
use block2::ConcreteBlock;
use crate::phase_record;
use crate::uiview_animation::Timing;

// Typed CoreGraphics pointer newtypes. Defined in `backend-apple-core` (NOT
// here) so their encoding guards run on the HOST: this module is
// `cfg(target_os = "ios")`, so a test living in it would never execute during
// a normal `cargo test` and would guard nothing. Re-exported so the
// `backend_ios_core::style::CGColorRef` path downstream code already uses
// keeps resolving. See `backend_apple_core::cg` for why the encodings matter.
pub use backend_apple_core::cg::{CGColorRef, CGPathRef};

// Box shadows: the placement decision and every CALayer-level step are shared
// with macOS so the two Apple backends can't drift (Rule #7). This file
// contributes only the UIKit half — `view.layer` and `Color → CGColor`.
use backend_apple_core::shadow::{shadow_placement, ShadowPlacement};
use backend_apple_core::shadow_layer;
use backend_apple_core::border::BorderRoute;
use backend_apple_core::border_dash_layer::{self, Piece};

// `parse_color` lives in `backend_apple_core::color` now — same
// signature, same semantics. Re-exported here so the iOS-core
// public surface stays unchanged for downstream callers.
pub use backend_apple_core::color::parse_color;

pub fn color_to_uicolor(color: &Color) -> Retained<UIColor> {
    let (r, g, b, a) = parse_color(&color.0);
    unsafe { UIColor::colorWithRed_green_blue_alpha(r, g, b, a) }
}

pub fn length_to_px(len: &Length) -> CGFloat {
    match len {
        Length::Px(v) => *v as CGFloat,
        Length::Percent(_) => 0.0,
        // Neither resolves to a px length here: `Auto` defers to layout,
        // and `Full` is the corner-radius pill, which
        // `requested_corner_radius_px` handles on its own path.
        // Viewport units arrive resolved to `Px` (`runtime_vocabulary::viewport_units`).
        Length::Auto | Length::Full | Length::FitContent | Length::Vw(_) | Length::Vh(_) | Length::Vmin(_) | Length::Vmax(_) | Length::Dvh(_) | Length::Svh(_) | Length::Lvh(_) => 0.0,
    }
}

pub fn font_weight_to_uikit(weight: runtime_shared::FontWeight) -> CGFloat {
    match weight {
        runtime_shared::FontWeight::Thin => -0.6,
        runtime_shared::FontWeight::ExtraLight => -0.5,
        runtime_shared::FontWeight::Light => -0.4,
        runtime_shared::FontWeight::Normal => 0.0,
        runtime_shared::FontWeight::Medium => 0.23,
        runtime_shared::FontWeight::SemiBold => 0.3,
        runtime_shared::FontWeight::Bold => 0.4,
        runtime_shared::FontWeight::ExtraBold => 0.56,
        runtime_shared::FontWeight::Black => 0.62,
    }
}

/// Pick the transition to use for a property change. With the
/// active-theme concept gone, the only source of a transition is the
/// stylesheet's per-property `Transition` field — explicit opt-in.
/// Snap by default.
fn effective_transition(
    explicit: Option<&runtime_shared::Transition>,
) -> Option<runtime_shared::Transition> {
    explicit.copied()
}

/// The `UIViewAnimationOptions` mask for `easing`. Kept so the removal is
/// not a breaking change; it now returns the shared mask, which keeps the
/// animating view touchable (the fix that removed it — see
/// [`crate::uiview_animation`]).
#[deprecated(note = "use `backend_ios_core::uiview_animation::animation_options`")]
pub fn easing_to_options(easing: &runtime_shared::Easing) -> u64 {
    crate::uiview_animation::animation_options(*easing)
}

/// Run property changes inside a UIView animation, on `transition`'s own
/// curve. `changes` has run by the time this returns: the model values are
/// the final ones and the compositor draws the way there. The view stays
/// touchable while it animates — see [`crate::uiview_animation`].
pub fn animate(transition: &runtime_shared::Transition, changes: Rc<dyn Fn()>) {
    let duration = transition.duration_ms as CGFloat / 1000.0;
    let in_block = changes.clone();
    let block = ConcreteBlock::new(move || {
        // `changes` is author/style-supplied work that runs synchronously
        // inside UIKit's animation call — an ObjC
        // frame. A panic propagating out of this block is UB on the FFI
        // boundary. catch_unwind + abort (crash-loud, mirroring
        // `render_loop.rs`) so the panic surfaces at its real site
        // instead of corrupting the UIKit animation machinery.
        backend_apple_core::crash::abort_on_panic("UIView animation block", || {
            in_block();
        });
    });
    let block = block.copy();
    match crate::uiview_animation::timing(transition) {
        Timing::Options(options) => {
            let nil: *const NSObject = std::ptr::null();
            unsafe {
                let _: () = msg_send![
                    objc2::class!(UIView),
                    animateWithDuration: duration,
                    delay: 0.0 as CGFloat,
                    options: options,
                    animations: &*block,
                    completion: nil
                ];
            }
        }
        Timing::ControlPoints([x1, y1, x2, y2]) => {
            // Inside `performWithoutAnimation:` the block form snaps, and
            // that must hold for this one too.
            let enabled: bool = unsafe { msg_send![objc2::class!(UIView), areAnimationsEnabled] };
            if !enabled {
                changes();
                return;
            }
            let p1 = CGPoint::new(x1 as CGFloat, y1 as CGFloat);
            let p2 = CGPoint::new(x2 as CGFloat, y2 as CGFloat);
            unsafe {
                let curve: Retained<NSObject> = msg_send_id![
                    msg_send_id![objc2::class!(UICubicTimingParameters), alloc],
                    initWithControlPoint1: p1,
                    controlPoint2: p2
                ];
                // UIKit keeps a running animator alive until it finishes.
                let animator: Retained<NSObject> = msg_send_id![
                    msg_send_id![objc2::class!(UIViewPropertyAnimator), alloc],
                    initWithDuration: duration,
                    timingParameters: &*curve
                ];
                let _: () = msg_send![&animator, setUserInteractionEnabled: true];
                let _: () = msg_send![&animator, addAnimations: &*block];
                let _: () = msg_send![&animator, startAnimation];
            }
        }
    }
}

/// Install (or refresh) a `CAGradientLayer` sublayer that fills `view`'s
/// bounds with `gradient`. The sublayer is named `idealyst_gradient`, so
/// the next apply replaces it instead of stacking another.
/// Returns `(layer, stops)` so the caller can stash the layer
/// reference and the stops on its per-node state. Per-frame
/// `GradientStopColor` writes (in the mobile crate's
/// `set_animated_color` handler) then go through
/// [`update_gradient_stop`], which overwrites authored stop `idx` and
/// rewrites the layer's `colors` and `locations` without rebuilding the
/// sublayer or walking the view's sublayer list.
///
/// CAGradientLayer mixes straight alpha, so the layer is handed the
/// CSS-premultiplied rewrite of the stops (`runtime_shared::gradient`):
/// a fade from `transparent` keeps its colour instead of greying.
///
/// Returns `None` if the input gradient is `None` — callers can
/// use that to clear stored state.
pub fn install_gradient_stops(
    view: &UIView,
    gradient: Option<&runtime_shared::Gradient>,
) -> Option<(Retained<NSObject>, GradientStops)> {
    let g = gradient?;
    let layer: Retained<NSObject> = unsafe { msg_send_id![view, layer] };
    let is_metal_view: bool = unsafe {
        msg_send![&layer, isKindOfClass: objc2::class!(CAMetalLayer)]
    };
    if is_metal_view {
        return None;
    }
    build_gradient_layer(view, &layer, g)
}

/// [`install_gradient_stops`] for callers that hold the stops as one
/// sRGB colour per authored stop, paired with
/// [`set_animated_gradient_stop`].
///
/// The layer is painted from the CSS rewrite all the same, so these
/// callers get the premultiplied mix too. The rewrite can paint more
/// stops than were authored, and the colour list alone cannot rebuild it,
/// so the authored offsets are kept on the layer (CALayer accepts any
/// key-value-coding key) and [`set_animated_gradient_stop`] rebuilds the
/// rewrite from them and the caller's colours, writing `colors` and
/// `locations` together. Building this layer from the straight stops
/// instead would keep the two consistent too, but would keep the grey
/// fade for every app still on this pair.
#[deprecated(note = "use `install_gradient_stops` with `update_gradient_stop`")]
pub fn install_gradient(
    view: &UIView,
    gradient: Option<&runtime_shared::Gradient>,
) -> Option<(Retained<NSObject>, Vec<[f32; 4]>)> {
    let (gradient_layer, stops) = install_gradient_stops(view, gradient)?;
    unsafe {
        let offsets: Retained<NSObject> =
            msg_send_id![objc2::class!(NSMutableArray), array];
        for &(offset, _) in stops.authored() {
            let n: Retained<NSObject> =
                msg_send_id![objc2::class!(NSNumber), numberWithDouble: offset as f64];
            let _: () = msg_send![&offsets, addObject: &*n];
        }
        let key = objc2_foundation::NSString::from_str(AUTHORED_OFFSETS_KEY);
        let _: () = msg_send![&gradient_layer, setValue: &*offsets, forKey: &*key];
    }
    let colors = stops.authored().iter().map(|&(_, c)| c).collect();
    Some((gradient_layer, colors))
}

/// Where [`install_gradient`] keeps a layer's authored stop offsets
/// (an NSArray of NSNumber) for [`set_animated_gradient_stop`].
const AUTHORED_OFFSETS_KEY: &str = "idealystAuthoredLocations";

/// Remove the gradient sublayer a style has dropped.
pub fn remove_gradient(view: &UIView) {
    let layer: Retained<NSObject> = unsafe { msg_send_id![view, layer] };
    backend_apple_core::sublayers::remove_named_sublayers(&layer, "idealyst_gradient");
}

/// Per-frame writer for `AnimProp::GradientStopColor(idx)`. Updates
/// authored stop `idx` and re-applies `colors` and `locations` on the
/// stored gradient layer — no layer walk, no sublayer rebuild.
/// (Locations too: the CSS rewrite can change how many stops the
/// layer paints.)
///
/// Quietly no-ops if `idx` is out of range. Out-of-range writes
/// happen when authors animate a stop that doesn't exist (typo or
/// mid-build state); the AV system can't catch this statically.
pub fn update_gradient_stop(
    layer: &NSObject,
    stops: &mut GradientStops,
    idx: usize,
    value: [f32; 4],
) {
    if stops.set_color(idx, value) {
        write_stops_on_layer(layer, stops);
    }
}

/// [`update_gradient_stop`] for a layer from [`install_gradient`]:
/// `stops` is the colour list that install returned. Rebuilds the CSS
/// rewrite from those colours and the offsets install kept on the layer
/// (see [`install_gradient`]), so `colors` and `locations` stay the same
/// length.
///
/// Quietly no-ops if `idx` is out of range, and leaves the layer alone
/// if `stops` is not the list install returned for it (its length does
/// not match the kept offsets).
#[deprecated(note = "use `install_gradient_stops` with `update_gradient_stop`")]
pub fn set_animated_gradient_stop(
    layer: &NSObject,
    stops: &mut Vec<[f32; 4]>,
    idx: usize,
    value: [f32; 4],
) {
    if idx >= stops.len() {
        return;
    }
    stops[idx] = value;
    let offsets = authored_offsets(layer);
    if let Some(rebuilt) = crate::legacy_gradient::rebuild(&offsets, stops) {
        write_stops_on_layer(layer, &rebuilt);
    }
}

/// The offsets [`install_gradient`] kept on `layer`; empty when it kept
/// none.
fn authored_offsets(layer: &NSObject) -> Vec<f32> {
    unsafe {
        let key = objc2_foundation::NSString::from_str(AUTHORED_OFFSETS_KEY);
        let arr: Option<Retained<NSObject>> = msg_send_id![layer, valueForKey: &*key];
        let Some(arr) = arr else {
            return Vec::new();
        };
        let count: usize = msg_send![&arr, count];
        (0..count)
            .map(|i| {
                let n: Retained<NSObject> = msg_send_id![&arr, objectAtIndex: i];
                let v: f64 = msg_send![&n, doubleValue];
                v as f32
            })
            .collect()
    }
}

fn build_gradient_layer(
    view: &UIView,
    layer: &NSObject,
    g: &runtime_shared::Gradient,
) -> Option<(Retained<NSObject>, GradientStops)> {
    // Remove any previously-installed `idealyst_gradient` sublayer
    // so a re-apply doesn't stack layers. Two-phase (see
    // `backend_apple_core::sublayers`): `sublayers` is a live array.
    backend_apple_core::sublayers::remove_named_sublayers(layer, "idealyst_gradient");

    // Sort stops by ascending offset, then snapshot the resolved
    // sRGB colors so the caller can keep mutating them per frame.
    let mut stops = g.stops.clone();
    stops.sort_by(|a, b| {
        a.offset.partial_cmp(&b.offset).unwrap_or(std::cmp::Ordering::Equal)
    });
    let stops = GradientStops::new(
        stops.iter().map(|s| (s.offset.clamp(0.0, 1.0), color_to_srgb(&s.color.resolve()))).collect(),
    );

    let gradient_class = objc2::class!(CAGradientLayer);
    let gradient_layer: Retained<NSObject> =
        unsafe { msg_send_id![gradient_class, layer] };

    write_stops_on_layer(&gradient_layer, &stops);

    // Linear vs. radial setup.
    match g.kind {
        runtime_shared::GradientKind::Linear { angle_deg } => {
            // Convert the framework's CSS-style angle (0° = bottom→top,
            // clockwise) into CAGradientLayer start/end points in
            // unit-square coords (0,0 = top-left, 1,1 = bottom-right).
            let theta_rad = (angle_deg as f64).to_radians();
            let dx = theta_rad.sin();
            let dy = -theta_rad.cos();
            let start = objc2_foundation::CGPoint {
                x: 0.5 - dx * 0.5,
                y: 0.5 - dy * 0.5,
            };
            let end = objc2_foundation::CGPoint {
                x: 0.5 + dx * 0.5,
                y: 0.5 + dy * 0.5,
            };
            let axial = objc2_foundation::NSString::from_str("axial");
            let _: () = unsafe { msg_send![&gradient_layer, setType: &*axial] };
            let _: () = unsafe { msg_send![&gradient_layer, setStartPoint: start] };
            let _: () = unsafe { msg_send![&gradient_layer, setEndPoint: end] };
        }
        runtime_shared::GradientKind::Radial { center, radius, extent } => {
            // CAGradientLayer's `radial` type uses `startPoint` as
            // the center and `endPoint` as a point at the outermost
            // stop. The gradient is parametrised elliptically with
            // unit-square semi-axes equal to `endPoint - startPoint`.
            // In pixel space the semi-axes scale by W and H
            // independently, so the same unit-square offset produces
            // an ellipse stretched to the view's aspect ratio.
            //
            // For `ClosestSide` we want the offset-1.0 contour to
            // reach the closest-edge midpoint — semi-axes
            // (radius*0.5, radius*0.5) in unit-square coords. At
            // `radius: 1.0` the ellipse passes through all four edge
            // midpoints in unit-square (which is also the closest
            // pixel edge midpoint when the box is square; on
            // non-square boxes both axes match an inscribed ellipse
            // — a slight asymmetry that matches CSS's default
            // "ellipse closest-side" sizing).
            //
            // For `FarthestCorner` we want the offset-1.0 contour
            // to pass through all four corners. Setting the
            // unit-square semi-axes to `radius*0.707` makes that
            // happen for *any* aspect ratio:
            //     t at corner = √((0.5/0.707)² + (0.5/0.707)²)
            //                 = √(0.5 + 0.5) = 1.0
            // — corners always land at the last stop, edge
            // midpoints land at 0.707. Same shape CSS produces with
            // `radial-gradient(ellipse farthest-corner, ...)`.
            let radial = objc2_foundation::NSString::from_str("radial");
            let _: () = unsafe { msg_send![&gradient_layer, setType: &*radial] };
            let start = objc2_foundation::CGPoint {
                x: center.0 as f64,
                y: center.1 as f64,
            };
            let axis_offset = match extent {
                runtime_shared::RadialExtent::ClosestSide => radius * 0.5,
                runtime_shared::RadialExtent::FarthestCorner => radius * std::f32::consts::FRAC_1_SQRT_2,
            };
            let end = objc2_foundation::CGPoint {
                x: (center.0 + axis_offset) as f64,
                y: (center.1 + axis_offset) as f64,
            };
            let _: () = unsafe { msg_send![&gradient_layer, setStartPoint: start] };
            let _: () = unsafe { msg_send![&gradient_layer, setEndPoint: end] };
        }
    }

    // Tag with a name so the iOS backend's layout pass can find this
    // sublayer later (and resize its frame to match the parent view's
    // bounds — see `imp/mod.rs::sync_gradient_sublayer`). CALayer's
    // `autoresizingMask` is documented on iOS but in practice doesn't
    // auto-resize sublayers without a `CAConstraintLayoutManager`, so
    // we drive the resize explicitly.
    let marker = objc2_foundation::NSString::from_str("idealyst_gradient");
    let _: () = unsafe { msg_send![&gradient_layer, setName: &*marker] };

    // Set the initial frame to the view's current bounds (typically
    // 0×0 at apply-time — Taffy resizes the view later, and the
    // layout pass mirrors that resize onto this sublayer).
    let bounds: objc2_foundation::CGRect = unsafe { msg_send![view, bounds] };
    let _: () = unsafe { msg_send![&gradient_layer, setFrame: bounds] };
    let _: () = unsafe { msg_send![&gradient_layer, setNeedsDisplayOnBoundsChange: true] };

    // A sublayer takes no shape from its parent without a mask, and web's gradient
    // is the rounded box's own background.
    let radius: CGFloat = unsafe { msg_send![layer, cornerRadius] };
    let _: () = unsafe { msg_send![&gradient_layer, setCornerRadius: radius] };

    // Insert at index 0 — below any author-managed sublayers but
    // above the view's solid `backgroundColor` fill.
    let _: () =
        unsafe { msg_send![layer, insertSublayer: &*gradient_layer, atIndex: 0u32] };

    Some((gradient_layer, stops))
}

/// Write the painted (CSS-rewritten) stops onto the layer: `colors`
/// (NSArray of CGColorRef) and `locations` (NSArray of NSNumber).
fn write_stops_on_layer(layer: &NSObject, stops: &GradientStops) {
    let painted = stops.painted();
    unsafe {
        let arr: Retained<NSObject> =
            msg_send_id![objc2::class!(NSMutableArray), array];
        for &(_, c) in painted {
            let ui = srgb_to_uicolor(c);
            let cg: CGColorRef = msg_send![&ui, CGColor];
            // CGColorRef is a CFTypeRef pointer; the array wants an
            // Objective-C `id`. Cast through `*mut NSObject` so the
            // `msg_send!` debug encoding check sees `@` instead of
            // `^v` — Cocoa bridges CGColor as id-shaped at runtime,
            // but the static encoding check doesn't know that.
            let id_ptr = cg.0 as *mut NSObject;
            let _: () = msg_send![&arr, addObject: id_ptr];
        }
        let _: () = msg_send![layer, setColors: &*arr];

        let locations: Retained<NSObject> =
            msg_send_id![objc2::class!(NSMutableArray), array];
        for &(offset, _) in painted {
            let n: Retained<NSObject> =
                msg_send_id![objc2::class!(NSNumber), numberWithDouble: offset as f64];
            let _: () = msg_send![&locations, addObject: &*n];
        }
        let _: () = msg_send![layer, setLocations: &*locations];
    }
}

/// Resolve a `runtime_shared::Color` to sRGB `[r, g, b, a]` in
/// `0..=1`. Mirrors `color_to_uicolor`'s parsing but skips the
/// UIColor construction — useful for caching colors in animation
/// state and rebuilding the UIColor on each apply.
fn color_to_srgb(color: &Color) -> [f32; 4] {
    runtime_shared::color::parse_or(&color.0, runtime_shared::color::Rgba::BLACK).to_srgb_f32()
}

/// Inverse of `color_to_srgb`: build a `UIColor` from sRGB floats.
/// Used by `write_stops_on_layer` on every write to convert the
/// stored stop color back into a CGColor for the layer.
fn srgb_to_uicolor(c: [f32; 4]) -> Retained<UIColor> {
    unsafe {
        UIColor::colorWithRed_green_blue_alpha(
            c[0] as CGFloat,
            c[1] as CGFloat,
            c[2] as CGFloat,
            c[3] as CGFloat,
        )
    }
}

/// Sync a view's `cornerRadius` against its current bounds. Called
/// from the iOS backend's layout pass — `apply_style_to_view` clamps
/// against `style.width` / `style.height` when they're explicit
/// pixels, but for percentage-sized views the px values aren't known
/// until layout completes. In that case we stash the requested
/// radius as an associated value on the layer and re-apply it here
/// with a proper clamp.
///
/// UIKit's `cornerRadius` is NOT clamped to the layer's bounds —
/// setting it above `min(W, H) / 2` renders nothing at all, so this
/// clamp is mandatory for the CSS-idiomatic `border-radius: 999px`
/// (a.k.a. "make it a circle") to work for percent-sized views.
pub fn sync_corner_radius(view: &UIView) {
    unsafe {
        let layer: Retained<NSObject> = msg_send_id![view, layer];
        // Read the stashed requested radius (set by apply_style when
        // it couldn't clamp). `valueForKey:` returns nil for missing
        // associations.
        let key = objc2_foundation::NSString::from_str(backend_apple_core::style_reset::REQUESTED_CORNER_RADIUS_KEY);
        let value_ptr: *mut NSObject = msg_send![&layer, valueForKey: &*key];
        if value_ptr.is_null() {
            return;
        }
        let value: &NSObject = &*value_ptr;
        let requested: f64 = msg_send![value, doubleValue];
        if requested <= 0.0 {
            return;
        }
        let bounds: objc2_foundation::CGRect = msg_send![view, bounds];
        let half_w = bounds.size.width / 2.0;
        let half_h = bounds.size.height / 2.0;
        let cap = half_w.min(half_h);
        let effective = requested.min(cap.max(0.0));
        let _: () = msg_send![&layer, setCornerRadius: effective];
        backend_apple_core::sublayers::round_named_sublayers(&layer, "idealyst_gradient", effective);
    }
}

/// Run `f` with the authored shadow as CALayer values, or `None` when the style
/// has none. UIKit contributes only the `Color → CGColor` conversion; the
/// property writes, the tween and the CSS-blur → `shadowRadius` halving are
/// shared with macOS. A closure rather than a return value: the `CGColor`
/// belongs to the `UIColor`, which must outlive every use of it.
///
/// Note there is no flipped-ness question on iOS: `UIView` is always y-down, so
/// `Shadow`'s web-semantics `+y` (cast DOWNWARD) passes through unchanged. The
/// macOS twin has to branch on `isFlipped`; see `backend_macos::imp::shadow`.
fn with_shadow<R>(style: &StyleRules, f: impl FnOnce(Option<(CGColorRef, CGSize, f32)>) -> R) -> R {
    let Some(shadow) = &style.shadow else { return f(None) };
    let shadow_color = color_to_uicolor(&shadow.color.resolve());
    let cg: CGColorRef = unsafe { msg_send![&shadow_color, CGColor] };
    let offset = CGSize {
        width: shadow.x as CGFloat,
        height: shadow.y as CGFloat,
    };
    f(Some((cg, offset, shadow.blur)))
}

/// Re-trace the box shadow against the view's current bounds and corner radius,
/// and keep any sibling shadow layer parented, positioned and pathed.
///
/// Must be re-run on every bounds change: the `shadowPath` is in layer
/// coordinates and does not track a resize, and the sibling is positioned in
/// the parent's coordinate space. The layout pass does that right after it
/// writes the new bounds, alongside [`sync_corner_radius`] — which must run
/// FIRST so the path follows the final clamped curve.
///
/// Both halves are no-ops for a view without a box shadow, so the layout pass
/// calls this blindly. In particular a `text_shadow` on a label deliberately
/// takes the GLYPH silhouette and is never marked, so it is left alone —
/// forcing a rectangular path there would paint a solid block behind the text.
pub fn sync_shadow_path(view: &UIView) {
    let layer: Retained<NSObject> = unsafe { msg_send_id![view, layer] };
    shadow_layer::sync_own_shadow_path(&layer);
    shadow_layer::sync_sibling(&layer);
}

/// Re-trace a dashed / dotted border against the view's current bounds and
/// corner radius. No-op for a view without one, so the layout pass calls it
/// blindly.
///
/// Same slot and same reason as [`sync_shadow_path`]: the `CAShapeLayer` path
/// is in layer coordinates and does not follow a resize, the dash pattern is
/// fitted to the perimeter so it must be re-fitted too, and a percent /
/// `Length::Full` radius only has its final value after [`sync_corner_radius`]
/// — which must run FIRST.
pub fn sync_border_dash(view: &UIView) {
    let layer: Retained<NSObject> = unsafe { msg_send_id![view, layer] };
    border_dash_layer::sync(&layer);
}

/// Unparent a view's sibling shadow layer as the view leaves its parent.
///
/// **Required on every removal path.** A clipped view's drop shadow lives on a
/// layer in the *parent's* layer (see [`backend_apple_core::shadow`]), so
/// `removeFromSuperview` alone would leave it painting where the card used to
/// be. Removing an *ancestor* needs no call: the sibling sits inside that
/// ancestor's subtree and goes with it. The handle survives, so a reparent
/// (remove + insert) re-attaches the same layer on the next layout.
pub fn detach_shadow_sibling(view: &UIView) {
    let layer: Retained<NSObject> = unsafe { msg_send_id![view, layer] };
    shadow_layer::detach_sibling(&layer);
}

/// Sync a view's `idealyst_gradient` CAGradientLayer (if present) to
/// the view's current bounds. Called from the iOS backend's layout
/// pass — every view has its bounds rewritten by Taffy after build,
/// but `CALayer.autoresizingMask` doesn't drive automatic sublayer
/// resizing on iOS in practice, so the layout pass mirrors the
/// resize explicitly. No-op for views with no gradient sublayer.
pub fn sync_gradient_sublayer(view: &UIView) {
    unsafe {
        let layer: Retained<NSObject> = msg_send_id![view, layer];
        let sublayers_ptr: *mut NSObject = msg_send![&layer, sublayers];
        if sublayers_ptr.is_null() {
            return;
        }
        let count: usize = msg_send![sublayers_ptr, count];
        if count == 0 {
            return;
        }
        for i in 0..count {
            let sub_ptr: *mut NSObject = msg_send![sublayers_ptr, objectAtIndex: i];
            if sub_ptr.is_null() {
                continue;
            }
            let name_ptr: *mut objc2_foundation::NSString = msg_send![sub_ptr, name];
            if name_ptr.is_null() {
                continue;
            }
            let name_ref = &*name_ptr;
            if name_ref.to_string() == "idealyst_gradient" {
                // Same disabled-actions requirement as the icon sync
                // below: a CAGradientLayer the backend inserted has no
                // view delegate, so an unguarded `setFrame` eases the
                // gradient open from its 0x0 apply-style size over the
                // first layout instead of simply being the right size.
                let _guard =
                    backend_apple_core::implicit_animations::NoImplicitAnimations::begin();
                let bounds: objc2_foundation::CGRect = msg_send![view, bounds];
                let _: () = msg_send![sub_ptr, setFrame: bounds];
            }
        }
    }
}

/// Center (and scale-to-fit) a view's `idealyst_icon` CAShapeLayer
/// within the view's current bounds. Called from the layout pass for
/// the same reason as [`sync_gradient_sublayer`]: the icon's shape layer
/// is built at a fixed 24×24 top-left origin, but flex layout may size
/// the icon view larger than the glyph (cross-axis stretch in a row, or
/// centered inside a bigger pressable like a menu button). Without this
/// the glyph hugs the top-left corner instead of sitting centered.
///
/// The layer keeps its 24×24 path-space `bounds`; we move its `position`
/// to the view center (anchorPoint is the default 0.5,0.5) so the glyph
/// sits centered no matter how flex sized the icon view. No-op for views
/// with no icon sublayer or zero bounds (pre-layout).
pub fn sync_icon_sublayer(view: &UIView) {
    unsafe {
        let bounds: CGRect = msg_send![view, bounds];
        let (w, h) = (bounds.size.width, bounds.size.height);
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        let layer: Retained<NSObject> = msg_send_id![view, layer];
        let sublayers_ptr: *mut NSObject = msg_send![&layer, sublayers];
        if sublayers_ptr.is_null() {
            return;
        }
        let count: usize = msg_send![sublayers_ptr, count];
        for i in 0..count {
            let sub_ptr: *mut NSObject = msg_send![sublayers_ptr, objectAtIndex: i];
            if sub_ptr.is_null() {
                continue;
            }
            let name_ptr: *mut objc2_foundation::NSString = msg_send![sub_ptr, name];
            if name_ptr.is_null() {
                continue;
            }
            if (&*name_ptr).to_string() != "idealyst_icon" {
                continue;
            }
            // Scale the baked glyph to the box, then centre it.
            //
            // The path is built once at ICON_NATURAL x ICON_NATURAL
            // (`icon::create_icon` is not even passed a size), so without a
            // layer transform `Icon(size = N)` painted a 24 px glyph inside
            // an N-px box — too small in a 32 px button, overflowing a 16 px
            // one. macOS scales its icons exactly this way.
            let scale = icon_scale(w, h);

            // Skip when the scale already matches. Position and bounds
            // depend only on the (unchanged) box, so a matching scale means
            // the layer is already correct — which makes an ordinary
            // re-render (a colour change, a sibling's text reflow) touch
            // this layer zero times.
            let current: CATransform3D = msg_send![sub_ptr, transform];
            if (current.scale_factor() - scale).abs() < 1e-3 {
                continue;
            }

            // Inside a disabled-actions transaction: this is a CAShapeLayer
            // the backend inserted itself, so it has no view delegate to
            // veto CoreAnimation's default action, and `position`, `bounds`
            // and `transform` are all animatable. Unguarded, the first
            // layout pass — which is where the glyph gets its real centre
            // and scale — EASES the icon into place over ~0.25 s, so every
            // icon on a screen visibly slides and grows on first render.
            let _guard = backend_apple_core::implicit_animations::NoImplicitAnimations::begin();
            // Keep the layer in 24x24 path space and let the transform do
            // the sizing: rewriting `bounds` to the box instead would leave
            // the path drawn at its baked size in a bigger coordinate
            // space, which moves the glyph without resizing it.
            let _: () = msg_send![sub_ptr, setAnchorPoint: CGPoint { x: 0.5, y: 0.5 }];
            let _: () = msg_send![
                sub_ptr,
                setBounds: CGRect {
                    origin: CGPoint { x: 0.0, y: 0.0 },
                    size: CGSize { width: ICON_NATURAL, height: ICON_NATURAL },
                }
            ];
            let center = CGPoint { x: w / 2.0, y: h / 2.0 };
            let _: () = msg_send![sub_ptr, setPosition: center];
            let _: () = msg_send![sub_ptr, setTransform: CATransform3D::scale(scale)];
        }
    }
}

pub fn apply_style_to_view(view: &UIView, style: &StyleRules) {
    let _t = phase_record::scope("apply_style_to_view");
    // Background color -- skip for Metal-backed views
    let layer: Retained<NSObject> = unsafe { msg_send_id![view, layer] };
    let is_metal_view: bool = unsafe {
        msg_send![&layer, isKindOfClass: objc2::class!(CAMetalLayer)]
    };
    if let Some(bg) = &style.background {
        if !is_metal_view {
            // `.resolve()` reads through the per-token registry and
            // subscribes the enclosing apply-style Effect to the
            // referenced token's signal. Token swaps re-fire only the
            // nodes that referenced the changed token.
            let bg_val = bg.resolve();
            let c = color_to_uicolor(&bg_val);
            // Choose between snap, per-component CSS transition, or
            // the global theme-transition default. The
            // `effective_transition` helper handles the precedence:
            // explicit > theme > snap.
            match effective_transition(style.background_transition.as_ref()) {
                Some(trans) => {
                    let view_ref: Retained<UIView> = unsafe {
                        Retained::retain(view as *const UIView as *mut UIView).unwrap()
                    };
                    let c2 = c.clone();
                    animate(&trans, Rc::new(move || {
                        view_ref.setBackgroundColor(Some(&c2));
                    }));
                }
                None => {
                    view.setBackgroundColor(Some(&c));
                }
            }
        }
    } else if !is_metal_view {
        // ABSENT means transparent, and saying so is the whole point.
        //
        // Without this branch a background is only ever WRITTEN, never
        // withdrawn: a view whose newly resolved rules no longer carry
        // one keeps whatever colour it was last given. Web cannot have
        // this bug — a class swap takes the old rule with it — so the
        // two backends disagreed about what "no background" means.
        //
        // It shows up wherever a variant paints and its sibling does
        // not. CrewForge's schedule: selecting a cell paints
        // `primary.soft_bg`, deselecting resolves NO background at all,
        // and the tint stayed until the cell was recycled. Weekend
        // cells looked fine and were the tell — their `fill` variant
        // declares a background of its own, so something was always
        // written back over the selection.
        //
        // Reset to an EXPLICIT clear, never `nil`. They are not the
        // same thing: `nil` means "no colour of my own", and several
        // UIKit control classes answer that by drawing the OS default
        // — `systemBackground`, which is near-black in dark mode. That
        // is the same failure `effective_input_background` exists to
        // prevent for text controls (see `style_diff`'s
        // `regression_absent_input_background_uses_theme_surface_not_os_default`),
        // and passing `nil` here reproduced it across the whole app:
        // every text node came back with a black box behind it.
        //
        // `clearColor` is unambiguous — transparent, whatever the class.
        let clear = unsafe { objc2_ui_kit::UIColor::clearColor() };
        view.setBackgroundColor(Some(&clear));
    }

    // Gradient is handled outside this function — the mobile (and TV)
    // crates orchestrate it because they own the per-node state map
    // that the per-frame `set_animated_color(GradientStopColor)` path
    // needs to reach. See `install_gradient_stops` above.

    // Flex direction, gap, justify_content, align_items, etc. are
    // ALL handled by Taffy now. They flow through
    // `LayoutTree::set_style` → Taffy's flex engine → frame
    // assignment via `apply_frames`. We deliberately do NOT forward
    // them to any UIView property: UIStackView's own constraints
    // would conflict with Taffy's
    // frame writes (UISV-canvas-connection forces sizes Taffy didn't
    // choose). The framework's flex semantics live entirely in
    // runtime-layout.

    // Opacity is the caller's: `alpha` is one field for static and animated values,
    // and the caller holds the per-view state that tells them apart.

    // Corner radius. UIKit's `cornerRadius` is NOT clamped to the view's
    // dimensions, so the CSS-idiomatic `border-radius: 999px` ("make it a
    // circle") makes the layer render *nothing at all*. Clamping here and in
    // `sync_corner_radius` lets the idiom work the way authors expect.
    let radius = crate::style_diff::requested_corner_radius_px(style);
    if radius > 0.0 {
        // The clamp follows the size the view has
        // (`backend_apple_core::corner_radius`): live bounds once laid out,
        // the style's declared size before that, and with neither, deferred
        // to the layout pass.
        //
        // The requested value is stashed in every branch, so a resize (which
        // changes the frame and runs `sync_corner_radius`) re-clamps it.
        let px_cap = crate::style_diff::px_cap_from_style(style);
        let bounds: CGRect = unsafe { msg_send![view, bounds] };
        let bounds_min_half = {
            let m = bounds.size.width.min(bounds.size.height) / 2.0;
            if m > 0.0 { Some(m) } else { None }
        };

        // Stash the requested radius on the layer so `sync_corner_radius`
        // can re-clamp on a later resize, independent of which branch
        // we take below.
        let key = objc2_foundation::NSString::from_str(
            backend_apple_core::style_reset::REQUESTED_CORNER_RADIUS_KEY,
        );
        let cls = objc2::class!(NSNumber);
        let number: *mut NSObject = unsafe {
            msg_send![cls, numberWithDouble: radius]
        };
        let _: () = unsafe {
            msg_send![&layer, setValue: number, forKey: &*key]
        };

        match crate::style_diff::resolve_corner_radius(radius, px_cap, bounds_min_half) {
            crate::style_diff::CornerRadiusDecision::Apply(effective) => {
                let _: () = unsafe { msg_send![&layer, setCornerRadius: effective] };
            }
            crate::style_diff::CornerRadiusDecision::Defer(_) => {
                // Bounds still 0×0 and no px size. Set 0 in the
                // meantime so we don't render the "999 on a 0×0 view →
                // blank" state; `sync_corner_radius` clamps once Taffy
                // assigns a real frame.
                let _: () = unsafe { msg_send![&layer, setCornerRadius: 0.0_f64] };
            }
            crate::style_diff::CornerRadiusDecision::None => {}
        }
        // NOTE: we deliberately do NOT force `clipsToBounds` here.
        // `cornerRadius` alone already rounds the layer's background AND its
        // CALayer border stroke — the mask is only needed to clip CHILD
        // content, which CSS ties to `overflow`, not to `border-radius`. The
        // `Overflow` block below owns that decision, matching web (which emits
        // a bare `border-radius` and never pairs it with `overflow: hidden`)
        // and idea-ui's `Card`, which documents + tests the same default.
        // Forcing the mask here also cost a full OFFSCREEN RENDER PASS on
        // every rounded view with children. See `backend_apple_core::clip`.
    } else {
        backend_apple_core::style_reset::clear_requested_corner_radius(&layer);
    }

    // Border. The framework exposes a CSS-style per-side API
    // (`border_{top,right,bottom,left}_{width,color}`), but the two
    // rendering mechanisms available on UIKit have a sharp split:
    //
    //   * `CALayer.borderWidth`/`borderColor` strokes ONE uniform
    //     border that follows the layer's `cornerRadius` exactly —
    //     the stroke curves around rounded corners with no seams.
    //   * Per-side `UIView` bars can express asymmetric widths/colors,
    //     but each bar is a straight rectangle. With a corner radius
    //     the parent's `clipsToBounds` rounded-corner mask slices the
    //     ends off every bar, leaving notches/gaps at each corner —
    //     a straight bar can't trace a curve. See the regression test
    //     `backend_apple_core::border::regression_uniform_rounded_border_uses_calayer`.
    //
    // So: when the border is *uniform* (all four sides the same width
    // and the same effective color) route it through CALayer, which is
    // both simpler and the only path that renders rounded corners
    // cleanly. Fall back to per-side bars only for the genuinely
    // asymmetric case that CALayer can't represent.
    //
    // A dashed / dotted `border_style` can ride neither: `CALayer.borderWidth`
    // has no dash pattern and a bar is a filled rect. Those strokes go through
    // `backend_apple_core::border_dash_layer` (`CAShapeLayer`s along the
    // shared `runtime_shared::border_dash` geometry), keeping the same
    // uniform-loop / per-side split. The whole routing is the shared
    // `route_border` decision, so iOS and macOS cannot disagree (Rule #7).
    let widths = [
        style.border_top_width.as_ref().map(|t| t.resolve()).unwrap_or(0.0),
        style.border_right_width.as_ref().map(|t| t.resolve()).unwrap_or(0.0),
        style.border_bottom_width.as_ref().map(|t| t.resolve()).unwrap_or(0.0),
        style.border_left_width.as_ref().map(|t| t.resolve()).unwrap_or(0.0),
    ];
    let colors: [Option<Color>; 4] = [
        style.border_top_color.as_ref().map(|t| t.resolve()),
        style.border_right_color.as_ref().map(|t| t.resolve()),
        style.border_bottom_color.as_ref().map(|t| t.resolve()),
        style.border_left_color.as_ref().map(|t| t.resolve()),
    ];
    // Tear down any previous per-side border subviews so reapplies
    // (state overlays, theme swap) replace rather than stack them.
    remove_border_subviews(view);
    let route = backend_apple_core::border::route_border(style.border_style, widths, &colors);
    // Every route owns exactly one mechanism and clears the others, so a
    // reapply that switches dashed ↔ solid ↔ none leaves no ghost stroke:
    // the CALayer stroke is zeroed unless the route is `Layer`, the dash host
    // is removed unless the route is patterned, and the bars were torn down
    // above.
    if !matches!(route, BorderRoute::DashedLoop { .. } | BorderRoute::DashedSides { .. }) {
        border_dash_layer::remove(&layer);
    }
    match route {
        BorderRoute::None => {
            // No border requested — clear any CALayer stroke a prior apply
            // (or a `Card` SDK call touching the layer directly) may have
            // left, so it doesn't paint a ghost frame.
            let _: () = unsafe { msg_send![&layer, setBorderWidth: 0.0_f64] };
        }
        BorderRoute::Layer { width, color } => {
            // Uniform border → CALayer stroke. Follows `cornerRadius`
            // (set above, or synced later for percent-sized views)
            // with no corner seams.
            let ui_color = color_to_uicolor(&color);
            let cg: CGColorRef = unsafe { msg_send![&ui_color, CGColor] };
            if !cg.0.is_null() {
                let _: () = unsafe { msg_send![&layer, setBorderColor: cg] };
            }
            let _: () =
                unsafe { msg_send![&layer, setBorderWidth: width as f64] };
        }
        BorderRoute::Bars(sides) => {
            // Asymmetric border → per-side bars. Clear any CALayer
            // stroke a prior uniform apply may have left, then paint
            // each non-zero side. (Rounded corners with an asymmetric
            // border remain imperfect — the bars are straight — but
            // this case has no clean UIKit primitive and is vanishingly
            // rare; the common uniform card takes the branch above.)
            let _: () = unsafe { msg_send![&layer, setBorderWidth: 0.0_f64] };
            let parent_bounds: CGRect = unsafe { msg_send![view, bounds] };
            for (idx, side) in sides.iter().enumerate() {
                let Some((w, color)) = side else { continue };
                install_border_side(view, idx, *w as CGFloat, color, parent_bounds);
            }
        }
        BorderRoute::DashedLoop { style: pattern, width, color } => {
            // The patterned loop replaces the CALayer stroke — leaving
            // `borderWidth` set would paint a solid border under the dashes.
            let _: () = unsafe { msg_send![&layer, setBorderWidth: 0.0_f64] };
            let ui_color = color_to_uicolor(&color);
            let cg: CGColorRef = unsafe { msg_send![&ui_color, CGColor] };
            // UIKit is always y-down. `install` traces against the live
            // bounds + the `cornerRadius` resolved just above; a view that is
            // still 0×0 is re-traced by the layout pass (`sync_border_dash`).
            border_dash_layer::install(&layer, pattern, &[(Piece::Loop, width, cg)], true);
        }
        BorderRoute::DashedSides { style: pattern, sides } => {
            let _: () = unsafe { msg_send![&layer, setBorderWidth: 0.0_f64] };
            // Hold the UIColors until `install` has handed their CGColors to
            // the shape layers (which retain them): a `CGColor` borrowed from
            // a UIColor is only valid while that UIColor lives.
            let ui_colors: Vec<(usize, f32, Retained<UIColor>)> = sides
                .iter()
                .enumerate()
                .filter_map(|(i, s)| s.as_ref().map(|(w, c)| (i, *w, color_to_uicolor(c))))
                .collect();
            let pieces: Vec<(Piece, f32, CGColorRef)> = ui_colors
                .iter()
                .map(|(i, w, ui)| {
                    let cg: CGColorRef = unsafe { msg_send![&**ui, CGColor] };
                    (Piece::Side(*i), *w, cg)
                })
                .collect();
            border_dash_layer::install(&layer, pattern, &pieces, true);
        }
    }

    // Box shadow (`StyleRules.shadow`). Where it gets painted is the shared
    // `backend_apple_core::shadow` decision, and every layer-level step is the
    // shared `shadow_layer` implementation, so iOS and macOS cannot drift
    // (Rule #7).
    match shadow_placement(style, backend_apple_core::style_reset::natural_clip(&layer)) {
        ShadowPlacement::None => {
            // Clear anything a previous apply left, including its cached path.
            // Without this a reactively-removed shadow keeps painting AND keeps
            // costing its composite. (The `text_shadow` branch in
            // `apply_text_style` owns glyph shadows and is untouched: it never
            // sets the box-shadow marker.) A declared `shadow_transition`
            // fades it out instead.
            shadow_layer::apply_own_shadow(&layer, None, style.shadow_transition.as_ref());
            shadow_layer::drop_sibling(&layer);
        }
        ShadowPlacement::OwnLayer => {
            // A style may have flipped from clipped to unclipped; a leftover
            // sibling would double the shadow.
            shadow_layer::drop_sibling(&layer);
            with_shadow(style, |shadow| {
                shadow_layer::apply_own_shadow(&layer, shadow, style.shadow_transition.as_ref())
            });
            // `OwnLayer` means the view ends up unmasked: no `overflow:
            // hidden`, and no clip of its own (a scroll view's goes to
            // `Sibling`). The overflow branch below drops a clip an earlier
            // style installed.
            shadow_layer::sync_own_shadow_path(&layer);
        }
        ShadowPlacement::Sibling => {
            // `clipsToBounds` below would clip this view's own shadow away, so
            // the shadow moves to a peer layer in the parent that nothing masks.
            shadow_layer::clear_own_shadow(&layer);
            let sib = shadow_layer::ensure_sibling(&layer);
            with_shadow(style, |shadow| {
                if let Some((color, offset, blur)) = shadow {
                    shadow_layer::write_shadow_props(&sib, color, offset, blur);
                }
            });
            // Parents it if the view is already in the hierarchy; the layout
            // pass calls `sync_shadow_path` again once it has a real frame.
            shadow_layer::sync_sibling(&layer);
        }
    }

    // Padding is handled entirely by Taffy for container views
    // (writes into the node's `padding` Rect, which insets the
    // content area inside the view's frame). We don't forward to
    // setLayoutMargins because UIView's layoutMargins are only
    // consulted by UIStackView's `layoutMarginsRelativeArrangement`,
    // which this backend doesn't use.
    //
    // UILabel is the exception: it has no children to inset, so
    // Taffy padding would grow the label's outer frame without
    // pushing the glyphs in. `IdealystLabel` (backend-ios-mobile's
    // UILabel subclass) carries a per-side `textInsets` ivar that
    // its overridden `drawText(in:)` / `sizeThatFits:` honor; copy
    // the style's padding values into it via the obj-c runtime so
    // this `core` crate doesn't need to depend on the mobile crate.
    apply_text_insets_if_label(view, style);

    // Overflow → `clipsToBounds`. Routed through the shared
    // `backend_apple_core::clip` decision so iOS and macOS can't drift apart
    // again (Rule #7); see that module for why `border_radius` must NOT
    // promote this to "clip" (CSS semantics + an offscreen render pass per
    // rounded view).
    backend_apple_core::style_reset::apply_clip(&layer, backend_apple_core::clip::clips_to_bounds(style));

    // Width / height: owned entirely by Taffy. Authors' explicit
    // `width` / `height` flow through `LayoutTree::set_style` into Taffy's
    // `size`, then Taffy writes `view.frame` via `apply_frames`. We
    // do NOT install Auto Layout constraints here — the point of
    // Taffy layout is to make UIView's Auto Layout system
    // redundant for framework-managed views.
}

/// `color_animated`: an `AnimProp::ForegroundColor` owns the text colour, and
/// overrides the stylesheet as it does on web.
pub fn apply_text_style(
    view: &UIView,
    style: &StyleRules,
    is_label: bool,
    color_animated: bool,
    font_registry: &crate::font::FontRegistry,
) {
    // Text color: same precedence as background (explicit > theme
    // transition default > snap).
    //
    // For display text (labels, button titles — `is_label`), an ABSENT
    // color must NOT fall back to UIKit's default `labelColor`: that
    // color tracks the OS appearance and is *white* in dark mode, so an
    // app installing a light theme would show invisible white text over
    // a light surface on a dark-mode device (the ranking-option / mood-
    // chip bug). Instead we resolve the installed theme's `color-text`
    // token through the SAME `Tokenized<Color>::resolve()` path an
    // authored `color:` uses, so the value matches web + macOS exactly
    // (CLAUDE.md §7). Explicit colors still win — see
    // `style_diff::effective_text_color`. Editable widgets (TextField /
    // TextView, `is_label = false`) keep their native default until the
    // author sets a color.
    let resolved_color = if color_animated {
        None
    } else if is_label {
        Some(crate::style_diff::effective_text_color(style.color.as_ref()).resolve())
    } else {
        style.color.as_ref().map(|color| color.resolve())
    };
    if let Some(color_val) = resolved_color {
        let c = color_to_uicolor(&color_val);
        match effective_transition(style.color_transition.as_ref()) {
            Some(trans) => {
                let view_ref: Retained<UIView> = unsafe {
                    Retained::retain(view as *const UIView as *mut UIView).unwrap()
                };
                animate(&trans, Rc::new(move || {
                    let _: () = unsafe { msg_send![&view_ref, setTextColor: &*c] };
                }));
            }
            None => {
                let _: () = unsafe { msg_send![view, setTextColor: &*c] };
            }
        }
    }

    // Font: family + weight + style + size through `styled_uifont` (the
    // registry first, else the weighted system font, then italic). A view no typography knob has reached keeps its
    // default font, and one a style has left goes back to it. Read from the view,
    // since a label, a field and a text view each have their own.
    let has_typography = style.font_family.is_some()
        || style.font_size.is_some()
        || style.font_weight.is_some()
        || style.font_style.is_some();
    if !has_typography {
        backend_apple_core::style_reset::restore_natural_font(view);
    } else {
        backend_apple_core::style_reset::remember_natural_font(view);
        let weight = style
            .font_weight
            .as_ref()
            .copied()
            .unwrap_or(runtime_shared::FontWeight::Normal);
        let fstyle = style
            .font_style
            .as_ref()
            .copied()
            .unwrap_or(runtime_shared::FontStyle::Normal);
        let size = match style.font_size.as_ref().map(|t| t.resolve()) {
            Some(len) => {
                let px = length_to_px(&len);
                if px > 0.0 { px } else { 17.0 as CGFloat }
            }
            None => 17.0 as CGFloat,
        };
        let font = crate::font::styled_uifont(
            font_registry,
            style.font_family.as_ref(),
            weight,
            fstyle,
            size,
        );
        let _: () = unsafe { msg_send![view, setFont: &*font] };
    }

    // Text alignment, on every apply so a style that drops it goes back to
    // natural. Only on a change: every restyle reaches here, and `UITextView`
    // re-attributes its whole text storage on a write.
    let align = crate::style_diff::ns_text_alignment(style.text_align);
    let current: isize = unsafe { msg_send![view, textAlignment] };
    if current != align {
        let _: () = unsafe { msg_send![view, setTextAlignment: align] };
    }

    // Line limit (UILabel only). Without `max_lines`: numberOfLines = 0
    // (unlimited) and lineBreakMode pinned to byWordWrapping so wrapping
    // happens instead of mid-line ellipsis when the assigned frame is a
    // hair narrower than the text wants (rounding off `sizeThatFits:`).
    // With `max_lines: n`: numberOfLines = n + byTruncatingTail — the
    // last permitted line ends in "…". Written on EVERY apply so a
    // restyle that drops the limit restores the unlimited defaults.
    // Taffy's measure_fn asks this label's `sizeThatFits:`, which honours
    // `numberOfLines`, so the measured height is capped at n lines (and
    // n = 1 measures one unwrapped line); `layout_affecting_key` carries
    // the limit so a change re-measures. See `style_diff::label_line_config`.
    if is_label {
        apply_label_line_config(view, style.max_lines);
    }

    // Glyph shadow — the `text_shadow` field (web `text-shadow`; the
    // framework converges the output, CLAUDE.md §7). A CALayer shadow on
    // the label's layer takes the glyph silhouette (the label's layer
    // content is drawn glyphs over a transparent background) — the same
    // mechanism macOS's `apply_text_shadow` uses. Cleared when absent so
    // a reactively-removed shadow actually turns off.
    let layer = unsafe { view.layer() };
    match &style.text_shadow {
        Some(sh) => {
            let shadow_color = color_to_uicolor(&sh.color.resolve());
            let cg: CGColorRef = unsafe { msg_send![&shadow_color, CGColor] };
            if !cg.0.is_null() {
                let _: () = unsafe { msg_send![&layer, setShadowColor: cg] };
            }
            let offset = CGSize { width: sh.x as CGFloat, height: sh.y as CGFloat };
            let _: () = unsafe { msg_send![&layer, setShadowOffset: offset] };
            let _: () = unsafe { msg_send![&layer, setShadowRadius: (sh.blur as CGFloat / 2.0)] };
            let _: () = unsafe { msg_send![&layer, setShadowOpacity: 1.0_f32] };
        }
        None => {
            let _: () = unsafe { msg_send![&layer, setShadowOpacity: 0.0_f32] };
        }
    }
}

/// Write [`crate::style_diff::label_line_config`] for `max_lines` onto a
/// UILabel (`numberOfLines` + `lineBreakMode`). Also called after a
/// styled-text label's `attributedText` is (re)built: assigning
/// `attributedText` re-derives the label's style properties from the
/// string's attributes at index 0, and the runs carry no paragraph style,
/// so the line break mode is re-asserted afterwards (setting it applies to
/// the whole attributed string).
///
/// A selectable `text` is a `UITextView`, which has no `numberOfLines` /
/// `lineBreakMode`: the same values go to its `textContainer`
/// (`maximumNumberOfLines` / `lineBreakMode`). Sending `setNumberOfLines:`
/// to it would raise an unrecognized-selector exception.
pub fn apply_label_line_config(view: &UIView, max_lines: Option<u32>) {
    let (lines, mode) = crate::style_diff::label_line_config(max_lines);
    let is_label: bool =
        unsafe { msg_send![view, respondsToSelector: objc2::sel!(setNumberOfLines:)] };
    if is_label {
        let _: () = unsafe { msg_send![view, setNumberOfLines: lines] };
        let _: () = unsafe { msg_send![view, setLineBreakMode: mode] };
        return;
    }
    let has_container: bool =
        unsafe { msg_send![view, respondsToSelector: objc2::sel!(textContainer)] };
    if has_container {
        let container: *mut objc2::runtime::AnyObject = unsafe { msg_send![view, textContainer] };
        if !container.is_null() {
            let max = lines as usize;
            let _: () = unsafe { msg_send![container, setMaximumNumberOfLines: max] };
            let _: () = unsafe { msg_send![container, setLineBreakMode: mode] };
        }
    }
}

/// Apply the theme-resolved background + text color to an editable text control
/// (UITextField / UITextView).
///
/// `apply_text_style(.., is_label = false)` deliberately leaves an editable
/// control's text color at its native default when no explicit `color:` is set
/// — but a native `systemBackground`/`labelColor` tracks the OS appearance and
/// is dark/white under dark mode, so a light-theme app's text input renders as
/// a near-black box with invisible text (the idea-ui `Textarea` bug). Editable
/// controls must follow the installed THEME, not the OS appearance, exactly
/// like display text (CLAUDE.md §7). This routes BOTH:
///
///   * background → explicit `style.background`, else theme `color-surface`;
///   * text color → explicit `style.color`,      else theme `color-text`;
///
/// through the SAME `Tokenized<Color>::resolve()` machinery an authored token
/// uses (so theme swaps re-fire and the bytes match web/Android), via the pure,
/// host-tested [`crate::style_diff::effective_input_background`] /
/// [`crate::style_diff::effective_input_text_color`] decisions. Caret / tint /
/// selection are untouched (they're set elsewhere from `caret_color`).
pub fn apply_editable_text_control_style(view: &UIView, style: &StyleRules) {
    // Background. UIKit text controls paint their own fill, so an explicit
    // `setBackgroundColor:` (set generically by `apply_style_to_view`) already
    // wins for them — but a BARE input has no `style.background`, so resolve
    // the theme surface here and set it unconditionally. The generic setter and
    // this one converge on the same value when `background` is explicit.
    let bg_tok = crate::style_diff::effective_input_background(style.background.as_ref());
    let bg = color_to_uicolor(&bg_tok.resolve());
    match effective_transition(style.background_transition.as_ref()) {
        Some(trans) => {
            let view_ref: Retained<UIView> = unsafe {
                Retained::retain(view as *const UIView as *mut UIView).unwrap()
            };
            let bg2 = bg.clone();
            animate(&trans, Rc::new(move || {
                view_ref.setBackgroundColor(Some(&bg2));
            }));
        }
        None => view.setBackgroundColor(Some(&bg)),
    }

    // Text color.
    let color_tok = crate::style_diff::effective_input_text_color(style.color.as_ref());
    let c = color_to_uicolor(&color_tok.resolve());
    match effective_transition(style.color_transition.as_ref()) {
        Some(trans) => {
            let view_ref: Retained<UIView> = unsafe {
                Retained::retain(view as *const UIView as *mut UIView).unwrap()
            };
            animate(&trans, Rc::new(move || {
                let _: () = unsafe { msg_send![&view_ref, setTextColor: &*c] };
            }));
        }
        None => {
            let _: () = unsafe { msg_send![view, setTextColor: &*c] };
        }
    }
}

// ==========================================================================
// Per-side border subviews
// ==========================================================================
//
// CALayer's `borderWidth` / `borderColor` are uniform — they stroke
// all four sides with the same value. The framework's `StyleRules`
// expose `border_{top,right,bottom,left}_{width,color}` independently
// (matching CSS), so a one-side rule like `border_bottom_width: 1.0`
// can't ride the CALayer path without spilling the stroke onto the
// other three sides. We install a thin UIView for each side that
// the author opted into, tagged by accessibility identifier so
// subsequent style applies can find and rebuild them.
//
// Autoresizing keeps the side views pinned to their respective edges
// when Taffy resizes the parent: flexible width for top/bottom,
// flexible height for left/right, plus the opposite-side margin so
// the bar tracks its anchor edge.

const BORDER_ID_TOP: &str = "idealyst_border_top";
const BORDER_ID_RIGHT: &str = "idealyst_border_right";
const BORDER_ID_BOTTOM: &str = "idealyst_border_bottom";
const BORDER_ID_LEFT: &str = "idealyst_border_left";

fn border_id_for(idx: usize) -> &'static str {
    match idx {
        0 => BORDER_ID_TOP,
        1 => BORDER_ID_RIGHT,
        2 => BORDER_ID_BOTTOM,
        _ => BORDER_ID_LEFT,
    }
}

// ==========================================================================
// IdealystLabel padding adapter
// ==========================================================================
//
// Detect whether `view` is an `IdealystLabel` (the UILabel subclass
// declared in `backend-ios-mobile::imp::text_inset`) via the
// obj-c-runtime class lookup, and if so, write the style's padding
// values into its `textInsets` ivar by sending `setTextInsets:`.
// We avoid a Rust-level dep on the mobile crate by reaching through
// the runtime — the class name + the setter selector are the only
// surface we need.

/// `setTextInsets:` payload — matches `UIEdgeInsets` (top, left,
/// bottom, right) per Apple's struct definition. The packing order
/// matters: `objc2::msg_send!` writes the fields in declaration
/// order into the ABI's argument frame, and a transposed pair
/// renders padding on the wrong edges.
#[repr(C)]
#[derive(Clone, Copy)]
struct UIEdgeInsetsPayload {
    top: CGFloat,
    left: CGFloat,
    bottom: CGFloat,
    right: CGFloat,
}

unsafe impl Encode for UIEdgeInsetsPayload {
    const ENCODING: Encoding = Encoding::Struct(
        "UIEdgeInsets",
        &[CGFloat::ENCODING, CGFloat::ENCODING, CGFloat::ENCODING, CGFloat::ENCODING],
    );
}

/// Memoized class lookup so the obj-c-runtime probe runs once for
/// the whole process instead of allocating a `CString` and querying
/// `objc_lookUpClass` on every `apply_style` call (hot path: fires
/// once per styled view during screen mount, and screen mount is
/// what the website does for every nav-link tap).
///
/// `AtomicPtr` instead of `OnceLock<Option<usize>>` so we cache ONLY
/// successful lookups. The `IdealystLabel` class is registered with
/// the obj-c runtime lazily — `declare_class!` (in `backend-ios-
/// mobile`) emits a `class()` impl that calls `objc_allocateClassPair`
/// on first reference, which happens the first time `create_text`
/// runs. `apply_style` runs on container views before any text leaf
/// exists in the tree, so the first `apply_text_insets_if_label` call
/// can fire BEFORE any `IdealystLabel` is alive — and the obj-c
/// runtime returns NULL because the class doesn't yet exist. A
/// `OnceLock` would cache that NULL forever, leaving every subsequent
/// text node without its insets. The atomic-pointer pattern below
/// retries until the first success and only then memoizes.
static IDEALYST_LABEL_CLASS: std::sync::atomic::AtomicPtr<objc2::runtime::AnyClass> =
    std::sync::atomic::AtomicPtr::new(std::ptr::null_mut());

fn idealyst_label_class() -> Option<&'static objc2::runtime::AnyClass> {
    use std::sync::atomic::Ordering;
    let cached = IDEALYST_LABEL_CLASS.load(Ordering::Relaxed);
    if !cached.is_null() {
        return Some(unsafe { &*cached });
    }
    let name = std::ffi::CString::new("IdealystLabel").ok()?;
    let p = unsafe { objc2::ffi::objc_lookUpClass(name.as_ptr()) };
    if p.is_null() {
        return None;
    }
    IDEALYST_LABEL_CLASS.store(p as *mut _, Ordering::Relaxed);
    Some(unsafe { &*(p as *const objc2::runtime::AnyClass) })
}

static IDEALYST_SELECTABLE_TEXT_CLASS: std::sync::atomic::AtomicPtr<objc2::runtime::AnyClass> =
    std::sync::atomic::AtomicPtr::new(std::ptr::null_mut());

/// Same lazy, retry-until-success class cache as [`idealyst_label_class`]
/// for `IdealystSelectableText` — a selectable `text` (a `UITextView`) takes
/// its padding through `setTextInsets:` like the label it renders as.
fn idealyst_selectable_text_class() -> Option<&'static objc2::runtime::AnyClass> {
    use std::sync::atomic::Ordering;
    let cached = IDEALYST_SELECTABLE_TEXT_CLASS.load(Ordering::Relaxed);
    if !cached.is_null() {
        return Some(unsafe { &*cached });
    }
    let name = std::ffi::CString::new("IdealystSelectableText").ok()?;
    let p = unsafe { objc2::ffi::objc_lookUpClass(name.as_ptr()) };
    if p.is_null() {
        return None;
    }
    IDEALYST_SELECTABLE_TEXT_CLASS.store(p as *mut _, Ordering::Relaxed);
    Some(unsafe { &*(p as *const objc2::runtime::AnyClass) })
}

static IDEALYST_TEXT_FIELD_CLASS: std::sync::atomic::AtomicPtr<objc2::runtime::AnyClass> =
    std::sync::atomic::AtomicPtr::new(std::ptr::null_mut());

/// Same lazy, retry-until-success class cache as [`idealyst_label_class`] but
/// for `IdealystTextField` — an editable input honors `padding_*` via the same
/// `setTextInsets:` selector, so the inset path serves both classes.
fn idealyst_text_field_class() -> Option<&'static objc2::runtime::AnyClass> {
    use std::sync::atomic::Ordering;
    let cached = IDEALYST_TEXT_FIELD_CLASS.load(Ordering::Relaxed);
    if !cached.is_null() {
        return Some(unsafe { &*cached });
    }
    let name = std::ffi::CString::new("IdealystTextField").ok()?;
    let p = unsafe { objc2::ffi::objc_lookUpClass(name.as_ptr()) };
    if p.is_null() {
        return None;
    }
    IDEALYST_TEXT_FIELD_CLASS.store(p as *mut _, Ordering::Relaxed);
    Some(unsafe { &*(p as *const objc2::runtime::AnyClass) })
}

static IDEALYST_TEXT_VIEW_CLASS: std::sync::atomic::AtomicPtr<objc2::runtime::AnyClass> =
    std::sync::atomic::AtomicPtr::new(std::ptr::null_mut());

/// `IdealystTextView` (the `text_area`), looked up by name as the other
/// inset-honoring classes are (it is declared in the mobile backend).
fn idealyst_text_view_class() -> Option<&'static objc2::runtime::AnyClass> {
    use std::sync::atomic::Ordering;
    let cached = IDEALYST_TEXT_VIEW_CLASS.load(Ordering::Relaxed);
    if !cached.is_null() {
        return Some(unsafe { &*cached });
    }
    let name = std::ffi::CString::new("IdealystTextView").ok()?;
    let p = unsafe { objc2::ffi::objc_lookUpClass(name.as_ptr()) };
    if p.is_null() {
        return None;
    }
    IDEALYST_TEXT_VIEW_CLASS.store(p as *mut _, Ordering::Relaxed);
    Some(unsafe { &*(p as *const objc2::runtime::AnyClass) })
}

fn apply_text_insets_if_label(
    view: &UIView,
    style: &runtime_shared::StyleRules,
) {
    // Applies to the label (`IdealystLabel`), a selectable text
    // (`IdealystSelectableText`), the editable input (`IdealystTextField`)
    // and the text area (`IdealystTextView`) — all honor `padding_*` via
    // `setTextInsets:`.
    let is_kind = |class: Option<&'static objc2::runtime::AnyClass>| {
        class.map(|c| unsafe { msg_send![view, isKindOfClass: c] }).unwrap_or(false)
    };
    if !is_kind(idealyst_label_class())
        && !is_kind(idealyst_selectable_text_class())
        && !is_kind(idealyst_text_field_class())
        && !is_kind(idealyst_text_view_class())
    {
        return;
    }

    // The text sits inside the border as well as the padding: a border
    // takes layout space. Resolving the `Tokenized` sides inside the
    // wrapping apply-style Effect subscribes to the token signal, so a
    // theme swap that changes a padding token re-fires this branch.
    let i = style.content_insets();
    let insets = UIEdgeInsetsPayload {
        top: i.top as CGFloat,
        left: i.left as CGFloat,
        bottom: i.bottom as CGFloat,
        right: i.right as CGFloat,
    };
    let _: () = unsafe { msg_send![view, setTextInsets: insets] };
}

fn is_border_id(s: &str) -> bool {
    matches!(s, BORDER_ID_TOP | BORDER_ID_RIGHT | BORDER_ID_BOTTOM | BORDER_ID_LEFT)
}

/// Sentinel value we write into `UIView.tag` whenever
/// `install_border_side` installs at least one border subview. The
/// next `apply_style` consult flips back to the slow path (walk
/// subviews, check accessibility identifiers, removeFromSuperview)
/// only when this tag is present — for the vast majority of styled
/// views the author never asked for a border, so the previous
/// unconditional walk burned a `view.subviews()` allocation and an
/// N-pass identifier compare for every node every time the style
/// effect fired (5 k microseconds across the 100-view trees the
/// website ships). The value is arbitrary but distinctive enough to
/// not collide with author-set tag values in real apps.
const BORDER_TAG_MARKER: isize = 0x0BDE_7A60;

fn remove_border_subviews(view: &UIView) {
    let tag: isize = unsafe { msg_send![view, tag] };
    if tag != BORDER_TAG_MARKER {
        // Fast path: we've never installed border subviews on this
        // view, so there's nothing to tear down. Saves an
        // `NSArray *subviews` alloc and an O(N_children) identifier
        // walk per `apply_style` call.
        return;
    }
    let _t = phase_record::scope("remove_border_subviews");
    let subviews = view.subviews();
    for sub in subviews.iter() {
        let id_obj: Option<Retained<NSString>> = unsafe {
            msg_send_id![sub, accessibilityIdentifier]
        };
        let is_border = id_obj
            .as_deref()
            .map(|s| is_border_id(&s.to_string()))
            .unwrap_or(false);
        if is_border {
            unsafe { sub.removeFromSuperview() };
        }
    }
    // Clear the marker — if the next `apply_style` re-installs
    // borders it'll set it again, otherwise subsequent calls
    // short-circuit via the fast path above.
    let _: () = unsafe { msg_send![view, setTag: 0isize] };
}

fn install_border_side(
    view: &UIView,
    idx: usize,
    width: CGFloat,
    color: &Color,
    _parent_bounds: CGRect,
) {
    let _t = phase_record::scope("install_border_side");
    // This creates a UIView and mutates the view hierarchy — both are
    // main-thread-only. apply_style runs on the main thread per the
    // framework contract, but *verify* it (`new()` returns the marker
    // only when actually on the main thread) instead of fabricating one
    // with `new_unchecked`: a future off-main caller then fails loudly
    // (and skips the border) rather than risking UB.
    let Some(mtm) = MainThreadMarker::new() else {
        debug_assert!(false, "install_border_side called off the main thread");
        eprintln!("[backend-ios-core] install_border_side off main thread; skipping border");
        return;
    };
    let bar = unsafe { UIView::new(mtm) };
    let ui_color = color_to_uicolor(color);
    bar.setBackgroundColor(Some(&ui_color));
    let _: () = unsafe { msg_send![&bar, setUserInteractionEnabled: false] };
    let id_str = NSString::from_str(border_id_for(idx));
    let _: () = unsafe { msg_send![&bar, setAccessibilityIdentifier: &*id_str] };

    // Auto Layout, not frame + autoresizingMask. `apply_style` runs
    // before Taffy assigns the parent's frame on initial mount, so a
    // frame-based bar would be installed at (0, 0, 0, 0) and never
    // grow — autoresizing only scales existing extents proportionally
    // from a zero base, leaving the border invisible. Pinning to the
    // parent's anchors makes UIKit recompute on every layout pass.
    let _: () = unsafe {
        msg_send![&bar, setTranslatesAutoresizingMaskIntoConstraints: false]
    };
    unsafe { view.addSubview(&bar) };
    // Mark the parent so the next `remove_border_subviews` knows it
    // can't take the fast path. Setting the tag once per
    // `install_border_side` is cheap (a single message send);
    // toggling it via author-set tag values is the corner case the
    // sentinel constant is picked to avoid.
    let _: () = unsafe { msg_send![view, setTag: BORDER_TAG_MARKER] };
    unsafe {
        let p_top: Retained<NSObject> = msg_send_id![view, topAnchor];
        let p_bot: Retained<NSObject> = msg_send_id![view, bottomAnchor];
        let p_lead: Retained<NSObject> = msg_send_id![view, leadingAnchor];
        let p_trail: Retained<NSObject> = msg_send_id![view, trailingAnchor];
        let b_top: Retained<NSObject> = msg_send_id![&bar, topAnchor];
        let b_bot: Retained<NSObject> = msg_send_id![&bar, bottomAnchor];
        let b_lead: Retained<NSObject> = msg_send_id![&bar, leadingAnchor];
        let b_trail: Retained<NSObject> = msg_send_id![&bar, trailingAnchor];
        let b_width: Retained<NSObject> = msg_send_id![&bar, widthAnchor];
        let b_height: Retained<NSObject> = msg_send_id![&bar, heightAnchor];

        let activate = |c: &Retained<NSObject>| {
            let _: () = msg_send![c, setActive: true];
        };

        match idx {
            0 => {
                // top: full width pinned to parent top
                let c1: Retained<NSObject> =
                    msg_send_id![&b_top, constraintEqualToAnchor: &*p_top];
                let c2: Retained<NSObject> =
                    msg_send_id![&b_lead, constraintEqualToAnchor: &*p_lead];
                let c3: Retained<NSObject> =
                    msg_send_id![&b_trail, constraintEqualToAnchor: &*p_trail];
                let c4: Retained<NSObject> =
                    msg_send_id![&b_height, constraintEqualToConstant: width];
                activate(&c1);
                activate(&c2);
                activate(&c3);
                activate(&c4);
            }
            1 => {
                // right: full height pinned to parent trailing
                let c1: Retained<NSObject> =
                    msg_send_id![&b_top, constraintEqualToAnchor: &*p_top];
                let c2: Retained<NSObject> =
                    msg_send_id![&b_bot, constraintEqualToAnchor: &*p_bot];
                let c3: Retained<NSObject> =
                    msg_send_id![&b_trail, constraintEqualToAnchor: &*p_trail];
                let c4: Retained<NSObject> =
                    msg_send_id![&b_width, constraintEqualToConstant: width];
                activate(&c1);
                activate(&c2);
                activate(&c3);
                activate(&c4);
            }
            2 => {
                // bottom: full width pinned to parent bottom
                let c1: Retained<NSObject> =
                    msg_send_id![&b_bot, constraintEqualToAnchor: &*p_bot];
                let c2: Retained<NSObject> =
                    msg_send_id![&b_lead, constraintEqualToAnchor: &*p_lead];
                let c3: Retained<NSObject> =
                    msg_send_id![&b_trail, constraintEqualToAnchor: &*p_trail];
                let c4: Retained<NSObject> =
                    msg_send_id![&b_height, constraintEqualToConstant: width];
                activate(&c1);
                activate(&c2);
                activate(&c3);
                activate(&c4);
            }
            _ => {
                // left: full height pinned to parent leading
                let c1: Retained<NSObject> =
                    msg_send_id![&b_top, constraintEqualToAnchor: &*p_top];
                let c2: Retained<NSObject> =
                    msg_send_id![&b_bot, constraintEqualToAnchor: &*p_bot];
                let c3: Retained<NSObject> =
                    msg_send_id![&b_lead, constraintEqualToAnchor: &*p_lead];
                let c4: Retained<NSObject> =
                    msg_send_id![&b_width, constraintEqualToConstant: width];
                activate(&c1);
                activate(&c2);
                activate(&c3);
                activate(&c4);
            }
        }
    }
}
