//! A focusable `view` on web: `view(focusable, on_key_down, on_key_up,
//! on_text, on_focus_change)` and `ViewHandle::focus` / `blur`
//! (`InputOps::{set_focusable, install_key_handlers, install_text_handler,
//! install_own_focus_handler}`, `ViewOps::{focus, blur}`).
//!
//! **Keys only.** The view's `<div>` gets `tabindex="0"`: a tab stop that a
//! press focuses. `keydown` / `keyup` listeners on the div run the view's
//! handlers; `PreventDefault` calls `preventDefault()`, which stops Tab
//! moving focus and Space / the arrows scrolling the page.
//!
//! **With `on_text`.** A `<div>` gets no input method, no soft keyboard and
//! no paste. So the view holds one hidden `<textarea>`, the *text sink*,
//! as its last child, and the sink is what takes focus: it is the tab stop
//! (`tabindex="0"`), the div drops to `tabindex="-1"` (a press still
//! focuses the div, which hands focus straight to the sink, so a press
//! never needs `preventDefault` and text selection inside the view keeps
//! working). Whatever lands in the sink becomes a `TextEvent` and the sink
//! is emptied again:
//!
//! - an `input` outside a composition: `insertFromPaste` → `Paste`,
//!   anything else (a typed key, a soft keyboard's key) → `Typed`;
//! - `compositionend` → `Ime`, its text read from the sink (commit-only:
//!   the composition is not shown inline). The `input` events during the
//!   composition carry `isComposing` and are skipped;
//! - Enter types no line break (`beforeinput` `insertLineBreak` /
//!   `insertParagraph` is prevented): Enter is a key, as on every other
//!   backend and in the robot's dispatch, not text.
//!
//! The sink sits at its static position (absolute, no offsets), so it is
//! inside the view: focusing it scrolls the view, not some ancestor, into
//! sight, and an input method's candidate window opens over the view. It is
//! 1×1, transparent and ignores the pointer. It is not `aria-hidden`: it is
//! the focused element, and a focused `aria-hidden` element is blocked by
//! the browser's accessibility checks.
//!
//! Keys from the sink bubble to the div's listeners, then to the app-level
//! `document` listener (`keyboard.rs`) and the portals' Escape listener on
//! `window`, which honour `defaultPrevented`. That is the framework's order
//! (the view, then app `on_key`, then Escape-dismiss and the default) with
//! no extra code. The div's listeners ignore keys whose target is anything
//! but the div or its sink: a focused field or a nested focusable view
//! inside this one gets them first and they are not this view's.
//!
//! **Child indices.** `view::insert_at` counts `childNodes` 1:1 with the
//! framework's children. The sink is always the LAST child, so an index up
//! to the framework child count still lands before it; `insert`,
//! `insert_many` and `clear_children` keep it last ([`text_sink`]). The
//! check is gated on [`SINKS_USED`], so an app with no `on_text` view pays
//! one TLS read per insert.

use std::cell::Cell;

use runtime_shared::primitives::key::{KeyDownHandler, KeyOutcome};
use runtime_shared::{FocusWithinHandler, KeyUpHandler, TextEvent, TextEventSource, TextHandler};
use web_glue::JsCast;
use web_glue::dom::{Element, HtmlElement, HtmlTextAreaElement, Node};

/// The attribute that marks a view's text sink.
pub(crate) const SINK_ATTR: &str = "data-idealyst-text-sink";

/// The sink's inline style: out of flow at its static position inside the
/// view, invisible, never hit by the pointer, no scrollbars or resize grip.
const SINK_STYLE: &str = "position:absolute;width:1px;height:1px;margin:0;padding:0;border:0;\
     opacity:0;pointer-events:none;resize:none;overflow:hidden;white-space:pre;z-index:-1;";

thread_local! {
    /// Whether any view in this page has made a text sink. Until one has,
    /// the insert paths skip the last-child check entirely.
    static SINKS_USED: Cell<bool> = const { Cell::new(false) };
}

/// `view`'s text sink, when it has one (its last child).
pub(crate) fn text_sink(view: &Node) -> Option<HtmlTextAreaElement> {
    if !SINKS_USED.with(Cell::get) {
        return None;
    }
    let last = view.last_child()?;
    let is_sink = last.dyn_ref::<Element>().is_some_and(|e| e.has_attribute(SINK_ATTR));
    is_sink.then(|| last.unchecked_into())
}

/// Whether `target` is `view` itself or its text sink: the elements whose
/// focus and keys are this view's own.
fn is_own(view: &Node, target: Option<&Node>) -> bool {
    let Some(target) = target else { return false };
    if view.is_same_node(Some(target)) {
        return true;
    }
    target.parent_node().is_some_and(|p| p.is_same_node(Some(view)))
        && target.dyn_ref::<Element>().is_some_and(|e| e.has_attribute(SINK_ATTR))
}

fn event_target_node(ev: &web_glue::dom::Event) -> Option<Node> {
    ev.target().and_then(|t| t.dyn_into::<Node>().ok())
}

/// `view(focusable = …)`. With a sink, the sink is the tab stop and the
/// div only takes a press's focus (`-1`); without one, the div is the tab
/// stop. Not focusable: neither is reachable, and a held focus is dropped.
pub(crate) fn set_focusable(node: &Node, focusable: bool) {
    let Some(el) = node.dyn_ref::<Element>() else { return };
    let sink = text_sink(node);
    if focusable {
        // A press owner for the hit-slop scan; a view that stops being
        // focusable drops this mark and keeps any other.
        let _ = el.set_attribute(super::hit_slop::FOCUSABLE_ATTR, "");
        let _ = el.set_attribute("tabindex", if sink.is_some() { "-1" } else { "0" });
        if let Some(sink) = &sink {
            let _ = sink.set_attribute("tabindex", "0");
        }
    } else {
        let _ = el.remove_attribute(super::hit_slop::FOCUSABLE_ATTR);
        let _ = el.remove_attribute("tabindex");
        if let Some(sink) = &sink {
            let _ = sink.set_attribute("tabindex", "-1");
        }
        if holds_focus(node) {
            blur_now(node);
        }
    }
}

/// The element `ViewHandle::focus` focuses: the sink when there is one,
/// else the div. `None` when the view isn't focusable (its div has no
/// `tabindex`).
pub(crate) fn focus_target(node: &Node) -> Option<HtmlElement> {
    let el = node.dyn_ref::<Element>()?;
    if !el.has_attribute("tabindex") {
        return None;
    }
    match text_sink(node) {
        Some(sink) => Some(sink.unchecked_into()),
        None => node.clone().dyn_into::<HtmlElement>().ok(),
    }
}

/// Whether the document's focus is on `node` or its sink.
pub(crate) fn holds_focus(node: &Node) -> bool {
    let active = web_glue::dom::window()
        .and_then(|w| w.document())
        .and_then(|d| d.active_element())
        .map(|a| a.unchecked_into::<Node>());
    is_own(node, active.as_ref())
}

/// `ViewHandle::focus`: attach-safe through `pending_focus`. A no-op on a
/// view that isn't focusable.
pub(crate) fn focus(node: &Node) {
    if let Some(target) = focus_target(node) {
        crate::pending_focus::request_focus(&target);
    }
}

/// `ViewHandle::blur`: cancel a pending focus, and drop a held one.
pub(crate) fn blur(node: &Node) {
    for el in [node.clone().dyn_into::<HtmlElement>().ok(), text_sink(node).map(|s| s.unchecked_into())]
        .into_iter()
        .flatten()
    {
        crate::pending_focus::cancel(&el);
    }
    if holds_focus(node) {
        blur_now(node);
    }
}

fn blur_now(node: &Node) {
    let active = web_glue::dom::window()
        .and_then(|w| w.document())
        .and_then(|d| d.active_element())
        .and_then(|a| a.dyn_into::<HtmlElement>().ok());
    if let Some(active) = active {
        if is_own(node, Some(active.as_ref())) {
            crate::pending_focus::moving_focus(|| {
                let _ = active.blur();
            });
        }
    }
}

/// `on_key_down` / `on_key_up`: listeners on the div that answer only for
/// keys aimed at the div or its sink.
pub(crate) fn install_key_handlers(node: &Node, down: Option<KeyDownHandler>, up: Option<KeyUpHandler>) {
    let Some(el) = node.dyn_ref::<Element>() else { return };
    for (ty, handler) in [("keydown", down), ("keyup", up)] {
        let Some(handler) = handler else { continue };
        let view = node.clone();
        crate::glue_dom::listen_for_element_lifetime(el, ty, Default::default(), move |ev| {
            if !is_own(&view, event_target_node(&ev).as_ref()) {
                return;
            }
            let ke: web_glue::dom::KeyboardEvent = ev.unchecked_into();
            let event = super::keyboard::key_event_from(&ke, 0, 0);
            if handler(&event) == KeyOutcome::PreventDefault {
                ke.prevent_default();
            }
        });
    }
}

/// `on_focus_change`: `focusin` / `focusout` on the div, counted only when
/// the element gaining or losing focus is the div or its sink. Focus moving
/// between the two (a press focuses the div, which hands it to the sink)
/// reports `true` twice; the vocabulary drops the repeat.
pub(crate) fn install_own_focus_handler(node: &Node, handler: FocusWithinHandler) {
    let Some(el) = node.dyn_ref::<Element>() else { return };
    {
        let (view, handler) = (node.clone(), handler.clone());
        crate::glue_dom::listen_for_element_lifetime(el, "focusin", Default::default(), move |ev| {
            if is_own(&view, event_target_node(&ev).as_ref()) {
                handler(true);
            }
        });
    }
    let view = node.clone();
    crate::glue_dom::listen_for_element_lifetime(el, "focusout", Default::default(), move |ev| {
        if !is_own(&view, event_target_node(&ev).as_ref()) {
            return;
        }
        let ev: web_glue::dom::FocusEvent = ev.unchecked_into();
        let gaining: Option<Node> = ev.related_target().and_then(|t| t.dyn_into::<Node>().ok());
        if !is_own(&view, gaining.as_ref()) {
            handler(false);
        }
    });
}

/// `on_text`: put the text sink in the view and route what lands in it to
/// `handler`. Installed before `set_focusable`, which then gives the sink
/// its `tabindex`.
pub(crate) fn install_text_handler(doc: &web_glue::dom::Document, node: &Node, handler: TextHandler) {
    let Some(el) = node.dyn_ref::<Element>() else { return };
    if text_sink(node).is_some() {
        return;
    }
    let Ok(sink) = doc.create_element("textarea") else { return };
    let sink: HtmlTextAreaElement = sink.unchecked_into();
    let _ = sink.set_attribute(SINK_ATTR, "");
    let _ = sink.set_attribute("style", SINK_STYLE);
    let _ = sink.set_attribute("autocomplete", "off");
    let _ = sink.set_attribute("autocorrect", "off");
    let _ = sink.set_attribute("autocapitalize", "off");
    let _ = sink.set_attribute("spellcheck", "false");
    let _ = sink.set_attribute("rows", "1");
    let _ = sink.set_attribute("tabindex", "-1");
    SINKS_USED.with(|s| s.set(true));
    let _ = node.append_child(sink.as_ref());

    // A press focuses the div (`tabindex="-1"`); hand it to the sink.
    {
        let (view, sink) = (node.clone(), sink.clone());
        crate::glue_dom::listen_for_element_lifetime(el, "focus", Default::default(), move |ev| {
            let on_div = event_target_node(&ev).is_some_and(|t| t.is_same_node(Some(&view)));
            if on_div {
                crate::pending_focus::moving_focus(|| {
                    let _ = sink.focus();
                });
            }
        });
    }
    // Enter is a key, not text.
    crate::glue_dom::listen_for_element_lifetime(&sink, "beforeinput", Default::default(), |ev| {
        let ty = input_type(&ev);
        if ty == "insertLineBreak" || ty == "insertParagraph" {
            ev.prevent_default();
        }
    });
    {
        let (sink_c, handler) = (sink.clone(), handler.clone());
        crate::glue_dom::listen_for_element_lifetime(&sink, "input", Default::default(), move |ev| {
            let composing = AsRef::<web_glue::JsValue>::as_ref(&ev)
                .get("isComposing")
                .ok()
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            if composing {
                return;
            }
            let source = match input_type(&ev).as_str() {
                "insertFromPaste" | "insertFromPasteAsQuotation" => TextEventSource::Paste,
                "insertCompositionText" => TextEventSource::Ime,
                _ => TextEventSource::Typed,
            };
            drain(&sink_c, &handler, source);
        });
    }
    let sink_c = sink.clone();
    crate::glue_dom::listen_for_element_lifetime(&sink, "compositionend", Default::default(), move |_| {
        drain(&sink_c, &handler, TextEventSource::Ime);
    });
}

/// Take the sink's text, empty it, and report it (never an empty event).
fn drain(sink: &HtmlTextAreaElement, handler: &TextHandler, source: TextEventSource) {
    let text = sink.value();
    if text.is_empty() {
        return;
    }
    sink.set_value("");
    handler(&TextEvent::new(text, source));
}

fn input_type(ev: &web_glue::dom::Event) -> String {
    AsRef::<web_glue::JsValue>::as_ref(ev)
        .get("inputType")
        .ok()
        .and_then(|v| v.as_string())
        .unwrap_or_default()
}
