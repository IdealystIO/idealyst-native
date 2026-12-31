//! Stack navigator on the **outlet model** — the push/pop sibling of
//! `swap-navigator`.
//!
//! A stack has depth: `push` mounts a screen on top of a back-stack, `pop`
//! removes the top and reveals the one below (whose scope stayed alive, so its
//! state is intact). The visible screen is the top of the stack, swapped into
//! the navigator's single outlet.
//!
//! Chrome is **author layout**: `.layout(|nav| …)` wraps `{nav.outlet}` and can
//! read `nav.active_route` / `nav.can_go_back` / `nav.depth` and call `nav.pop`
//! — e.g. an `idea_ui_nav::StackHeader`. The author derives the title from the
//! active route. This mirrors `swap-navigator`; the only difference is the
//! command vocabulary (Push/Pop/Replace/Reset vs Select) and that lower screens
//! stay mounted beneath the top.
//!
//! ```ignore
//! StackNavigator::new(&HOME)
//!     .screen(HOME, |_| Screen::new(/* … */))
//!     .screen(DETAIL, |p: DetailParams| Screen::new(/* … */))
//!     .layout(|nav| ui! {
//!         view {
//!             StackHeader(
//!                 title = rx!(title_for(nav.active_route.get())),
//!                 show_back = nav.can_go_back,
//!                 on_back = nav.pop.clone(),
//!             )
//!             { nav.outlet }
//!         }
//!     })
//!     .bind(nav);
//! ```
//!
//! # One handler, every host
//!
//! The authored surface lowers to the vocabulary's
//! [`stack_navigator`](runtime_vocabulary::builders::stack_navigator)
//! builder; the runtime side is the vocabulary's own stack handler,
//! installed on every host by `register_builtins`. There is no
//! per-backend handler to register, and URL sync needs
//! no opt-in (every navigator registers with the host-installed
//! `handlers::nav_url_sync::UrlSyncService`).
//!
//! # Native push — real transitions and the interactive back gesture
//!
//! On a host that installs a **stack presenter**, this navigator does not
//! swap its outlet at all. It drives a real platform navigation container
//! seated inside the outlet, which is what buys animated push/pop and —
//! the part that is not cosmetic — the **interactive swipe-back gesture**
//! and the system Back button.
//!
//! Chrome stays author layout everywhere: the native bar is hidden and
//! the author's `StackHeader` renders on every backend, so observable
//! output is uniform per CLAUDE.md §7 while the *transition mechanics*
//! are platform-idiomatic.
//!
//! ## The seam
//!
//! [`runtime_vocabulary::handlers::nav_native_push`] — shaped after
//! `nav_url_sync`, and for the same reason: a capability only some hosts
//! can provide, consulted from a handler that is generic over every host.
//! A host installs one `StackPresenter` at boot; the vocabulary's stack
//! handler calls `attach(outlet)` at mount and, if the presenter accepts,
//! routes its five direction-tagged reveals (`seat` / `push` / `pop` /
//! `replace` / `reset`) at the returned `NativePushHandle` instead of
//! inserting into the outlet.
//!
//! **Direction is the whole point.** A stack push and a stack pop make
//! the same content change — the top screen is swapped — and differ only
//! in which way the user went. A `UINavigationController` needs that to
//! animate; the gesture needs it to exist at all. A single
//! direction-blind reveal could not express it.
//!
//! A presenter that declines (`attach` returns `None`) leaves the outlet
//! swap byte-identical, which is what
//! `native_push_declined_presenter_falls_back_to_the_outlet_swap` pins.
//!
//! ## User-initiated back flows the other way
//!
//! A completed swipe-back or a system Back press moves the native
//! container *before* the handler knows. The presenter therefore calls
//! the closure it was handed via `set_user_pop`, which pops the logical
//! stack and republishes depth/chrome/active state **without** calling
//! `pop` back into the presenter — that would pop it twice. See
//! `native_push_user_pop_reconciles_without_driving_the_presenter`.
//!
//! One consequence worth knowing: on that path the popped screen's
//! `Realized` is dropped AFTER the animation, so author cleanups fire
//! with the revealed screen already on screen. The app-initiated path
//! keeps the original drop-then-reveal ordering. The difference is
//! inherent to a gesture the user drives and may cancel.
//!
//! ## Retention is tightened on attach
//!
//! A native container retains what it covers, so [`StackRetention::Rebuild`]
//! — which disposes the screen a push covers — would tear down a subtree
//! the container is still displaying. A successful attach forces
//! `Retain`, whatever the app asked for.
//!
//! ## Where the presenters live
//!
//! Implementations are per-platform helper crates, not backends:
//! `ios-navigator-helpers::IosStackPresenter` is the
//! `UINavigationController` one. They cannot be installed from the
//! backend crate — the helpers depend on *it*, so that would be a
//! dependency cycle — and this crate depends on both sides, which is why
//! the install lives in `StackNavigator::new` (idempotent, once per
//! thread).
//!
//! `android-navigator-helpers::AndroidStackPresenter` is the Android one.
//! Android has no platform view that owns a stack, so it seats a
//! view-level container (`RustStackPresenter.kt`) that plays Material's
//! shared-axis transition and takes system Back while more than one
//! screen is stacked; its module docs say why that beats FragmentManager.
//! Predictive back (scrubbing the pop with the gesture) is not wired:
//! Back runs the pop transition once the gesture commits.

//! # The header-options carrier
//!
//! Per-screen header options ride the vocabulary's [`Screen`] value
//! (`Element` + opaque `Rc<dyn Any>` options) that a route's render
//! closure returns (`Into<Screen>` keeps bare-`Element` screens
//! source-compatible). The stack handler stores the options on each
//! back-stack entry and republishes the ACTIVE screen's options into
//! `StackNav::screen_chrome` as a rev-stamped [`ScreenChrome`] on every
//! navigation; [`header_state`] downcasts to [`StackScreenOptions`] and
//! derives the [`StackHeaderState`] an author `StackHeader` renders. So
//! `Screen::new(x).title("…").header_right(btn)` is all an author needs.
//!
//! # Presented screens: a detail over its list
//!
//! A route may be drawn over the screen beneath instead of pushed, by the
//! window's width: `.present(DETAIL, Presentation::adaptive(modal))` pushes
//! it on a phone and draws it with the `modal` [`Presenter`] on a wide
//! window. It stays one stack with one back-stack and URL. The presenter is
//! an author function that draws the surface and places
//! [`Presented::outlet`] in it. A surface that sits beside the outlet, such
//! as a panel, needs `{ nav.presented }` where it should go; one drawn in a
//! portal needs nothing in the layout.
//!
//! [`StackHandle::show`] opens such a route from a list row: it replaces
//! what is presented over the list instead of stacking on it.
//!
//! # Sizing
//!
//! The navigator's root **fills its container by default** (width/height
//! 100% + `flex-grow: 1` — `navigator_fill_rules`). Override by styling
//! it: `StackNavigator::new(&home).style(my_style)`.
//!
//! # Screen retention — what happens below the top
//!
//! Covered screens follow [`StackRetention`], resolved per platform by
//! default: on **web**, a push **disposes** the covered screen and pop
//! re-mounts it from its URL (browser semantics — nothing below the visible
//! page stays resident, and a cold deep link never mounts the parent it
//! synthesizes for Back until you actually pop to it); everywhere else,
//! covered screens stay alive (native-stack semantics — pop reveals them
//! with state intact). Force either with `.retention(...)`.

#![deny(missing_docs)]

use std::rc::Rc;

use runtime_vocabulary::builders;
use runtime_vocabulary::glue::{inject, ChildList, Element, IntoElement, Ref, Signal};
use runtime_vocabulary::prims::{NavHandle, ScreenBehavior, ScreenChrome, StackNav};
use runtime_vocabulary::glue::primitives::navigator::ScreenState;

pub use runtime_vocabulary::glue::primitives::navigator::{
    HeaderButton, Route, RouteParams, StackHeaderState,
};
pub use runtime_vocabulary::prims::{DefaultDetail, Presentation, Presented, Presenter, Screen, StackRetention};
/// The outlet, for a layout that styles it: `navigator_outlet().style(s)`
/// where `{nav.outlet}` would go.
pub use runtime_vocabulary::builders::navigator_outlet;
use runtime_vocabulary::style_attach::IntoStyleProp;

/// Presentation-label marker. There is no typed navigator payload any
/// more; the label string below is what introspection serves as
/// `NavSnapshot::type_name`, and this ZST keeps the historical name
/// resolvable for app code that spelled it.
pub struct StackPresentation;

/// The presentation label reported by navigator introspection (and by
/// the wire, for a recorded session) — frozen at the historical
/// payload-struct path so snapshots stay comparable.
const STACK_LABEL: &str = "stack_navigator::StackPresentation";

// =============================================================================
// StackContext — handed to the author `.layout(|nav| …)` closure
// =============================================================================

/// The value a stack navigator hands its `.layout(|nav| …)` closure.
/// Not `Clone` (the outlet is one-shot).
///
/// While a route is presented over another ([`Presentation`]), the
/// `active_*` signals and `depth` describe the front screen and the whole
/// stack; `can_go_back`, `pop` and `screen_chrome` describe the screen the
/// layout's own bar sits over. So a layout needs no change to look right
/// behind an open detail.
pub struct StackContext {
    /// Splat into the layout (`{nav.outlet}`) where the top screen
    /// mounts.
    pub outlet: Element,
    /// The active (top) screen's route name.
    pub active_route: Signal<&'static str>,
    /// The active screen's full path.
    pub active_path: Signal<String>,
    /// The full path of the screen in front: the default detail's while it
    /// shows ([`StackBuilder::default_detail`]), else `active_path`. A list
    /// marks its open row with it.
    pub front_path: Signal<String>,
    /// Stack depth (1 at the root).
    pub depth: Signal<usize>,
    /// Whether `pop` has somewhere to go — gate the back affordance on
    /// it. With nothing presented, that is depth > 1.
    pub can_go_back: Signal<bool>,
    /// Pop the screen in the outlet and whatever is presented over it
    /// (no-op at the root, and while a presented screen locks Back).
    pub pop: Rc<dyn Fn()>,
    /// The chrome payload of the screen in the outlet, republished on every
    /// navigation. Read it via [`header_state`] inside `rx!` and feed
    /// the result to an `idea_ui_nav::StackHeader`.
    pub screen_chrome: Signal<ScreenChrome>,
    /// Splat into the layout (`{nav.presented}`) where presented screens'
    /// surfaces mount, such as a panel beside the outlet. It has no box of
    /// its own. Left out, they mount after the layout, which suits anything
    /// drawn in a portal.
    pub presented: Element,
}

/// Read the current [`StackHeaderState`] out of a
/// [`StackContext::screen_chrome`] signal. Reactive: call it inside
/// `rx!` / a component read so the header re-renders when the screen in
/// the outlet (hence its slots) changes. A live screen with no options
/// yields the default (empty-title) state (downcast-or-default);
/// `native` is `false` — this is the backend-neutral outlet handler, so
/// there is no platform bar to defer to.
pub fn header_state(screen_chrome: &Signal<ScreenChrome>) -> Option<StackHeaderState> {
    let chrome = screen_chrome.get();
    if chrome.rev == 0 {
        // Nothing published yet (pre-seat) — no header.
        return None;
    }
    let opts = chrome
        .options
        .as_ref()
        .and_then(|any| any.downcast_ref::<StackScreenOptions>().cloned())
        .unwrap_or_default();
    Some(opts.to_state(false))
}

// =============================================================================
// Per-screen header slots
// =============================================================================

/// Per-screen header options for a stack navigator: title,
/// leading/trailing [`HeaderButton`] slots, `hide_header`, plus the
/// what the screen asks of the platform while on top — `back_enabled`
/// (the swipe-back / system-Back lock) and `fullscreen` — which the stack
/// applies on iOS and Android (see [`ScreenBehavior`]). Set them via
/// [`StackScreenExt`] on the [`Screen`] a `.screen(...)` render closure
/// returns.
#[derive(Clone)]
pub struct StackScreenOptions {
    /// The screen title.
    pub title: Option<String>,
    /// Leading header slot.
    pub header_left: Option<HeaderButton>,
    /// Trailing header slot.
    pub header_right: Option<HeaderButton>,
    /// Hide the header entirely for this screen.
    pub hide_header: bool,
    /// Whether the platform back affordance — iOS's swipe-back,
    /// Android's system Back — may pop THIS screen (default `true`). An
    /// imperative `pop` still works when it's `false`. On the ROOT screen
    /// `false` also keeps Android's Back from leaving the app (with or
    /// without a native presenter). Web and desktop have no back
    /// affordance to lock. While the screen is presented over another, on
    /// every platform, `false` also blocks whatever would close or replace
    /// its surface ([`Presented::dismiss`], [`StackHandle::show`]).
    pub back_enabled: bool,
    /// Full-screen (system bars hidden) while THIS screen is on top, on
    /// iOS and Android (default `false`).
    pub fullscreen: bool,
}

impl Default for StackScreenOptions {
    fn default() -> Self {
        Self {
            title: None,
            header_left: None,
            header_right: None,
            hide_header: false,
            back_enabled: true,
            fullscreen: false,
        }
    }
}

impl StackScreenOptions {
    fn to_state(&self, native: bool) -> StackHeaderState {
        StackHeaderState {
            title: self.title.clone().unwrap_or_default(),
            left: self.header_left.clone(),
            right: self.header_right.clone(),
            hidden: self.hide_header,
            native,
        }
    }
}

/// Fluent per-screen header setters on the [`Screen`] a `.screen(...)`
/// render closure returns: `Screen::new(...).title("Detail")
/// .header_right(btn)`.
pub trait StackScreenExt {
    /// Set the screen title.
    fn title(self, t: impl Into<String>) -> Self;
    /// Set the leading header slot.
    fn header_left(self, btn: HeaderButton) -> Self;
    /// Set the trailing header slot.
    fn header_right(self, btn: HeaderButton) -> Self;
    /// Hide the header for this screen.
    fn hide_header(self, hide: bool) -> Self;
    /// Allow/deny the platform back affordance for this screen. Presented
    /// over another, `false` also keeps its surface open: Escape, a close
    /// button, a press outside and another row's `show` do nothing.
    fn back_enabled(self, enabled: bool) -> Self;
    /// Request full-screen while this screen is on top (native mobile).
    fn fullscreen(self, fullscreen: bool) -> Self;
}

fn with_stack_options<F: FnOnce(&mut StackScreenOptions)>(screen: Screen, f: F) -> Screen {
    let mut opts = screen
        .options_as::<StackScreenOptions>()
        .cloned()
        .unwrap_or_default();
    f(&mut opts);
    screen.with(opts)
}

impl StackScreenExt for Screen {
    fn title(self, t: impl Into<String>) -> Self {
        with_stack_options(self, |o| o.title = Some(t.into()))
    }
    fn header_left(self, btn: HeaderButton) -> Self {
        with_stack_options(self, |o| o.header_left = Some(btn))
    }
    fn header_right(self, btn: HeaderButton) -> Self {
        with_stack_options(self, |o| o.header_right = Some(btn))
    }
    fn hide_header(self, hide: bool) -> Self {
        with_stack_options(self, |o| o.hide_header = hide)
    }
    fn back_enabled(self, enabled: bool) -> Self {
        with_stack_options(self, |o| o.back_enabled = enabled)
    }
    fn fullscreen(self, fullscreen: bool) -> Self {
        with_stack_options(self, |o| o.fullscreen = fullscreen)
    }
}

// =============================================================================
// Handle / builder
// =============================================================================

/// Typed handle to a live stack navigator, filled into the `Ref` passed
/// to [`StackBuilder::bind`]. Wraps the vocabulary's unified
/// [`NavHandle`].
/// Equal exactly when the two handles drive the same navigator —
/// DERIVED for the same reason as `SwapHandle`: `NavHandle` owns the
/// identity rule (pointer equality on its dispatch closure) and the
/// wrapper adds no state of its own.
#[derive(Clone, PartialEq, Eq)]
pub struct StackHandle {
    inner: NavHandle,
}

// Lets a `StackHandle` (or a `Ref` to one) be a remote component's prop: the
// handle crosses as the navigator it wraps. A no-op unless the vocabulary's
// `remote` support is on.
runtime_vocabulary::__remote_nav_handle!(StackHandle);

impl runtime_vocabulary::prims::NavHandleType for StackHandle {
    fn nav_handle(&self) -> &NavHandle {
        &self.inner
    }
    fn from_nav_handle(handle: NavHandle) -> Self {
        Self { inner: handle }
    }
}

impl StackHandle {
    /// Wrap the vocabulary handle (called by the `.bind` glue).
    pub fn from_inner(inner: NavHandle) -> Self {
        Self { inner }
    }

    /// Push `route` onto the stack, building its URL from typed
    /// `params`.
    pub fn push<P: RouteParams + Clone>(&self, route: &Route<P>, params: P) {
        self.inner.push(route, params);
    }

    /// Open `route` over the screen in the outlet, in place of whatever is
    /// presented there: what a list row does with its detail. With nothing
    /// presented it is a [`push`](Self::push), so on a phone it is one.
    /// Does nothing while the screen it would replace locks Back
    /// ([`StackScreenExt::back_enabled`]).
    pub fn show<P: RouteParams + Clone>(&self, route: &Route<P>, params: P) {
        self.inner.show(route, params);
    }

    /// [`show`](Self::show), carrying `state` as the screen's query params.
    pub fn show_with_state<P: RouteParams + Clone, S: ScreenState>(&self, route: &Route<P>, params: P, state: S) {
        self.inner.show_with_state(route, params, state);
    }

    /// Pop the top screen (no-op at the root).
    pub fn pop(&self) {
        self.inner.pop();
    }

    /// Replace the top screen with `route`. The screens below stay, so
    /// Back skips the replaced one. Under a native presenter (iOS,
    /// Android) the
    /// new screen slides in like a push; a replace that only changes
    /// the query updates the live screen in place instead.
    pub fn replace<P: RouteParams + Clone>(&self, route: &Route<P>, params: P) {
        self.inner.replace(route, params);
    }

    /// Reset the whole stack to a single `route`.
    pub fn reset<P: RouteParams + Clone>(&self, route: &Route<P>, params: P) {
        self.inner.reset(route, params);
    }

    /// Borrow the underlying kind-agnostic handle.
    pub fn inner(&self) -> &NavHandle {
        &self.inner
    }
}

/// The stack-navigator builder. [`StackNavigator::new`] starts one; the
/// result drops into a `ui!` tree (it coerces to an `Element`).
pub struct StackNavigator {
    b: builders::StackNavigatorBuilder,
}

impl StackNavigator {
    /// Start a stack whose root screen is `initial`.
    pub fn new(initial: &Route<()>) -> Self {
        install_native_presenter();
        Self {
            b: builders::stack_navigator(initial)
                .nav_label(STACK_LABEL)
                .screen_behavior(|options| {
                    options
                        .downcast_ref::<StackScreenOptions>()
                        .map(|o| ScreenBehavior { back_enabled: o.back_enabled, fullscreen: o.fullscreen })
                        .unwrap_or_default()
                })
                .screen_header(|options| {
                    options.downcast_ref::<StackScreenOptions>().map(|o| o.to_state(false)).unwrap_or_default()
                }),
        }
    }
}

/// Install this platform's native-transition presenter, once per thread.
///
/// # Why here and not at backend boot
///
/// The presenter implementations live in the per-platform helper crates
/// (`ios-navigator-helpers`, `android-navigator-helpers`), and those
/// depend on their backend crate — so the backend cannot install one
/// without a dependency cycle. This crate depends on both sides, which
/// makes it the only place the wiring can live.
///
/// # Why on `new` and not on `bind`
///
/// The seam must be populated before any stack MOUNTS, and `new` is the
/// one call every stack makes first. It is idempotent and costs a
/// thread-local bool after the first call, so paying it per navigator is
/// cheaper than the alternatives are complicated.
///
/// On a platform with no presenter this compiles to nothing and the
/// handler keeps its outlet-swap path.
fn install_native_presenter() {
    #[cfg(all(target_os = "ios", not(target_arch = "wasm32")))]
    {
        use std::cell::Cell;
        runtime_tls::thread_local! {
            static INSTALLED: Cell<bool> = const { Cell::new(false) };
        }
        INSTALLED.with(|done| {
            if !done.get() {
                ios_navigator_helpers::install_stack_presenter();
                done.set(true);
            }
        });
    }
    #[cfg(all(target_os = "android", not(target_arch = "wasm32")))]
    {
        use std::cell::Cell;
        runtime_tls::thread_local! {
            static INSTALLED: Cell<bool> = const { Cell::new(false) };
        }
        INSTALLED.with(|done| {
            if !done.get() {
                android_navigator_helpers::install_stack_presenter();
                done.set(true);
            }
        });
    }
}

/// Fluent builder methods. A trait (not inherent methods) so the builder
/// surface stays swappable underneath.
pub trait StackBuilder: Sized {
    /// Register a screen: its route and the closure building it from
    /// params.
    fn screen<P, R, F>(self, route: Route<P>, render: F) -> Self
    where
        P: RouteParams + 'static,
        R: Into<Screen> + 'static,
        F: Fn(P) -> R + 'static;
    /// How `route` is drawn: pushed, or over the screen beneath by a
    /// [`Presenter`], by the window's width. See [`Presentation`]. The route
    /// also needs its `.screen(..)`.
    fn present<P: RouteParams + 'static>(self, route: Route<P>, presentation: Presentation) -> Self;
    /// Show `default` beside its list while nothing else is open there, on a
    /// window wide enough for a non-modal presenter, with no width check in
    /// the app. See [`DefaultDetail`], which also has the three options. A
    /// second call replaces the first.
    ///
    /// The route needs its `.screen(..)` and a `.present(..)` with a
    /// presenter that isn't modal at some width; without them this panics in
    /// debug builds and is ignored in release ones.
    fn default_detail(self, default: DefaultDetail) -> Self;
    /// Set the author layout — wraps `{nav.outlet}` with chrome.
    fn layout<F>(self, f: F) -> Self
    where
        F: Fn(StackContext) -> Element + 'static;
    /// Set the covered-screen lifecycle — see [`StackRetention`].
    fn retention(self, r: StackRetention) -> Self;
    /// Move the scroll surface around the outlet when the screen changes
    /// (on by default): a push or replace starts the new screen at its
    /// top, and a pop returns the revealed screen to where it was covered.
    /// Off for screens that keep their own position (a chat, a feed). See
    /// the vocabulary's `StackNavigatorBuilder::scroll_restoration`.
    fn scroll_restoration(self, on: bool) -> Self;
    /// Bind a `Ref<StackHandle>` for imperative push/pop.
    fn bind(self, r: Ref<StackHandle>) -> Self;
    /// Style the navigator's root, in place of its fill-the-container
    /// default. To style the outlet, write `navigator_outlet().style(..)`
    /// in the layout where `{nav.outlet}` would go.
    fn style(self, style: impl IntoStyleProp) -> Self;
}

impl StackBuilder for StackNavigator {
    fn screen<P, R, F>(mut self, route: Route<P>, render: F) -> Self
    where
        P: RouteParams + 'static,
        R: Into<Screen> + 'static,
        F: Fn(P) -> R + 'static,
    {
        self.b = self.b.screen(route, render);
        self
    }

    fn present<P: RouteParams + 'static>(mut self, route: Route<P>, presentation: Presentation) -> Self {
        self.b = self.b.present(route, presentation);
        self
    }

    fn default_detail(mut self, default: DefaultDetail) -> Self {
        self.b = self.b.default_detail(default);
        self
    }

    fn layout<F>(mut self, f: F) -> Self
    where
        F: Fn(StackContext) -> Element + 'static,
    {
        self.b = self.b.layout(move || {
            let nav = inject::<StackNav>()
                .expect("stack-navigator: StackNav provided by the navigator mount");
            f(StackContext {
                outlet: navigator_outlet().build(),
                active_route: nav.active_route,
                active_path: nav.active_path,
                front_path: nav.front_path,
                depth: nav.depth,
                can_go_back: nav.can_go_back,
                pop: nav.pop,
                screen_chrome: nav.screen_chrome,
                presented: (nav.presented)(),
            })
        });
        self
    }

    fn retention(mut self, r: StackRetention) -> Self {
        self.b = self.b.retention(r);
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

    fn bind(mut self, r: Ref<StackHandle>) -> Self {
        self.b = self
            .b
            .on_handle(move |handle| {
                runtime_vocabulary::glue::fill_ref_while_mounted(r, StackHandle::from_inner(handle))
            });
        self
    }
}

impl IntoElement for StackNavigator {
    fn into_element(self) -> Element {
        self.b.build()
    }
}

impl ChildList for StackNavigator {
    fn append_to(self, out: &mut Vec<Element>) {
        out.push(self.into_element());
    }
}

// NOTE: this SDK intentionally exposes NO registration seam. The stack
// handler is a vocabulary built-in installed by `register_builtins` on
// every host, so there is nothing for an app to register. Don't add a
// no-op `register`: an unconstrained `fn register<B>(_: &mut B) {}`
// accepts a `&mut Registry<H>` happily, so a caller who assumed the usual
// seam convention gets a call that compiles and does nothing.

/// Convenience re-exports, including the shared data surface (`Route`,
/// `Screen`, `StackContext`), so an app imports everything from here.
pub mod prelude {
    pub use super::{
        header_state, navigator_outlet, DefaultDetail, HeaderButton, Presentation, Presented, Presenter, Route, Screen,
        StackBuilder, StackContext, StackHandle, StackHeaderState, StackNavigator, StackPresentation,
        StackRetention, StackScreenExt, StackScreenOptions,
    };
}
