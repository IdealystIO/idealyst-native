//! Browser observers feeding `runtime_shared::app_state`: window focus,
//! page visibility, the reduce-motion preference, the primary pointer and
//! the first user activation. Installed once per boot (`start` /
//! `hydrate`), removed by `stop`. Every report from a browser callback is
//! followed by `schedule_flush` so the world's `app_*` signals commit.
//!
//! | fact | read at boot | followed by |
//! |---|---|---|
//! | `Focused` | `document.hasFocus()` | window `focus` / `blur` |
//! | `Visible` | `document.visibilityState` | document `visibilitychange` |
//! | `ReduceMotion` | `(prefers-reduced-motion: reduce)` | its `change` |
//! | `PrimaryPointer` | `(pointer: fine)` / `(pointer: coarse)` | their `change` |
//! | `UserActivated` | `navigator.userActivation.hasBeenActive` (absent → `false`) | first capture-phase `pointerdown` / `mousedown` / `keydown` / `touchend` |
//!
//! The same install follows the color scheme, which is reported through
//! `runtime_shared::host::report_color_scheme` rather than `app_state`:
//! read at boot by `AppEnvOps::color_scheme` ([`read_color_scheme`]), then
//! each `change` of `(prefers-color-scheme: dark)` / `… light)` (the OS
//! switching, or the browser's own appearance setting).
//!
//! The same install follows the OS text size, reported through
//! `runtime_shared::text_scale::report_text_scale`: a hidden probe sized
//! `font-size: medium; height: 1em` ([`TEXT_PROBE_STYLE`]) under a
//! `ResizeObserver`. `medium` is the browser's default font size, which its
//! text-size setting moves; it is an absolute keyword, so the size the
//! backend gives `<html>` for the app's clamp doesn't feed back into it. No
//! polling: the browser resizes the probe when the setting changes.
//!
//! The activation events are the ones the HTML spec's "activation
//! triggering input events" list (plus `mousedown` for engines that
//! predate pointer events); after the first one the listeners are removed
//! — activation is sticky, there is nothing more to learn.
//!
//! ## User activity
//!
//! The same install attaches the `user_activity()` source
//! (`runtime_shared::user_activity`): capture-phase, passive listeners on
//! `document` for [`ACTIVITY_EVENTS`]. Capture on `document` sees every
//! event in the page before any handler can stop it — portals mount in
//! the same document, so modals and sheets are covered — and `scroll`,
//! which does not bubble, still passes through `document`'s capture phase
//! from whatever element scrolled. `passive: true` tells the browser the
//! listener never calls `preventDefault`, so a `wheel` / `touchstart`
//! listener here can't hold up scrolling. `input` catches soft-keyboard
//! typing, which some mobile keyboards deliver without a usable
//! `keydown`. These listeners stay for the boot's life.

use std::cell::RefCell;

use runtime_shared::app_state::{self, AppStateChange};
use web_glue::dom::{Document, Listener, ListenerOptions, MediaQueryList, Window};
use web_glue::JsCast;

use crate::app_pointer_policy as policy;

const REDUCE_MOTION_QUERY: &str = "(prefers-reduced-motion: reduce)";
const DARK_SCHEME_QUERY: &str = "(prefers-color-scheme: dark)";
const LIGHT_SCHEME_QUERY: &str = "(prefers-color-scheme: light)";
const POINTER_FINE_QUERY: &str = "(pointer: fine)";
const POINTER_COARSE_QUERY: &str = "(pointer: coarse)";
const ACTIVATION_EVENTS: [&str; 4] = ["pointerdown", "mousedown", "keydown", "touchend"];
/// Events that tick `user_activity()` (see the module docs).
const ACTIVITY_EVENTS: [&str; 6] = ["pointerdown", "touchstart", "keydown", "wheel", "scroll", "input"];
const ACTIVITY_LISTENER: ListenerOptions = ListenerOptions { capture: true, passive: Some(true), once: false };

/// The text-size probe: out of flow, invisible, never hit, one em of the
/// browser's default size tall.
const TEXT_PROBE_STYLE: &str = "position:absolute;top:0;left:0;width:0;height:1em;font-size:medium;\
visibility:hidden;pointer-events:none;overflow:hidden";

/// The probe element, its observer and the observer's callback, alive for
/// the boot.
struct TextProbe {
    element: web_glue::dom::Element,
    observer: web_glue::dom::ResizeObserver,
    _callback: web_glue::Closure,
}

thread_local! {
    /// The text-size probe ([`install_text_probe`]).
    static TEXT_PROBE: RefCell<Option<TextProbe>> = const { RefCell::new(None) };
    /// Long-lived observers (focus, visibility, media queries).
    static SOURCE: RefCell<Vec<Listener>> = const { RefCell::new(Vec::new()) };
    /// The first-activation listeners, dropped once one fires.
    static ACTIVATION: RefCell<Vec<Listener>> = const { RefCell::new(Vec::new()) };
}

fn report(change: AppStateChange) {
    app_state::report(change);
    crate::newcore::schedule_flush();
}

/// The page's color-scheme preference: `Auto` when neither query matches
/// (`no-preference`, a browser without the feature).
pub(crate) fn read_color_scheme(win: &Window) -> runtime_shared::ColorScheme {
    let m = |q| win.match_media(q).ok().flatten().is_some_and(|l: MediaQueryList| l.matches());
    if m(DARK_SCHEME_QUERY) {
        runtime_shared::ColorScheme::Dark
    } else if m(LIGHT_SCHEME_QUERY) {
        runtime_shared::ColorScheme::Light
    } else {
        runtime_shared::ColorScheme::Auto
    }
}

fn primary_pointer(win: &Window) -> runtime_shared::app_state::PointerKind {
    let m = |q| win.match_media(q).ok().flatten().is_some_and(|l: MediaQueryList| l.matches());
    policy::primary_pointer(m(POINTER_FINE_QUERY), m(POINTER_COARSE_QUERY))
}

/// Report the boot values and attach the observers. Idempotent: a second
/// call replaces the first set.
pub(crate) fn install() {
    remove();
    let Some(win) = web_glue::dom::window() else { return };
    let Some(doc) = win.document() else { return };

    // Boot values. Installed after the mount (both boot paths), so the
    // first build saw the defaults; the flush scheduled at the end commits
    // the real values in a microtask — before the browser's first paint.
    app_state::report(AppStateChange::Focused(doc.has_focus()));
    app_state::report(AppStateChange::Visible(policy::is_visible(&doc.visibility_state())));
    app_state::report(AppStateChange::PrimaryPointer(primary_pointer(&win)));
    let reduce = win.match_media(REDUCE_MOTION_QUERY).ok().flatten();
    if let Some(mql) = &reduce {
        app_state::report(AppStateChange::ReduceMotion(mql.matches()));
    }
    let activated = win.navigator().user_activation_has_been_active().unwrap_or(false);
    app_state::report(AppStateChange::UserActivated(activated));

    let mut ls = Vec::new();
    let opts = ListenerOptions::default();
    ls.push(crate::glue_dom::listen_fn(&win, "focus", opts, |_| report(AppStateChange::Focused(true))));
    ls.push(crate::glue_dom::listen_fn(&win, "blur", opts, |_| report(AppStateChange::Focused(false))));
    let d = doc.clone();
    ls.push(crate::glue_dom::listen_fn(&doc, "visibilitychange", opts, move |_| {
        report(AppStateChange::Visible(policy::is_visible(&d.visibility_state())));
    }));
    if let Some(mql) = reduce {
        let m = mql.clone();
        ls.push(crate::glue_dom::listen_fn(&mql, "change", opts, move |_| {
            report(AppStateChange::ReduceMotion(m.matches()));
        }));
    }
    // Both queries: going dark → light flips each, and a browser may fire
    // only one of them.
    for q in [DARK_SCHEME_QUERY, LIGHT_SCHEME_QUERY] {
        if let Some(mql) = win.match_media(q).ok().flatten() {
            let w = win.clone();
            ls.push(crate::glue_dom::listen_fn(&mql, "change", opts, move |_| {
                runtime_shared::backend::report_color_scheme(read_color_scheme(&w));
                crate::newcore::schedule_flush();
            }));
        }
    }
    for q in [POINTER_FINE_QUERY, POINTER_COARSE_QUERY] {
        if let Some(mql) = win.match_media(q).ok().flatten() {
            let w = win.clone();
            ls.push(crate::glue_dom::listen_fn(&mql, "change", opts, move |_| {
                report(AppStateChange::PrimaryPointer(primary_pointer(&w)));
            }));
        }
    }
    for ty in ACTIVITY_EVENTS {
        ls.push(crate::glue_dom::listen_fn(&doc, ty, ACTIVITY_LISTENER, |_| {
            if runtime_shared::user_activity::report() {
                crate::newcore::schedule_flush();
            }
        }));
    }
    SOURCE.with(|s| *s.borrow_mut() = ls);
    install_text_probe(&doc);
    crate::newcore::schedule_flush();

    if !activated {
        install_activation(&doc);
    }
}

fn install_activation(doc: &Document) {
    let ls = ACTIVATION_EVENTS
        .into_iter()
        .map(|ty| {
            crate::glue_dom::listen_fn(doc, ty, ListenerOptions::CAPTURE, |_| {
                report(AppStateChange::UserActivated(true));
                // Dropping a listener from inside its own callback is safe
                // (web-glue defers the free until the call returns).
                let done = ACTIVATION.with(|a| std::mem::take(&mut *a.borrow_mut()));
                drop(done);
            })
        })
        .collect();
    ACTIVATION.with(|a| *a.borrow_mut() = ls);
}

/// Measure the browser's text size now and follow it ([`TEXT_PROBE_STYLE`]).
fn install_text_probe(doc: &Document) {
    let Some(parent) = doc.body().map(|b| b.unchecked_into::<web_glue::dom::Element>()).or_else(|| doc.document_element())
    else {
        return;
    };
    let Ok(element) = doc.create_element("div") else { return };
    let _ = element.set_attribute("aria-hidden", "true");
    let _ = element.set_attribute("style", TEXT_PROBE_STYLE);
    let _ = parent.append_child(&element);
    report_text_probe(&element);
    let probe = element.clone();
    let callback = web_glue::Closure::new(move |_entries: web_glue::JsValue| {
        report_text_probe(&probe);
        crate::newcore::schedule_flush();
    });
    let Ok(observer) = web_glue::dom::ResizeObserver::new(callback.as_js().unchecked_ref()) else {
        element.remove();
        return;
    };
    observer.observe(&element);
    TEXT_PROBE.with(|t| *t.borrow_mut() = Some(TextProbe { element, observer, _callback: callback }));
}

fn report_text_probe(probe: &web_glue::dom::Element) {
    let factor = policy::browser_text_factor(probe.get_bounding_client_rect().height());
    runtime_shared::backend::report_text_scale(runtime_shared::text_scale::TextScaler::linear(factor));
}

/// Detach every observer (`stop`).
pub(crate) fn remove() {
    if let Some(probe) = TEXT_PROBE.with(|t| t.borrow_mut().take()) {
        probe.observer.disconnect();
        probe.element.remove();
    }
    let a = SOURCE.with(|s| std::mem::take(&mut *s.borrow_mut()));
    let b = ACTIVATION.with(|s| std::mem::take(&mut *s.borrow_mut()));
    drop((a, b));
}
