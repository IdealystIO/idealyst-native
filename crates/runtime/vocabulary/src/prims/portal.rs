//! Render-elsewhere payload: `portal` (and the [`ScreenNav`] context the
//! portal's visibility effect reads).
//!
//! `overlay` / `anchored_overlay` have NO payload of their own — they
//! are build-time compositions that lower to a `PortalPrim` item with the backdrop /
//! content wiring added around the caller's children (see
//! [`crate::builders`]'s `overlay()` / `anchored_overlay()`).

use std::rc::Rc;

use runtime_shared::accessibility::AccessibilityProps;
use runtime_shared::primitives::navigator::query::QueryParams;
use runtime_shared::primitives::portal::{PortalHandle, PortalTarget};
use runtime_world::ReadSignal;

use crate::style_attach::StyleProp;

/// The `portal` primitive — render children at a window-level target,
/// escaping layout and clipping. Fields are what the handler forwards to
/// `create_portal`.
pub struct PortalPrim {
    pub target: PortalTarget,
    /// Platform-level dismissal (web Escape, Android back, iOS
    /// swipe-down) — NOT backdrop taps, which are composition-level.
    pub on_dismiss: Option<Rc<dyn Fn()>>,
    pub trap_focus: bool,
    pub style: Option<StyleProp>,
    pub a11y: AccessibilityProps,
    pub ref_fill: Option<Box<dyn FnOnce(PortalHandle)>>,
}

/// Per-screen navigation context, `provide`d by the navigator into each
/// screen it mounts; a screen reads it with `inject::<ScreenNav>()`.
///
/// A navigator keeps screens alive while they are not on show: a swap
/// navigator keeps one per URL it has visited, a stack keeps the screens
/// under the top. A kept screen's effects, key listeners and portals all
/// stay live, so anything that should only act on the screen in front
/// asks [`is_shown`](Self::is_shown). The portal handler does, to hide an
/// overlay whose screen went behind (a portal mounts on the window, so
/// detaching its screen does not hide it), and so does `on_key`, so a
/// kept screen's shortcuts stand down.
///
/// It is also how a mounted screen hears its own state change. `SwapNav` and
/// `StackNav` are provided after the first screen builds, and a nested
/// navigator would shadow them, so a screen reads its query through
/// [`active_query`](Self::active_query).
///
/// Only a navigator makes one. The fields are the navigator's state, not
/// this screen's: `active_route` and `query` follow whichever screen is in
/// front. `route` names this screen's route, which several kept screens
/// can share (`/items/1` and `/items/2`), so comparing the two does not
/// say which screen is on show.
#[derive(Clone)]
pub struct ScreenNav {
    /// The route name of the navigator's screen on show.
    pub active_route: ReadSignal<&'static str>,
    /// This screen's route name.
    pub route: &'static str,
    /// The navigator's active query, whichever screen that is: a kept-alive
    /// screen that isn't showing sees the active screen's. Prefer
    /// [`active_query`](Self::active_query).
    pub query: ReadSignal<QueryParams>,
    presence: ScreenPresence,
}

/// Where a screen sits, for [`ScreenNav::is_shown`].
#[derive(Clone)]
struct ScreenPresence {
    /// This screen's concrete path, normalized the way the navigator keys
    /// its screens (`/items/2`, no trailing slash, no query).
    path: String,
    /// The navigator's active path, in the same form once normalized.
    active_path: ReadSignal<String>,
    /// The screen the navigator itself was mounted in, when it is nested:
    /// a screen is on show only while every screen around it is.
    enclosing: Option<Rc<ScreenNav>>,
}

impl ScreenNav {
    /// A navigator's constructor, public for tests that drive a screen's
    /// visibility by hand. `path` is this screen's concrete path;
    /// `enclosing` is the screen the navigator is mounted in.
    #[doc(hidden)]
    pub fn new(
        active_route: ReadSignal<&'static str>,
        route: &'static str,
        query: ReadSignal<QueryParams>,
        path: String,
        active_path: ReadSignal<String>,
        enclosing: Option<ScreenNav>,
    ) -> Self {
        ScreenNav {
            active_route,
            route,
            query,
            presence: ScreenPresence {
                path: normalize_screen_path(&path),
                active_path,
                enclosing: enclosing.map(Rc::new),
            },
        }
    }

    /// Whether this screen is the one on show: its navigator's active
    /// screen, inside a screen that is itself on show. Tracked, so an
    /// effect or reactive region that reads it re-runs when the screen
    /// comes to the front or goes behind.
    pub fn is_shown(&self) -> bool {
        self.shown(true)
    }

    /// [`is_shown`](Self::is_shown) without subscribing: for an event
    /// handler, which asks once and should not re-run.
    pub fn is_shown_untracked(&self) -> bool {
        self.shown(false)
    }

    fn shown(&self, track: bool) -> bool {
        let p = &self.presence;
        // A screen outlives neither its navigator nor the screen that
        // navigator is mounted in, so these are alive whenever this is
        // reachable. A dead one means the screen is being torn down:
        // nothing about it is on show.
        if !p.active_path.is_alive() {
            return false;
        }
        let active = if track { p.active_path.get() } else { p.active_path.peek() };
        normalize_screen_path(&active) == p.path
            && p.enclosing.as_ref().is_none_or(|outer| outer.shown(track))
    }

    /// This screen's current query, or `None` while it is not on show (see
    /// [`is_shown`](Self::is_shown)). Reactive: read it in an effect or a
    /// reactive region to follow a query-only navigation, which does not
    /// rebuild the screen. `screen_query()` is the snapshot from when it
    /// was built.
    pub fn active_query(&self) -> Option<QueryParams> {
        self.is_shown().then(|| self.query.get())
    }
}

/// A screen path in the form the navigators key their screens by: no
/// query, no trailing slash, and `/` for the root.
fn normalize_screen_path(path: &str) -> String {
    let path = path.split_once('?').map_or(path, |(p, _)| p);
    let t = path.trim_end_matches('/');
    if t.is_empty() {
        "/".to_string()
    } else {
        t.to_string()
    }
}
