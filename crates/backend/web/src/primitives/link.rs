//! The `link` primitive — a real `<a href>` element.
//!
//! The `<a>` is what makes web link semantics work without
//! re-implementation: hover URL preview in the status bar,
//! right-click "copy link," middle-click / cmd-click "open in
//! new tab," screen-reader "link" role, search-engine
//! crawlability. The framework provides the activation hook;
//! the browser does the rest.
//!
//! Click semantics:
//! - **Plain click (left mouse, no modifiers)** → `preventDefault`
//!   + fire `on_activate`. Keeps the SPA single-page.
//! - **Modified click** (cmd/ctrl/shift/alt, middle button, etc.)
//!   → fall through to the browser's default. "Open in new tab"
//!   etc. still work.
//! - **External or new-tab link** → every click goes to the browser.
//!   `LinkConfig::new_tab` decides `target="_blank"`: an `http(s)`
//!   external link by default, never a `mailto:` / `tel:` / `sms:` (the
//!   mail or phone app takes over and a new tab would stay blank), and
//!   any link whose author chose `LinkTarget::NewTab`.
//!
//! The href reflects the framework's pre-computed URL (e.g.
//! `/detail/42`). On native, the same primitive renders without
//! a URL — `<a>` is web-only.

use crate::WebBackend;
use runtime_shared::primitives::link::{link_opens_by_default, LinkConfig, LinkHandle, LinkOps};
use std::any::Any;
use std::rc::Rc;
use web_glue::JsCast;
use web_glue::dom::Node;

pub(crate) fn create(b: &mut WebBackend, config: LinkConfig) -> Node {
    // HYDRATION: adopt the SSR `<a>` (href + reset style + external
    // target/rel already set by the SSR `create_link`); its children are
    // adopted separately as the cursor descends. Otherwise create fresh.
    let anchor: web_glue::dom::HtmlAnchorElement = if let Some(adopted) = b.hydrate_next("a") {
        adopted.unchecked_into()
    } else {
        let anchor = b
            .doc
            .create_element("a")
            .expect("create anchor")
            .unchecked_into::<web_glue::dom::HtmlAnchorElement>();
        set_href(&anchor, &config.url);
        // De-default the anchor (blue/underlined) so the wrapping content's
        // styling shows through. Shared with the SSR `create_link`.
        let _ = anchor.set_attribute("style", css::LINK_RESET_STYLE);
        // Its children stack as a flex column, as on native
        // (`css::VIEW_FLEX_RESET`; the inline reset keeps `inline-flex`).
        let _ = anchor.set_attribute(css::VIEW_MARKER_ATTR, "");
        // A new tab is a real `<a target="_blank">` (never popup-blocked);
        // we don't `preventDefault` it, so the SPA router doesn't swallow
        // it. The SSR `create_link` writes the same attributes.
        if config.new_tab {
            let _ = anchor.set_attribute("target", "_blank");
            let _ = anchor.set_attribute("rel", "noopener noreferrer");
        }
        anchor
    };

    // If this anchor is fresh-after-mismatch, register it as a
    // subtree-local remount root (no-op when it was adopted).
    let node: Node = anchor.clone().unchecked_into();
    b.hydrate_note_fresh(&node);

    // Consume the press from ancestor `on_touch` recognizers so a link inside
    // a clickable row / tappable card activates the link only, not the
    // ancestor — matching native's single-view touch delivery. Applies to
    // external links too (a native navigation still shouldn't also fire the
    // row). See `touch::swallow_ancestor_touch`.
    super::touch::swallow_ancestor_touch(anchor.as_ref());

    // External and new-tab links navigate natively — no JS click
    // interception, but the click is still claimed so an enclosing
    // pressable doesn't also fire (see `glue_dom::set_press_onclick`).
    if config.external {
        crate::glue_dom::listen_for_element_lifetime(&anchor, "click", Default::default(), |evt| {
            crate::glue_dom::claim_press(&evt);
        });
        return anchor.unchecked_into::<Node>();
    }

    let on_activate = config.on_activate.clone();
    let link = anchor.clone();
    crate::glue_dom::listen_for_element_lifetime(&anchor, "click", Default::default(), move |evt| {
        // Claimed even for a modified click the browser handles (a new
        // tab): the enclosing row must not also activate.
        if !crate::glue_dom::claim_press(&evt) {
            return;
        }
        // A new tab is the browser's to open. Read at click time: a live
        // `target` changes it.
        if link.get_attribute("target").as_deref() == Some("_blank") {
            return;
        }
        let evt: web_glue::dom::MouseEvent = web_glue::JsCast::unchecked_into(evt);
        // Modified clicks fall through to the browser. Plain
        // left-click is what we intercept for SPA navigation.
        if evt.button() != 0
            || evt.meta_key()
            || evt.ctrl_key()
            || evt.shift_key()
            || evt.alt_key()
        {
            return;
        }
        evt.prevent_default();
        on_activate();
    });
    // An `<a href>` turns Enter into a click itself; one whose URL lost its
    // `href` (`set_href`) needs this to stay keyboard-operable. Read at
    // key time: a live `url` can add or drop the `href`.
    let on_activate = config.on_activate.clone();
    let link = anchor.clone();
    crate::glue_dom::listen_for_element_lifetime(&anchor, "keydown", Default::default(), move |evt| {
        let key: &web_glue::dom::KeyboardEvent = web_glue::JsCast::unchecked_ref(&evt);
        if key.key() != "Enter" || !link.has_attribute(css::LINK_TARGET_ATTR) {
            return;
        }
        key.prevent_default();
        on_activate();
    });
    // The anchor owns the listener; its closure is released when JS
    // collects the anchor (not pinned in a backend pool for the life
    // of the app).

    // Hold the on_activate Rc separately so `make_link_handle` can
    // reach it through the node's data attribute (see below). The
    // simpler path: stash the Rc keyed by the anchor's identity in
    // a per-backend map. For v1 we don't support imperative
    // activation; the no-op `LinkOps` is enough.

    anchor.unchecked_into::<Node>()
}

/// `LinkOps::update_link_new_tab`: the attributes `create` writes for a
/// new-tab link, or neither.
pub(crate) fn update_new_tab(node: &Node, new_tab: bool) {
    let Some(anchor) = node.dyn_ref::<web_glue::dom::Element>() else { return };
    if new_tab {
        let _ = anchor.set_attribute("target", "_blank");
        let _ = anchor.set_attribute("rel", "noopener noreferrer");
    } else {
        let _ = anchor.remove_attribute("target");
        let _ = anchor.remove_attribute("rel");
    }
}

/// Swap the anchor's `href` in place when a reactive `url` source
/// fires. Mirrors `image::update_src` — guard against a needless write
/// so a no-op update doesn't perturb the element.
pub(crate) fn update_url(node: &Node, url: &str) {
    if let Ok(anchor) = node.clone().dyn_into::<web_glue::dom::HtmlAnchorElement>() {
        // Compare against the raw `href` ATTRIBUTE, not the `.href()`
        // property — the latter returns the resolved absolute URL, so a
        // relative `url` would never match and we'd rewrite every fire.
        // `set_href` writes the URL to exactly one of the two.
        let current = anchor.get_attribute("href").or_else(|| anchor.get_attribute(css::LINK_TARGET_ATTR));
        if current.as_deref() != Some(url) {
            set_href(&anchor, url);
        }
    }
}

/// Write `url` as the anchor's `href`, or none for a URL a link must not
/// open by default (`javascript:`, `file:`, an OS handler;
/// `link_opens_by_default`): the browser follows an `href` on a modified
/// click, and a `javascript:` one runs in the page. Without one the anchor
/// is inert to the browser and the framework's own activation decides; it
/// gets `css::inert_link_attrs` so it stays a focusable link, and Enter
/// activates it (`create`). The SSR `create_link` writes the same.
///
/// Back on an allowed URL only `css::LINK_TARGET_ATTR` goes: `role="link"`
/// and `tabindex="0"` are what an `<a href>` has anyway, and either may be
/// the app's own by then.
fn set_href(anchor: &web_glue::dom::HtmlAnchorElement, url: &str) {
    if link_opens_by_default(url) {
        anchor.set_href(url);
        let _ = anchor.remove_attribute(css::LINK_TARGET_ATTR);
    } else {
        let _ = anchor.remove_attribute("href");
        for (name, value) in css::inert_link_attrs(url) {
            let _ = anchor.set_attribute(name, &value);
        }
    }
}

/// `Ref<LinkHandle>` support. The minimal-correct path is to
/// expose `activate()` as `anchor.click()` — the browser fires a
/// synthetic click that our click listener intercepts. That
/// reproduces the exact semantics of a real user click without
/// the framework having to remember the `on_activate` Rc per
/// link.
pub(crate) fn make_handle(node: &Node) -> LinkHandle {
    let html: web_glue::dom::HtmlElement = node
        .clone()
        .dyn_into()
        .expect("link node is not an HtmlElement");
    LinkHandle::new(Rc::new(html), &WebLinkOps)
}

struct WebLinkOps;
impl LinkOps for WebLinkOps {
    fn activate(&self, node: &dyn Any) {
        if let Some(html) = node.downcast_ref::<web_glue::dom::HtmlElement>() {
            html.click();
        }
    }
}
