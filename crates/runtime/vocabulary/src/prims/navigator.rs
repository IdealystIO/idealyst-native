//! Navigator payloads: `swap_navigator`, `stack_navigator`, and the
//! `navigator_outlet` — the outlet-model navigation primitives.
//!
//! - Swap and stack are ordinary vocabulary primitives mounted through
//!   the registry, exactly like `view`. The routing *data* types that are
//!   Element-free and pure (`Route`, `RouteParams`, `NavCommand`,
//!   `join_path`/`match_prefix`/`match_pattern`, the nav-base and
//!   screen-state/route thread-local guards, the fill-rule constructors)
//!   are reused from `runtime_shared::primitives::navigator`.
//! - Navigator context is a world-context value ([`SwapNav`] /
//!   [`StackNav`], `provide`d by the handler around the author layout
//!   build and read back with `inject`); the author layout places the
//!   screens by splatting the plain
//!   [`navigator_outlet`](crate::builders::navigator_outlet) builder.
//! - Nav-state signals and the dispatch driver effect are created inside
//!   the mount handler, so the enclosing `Realized` owns them — one drop
//!   tears the whole navigator down.
//!
//! Screens are held as retained [`runtime_scene::Realized`] subtrees:
//! cached (persistent-policy) screens keep their nodes + reactive scope
//! while DETACHED from the tree, and are re-inserted on return without
//! re-running the route builder; dropping the `Realized` is the entire
//! screen teardown.

use std::any::Any;
use std::collections::HashMap;
use std::rc::Rc;

use runtime_shared::accessibility::AccessibilityProps;
use runtime_shared::primitives::navigator::{
    split_query, NavCommand, QueryParams, Route, RouteParams, ScreenState, StackHeaderState,
};
use runtime_shared::Breakpoint;
use runtime_scene::Element;
use runtime_world::{ReadSignal, Signal};

use crate::style_attach::StyleProp;

// ===========================================================================
// Routing config
// ===========================================================================

/// Build typed params back from `:segment` captures.
pub type ParamsFromSegments = Rc<dyn Fn(&HashMap<String, String>) -> Option<Box<dyn Any>>>;

/// One registered route: its (navigator-relative) URL pattern, the
/// type-erased screen builder, and the segment→params reconstructor.
/// The builder returns a [`Screen`] (a
/// scene `Element` plus opaque per-screen options — `Into<Screen>`
/// keeps plain-`Element` builders source-compatible).
pub struct NavScreenEntry {
    pub path: &'static str,
    pub build: Rc<dyn Fn(Box<dyn Any>) -> Screen>,
    pub from_segments: ParamsFromSegments,
    /// Registration index within its navigator (0 = first `.screen(..)`),
    /// stamped by [`NavConfig::insert_screen`]. The LAST tie-break of
    /// route resolution: [`NavConfig::screens`] is a `HashMap`, whose
    /// iteration order is randomly seeded per map, so two equally
    /// specific patterns (`/:id` next to `/:slug`) would otherwise resolve
    /// differently from one process run to the next.
    pub order: usize,
}

// ===========================================================================
// Screen — what a route's render closure returns (body + header-options
// carrier)
// ===========================================================================

/// A renderable screen: the body `Element` plus SDK-defined options.
///
/// Options are opaque to the vocabulary (`Rc<dyn Any>`): each SDK
/// defines its own typed options struct (the stack SDK's
/// `StackScreenOptions` with title + bar-button slots) and exposes
/// builder methods (via an extension trait on `Screen`) that wrap
/// [`with`](Self::with). The stack handler carries the ACTIVE screen's
/// options through [`ScreenChrome`] / [`StackNav::screen_chrome`]; the
/// SDK downcasts at read time. `impl From<Element> for Screen` keeps
/// the no-options form ergonomic (`.screen(R, |_| element)`).
///
/// `Rc`, not `Box`: the stack keeps the options on the
/// back-stack entry AND republishes them into the chrome signal on
/// every reveal — two owners.
pub struct Screen {
    /// The screen body.
    pub element: Element,
    /// Opaque, SDK-defined per-screen options (`None` = no options).
    pub options: Option<Rc<dyn Any>>,
}

impl Screen {
    /// A screen with no options.
    pub fn new(element: impl Into<Element>) -> Self {
        Self { element: element.into(), options: None }
    }

    /// Set this screen's SDK-defined options (replaces any existing).
    pub fn with<T: Any + 'static>(mut self, options: T) -> Self {
        self.options = Some(Rc::new(options));
        self
    }

    /// Downcast the options to a borrow of `T`. `None` when the screen
    /// has no options or the stored type doesn't match.
    pub fn options_as<T: Any + 'static>(&self) -> Option<&T> {
        self.options.as_ref().and_then(|o| o.downcast_ref::<T>())
    }
}

impl From<Element> for Screen {
    fn from(element: Element) -> Self {
        Screen::new(element)
    }
}

/// The ACTIVE stack screen's chrome payload, published into
/// [`StackNav::screen_chrome`] on every navigation. `rev`-stamped so a
/// push/pop between screens with IDENTICAL options still notifies (the
/// screen underneath swapped; the kernel's guarded `set` needs an
/// inequality, which the stamp provides).
#[derive(Clone)]
pub struct ScreenChrome {
    /// Publish counter (monotonic per navigator; equality key).
    pub rev: u64,
    /// The active screen's opaque options (`None` = screen set none).
    pub options: Option<Rc<dyn Any>>,
}

impl PartialEq for ScreenChrome {
    fn eq(&self, other: &Self) -> bool {
        self.rev == other.rev
    }
}

// ===========================================================================
// LinkActivator — the ambient route-link seam (`link(route = …)`)
// ===========================================================================

/// The ambient link activator: how a declarative `link(route = …)`
/// resolves to the ENCLOSING navigator's dispatch. Each navigator
/// `provide`s one while building its screens (owned by each screen's
/// scope) and its author layout: the swap stages `Select`, the stack
/// stages `Push`.
///
/// The vocabulary link handler captures it AT MOUNT (builders are pure
/// data, and construction + mount are the same synchronous pass). A link
/// mounted outside any navigator captures `None` and silently no-ops on
/// activation. Same documented limitation as
/// [`ScreenNav`](crate::prims::ScreenNav): a `Dyn` region rebuilt later
/// re-captures whatever context was provided last (world context has no
/// scoping).
#[derive(Clone)]
pub struct LinkActivator {
    activate: Rc<dyn Fn(&'static str, String, Box<dyn Any>)>,
    /// Whether a navigator-relative URL names the screen showing now.
    showing: Option<Rc<dyn Fn(&str) -> bool>>,
}

impl LinkActivator {
    /// Wrap the navigator's staged dispatch. `f` receives
    /// `(route name, navigator-relative url, boxed params)` and must be
    /// handler-safe (stage, never mount).
    pub fn new(f: impl Fn(&'static str, String, Box<dyn Any>) + 'static) -> Self {
        Self { activate: Rc::new(f), showing: None }
    }

    /// Tell anchored links which URL is showing: `showing(url)` is `true`
    /// when the navigator-relative `url` (path and query) is the screen on
    /// show. An anchored link to it then only scrolls, instead of
    /// selecting it again (a swap no-op) or pushing a second copy (a
    /// stack). Without it every anchored activation navigates.
    pub fn with_showing(mut self, showing: impl Fn(&str) -> bool + 'static) -> Self {
        self.showing = Some(Rc::new(showing));
        self
    }

    /// Fire an activation for `(name, url, params)`.
    pub fn activate(&self, name: &'static str, url: String, params: Box<dyn Any>) {
        (self.activate)(name, url, params)
    }

    /// [`activate`](Self::activate) for a link with an in-page `anchor`:
    /// navigates carrying the anchor, or, when `url` is the screen already
    /// showing, only scrolls to it (see `handlers::nav_anchor`).
    pub fn activate_anchored(&self, name: &'static str, url: String, params: Box<dyn Any>, anchor: &str) {
        let anchor: Rc<str> = Rc::from(anchor);
        if self.showing.as_ref().is_some_and(|showing| showing(&url)) {
            crate::handlers::nav_anchor::reveal_in_place(anchor);
        } else {
            crate::handlers::nav_anchor::with_anchor(Some(anchor), || self.activate(name, url, params));
        }
    }
}

/// The kind-agnostic routing config. There is no deferred initial
/// mount: the launch URL is seeded before the synchronous mount (see the
/// handler's "URL sync" docs).
pub struct NavConfig {
    pub initial: &'static str,
    pub initial_path: &'static str,
    /// Keyed by route name. Iteration order is NOT meaningful — route
    /// resolution ranks candidates by specificity and falls back to
    /// [`NavScreenEntry::order`], never to map order.
    pub screens: HashMap<&'static str, NavScreenEntry>,
}

impl NavConfig {
    /// Register `entry` under `name`, stamping its registration order.
    /// Re-registering a name replaces the entry but keeps its original
    /// slot, so an override does not move in the tie-break order.
    pub fn insert_screen(&mut self, name: &'static str, mut entry: NavScreenEntry) {
        entry.order = self
            .screens
            .get(name)
            .map(|prev| prev.order)
            .unwrap_or(self.screens.len());
        self.screens.insert(name, entry);
    }
}

// ===========================================================================
// Value types (re-declared here: the vocabulary cannot depend on the
// swap-navigator/stack-navigator SDK crates, which depend on it)
// ===========================================================================

/// When a swap screen's subtree is materialized and whether it survives
/// a switch away. NOTE eager mounting is not implemented —
/// `EagerPersistent` behaves exactly like `LazyPersistent`.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "remote", derive(serde::Serialize, serde::Deserialize))]
pub enum MountPolicy {
    /// Reserved: behaves like `LazyPersistent`.
    EagerPersistent,
    /// Mount on first activation; keep mounted (detached `Realized`)
    /// across switches — the default.
    #[default]
    LazyPersistent,
    /// Mount on first activation; DROP the screen's `Realized` when
    /// switched away — re-mounts fresh on return.
    LazyDisposing,
}

/// What happens to a stack screen when a `push` covers it.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "remote", derive(serde::Serialize, serde::Deserialize))]
pub enum StackRetention {
    /// Resolve at mount: `Rebuild` on `Platform::Web`, `Retain`
    /// everywhere else.
    #[default]
    PlatformDefault,
    /// Covered screens stay alive (retained `Realized`); pop reveals
    /// them with state intact. Native-stack semantics.
    Retain,
    /// Covered screens are disposed on push; pop re-mounts from the
    /// URL. Browser semantics.
    Rebuild,
}

/// Builds a route's `(url, typed_params)` for a bare-name selection
/// (`SwapNav::on_select`). `None` when the route needs path params a
/// bare name can't supply: dispatching placeholder `""`/`()` values
/// would corrupt the path mirror and panic on non-unit-params routes.
pub type SelectArgs = Rc<dyn Fn() -> Option<(String, Box<dyn Any>)>>;

// ===========================================================================
// World-context values (authors splat `navigator_outlet()` for the
// screens)
// ===========================================================================

/// Swap-navigator context, `provide`d into the world context for the
/// duration of the author layout build (and left available to the
/// layout's own reactive regions). Read it with
/// `runtime_world::inject::<SwapNav>()`.
#[derive(Clone)]
pub struct SwapNav {
    /// Currently active route key — highlight the live tab/nav item.
    pub active_route: Signal<&'static str>,
    /// Full resolved path of the active screen. Path only — the query
    /// lives in [`query`](Self::query).
    pub active_path: Signal<String>,
    /// The active screen's query params, republished on every navigation.
    ///
    /// Read this (rather than the build-time `screen_state()` snapshot)
    /// when a screen must react to its state changing WITHOUT remounting —
    /// browser Back onto an entry that differs only in its query, or an
    /// in-place `replace_with_state`.
    pub query: Signal<QueryParams>,
    /// Switch to a sibling screen by route name (`Select`). Handler-safe:
    /// stages a command + tick, the driver effect commits on flush.
    pub on_select: Rc<dyn Fn(&'static str)>,
    /// Whether [`back`](Self::back) has a screen to return to: always
    /// `false` unless the navigator keeps a back history
    /// (`back_history(true)`).
    pub can_go_back: Signal<bool>,
    /// Return to the screen selected before this one (what the platform's
    /// Back does). Nothing happens without a back history or with nothing
    /// in it. Handler-safe like `on_select`.
    pub back: Rc<dyn Fn()>,
}

/// Stack-navigator context (`inject::<StackNav>()`).
///
/// `active_route`, `active_path`, `query` and `depth` describe the front
/// entry and the whole stack. `can_go_back`, `pop` and `screen_chrome`
/// describe the BASE screen: the one the layout's own bar sits over, which
/// is the front screen too unless a presentation has something open above
/// it (see [`Presentation`]). So a bar behind an open modal keeps the
/// list's title and back arrow.
#[derive(Clone)]
pub struct StackNav {
    /// The active (top) screen's route name.
    pub active_route: Signal<&'static str>,
    /// The active screen's full path. Path only — the query lives in
    /// [`query`](Self::query).
    pub active_path: Signal<String>,
    /// The active screen's query params — see [`SwapNav::query`].
    pub query: Signal<QueryParams>,
    /// The full path of the screen in front: the default detail's while it
    /// shows ([`DefaultDetail`]), else [`active_path`](Self::active_path).
    /// A list marks its open row with it.
    pub front_path: Signal<String>,
    /// Stack depth (1 at the root).
    pub depth: Signal<usize>,
    /// Whether the base screen has one below it to go back to. With
    /// nothing presented, that is depth > 1.
    pub can_go_back: Signal<bool>,
    /// Pop the base screen and everything above it (no-op at the root).
    /// With nothing presented the base is the top screen. Does nothing
    /// while a presented screen in front locks Back. Handler-safe.
    pub pop: Rc<dyn Fn()>,
    /// The base screen's chrome payload (its [`Screen`] options),
    /// republished on EVERY navigation. The stack SDK's
    /// `header_state` downcasts it to `StackScreenOptions` and derives
    /// the `StackHeaderState` an author `StackHeader` renders.
    pub screen_chrome: Signal<ScreenChrome>,
    /// Builds the slot the open surfaces mount in (see [`Presentation`]).
    /// Place it once in the layout, where an inline region should sit; it
    /// adds no box of its own, so each presenter's root is a direct child
    /// of the element around it. A layout that places none gets its
    /// surfaces after the layout. Empty on a stack that presents nothing.
    pub presented: Rc<dyn Fn() -> Element>,
}

// ===========================================================================
// NavHandle — the imperative handle (`.on_handle(...)` on the builders)
// ===========================================================================

/// Typed imperative handle to a live navigator, for both kinds (the SDK
/// `SwapHandle`/`StackHandle` wrap it; the command vocabulary
/// distinguishes the kinds; a swap ignores stack verbs and vice versa).
/// Cheap to
/// clone; safe to call from event handlers (dispatch only stages).
#[derive(Clone)]
pub struct NavHandle {
    dispatch: Rc<dyn Fn(NavCommand)>,
    /// How [`show`](NavHandle::show) runs its `Push` on this navigator.
    /// `None`: it has no presentations, so a show is a push.
    show: Option<Rc<dyn Fn(NavCommand)>>,
}

/// Pointer identity on the dispatcher — a `NavHandle` names ONE live
/// navigator, so clones of it are equal and handles onto two different
/// navigators never are.
///
/// `dispatch` is an `Rc<dyn Fn(NavCommand)>`, a closure over the
/// navigator's driver. Closures have no equality, so the address is not
/// merely the best answer available — it is the only one, and it happens
/// to be the right question: "does this handle drive the same navigator?"
/// is exactly what a guarded `set` wants to know when an author swaps
/// which navigator a control targets.
///
/// Needed because `Signal<T>` is bounded on `T: PartialEq` at creation and
/// `get`, not just on the guarded `set`, and stashing the bound handle in
/// state or context is the ordinary way to drive navigation from outside
/// the navigator's subtree. Supplying it HERE (rather than on each SDK
/// wrapper) means `SwapHandle`/`StackHandle` can simply derive.
impl PartialEq for NavHandle {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.dispatch, &other.dispatch)
    }
}

impl Eq for NavHandle {}

impl NavHandle {
    pub(crate) fn new(dispatch: Rc<dyn Fn(NavCommand)>) -> Self {
        NavHandle { dispatch, show: None }
    }

    /// Give the handle its navigator's [`show`](Self::show), which turns a
    /// `Push` into whatever puts that route over the base screen.
    pub(crate) fn with_show(mut self, show: Rc<dyn Fn(NavCommand)>) -> Self {
        self.show = Some(show);
        self
    }

    /// Dispatch a raw command.
    pub fn dispatch(&self, cmd: NavCommand) {
        (self.dispatch)(cmd)
    }

    /// Build the `(path, query)` pair for a navigation. The route pattern
    /// may itself carry a query (`Route::new("search", "/search?sort=new")`
    /// — defaults expressed in the route); the author's state is layered on
    /// top of it, so explicit state wins over a pattern default key-by-key.
    fn route_url<P: RouteParams, S: ScreenState>(
        route: &Route<P>,
        params: &P,
        state: &S,
    ) -> (String, QueryParams) {
        let full = params.to_path(route.path());
        let (path, mut query) = split_query(&full);
        let path = path.to_string();
        for (k, v) in state.to_query().iter() {
            query.set(k, v);
        }
        (path, query)
    }

    /// Switch to `route` (swap navigators). Selecting the already-active
    /// URL is a no-op at the driver.
    pub fn select<P: RouteParams>(&self, route: &Route<P>, params: P) {
        self.select_with_state(route, params, ())
    }

    /// [`select`](Self::select), carrying `state` as the screen's query
    /// params. See [`ScreenState`].
    pub fn select_with_state<P: RouteParams, S: ScreenState>(
        &self,
        route: &Route<P>,
        params: P,
        state: S,
    ) {
        let (url, query) = Self::route_url(route, &params, &state);
        self.dispatch(NavCommand::Select {
            name: route.name(),
            url,
            params: Box::new(params),
            query,
        });
    }

    /// Push `route` onto the stack.
    pub fn push<P: RouteParams>(&self, route: &Route<P>, params: P) {
        self.push_with_state(route, params, ())
    }

    /// [`push`](Self::push), carrying `state` as the screen's query params.
    ///
    /// The screen reads it back with `screen_state::<S>()`, and on a
    /// URL-bearing backend the state lands in the address bar — so a reload
    /// or a shared link reconstructs the same screen. See [`ScreenState`].
    pub fn push_with_state<P: RouteParams, S: ScreenState>(
        &self,
        route: &Route<P>,
        params: P,
        state: S,
    ) {
        let (url, query) = Self::route_url(route, &params, &state);
        self.dispatch(NavCommand::Push {
            name: route.name(),
            url,
            params: Box::new(params),
            query,
        });
    }

    /// Open `route` over the base screen, replacing whatever is presented
    /// there: what a list row does with its detail. With nothing presented
    /// (always so without a [`Presentation`]) it is a [`push`](Self::push).
    /// So opening row 2 while row 1 is open leaves one detail, and Back
    /// closes it.
    ///
    /// It does nothing while the screen it would replace locks Back
    /// ([`ScreenBehavior::back_enabled`]), which guards unsaved work.
    ///
    /// A route link in the list does the same by itself. Use `show` in an
    /// `on_click`.
    pub fn show<P: RouteParams>(&self, route: &Route<P>, params: P) {
        self.show_with_state(route, params, ())
    }

    /// [`show`](Self::show), carrying `state` as the screen's query params.
    pub fn show_with_state<P: RouteParams, S: ScreenState>(
        &self,
        route: &Route<P>,
        params: P,
        state: S,
    ) {
        let (url, query) = Self::route_url(route, &params, &state);
        self.show_command(NavCommand::Push { name: route.name(), url, params: Box::new(params), query });
    }

    /// [`show`](Self::show) for a command already built, as the `Push` it
    /// is with nothing presented. The remote codec runs a bundle's `show`
    /// through it.
    pub(crate) fn show_command(&self, push: NavCommand) {
        match &self.show {
            Some(show) => show(push),
            None => self.dispatch(push),
        }
    }

    /// Pop the top screen (no-op at the root).
    pub fn pop(&self) {
        self.dispatch(NavCommand::Pop);
    }

    /// Replace the top screen with `route`.
    pub fn replace<P: RouteParams>(&self, route: &Route<P>, params: P) {
        self.replace_with_state(route, params, ())
    }

    /// [`replace`](Self::replace), carrying `state` as the screen's query
    /// params.
    ///
    /// This is the verb for "the user changed a filter": it rewrites the
    /// current entry's query in place rather than growing the back stack,
    /// so Back still leaves the screen instead of stepping through every
    /// intermediate filter value.
    pub fn replace_with_state<P: RouteParams, S: ScreenState>(
        &self,
        route: &Route<P>,
        params: P,
        state: S,
    ) {
        let (url, query) = Self::route_url(route, &params, &state);
        self.dispatch(NavCommand::Replace {
            name: route.name(),
            url,
            params: Box::new(params),
            query,
        });
    }

    /// Reset the whole stack to a single `route`.
    pub fn reset<P: RouteParams>(&self, route: &Route<P>, params: P) {
        self.reset_with_state(route, params, ())
    }

    /// [`reset`](Self::reset), carrying `state` as the screen's query
    /// params.
    pub fn reset_with_state<P: RouteParams, S: ScreenState>(
        &self,
        route: &Route<P>,
        params: P,
        state: S,
    ) {
        let (url, query) = Self::route_url(route, &params, &state);
        self.dispatch(NavCommand::Reset {
            name: route.name(),
            url,
            params: Box::new(params),
            query,
        });
    }
}

/// A navigation command's params, to be rebuilt from its url by the
/// navigator that receives it — with the screen's own `from_segments`,
/// exactly as a deep link is. What a REMOTE component's commands carry: its
/// typed params are values of the bundle's build of the type, which the
/// app's navigator can't downcast, while the url (`RouteParams::to_path`)
/// says the same thing in a form both sides read.
pub struct ParamsFromUrl;

/// A typed navigator handle (`NavHandle` itself, or an SDK wrapper like
/// `StackHandle`): what lets one cross to and from a remote component.
pub trait NavHandleType: Clone + 'static {
    fn nav_handle(&self) -> &NavHandle;
    fn from_nav_handle(handle: NavHandle) -> Self;
}

impl NavHandleType for NavHandle {
    fn nav_handle(&self) -> &NavHandle {
        self
    }
    fn from_nav_handle(handle: NavHandle) -> Self {
        handle
    }
}

impl NavHandle {
    /// The dispatcher's address — this navigator's identity (see the
    /// `PartialEq` impl). How a remote component recognises a handle it
    /// received from the app.
    // Only the bundle side calls it (`remote::handles`).
    #[cfg_attr(not(any(idealyst_stream_guest, feature = "remote-loopback")), allow(dead_code))]
    pub(crate) fn identity(&self) -> *const () {
        Rc::as_ptr(&self.dispatch) as *const ()
    }
}

// ===========================================================================
// Prim payloads
// ===========================================================================

/// The `swap_navigator` primitive — a flat set of co-equal screens
/// switched via `Select`, chrome as author layout around the outlet.
pub struct SwapNavigatorPrim {
    pub config: NavConfig,
    /// The author layout closure (`None` ⇒ a bare outlet fills the
    /// navigator). Reads [`SwapNav`] via `inject`; splats
    /// `navigator_outlet()` exactly once.
    pub layout: Option<Rc<dyn Fn() -> Element>>,
    pub mount_policy: MountPolicy,
    /// Per-route bare-name select recipes (see [`SelectArgs`]).
    pub select_args: HashMap<&'static str, SelectArgs>,
    pub style: Option<StyleProp>,
    pub a11y: AccessibilityProps,
    pub on_handle: Option<Box<dyn FnOnce(NavHandle)>>,
    /// Presentation label for introspection (`NavSnapshot::type_name`).
    /// `None` ⇒ the builder name (`"swap_navigator"`). The SDK sets its
    /// presentation type name.
    pub nav_label: Option<&'static str>,
    /// Keep a back history: the platform's Back returns to the screen
    /// selected before (see `handlers::swap_history`). Off: Back leaves
    /// the navigator alone, as tabs want.
    pub back_history: bool,
    /// Move the scroll surface around the outlet when the screen changes
    /// (default on): a new screen starts at its top, and going back (or
    /// returning to a kept screen) restores the offset it was left at. Off
    /// for a navigator whose screens manage their own scroll position.
    pub scroll_restoration: bool,
}

/// The `stack_navigator` primitive — push/pop over a back-stack, chrome
/// as author layout around the outlet.
pub struct StackNavigatorPrim {
    pub config: NavConfig,
    /// The author layout closure (reads [`StackNav`] via `inject`).
    pub layout: Option<Rc<dyn Fn() -> Element>>,
    pub retention: StackRetention,
    /// Reads a [`ScreenBehavior`] out of a screen's SDK-defined options
    /// (the stack SDK downcasts its `StackScreenOptions`). `None`: every
    /// screen gets the default behavior.
    pub screen_behavior: Option<Rc<dyn Fn(&dyn Any) -> ScreenBehavior>>,
    /// How each route is drawn, by route name; a route without an entry is
    /// pushed. See [`Presentation`].
    pub presentations: HashMap<&'static str, Presentation>,
    /// The detail shown beside the list while nothing else is open there.
    pub default_detail: Option<DefaultDetail>,
    /// Reads the header (title, buttons) out of a screen's SDK-defined
    /// options, for [`Presented::header`]. `None`: every header is empty.
    pub screen_header: Option<Rc<dyn Fn(&dyn Any) -> StackHeaderState>>,
    pub style: Option<StyleProp>,
    pub a11y: AccessibilityProps,
    pub on_handle: Option<Box<dyn FnOnce(NavHandle)>>,
    /// Presentation label for introspection — see
    /// [`SwapNavigatorPrim::nav_label`].
    pub nav_label: Option<&'static str>,
    /// See [`SwapNavigatorPrim::scroll_restoration`].
    pub scroll_restoration: bool,
}

// ===========================================================================
// Presentation — how a stack route is drawn
// ===========================================================================

/// How a stack route is drawn, by the window's width: pushed, or over the
/// screen beneath in a surface the author draws ([`Presenter`]).
///
/// The stack is the same list of entries at every width. Only the place a
/// screen is drawn changes, so Back, the URL and the screen's state don't
/// depend on the form, and crossing the threshold moves the live screen
/// instead of rebuilding it.
///
/// ```ignore
/// Presentation::push()                    // the default
/// Presentation::over(presenter)           // at every width
/// Presentation::adaptive(presenter)       // wide: presenter; compact: push
///     .compact(sheet)                     // compact: another presenter
///     .wide_from(Breakpoint::Md)          // default Lg
/// ```
///
/// "Wide" is a window at or above the threshold in the app's breakpoint
/// table. The platform has no say. The stack's root is drawn as a pushed
/// screen whatever its route says.
///
/// # Its address
///
/// A screen above the root whose route has a presenter at some width is
/// written in the address's fragment, so the page it is open over stays in
/// front: `/chat#settings/profile`. The form is the same at every width,
/// pushed or in a surface. Its own path (`/settings/profile`) still opens
/// it, over its parent, and the address is rewritten. [`in_fragment`] turns
/// this off for a route.
///
/// [`in_fragment`]: Self::in_fragment
#[derive(Clone)]
pub struct Presentation {
    wide: Option<Presenter>,
    compact: Option<Presenter>,
    from: Breakpoint,
    /// `None`: not set, so in the fragment where it can be.
    in_fragment: Option<bool>,
}

impl Default for Presentation {
    fn default() -> Self {
        Self::push()
    }
}

impl Presentation {
    /// Pushed at every width.
    pub fn push() -> Self {
        Self { wide: None, compact: None, from: Breakpoint::Lg, in_fragment: None }
    }

    /// Drawn by `presenter` at every width.
    pub fn over(presenter: Presenter) -> Self {
        Self { wide: Some(presenter.clone()), compact: Some(presenter), from: Breakpoint::Lg, in_fragment: None }
    }

    /// Drawn by `presenter` on a wide window and pushed on a compact one.
    pub fn adaptive(presenter: Presenter) -> Self {
        Self { wide: Some(presenter), compact: None, from: Breakpoint::Lg, in_fragment: None }
    }

    /// Drawn by `presenter` on a compact window (a sheet, say).
    pub fn compact(mut self, presenter: Presenter) -> Self {
        self.compact = Some(presenter);
        self
    }

    /// The narrowest breakpoint that counts as wide (default
    /// [`Breakpoint::Lg`]).
    pub fn wide_from(mut self, from: Breakpoint) -> Self {
        self.from = from;
        self
    }

    /// Whether the screen's address goes in the fragment, over the page it
    /// is open on (default `true`). `false` writes its own path in the
    /// page's place, so a server renders it and a link preview sees it:
    /// `/projects/42` rather than `/projects#projects/42`.
    ///
    /// No effect on [`push`](Self::push). A route whose full path begins
    /// with a parameter (`/:slug`) is always written as its path, since in
    /// the fragment it would match any anchor; `in_fragment(true)` on one
    /// panics in debug builds.
    pub fn in_fragment(mut self, on: bool) -> Self {
        self.in_fragment = Some(on);
        self
    }

    /// What [`in_fragment`](Self::in_fragment) was set to.
    pub(crate) fn fragment_setting(&self) -> Option<bool> {
        self.in_fragment
    }

    /// Whether this presents at any width.
    pub(crate) fn presents(&self) -> bool {
        self.wide.is_some() || self.compact.is_some()
    }

    /// The presenter at `breakpoint`, or `None` for a push. No breakpoint
    /// yet (a server render, a browser before its first frame) is a push
    /// too: those draw the detail as a page of its own.
    pub(crate) fn presenter_at(&self, breakpoint: Option<Breakpoint>) -> Option<&Presenter> {
        match breakpoint? {
            bp if bp.is_at_least(self.from) => self.wide.as_ref(),
            _ => self.compact.as_ref(),
        }
    }
}

/// The detail a stack shows beside its list from the start, such as the
/// first settings category
/// ([`default_detail`](crate::builders::StackNavigatorBuilder::default_detail)).
///
/// It shows exactly while its list is the top entry and its route has a
/// non-modal presenter at the window's width. The list is the screen a
/// link to the default would put beneath it: the registered route matching
/// the longest proper prefix of its path, else the initial screen. So the
/// default opens with the list, when the window widens, and when the detail
/// over it closes, with no width check in the app.
///
/// It is **not an entry** of the stack. Showing or hiding it changes
/// neither the stack, its depth nor the browser history. The URL stays the
/// list's too, unless the default is written in the address
/// ([`in_fragment`](Self::in_fragment)), which is then changed in place.
/// While it
/// shows it is the front screen (keys, nested navigators, the back lock),
/// and it has nothing to pop: Escape and Back go to whatever is outside the
/// stack. Its screen stays mounted while the window is narrow, so text in
/// it survives, and a push of its own path takes that same screen.
///
/// `push_when_narrowed`, `back_leaves` and `fold_own_link` are independent
/// and off unless set.
///
/// ```ignore
/// .present(CATEGORY, Presentation::adaptive(present::inline(Edge::Trailing)))
/// .default_detail(DefaultDetail::new(CATEGORY, CategoryId::GENERAL))
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DefaultDetail {
    pub(crate) route: &'static str,
    /// Relative to the stack, from the route's pattern and the params.
    pub(crate) url: String,
    pub(crate) push_when_narrowed: bool,
    pub(crate) back_leaves: bool,
    pub(crate) fold_own_link: bool,
    /// `None`: as the list is.
    pub(crate) in_fragment: Option<bool>,
}

impl DefaultDetail {
    /// `route` with `params`, shown by default. The screen is built from
    /// the path, as a link to it would build it.
    pub fn new<P: RouteParams>(route: Route<P>, params: P) -> Self {
        Self {
            route: route.name(),
            url: params.to_path(route.path()),
            push_when_narrowed: false,
            back_leaves: false,
            fold_own_link: false,
            in_fragment: None,
        }
    }

    /// Whether the address names the default while it shows. Unset, it
    /// follows the list: on when the list's screen is itself in the fragment
    /// (`/chat#settings/profile`), off when the list is a page, whose
    /// address it then keeps. `true` over a page writes
    /// `/projects#projects/1`; a route that can't be in the fragment (see
    /// [`Presentation::in_fragment`]) keeps the list's address.
    ///
    /// Where it is on, the default's address is that of an entry for its
    /// path, so on a wide window such an entry over the list becomes the
    /// default whatever [`fold_own_link`](Self::fold_own_link) says.
    pub fn in_fragment(mut self, on: bool) -> Self {
        self.in_fragment = Some(on);
        self
    }

    /// Narrowing the window with the default showing makes it an ordinary
    /// pushed entry, with a history entry at its path, so Back goes to the
    /// list. Off, narrowing shows the bare list and keeps the default's
    /// screen mounted out of sight.
    pub fn push_when_narrowed(mut self, on: bool) -> Self {
        self.push_when_narrowed = on;
        self
    }

    /// A detail opened over the default takes the list's place in the
    /// browser history: on a wide window Back and Escape on it go where they
    /// go from the default, to whatever is outside the stack. Where the list
    /// isn't the stack's first screen, Back goes to the one under it. After
    /// narrowing, the bar's arrow and the native Back still go to the list.
    /// Off, they return to the default first.
    pub fn back_leaves(mut self, on: bool) -> Self {
        self.back_leaves = on;
        self
    }

    /// On a wide window, an entry for the default's own path directly over
    /// the list (a link, a reload, a push, a widening) becomes the default,
    /// and the URL goes back to the list's. Off, it is an entry like any
    /// other, and the first Back only changes the URL.
    pub fn fold_own_link(mut self, on: bool) -> Self {
        self.fold_own_link = on;
        self
    }
}

/// An author's function that draws a surface around a presented screen: a
/// modal, a drawer, a region beside the list. It places
/// [`Presented::outlet`] where the screen goes, as `.layout(..)` places the
/// navigator's outlet.
///
/// Cheap to clone, and equal by identity: consecutive entries whose routes
/// share one presenter share one surface, which shows the last of them. So
/// build a presenter once and clone it into the routes that should stack
/// in the same surface.
#[derive(Clone)]
pub struct Presenter(Rc<PresenterInner>);

struct PresenterInner {
    build: Rc<dyn Fn(Presented) -> Element>,
    modal: bool,
    exit_ms: u32,
}

impl PartialEq for Presenter {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for Presenter {}

impl Presenter {
    /// A presenter drawing its surface with `build`, modal and without an
    /// exit animation.
    pub fn new(build: impl Fn(Presented) -> Element + 'static) -> Self {
        Self(Rc::new(PresenterInner { build: Rc::new(build), modal: true, exit_ms: 0 }))
    }

    /// Whether the surface blocks the screen beneath (default `true`). It
    /// decides one thing here: `on_key` handlers of the screen beneath run
    /// only under surfaces that aren't modal. Trapping focus and catching
    /// presses are the presenter's own work.
    ///
    /// The result is a new presenter, not equal to `self`.
    pub fn modal(self, modal: bool) -> Self {
        Self(Rc::new(PresenterInner { build: self.0.build.clone(), modal, exit_ms: self.0.exit_ms }))
    }

    /// How long the exit animation takes (default 0). A dismissed surface
    /// stays mounted that long, with [`Presented::open`] `false`.
    ///
    /// The result is a new presenter, not equal to `self`.
    pub fn exit_ms(self, exit_ms: u32) -> Self {
        Self(Rc::new(PresenterInner { build: self.0.build.clone(), modal: self.0.modal, exit_ms }))
    }

    pub(crate) fn build(&self, presented: Presented) -> Element {
        (self.0.build)(presented)
    }

    pub(crate) fn is_modal(&self) -> bool {
        self.0.modal
    }

    pub(crate) fn exit_duration_ms(&self) -> u32 {
        self.0.exit_ms
    }
}

/// An open surface, as its presenter sees it. A [`Presenter`] receives one,
/// and `inject::<Presented>()` finds it anywhere inside the surface the
/// presenter draws.
///
/// The SCREEN of a presented route injects one too, for a screen that
/// draws its own close button. That one belongs to the screen and lives as
/// long as it does: `depth`, `can_dismiss`, `header`, `dismiss` and `back`
/// follow whichever surface the screen is in, also after a breakpoint
/// crossing moves it. `open` is `false` while the screen is drawn as a push
/// (or its surface is closing), so show the button while `open` is `true`;
/// `dismiss` and `back` both pop a pushed screen. Only a presenter places
/// the outlet: a screen's `outlet()` is empty.
#[derive(Clone)]
pub struct Presented {
    /// `true` while the surface is open. It turns `false` when the last
    /// entry is popped and stays so until the surface unmounts, after the
    /// presenter's [`exit_ms`](Presenter::exit_ms).
    pub open: ReadSignal<bool>,
    /// Close the surface: pop every entry in it. Escape, a close button
    /// and a press outside call this. Does nothing while the front screen
    /// locks Back. Handler-safe.
    pub dismiss: Rc<dyn Fn()>,
    /// Pop one entry: a back arrow, Android's Back. The last one closes the
    /// surface. Does nothing while the front screen locks Back.
    /// Handler-safe.
    pub back: Rc<dyn Fn()>,
    /// `false` while the front screen locks Back.
    pub can_dismiss: ReadSignal<bool>,
    /// How many entries the surface holds. Show a back arrow above 1.
    pub depth: ReadSignal<usize>,
    /// `true` while closing the surface would only bring the default detail
    /// back, or while it shows the default ([`DefaultDetail`]); also while
    /// Back from it leaves the stack (`back_leaves`). Draw no close button
    /// then.
    pub keeps_open: ReadSignal<bool>,
    /// Whether the surface should play its enter animation: `true` when a
    /// navigation opened it. `false` when it opened with the window (a
    /// link, a reload), when a breakpoint crossing drew an open screen in
    /// it, and when a pop brought it back. It then mounts at rest.
    pub enter: bool,
    outlet: Rc<dyn Fn() -> Element>,
    header: Rc<dyn Fn() -> StackHeaderState>,
    #[cfg_attr(not(feature = "remote"), allow(dead_code))]
    chrome: Rc<dyn Fn() -> ScreenChrome>,
}

impl Presented {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        open: ReadSignal<bool>,
        can_dismiss: ReadSignal<bool>,
        depth: ReadSignal<usize>,
        keeps_open: ReadSignal<bool>,
        enter: bool,
        dismiss: Rc<dyn Fn()>,
        back: Rc<dyn Fn()>,
        outlet: Rc<dyn Fn() -> Element>,
        header: Rc<dyn Fn() -> StackHeaderState>,
        chrome: Rc<dyn Fn() -> ScreenChrome>,
    ) -> Self {
        Self { open, dismiss, back, can_dismiss, depth, keeps_open, enter, outlet, header, chrome }
    }

    /// The chrome `header` reads, for the remote codec: a bundle's screen
    /// options are read in the bundle. Tracked.
    #[cfg_attr(not(feature = "remote"), allow(dead_code))]
    pub(crate) fn chrome(&self) -> ScreenChrome {
        (self.chrome)()
    }

    /// Where the screen goes. Place exactly one: two at once panic in debug
    /// builds. It may be called again once the last one unmounted, so a
    /// presenter may rebuild its content.
    ///
    /// It fills its parent, which must have a height of its own. When the
    /// navigator's screens grow with their content (its outlet sits in a
    /// page scroller), the outlet scrolls vertically by itself.
    pub fn outlet(&self) -> Element {
        (self.outlet)()
    }

    /// The title and buttons of the screen the surface shows. Tracked: read
    /// it in a reactive region to follow the entries.
    pub fn header(&self) -> StackHeaderState {
        (self.header)()
    }
}

/// What a stack screen asks of the platform while it is on top. The
/// stack handler reads it from the top screen's options on every
/// navigation (push, pop, a user swipe-back) and applies it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScreenBehavior {
    /// The platform back affordance — iOS's swipe-back, Android's system
    /// Back — may pop this screen. `false` keeps it on top until the app
    /// pops it; an imperative `pop` still works. Web and desktop have no
    /// back affordance the app can lock, so it changes nothing there.
    pub back_enabled: bool,
    /// Full-screen (system bars hidden) while this screen is on top, on
    /// iOS and Android. Entering or leaving a full-screen screen calls
    /// `set_fullscreen`; other screens leave the app's own setting alone.
    pub fullscreen: bool,
}

impl Default for ScreenBehavior {
    fn default() -> Self {
        Self { back_enabled: true, fullscreen: false }
    }
}

/// The `navigator_outlet` primitive — the single hole an author layout
/// splats to mark where the active screen renders. Style-less outlets
/// get the fill default (`outlet_fill_rules`); an author style replaces
/// it entirely.
pub struct NavigatorOutletPrim {
    pub style: Option<StyleProp>,
    pub a11y: AccessibilityProps,
    /// Set by the stack handler on the outlet of a surface
    /// ([`Presented::outlet`]), to lead it back there. `None`: the outlet of
    /// the navigator whose layout it is in.
    pub(crate) surface: Option<Rc<dyn Any>>,
}
