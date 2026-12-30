//! Hit slop on the web: a press that lands just past a control's box goes to
//! the control (`runtime_shared::touch::hit_slop`, which decides; this module
//! describes the DOM to it and delivers the result).
//!
//! ## What marks a press owner
//!
//! `touch::swallow_ancestor_press` and `touch::install` set
//! [`OWNER_ATTR`] on every pressable, button, link, toggle, text field and
//! `on_touch` element (a slider and embedded content included, as they own
//! their own presses), and `focusable::set_focusable` sets
//! [`FOCUSABLE_ATTR`] on a focusable view. The scan leaves out sliders,
//! embedded content and scrollers (`hit_slop_policy::CANDIDATE_SELECTOR`):
//! they take no slop. The marks are how the scan finds candidates, and
//! `elementFromPoint` plus the nearest marked ancestor is the ordinary hit
//! test. A hydrated node is marked by the same calls, as the hydrating
//! backend runs the same `create` path.
//!
//! ## What a press does
//!
//! One set of capture listeners on `document`, installed with the backend
//! and detached when it drops:
//!
//! - `pointerdown` (primary button): resolve the press. When it goes to a
//!   control, the original is stopped (`stopPropagation`: nothing at or
//!   below the document sees it, and what is above and beside it, such as
//!   the window's own capture listeners, saw it before this one ran) and a
//!   copy goes to the element the ordinary hit test finds inside the control
//!   at the probe point. The copy keeps the finger's real coordinates, so
//!   view-local positions can fall outside the box. The copy is flagged
//!   ([`is_copy`]); the resolver and the app-level pointer source skip
//!   flagged events. `setPointerCapture` works from a copy, because the
//!   pointer really is down.
//! - `mousedown` of that press: the browser's compatibility event goes to
//!   the element the press began on, so it is stopped and cancelled (no
//!   focus move or text selection there) and a copy goes to the control. A
//!   copy nothing cancels is followed by focusing the control, which an
//!   untrusted event does not do by itself. A press whose `pointerdown` copy
//!   was cancelled gets no `mousedown` copy, as the browser sends none then.
//! - `click` of that press: a click already aimed at the control (a press
//!   its own handlers captured) goes through. Any other is stopped and
//!   cancelled, and when the release was within the tap area a copy with
//!   the same `detail` and modifiers goes to the control, which keeps a
//!   link's modifier-key and `target` behaviour and a press-down pressable's
//!   once-only firing (`element.click()` has `detail` 0 and would fire it
//!   twice). A release outside the tap area presses nothing.
//! - `pointerup` / `pointercancel`: the pressed mark comes off.
//!
//! The pressed mark ([`css::PRESSED_ATTR`]) goes on the element the copy
//! went to and its ancestors, as `:active` would, and comes off on release,
//! cancel, click, the next press or when the backend drops.
//!
//! ## Why the other press listeners on `document` and `window` are safe
//!
//! The original `pointerdown`, `mousedown` and `click` still reach every
//! listener that runs before this one (all of `window`'s capture phase, and
//! any `document` capture listener registered earlier) and every other
//! `document` capture listener; they stop only before the target phase. The
//! copies then pass through the whole path again. So a listener on those
//! paths hears a slop press twice, once as the original and once as the copy:
//!
//! - `touch.rs` press note (`window`, capture `pointerdown`): clears a note;
//!   clearing twice is the same.
//! - `touch.rs` observer net (`window`, capture `pointerdown`): drops stale
//!   observers and a stale claim for the pointer; nothing is left for the
//!   copy to drop. Its bubble `pointerdown` never sees the original (stopped)
//!   and sees the copy once, so the deepest observer captures once.
//! - `touch.rs` window net and observer route (`pointerup`, `pointercancel`,
//!   `pointermove`): they react to the original release and cancel, which
//!   are not copied; each finishes a gesture once, whoever armed it.
//! - `app_pointer.rs` (`document` capture `mousedown`, `mouseup`,
//!   `pointermove`, `pointerdown`): reports the original, at the finger's real
//!   position, and skips the copies ([`is_copy`]), so one press is one `Down`.
//! - `app_state_source.rs` (`document`): the activation listeners drop
//!   themselves after the first event; the activity listeners set a flag.
//!   Neither counts events.
//! - `portal.rs` (`window` `keydown`, `scroll`, `resize`; `document`
//!   `focusin`): none listens to a press. The focus trap hears the `focusin`
//!   the control's focus step causes, as it hears one from a real press.
//! - `focus_retention.rs`: its capture listener sits below `document`, so it
//!   hears the copy only, which is aimed inside the region when the control
//!   is, and cancels the copy's `pointerdown`.
//!
//! ## Limits
//!
//! - A drag handle pressed in its slop by a finger, inside a scroller, can't
//!   stop the browser's scroll: touch events stay with the element first
//!   touched, and a page-wide non-passive listener would slow every scroll.
//!   The scroll wins and the handle hears `Cancelled`.
//! - A press in the slop of a text field focuses it but does not place the
//!   caret where the finger is.
//! - A browser without `@property` (Safari before 16.4, Firefox before 128)
//!   takes boxes only: the scan reads nothing there.

use std::cell::RefCell;
use std::rc::Rc;

use runtime_shared::touch::hit_slop::{self, HitAt, HitRect, HitSlop, HitSlopTree, SlopCandidate};
use runtime_shared::TouchPoint;
use web_glue::dom::{Document, Element, Event, ListenerOptions, MouseEvent, Node, PointerEvent};
use web_glue::{JsCast, JsValue};

use crate::hit_slop_policy::{self as policy, Click, MouseDown};

/// Set on a pressable, button, link, toggle, text field and `on_touch`
/// element: a press owner.
pub(crate) const OWNER_ATTR: &str = "data-iy-owner";
/// Set on a focusable view. Separate from [`OWNER_ATTR`] so a view that
/// stops being focusable drops only its own mark.
pub(crate) const FOCUSABLE_ATTR: &str = "data-iy-focusable";

web_glue::import! {
    /// Every marked element within `m` px of (`x`, `y`), flattened to
    /// `[element, left, top, width, height, top slop, right slop, bottom
    /// slop, left slop, min size, overflow-x, overflow-y, tag name]` with the five
    /// slop values as the computed custom properties (strings). Empty
    /// without `@property`: unregistered properties inherit, so reading them
    /// would give a child its parent's slop.
    fn js_hit_scan(sel: usize, sel_len: usize, x: f32, y: f32, m: f32) -> u32 = "(p, l, x, y, m) => { const out = []; if (typeof CSSPropertyRule === 'undefined') return G.add(out); const els = document.querySelectorAll(G.str(p, l)); for (let i = 0; i < els.length; i++) { const e = els[i]; const r = e.getBoundingClientRect(); if (x < r.left - m || x > r.right + m || y < r.top - m || y > r.bottom + m) continue; const s = getComputedStyle(e); out.push(e, r.left, r.top, r.width, r.height, s.getPropertyValue('--iy-hit-t'), s.getPropertyValue('--iy-hit-r'), s.getPropertyValue('--iy-hit-b'), s.getPropertyValue('--iy-hit-l'), s.getPropertyValue('--iy-hit-min'), s.overflowX, s.overflowY, e.tagName.toLowerCase()); } return G.add(out); }";
    /// Dispatch a copy of event `ev` at `target`, flagged as a copy; 1 when
    /// the copy was cancelled.
    fn js_hit_copy(ev: u32, target: u32) -> u32 = "(ev, t) => { const e = G.get(ev); const init = {}; for (const k of ['bubbles', 'cancelable', 'composed', 'view', 'detail', 'screenX', 'screenY', 'clientX', 'clientY', 'ctrlKey', 'shiftKey', 'altKey', 'metaKey', 'button', 'buttons', 'pointerId', 'width', 'height', 'pressure', 'tangentialPressure', 'tiltX', 'tiltY', 'twist', 'pointerType', 'isPrimary']) { if (k in e) init[k] = e[k]; } const c = new e.constructor(e.type, init); c.__iyHitSlopCopy = true; G.get(t).dispatchEvent(c); return c.defaultPrevented ? 1 : 0; }";
    fn js_hit_is_copy(ev: u32) -> u32 = "(ev) => G.get(ev).__iyHitSlopCopy === true ? 1 : 0";
    /// Mark `ev` as taken by a hit-slop resolver; 0 when one already did.
    fn js_hit_claim(ev: u32) -> u32 = "(ev) => { const e = G.get(ev); if (e.__iyHitSlopTaken) return 0; e.__iyHitSlopTaken = true; return 1; }";
    fn js_hit_x(ev: u32) -> f64 = "(ev) => G.get(ev).clientX";
    fn js_hit_y(ev: u32) -> f64 = "(ev) => G.get(ev).clientY";
    fn js_hit_detail(ev: u32) -> f64 = "(ev) => G.get(ev).detail || 0";
}

/// Whether `ev` is a copy this module dispatched. The resolver and the
/// app-level pointer source skip copies, which stand for a press that was
/// already seen once.
pub(crate) fn is_copy(ev: &Event) -> bool {
    unsafe { js_hit_is_copy(ev.as_js().raw()) == 1 }
}

/// `clientX`, `clientY` (unrounded) and `detail` of a mouse or pointer
/// event.
fn coords(ev: &Event) -> (TouchPoint, i32) {
    let raw = ev.as_js().raw();
    let (x, y, detail) = unsafe { (js_hit_x(raw), js_hit_y(raw), js_hit_detail(raw)) };
    (TouchPoint::new(x as f32, y as f32), detail as i32)
}

/// Mark `el` as a press owner.
pub(crate) fn mark_owner(el: &Element) {
    let _ = el.set_attribute(OWNER_ATTR, "");
}

/// A node of the DOM view tree: identity by `===`.
#[derive(Clone)]
struct El(Element);

impl PartialEq for El {
    fn eq(&self, other: &El) -> bool {
        self.0.as_js().strict_eq(other.0.as_js())
    }
}

/// The page, as [`hit_slop::resolve`] sees it.
struct Dom<'a> {
    doc: &'a Document,
    mount: &'a Element,
    /// The candidates of the latest scan, so the tap area of the one that
    /// wins can be read without a second one.
    scanned: RefCell<Vec<SlopCandidate<El>>>,
}

impl Dom<'_> {
    fn owner_of(&self, el: &Element) -> Option<El> {
        el.closest(policy::OWNER_SELECTOR).ok().flatten().map(El)
    }

    /// A portal's root, else the mount; `None` for an element in neither
    /// (another app's tree on the same page, the page's own elements).
    fn layer(&self, el: &Element) -> Option<El> {
        if let Ok(Some(root)) = el.closest(policy::LAYER_SELECTOR) {
            return Some(El(root));
        }
        self.mount.contains(Some(el.unchecked_ref::<Node>())).then(|| El(self.mount.clone()))
    }

    /// The tap area of `node`, as the latest scan saw it.
    fn area_of(&self, node: &El) -> Option<HitRect> {
        self.scanned.borrow().iter().find(|c| c.node == *node).map(|c| c.slop.reach(c.own))
    }
}

impl HitSlopTree for Dom<'_> {
    type Node = El;

    fn hit_at(&self, p: TouchPoint) -> Option<HitAt<El>> {
        let el = self.doc.element_from_point(p.x, p.y)?;
        // An element in no layer of this app is a layer of its own (the
        // document), which no candidate shares.
        let layer = self.layer(&el).unwrap_or_else(|| El(self.doc.document_element().unwrap_or_else(|| el.clone())));
        Some(HitAt { owner: self.owner_of(&el), layer })
    }

    fn candidates(&self, p: TouchPoint) -> Vec<SlopCandidate<El>> {
        let (sel, len) = web_glue::string::abi(policy::CANDIDATE_SELECTOR);
        let scan = unsafe { JsValue::from_raw(js_hit_scan(sel, len, p.x, p.y, policy::SCAN_REACH_PX)) };
        let scan: web_glue::js::Array = scan.unchecked_into();
        const STRIDE: u32 = 13;
        let num = |i: u32| scan.get(i).as_f64().unwrap_or(0.0) as f32;
        let text = |i: u32| scan.get(i).as_string().unwrap_or_default();
        let mut out = Vec::new();
        for k in 0..scan.length() / STRIDE {
            let at = k * STRIDE;
            let own = HitRect::new(num(at + 1), num(at + 2), num(at + 3), num(at + 4));
            if !policy::has_area(&own) || policy::is_scroller(&text(at + 12), &text(at + 10), &text(at + 11)) {
                continue;
            }
            let slop = HitSlop {
                top: policy::parse_px(&text(at + 5)),
                right: policy::parse_px(&text(at + 6)),
                bottom: policy::parse_px(&text(at + 7)),
                left: policy::parse_px(&text(at + 8)),
                min_size: policy::parse_px(&text(at + 9)),
            };
            if slop.top <= 0.0 && slop.right <= 0.0 && slop.bottom <= 0.0 && slop.left <= 0.0 && slop.min_size <= 0.0 {
                continue;
            }
            let node = El(scan.get(at).unchecked_into::<Element>());
            out.push(SlopCandidate { node, own, slop });
        }
        *self.scanned.borrow_mut() = out.clone();
        out
    }

    fn layer_of(&self, n: &El) -> Option<El> {
        self.layer(&n.0)
    }

    fn is_ancestor(&self, a: &El, n: &El) -> bool {
        a != n && a.0.contains(Some(n.0.unchecked_ref::<Node>()))
    }

    fn clipped_at(&self, n: &El, p: TouchPoint) -> bool {
        let Some(win) = web_glue::dom::window() else { return false };
        let clips = |el: &Element| {
            win.get_computed_style(el).ok().flatten().is_some_and(|style| {
                let ox = style.get_property_value("overflow-x").unwrap_or_default();
                let oy = style.get_property_value("overflow-y").unwrap_or_default();
                policy::clips(&ox, &oy)
            })
        };
        let root = self.doc.document_element().map(El);
        // The viewport takes the root's `overflow`, or `<body>`'s when the
        // root has none, and neither box clips. On a page that scrolls,
        // their boxes end above most of its content.
        let body = self.doc.body().map(|b| El(b.unchecked_into())).filter(|_| !root.as_ref().is_some_and(|r| clips(&r.0)));
        let mut cur = n.0.parent_element().map(El);
        while let Some(at) = cur.filter(|at| root.as_ref() != Some(at)) {
            if body.as_ref() != Some(&at) && clips(&at.0) {
                let r = at.0.get_bounding_client_rect();
                if !HitRect::new(r.x() as f32, r.y() as f32, r.width() as f32, r.height() as f32).contains(p) {
                    return true;
                }
            }
            cur = at.0.parent_element().map(El);
        }
        false
    }
}

/// State the listeners share.
struct Shared {
    doc: Document,
    mount: Element,
    tracker: RefCell<policy::Tracker<El>>,
    /// The elements carrying [`css::PRESSED_ATTR`] right now.
    pressed: RefCell<Vec<Element>>,
}

impl Shared {
    /// Put the pressed mark on `from` and its ancestors, as `:active`
    /// reaches them.
    fn mark_pressed(&self, from: &Element) {
        self.unmark_pressed();
        let mut marked = Vec::new();
        let mut cur = Some(from.clone());
        while let Some(el) = cur {
            let _ = el.set_attribute(css::PRESSED_ATTR, "");
            cur = el.parent_element();
            marked.push(el);
        }
        *self.pressed.borrow_mut() = marked;
    }

    fn unmark_pressed(&self) {
        let marked = std::mem::take(&mut *self.pressed.borrow_mut());
        for el in marked {
            let _ = el.remove_attribute(css::PRESSED_ATTR);
        }
    }
}

/// The installed source: dropping it detaches the listeners and takes the
/// pressed mark off.
pub(crate) struct HitSlopSource {
    shared: Rc<Shared>,
    _listeners: Vec<web_glue::dom::Listener>,
}

impl Drop for HitSlopSource {
    fn drop(&mut self) {
        self.shared.unmark_pressed();
    }
}

impl HitSlopSource {
    /// Attach the capture listeners to `doc` for an app mounted at `mount`.
    /// `listen_fn`: a handler may cause another of these events
    /// synchronously (`el.click()` from a press handler).
    pub(crate) fn install(doc: &Document, mount: &Element) -> HitSlopSource {
        let shared = Rc::new(Shared {
            doc: doc.clone(),
            mount: mount.clone(),
            tracker: RefCell::new(policy::Tracker::default()),
            pressed: RefCell::new(Vec::new()),
        });
        let capture = ListenerOptions::CAPTURE;
        let mut listeners = Vec::new();

        let s = shared.clone();
        listeners.push(crate::glue_dom::listen_fn(doc, "pointerdown", capture, move |e| on_pointer_down(&s, e)));
        let s = shared.clone();
        listeners.push(crate::glue_dom::listen_fn(doc, "mousedown", capture, move |e| on_mouse_down(&s, e)));
        let s = shared.clone();
        listeners.push(crate::glue_dom::listen_fn(doc, "click", capture, move |e| on_click(&s, e)));
        for ty in ["pointerup", "pointercancel"] {
            let s = shared.clone();
            listeners.push(crate::glue_dom::listen_fn(doc, ty, capture, move |e| on_pointer_end(&s, e, ty == "pointercancel")));
        }
        HitSlopSource { shared, _listeners: listeners }
    }
}

fn on_pointer_down(s: &Rc<Shared>, e: Event) {
    if is_copy(&e) {
        return;
    }
    // A press of any kind ends the slop press before it.
    s.tracker.borrow_mut().clear();
    s.unmark_pressed();
    let pe: PointerEvent = e.clone().unchecked_into();
    if !policy::uses_slop(pe.button(), super::touch::is_mac_ctrl_click(&pe)) {
        return;
    }
    let (p, _) = coords(&e);
    let dom = Dom { doc: &s.doc, mount: &s.mount, scanned: RefCell::new(Vec::new()) };
    let Some(press) = hit_slop::resolve(&dom, p) else { return };
    // Another backend on the page (a second mounted app) may have taken it.
    if unsafe { js_hit_claim(e.as_js().raw()) } == 0 {
        return;
    }
    let node = press.node;
    let target = s
        .doc
        .element_from_point(press.at.x, press.at.y)
        .filter(|t| node.0.contains(Some(t.unchecked_ref::<Node>())))
        .unwrap_or_else(|| node.0.clone());
    let area = dom
        .area_of(&node)
        .unwrap_or_else(|| HitRect::new(p.x, p.y, 0.0, 0.0));
    let pointer_id = pe.pointer_id();
    // A disabled control takes the press and does nothing with it, as a
    // press on its box does; a form control would also refuse the copies.
    let inert = node.0.matches(policy::DISABLED_SELECTOR).unwrap_or(false);
    s.tracker.borrow_mut().begin(policy::SlopPress {
        pointer_id,
        node,
        target: El(target.clone()),
        cancelled: false,
        inert,
        awaiting_mousedown: true,
        area,
        released_ms: None,
    });
    e.stop_propagation();
    if inert {
        return;
    }
    s.mark_pressed(&target);
    let cancelled = unsafe { js_hit_copy(e.as_js().raw(), target.as_js().raw()) } == 1;
    s.tracker.borrow_mut().set_cancelled(pointer_id, cancelled);
}

fn on_mouse_down(s: &Rc<Shared>, e: Event) {
    if is_copy(&e) {
        return;
    }
    let me: MouseEvent = e.clone().unchecked_into();
    let (action, press) = s.tracker.borrow_mut().mousedown(me.button() == 0);
    let Some(press) = press else { return };
    // The browser's own default (focus, selection) would act at the element
    // the press began on.
    e.stop_propagation();
    e.prevent_default();
    if action == MouseDown::Replay {
        let prevented = unsafe { js_hit_copy(e.as_js().raw(), press.target.0.as_js().raw()) } == 1;
        if !prevented {
            if let Some(html) = press.node.0.dyn_ref::<web_glue::dom::HtmlElement>() {
                let _ = html.focus_prevent_scroll();
            }
        }
    }
}

fn on_click(s: &Rc<Shared>, e: Event) {
    if is_copy(&e) {
        return;
    }
    let (at, detail) = coords(&e);
    let target = e.target().and_then(|t| t.dyn_into::<Node>().ok());
    let (action, press) = s.tracker.borrow_mut().click(
        detail,
        |node| node.0.contains(target.as_ref()),
        at,
        e.time_stamp(),
    );
    if press.is_some() {
        s.unmark_pressed();
    }
    match (action, press) {
        (Click::Redirect, Some(press)) => {
            e.stop_propagation();
            e.prevent_default();
            unsafe { js_hit_copy(e.as_js().raw(), press.target.0.as_js().raw()) };
        }
        (Click::Drop, Some(_)) => {
            e.stop_propagation();
            e.prevent_default();
        }
        _ => {}
    }
}

fn on_pointer_end(s: &Rc<Shared>, e: Event, cancelled: bool) {
    let time = e.time_stamp();
    let pe: PointerEvent = e.unchecked_into();
    let pe_id = pe.pointer_id();
    let ours = s.tracker.borrow().is_pointer(pe_id);
    if !ours {
        return;
    }
    s.unmark_pressed();
    if cancelled {
        // A scroll took the touch: no compatibility events or click follow.
        s.tracker.borrow_mut().clear();
    } else {
        s.tracker.borrow_mut().released(pe_id, time);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    use runtime_shared::pointer_input::{PointerPhase, PointerSink};
    use runtime_shared::TouchResponse;
    use wasm_bindgen_test::*;
    use web_glue::dom::Element;
    use web_glue::JsCast;

    use super::*;
    use crate::WebBackend;

    wasm_bindgen_test_configure!(run_in_browser);

    pub(crate) fn doc() -> Document {
        web_glue::dom::window().unwrap().document().unwrap()
    }

    fn num(v: f64) -> JsValue {
        JsValue::from_f64(v)
    }

    /// A bubbling, cancelable event of `class` at (`x`, `y`) for pointer 1:
    /// what a browser sends for a primary press, minus its trust.
    pub(crate) fn synth(class: &str, ty: &str, x: f64, y: f64, extra: &[(&str, JsValue)]) -> Event {
        let init = web_glue::js::Object::new();
        let base = [
            ("bubbles", JsValue::from(true)),
            ("cancelable", JsValue::from(true)),
            ("composed", JsValue::from(true)),
            ("clientX", num(x)),
            ("clientY", num(y)),
            ("pointerId", num(1.0)),
            ("pointerType", JsValue::from_str("touch")),
            ("isPrimary", JsValue::from(true)),
        ];
        for (k, v) in base.iter().chain(extra.iter()) {
            web_glue::js::Reflect::set(init.as_ref(), &JsValue::from_str(k), v).unwrap();
        }
        web_glue::dom::new_event(class, ty, &init).expect("construct event")
    }

    pub(crate) fn fire(target: &Element, ev: &Event) -> bool {
        let t: web_glue::dom::EventTarget = target.clone().unchecked_into();
        t.dispatch_event(ev).expect("dispatch");
        ev.default_prevented()
    }

    /// The events a browser sends for a tap at (`x`, `y`) that ends at
    /// (`rx`, `ry`): all aimed at the element under the finger (nothing
    /// captured).
    fn tap_from(x: f64, y: f64, rx: f64, ry: f64, click_extra: &[(&str, JsValue)]) {
        let target = &doc().element_from_point(x as f32, y as f32).expect("a point on the page");
        fire(target, &synth("PointerEvent", "pointerdown", x, y, &[]));
        fire(target, &synth("PointerEvent", "pointerup", rx, ry, &[]));
        fire(target, &synth("MouseEvent", "mousedown", x, y, &[]));
        fire(target, &synth("MouseEvent", "mouseup", rx, ry, &[]));
        let mut extra = vec![("detail", num(1.0))];
        extra.extend(click_extra.iter().cloned());
        fire(target, &synth("MouseEvent", "click", rx, ry, &extra));
    }

    pub(crate) fn tap(x: f64, y: f64) {
        tap_from(x, y, x, y, &[]);
    }

    /// A page: `#app` pinned to the top-left, 400 px square, so every point
    /// the tests press is over it, and the backend that listens.
    pub(crate) struct Page {
        pub(crate) backend: WebBackend,
        pub(crate) app: Element,
    }

    impl Page {
        pub(crate) fn new() -> Page {
            crate::tests::install_mount();
            let mut backend = WebBackend::new("#app");
            // The reset (with the hit-slop `@property` rules) lives in the
            // backend's sheet, created with the first styled node.
            let _ = backend.ensure_style_element();
            let app = doc().get_element_by_id("app").unwrap();
            let _ = app.set_attribute("style", "position:fixed;left:0;top:0;width:400px;height:400px;margin:0");
            Page { backend, app }
        }

        /// Absolutely position `el` in `#app` at the given box, with
        /// `extra` CSS (the hit-slop custom properties).
        pub(crate) fn place(&self, el: &Node, x: f64, y: f64, w: f64, h: f64, extra: &str) -> Element {
            let el: Element = el.clone().unchecked_into();
            let _ = el.set_attribute(
                "style",
                &format!("position:absolute;left:{x}px;top:{y}px;width:{w}px;height:{h}px;{extra}"),
            );
            self.app.append_child(el.unchecked_ref::<Node>()).unwrap();
            el
        }

        pub(crate) fn pressable(&mut self, x: f64, y: f64, w: f64, h: f64, extra: &str) -> (Element, Rc<Cell<u32>>) {
            let n = Rc::new(Cell::new(0));
            let n2 = n.clone();
            let node = self.backend.create_pressable_impl(Rc::new(move || n2.set(n2.get() + 1)), &Default::default());
            (self.place(&node, x, y, w, h, extra), n)
        }
    }

    pub(crate) const SLOP: &str = "--iy-hit-min:44px;";

    /// UC-1. A 28 px pressable with a 44 px minimum is pressed from 6 px
    /// below it (its tap area reaches 8 px each way): it fires once, wears
    /// the pressed mark exactly while the press is held, and the app-level
    /// pointer source (the page's other press listener) hears one `Down`.
    #[wasm_bindgen_test]
    fn hit_slop_a_release_pressable_fires_once_and_shows_pressed() {
        let mut page = Page::new();
        let (sink_log, sink) = pointer_log();
        page.backend.set_pointer_sink_impl(Some(sink));
        let (el, fired) = page.pressable(100.0, 100.0, 28.0, 28.0, SLOP);
        let pressed = || el.has_attribute(css::PRESSED_ATTR);

        fire(&page.app, &synth("PointerEvent", "pointerdown", 114.0, 134.0, &[]));
        assert!(pressed(), "the pressable shows pressed while held");
        assert!(page.app.has_attribute(css::PRESSED_ATTR) == pressed(), "ancestors too, as `:active` does");
        fire(&page.app, &synth("PointerEvent", "pointerup", 114.0, 134.0, &[]));
        assert!(!pressed(), "released");
        assert_eq!(fired.get(), 0, "a release pressable waits for the click");
        fire(&page.app, &synth("MouseEvent", "mousedown", 114.0, 134.0, &[("button", num(0.0))]));
        fire(&page.app, &synth("MouseEvent", "mouseup", 114.0, 134.0, &[("button", num(0.0))]));
        fire(&page.app, &synth("MouseEvent", "click", 114.0, 134.0, &[("detail", num(1.0))]));
        assert_eq!(fired.get(), 1, "fires exactly once");

        // A second press, ended by a cancel (a scroll took it): nothing
        // fires and no mark stays.
        fire(&page.app, &synth("PointerEvent", "pointerdown", 114.0, 134.0, &[]));
        assert!(pressed());
        fire(&page.app, &synth("PointerEvent", "pointercancel", 114.0, 134.0, &[]));
        assert!(!pressed(), "a cancel takes the mark off");
        assert_eq!(fired.get(), 1);

        let downs = sink_log.borrow().iter().filter(|e| e.phase == PointerPhase::Down).count();
        assert_eq!(downs, 0, "the touch compatibility mouse events are the view-level APIs' (touch pointer)");
    }

    /// The app-level source sees one `Down` for a mouse press that goes to a
    /// control through its slop: the original's, not the copy's.
    #[wasm_bindgen_test]
    fn hit_slop_the_app_pointer_source_hears_one_down() {
        let mut page = Page::new();
        let (log, sink) = pointer_log();
        page.backend.set_pointer_sink_impl(Some(sink));
        let (_el, fired) = page.pressable(100.0, 100.0, 28.0, 28.0, SLOP);
        let mouse = [("pointerType", JsValue::from_str("mouse")), ("button", num(0.0))];
        fire(&page.app, &synth("PointerEvent", "pointerdown", 114.0, 134.0, &mouse));
        fire(&page.app, &synth("MouseEvent", "mousedown", 114.0, 134.0, &[("button", num(0.0))]));
        fire(&page.app, &synth("PointerEvent", "pointerup", 114.0, 134.0, &mouse));
        fire(&page.app, &synth("MouseEvent", "mouseup", 114.0, 134.0, &[("button", num(0.0))]));
        fire(&page.app, &synth("MouseEvent", "click", 114.0, 134.0, &[("detail", num(1.0))]));
        let log = log.borrow();
        let downs: Vec<_> = log.iter().filter(|e| e.phase == PointerPhase::Down).collect();
        assert_eq!(downs.len(), 1, "one Down");
        assert_eq!(downs[0].y, 134.0, "at the finger, not at the control");
        assert_eq!(log.iter().filter(|e| e.phase == PointerPhase::Up).count(), 1);
        assert_eq!(fired.get(), 1);
    }

    /// A labelled Checkbox's shape: a row whose own `on_touch` taps (a
    /// `TapRecognizer`) holding a small pressable with a 44 px tap area. A
    /// press near the pressable but inside the row goes to the pressable
    /// alone: the copy bubbles through the pressable, whose
    /// `swallow_ancestor_touch` stops it before the row hears it. A press on
    /// the row away from the pressable taps the row (the control for this
    /// test: it would pass vacuously if the row never fired).
    #[wasm_bindgen_test]
    fn hit_slop_a_press_near_a_pressable_in_a_tapping_row_fires_once() {
        let mut page = Page::new();
        let row_taps = Rc::new(Cell::new(0u32));
        let r = row_taps.clone();
        let row: Element = doc().create_element("div").unwrap();
        page.backend.install_touch_handler_impl(
            row.unchecked_ref::<Node>(),
            runtime_shared::tap(runtime_shared::TapRecognizer::new(), move || r.set(r.get() + 1)),
        );
        let row = page.place(row.unchecked_ref::<Node>(), 60.0, 60.0, 240.0, 160.0, "");
        let n = Rc::new(Cell::new(0u32));
        let n2 = n.clone();
        let node = page.backend.create_pressable_impl(Rc::new(move || n2.set(n2.get() + 1)), &Default::default());
        let el: Element = node.unchecked_into();
        let _ = el.set_attribute(
            "style",
            &format!("position:absolute;left:40px;top:40px;width:28px;height:28px;{SLOP}"),
        );
        row.append_child(el.unchecked_ref::<Node>()).unwrap();

        // The pressable's box is page 100..128 square; 6 px below it is the row.
        assert!(
            doc().element_from_point(114.0, 134.0).unwrap().is_same_node(Some(row.unchecked_ref::<Node>())),
            "the press lands on the row, past the pressable's box"
        );
        tap(114.0, 134.0);
        assert_eq!(n.get(), 1, "the pressable in its slop fires once");
        assert_eq!(row_taps.get(), 0, "the row's own tap does not fire as well");

        tap(250.0, 200.0);
        assert_eq!(row_taps.get(), 1, "a press on the row away from the control taps the row");
        assert_eq!(n.get(), 1, "and not the pressable");

        tap(114.0, 114.0);
        assert_eq!((n.get(), row_taps.get()), (2, 1), "a press on the pressable's own box still fires it alone");
    }

    fn pointer_log() -> (Rc<RefCell<Vec<runtime_shared::pointer_input::AppPointerEvent>>>, PointerSink) {
        let log = Rc::new(RefCell::new(Vec::new()));
        let l = log.clone();
        let sink = PointerSink::new(
            move |e| {
                l.borrow_mut().push(e.clone());
                runtime_shared::pointer_input::PointerOutcome::Default
            },
            |_| {},
            || {},
        );
        (log, sink)
    }

    /// A press-down pressable fires at the `pointerdown`, once: its own
    /// `mousedown` cancel and `click` bookkeeping see the copies.
    #[wasm_bindgen_test]
    fn hit_slop_a_press_down_pressable_fires_once() {
        let mut page = Page::new();
        let n = Rc::new(Cell::new(0));
        let n2 = n.clone();
        let node = page.backend.create_pressable_on_down_impl(Rc::new(move || n2.set(n2.get() + 1)), &Default::default());
        let el = page.place(&node, 100.0, 100.0, 28.0, 28.0, SLOP);

        fire(&page.app, &synth("PointerEvent", "pointerdown", 114.0, 134.0, &[]));
        assert_eq!(n.get(), 1, "fires at the down");
        assert!(el.has_attribute(css::PRESSED_ATTR));
        fire(&page.app, &synth("PointerEvent", "pointerup", 114.0, 134.0, &[]));
        fire(&page.app, &synth("MouseEvent", "mousedown", 114.0, 134.0, &[]));
        fire(&page.app, &synth("MouseEvent", "mouseup", 114.0, 134.0, &[]));
        fire(&page.app, &synth("MouseEvent", "click", 114.0, 134.0, &[("detail", num(1.0))]));
        assert_eq!(n.get(), 1, "the release and its click fire nothing more");
        assert!(!el.has_attribute(css::PRESSED_ATTR));
    }

    /// A `<button>` fires once from slop.
    #[wasm_bindgen_test]
    fn hit_slop_a_button_fires_once() {
        let mut page = Page::new();
        let n = Rc::new(Cell::new(0));
        let n2 = n.clone();
        let action = runtime_shared::Action {
            method: "press",
            inputs: Vec::new(),
            initial: Vec::new(),
            output: None,
            fire: Rc::new(move || n2.set(n2.get() + 1)),
        };
        let node = page.backend.create_button_impl("Go", &action, None, None, &Default::default());
        let el = page.place(&node, 100.0, 100.0, 28.0, 28.0, SLOP);
        tap(114.0, 134.0);
        assert_eq!(n.get(), 1);
        assert!(!el.has_attribute(css::PRESSED_ATTR), "and the mark is gone");
    }

    /// A link keeps its click behaviour: a plain click activates it once, a
    /// click with a modifier is left to the browser (no activation), as the
    /// copy carries the original's modifier keys.
    #[wasm_bindgen_test]
    fn hit_slop_a_link_keeps_its_modifier_behaviour() {
        let mut page = Page::new();
        let n = Rc::new(Cell::new(0));
        let n2 = n.clone();
        let node = page.backend.create_link_impl(
            runtime_shared::primitives::link::LinkConfig {
                route: "home",
                // A URL a link must not open by default: no `href`, so a
                // modified click navigates nowhere.
                url: "javascript:void(0)".into(),
                external: false,
                on_activate: Rc::new(move || n2.set(n2.get() + 1)),
                new_tab: false,
            },
            &Default::default(),
        );
        page.place(&node, 100.0, 100.0, 28.0, 28.0, SLOP);
        tap(114.0, 134.0);
        assert_eq!(n.get(), 1, "a plain click activates once");
        tap_from(114.0, 134.0, 114.0, 134.0, &[("ctrlKey", JsValue::from(true))]);
        assert_eq!(n.get(), 1, "a ctrl-click is the browser's");
    }

    /// UC-7. A press above a text field with slop focuses it.
    #[wasm_bindgen_test]
    fn hit_slop_a_text_field_takes_focus() {
        let mut page = Page::new();
        let node = page.backend.create_text_input_impl("", None, Rc::new(|_| {}), None, None, false, &Default::default());
        let el = page.place(&node, 100.0, 100.0, 120.0, 30.0, "--iy-hit-t:10px;");
        tap(150.0, 95.0);
        assert!(doc().active_element().is_some_and(|a| a.as_js().strict_eq(el.as_js())), "the field is focused");
    }

    web_glue::import! {
        /// Give event `ev` the time stamp `ms`: a synthetic event is stamped
        /// when it is built, so a long press needs its stamps set.
        fn js_stamp(ev: u32, ms: f32) -> u32 = "(ev, ms) => { Object.defineProperty(G.get(ev), 'timeStamp', { value: ms }); return 0; }";
    }

    fn stamped(ev: Event, ms: f32) -> Event {
        unsafe { js_stamp(ev.as_js().raw(), ms) };
        ev
    }

    /// Bug: a press held longer than the click window was passed to
    /// whatever was under the finger, so holding a button's slop for a
    /// while and releasing pressed the row behind it.
    #[wasm_bindgen_test]
    fn hit_slop_regression_a_slow_press_still_goes_to_the_button() {
        let mut page = Page::new();
        let (row, row_n) = page.pressable(50.0, 50.0, 300.0, 120.0, "");
        let n = Rc::new(Cell::new(0));
        let n2 = n.clone();
        let inner = page.backend.create_pressable_impl(Rc::new(move || n2.set(n2.get() + 1)), &Default::default());
        let inner = page.place(&inner, 50.0, 50.0, 28.0, 28.0, SLOP);
        row.append_child(inner.unchecked_ref::<Node>()).unwrap();
        let under = doc().element_from_point(133.0, 114.0).expect("the row");
        fire(&under, &stamped(synth("PointerEvent", "pointerdown", 133.0, 114.0, &[]), 0.0));
        fire(&under, &stamped(synth("PointerEvent", "pointerup", 133.0, 114.0, &[]), 8000.0));
        fire(&under, &stamped(synth("MouseEvent", "mousedown", 133.0, 114.0, &[]), 8001.0));
        fire(&under, &stamped(synth("MouseEvent", "mouseup", 133.0, 114.0, &[]), 8002.0));
        fire(&under, &stamped(synth("MouseEvent", "click", 133.0, 114.0, &[("detail", num(1.0))]), 8003.0));
        assert_eq!((n.get(), row_n.get()), (1, 0), "held 8 s, released inside the button's tap area");
    }

    /// A `<textarea>` scrolls its own text (`overflow: auto`) and is still a
    /// press owner: a press just outside it focuses it and the page's
    /// pressable beside it hears nothing.
    #[wasm_bindgen_test]
    fn hit_slop_a_text_area_takes_slop() {
        let mut page = Page::new();
        let (_other, other_n) = page.pressable(300.0, 300.0, 40.0, 40.0, "");
        let area = page.backend.create_text_area_impl("", None, true, None, None, Rc::new(|_| {}), None, &Default::default());
        let el = page.place(&area, 100.0, 100.0, 120.0, 60.0, "--iy-hit-t:10px;");
        tap(150.0, 95.0);
        assert!(doc().active_element().is_some_and(|a| a.as_js().strict_eq(el.as_js())), "the text area is focused");
        assert_eq!(other_n.get(), 0, "nothing else is pressed");
    }

    /// UC-2. Two neighbours 10 px apart: a press 4 px from the left one goes
    /// to it, a press on the right one's box goes to the right one though the
    /// left one's tap area covers it.
    #[wasm_bindgen_test]
    fn hit_slop_two_neighbours_split_the_gap() {
        let mut page = Page::new();
        let (_left, l) = page.pressable(100.0, 100.0, 28.0, 28.0, SLOP);
        let (_right, r) = page.pressable(138.0, 100.0, 28.0, 28.0, SLOP);
        tap(132.0, 114.0);
        assert_eq!((l.get(), r.get()), (1, 0), "4 px from the left one");
        tap(150.0, 114.0);
        assert_eq!((l.get(), r.get()), (1, 1), "on the right one's box");
    }

    /// UC-3. A finger 5 px beside a button inside a pressable row presses
    /// the button, not the row.
    #[wasm_bindgen_test]
    fn hit_slop_a_button_inside_a_row_beats_the_row() {
        let mut page = Page::new();
        let (row, row_n) = page.pressable(50.0, 50.0, 300.0, 120.0, "");
        let n = Rc::new(Cell::new(0));
        let n2 = n.clone();
        let inner = page.backend.create_pressable_impl(Rc::new(move || n2.set(n2.get() + 1)), &Default::default());
        // At (100, 100) on the page: the row is its containing block.
        let inner = page.place(&inner, 50.0, 50.0, 28.0, 28.0, SLOP);
        row.append_child(inner.unchecked_ref::<Node>()).unwrap();
        // A press on the row, 5 px right of the button (its tap area reaches
        // 8 px): the element under the finger is the row.
        tap(133.0, 114.0);
        assert_eq!((n.get(), row_n.get()), (1, 0), "the button fires, the row does not");
        tap(250.0, 150.0);
        assert_eq!(row_n.get(), 1, "a press far from the button is the row's");
    }

    /// UC-4. A button flush with a clipping container's bottom edge takes no
    /// press from below the container.
    #[wasm_bindgen_test]
    fn hit_slop_stops_at_a_clipping_ancestor() {
        let mut page = Page::new();
        let clip = doc().create_element("div").unwrap();
        page.app.append_child(&clip).unwrap();
        let _ = clip.set_attribute("style", "position:absolute;left:50px;top:50px;width:200px;height:100px;overflow:hidden");
        let n = Rc::new(Cell::new(0));
        let n2 = n.clone();
        let node = page.backend.create_pressable_impl(Rc::new(move || n2.set(n2.get() + 1)), &Default::default());
        // Its box ends at the container's bottom (y = 150).
        let el: Element = node.clone().unchecked_into();
        let _ = el.set_attribute("style", &format!("position:absolute;left:20px;top:50px;width:28px;height:50px;{SLOP}"));
        clip.append_child(&node).unwrap();
        tap(84.0, 154.0);
        assert_eq!(n.get(), 0, "below the container: nothing");
        tap(84.0, 146.0);
        assert_eq!(n.get(), 1, "on the control's own box, inside the container, it is pressed as always");
    }

    /// Bug: on a page whose `<body>` has an `overflow` and scrolls, controls
    /// below the body's own box had no tap area. The viewport takes that
    /// `overflow`; the body's box clips nothing.
    #[wasm_bindgen_test]
    fn hit_slop_regression_a_scrolling_page_does_not_clip_at_the_body_box() {
        let mut page = Page::new();
        let (_el, n) = page.pressable(100.0, 100.0, 28.0, 28.0, SLOP);
        let body: Element = doc().body().unwrap().unchecked_into();
        let before = body.get_attribute("style");
        let _ = body.set_attribute("style", "overflow-x:hidden;height:50px");
        tap(114.0, 134.0);
        let _ = match &before {
            Some(style) => body.set_attribute("style", style),
            None => body.remove_attribute("style"),
        };
        assert_eq!(n.get(), 1, "the press is below the body's box and still on the page");
    }

    /// UC-6. Something that covers the control at its probe point keeps its
    /// slop press.
    #[wasm_bindgen_test]
    fn hit_slop_a_cover_blocks_the_press() {
        let mut page = Page::new();
        let (_el, n) = page.pressable(100.0, 100.0, 28.0, 28.0, SLOP);
        let cover = doc().create_element("div").unwrap();
        page.app.append_child(&cover).unwrap();
        let _ = cover.set_attribute("style", "position:absolute;left:90px;top:90px;width:60px;height:60px;background:#ccc");
        tap(114.0, 134.0);
        assert_eq!(n.get(), 0, "the toast sits on the button");
    }

    /// BR-12. A press that goes to a control completes only if the finger
    /// lifts within its tap area.
    #[wasm_bindgen_test]
    fn hit_slop_a_release_outside_the_tap_area_presses_nothing() {
        let mut page = Page::new();
        let (_el, n) = page.pressable(100.0, 100.0, 28.0, 28.0, SLOP);
        tap_from(114.0, 134.0, 300.0, 300.0, &[]);
        assert_eq!(n.get(), 0, "lifted far away");
        tap_from(114.0, 134.0, 114.0, 120.0, &[]);
        assert_eq!(n.get(), 1, "lifted on the box");
    }

    /// A disabled control stays inert: a `<button disabled>` takes the press
    /// and does nothing.
    #[wasm_bindgen_test]
    fn hit_slop_a_disabled_control_stays_inert() {
        let mut page = Page::new();
        let n = Rc::new(Cell::new(0));
        let n2 = n.clone();
        let action = runtime_shared::Action {
            method: "press",
            inputs: Vec::new(),
            initial: Vec::new(),
            output: None,
            fire: Rc::new(move || n2.set(n2.get() + 1)),
        };
        let node = page.backend.create_button_impl("Go", &action, None, None, &Default::default());
        page.backend.set_disabled_impl(&node, true);
        page.place(&node, 100.0, 100.0, 28.0, 28.0, SLOP);
        tap(114.0, 134.0);
        assert_eq!(n.get(), 0);
    }

    /// An `on_touch` element hears one `Began` for a press in its slop, with
    /// the finger's own position.
    #[wasm_bindgen_test]
    fn hit_slop_an_on_touch_view_hears_one_began_at_the_finger() {
        let mut page = Page::new();
        let node = page.backend.create_view_impl(&Default::default());
        let seen: Rc<RefCell<Vec<(runtime_shared::TouchPhase, f32, f32)>>> = Rc::default();
        let s = seen.clone();
        page.backend.install_touch_handler_impl(
            &node,
            Rc::new(move |e| {
                s.borrow_mut().push((e.phase, e.window_position.x, e.window_position.y));
                TouchResponse::CONSUMED
            }),
        );
        page.place(&node, 100.0, 100.0, 28.0, 28.0, SLOP);
        fire(&page.app, &synth("PointerEvent", "pointerdown", 114.0, 134.0, &[]));
        let began: Vec<_> = seen.borrow().iter().filter(|e| e.0 == runtime_shared::TouchPhase::Began).cloned().collect();
        assert_eq!(began.len(), 1, "one Began");
        assert_eq!((began[0].1, began[0].2), (114.0, 134.0), "at the finger");
    }

    /// BR-1, T-12. The fields change no layout: scroll extents and boxes are
    /// what they were without them, even at a scroller's far corner.
    #[wasm_bindgen_test]
    fn hit_slop_changes_no_scroll_extent_and_no_box() {
        let mut page = Page::new();
        let scroller = doc().create_element("div").unwrap();
        page.app.append_child(&scroller).unwrap();
        let _ = scroller.set_attribute("style", "position:absolute;left:0;top:0;width:200px;height:200px;overflow:auto");
        let (el, _n) = page.pressable(172.0, 172.0, 28.0, 28.0, "");
        scroller.append_child(el.unchecked_ref::<Node>()).unwrap();
        let measure = |s: &Element, b: &Element| {
            let r = b.get_bounding_client_rect();
            (s.scroll_width(), s.scroll_height(), r.x(), r.y(), r.width(), r.height())
        };
        let doc_el = doc().document_element().unwrap();
        let before = (measure(&scroller, &el), doc_el.scroll_width(), doc_el.scroll_height());
        let _ = el.set_attribute(
            "style",
            "position:absolute;left:172px;top:172px;width:28px;height:28px;--iy-hit-t:64px;--iy-hit-r:64px;--iy-hit-b:64px;--iy-hit-l:64px;--iy-hit-min:200px",
        );
        let after = (measure(&scroller, &el), doc_el.scroll_width(), doc_el.scroll_height());
        assert_eq!(before, after);
    }

    /// The listeners are the backend's: while it lives a slop press sends
    /// the original and one copy; dropped, a press is the original alone,
    /// and a second backend after it does not double up.
    #[wasm_bindgen_test]
    fn hit_slop_listeners_follow_the_backend() {
        let downs = |app: &Element, seen: &Rc<Cell<u32>>| {
            seen.set(0);
            fire(app, &synth("PointerEvent", "pointerdown", 114.0, 134.0, &[]));
            seen.get()
        };
        let counter = Rc::new(Cell::new(0));
        let c = counter.clone();
        let probe = crate::glue_dom::listen(&doc(), "pointerdown", ListenerOptions::CAPTURE, move |_| c.set(c.get() + 1));

        let mut page = Page::new();
        let _ = page.pressable(100.0, 100.0, 28.0, 28.0, SLOP);
        assert_eq!(downs(&page.app, &counter), 2, "the original and its copy");
        let app = page.app.clone();
        drop(page);
        assert_eq!(downs(&app, &counter), 1, "a dropped backend leaves no listener");

        let mut again = Page::new();
        let _ = again.pressable(100.0, 100.0, 28.0, 28.0, SLOP);
        assert_eq!(downs(&again.app, &counter), 2, "a new backend does not double up");
        drop(probe);
    }

    /// The five properties are registered in the backend's sheet, so a child
    /// does not inherit its parent's slop and a percentage computes to 0.
    #[wasm_bindgen_test]
    fn hit_slop_properties_are_registered_lengths() {
        let page = Page::new();
        let parent = doc().create_element("div").unwrap();
        let child = doc().create_element("div").unwrap();
        parent.append_child(&child).unwrap();
        page.app.append_child(&parent).unwrap();
        let _ = parent.set_attribute("style", "--iy-hit-t:8px;--iy-hit-r:50%");
        let win = web_glue::dom::window().unwrap();
        let read = |el: &Element, p: &str| win.get_computed_style(el).unwrap().unwrap().get_property_value(p).unwrap();
        assert_eq!(read(&parent, "--iy-hit-t"), "8px");
        assert_eq!(read(&parent, "--iy-hit-r"), "0px", "a percentage is not a length");
        assert_eq!(read(&child, "--iy-hit-t"), "0px", "not inherited");
    }

    /// The press with 1,000 press owners on the page, as the spec's
    /// performance note asks: 1,000 pressables on a 40 x 25 grid (20 px
    /// cells, 12 px boxes), one with slop, pressed from 3 px beside its box.
    /// It prints the mean cost of a press (`pointerdown` + `pointerup`, the
    /// resolution in the first) and asserts only that the press still goes
    /// to the control (a timing assertion would flake).
    #[wasm_bindgen_test]
    fn hit_slop_press_cost_with_a_thousand_owners() {
        let mut page = Page::new();
        let _ = page.app.set_attribute("style", "position:fixed;left:0;top:0;width:800px;height:500px;margin:0");
        let mut target = None;
        for i in 0..1000u32 {
            let (col, row) = (f64::from(i % 40), f64::from(i / 40));
            let slop = if i == 500 { "--iy-hit-min:44px" } else { "" };
            let (_el, n) = page.pressable(col * 20.0 + 4.0, row * 20.0 + 4.0, 12.0, 12.0, slop);
            if i == 500 {
                target = Some(n);
            }
        }
        let n = target.unwrap();
        // Cell 500 is column 20, row 12: its box spans x 404..416, y 244..256.
        let (x, y) = (401.0, 250.0);
        let perf = web_glue::dom::window().unwrap().performance().unwrap();
        let runs = 50;
        let start = perf.now();
        for _ in 0..runs {
            fire(&page.app, &synth("PointerEvent", "pointerdown", x, y, &[]));
            fire(&page.app, &synth("PointerEvent", "pointerup", x, y, &[]));
        }
        let per_press = (perf.now() - start) / f64::from(runs);
        web_glue::dom::console::log_1(&JsValue::from_str(&format!(
            "hit_slop: {per_press:.3} ms per press with 1000 press owners ({runs} presses)"
        )));
        tap(x, y);
        assert_eq!(n.get(), 1, "the press still goes to the control");
    }
}
