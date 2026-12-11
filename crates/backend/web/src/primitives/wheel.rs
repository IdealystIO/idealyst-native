//! Wheel / magnify delivery for the web backend.
//!
//! Implements `InputOps::install_wheel_handler` using the DOM
//! `wheel` event. One listener on the subscribed element translates each
//! event into a [`WheelEvent`] for the framework's handler.
//!
//! The browser overloads `wheel` for two intents, distinguished by
//! `ctrlKey`:
//! - **`ctrlKey == true`** — a trackpad pinch (the browser synthesizes a
//!   ctrl+wheel) or ctrl+scroll. This is a *zoom* intent. We map `deltaY`
//!   through [`runtime_shared::wheel::zoom_scale_from_wheel`] into a normalized incremental
//!   [`WheelEvent::scale`], chosen so a trackpad pinch feels like macOS's
//!   native `magnify:`.
//! - **`ctrlKey == false`** — a plain scroll (two-finger trackpad or mouse
//!   wheel). A *scroll* intent, carried in `delta_x` / `delta_y`.
//!
//! When the handler consumes the event we `preventDefault()` so the page
//! doesn't also scroll or trigger the browser's own pinch-zoom.

use runtime_shared::{TouchPoint, WheelEvent as FwWheelEvent, WheelHandler, WheelKind};
use web_glue::JsCast;
use web_glue::dom::WheelEvent as GlueWheelEvent;
use web_glue::dom::{Element, Node};

/// Install the `wheel` listener on `node`. The element owns the listener, so
/// its closure is released with the element
/// (`glue_dom::listen_for_element_lifetime`).
pub(crate) fn install(node: &Node, handler: WheelHandler) {
    let element: Element = match node.clone().dyn_into::<Element>() {
        Ok(e) => e,
        Err(_) => return,
    };

    let el_for_rect = element.clone();
    crate::glue_dom::listen_for_element_lifetime(&element, "wheel", Default::default(), move |ev| {
        let ev: GlueWheelEvent = web_glue::JsCast::unchecked_into(ev);
        let local = local_position(&el_for_rect, &ev);
        let zoom = ev.ctrl_key();
        let (kind, delta_x, delta_y, scale) = if zoom {
            // Pinch / ctrl+scroll → zoom. deltaY drives the factor (clamped
            // per event so a mouse notch steps smoothly); deltaX is not
            // meaningful for zoom.
            let s = runtime_shared::wheel::zoom_scale_from_wheel(ev.delta_y() as f32);
            (WheelKind::Zoom, 0.0, 0.0, s)
        } else {
            (
                WheelKind::Scroll,
                ev.delta_x() as f32,
                ev.delta_y() as f32,
                1.0,
            )
        };
        let we = FwWheelEvent {
            kind,
            delta_x,
            delta_y,
            scale,
            // Browsers expose no native trackpad rotation, so web never emits
            // `WheelKind::Rotate`; rotation is always zero here.
            rotation: 0.0,
            position: TouchPoint::new(local.0, local.1),
            window_position: TouchPoint::new(ev.client_x() as f32, ev.client_y() as f32),
            timestamp_ns: (ev.time_stamp() * 1_000_000.0) as u64,
        };
        // Batching is automatic via the core `on_wheel` cycle wrapper (see
        // `runtime_shared::cycle`): a wheel pan/zoom writes pan_x, pan_y, zoom, + a
        // repaint tick, all coalesced into one reactive flush so web's rAF renders
        // one consistent frame, not the last stray write.
        let response = (handler)(&we);
        if response.consumed || response.claim {
            // Stop the page from also scrolling / browser-zooming. Must be a
            // non-passive listener (the default for `addEventListener` on an
            // element without `{passive:true}`, which is what
            // `ListenerOptions::default()` passes) for preventDefault to take
            // effect on `wheel`.
            //
            // `claim` is honored alongside `consumed` because on wheel the two
            // asks are the same ask. `claim` means "preempt any competing
            // native consumer of this gesture", and on web the only competing
            // consumer of a wheel is the default action — page scroll, browser
            // zoom, or an ancestor scroller. `preventDefault` is the entire
            // claim protocol here; there is no pointer to capture the way
            // there is for touch. Dropping `claim` (the previous behavior)
            // meant a handler that claimed without consuming silently let the
            // page scroll underneath it.
            //
            // NOTE this does NOT stop the browser's history back-swipe at a
            // scroller's edge — the host commits to that gesture before the
            // event is delivered, so no `preventDefault` can win the race.
            // `overscroll-behavior: contain` is the fix for that (see
            // `runtime_shared::OverscrollBehavior`).
            ev.prevent_default();
        }
    });
}

/// Element-local cursor coordinates: `client` minus the element's rect.
/// `el` is the element the listener is on — the event's `currentTarget`.
fn local_position(el: &Element, ev: &GlueWheelEvent) -> (f32, f32) {
    let rect = el.get_bounding_client_rect();
    (
        ev.client_x() as f32 - rect.x() as f32,
        ev.client_y() as f32 - rect.y() as f32,
    )
}
