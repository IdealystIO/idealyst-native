//! Render-elsewhere payload: `portal` (and the [`ScreenNav`] context the
//! portal's visibility effect reads).
//!
//! `overlay` / `anchored_overlay` have NO payload of their own — they
//! are build-time compositions that lower to a `PortalPrim` item with the backdrop /
//! content wiring added around the caller's children (see
//! [`crate::builders`]'s `overlay()` / `anchored_overlay()`).

use std::rc::Rc;

use runtime_shared::primitives::navigator::query::QueryParams;
use runtime_shared::primitives::portal::{PortalHandle, PortalTarget};
use runtime_world::{ReadSignal, Value};

use crate::a11y_prop::A11yProp;
use crate::style_attach::StyleProp;

/// The `portal` primitive — render children at a window-level target,
/// escaping layout and clipping. Fields are what the handler forwards to
/// `create_portal`.
pub struct PortalPrim {
    pub target: Value<PortalTarget>,
    /// Platform-level dismissal (web Escape, Android back, iOS
    /// swipe-down) — NOT backdrop taps, which are composition-level.
    pub on_dismiss: Option<Rc<dyn Fn()>>,
    /// The system Back alone (Android's), for an overlay where Back goes
    /// one step and Escape closes it. `None`: Back calls `on_dismiss`, like
    /// every other platform dismissal. No other platform sends Back to a
    /// portal.
    pub on_back: Option<Rc<dyn Fn()>>,
    pub trap_focus: Value<bool>,
    pub style: Option<StyleProp>,
    pub a11y: A11yProp,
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
/// A stack can also show several screens at once: a detail presented over
/// its list ([`Presentation`](crate::prims::Presentation)) leaves the list
/// visible *beneath* it. A screen beneath is on show, keeps its portals and
/// its own query, and is not [`is_front`](Self::is_front).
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
    /// The screens on show under the front one. `None` for a navigator that
    /// presents nothing, which shows one screen.
    beneath: Option<ReadSignal<Vec<BeneathScreen>>>,
    /// The front screen's query, where it isn't the navigator's active one:
    /// a stack with a default detail, whose `active_path` is then the front
    /// screen's path too.
    front_query: Option<ReadSignal<QueryParams>>,
    /// The screen the navigator itself was mounted in, when it is nested:
    /// a screen is on show only while every screen around it is.
    enclosing: Option<Rc<ScreenNav>>,
}

/// A screen on show with a surface over or beside it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct BeneathScreen {
    /// Its concrete path, normalized ([`normalize_screen_path`]).
    pub(crate) path: String,
    pub(crate) query: QueryParams,
    /// No surface above it is modal, so its `on_key` handlers still run.
    pub(crate) hears_keys: bool,
}

impl BeneathScreen {
    pub(crate) fn new(path: &str, query: QueryParams, hears_keys: bool) -> Self {
        Self { path: normalize_screen_path(path), query, hears_keys }
    }
}

/// How visible a screen has to be for a question about it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Presence {
    /// On show, in front or beneath.
    Shown,
    /// In front.
    Front,
    /// In front, or beneath surfaces that leave it usable.
    HearsKeys,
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
                beneath: None,
                front_query: None,
                enclosing: enclosing.map(Rc::new),
            },
        }
    }

    /// Follow the navigator's list of screens beneath the front one.
    pub(crate) fn with_beneath(mut self, beneath: ReadSignal<Vec<BeneathScreen>>) -> Self {
        self.presence.beneath = Some(beneath);
        self
    }

    /// Answer for the front screen from `path` and `query`, which a stack
    /// with a default detail keeps apart from its active entry.
    pub(crate) fn with_front(mut self, path: ReadSignal<String>, query: ReadSignal<QueryParams>) -> Self {
        self.presence.active_path = path;
        self.presence.front_query = Some(query);
        self
    }

    /// Whether this screen is on show: its navigator's active screen, or
    /// one beneath a surface that is open over it, inside a screen that is
    /// itself on show. Tracked, so an effect or reactive region that reads
    /// it re-runs when the screen comes into view or goes behind.
    pub fn is_shown(&self) -> bool {
        self.present(Presence::Shown, true)
    }

    /// [`is_shown`](Self::is_shown) without subscribing: for an event
    /// handler, which asks once and should not re-run.
    pub fn is_shown_untracked(&self) -> bool {
        self.present(Presence::Shown, false)
    }

    /// Whether this screen is the one in front: its navigator's active
    /// screen, inside a screen that is itself in front. The list beneath an
    /// open detail is on show and not in front. Tracked, like
    /// [`is_shown`](Self::is_shown).
    pub fn is_front(&self) -> bool {
        self.present(Presence::Front, true)
    }

    /// [`is_front`](Self::is_front) without subscribing.
    pub fn is_front_untracked(&self) -> bool {
        self.present(Presence::Front, false)
    }

    /// Whether a key press reaches this screen's `on_key`: in front, or
    /// beneath surfaces that aren't modal.
    pub(crate) fn hears_keys_untracked(&self) -> bool {
        self.present(Presence::HearsKeys, false)
    }

    fn present(&self, want: Presence, track: bool) -> bool {
        let p = &self.presence;
        // A screen outlives neither its navigator nor the screen that
        // navigator is mounted in, so these are alive whenever this is
        // reachable. A dead one means the screen is being torn down:
        // nothing about it is on show.
        if !p.active_path.is_alive() {
            return false;
        }
        let active = if track { p.active_path.get() } else { p.active_path.peek() };
        let here = normalize_screen_path(&active) == p.path
            || match want {
                Presence::Front => false,
                Presence::Shown => self.beneath(track, |_| ()).is_some(),
                Presence::HearsKeys => self.beneath(track, |b| b.hears_keys) == Some(true),
            };
        here && p.enclosing.as_ref().is_none_or(|outer| outer.present(want, track))
    }

    /// Read this screen's entry in the list of screens beneath, if it is
    /// one of them.
    fn beneath<R>(&self, track: bool, read: impl Fn(&BeneathScreen) -> R) -> Option<R> {
        let list = self.presence.beneath.filter(|l| l.is_alive())?;
        let find = |l: &Vec<BeneathScreen>| l.iter().find(|b| b.path == self.presence.path).map(&read);
        if track { list.with(find) } else { list.with_untracked(find) }
    }

    /// This screen's current query, or `None` while it is not on show (see
    /// [`is_shown`](Self::is_shown)). Reactive: read it in an effect or a
    /// reactive region to follow a query-only navigation, which does not
    /// rebuild the screen. `screen_query()` is the snapshot from when it
    /// was built.
    ///
    /// It is this screen's own query also beneath an open surface, whose
    /// screen has another.
    pub fn active_query(&self) -> Option<QueryParams> {
        if !self.is_shown() {
            return None;
        }
        let in_front = normalize_screen_path(&self.presence.active_path.get()) == self.presence.path;
        if in_front { Some(self.presence.front_query.unwrap_or(self.query).get()) } else { self.beneath(true, |b| b.query.clone()) }
    }
}

/// A screen path in the form the navigators key their screens by: no
/// query, no trailing slash, and `/` for the root.
pub(crate) fn normalize_screen_path(path: &str) -> String {
    let path = path.split_once('?').map_or(path, |(p, _)| p);
    let t = path.trim_end_matches('/');
    if t.is_empty() {
        "/".to_string()
    } else {
        t.to_string()
    }
}
