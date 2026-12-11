//! Wheel / magnify event pipeline — the desktop counterpart to the touch
//! pipeline ([`crate::touch`]).
//!
//! Touch screens express zoom and rotation as two-finger gestures, which ride
//! the existing [`TouchEvent`](crate::TouchEvent) stream (see the `pinch` /
//! `rotate` recognizers). The desktop equivalents — a trackpad pinch, a
//! trackpad two-finger rotation, a trackpad two-finger scroll, a mouse
//! scroll-wheel — are **not** touches. They arrive through this separate
//! channel: the backend installs a [`WheelHandler`] on a view via
//! `InputOps::install_wheel_handler`
//! and fires it for every wheel / magnify event hitting that view.
//!
//! Only the desktop backends source these (web `wheel`, macOS `magnify:` /
//! `rotateWithEvent:` / `scrollWheel:`, Windows `WM_MOUSEWHEEL`, and the GPU
//! engine from its shell: winit's trackpad `PinchGesture` /
//! `RotationGesture` and every wheel). iOS / Android leave the trait method at
//! its no-op default — they have no trackpad/wheel, and the pinch / rotate
//! recognizers cover them. This is genuine input availability, not a
//! per-platform hack: an app that wants zoom installs *both* a `pinch` handler
//! (works everywhere) and a wheel handler (fires on desktop), which the zoom
//! SDK pairs for you; rotation pairs a `rotate` handler the same way.
//!
//! Every desktop backend folds ctrl+wheel into [`WheelKind::Zoom`] through
//! [`zoom_scale_from_wheel`] (a browser reports a trackpad pinch that way).
//!
//! Not every backend sources every kind: browsers expose no native trackpad
//! rotation, so web emits only [`WheelKind::Scroll`] / [`WheelKind::Zoom`].
//! [`WheelKind::Rotate`] is therefore macOS-only today (the AppKit backend, and
//! the GPU host on macOS) — hence
//! [`WheelKind`] is `#[non_exhaustive]`, so matching it must carry a `_` arm.

use std::rc::Rc;

use crate::touch::{TouchPoint, TouchResponse};

/// What a [`WheelEvent`] represents. The intents are sourced differently per
/// platform but converge here: web folds scroll/zoom out of `WheelEvent.ctrlKey`,
/// macOS out of `magnify:` / `rotateWithEvent:` / `scrollWheel:`.
///
/// `#[non_exhaustive]`: not every backend sources every kind (web has no native
/// trackpad rotation), and more desktop gesture intents may land later, so a
/// `match` on this must include a `_` arm.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "remote-serde", derive(serde::Serialize, serde::Deserialize))]
pub enum WheelKind {
    /// A two-finger trackpad scroll or a mouse scroll-wheel notch. Carried by
    /// [`WheelEvent::delta_x`] / [`WheelEvent::delta_y`].
    Scroll,
    /// A zoom intent — a trackpad pinch (web `wheel` with `ctrlKey`, macOS
    /// `magnify:`, winit `PinchGesture` on the GPU host) or a ctrl+wheel. The
    /// amount is in [`WheelEvent::scale`].
    Zoom,
    /// A rotation intent — a trackpad two-finger rotation (macOS
    /// `rotateWithEvent:`). The amount is in [`WheelEvent::rotation`]. The
    /// desktop counterpart of the `rotate` touch recognizer; no browser
    /// sources it, so it is macOS-only today (AppKit, and the GPU host's
    /// winit `RotationGesture`).
    Rotate,
}

/// One wheel / magnify delivery to a subscribed handler.
///
/// The key design point is [`WheelEvent::scale`]: each backend normalizes its
/// native zoom signal (web's `wheel` `deltaY` under `ctrlKey`, macOS's
/// `NSEvent.magnification`) into the same incremental multiplier, so app code
/// — and the zoom SDK — never hardcodes a per-platform constant. This is the
/// "backends diverge in mechanism, converge in observable output" rule applied
/// to input.
#[derive(Clone, Copy, Debug)]
#[cfg_attr(feature = "remote-serde", derive(serde::Serialize, serde::Deserialize))]
pub struct WheelEvent {
    /// Whether this is a scroll or a zoom. See [`WheelKind`].
    pub kind: WheelKind,
    /// Horizontal scroll delta in CSS pixels (positive = content moves left /
    /// scroll right). `0.0` for [`WheelKind::Zoom`].
    pub delta_x: f32,
    /// Vertical scroll delta in CSS pixels (positive = scroll down). `0.0` for
    /// [`WheelKind::Zoom`].
    pub delta_y: f32,
    /// Incremental zoom multiplier for THIS event, normalized across
    /// platforms: `1.0` = no change, `> 1.0` = zoom in, `< 1.0` = zoom out.
    /// `1.0` for [`WheelKind::Scroll`] / [`WheelKind::Rotate`].
    pub scale: f32,
    /// Incremental rotation for THIS event in **radians**, positive =
    /// clockwise on screen — matching the `rotate` touch recognizer's
    /// convention ([`RotateEvent`](crate::RotateEvent)) so a consumer reads the
    /// same sign whether the rotation arrived via touch or trackpad. `0.0` for
    /// every kind other than [`WheelKind::Rotate`].
    pub rotation: f32,
    /// Cursor position in the subscribed view's local coordinates — the focal
    /// point to zoom about.
    pub position: TouchPoint,
    /// Cursor position in window coordinates.
    pub window_position: TouchPoint,
    /// Platform monotonic timestamp in nanoseconds (velocity / inter-event
    /// timing; not wall-clock).
    pub timestamp_ns: u64,
}

/// Boxed wheel handler installed on a primitive. The framework holds one per
/// subscribed node and invokes it for every wheel / magnify event delivered
/// there. A [`TouchResponse`] with `consumed: true` tells the backend to
/// suppress the platform default (web `preventDefault`, so the page doesn't
/// scroll or browser-zoom).
pub type WheelHandler = Rc<dyn Fn(&WheelEvent) -> TouchResponse>;

/// Zoom per pixel of a ctrl+wheel `deltaY`: `scale = exp(-dy * k)`, so a
/// negative delta (pinch open / wheel away from the user) zooms in. The
/// exponential makes the gesture symmetric and frame-rate independent: N
/// events multiply to the same scale as one event of the summed delta. `0.01`
/// lands a trackpad pinch's single-digit per-frame delta near macOS's
/// per-event `magnification`.
pub const ZOOM_PER_WHEEL_PX: f32 = 0.01;

/// Per-event clamp on the ctrl+wheel delta. A trackpad pinch (many small
/// deltas) stays under it; one mouse-wheel notch with Ctrl held (≈100 px)
/// would otherwise jump the zoom ~3×, and is capped at `exp(12 * 0.01) ≈
/// 1.13`, a ~13% step.
pub const MAX_ZOOM_WHEEL_PX: f32 = 12.0;

/// The [`WheelEvent::scale`] for a ctrl+wheel whose vertical delta is
/// `delta_y` px (web sign: positive = wheel toward the user = zoom out).
/// Every backend that folds ctrl+wheel into [`WheelKind::Zoom`] (web, Windows,
/// the GPU engine) converts through this, so a pinch zooms alike everywhere.
pub fn zoom_scale_from_wheel(delta_y: f32) -> f32 {
    let dy = crate::num::clamp_f32(delta_y, -MAX_ZOOM_WHEEL_PX, MAX_ZOOM_WHEEL_PX);
    (-dy * ZOOM_PER_WHEEL_PX).exp()
}

#[cfg(test)]
mod tests {
    use super::zoom_scale_from_wheel;

    #[test]
    fn ctrl_wheel_zoom_scale_is_exponential_and_clamped() {
        assert_eq!(zoom_scale_from_wheel(0.0), 1.0);
        // Wheel away from the user (negative) zooms in.
        assert!((zoom_scale_from_wheel(-5.0) - 0.05f32.exp()).abs() < 1e-6);
        assert!((zoom_scale_from_wheel(5.0) - (-0.05f32).exp()).abs() < 1e-6);
        // A 120 px mouse notch is held to the 12 px step.
        assert_eq!(zoom_scale_from_wheel(120.0), zoom_scale_from_wheel(12.0));
        assert_eq!(zoom_scale_from_wheel(-120.0), zoom_scale_from_wheel(-12.0));
    }
}
