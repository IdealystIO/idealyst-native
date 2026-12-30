//! Raw touch delivery for the web backend.
//!
//! Implements `InputOps::install_touch_handler` and
//! `InputOps::claim_touch` using the Pointer Events
//! API. One DOM element receives five listeners — `pointerdown`,
//! `pointermove`, `pointerup`, `pointercancel`, plus `contextmenu`,
//! which both suppresses the browser's native menu and stands in for
//! the `pointerdown` that some browsers withhold for a secondary
//! press (Chrome/macOS Ctrl-click) — and translates each into a
//! [`TouchEvent`] for the framework's handler.
//!
//! Pointer Events unify mouse, touch, and pen on the web; the
//! `pointerType` distinction is not surfaced through the framework
//! today (`force` is filled when the device reports it; otherwise
//! `None`).
//!
//! **Native scroll and pinch yield only to a claim**, as on every native
//! backend: a handler that consumes without claiming (a tap, a hold)
//! leaves a swipe that starts on it to the scroller it sits in, which
//! takes the touch and sends `pointercancel` (the handler hears
//! `Cancelled`). So a subscribed element keeps the page's
//! `touch-action: manipulation` (not `none`: that makes every tappable
//! cell of a list a dead zone for scrolling, #3218). A claim is
//! honoured through touch events instead: while any pointer is claimed
//! (see [`CLAIMED`]) the element's non-passive `touchmove` listener calls
//! `preventDefault`, which stops a pan or pinch the browser has not yet
//! started. Browsers dispatch a touch's pointer event before its touch
//! event, so a claim made in `pointermove` is in place for the
//! `touchmove` of the same input; recognizers claim within their slop,
//! before the browser's own pan slop lets a scroll start. The native text
//! selection a press would otherwise anchor is suppressed via
//! `selectstart` (see that listener for why not `preventDefault` and not
//! `user-select`).
//!
//! **`setPointerCapture` runs when a handler CONSUMES the `Began`, not
//! when it claims.** Consuming already means "this pointer is mine":
//! `runtime_shared::touch` documents that whichever handler consumes the
//! `Began` keeps every later event for that `TouchId`, and every native
//! backend delivers that for free — UIKit `touchesMoved:`, AppKit
//! `mouseDragged:` and Android's touch target all keep reporting to the
//! view that took the down, however far outside its bounds the finger
//! travels. DOM delivery does not: an uncaptured `pointermove` goes to
//! whatever is under the cursor, so an element hears only about motion
//! that stays inside its own rect.
//!
//! That silently broke every slop-gated recognizer (pan, drag, pinch),
//! which by construction cannot claim until it has measured N px of
//! travel — the travel it needs the events to see. Chrome coalesces
//! `pointermove` to one dispatch per frame, aimed at the element under
//! the cursor's FINAL position that frame, so a normal-speed flick's
//! first sample is already off a small handle and the recognizer hears
//! nothing after `Began`. It presented as "a drag only starts if you
//! press and move slowly", and imposed an unwritten floor of ~2× the
//! activation slop on the size of any drag handle.
//!
//! Capture is delivery, not preemption — it cancels no native scroller
//! (the browser still takes a pan, and cancels the pointer) — so it is
//! not a claim and must not wait for one. The `claim`-driven capture on a later `Moved` stays as a
//! fallback (it is idempotent, and re-tries a press-time capture the
//! browser refused).
//!
//! A release that lands off the element still has to finish the
//! gesture, so there is also a safety net on `window` — but exactly
//! ONE for the whole page, shared by every subscribed element via
//! [`WINDOW_NET`]. See that item for why it must not be per-element.
//!
//! A handler that answers the `Began` with `TouchResponse::observe`
//! (the stock long-press does, until it fires) lets the press bubble on
//! to an owner and hears the rest of it through the page's observer
//! route, [`OBSERVERS`], which also hands the press over when the
//! observer consumes.

use crate::WebBackend;
use runtime_shared::{
    set_pointer_button, set_pointer_modifiers, PointerButton, PointerModifiers, TouchEvent,
    TouchHandler, TouchId, TouchPhase, TouchPoint, TouchResponse,
};
use std::cell::{Cell, RefCell};
use runtime_shared::collections::{SmallIdMap, SmallIdSet};
use std::rc::Rc;
use web_glue::JsCast;
use web_glue::dom::{MouseEvent, PointerEvent};
use web_glue::dom::{Element, Node};

/// Install the pointer listeners on `node`. The element owns them, so their
/// closures are released with it (`glue_dom::listen_for_element_lifetime`).
pub(crate) fn install(node: &Node, handler: TouchHandler) {
    // The framework only installs a touch handler on primitives that
    // map to real DOM elements; if the downcast fails we'd be
    // looking at a text node or a fragment, which shouldn't carry
    // an `on_touch` slot. Bail silently rather than panic — the
    // framework treats a missing impl as best-effort.
    let element: Element = match node.clone().dyn_into::<Element>() {
        Ok(e) => e,
        Err(_) => return,
    };
    // A press owner, for the hit-slop scan (`primitives::hit_slop`).
    super::hit_slop::mark_owner(&element);

    // No `touch-action: none` here: a pan or pinch that starts on this
    // element belongs to the browser unless the handler claims it (module
    // docs). The claim is enforced by this listener: it must be
    // non-passive, or `preventDefault` is ignored.
    crate::glue_dom::listen_for_element_lifetime(
        &element,
        "touchmove",
        web_glue::dom::ListenerOptions { passive: Some(false), ..Default::default() },
        move |ev| {
            if any_claimed() {
                ev.prevent_default();
            }
        },
    );

    // `pointermove` fires for hover-only motion too — for mouse the
    // pointer can move over an element with no button down. We
    // only deliver `Moved` for pointers that are currently "down"
    // on this element, which we track here. Touch never hovers, so
    // this filter is effectively a no-op for finger input.
    //
    // We also track captured pointers — those routed to this element by
    // `setPointerCapture`, i.e. every gesture whose `Began` this handler
    // consumed — so a later `claim: true` doesn't re-capture needlessly.
    let active: Rc<RefCell<SmallIdSet<i32>>> = Rc::new(RefCell::new(SmallIdSet::new()));
    let captured: Rc<RefCell<SmallIdSet<i32>>> = Rc::new(RefCell::new(SmallIdSet::new()));
    // Pointers this element OBSERVES (its handler answered the `Began` with
    // `TouchResponse::observe` and let it bubble). Their later events reach
    // the handler through the page's observer route ([`OBSERVERS`]), not
    // through this element's own listeners; the set only keeps those
    // listeners from treating the press as hover or selection.
    let observing: Rc<RefCell<SmallIdSet<i32>>> = Rc::new(RefCell::new(SmallIdSet::new()));

    // Element-local coordinates are `client - element_origin`. Reading that
    // origin (`getBoundingClientRect`) forces a synchronous layout flush, and
    // doing it on every `pointermove` — the drag hot path — is the dominant
    // cost of dragging on web (it stutters *any* `on_touch` gesture, not just
    // DnD). The origin only changes on real layout (scroll / resize / reflow),
    // NOT from the CSS transform a drag applies to the element itself — in fact
    // reading the live, transformed rect each move makes view-local position a
    // *moving* frame that fights the drag. So we sample the origin ONCE at
    // `pointerdown` and reuse it for the gesture's moves. Keyed by pointer id;
    // dropped on up/cancel.
    let origins: Rc<RefCell<SmallIdMap<i32, (f64, f64)>>> = Rc::new(RefCell::new(SmallIdMap::new()));

    // Whether `pointerdown` already delivered this press's Secondary `Began`
    // is a PAGE-level fact, kept in [`PRESS_NOTE`] — see that item for why a
    // per-element note re-delivered the press. The window listeners that
    // keep it must exist before the first press this element can hear.
    ensure_press_note();
    ensure_observer_net();

    // A claimed gesture's release is this element's, but the browser still
    // synthesizes a `click` after it, which bubbles to any press target
    // around the element (a pressable round a drag handle would activate at
    // the end of every drag). The press belongs to the claiming view alone,
    // so that click is claimed here. An element's own
    // press handler is left to run. `detail == 0` (`.click()`, assistive
    // tech) has no gesture behind it and is never claimed.
    let claimed_release: Rc<Cell<bool>> = Rc::default();
    {
        let claimed_release = claimed_release.clone();
        crate::glue_dom::listen_for_element_lifetime(&element, "click", Default::default(), move |ev| {
            if claimed_release.replace(false) {
                crate::glue_dom::claim_press_from_ancestors(&ev);
            }
        });
    }

    // Ending a gesture — `Ended` / `Cancelled` — is reachable by two routes:
    // this element's own `pointerup` / `pointercancel` listener, and the shared
    // window safety net (see [`WINDOW_NET`]) for a release that never reaches
    // the element. Both go through this one closure so the bookkeeping (leave
    // `active`, drop the cached origin, unregister from the net) happens
    // exactly once: whichever route runs second finds the pointer already out
    // of `active` and returns without re-delivering.
    let finish: Rc<GestureFinish> = {
        let handler = handler.clone();
        let active = active.clone();
        let captured = captured.clone();
        let origins = origins.clone();
        let claimed_release = claimed_release.clone();
        Rc::new(move |ev: &PointerEvent, phase: TouchPhase| {
            let pid = ev.pointer_id();
            if !active.borrow_mut().remove(&pid) {
                return;
            }
            claimed_release.set(phase == TouchPhase::Ended && is_claimed(pid));
            release_claim(pid);
            captured.borrow_mut().remove(&pid);
            unregister_gesture(pid);
            let origin = origins
                .borrow_mut()
                .remove(&pid)
                .unwrap_or_else(|| element_origin(ev));
            let local = local_from(ev, origin);
            let te = TouchEvent {
                id: TouchId(pid as u64),
                phase,
                position: TouchPoint::new(local.0, local.1),
                window_position: TouchPoint::new(ev.client_x() as f32, ev.client_y() as f32),
                timestamp_ns: timestamp_ns(ev),
                force: pressure_to_force(ev.pressure()),
            };
            // Born batched via the core `on_touch` cycle wrapper.
            if (handler)(&te).consumed {
                ev.stop_propagation();
            }
        })
    };

    // pointerdown — Began.
    {
        let handler = handler.clone();
        let active = active.clone();
        let captured = captured.clone();
        let origins = origins.clone();
        let finish = finish.clone();
        let observing = observing.clone();
        let element_for_capture = element.clone();
        let claimed_release = claimed_release.clone();
        crate::glue_dom::listen_for_element_lifetime(&element, "pointerdown", Default::default(), move |ev| {
            let ev: web_glue::dom::PointerEvent = web_glue::JsCast::unchecked_into(ev);
            // A release whose click never came must not claim the next one.
            claimed_release.set(false);
            // `button` is 0 for touch + pen contact + primary mouse; 2 is the
            // secondary press. On macOS, Ctrl-click IS the OS's secondary
            // press, but only Safari does that folding for us (`button == 2`
            // at pointerdown); Chrome and Firefox deliver `button == 0` with
            // `ctrlKey` — which, delivered as Primary, reaches app code as a
            // Ctrl-modified primary click (e.g. toggling a selection) right
            // before the context-menu press it actually is. So the backend
            // folds it here, and the press rides the normal secondary path:
            // `Began`-only, recorded in `PRESS_NOTE`, `contextmenu`
            // suppress-only. The stray `button == 0` pointerup is already
            // ignored — a secondary press never enters `active`. Mouse only:
            // a Ctrl-held *touch* (iPad with hardware keyboard reports
            // platform "MacIntel") is not a click at all.
            let mac_ctrl_click = is_mac_ctrl_click(&ev);
            let button = match ev.button() {
                0 if mac_ctrl_click => PointerButton::Secondary,
                0 => PointerButton::Primary,
                1 => PointerButton::Middle,
                2 => PointerButton::Secondary,
                other => PointerButton::Other(other.max(0) as u16),
            };
            set_pointer_button(button);
            set_pointer_modifiers(PointerModifiers {
                shift: ev.shift_key(),
                ctrl: ev.ctrl_key(),
                alt: ev.alt_key(),
                meta: ev.meta_key(),
            });
            // Sample the element origin once, here; reused for every move.
            let origin = element_origin(&ev);
            let local = local_from(&ev, origin);
            let touch_id = TouchId(ev.pointer_id() as u64);
            let te = TouchEvent {
                id: touch_id,
                phase: TouchPhase::Began,
                position: TouchPoint::new(local.0, local.1),
                window_position: TouchPoint::new(ev.client_x() as f32, ev.client_y() as f32),
                timestamp_ns: timestamp_ns(&ev),
                force: pressure_to_force(ev.pressure()),
            };
            // Batching is automatic: the `on_touch` handler is wrapped in a
            // reactive cycle at attach time (see `runtime_shared::cycle`), so every
            // signal write it makes (a camera pan writes pan_x, pan_y, + a repaint
            // tick) fans out ONCE after the handler returns. Without it each write
            // triggers the reactive repaint effect separately; web coalesces those
            // to one rAF render and keeps only the LAST — which can be a no-op
            // (composite-at-origin) frame, so a pan appears frozen until the next
            // bake. Centralized in core so every backend gets it uniformly.
            // A recognizer that commits off the touch stream (a hold's timer)
            // claims through this closure; see `set_active_touch_claim`.
            let pid = ev.pointer_id();
            runtime_shared::set_active_touch_claim(Some(Rc::new(move || note_claim(pid))));
            let response = (handler)(&te);
            runtime_shared::set_active_touch_claim(None);
            if response.consumed && response.claim && button == PointerButton::Primary {
                note_claim(pid);
            }
            // Leave the note for the `contextmenu` listener, which fires next
            // for a secondary press: the `Began` already reached app code, so
            // it must only suppress the native menu, not re-deliver. Other
            // buttons leave the note as the window's capture listener reset
            // it for this press: empty.
            if button == PointerButton::Secondary {
                note_secondary_delivered(response.consumed);
            }
            if response.consumed {
                // Honor the responder model: whichever ancestor consumes
                // the Began keeps every subsequent event for this TouchId.
                // Listeners are bubble-phase, so the deepest element fires
                // first; halting propagation here stops the same Began from
                // also reaching ancestor `on_touch` listeners. An unconsumed
                // Began (no stop) still bubbles up to retry one level higher.
                ev.stop_propagation();
                // A non-primary press delivers ONLY this `Began` — it never
                // enters the drag/capture path. The browser's context menu can
                // swallow the matching `pointerup`, which would strand a
                // claimed gesture (a dragged element following the cursor
                // forever), so a secondary press is registered as a complete
                // click here and nothing is left open. `PointerButton`'s docs
                // state this contract for authors.
                if button == PointerButton::Primary {
                    active.borrow_mut().insert(ev.pointer_id());
                    // Cache the origin for this gesture's moves (mirrors
                    // `active`, so it's cleaned up by the same up/cancel path).
                    origins.borrow_mut().insert(ev.pointer_id(), origin);
                    // Arm the shared window safety net for THIS pointer only,
                    // for as long as the gesture is live (mirrors `active` /
                    // `origins`, cleared by the same `finish`).
                    register_gesture(ev.pointer_id(), &finish);
                    // Capture on the CONSUME, not on a later claim — see
                    // the module docs. Without it a recognizer that has to
                    // measure travel before it can claim never sees the
                    // travel, because DOM delivery is bounded by this
                    // element's rect until something captures.
                    capture_pointer(&element_for_capture, ev.pointer_id(), &captured);
                }
            } else if response.observes() && button == PointerButton::Primary {
                // Watch without owning: the `Began` keeps bubbling to an
                // owner, and this handler hears the rest of the press first
                // through the page's observer route. See [`OBSERVERS`].
                let pid = ev.pointer_id();
                observing.borrow_mut().insert(pid);
                let deliver: Rc<ObserverDeliver> = {
                    let handler = handler.clone();
                    let observing = observing.clone();
                    Rc::new(move |ev: &PointerEvent, phase: TouchPhase| {
                        if matches!(phase, TouchPhase::Ended | TouchPhase::Cancelled) {
                            observing.borrow_mut().remove(&ev.pointer_id());
                        }
                        let local = local_from(ev, origin);
                        let te = TouchEvent {
                            id: TouchId(ev.pointer_id() as u64),
                            phase,
                            position: TouchPoint::new(local.0, local.1),
                            window_position: TouchPoint::new(ev.client_x() as f32, ev.client_y() as f32),
                            timestamp_ns: timestamp_ns(ev),
                            force: pressure_to_force(ev.pressure()),
                        };
                        (handler)(&te)
                    })
                };
                // Taking the press over makes this element its owner, as if
                // it had consumed the `Began`: delivery, window net, capture.
                let promote: Rc<dyn Fn(&PointerEvent)> = {
                    let (active, origins, captured) = (active.clone(), origins.clone(), captured.clone());
                    let (observing, finish) = (observing.clone(), finish.clone());
                    let element = element_for_capture.clone();
                    Rc::new(move |ev: &PointerEvent| {
                        let pid = ev.pointer_id();
                        observing.borrow_mut().remove(&pid);
                        active.borrow_mut().insert(pid);
                        origins.borrow_mut().insert(pid, origin);
                        register_gesture(pid, &finish);
                        capture_pointer(&element, pid, &captured);
                    })
                };
                OBSERVERS.with(|o| {
                    o.borrow_mut().entry(pid).or_default().push(Observer {
                        deliver,
                        promote,
                        element: element_for_capture.clone(),
                    })
                });
            }
        });
    }

    // contextmenu — native-menu suppression AND, in some browsers, the only
    // delivery of a secondary press.
    //
    // A node that handles touch owns its secondary press, so the browser's own
    // menu must not open on top of whatever the app puts there; `preventDefault`
    // has to run on the DOM event, which never reaches app code, so it lives
    // here (bubble-phase and element-scoped — the rest of the page keeps its
    // native menu). But browsers disagree on how the press itself surfaces —
    // a macOS Ctrl-click has been observed arriving in all three shapes, and
    // the backend must be correct under each (FRAMEWORK-NOTES #95):
    //
    //   - `pointerdown` with `button == 2` (Safari's remap; also every
    //     browser's real right-button / two-finger press). Handled by the
    //     pointerdown listener directly.
    //   - `pointerdown` with `button == 0` + `ctrlKey` plus this
    //     `contextmenu` (Chrome and Firefox). The pointerdown listener folds
    //     that into Secondary on macOS — delivered as Primary it would reach
    //     app code as a Ctrl-modified primary click first, corrupting
    //     selection-style handlers right before the menu opens.
    //   - NO `pointerdown` at all, only this `contextmenu` (also observed
    //     from Chrome on macOS). With a suppress-only listener here, that
    //     shape reached app code as nothing at all — hence the synthesis
    //     below.
    //
    // So `pointerdown` records whether it already delivered the Secondary
    // `Began` (and whether a handler consumed it) and this listener reads
    // that note — the PAGE's note for this press, not this element's (see
    // [`PRESS_NOTE`]: the `contextmenu` can land on an element the press
    // itself just mounted). Present → only the menu needs suppressing; propagation
    // mirrors the pointerdown outcome (consumed → stop), so an ancestor's own
    // `contextmenu` listener neither re-delivers a press its descendant
    // consumed nor misses one it ignored. Absent → the press never surfaced
    // as a pointer event; synthesize the Secondary `Began` and dispatch it
    // exactly as `pointerdown` would. A secondary press is contractually "a
    // complete click — `Began` only" (see the pointerdown listener), so the
    // synthetic event needs no active/capture/up bookkeeping.
    {
        let handler = handler.clone();
        crate::glue_dom::listen_for_element_lifetime(&element, "contextmenu", Default::default(), move |ev| {
            let ev: web_glue::dom::MouseEvent = web_glue::JsCast::unchecked_into(ev);
            ev.prevent_default();
            if let Some(consumed) = contextmenu_press_note() {
                if consumed {
                    ev.stop_propagation();
                }
                return;
            }
            // Long-press on a touchscreen also raises `contextmenu` (Chrome
            // ships it as a PointerEvent with pointerType "touch"). That
            // press already reached app code as a *primary* gesture that may
            // still be in flight — injecting a Secondary `Began` mid-gesture
            // would corrupt it, so touch keeps suppress-only behavior.
            if let Some(pe) = ev.dyn_ref::<PointerEvent>() {
                if pe.pointer_type() == "touch" {
                    return;
                }
            }
            set_pointer_button(PointerButton::Secondary);
            set_pointer_modifiers(PointerModifiers {
                shift: ev.shift_key(),
                ctrl: ev.ctrl_key(),
                alt: ev.alt_key(),
                meta: ev.meta_key(),
            });
            let origin = element_origin(&ev);
            let local = local_from(&ev, origin);
            // Chrome delivers `contextmenu` as a PointerEvent (real pointer
            // id); Firefox as a plain MouseEvent. The id is never matched
            // against a later up/cancel — a secondary press is `Began`-only —
            // so falling back to 0 (Firefox's mouse pointerId) is safe.
            let pid = ev
                .dyn_ref::<PointerEvent>()
                .map(|pe| pe.pointer_id())
                .unwrap_or(0);
            let te = TouchEvent {
                id: TouchId(pid as u64),
                phase: TouchPhase::Began,
                position: TouchPoint::new(local.0, local.1),
                window_position: TouchPoint::new(ev.client_x() as f32, ev.client_y() as f32),
                timestamp_ns: timestamp_ns(&ev),
                force: None,
            };
            // Born batched via the core `on_touch` cycle wrapper.
            if (handler)(&te).consumed {
                ev.stop_propagation();
            }
        });
    }

    // pointermove — Moved for pointers in `active`; `Hovered` for unpressed
    // mouse/pen motion (touch never hovers — an inactive touch move is stray).
    //
    // Hover has no pointerdown to sample the element origin at, and reading
    // `getBoundingClientRect` per move is the layout-flush cost the origin
    // cache above exists to avoid — so hover keeps its own origin cache,
    // refreshed at most every 200ms (a presence cursor doesn't need per-pixel
    // rect freshness across scrolls).
    let hover_origin: Rc<RefCell<Option<(f64, (f64, f64))>>> = Rc::new(RefCell::new(None));
    {
        let handler = handler.clone();
        let active = active.clone();
        let captured = captured.clone();
        let origins = origins.clone();
        let element_for_capture = element.clone();
        let observing = observing.clone();
        crate::glue_dom::listen_for_element_lifetime(&element, "pointermove", Default::default(), move |ev| {
            let ev: web_glue::dom::PointerEvent = web_glue::JsCast::unchecked_into(ev);
            let pid = ev.pointer_id();
            if !active.borrow().contains(&pid) {
                // A press this element observes is not hover; its moves
                // arrive through the observer route.
                if observing.borrow().contains(&pid) {
                    return;
                }
                let ptype = ev.pointer_type();
                if ptype != "mouse" && ptype != "pen" {
                    return;
                }
                let now = ev.time_stamp();
                let origin = {
                    let mut cache = hover_origin.borrow_mut();
                    match *cache {
                        Some((ts, o)) if now - ts < 200.0 => o,
                        _ => {
                            let o = element_origin(&ev);
                            *cache = Some((now, o));
                            o
                        }
                    }
                };
                let local = local_from(&ev, origin);
                let te = TouchEvent {
                    id: TouchId(pid as u64),
                    phase: TouchPhase::Hovered,
                    position: TouchPoint::new(local.0, local.1),
                    window_position: TouchPoint::new(ev.client_x() as f32, ev.client_y() as f32),
                    timestamp_ns: timestamp_ns(&ev),
                    force: None,
                };
                let _ = (handler)(&te);
                return;
            }
            set_pointer_modifiers(PointerModifiers {
                shift: ev.shift_key(),
                ctrl: ev.ctrl_key(),
                alt: ev.alt_key(),
                meta: ev.meta_key(),
            });
            // Hot path: use the origin cached at pointerdown — NO layout read.
            let origin = origins
                .borrow()
                .get(&pid)
                .copied()
                .unwrap_or_else(|| element_origin(&ev));
            let local = local_from(&ev, origin);
            let touch_id = TouchId(pid as u64);
            let te = TouchEvent {
                id: touch_id,
                phase: TouchPhase::Moved,
                position: TouchPoint::new(local.0, local.1),
                window_position: TouchPoint::new(ev.client_x() as f32, ev.client_y() as f32),
                timestamp_ns: timestamp_ns(&ev),
                force: pressure_to_force(ev.pressure()),
            };
            // Batching is automatic: the `on_touch` handler is wrapped in a
            // reactive cycle at attach time (see `runtime_shared::cycle`), so every
            // signal write it makes (a camera pan writes pan_x, pan_y, + a repaint
            // tick) fans out ONCE after the handler returns. Without it each write
            // triggers the reactive repaint effect separately; web coalesces those
            // to one rAF render and keeps only the LAST — which can be a no-op
            // (composite-at-origin) frame, so a pan appears frozen until the next
            // bake. Centralized in core so every backend gets it uniformly.
            let response = (handler)(&te);
            if response.consumed {
                ev.stop_propagation();
            }
            if response.claim {
                note_claim(pid);
                if !captured.borrow().contains(&pid) {
                    capture_pointer(&element_for_capture, pid, &captured);
                }
            }
        });
    }

    // selectstart — suppress the native text selection a gesture press would
    // otherwise anchor.
    //
    // A press this element consumed is a gesture, not a caret placement, and
    // on every native backend it selects nothing (AppKit labels are
    // `isSelectable: false` by default, UIKit/Android labels likewise) — so
    // the browser sweeping a highlight across whatever sits beside a drag
    // handle is a web-only divergence. It is also the *visible* half of a
    // gesture that failed to pick up: the drag silently doesn't happen and
    // the user gets a stray highlight, which reads as a styling bug.
    //
    // Cancelling `selectstart` is the narrow tool for this. The two
    // alternatives are both worse:
    //   - `preventDefault()` on the consumed `pointerdown` suppresses the
    //     compatibility `mousedown`, and the browser's focus move IS that
    //     event's default action — the framework relies on exactly this
    //     elsewhere (`mark_preserves_focus`). Cancelling it here would stop
    //     a press on a gesture surface from focusing anything inside it and
    //     from blurring whatever was focused before, so a text input inside
    //     a draggable card would go dead.
    //   - `user-select: none` written inline on the element is an
    //     INLINE declaration, so it would outrank the stylesheet rule the
    //     style system emits for the `user_select` prop — an author could no
    //     longer opt a gesture surface back into selection at all.
    //
    // Gated on a live consumed press so ordinary selection through this
    // element (no gesture in flight) is untouched, and skipped when the
    // press landed somewhere that owns its own selection — an editable
    // field, or a subtree the author opted back in
    // (`target_owns_its_selection`).
    {
        let active = active.clone();
        let observing = observing.clone();
        crate::glue_dom::listen_for_element_lifetime(&element, "selectstart", Default::default(), move |ev| {
            let pressed = !active.borrow().is_empty() || !observing.borrow().is_empty();
            if !pressed || target_owns_its_selection(&ev) {
                return;
            }
            ev.prevent_default();
        });
    }

    // pointerup — Ended. pointercancel — Cancelled. Both are pure delegations
    // to `finish`; the window safety net calls the same closure for a release
    // that never reaches this element.
    for (event, phase) in [
        ("pointerup", TouchPhase::Ended),
        ("pointercancel", TouchPhase::Cancelled),
    ] {
        let finish = finish.clone();
        crate::glue_dom::listen_for_element_lifetime(&element, event, Default::default(), move |ev| {
            let ev: web_glue::dom::PointerEvent = web_glue::JsCast::unchecked_into(ev);
            finish(&ev, phase);
        });
    }
}

/// Finishes one live gesture: `(event, phase)` → deliver `Ended` / `Cancelled`
/// to the element that owns the pointer. Boxed so the element's own listeners
/// and the shared window net can call the identical code path.
type GestureFinish = dyn Fn(&PointerEvent, TouchPhase);

/// Page-level state for the off-element release safety net.
struct WindowNet {
    /// Have the two shared listeners been attached to `window`? Set even when
    /// there is no `window` to attach to — the condition can't change, so
    /// retrying per gesture would only cost a lookup per press.
    installed: bool,
    /// How many listeners actually landed on `window`. Read by the regression
    /// test; the invariant is that it never exceeds 2 no matter how many
    /// elements subscribe.
    listener_count: usize,
    /// Pointers currently mid-gesture → the finisher of the element that owns
    /// them. At most one entry per pointer id: a `Began` only enters an
    /// element's `active` set when that element's handler CONSUMED it, and a
    /// consumed `Began` stops propagating, so two elements can never both own
    /// the same pointer. Entries are added at `pointerdown` and removed by
    /// `finish`, so the map is bounded by the number of fingers on the glass —
    /// not by the number of subscribed elements. A gesture abandoned mid-press
    /// (element destroyed under the finger) holds its one entry until the next
    /// release for that pointer id replaces or clears it; the framework's
    /// `ScopeAlive` guard around the handler makes that late call inert.
    gestures: SmallIdMap<i32, Rc<GestureFinish>>,
}

impl WindowNet {
    const fn new() -> Self {
        Self {
            installed: false,
            listener_count: 0,
            gestures: SmallIdMap::new(),
        }
    }
}

thread_local! {
    /// The ONE `pointerup` / `pointercancel` pair on `window` that finishes a
    /// gesture whose release never reached its element — because
    /// `setPointerCapture` didn't hold, because the release landed over
    /// something else (a `pointer-events: none` drag ghost lets it fall
    /// through to whatever is beneath), or because it happened outside the
    /// window entirely. Without it a dragged element never gets its `Ended`
    /// and follows the cursor forever.
    ///
    /// Shared, and registered per live pointer rather than per element,
    /// because `window` outlives every element on the page: listeners added
    /// there for an element's benefit are never removed when the element is
    /// detached (a DOM node's own listeners die with it; `window`'s do not).
    /// Installing a pair per subscribed element therefore grew `window`'s
    /// listener list without bound in any app that mounts `on_touch` elements
    /// dynamically — a virtualized grid re-slicing on scroll added two per
    /// cell per slice, and every subsequent `pointerup` anywhere on the page
    /// was dispatched into all of them, getting monotonically slower the
    /// longer the user scrolled.
    static WINDOW_NET: RefCell<WindowNet> = RefCell::new(WindowNet::new());
}

thread_local! {
    /// Pointers whose handler claimed them (`claim: true` on any event, or
    /// the off-stream claim closure), until their gesture finishes. While
    /// one is held, every subscribed element's `touchmove` listener cancels
    /// the browser's pan and pinch. Page-wide, not per element: touch
    /// events go to the element the touch STARTED on and bubble from there,
    /// while the claim may come from an ancestor that owns the pointer, and
    /// a touch's `Touch.identifier` is not its `pointerId`, so the two
    /// streams cannot be matched finger by finger. Bounded by the fingers
    /// on the glass.
    static CLAIMED: RefCell<SmallIdSet<i32>> = RefCell::new(SmallIdSet::new());
}

fn note_claim(pid: i32) {
    CLAIMED.with(|c| {
        c.borrow_mut().insert(pid);
    });
}

fn release_claim(pid: i32) {
    CLAIMED.with(|c| {
        c.borrow_mut().remove(&pid);
    });
}

fn is_claimed(pid: i32) -> bool {
    CLAIMED.with(|c| c.borrow().contains(&pid))
}

fn any_claimed() -> bool {
    CLAIMED.with(|c| !c.borrow().is_empty())
}

/// Arm the window safety net for `pid`, attaching the shared listeners on
/// first use.
fn register_gesture(pid: i32, finish: &Rc<GestureFinish>) {
    ensure_window_net();
    WINDOW_NET.with(|net| {
        net.borrow_mut().gestures.insert(pid, finish.clone());
    });
}

/// Disarm the net for `pid`. Called from `finish` — i.e. from BOTH completion
/// routes — so a gesture is unregistered exactly once, whichever route ends it.
fn unregister_gesture(pid: i32) {
    WINDOW_NET.with(|net| {
        net.borrow_mut().gestures.remove(&pid);
    });
}

/// Attach the shared `pointerup` / `pointercancel` listeners to `window`, once
/// per thread (i.e. once per page).
fn ensure_window_net() {
    let first = WINDOW_NET.with(|net| {
        let mut net = net.borrow_mut();
        let first = !net.installed;
        net.installed = true;
        first
    });
    if !first {
        return;
    }
    let Some(win) = web_glue::dom::window() else {
        return;
    };
    for (event, phase) in [
        ("pointerup", TouchPhase::Ended),
        ("pointercancel", TouchPhase::Cancelled),
    ] {
        // Deliberately permanent, and the one place in this module where that
        // is correct: two listeners for the lifetime of the page, sized by
        // nothing. `window` roots the JS function (and is never collected, so
        // neither is the closure).
        crate::glue_dom::listen_for_element_lifetime(&win, event, Default::default(), move |ev| {
            let ev: PointerEvent = ev.unchecked_into();
            // Clone the finisher OUT of the map before calling it: `finish`
            // re-enters `unregister_gesture`, which needs the same `RefCell`
            // mutably, so the read borrow must be released first.
            let finish = WINDOW_NET
                .with(|net| net.borrow().gestures.get(&ev.pointer_id()).cloned());
            if let Some(finish) = finish {
                finish(&ev, phase);
            }
        });
        WINDOW_NET.with(|net| net.borrow_mut().listener_count += 1);
    }
}

/// What the page knows about the secondary press in flight. See
/// [`PRESS_NOTE`].
struct PressNote {
    /// Have the two capture listeners been attached to `window`?
    installed: bool,
    /// Written by element `pointerdown` listeners during the CURRENT press:
    /// `Some(consumed)` once any of them delivered it as a Secondary `Began`.
    /// Reset to `None` by the capture `pointerdown` that opens every press.
    pending: Option<bool>,
    /// What element `contextmenu` listeners read for the event being
    /// dispatched right now: `pending`, moved here by the capture
    /// `contextmenu` listener before any element hears it.
    current: Option<bool>,
}

thread_local! {
    /// Whether the press a `contextmenu` belongs to already reached app code
    /// through `pointerdown` — kept for the PAGE, never per element.
    ///
    /// Not per element: a per-element note (written by that element's
    /// `pointerdown`, taken by its own `contextmenu`) holds only while both
    /// events hit the same element, and the most common thing a secondary
    /// press does breaks it: it OPENS something. A context menu mounted from
    /// the `pointerdown` brings its outside-click catcher — a full-screen
    /// `on_touch` backdrop — and the browser hit-tests the `contextmenu` that
    /// follows the same click onto that catcher, not onto the row that was
    /// pressed. The catcher heard no `pointerdown`, so it would conclude the
    /// browser had withheld the press (the Chrome/macOS shape) and
    /// synthesize a second Secondary `Began` — which a `Dismiss` backdrop
    /// answers by dismissing, so every right-click menu would open and close
    /// within one click.
    ///
    /// The lifecycle is bracketed by two CAPTURE listeners on `window`, which
    /// run before any element's bubble-phase listener for the same event:
    /// `pointerdown` empties `pending` (a new press, of any button, anywhere
    /// on the page), and `contextmenu` moves `pending` into `current` for
    /// that one event, so a note can serve at most one `contextmenu` and
    /// cannot outlive its press. Element listeners READ `current`: a press
    /// that bubbles through nested `on_touch` elements is judged the same way
    /// by each of them, which is what the responder model needs (a
    /// consumed press stops at the first listener; an ignored one bubbles on
    /// and is re-delivered by nobody).
    ///
    /// Remaining gap, by construction: a delivered secondary press whose
    /// `contextmenu` never fires, followed by a pointerdown-less Chrome
    /// Ctrl-click with no press of any kind in between, reads the first
    /// press's note. No browser is known to produce that sequence.
    static PRESS_NOTE: RefCell<PressNote> = const {
        RefCell::new(PressNote {
            installed: false,
            pending: None,
            current: None,
        })
    };
}

/// Record that the current press was delivered as a Secondary `Began` by a
/// `pointerdown` listener, and whether that handler consumed it. Several
/// listeners can deliver one press as it bubbles; consumed by any of them
/// is consumed.
fn note_secondary_delivered(consumed: bool) {
    PRESS_NOTE.with(|note| {
        let mut note = note.borrow_mut();
        note.pending = Some(note.pending.unwrap_or(false) || consumed);
    });
}

/// The note for the `contextmenu` being dispatched. `None` means no
/// `pointerdown` delivered this press, so the listener must.
fn contextmenu_press_note() -> Option<bool> {
    PRESS_NOTE.with(|note| note.borrow().current)
}

/// Attach the two capture listeners that bracket [`PRESS_NOTE`], once per
/// page. Called from [`install`], so they exist before the first press any
/// subscribed element can hear.
fn ensure_press_note() {
    let first = PRESS_NOTE.with(|note| {
        let mut note = note.borrow_mut();
        let first = !note.installed;
        note.installed = true;
        first
    });
    if !first {
        return;
    }
    let Some(win) = web_glue::dom::window() else {
        return;
    };
    // Permanent for the same reason as `WINDOW_NET`'s pair: two listeners
    // for the life of the page, sized by nothing. `window` roots them.
    // Capture phase: `window` hears each before any element does.
    let capture = crate::glue_dom::capture(true);
    crate::glue_dom::listen_for_element_lifetime(&win, "pointerdown", capture, move |_| {
        PRESS_NOTE.with(|note| note.borrow_mut().pending = None);
    });
    crate::glue_dom::listen_for_element_lifetime(&win, "contextmenu", capture, move |_| {
        PRESS_NOTE.with(|note| {
            let mut note = note.borrow_mut();
            note.current = note.pending.take();
        });
    });
}

/// Delivers one later event of an observed press to one observer, in its
/// element's coordinates (origin sampled at its `pointerdown`).
type ObserverDeliver = dyn Fn(&PointerEvent, TouchPhase) -> TouchResponse;

/// One element watching a press it did not consume.
struct Observer {
    deliver: Rc<ObserverDeliver>,
    /// Make the element the pointer's owner (taking the press over).
    promote: Rc<dyn Fn(&PointerEvent)>,
    element: Element,
}

thread_local! {
    /// Pointers with observers → those observers, deepest first (the order
    /// the `pointerdown` bubbled through them).
    ///
    /// An observer cannot hear the rest of its press through its own
    /// listeners: the owner's `setPointerCapture` retargets every later
    /// event to the owner, which is an ANCESTOR, so the event never passes
    /// through the observer's element. The page therefore routes them:
    /// capture-phase `pointermove` / `pointerup` / `pointercancel` listeners
    /// on `window` run before any element hears the event, offer it to the
    /// observers, and let it continue to the owner unless one consumed it.
    /// That one takes the press over: the owner's `finish` delivers
    /// `Cancelled`, the other observers get `Cancelled`, the taker is
    /// promoted to owner (capture included), and propagation stops so the
    /// event reaches no one twice. This is `runtime_shared::touch::router`'s
    /// rule, realized in DOM events.
    static OBSERVERS: RefCell<std::collections::HashMap<i32, Vec<Observer>>> =
        RefCell::new(std::collections::HashMap::new());
    static OBSERVER_NET_INSTALLED: Cell<bool> = const { Cell::new(false) };
}

/// Attach the page's observer route to `window`, once per page: five
/// permanent listeners sized by nothing (see [`OBSERVERS`]).
fn ensure_observer_net() {
    if OBSERVER_NET_INSTALLED.with(|i| i.replace(true)) {
        return;
    }
    let Some(win) = web_glue::dom::window() else {
        return;
    };
    let capture = crate::glue_dom::capture(true);
    // A new press of a pointer id drops observers a lost release left
    // behind, cancelling them so their recognizers reset.
    crate::glue_dom::listen_for_element_lifetime(&win, "pointerdown", capture, move |ev| {
        let ev: PointerEvent = ev.unchecked_into();
        // A claim a lost release left behind would block every later
        // swipe on the page.
        release_claim(ev.pointer_id());
        let stale = OBSERVERS.with(|o| o.borrow_mut().remove(&ev.pointer_id()));
        for o in stale.into_iter().flatten() {
            (o.deliver)(&ev, TouchPhase::Cancelled);
        }
    });
    // Bubble phase: reached only when no element consumed the press (a
    // consumer stops propagation). Observers with no owner still need the
    // rest of the press when the pointer leaves their element, so the
    // deepest one captures it. Capture is delivery only; the route above
    // still hands the events out.
    crate::glue_dom::listen_for_element_lifetime(&win, "pointerdown", Default::default(), move |ev| {
        let ev: PointerEvent = ev.unchecked_into();
        let pid = ev.pointer_id();
        let deepest = OBSERVERS.with(|o| o.borrow().get(&pid).and_then(|l| l.first().map(|o| o.element.clone())));
        if let Some(element) = deepest {
            #[cfg(test)]
            record_capture_attempt(pid);
            let _ = element.set_pointer_capture(pid);
        }
    });
    for (event, phase) in [
        ("pointermove", TouchPhase::Moved),
        ("pointerup", TouchPhase::Ended),
        ("pointercancel", TouchPhase::Cancelled),
    ] {
        crate::glue_dom::listen_for_element_lifetime(&win, event, capture, move |ev| {
            let ev: PointerEvent = ev.unchecked_into();
            route_to_observers(&ev, phase);
        });
    }
}

/// Offer one later event of a press to its observers, deepest first. See
/// [`OBSERVERS`] for the takeover rule.
fn route_to_observers(ev: &PointerEvent, phase: TouchPhase) {
    let pid = ev.pointer_id();
    let ends = matches!(phase, TouchPhase::Ended | TouchPhase::Cancelled);
    // Out of the map while handlers run: one may start another press.
    let Some(list) = OBSERVERS.with(|o| o.borrow_mut().remove(&pid)) else {
        return;
    };
    let mut taker = None;
    for (k, o) in list.iter().enumerate() {
        let r = (o.deliver)(ev, phase);
        if r.consumed && phase != TouchPhase::Cancelled {
            taker = Some((k, r));
            break;
        }
    }
    let Some((k, taken)) = taker else {
        if !ends {
            OBSERVERS.with(|o| o.borrow_mut().insert(pid, list));
        }
        return;
    };
    // The press is the taker's now: the owner and the other observers are
    // cancelled instead of hearing this event.
    let owner = WINDOW_NET.with(|net| net.borrow().gestures.get(&pid).cloned());
    if let Some(finish) = owner {
        finish(ev, TouchPhase::Cancelled);
    }
    for (j, o) in list.iter().enumerate() {
        if j != k {
            (o.deliver)(ev, TouchPhase::Cancelled);
        }
    }
    if !ends {
        (list[k].promote)(ev);
        if taken.claim {
            note_claim(pid);
        }
    }
    ev.stop_propagation();
}

/// Test hook: how many observers the page holds for `pid`.
#[cfg(test)]
pub(crate) fn observer_count(pid: i32) -> usize {
    OBSERVERS.with(|o| o.borrow().get(&pid).map_or(0, Vec::len))
}

/// Test hook: `(window listeners installed, gestures currently armed)`.
#[cfg(test)]
pub(crate) fn window_net_stats() -> (usize, usize) {
    WINDOW_NET.with(|net| {
        let net = net.borrow();
        (net.listener_count, net.gestures.len())
    })
}

/// Make `el` "swallow" a press from any ancestor `on_touch` gesture
/// recognizer — the web equivalent of native's single-view touch delivery.
///
/// On native, tapping a `Button` / `Pressable` / `Link` delivers the touch
/// to that control only (AppKit sends `mouseDown` to the hit `NSButton` /
/// tappable `FlippedView`; the responder chain stops there), so a parent
/// view's `on_touch` tap never also fires. On web those controls activate
/// through a native `click` listener, which lives in a DIFFERENT event
/// channel from the framework's pointer-based `on_touch` responder chain —
/// so without this, pressing a button INSIDE an `on_touch` view (a clickable
/// table row, a tappable card) fires BOTH the button and the ancestor.
///
/// One bubble-phase `pointerdown` listener that `stop_propagation`s closes
/// the gap: the button is deeper than the ancestor, so its listener runs
/// first and halts the `pointerdown` before the ancestor's `on_touch`
/// listener sees it. That ancestor therefore never records this pointer in
/// its `active` set, so its `pointerup`/`pointermove`/`pointercancel`
/// listeners all early-return (see `install`) and no ancestor tap is
/// recognized. The control's OWN `click` is untouched — `stop_propagation`
/// halts bubbling, not the browser's click synthesis.
pub(crate) fn swallow_ancestor_touch(el: &web_glue::dom::Element) {
    swallow_ancestor_press(el);

    // The swallow must extend to `contextmenu`: an ancestor `on_touch`
    // element's contextmenu listener SYNTHESIZES a Secondary `Began` when no
    // pointerdown preceded it (see `install`) — and stopping the control's
    // `pointerdown` above guarantees exactly that "no pointerdown" state at
    // the ancestor. Without this, right-clicking a Button inside an
    // `on_touch` row would deliver the row a secondary press its control
    // swallowed. `preventDefault` keeps the native menu suppressed over the
    // control: stopping propagation means the ancestor's listener no longer
    // sees the bubbled event to suppress it.
    crate::glue_dom::listen_for_element_lifetime(&el, "contextmenu", Default::default(), move |ev| {
        let ev: web_glue::dom::MouseEvent = web_glue::JsCast::unchecked_into(ev);
        ev.prevent_default();
        ev.stop_propagation();
    });
}

/// [`swallow_ancestor_touch`] for a control whose native context menu is part of
/// the control: a text field's paste and spellcheck, which a clickable row must
/// not take away. The `contextmenu` stops here without `preventDefault`, so the
/// ancestor neither synthesizes a secondary press nor suppresses the menu.
pub(crate) fn swallow_ancestor_touch_keeping_menu(el: &web_glue::dom::Element) {
    swallow_ancestor_press(el);
    stop_contextmenu(el);
}

fn stop_contextmenu(el: &web_glue::dom::Element) {
    crate::glue_dom::listen_for_element_lifetime(&el, "contextmenu", Default::default(), move |ev| {
        ev.stop_propagation();
    });
}

fn swallow_ancestor_press(el: &web_glue::dom::Element) {
    super::hit_slop::mark_owner(el);
    swallow_ancestor_press_unmarked(el);
}

fn swallow_ancestor_press_unmarked(el: &web_glue::dom::Element) {
    crate::glue_dom::listen_for_element_lifetime(&el, "pointerdown", Default::default(), move |ev| {
        let ev: web_glue::dom::PointerEvent = web_glue::JsCast::unchecked_into(ev);
        ev.stop_propagation();
    });
}

/// Implementation of `InputOps::claim_touch` —
/// external claim invoked when a handler returned `claim: true` via
/// any route other than the local `pointerdown` / `pointermove`
/// callback we wired above (today there's no such route on web, but
/// the trait method exists for symmetry with iOS / Android where the
/// framework dispatches and the backend claims).
///
/// In practice on web, claims happen inline in the listener closure
/// (where we have the live `PointerEvent` to pass to
/// `setPointerCapture`, and record the claim in [`CLAIMED`]), and an
/// off-stream claim goes through the closure published with
/// `set_active_touch_claim`. This method is a no-op fallback.
#[allow(dead_code)]
pub(crate) fn claim(_b: &mut WebBackend, _node: &Node, _touch_id: TouchId) {
    // No-op on web; see doc comment.
}

/// A `button == 0` mouse press with Ctrl held on macOS: the OS's secondary
/// press, which Chrome and Firefox still report as `button == 0` (see the
/// `pointerdown` listener in [`install`] and [`ctrl_click_is_secondary`]).
/// Mouse only: a Ctrl-held *touch* (iPad with a hardware keyboard reports
/// platform "MacIntel") is not a click at all.
pub(crate) fn is_mac_ctrl_click(ev: &web_glue::dom::PointerEvent) -> bool {
    ev.button() == 0 && ev.ctrl_key() && ev.pointer_type() == "mouse" && ctrl_click_is_secondary()
}

thread_local! {
    /// Cached "is this browser running on macOS" — `None` until first sampled.
    /// Tests override it via [`force_ctrl_click_fold`] so both branches are
    /// exercised deterministically regardless of the test host's OS.
    static CTRL_CLICK_FOLDS: Cell<Option<bool>> = const { Cell::new(None) };
}

/// Whether a `button == 0` press with Ctrl held should be classified as
/// [`PointerButton::Secondary`] — true exactly on macOS, where Ctrl-click *is*
/// the OS's secondary press (`PointerButton`'s docs promise this folding).
/// Browsers disagree on doing the fold themselves (Safari does at
/// `pointerdown`; Chrome and Firefox deliver a primary-with-ctrlKey and leave
/// it to us), so the backend applies it uniformly. On Windows/Linux Ctrl-click
/// is genuinely a modified primary press (add-to-selection idioms), so the
/// fold must NOT apply there.
///
/// `navigator.platform` ("MacIntel", …) is sampled once and cached: it's
/// deprecated-but-universal, and the alternatives (UA parsing,
/// `userAgentData.platform`) are async or no more reliable.
fn ctrl_click_is_secondary() -> bool {
    CTRL_CLICK_FOLDS.with(|c| {
        if let Some(v) = c.get() {
            return v;
        }
        let v = web_glue::dom::window()
            .map(|w| w.navigator().platform().unwrap_or_default().starts_with("Mac"))
            .unwrap_or(false);
        c.set(Some(v));
        v
    })
}

/// Test hook: pin (or with `None`, un-pin) the macOS Ctrl-click fold so tests
/// can exercise both the mac and non-mac classification on any host.
#[cfg(test)]
pub(crate) fn force_ctrl_click_fold(v: Option<bool>) {
    CTRL_CLICK_FOLDS.with(|c| c.set(v));
}

/// The listener element's top-left in viewport (client) coordinates.
/// **This is the one `getBoundingClientRect` call** — a forced synchronous
/// layout flush — so it is made once per gesture (at `pointerdown`) and the
/// result is cached for the gesture's moves. Returns `(0, 0)` if the target
/// isn't an element, which makes [`local_from`] hand back raw client
/// coordinates — a same-frame approximation, better than nothing.
///
/// Takes `&MouseEvent` (not `&PointerEvent`) so the `contextmenu` path —
/// a plain MouseEvent in Firefox — can share it; `PointerEvent` call sites
/// deref-coerce. Same for [`local_from`] / [`timestamp_ns`].
fn element_origin(ev: &MouseEvent) -> (f64, f64) {
    let Some(target) = ev.current_target() else {
        return (0.0, 0.0);
    };
    let Some(el) = target.dyn_ref::<web_glue::dom::Element>() else {
        return (0.0, 0.0);
    };
    let rect = el.get_bounding_client_rect();
    (rect.x(), rect.y())
}

/// Element-local position = client position − element origin. Pure arithmetic,
/// no layout read.
fn local_from(ev: &MouseEvent, origin: (f64, f64)) -> (f32, f32) {
    (
        ev.client_x() as f32 - origin.0 as f32,
        ev.client_y() as f32 - origin.1 as f32,
    )
}

/// Convert the event's `timeStamp` (DOMHighResTimeStamp, ms with
/// fractional precision) to nanoseconds. Web exposes only ms-with-
/// fractions; the conversion preserves the fractional part by
/// multiplying before casting.
fn timestamp_ns(ev: &web_glue::dom::Event) -> u64 {
    (ev.time_stamp() * 1_000_000.0) as u64
}

/// Map the Pointer Events `pressure` field (0.0..=1.0 if reported)
/// onto our `force` slot. The DOM reports `0.5` for buttons that
/// don't track pressure but are active; we treat that as "no
/// information" by returning `None`. Pen / 3D-touch devices report
/// finer-grained values which pass through.
fn pressure_to_force(pressure: f32) -> Option<f32> {
    // The Pointer Events spec says non-pressure-sensitive sources
    // emit either 0.0 (no button) or 0.5 (button down). Both
    // values are sentinels rather than real measurements.
    if pressure == 0.0 || (pressure - 0.5).abs() < f32::EPSILON {
        None
    } else {
        Some(pressure)
    }
}

/// Whether the node a `selectstart` fired on owns its own text selection, and
/// so must keep it even while `surface` (the element whose listener heard it)
/// has a gesture press in flight: an editable field (its caret / drag-select
/// IS the selection), or a subtree the author opted back in, through the
/// `user_select` prop or `text(selectable = true)`. Everything else — plain
/// labels, the gesture surface itself — has no business anchoring a
/// highlight off a press the handler took.
///
/// An opt-in is read three ways, because the computed value alone does not
/// tell one apart from the browser's default:
/// - an inline `user-select: text | all` on the target or an ancestor up to
///   `surface` (`text(selectable = true)` writes it inline);
/// - a computed `text | all` that is not what the page computes by default,
///   read off the root element. Blink's default is `auto`, so there any
///   `text` is the author's. WebKit computes `-webkit-user-select: text` for
///   every element, so there a plain label reads `text` too, and taking
///   that for an opt-in left Safari selecting text under every gesture
///   press (#3265);
/// - a computed `text | all` under a surface that is not selectable itself
///   (`user_select: None` on the card, `Text` on a child): the child differs
///   from its surface, in every engine.
///
/// A WebKit author `Text` on a child of a default surface is the one opt-in
/// this cannot see: it computes exactly as the default does.
///
/// `getComputedStyle` forces a style recalc, which is why this runs on
/// `selectstart` (once per press) and never on the `pointermove` hot path.
fn target_owns_its_selection(ev: &web_glue::dom::Event) -> bool {
    let Some(target) = ev.target() else {
        return false;
    };
    // A selection that starts in text fires on the Text node: its element is
    // the parent.
    let el = match target.dyn_ref::<web_glue::dom::Element>() {
        Some(el) => el.clone(),
        None => match target.dyn_ref::<web_glue::dom::Node>().and_then(|n| n.parent_element()) {
            Some(el) => el,
            None => return false,
        },
    };
    let surface: Option<web_glue::dom::Element> = ev.current_target().and_then(|t| t.dyn_into().ok());
    if let Some(html) = el.dyn_ref::<web_glue::dom::HtmlElement>() {
        if html.is_content_editable() {
            return true;
        }
    }
    if matches!(el.tag_name().as_str(), "INPUT" | "TEXTAREA") {
        return true;
    }
    // Inline opt-in on the path from the target up to the surface.
    let mut node = Some(el.clone());
    while let Some(n) = node {
        if let Some(html) = n.dyn_ref::<web_glue::dom::HtmlElement>() {
            if selects(&html.style()) {
                return true;
            }
        }
        if surface.as_ref().is_some_and(|s| AsRef::<web_glue::JsValue>::as_ref(s) == AsRef::<web_glue::JsValue>::as_ref(&n)) {
            break;
        }
        node = n.parent_element();
    }
    let Some(win) = web_glue::dom::window() else {
        return false;
    };
    let computed = |e: &web_glue::dom::Element| win.get_computed_style(e).ok().flatten();
    let Some(style) = computed(&el) else {
        return false;
    };
    if !selects(&style) {
        return false;
    }
    let page_default_selects = win
        .document()
        .and_then(|d| d.document_element())
        .and_then(|root| computed(&root))
        .is_some_and(|s| selects(&s));
    if !page_default_selects {
        return true;
    }
    surface.and_then(|s| computed(&s)).is_some_and(|s| !selects(&s))
}

/// Whether a style declaration says `user-select: text | all`, in either
/// spelling: Safari only landed the unprefixed property recently, and the
/// style system emits both (see `css::rules_to_css`).
fn selects(style: &web_glue::dom::CssStyleDeclaration) -> bool {
    ["user-select", "-webkit-user-select"].iter().any(|prop| {
        matches!(style.get_property_value(prop).unwrap_or_default().as_str(), "text" | "all")
    })
}

/// Call `Element.setPointerCapture(pointer_id)` and record the
/// capture in `captured`. Suppresses the call on browsers that
/// haven't implemented it (we fall back to what the element's own
/// listeners hear).
fn capture_pointer(element: &Element, pointer_id: i32, captured: &Rc<RefCell<SmallIdSet<i32>>>) {
    #[cfg(test)]
    record_capture_attempt(pointer_id);
    let _ = element.set_pointer_capture(pointer_id);
    captured.borrow_mut().insert(pointer_id);
}

#[cfg(test)]
thread_local! {
    /// Pointer ids `capture_pointer` was called for, newest last. The browser
    /// itself refuses `setPointerCapture` for a synthetic pointer id (it
    /// matches no *active* pointer, so it throws `NotFoundError` and
    /// `hasPointerCapture` stays false), so a wasm test can only observe that
    /// the backend ASKED — which is the decision under test.
    static CAPTURE_ATTEMPTS: RefCell<Vec<i32>> = const { RefCell::new(Vec::new()) };
}

#[cfg(test)]
fn record_capture_attempt(pointer_id: i32) {
    CAPTURE_ATTEMPTS.with(|c| c.borrow_mut().push(pointer_id));
}

/// Test hook: drain the pointer ids captured since the last call.
#[cfg(test)]
pub(crate) fn take_capture_attempts() -> Vec<i32> {
    CAPTURE_ATTEMPTS.with(|c| std::mem::take(&mut *c.borrow_mut()))
}
