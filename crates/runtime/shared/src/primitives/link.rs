//! Link primitive — declarative navigation.
//!
//! `Link(route, params) { children }` is the declarative counterpart
//! to `NavigatorHandle::push`. It wraps content in a tappable
//! container; activation dispatches a nav command (`Push` by
//! default; `.kind(NavKind::Replace | Reset)` switches semantics)
//! against the **ambient navigator** — the nearest enclosing
//! `Navigator` whose `mount_screen` is currently building this
//! screen subtree.
//!
//! # Why a primitive, not just `Button` + `nav.push`?
//!
//! - **Web semantics.** Backends are free to emit a real `<a href>`
//!   so the browser's link contract works without re-implementation:
//!   hover URL preview, right-click "copy link," middle-click and
//!   cmd-click for new tab/window, keyboard activation, screen-reader
//!   "link" role, search-engine crawlability.
//! - **Static introspection.** A primitive lets future tooling
//!   extract the declared link graph; imperative dispatch can't be
//!   inspected.
//! - **No prop drilling.** The ambient navigator wiring means
//!   authors don't have to thread a `Ref<NavigatorHandle>` through
//!   every component crossing a screen boundary.
//!
//! # Ambient navigator
//!
//! The framework's `Navigator` pushes its `Rc<NavigatorControl>`
//! onto a thread-local stack while running each `mount_screen`
//! call. `link(...)` reads the top of that stack at construction
//! time and captures it; on activation it dispatches through that
//! captured control plane.
//!
//! A link constructed outside any screen has no ambient navigator
//! and silently no-ops on activation (matches the
//! handle-before-build posture of the rest of the navigator
//! system). Nested navigators target correctly — each one pushes
//! its own control plane while building its screens, so a `Link`
//! inside a child navigator's screen drives the child by default.

use std::any::Any;
use std::rc::Rc;

// ---------------------------------------------------------------------------
// NavKind — which nav command the link dispatches on activation
// ---------------------------------------------------------------------------

/// How activation maps to a `NavCommand`.
///
/// `Default` defers to the SDK-installed link activator on the
/// ambient `NavigatorControl` — stack SDKs typically don't install
/// one and the activator falls through to `Push`; tab/drawer SDKs
/// install one that returns `Select`. Authors can override per-link
/// with an explicit kind.
///
/// `Pop` isn't a link kind — a hyperlink that navigates backward
/// isn't a hyperlink, it's a back button. Use a regular `Button` +
/// `nav.pop()` for that.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum NavKind {
    /// Use the SDK-installed link activator on the ambient navigator,
    /// or fall back to `Push` when none is installed.
    Default,
    Push,
    Replace,
    Reset,
    Select,
}

impl Default for NavKind {
    fn default() -> Self {
        NavKind::Default
    }
}

// ---------------------------------------------------------------------------
// LinkTarget — where a link opens on web
// ---------------------------------------------------------------------------

/// Where a link opens on web, chosen per link with `target = …`.
///
/// Only the web backends (the browser, SSR and static export, the email
/// renderer) read it, as the anchor's `target`. Native backends hand an
/// external URL to the OS (which picks the browser, mail or phone app) and
/// navigate in-app links in place, so there is no tab to choose.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "remote-serde", derive(serde::Serialize, serde::Deserialize))]
pub enum LinkTarget {
    /// An external `http(s)` link opens a new tab; a link that hands off
    /// to another app (`mailto:`, `tel:`, `sms:`, see
    /// [`hands_off_to_another_app`]) and an in-app link stay in this one.
    /// A new tab for a `mailto:` would be left blank once the mail app
    /// takes over.
    #[default]
    Auto,
    /// Open in this tab: an external link leaves the app (Back returns to
    /// it), an in-app link navigates as usual.
    SameWindow,
    /// Open in a new tab, without an opener. For an in-app link the new
    /// tab loads the app at the link's URL.
    NewTab,
}

impl LinkTarget {
    /// Whether a link to `url` opens in a new tab. `external` is the
    /// link's [`LinkConfig::external`].
    pub fn opens_new_tab(self, url: &str, external: bool) -> bool {
        match self {
            LinkTarget::Auto => external && !hands_off_to_another_app(url),
            LinkTarget::SameWindow => false,
            LinkTarget::NewTab => true,
        }
    }
}

/// Schemes whose URL the browser hands to another app (mail, phone,
/// messages) without leaving the page: `mailto:`, `tel:` and `sms:`, in
/// any case. Opening one in a new tab leaves that tab blank, so links and
/// `open_url` on web open them in place.
pub fn hands_off_to_another_app(url: &str) -> bool {
    let url = url.trim_start();
    ["mailto:", "tel:", "sms:"]
        .iter()
        .any(|scheme| url.get(..scheme.len()).is_some_and(|head| head.eq_ignore_ascii_case(scheme)))
}

// ---------------------------------------------------------------------------
// LinkHandle — imperative API for refs
// ---------------------------------------------------------------------------

/// Handle exposed via `Ref<LinkHandle>`. Lets a parent fire a
/// link's nav command programmatically — useful for "press enter
/// on a focused row triggers its link" patterns where there's no
/// synthesizable click event.
#[derive(Clone)]
pub struct LinkHandle {
    node: Rc<dyn Any>,
    ops: &'static dyn LinkOps,
}

impl LinkHandle {
    pub fn new(node: Rc<dyn Any>, ops: &'static dyn LinkOps) -> Self {
        Self { node, ops }
    }

    /// Fire the link's nav command. Same effect as a user tap /
    /// click on the rendered widget.
    pub fn activate(&self) {
        self.ops.activate(&*self.node);
    }
}

pub trait LinkOps {
    fn activate(&self, node: &dyn Any);
}

// ---------------------------------------------------------------------------
// LinkConfig — what the backend's `create_link` receives
// ---------------------------------------------------------------------------

/// Bundle the framework hands to the backend's `create_link`
/// (`runtime_vocabulary::caps::LinkOps`). The
/// backend wires the platform-native interaction widget (a real
/// `<a href>` on web, an accessibility-Link-roled tappable
/// container on native) and calls `on_activate` when the user
/// activates it.
pub struct LinkConfig {
    /// Route name (matches `Route::name()`). Stable; passed through
    /// to backends that want to expose it in accessibility metadata
    /// (e.g. "Link to home"). Empty (`""`) for external links — they
    /// have no in-app route; use [`url`](Self::url) for the label.
    pub route: &'static str,
    /// Concrete URL. For in-app links: `params.to_path(route.path)`,
    /// used on web for the `<a href>` and right-click affordances,
    /// ignored on native. For external links: the off-app destination
    /// (`https://…`, `mailto:`, `tel:`) the backend opens directly.
    pub url: String,
    /// `true` ⇒ this link points *outside* the app. Backends route it
    /// to the platform's external handler rather than the in-app
    /// navigator: web lets the browser navigate (no SPA `preventDefault`;
    /// in a new tab when [`new_tab`](Self::new_tab) says so); native
    /// fires `on_activate`, which calls
    /// [`open_url`](crate::open_url). `false` ⇒ in-app navigation
    /// (the historical behavior).
    pub external: bool,
    /// Fire when the user activates the link. For in-app links the
    /// framework wraps push/replace/reset dispatch in here; for
    /// external links it wraps [`open_url`](crate::open_url). Either
    /// way the backend just fires it on activation. (Web skips this
    /// for external and new-tab links — the `<a href>` already
    /// navigates.)
    pub on_activate: Rc<dyn Fn()>,
    /// `true` ⇒ web opens it in a new tab: the anchor gets
    /// `target="_blank" rel="noopener noreferrer"` and a plain click is
    /// left to the browser (no SPA interception, also for an in-app link).
    /// The framework resolves it from the link's [`LinkTarget`] and its
    /// first URL ([`LinkTarget::opens_new_tab`]). Native backends ignore it.
    pub new_tab: bool,
}



#[cfg(test)]
mod tests {
    use super::*;

    /// #3863: a `mailto:` / `tel:` / `sms:` link opened an empty new tab
    /// that stayed behind once the mail or phone app took over. `Auto`
    /// keeps them in this tab and still opens other external links in a
    /// new one; an explicit choice wins either way.
    #[test]
    fn regression_mailto_and_tel_links_opened_a_blank_new_tab() {
        for url in ["mailto:a@b.co", "tel:+15551234", "sms:+15551234", "MAILTO:a@b.co", " tel:1"] {
            assert!(hands_off_to_another_app(url), "{url}");
            assert!(!LinkTarget::Auto.opens_new_tab(url, true), "{url} stays in this tab");
            assert!(LinkTarget::NewTab.opens_new_tab(url, true), "{url} with an explicit new tab");
        }
        for url in ["https://x.dev", "http://x.dev/a.pdf", "/about", "telnet://x", "smsx:1", "tel"] {
            assert!(!hands_off_to_another_app(url), "{url}");
        }
        assert!(LinkTarget::Auto.opens_new_tab("https://x.dev", true));
        assert!(!LinkTarget::SameWindow.opens_new_tab("https://x.dev", true));
        assert!(!LinkTarget::Auto.opens_new_tab("/about", false), "an in-app link stays in place");
        assert!(LinkTarget::NewTab.opens_new_tab("/about", false));
    }
}
