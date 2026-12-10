//! First-party **Swap** navigator SDK — a flat set of co-equal screens
//! the user switches between (`Select`), with **author-supplied chrome**.
//!
//! It covers both tabs and drawers. There is no push/pop depth: selecting
//! a screen swaps the one visible screen. A "tab bar" or a "drawer panel"
//! is ordinary author layout wrapped around the navigator's single
//! **outlet** — the analog
//! of react-router's `<Outlet/>`:
//!
//! ```ignore
//! let home = Route::<()>::new("home", "/");
//! let nav: Ref<SwapHandle> = Ref::new();
//!
//! SwapNavigator::new(&home)
//!     .screen(home.clone(), |_| Screen::new(/* … */))
//!     .screen(settings.clone(), |_| Screen::new(/* … */))
//!     // The layout OWNS the tree and splats `{nav.outlet}`. "Tab bar" =
//!     // wrap the outlet in a bar; "drawer" = wrap it in an idea-ui Drawer.
//!     .layout(|nav| ui! {
//!         view {
//!             { nav.outlet }
//!             TabBar(active = nav.active_route, on_select = nav.on_select) { /* … */ }
//!         }
//!     })
//!     .bind(nav.clone());
//! ```
//!
//! # One handler, every host
//!
//! The authored surface here lowers to the vocabulary's
//! [`swap_navigator`](runtime_vocabulary::builders::swap_navigator)
//! builder, and the runtime side is the vocabulary's own swap handler —
//! installed on EVERY host by `register_builtins`. There are no
//! per-backend twins to drift apart, and no registration call for an app
//! to forget.
//!
//! Construction lowers to the vocabulary builder, the layout closure
//! adapts through the [`SwapNav`] world context the navigator mount
//! provides, `.bind` rides `.on_handle` (the unified [`NavHandle`]), and
//! the outlet is the plain `navigator_outlet()` element handed back as
//! `nav.outlet`.
//!
//! Selecting a screen dispatches a `Select` command; a `link` inside a
//! swap screen is rewritten to `Select` by the installed link activator
//! (so links switch, never push).
//!
//! **URL sync** needs no opt-in: every navigator registers with the
//! host-installed `handlers::nav_url_sync::UrlSyncService` automatically
//! (backend-web installs it at boot).
//!
//! # Sizing
//!
//! The navigator's root **fills its container by default** (width/height
//! 100% + `flex-grow: 1` — `navigator_fill_rules`), so an app whose root
//! is a navigator fills the viewport on every backend. The **outlet
//! fills too**: a style-less `{nav.outlet}` defaults to a bounded,
//! fillable flex region (`flex: 1 1 0` + `min-height: 0` —
//! `outlet_fill_rules`), so screens that assume they can fill — and
//! scroll views that need a bounded height — work with zero
//! configuration. Override either by styling it: `.style(...)` on the
//! navigator builder, and `navigator_outlet().style(...)` in the layout
//! in place of `{nav.outlet}`.
//!
//! # The outlet is one-shot — keep it in one stable spot
//!
//! `ctx.outlet` is a non-`Clone` value splatted exactly once; it cannot be
//! branched into a reactive `if`/`when` (see [`SwapContext`]). Responsive
//! layouts keep the outlet pinned and reactively restyle the chrome around
//! it — or use `idea_ui_nav::AppShell`, which packages the pinned-sidebar ⇄
//! drawer shape with a single sidebar build.

#![deny(missing_docs)]

use std::any::Any;
use std::collections::HashMap;
use std::rc::Rc;

use runtime_vocabulary::builders;
use runtime_vocabulary::glue::{inject, ChildList, Element, IntoElement, Ref, Signal};
use runtime_vocabulary::prims::{NavHandle, SwapNav};

pub use runtime_vocabulary::glue::{Route, RouteParams, ScreenState};
pub use runtime_vocabulary::prims::ScreenNav;
pub use runtime_vocabulary::prims::{MountPolicy, Screen};
/// The outlet, for a layout that styles it: `navigator_outlet().style(s)`
/// where `{nav.outlet}` would go.
pub use runtime_vocabulary::builders::navigator_outlet;
use runtime_vocabulary::style_attach::IntoStyleProp;

/// Presentation-label marker. There is no typed navigator payload any
/// more; the label string below is what introspection serves as
/// `NavSnapshot::type_name`, and this ZST keeps the historical name
/// resolvable for app code that spelled it.
pub struct SwapPresentation;

/// The presentation label reported by navigator introspection (and by
/// the wire, for a recorded session) — frozen at the historical
/// payload-struct path so snapshots stay comparable.
const SWAP_LABEL: &str = "swap_navigator::SwapPresentation";

/// Per-swap-screen options. Empty today (swap screens draw no navigator
/// chrome of their own), kept as a named type so per-screen metadata
/// can be added without an API break.
#[derive(Default, Clone)]
pub struct SwapScreenOptions {}

impl SwapScreenOptions {
    /// Empty options (`Default`).
    pub fn new() -> Self {
        Self::default()
    }
}

/// The value a swap navigator hands its `.layout(|nav| …)` closure.
/// Splat [`outlet`](Self::outlet) exactly once where the active screen
/// renders. Not `Clone` (the outlet is a one-shot element).
pub struct SwapContext {
    /// Splat into the layout (`{nav.outlet}`) where the active screen
    /// mounts.
    pub outlet: Element,
    /// Currently active route key — highlight the live tab/nav item.
    pub active_route: Signal<&'static str>,
    /// Full resolved path of the active screen.
    pub active_path: Signal<String>,
    /// Switch to a sibling screen by route name (`Select`).
    pub on_select: Rc<dyn Fn(&'static str)>,
    /// Whether [`back`](Self::back) has a screen to return to — only ever
    /// `true` with [`SwapBuilder::back_history`] on.
    pub can_go_back: Signal<bool>,
    /// Return to the screen selected before (what the platform's Back
    /// does with a back history). A "back" button in the layout calls it.
    pub back: Rc<dyn Fn()>,
}

/// Typed runtime handle to a live swap navigator, filled into the
/// [`Ref`] passed to [`SwapBuilder::bind`]. Wraps the vocabulary's
/// unified [`NavHandle`]. Cheap to clone.
/// Equal exactly when the two handles drive the same navigator —
/// DERIVED, because the wrapper adds no state and `NavHandle` already
/// answers the identity question (pointer equality on its dispatch
/// closure). A hand-written impl here would be a second copy of the same
/// rule, free to drift from the vocabulary's.
#[derive(Clone, PartialEq, Eq)]
pub struct SwapHandle {
    inner: NavHandle,
}

// Lets a `SwapHandle` (or a `Ref` to one) be a remote component's prop: the
// handle crosses as the navigator it wraps. A no-op unless the vocabulary's
// `remote` support is on.
runtime_vocabulary::__remote_nav_handle!(SwapHandle);

impl runtime_vocabulary::prims::NavHandleType for SwapHandle {
    fn nav_handle(&self) -> &NavHandle {
        &self.inner
    }
    fn from_nav_handle(handle: NavHandle) -> Self {
        Self { inner: handle }
    }
}

impl SwapHandle {
    /// Wrap the vocabulary handle (called by the `.bind` glue; authors
    /// get one from [`SwapBuilder::bind`]).
    pub fn from_inner(inner: NavHandle) -> Self {
        Self { inner }
    }

    /// Switch to `route`, building its URL from typed `params`.
    /// Selecting the already-active screen is a no-op at the driver.
    pub fn select<P: RouteParams + Clone>(&self, route: &Route<P>, params: P) {
        self.inner.select(route, params);
    }

    /// Switch to `route` with `state` as its query. On the active route this
    /// changes the query without rebuilding the screen, which reads it through
    /// `inject::<ScreenNav>()`, and on web it adds a history entry, so browser
    /// Back undoes it. See "A screen that owns a Back entry" in the
    /// navigation guide.
    pub fn select_with_state<P: RouteParams + Clone, S: ScreenState>(
        &self,
        route: &Route<P>,
        params: P,
        state: S,
    ) {
        self.inner.select_with_state(route, params, state);
    }

    /// Borrow the underlying kind-agnostic [`NavHandle`].
    pub fn inner(&self) -> &NavHandle {
        &self.inner
    }
}

/// The swap-navigator builder. [`SwapNavigator::new`] starts one; the
/// fluent [`SwapBuilder`] methods register screens, set the author
/// layout, and bind the `Ref`. The result drops into a `ui!` tree
/// (it coerces to an `Element`).
pub struct SwapNavigator {
    b: builders::SwapNavigatorBuilder,
}

impl SwapNavigator {
    /// Start a swap navigator whose initial (selected) screen is
    /// `initial`.
    pub fn new(initial: &Route<()>) -> Self {
        Self {
            b: builders::swap_navigator(initial).nav_label(SWAP_LABEL),
        }
    }
}

/// Fluent builder methods for the swap navigator. A trait (not inherent
/// methods) so the builder surface stays swappable underneath.
pub trait SwapBuilder: Sized {
    /// Register a screen: its route and the closure that builds the
    /// screen from typed params.
    fn screen<P, R, F>(self, route: Route<P>, render: F) -> Self
    where
        P: RouteParams + 'static,
        R: Into<Screen> + 'static,
        F: Fn(P) -> R + 'static;
    /// Set the author layout — the closure owns the chrome tree and
    /// splats `{nav.outlet}` where the active screen renders.
    fn layout<F>(self, f: F) -> Self
    where
        F: Fn(SwapContext) -> Element + 'static;
    /// Set the screen mount lifecycle — see [`MountPolicy`].
    fn mount_policy(self, policy: MountPolicy) -> Self;
    /// Keep a back history (off by default): Back returns to the screen
    /// selected before — Android's Back, Cmd+[ on macOS, Alt+Left on
    /// Windows and Linux, a mouse's back button. Leave it off for tabs.
    /// See the vocabulary's `SwapNavigatorBuilder::back_history`.
    fn back_history(self, keep: bool) -> Self;
    /// Move the scroll surface around the outlet when the screen changes
    /// (on by default): a new screen starts at its top; Back, the
    /// browser's Back, or a kept screen shown again returns to where it
    /// was left. Off for screens that keep their own position (a chat, a
    /// feed). See the vocabulary's `SwapNavigatorBuilder::scroll_restoration`.
    fn scroll_restoration(self, on: bool) -> Self;
    /// Bind a [`Ref<SwapHandle>`] so the app can switch screens
    /// imperatively.
    fn bind(self, r: Ref<SwapHandle>) -> Self;
    /// Style the navigator's root, in place of its fill-the-container
    /// default. To style the outlet, write `navigator_outlet().style(..)`
    /// in the layout where `{nav.outlet}` would go.
    fn style(self, style: impl IntoStyleProp) -> Self;
}

impl SwapBuilder for SwapNavigator {
    fn screen<P, R, F>(mut self, route: Route<P>, render: F) -> Self
    where
        P: RouteParams + 'static,
        R: Into<Screen> + 'static,
        F: Fn(P) -> R + 'static,
    {
        self.b = self.b.screen(route, render);
        self
    }

    fn layout<F>(mut self, f: F) -> Self
    where
        F: Fn(SwapContext) -> Element + 'static,
    {
        // The vocabulary layout closure takes no argument; the mount
        // provides `SwapNav` for the build window — adapt it into the
        // `SwapContext` parameter this SDK's `layout` takes.
        self.b = self.b.layout(move || {
            let nav = inject::<SwapNav>()
                .expect("swap-navigator: SwapNav provided by the navigator mount");
            f(SwapContext {
                outlet: navigator_outlet().build(),
                active_route: nav.active_route,
                active_path: nav.active_path,
                on_select: nav.on_select,
                can_go_back: nav.can_go_back,
                back: nav.back,
            })
        });
        self
    }

    fn mount_policy(mut self, policy: MountPolicy) -> Self {
        self.b = self.b.mount_policy(policy);
        self
    }

    fn back_history(mut self, keep: bool) -> Self {
        self.b = self.b.back_history(keep);
        self
    }

    fn scroll_restoration(mut self, on: bool) -> Self {
        self.b = self.b.scroll_restoration(on);
        self
    }

    fn style(mut self, style: impl IntoStyleProp) -> Self {
        self.b = self.b.style(style);
        self
    }

    fn bind(mut self, r: Ref<SwapHandle>) -> Self {
        self.b = self
            .b
            .on_handle(move |handle| {
                runtime_vocabulary::glue::fill_ref_while_mounted(r, SwapHandle::from_inner(handle))
            });
        self
    }
}

impl IntoElement for SwapNavigator {
    fn into_element(self) -> Element {
        self.b.build()
    }
}

impl ChildList for SwapNavigator {
    fn append_to(self, out: &mut Vec<Element>) {
        out.push(self.into_element());
    }
}

// NOTE: this SDK intentionally exposes NO registration seam. The swap
// handler is a vocabulary built-in installed by `register_builtins` on
// every host — including generic-registry (SSR / test) hosts — so there
// is nothing for an app to register. Don't add a no-op `register`: an
// unconstrained `fn register<B>(_: &mut B) {}` accepts a
// `&mut Registry<H>` happily, so a caller who assumed the usual seam
// convention gets a call that compiles and does nothing.

/// Convenience re-exports — glob-import to bring the builder, handle,
/// screen options, and value types into scope, including the shared data
/// surface (`Route`, `Screen`, `SwapContext`), so an app imports
/// everything from here.
pub mod prelude {
    pub use super::{
        navigator_outlet, MountPolicy, Route, Screen, SwapBuilder, SwapContext, SwapHandle,
        SwapNavigator, SwapPresentation, SwapScreenOptions,
    };
}
