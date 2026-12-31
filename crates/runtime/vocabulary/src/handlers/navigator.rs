//! Navigator handlers: `swap_navigator`, `stack_navigator`, and the
//! `navigator_outlet`, all backend-neutral.
//!
//! # Architecture
//!
//! Each navigator is one ordinary registry handler. Handlers hold
//! `Rc<RefCell<H>>` and borrow per call, so the author layout builds
//! **synchronously inside the mount handler** — no deferral is needed to
//! escape a backend borrow. The mount ORDER is root → author style →
//! chrome/outlet → initial screen → seat; `crates/dev/scene-parity`'s
//! goldens pin it.
//!
//! The screen builds after the layout so it can build in the outlet's
//! context frame (`OUTLET_FRAME`): every screen, the first and each one
//! the driver mounts later, sees what the layout `provide`s around the
//! outlet, plus the navigator's own `SwapNav`/`StackNav`, as if it were
//! built in place. A root navigator hides the launch path while the
//! layout builds, so a navigator in the chrome keeps its configured
//! initial; the screens' navigators read the path afterwards.
//!
//! # Dispatch runs on the world's flush (handler-safety invariant)
//!
//! Event handlers run OUTSIDE `World::enter`, and realizing a screen
//! creates effects (which needs the ambient world). So `on_select` /
//! `pop` / `NavHandle::dispatch` never mount anything directly: they
//! push the command into a plain queue and bump a tick signal — both
//! handle-routed, safe anywhere — and a **driver effect** (created at
//! mount, owned by the navigator's `Realized`) drains the queue inside
//! the flush, where realize/effect creation is legal. This also gives
//! "one navigation = one logical update" for free (the staged-commit
//! model): the route-mirror writes and the structural swap commit in the
//! same flush.
//!
//! # Screen lifecycle = `Realized` retention
//!
//! A mounted screen is `(root node, Realized)`. Persistent policies keep
//! the pair in the navigator's cache while the node is DETACHED from the
//! tree (`clear_children` on the outlet removes it); returning re-inserts
//! the SAME node — the route builder does not re-run, row state survives.
//! Dropping the `Realized` (LazyDisposing evict, stack pop/replace/reset,
//! navigator teardown) is the entire screen teardown: effects die,
//! cleanups fire. Detached retained screens hold no layout/tree
//! membership: a cached screen isn't reachable from any live root, so an
//! apply-frames pass can't re-frame it (a macOS bug when cached screens
//! stayed attached).
//!
//! "Cleanups fire" covers the author's too, and that is a guarantee the
//! kernel provides rather than something this module arranges. A screen
//! is realized from two different places — the initial one inline in the
//! mount handler, every later one from the driver effect — and neither
//! context may become the screen's cleanup anchor. `component_scope` and
//! the mount walk run `runtime_world::unanchored`, so an author's
//! `on_scope_drop` / scoped timer / resource in a screen body belongs to
//! the screen's own `Owned` in both. Otherwise the seated screen would
//! anchor to whatever effect mounted the navigator (a `when` gate's
//! driver, which never re-runs ⇒ its registrations leaked for the
//! navigator's whole life) and a selected screen anchored to the driver
//! effect (⇒ fired on the NEXT navigation, retracting a retained
//! screen's registration while it was still mounted). Regressions:
//! `regression_swap_seated_screen_under_a_reactive_region_fires_its_teardown`,
//! `regression_swap_cached_screen_keeps_its_claim_across_navigation`,
//! `regression_stack_screen_claims_track_the_stack_not_the_driver`.
//!
//! # URL sync
//!
//! Platform-URL synchronization is a SEAM here, not an implementation:
//! a URL-bearing host installs a [`url_sync::UrlSyncService`] and both
//! navigators register with it at mount, hook every dispatch
//! (`before_command`, history writes while the outlet still shows the
//! outgoing screen) and every driver commit (`after_commit`, history
//! bookkeeping). The web implementation lives in backend-web's
//! `newcore_url_sync` (installed by `newcore::start`); hosts without
//! URLs install nothing and the hooks vanish. Cold-start deep links
//! need no seam: the handlers already `peek_initial_path()`, which the
//! web boot seeds from `location.pathname` before the synchronous mount,
//! so no deferred initial mount is needed.
//!
//! A navigator that mounts LATER does need the seam, and takes it
//! through [`url_sync::UrlSyncService::current_url`]: the launch slot is
//! one-shot (the root clears it once its subtree is up), so a rebuilt
//! subtree would otherwise have no way to ask what the address bar says
//! at the moment IT mounts. See [`resolve_initial`] for the two sources
//! and the boundary between them.
//!
//! # Inbound links (deep links / universal links)
//!
//! The launch link rides the launch slot like any cold URL. A link that
//! arrives while the app runs goes through [`inbound::open_path`], which
//! [`register_navigator`] installs as `runtime_shared::inbound_link`'s
//! router: every live navigator registers its resolver, active path and
//! dispatch, and the router moves the ones whose slice of the path
//! changed. See [`inbound`] and `docs/deep-links.md`.
//!
//! # Robot registry, screen chrome, links, native stacks
//!
//! - Robot builds register each navigator into `crate::robot`'s nav
//!   registry (element-registry entry + snapshot closure over the mirror
//!   signals / back-stack; dispatch marks "current", teardown
//!   deregisters), served by `list_navigators` / `get_navigator_state`.
//!   `type_name` is the builder's `.nav_label(...)` (the SDK sets its
//!   presentation type name), falling back to the vocabulary builder
//!   name (`"swap_navigator"`/`"stack_navigator"`) for bare mounts.
//! - Stack per-screen header options: the screen contract is
//!   [`crate::prims::Screen`] (`Element` + opaque options;
//!   `Into<Screen>` keeps bare-`Element` builders working). The stack
//!   publishes the ACTIVE screen's options into
//!   [`StackNav::screen_chrome`] as a rev-stamped [`ScreenChrome`] on
//!   every navigation (republished even when equal), and the stack SDK's
//!   `header_state` downcasts to `StackScreenOptions` → `StackHeaderState`.
//! - `link(route = …)`: both navigators `provide` a [`LinkActivator`]
//!   (swap = `Select`, stack = `Push`) around every screen build AND the
//!   author-layout build; the vocabulary link handler captures it at
//!   mount (`prims::RouteLink`). Same `Dyn`-rebuild recapture limitation
//!   as `ScreenNav` (world context has no scoping).
//! - Native stacks (UIKit push animations, swipe-back, system Back): see
//!   [`native_push`].
//! - Presented routes (`StackNavigatorPrim::presentations`): a stack that
//!   draws some screens in surfaces over the one beneath. See `present`.
//!
//! # Scroll
//!
//! Each navigator moves the scroll surface around its outlet itself, the
//! same on every backend (`nav_scroll` says how it finds the surface). A
//! new screen starts at the top. Going back to a history entry, or forward
//! to one, gives it the offset that ENTRY was left at, so two entries for
//! the same URL each come back to their own place:
//!
//! - a stack keeps the offset on each `StackEntry` (a pop restores it),
//!   and keeps each popped screen's offset ahead (`StackShared::ahead`), so
//!   a platform walk forward (browser Forward, which URL sync replays as a
//!   `Push`) lands where that screen was popped;
//! - a swap keeps a [`SwapHistory`] whether or not Back may walk it
//!   (`back_history`), and each entry carries its offset; the navigator
//!   going back, and a platform walk either way, land on an entry and get
//!   its offset. Without an offset of its own (an entry never recorded) a
//!   return falls back to the last offset its URL was left at;
//! - a kept swap screen the APP selects again is a new entry, and comes
//!   back at the offset its URL was left at: a tab returns where it was.
//!
//! The platform says which way it walked (`UrlSyncService::history_walk`);
//! when it can't, the newest entry behind with the URL wins, then the
//! nearest one ahead. Forward exists only where the platform has it (web);
//! a native navigator's own history has no forward step.
//!
//! A restore is written again after the next layout pass
//! (`LifecycleOps::after_next_layout_pass`), when the scroller has the new
//! screen's content size. Content shorter than when it was left stops the
//! restore at the end of the content: every backend's
//! `ScrollOps::set_node_scroll` clamps to the scrollable range. A stack
//! with a native presenter leaves scroll alone (each screen has its own
//! view), as does a navigator built with `scroll_restoration(false)`.
//!
//! A scroller INSIDE a kept screen is the backend's: the screen's node is
//! detached and re-inserted, and every backend keeps a detached scroll
//! view's offset (native views do by themselves; backend-web records it
//! before the detach, since a browser drops it, see its `scroll_keep`).

use std::any::Any;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;

use runtime_shared::primitives::navigator::{
    consumed_prefix, current_nav_base, join_path, match_pattern, match_prefix,
    navigator_fill_rules, outlet_fill_rules, outlet_scroll_content_rules, peek_initial_path, record_route_paths,
    screen_flow_fill_rules, screen_scroll_content_rules, set_initial_path, split_query, with_query, NavBaseGuard, NavCommand,
    QueryParams,
    ScreenRouteGuard, ScreenStateGuard,
};
use runtime_shared::{Breakpoint, StyleRules};
use runtime_scene::{component_scope, realize, Element, MountCx, Realized, Registry};
use runtime_world::{collect_owned, effect, provide, signal, Owned, Signal};

use crate::caps::{IntrospectionOps, LifecycleOps, PortalOps, ScrollOps, ViewOps};
use super::nav_scroll::{self, NavScroll, ScrollSurface, ScrollTarget};
use super::swap_history::{SwapHistory, SwapStep, SwapVisit};
use crate::prims::{
    LinkActivator, MountPolicy, NavConfig, NavHandle, NavScreenEntry, NavigatorOutletPrim,
    PrimCell, ScreenChrome, StackNav, StackNavigatorPrim, StackRetention, SwapNav,
    SwapNavigatorPrim,
};
use crate::style_attach::{attach_style, StyleProp, StyleServices};

mod present;

use present::{Presenting, ScreenSeat};

/// The capability bundle both navigator handlers need: view creation for
/// the root, the style service for fill rules + author styles, the
/// lifecycle hook for the post-navigation layout pass, and (robot
/// builds) the introspection surface the element-registry registration
/// closes over — bounded unconditionally like every other handler
/// (`mount_view`), since `IntrospectionOps` is data-only defaults.
/// `PortalOps` is here for its focus methods: a stack gives focus back when
/// a presented screen closes. Structural ops come from the `Host`
/// supertrait.
pub trait NavCaps: ViewOps + ScrollOps + StyleServices + LifecycleOps + IntrospectionOps + PortalOps {}
impl<T: ViewOps + ScrollOps + StyleServices + LifecycleOps + IntrospectionOps + PortalOps> NavCaps for T {}

/// Carry the screen's navigator context (base, screen state, route,
/// ambient navigator) into every later realization of a reactive region
/// created inside it (`runtime_scene::install_region_context`).
///
/// `mount_screen` pushes those guards only for the synchronous screen
/// build. A region's branch swap or new keyed row realizes later, from
/// its driver effect, when the stacks are empty — so a navigator inside
/// `if loaded { … }` that appears after the data lands read an EMPTY
/// base, took itself for the root, and resolved the whole URL against
/// its own routes (its active path reported `/`, and a deep link could
/// never reach it). `lazy` captures the same context directly for the
/// same reason. Once per thread: providers accumulate.
fn install_nav_region_context() {
    runtime_tls::thread_local! {
        static INSTALLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }
    if INSTALLED.with(|c| c.replace(true)) {
        return;
    }
    // The scroll surface around a region rides along the same way, so a
    // navigator a region mounts later still finds the scroller around it.
    nav_scroll::install_region_capture();
    runtime_scene::install_region_context(|| {
        let captured = runtime_shared::primitives::navigator::capture_ambient_nav_context();
        Rc::new(move |f: &mut dyn FnMut()| {
            let _restore = captured.enter();
            f();
        })
    });
}

/// Install the three navigator handlers on `registry`. Called by
/// [`register_builtins`](crate::handlers::register_builtins).
pub fn register_navigator<H: NavCaps + 'static>(registry: &mut Registry<H>) {
    // Inbound links (OS deep links / universal links) route through the
    // live navigators — installed with the handlers so a host whose app
    // has navigators routes warm links the way the launch slot routes
    // the cold one.
    runtime_shared::inbound_link::install_router(Rc::new(inbound::open_path));
    install_nav_region_context();
    registry.register::<PrimCell<SwapNavigatorPrim>, _>(|cx, p, children| {
        mount_swap_navigator(cx, p.take(), children)
    });
    registry.register::<PrimCell<StackNavigatorPrim>, _>(|cx, p, children| {
        mount_stack_navigator(cx, p.take(), children)
    });
    registry.register::<PrimCell<NavigatorOutletPrim>, _>(|cx, p, children| {
        mount_navigator_outlet(cx, p.take(), children)
    });
}

// ===========================================================================
// Where a navigator sits, for its address
// ===========================================================================

/// Where a navigator sits, for the address its screens are written in
/// ([`super::nav_address`]). Every screen provides its own to the navigators
/// inside it.
#[derive(Clone, Default)]
struct NavPlace {
    /// This navigator's id and the enclosing ones', outermost first.
    tree: Rc<Vec<u64>>,
    /// Inside an adaptive screen: everything here is in the fragment.
    inside: bool,
    /// An enclosing navigator opened the address's fragment, so the ones
    /// beneath it read the page.
    taken: bool,
    /// The full paths here begin with a route parameter.
    param_rooted: bool,
    /// The window's breakpoint is in use around here, so a stack mounting
    /// now needn't wait for a first frame.
    width_known: bool,
}

impl NavPlace {
    /// The place of the navigator mounting now.
    fn enter() -> Self {
        runtime_tls::thread_local! {
            static NEXT: std::cell::Cell<u64> = const { std::cell::Cell::new(1) };
        }
        let id = NEXT.with(|n| {
            let id = n.get();
            n.set(id + 1);
            id
        });
        let mut place = runtime_world::inject::<NavPlace>().unwrap_or_default();
        let mut tree = (*place.tree).clone();
        tree.push(id);
        place.tree = Rc::new(tree);
        place
    }

    /// Whether `pattern`, a screen of a navigator at `base`, makes a full
    /// path that begins with a parameter.
    fn begins_with_param(&self, base: &str, pattern: &str) -> bool {
        // A navigator in the root's index screen has the base `/`.
        self.param_rooted || (base.trim_matches('/').is_empty() && pattern.trim_start_matches('/').starts_with([':', '*']))
    }
}

// ===========================================================================
// Outlet capture
// ===========================================================================

runtime_tls::thread_local! {
    /// Innermost-last stack of outlet-capture cells. Each navigator
    /// pushes a typed cell around its author-layout build; the outlet
    /// handler writes its node into the TOP cell. A stack (not one
    /// slot) so a nested navigator building its own layout inside a
    /// parent's layout captures into its own cell, never the parent's.
    static OUTLET_CAPTURE: RefCell<Vec<Box<dyn Any>>> = const { RefCell::new(Vec::new()) };
    /// Beside [`OUTLET_CAPTURE`], one slot per frame: where the outlet sits
    /// in the robot's element tree, so the navigator registers its screens
    /// there (under the scroller the layout wraps the outlet in), not under
    /// itself.
    #[cfg(feature = "robot")]
    static OUTLET_ROBOT: RefCell<Vec<Rc<RefCell<Option<crate::robot::CapturedParent>>>>> =
        const { RefCell::new(Vec::new()) };
    /// Beside [`OUTLET_CAPTURE`], one slot per frame: the scroll surface
    /// the outlet sat in (`nav_scroll`), so the navigator scrolls it, and
    /// whether the outlet took the scroll-content default.
    static OUTLET_SCROLL: RefCell<Vec<Rc<RefCell<OutletScroll>>>> =
        const { RefCell::new(Vec::new()) };
    /// Beside [`OUTLET_CAPTURE`], one slot per frame: the context frame
    /// in force where the outlet was realized — the layout's own scope,
    /// with everything it `provide`s. The navigator builds its screens
    /// in that frame so a screen can `inject` what its layout provides.
    static OUTLET_FRAME: RefCell<Vec<Rc<RefCell<Option<runtime_world::ContextFrame>>>>> =
        const { RefCell::new(Vec::new()) };
}

/// What the outlet recorded about its scroll context ([`OUTLET_SCROLL`]).
#[derive(Default)]
struct OutletScroll {
    around: Option<ScrollTarget>,
    /// The outlet sits in scroll content and carries no author style, so
    /// it took the scroll-content default and its screens are scroll
    /// content too.
    content: bool,
}

struct OutletCaptureGuard<N: Clone + 'static> {
    cell: Rc<RefCell<Option<N>>>,
    scroll: Rc<RefCell<OutletScroll>>,
    frame: Rc<RefCell<Option<runtime_world::ContextFrame>>>,
    #[cfg(feature = "robot")]
    robot: Rc<RefCell<Option<crate::robot::CapturedParent>>>,
}

impl<N: Clone + 'static> OutletCaptureGuard<N> {
    fn push() -> Self {
        let cell: Rc<RefCell<Option<N>>> = Rc::new(RefCell::new(None));
        OUTLET_CAPTURE.with(|s| s.borrow_mut().push(Box::new(cell.clone())));
        let scroll: Rc<RefCell<OutletScroll>> = Rc::default();
        OUTLET_SCROLL.with(|s| s.borrow_mut().push(scroll.clone()));
        let frame: Rc<RefCell<Option<runtime_world::ContextFrame>>> = Rc::new(RefCell::new(None));
        OUTLET_FRAME.with(|s| s.borrow_mut().push(frame.clone()));
        #[cfg(feature = "robot")]
        let robot = {
            let robot = Rc::new(RefCell::new(None));
            OUTLET_ROBOT.with(|s| s.borrow_mut().push(robot.clone()));
            robot
        };
        OutletCaptureGuard {
            cell,
            scroll,
            frame,
            #[cfg(feature = "robot")]
            robot,
        }
    }

    /// Where the outlet registered in the robot's tree.
    #[cfg(feature = "robot")]
    fn robot_position(&self) -> Option<crate::robot::CapturedParent> {
        self.robot.borrow().clone()
    }

    /// The scroll surface around the outlet, if one enclosed it.
    fn scroll_target(&self) -> Option<ScrollTarget> {
        self.scroll.borrow().around.clone()
    }

    /// Whether the outlet took the scroll-content default.
    fn scroll_content(&self) -> bool {
        self.scroll.borrow().content
    }

    /// The context frame the outlet was realized in (the layout's).
    fn outlet_frame(&self) -> Option<runtime_world::ContextFrame> {
        self.frame.borrow().clone()
    }

    /// The captured outlet node, or `None` if the built layout contained
    /// no `navigator_outlet()` (author forgot to splat it).
    fn take(self) -> Option<N> {
        // `self` drops after this returns, popping the stack.
        self.cell.borrow_mut().take()
    }
}

impl<N: Clone + 'static> Drop for OutletCaptureGuard<N> {
    fn drop(&mut self) {
        OUTLET_CAPTURE.with(|s| {
            s.borrow_mut().pop();
        });
        OUTLET_SCROLL.with(|s| {
            s.borrow_mut().pop();
        });
        OUTLET_FRAME.with(|s| {
            s.borrow_mut().pop();
        });
        #[cfg(feature = "robot")]
        OUTLET_ROBOT.with(|s| {
            s.borrow_mut().pop();
        });
    }
}

/// Run `f` (a screen's mount) registering its elements at the outlet's
/// position in the robot's tree, once the layout has put it there. A
/// screen mounted by the driver after a navigation otherwise registered
/// as a detached root, and the first screen under the navigator itself:
/// either way not under the scroller around the outlet, so
/// `scroll_into_view` never moved it.
fn at_outlet<R>(
    #[cfg(feature = "robot")] robot_at: &RefCell<Option<crate::robot::CapturedParent>>,
    f: impl FnOnce() -> R,
) -> R {
    #[cfg(feature = "robot")]
    if let Some(at) = robot_at.borrow().clone() {
        return crate::robot::with_captured_parent(&at, f);
    }
    f()
}

/// The surface a navigator falls back to when no scroll view encloses its
/// outlet: the outlet node itself (on web an author can style it as its
/// own scroll box; elsewhere both calls are no-ops on a plain view).
fn outlet_surface<H: NavCaps + 'static>(backend: &Rc<RefCell<H>>, outlet: Option<H::Node>) -> ScrollSurface {
    let Some(outlet) = outlet else { return ScrollSurface::new(|| (0.0, 0.0), |_, _| {}) };
    let (b, n) = (backend.clone(), outlet.clone());
    let (fb, fnode) = (backend.clone(), outlet.clone());
    let backend = backend.clone();
    ScrollSurface::new(
        move || b.borrow().node_scroll(&n),
        move |x, y| backend.borrow_mut().set_node_scroll(&outlet, x, y),
    )
    .with_geometry(super::nav_scroll::SurfaceGeometry {
        frame: Box::new(move || fb.borrow().absolute_frame(&fnode)),
        padding_top: Box::new(|| 0.0),
    })
}

fn outlet_capture_record<N: Clone + 'static>(node: &N) {
    OUTLET_CAPTURE.with(|s| {
        if let Some(top) = s.borrow().last() {
            if let Some(cell) = top.downcast_ref::<Rc<RefCell<Option<N>>>>() {
                *cell.borrow_mut() = Some(node.clone());
            }
        }
    });
}

// ===========================================================================
// Style-override fold
// ===========================================================================

/// Fold `rules` onto `prop` as the override layer (resolves last, so
/// overrides win on conflicts).
fn fold_prop(prop: Option<StyleProp>, rules: &Rc<StyleRules>) -> StyleProp {
    let rules = rules.clone();
    match prop {
        None => StyleProp::Static(rules),
        Some(StyleProp::Static(base)) => {
            StyleProp::Static(Rc::new((*base).clone().merge(&rules)))
        }
        Some(StyleProp::Dynamic(f)) => {
            StyleProp::Dynamic(Box::new(move || Rc::new((*f()).clone().merge(&rules))))
        }
        Some(StyleProp::Sheet(app)) => {
            StyleProp::Sheet(Box::new((*app).with_overrides((*rules).clone())))
        }
        Some(StyleProp::SheetDynamic(f)) => {
            StyleProp::SheetDynamic(Box::new(move || f().with_overrides((*rules).clone())))
        }
        Some(StyleProp::SignalClass(mut spec)) => {
            let inner = spec.compute.clone();
            let rules_for_compute = rules.clone();
            spec.compute = Rc::new(move || inner().with_overrides((*rules_for_compute).clone()));
            StyleProp::SignalClass(spec)
        }
        Some(StyleProp::PremintedDynamic { class_of, overrides }) => {
            StyleProp::PremintedDynamic {
                class_of,
                overrides: Some(match overrides {
                    Some(prev) => Rc::new((*prev).clone().merge(&rules)),
                    None => rules,
                }),
            }
        }
        // The navigator's screen-option fold layers its rules as OVERRIDES.
        // The inline layer passes through untouched: it sits above overrides
        // in the merge order, so folding here must not disturb it.
        Some(StyleProp::Preminted { class, overrides, inline }) => StyleProp::Preminted {
            class,
            overrides: Some(match overrides {
                Some(prev) => Rc::new((*prev).clone().merge(&rules)),
                None => rules,
            }),
            inline,
        },
    }
}

macro_rules! try_fold_payload {
    ($data:expr, $rules:expr, $($prim:ty),+ $(,)?) => {
        $(
            if let Some(cell) = $data.downcast_mut::<PrimCell<$prim>>() {
                cell.with_mut(|p| {
                    p.style = Some(fold_prop(p.style.take(), $rules));
                });
                return;
            }
        )+
    };
}

/// Whether `element` is one node of its own (through component
/// boundaries) — not a fragment, a `Dyn` hole or a keyed list.
fn has_node_root(element: &Element) -> bool {
    match element {
        Element::Item { .. } => true,
        Element::Owned { element, .. } => has_node_root(element),
        _ => false,
    }
}

/// Layer `rules` onto a screen ROOT element's style override layer —
/// used for the stack's `screen_flow_fill_rules` full-bleed/flow-fill
/// placement.
///
/// The payload is type-erased, so the fold enumerates the built-in
/// payload types. A screen whose root is a third-party primitive is
/// left untouched; one with no node of its own (a fragment, a `Dyn`
/// hole, a `Keyed` list) is wrapped in a view first ([`has_node_root`]).
fn fold_style_overrides(element: &mut Element, rules: &Rc<StyleRules>) {
    use crate::prims::{
        ActivityIndicatorPrim, ButtonPrim, IconPrim, ImagePrim, LazyPrim, LinkPrim,
        PressablePrim, ScrollViewPrim, SliderPrim, TextAreaPrim, TextInputPrim, TextPrim,
        TogglePrim, ViewPrim,
    };
    match element {
        Element::Item { data, .. } => {
            // `LazyPrim` is in the list because a `#[component(lazy)]`
            // screen's root IS the lazy container — the overlay has to
            // land on it, not on the body that mounts inside it later.
            try_fold_payload!(
                data, rules,
                ViewPrim, PressablePrim, ScrollViewPrim, TextPrim, ButtonPrim, ImagePrim,
                IconPrim, TogglePrim, SliderPrim, ActivityIndicatorPrim, LinkPrim,
                TextInputPrim, TextAreaPrim, SwapNavigatorPrim, StackNavigatorPrim,
                NavigatorOutletPrim, LazyPrim,
            );
        }
        // A component boundary wraps the real root — fold through it.
        Element::Owned { element, .. } => fold_style_overrides(element, rules),
        // Node-less / type-erased roots: skipped (see doc comment).
        _ => {}
    }
}

// ===========================================================================
// Screen mounting
// ===========================================================================

/// Tell the host to free a discarded screen's subtree, then drop the
/// screen.
///
/// Order matters both ways. The host call comes FIRST, while the
/// subtree is still assembled — a host that walks its own children to
/// find what to free (iOS walks `subviews()`) would find nothing after
/// the teardown. And the backend borrow is released BEFORE the drop,
/// because dropping a `LiveScreen` runs author cleanups that may
/// navigate and re-enter these cells — the same borrow hygiene the
/// eviction path has always kept.
fn release_and_drop<H: NavCaps + 'static>(
    backend: &Rc<RefCell<H>>,
    screen: Option<LiveScreen<H::Node>>,
) {
    let Some(screen) = screen else { return };
    if let Ok(mut b) = backend.try_borrow_mut() {
        b.release_subtree(&screen.node);
    }
    drop(screen);
}

/// A mounted screen: its root node + the `Realized` that owns its
/// entire reactive scope + the screen's opaque options (its
/// [`Screen`](crate::prims::Screen) payload — the stack publishes the
/// top's options into `screen_chrome`). Dropping this IS the screen
/// teardown — the `realized` field is never *read*; holding it is the
/// whole point (Realized retention, module docs).
struct LiveScreen<N> {
    /// The screen's `provide`d context (`ScreenNav`, `LinkActivator`).
    /// Declared FIRST so it is retracted before the subtree tears down —
    /// a teardown cleanup that injects then sees the enclosing screen's
    /// context, never this screen's half-dead one.
    ///
    /// Held here rather than bounded to the build window because a
    /// reactive region INSIDE the screen (a `when` holding a `link`, a
    /// modal's portal) rebuilds long after `realize_screen` returns and
    /// must still resolve its screen's nav — while a `provide` from the
    /// driver-effect path has no ambient collector of its own to belong
    /// to. The screen is the correct owner: exactly as long as the
    /// handles the entries carry.
    #[allow(dead_code)]
    ctx_scope: Owned,
    /// The screen's page-metadata identity: the entries its
    /// `set_page_metadata` calls made leave when this drops, and a
    /// persistent swap raises it when it shows the screen again.
    meta: runtime_shared::page_meta::ScreenMeta,
    node: N,
    #[allow(dead_code)]
    realized: Realized<N>,
    options: Option<Rc<dyn Any>>,
}

/// Realize one screen: run the route builder inside the screen's own
/// scope (component_scope: untracked, creations collected into the
/// element's `Owned`), with the nav-base / screen-state / screen-route
/// thread-local guards held across BOTH the builder and the realize.
///
/// [`crate::prims::ScreenNav`] is `provide`d into a scope THIS SCREEN
/// owns (`LiveScreen::ctx_scope`) so any portal in the subtree can
/// install its hide-when-inactive visibility effect.
///
/// The ownership is load-bearing, not tidiness. `ScreenNav` carries
/// `active_route`, a `Copy` handle owned by the NAVIGATOR's scope, and
/// this fn runs both at mount and later from the driver effect — where
/// there is no ambient collector for a plain `provide` to belong to.
/// Unowned, the entry outlives the navigator that a route gate or an
/// auth swap tore down, and the next portal to mount injects it and
/// aborts with `stale-signal-handle` on its first `active_route.get()`.
/// Don't replace this with a save/restore-`prev` idiom: that can
/// *reinstate* a dead `ScreenNav` by re-providing a snapshot taken before
/// the teardown.
///
/// Context follows the tree, so the provisions reach this screen's
/// subtree only: a `Dyn` region in it rebuilt later injects this screen's
/// `ScreenNav` however many screens provided since, and nothing realized
/// outside the screen (a sibling screen, a dialog at the app root) sees
/// it. The whole realize runs in a [`runtime_world::context_scope`], so
/// one driver run that realizes several screens keeps them apart.
///
/// `extend` may add to the screen's `ScreenNav` and `provide` more for the
/// screen; it runs in the scope the screen owns.
///
/// Must run with the owning world ambient (mount handlers and driver
/// effects both qualify) — the handler-safety invariant in the module
/// docs.
fn realize_screen<H: NavCaps + 'static>(
    backend: &Rc<RefCell<H>>,
    registry: &Rc<Registry<H>>,
    screens: &Rc<HashMap<&'static str, NavScreenEntry>>,
    screen_path: &str,
    active_route: Signal<&'static str>,
    active_path: Signal<String>,
    active_query: Signal<QueryParams>,
    enclosing: Option<crate::prims::ScreenNav>,
    link_activator: &LinkActivator,
    name: &'static str,
    params: Box<dyn Any>,
    query: QueryParams,
    overlay: Option<&Rc<StyleRules>>,
    frame: Option<runtime_world::ContextFrame>,
    extend: Option<&dyn Fn(crate::prims::ScreenNav) -> crate::prims::ScreenNav>,
    place: NavPlace,
) -> LiveScreen<H::Node> {
    let entry = screens
        .get(name)
        .unwrap_or_else(|| panic!("navigator: route '{name}' is not registered"));
    // Declared first, so it restores the context frame after everything
    // below: this screen's provisions stay in this screen. The frame is
    // the outlet's (`OUTLET_FRAME`): the screen builds as if in place,
    // inside the layout, and injects what the layout provides.
    let _context = frame.unwrap_or_else(runtime_world::context_frame).install();
    // Publish the base prefix for any navigator nested in THIS screen
    // (`current_nav_base()` reads it).
    //
    // This is the screen's CONCRETE path (`/projects/p1`), not
    // `join_path(base, entry.path)`: the registered pattern still holds
    // `:placeholder` segments, and a nested navigator composes its base
    // into every URL it emits (`compose_url`). Publishing the pattern
    // made a navigator nested under `/:id` push `/projects/:id/schedule`
    // — a literal `:id` in the address bar, which then resolves back to
    // a project whose id is the string ":id" on reload.
    let _base_guard = NavBaseGuard::push(screen_path.to_string());
    let _state_guard = ScreenStateGuard::push(query);
    let _route_guard = ScreenRouteGuard::push(name);
    let meta = runtime_shared::page_meta::ScreenMeta::new();
    // Both provisions are collected into a scope this screen OWNS (it
    // rides in the returned `LiveScreen`), so they die exactly when the
    // screen does — see `LiveScreen::ctx_scope`. The `collect_owned`
    // wraps only the provides: everything the builder creates belongs to
    // `component_scope`'s nested collector below.
    let ((), ctx_scope) = collect_owned(|| {
        let nav = crate::prims::ScreenNav::new(
            active_route.read_only(),
            name,
            active_query.read_only(),
            screen_path.to_string(),
            active_path.read_only(),
            enclosing,
        );
        provide(match extend {
            Some(extend) => extend(nav),
            None => nav,
        });
        provide(place);
        // The ambient route-link seam: a `link(route = …)` mounted in
        // THIS screen's subtree resolves to THIS navigator's dispatch —
        // push-vs-select decided by the navigator kind. Owned by the screen so a
        // nested navigator's screens re-shadow correctly, and so the
        // entry cannot outlive the dispatch signals it closes over.
        provide(link_activator.clone());
        // Metadata set from an effect inside the screen, after this build,
        // finds its owner through this.
        provide(meta.owner());
    });
    let build = entry.build.clone();
    // `component_scope` wraps one Element; the Screen's options ride
    // out through a side slot (they're plain data, not scope-owned).
    let options_slot: Rc<RefCell<Option<Rc<dyn Any>>>> = Rc::new(RefCell::new(None));
    // Isolated, here and at the realize below: the screen lives until this
    // navigator drops it, not as long as whatever `if` the navigator was
    // first mounted inside. An overlay in the screen asks how long its
    // opener lives (`runtime_scene::enclosing_region`), and must not be
    // told "as long as the app's login gate".
    let mut element = meta.building(|| runtime_scene::isolated(|| component_scope({
        let options_slot = options_slot.clone();
        move || {
            let crate::prims::Screen { element, options } = build(params);
            *options_slot.borrow_mut() = options;
            element
        }
    })));
    let options = options_slot.borrow_mut().take();
    // A screen built as several roots (a page and its overlays) gets one
    // view around them, so it has a node of its own for the placement below
    // and its roots lay out as a column inside it, as on the web. Without
    // it the roots hung off a layout-less anchor: the placement found no
    // node to land on, and iOS laid each root out as its own full-screen
    // root, so a closed overlay's empty `view {}` covered the screen and
    // took every touch.
    //
    // The wrapper carries the flow-fill itself, whatever the navigator: it
    // stands in for the screen's slot, so the roots inside size against
    // that slot as they would without it. Not only via `overlay`: a swap
    // navigator passes none, and a content-sized wrapper collapsed a
    // `flex_grow` page in it to its header (a virtualized body 0 tall).
    if !has_node_root(&element) {
        element = crate::builders::view().child(element).build();
        // In an outlet that grows with its screen (scroll content), the
        // wrapper grows with its roots instead; the flow fill's
        // `flex: 1 1 0` + `min-height: 0` would size it to 0 there.
        let fill = if nav_scroll::in_scroll_content() {
            screen_scroll_content_rules()
        } else {
            screen_flow_fill_rules()
        };
        fold_style_overrides(&mut element, &fill);
    }
    // Handler-requested screen placement (the stack's flow-fill) rides
    // the root element's style OVERRIDE layer, composing with the
    // screen's own styles.
    if let Some(rules) = overlay {
        fold_style_overrides(&mut element, rules);
    }
    let realized = meta.building(|| runtime_scene::isolated(|| realize(backend, registry, element)));
    let mut nodes = realized.collect_nodes();
    match nodes.len() {
        1 => LiveScreen {
            ctx_scope,
            meta,
            node: nodes.pop().expect("len checked"),
            realized,
            options,
        },
        n => panic!(
            "navigator: screen '{name}' must have a single root node (got {n}) — \
             wrap fragment roots in a view"
        ),
    }
}

/// Specificity rank of a candidate route — larger wins. One ranking
/// shared by [`resolve_entry`] (prefix resolution) and [`match_path`]
/// (cold re-mount), so a URL resolves to the same screen on both paths:
///
/// 1. more pattern segments consumed (a specific route beats an index
///    `""`, and a nested-navigator host beats nothing);
/// 2. then more LITERAL segments (`/new` beats `/:id`, `users/new` beats
///    `users/:id` — the CRUD shape every URL router resolves this way);
/// 3. then earlier registration ([`NavScreenEntry::order`]).
///
/// Rule 3 is what makes the ranking total. Before it existed the tie was
/// broken by `HashMap` iteration order, which is randomly seeded per map:
/// `/projects/new` next to `/projects/:id` opened either screen, varying
/// between runs of the same binary.
fn route_rank(entry: &NavScreenEntry) -> (usize, usize, std::cmp::Reverse<usize>) {
    let (mut segments, mut literals) = (0, 0);
    for seg in entry.path.split('/').filter(|s| !s.is_empty()) {
        segments += 1;
        if !seg.starts_with(':') {
            literals += 1;
        }
    }
    (segments, literals, std::cmp::Reverse(entry.order))
}

/// Prefix-resolve `path` against `screens` (base already stripped by the
/// caller via `match_prefix(path, base)`): the best-ranked matching
/// route per [`route_rank`] wins, returning the unconsumed tail for a
/// nested navigator.
fn resolve_entry(
    screens: &HashMap<&'static str, NavScreenEntry>,
    base: &str,
    path: &str,
) -> Option<(&'static str, Box<dyn Any>, String)> {
    let rel = match_prefix(path, base).map(|(_, rem)| rem)?;
    screens
        .iter()
        .filter_map(|(name, entry)| {
            let (segs, rem) = match_prefix(&rel, entry.path)?;
            let params = (entry.from_segments)(&segs)?;
            Some((route_rank(entry), *name, params, rem))
        })
        .max_by_key(|(rank, ..)| *rank)
        .map(|(_, n, p, r)| (n, p, r))
}

/// Resolve a FULL path (`active_path` form, optionally `?query`) for the
/// robot `navigate` verb into what a link dispatch carries: the route, its
/// base-RELATIVE url (dispatch prefixes the base itself), params, query.
#[cfg(feature = "robot")]
fn robot_resolve(
    screens: &HashMap<&'static str, NavScreenEntry>,
    base: &str,
    full: &str,
) -> Result<(&'static str, String, Box<dyn Any>, QueryParams), String> {
    let (path, query) = split_query(full);
    let (route, params, rem) = resolve_entry(screens, base, path)
        .ok_or_else(|| format!("no screen of the navigator at '{base}' matches '{path}'"))?;
    let consumed = consumed_prefix(path, &rem);
    let rel = match_prefix(&consumed, base).map(|(_, rel)| rel).unwrap_or(consumed);
    Ok((route, rel, params, query))
}

/// Full-match `path` against `screens` — used by the stack to re-mount
/// cold (disposed) entries from their URL.
/// Ranked by [`route_rank`] exactly like [`resolve_entry`]: a cold
/// re-mount must rebuild the screen the URL originally resolved to.
fn match_path(
    screens: &HashMap<&'static str, NavScreenEntry>,
    base: &str,
    path: &str,
) -> Option<(&'static str, Box<dyn Any>)> {
    let rel = match_prefix(path, base).map(|(_, rem)| rem)?;
    screens
        .iter()
        .filter_map(|(name, entry)| {
            let segs = match_pattern(&rel, entry.path)?;
            let params = (entry.from_segments)(&segs)?;
            Some((route_rank(entry), *name, params))
        })
        .max_by_key(|(rank, ..)| *rank)
        .map(|(_, n, p)| (n, p))
}

// ===========================================================================
// URL-sync seam — the backend-installed platform-URL service
// ===========================================================================

/// Platform-URL synchronization seam. The handlers are backend-neutral
/// and never touch a URL themselves; a URL-bearing host (backend-web's
/// boot) installs a [`UrlSyncService`] and every navigator mounted
/// afterwards registers with it. Hosts without URLs install nothing and
/// the seam is invisible.
pub mod url_sync {
    use super::*;

    /// Which navigator flavor registered — decides how the service
    /// translates a browser-back into commands (`Select` for the
    /// depth-less swap, `Pop`(s) for a stack).
    #[derive(Copy, Clone, PartialEq, Eq, Debug)]
    pub enum NavSyncKind {
        Swap,
        Stack,
    }

    /// Coarse post-commit classification, computed by the driver BEFORE
    /// the command moves into the commit match.
    #[derive(Copy, Clone, PartialEq, Eq, Debug)]
    pub enum CommittedKind {
        /// Push / Select / Replace / Reset — a fresh screen now shows.
        Forward,
        Pop,
        Other,
    }

    impl CommittedKind {
        pub(super) fn of(cmd: &NavCommand) -> Self {
            match cmd {
                NavCommand::Push { .. }
                | NavCommand::Select { .. }
                | NavCommand::Replace { .. }
                | NavCommand::Reset { .. } => CommittedKind::Forward,
                NavCommand::Pop => CommittedKind::Pop,
                NavCommand::Custom(_) => CommittedKind::Other,
            }
        }
    }

    /// Everything one navigator hands the service at mount.
    pub struct NavSyncRegistration {
        pub kind: NavSyncKind,
        /// This navigator's base prefix ("" for the root).
        pub base: String,
        /// Full hierarchical path of the CONFIGURED initial screen.
        pub initial_full_path: String,
        /// Committed active full path at registration (deep-link aware).
        pub active_path: String,
        /// The full path, with query, of every entry the navigator holds at
        /// registration, bottom first; the last is the one showing. A swap
        /// holds one. A cold link seats several (the configured initial,
        /// then the linked screen's parents when its route is presented),
        /// and a service with a history gives each one an entry.
        pub seeded_paths: Vec<String>,
        /// Back-stack depth at registration (swap: always 1). Lets the
        /// service seed browser history for a cold-start deep link whose
        /// stack synthesized an index entry below.
        pub depth: usize,
        /// This navigator's first screen was resolved from the COLD-START
        /// launch URL.
        ///
        /// Gates the history seed, and ONLY the history seed. A launch
        /// resolution may have reconstructed a back-stack the browser has
        /// no entries for (the page just loaded with one entry), so the
        /// service synthesizes them. A navigator that resolved the LIVE
        /// URL is being rebuilt mid-session, underneath history the
        /// browser already holds — synthesizing there would duplicate
        /// entries the user already has to press Back through.
        pub from_launch_url: bool,
        /// Hierarchical prefix resolver: full path →
        /// `(route, params, unconsumed remainder)`.
        pub resolve_entry:
            Rc<dyn Fn(&str) -> Option<(&'static str, Box<dyn Any>, String)>>,
        /// The handler-safe STAGED dispatch (composes this navigator's
        /// base onto navigator-relative command URLs). Safe to call from
        /// a platform event — commands commit on the next flush.
        pub dispatch: Rc<dyn Fn(NavCommand)>,
        /// The outlet node, type-erased (`Rc<dyn Any>` around the
        /// backend's `Node`, or `()` when the layout had none). Services
        /// must tolerate a foreign node type. Scroll is not the service's:
        /// the navigators restore it themselves (module docs, "Scroll").
        pub outlet: Rc<dyn Any>,
        /// This navigator's id and the enclosing ones', outermost first:
        /// which navigators sit inside which.
        pub tree: Rc<Vec<u64>>,
        /// This navigator sits inside an adaptive screen, so all its
        /// screens are in the fragment (`nav_address`).
        pub inside: bool,
        /// Whether a full path is an adaptive screen this navigator writes
        /// in the fragment, over the page. Its root screen never is, which
        /// the caller knows from the stack's history.
        pub in_fragment: Rc<dyn Fn(&str) -> bool>,
        /// The default detail, on a stack that writes it in the address.
        /// `None` from the reader once the navigator is gone.
        pub default_detail: Option<Rc<dyn Fn() -> Option<DefaultAddress>>>,
        /// `active_path` came from an inbound link being committed. The
        /// parent's command, dispatched before this navigator existed, wrote
        /// only its own part of the link's address.
        pub from_link: bool,
    }

    /// Where a navigator read the fragment it opens
    /// ([`UrlSyncService::opened`]).
    #[derive(Copy, Clone, Debug, PartialEq, Eq)]
    pub enum FragmentSource {
        /// The address the app launched at.
        Launch,
        /// An inbound link, in the running app.
        Link,
        /// The live address, which the platform's history already has an
        /// entry for (its walk mounted the navigator).
        History,
    }

    /// A stack's default detail as its address has it.
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct DefaultAddress {
        /// The default's full path.
        pub path: String,
        /// The full path of its list.
        pub list: String,
        /// The window is wide for it, so going to `path` shows the default
        /// rather than pushing an entry.
        pub wide: bool,
    }

    /// The service a URL-bearing host installs. All methods run on the
    /// UI thread.
    pub trait UrlSyncService {
        /// A navigator mounted. `None` ⇒ the service declines (e.g. no
        /// platform URL surface) and no further hooks fire for it.
        fn register(&self, reg: NavSyncRegistration) -> Option<u64>;
        /// The platform's LIVE URL right now (path + query), or `None`
        /// when this service has no readable URL surface.
        ///
        /// Read by [`resolve_initial`] for a navigator that mounts
        /// AFTER boot, when the launch slot
        /// (`peek_initial_path`) has already been consumed and cleared
        /// by the root. Without it a navigator rebuilt mid-session — the
        /// whole point of [`MountPolicy::LazyDisposing`] — opens on its
        /// CONFIGURED initial route no matter what the address bar says,
        /// so a browser Back into a disposed subtree re-selects the
        /// section and silently drops every segment below it.
        ///
        /// The launch slot cannot serve this: it is a one-shot boot
        /// value, and the comment on the root's `set_initial_path(None)`
        /// names why it must stay one-shot — a later rebuild must not be
        /// poisoned by a STALE path. The live URL is by definition not
        /// stale, which is why it is a second, separately-typed source
        /// rather than a re-seed of the first.
        ///
        /// Default `None` so a service without a URL surface (test
        /// probes, future non-URL hosts) need not implement it; a host
        /// that owns an address bar MUST override it.
        ///
        /// [`MountPolicy::LazyDisposing`]: crate::prims::MountPolicy::LazyDisposing
        fn current_url(&self) -> Option<String> {
            None
        }
        /// The fragment of the platform's live URL, as written and without
        /// `#`. Read with [`current_url`](Self::current_url), which leaves
        /// it off: it may name an adaptive screen open over the page
        /// (`nav_address`). Default `None`.
        fn current_fragment(&self) -> Option<String> {
            None
        }
        /// Runs at DISPATCH time with the base-composed command, before
        /// it is staged — the outlet still shows the outgoing screen, so
        /// scroll snapshots see it.
        ///
        /// Returns `true` when this dispatch is the service's own echo
        /// (popstate reconciliation): the driver must then SKIP
        /// [`after_commit`] for the command. Commit happens on a later
        /// flush, so a RECONCILING flag checked at commit time would be
        /// stale by then — the suppress bit captures it at the only
        /// moment it is valid.
        ///
        /// [`after_commit`]: UrlSyncService::after_commit
        fn before_command(&self, id: u64, cmd: &NavCommand) -> bool;
        /// Runs in the driver right after the handler committed a
        /// command — the outlet shows the new screen (pop = history
        /// bookkeeping).
        fn after_commit(&self, id: u64, kind: CommittedKind);
        /// Navigator teardown.
        fn deregister(&self, id: u64);
        /// A navigation named an anchor on the screen already showing, so
        /// no navigator moved and no command carried it
        /// (`nav_anchor::reveal_in_place`). `fragment` is `#name`,
        /// percent-encoded. A host with an address bar puts it on the
        /// CURRENT entry (a replace: an entry pushed outside the
        /// navigators' own history record would desync their
        /// programmatic pops).
        ///
        /// Default: no-op (no URL surface).
        #[allow(unused_variables)]
        fn show_fragment(&self, fragment: &str) {}
        /// A stack's default detail began to show (`names_default`, with its
        /// path), or was hidden leaving the bare list (with the list's).
        /// Neither is a navigation: a host with an address bar rewrites the
        /// current entry. Asked again with what it already shows, it has
        /// nothing to do.
        ///
        /// Default: no-op.
        #[allow(unused_variables)]
        fn default_address(&self, id: u64, path: &str, query: &QueryParams, names_default: bool) {}
        /// A navigator put the adaptive screens `fragment` names over its
        /// page: `screens` are their full paths with query, bottom first,
        /// and `fragment` is as written, without `#`. A navigator inside the
        /// last of them has shown the rest of the fragment's path by now.
        /// From a link, or at a first launch, each needs a history entry over
        /// the page's.
        ///
        /// Default: no-op.
        #[allow(unused_variables)]
        fn opened(&self, id: u64, screens: &[String], fragment: &str, source: FragmentSource) {}
        /// Which way the platform walked its history, asked by a navigator
        /// right after [`before_command`] reported the dispatch as the
        /// service's echo. The navigator uses it to find the history entry
        /// it lands on, whose scroll offset it restores: Back lands on an
        /// entry behind, Forward on one ahead. A path alone can't tell
        /// them apart when the same screen is both behind and ahead.
        ///
        /// Default [`HistoryWalk::Unknown`]: the navigator then matches
        /// the landing by path (the newest entry behind, else the nearest
        /// ahead).
        ///
        /// [`before_command`]: UrlSyncService::before_command
        fn history_walk(&self) -> HistoryWalk {
            HistoryWalk::Unknown
        }
    }

    /// The direction of a platform history walk
    /// ([`UrlSyncService::history_walk`]).
    #[derive(Copy, Clone, PartialEq, Eq, Debug, Default)]
    pub enum HistoryWalk {
        /// Onto an entry behind the one shown (browser Back, or a jump
        /// back several entries).
        Back,
        /// Onto an entry ahead of the one shown (browser Forward).
        Forward,
        /// The service can't say.
        #[default]
        Unknown,
    }

    /// The fragment (`#name`, percent-encoded) the navigation being
    /// dispatched right now carries, or `None`. Read it in
    /// [`UrlSyncService::before_command`] and append it to the URL the
    /// command writes, so the address bar keeps `path#name`.
    pub use super::super::nav_anchor::staging_fragment;

    runtime_tls::thread_local! {
        static COVERED_STAYS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    /// Whether the `Replace` being dispatched is a push that takes over the
    /// entry of the screen it covers (`DefaultDetail::back_leaves`): that
    /// screen stays in the stack, so it is still the page an adaptive screen
    /// is written over.
    pub fn covered_screen_stays() -> bool {
        COVERED_STAYS.with(|c| c.get())
    }

    pub(super) fn set_covered_screen_stays(stays: bool) {
        COVERED_STAYS.with(|c| c.set(stays));
    }

    runtime_tls::thread_local! {
        static SERVICE: RefCell<Option<Rc<dyn UrlSyncService>>> =
            const { RefCell::new(None) };
    }

    /// Install the host's URL-sync service (idempotent replace). Called
    /// once at boot by a URL-bearing host, BEFORE the app mounts.
    pub fn install_url_sync_service(service: Rc<dyn UrlSyncService>) {
        SERVICE.with(|s| *s.borrow_mut() = Some(service));
    }

    /// Remove the installed service (host teardown / tests).
    pub fn clear_url_sync_service() {
        SERVICE.with(|s| *s.borrow_mut() = None);
    }

    pub(crate) fn service() -> Option<Rc<dyn UrlSyncService>> {
        SERVICE.with(|s| s.borrow().clone())
    }
}

/// Inbound-link routing — move the LIVE navigators to an app path.
///
/// The cold-start link needs little here: the host seeds the launch slot
/// and every navigator in the synchronous initial mount resolves its own
/// slice of it ([`resolve_initial`]). A navigator that mounts AFTER that
/// mount — inside a screen that waits on data or a lazy chunk — finds the
/// slot cleared; on web it reads the address bar instead, and on a host
/// with no URL surface the root holds the unreached launch path here
/// ([`hold_unreached_launch`]) until a navigator reaches its end or any
/// navigation supersedes it — so a cold deep link opens the same screen on
/// every platform. A link that arrives while the app
/// runs (`runtime_shared::inbound_link::deliver`) finds navigators that
/// already show something, and [`open_path`] is how it moves them — so the
/// same link opens the same screen whether it launched the app or not.
///
/// It is the forward half of web's `popstate` reconciler made
/// backend-neutral, with the same rules:
///
/// - Every live navigator whose routes resolve the path is asked, parents
///   before children (fewest base segments first), so a parent's command
///   is staged before a child it re-reveals.
/// - A navigator whose slice is unchanged is left alone — the change
///   belongs to a nested navigator, and re-selecting would tear its
///   subtree down. The LEAF (the navigator that consumes the end of the
///   path) also moves when only the query changed, so the screen's state
///   agrees with the link.
/// - A changed slice navigates with the navigator's forward verb: `Select`
///   on a swap, `Push` on a stack (the link lands on top of where the user
///   was, so Back returns there).
///
/// A navigator that does not exist yet — it lives inside the screen the
/// parent is about to mount — cannot be asked. Its parent's command
/// carries the full link path instead; the driver holds it in a scoped
/// slot ([`LinkPathGuard`]) for exactly the synchronous commit, and a
/// navigator mounting inside that commit resolves its slice from it
/// ([`resolve_initial`]'s second source). Scoped, not the launch slot:
/// the launch slot is one-shot and cleared only by a root mount, which a
/// warm link never triggers, and a navigator resolved from it is told it
/// came from the LAUNCH URL — which on web seeds browser history entries
/// that a mid-session navigation must not duplicate.
pub mod inbound {
    use super::*;
    use std::cell::Cell;

    /// What one live navigator hands the router at mount.
    pub(super) struct LiveNav {
        pub(super) base: String,
        pub(super) kind: url_sync::NavSyncKind,
        pub(super) resolve: Rc<dyn Fn(&str) -> Option<(&'static str, Box<dyn Any>, String)>>,
        pub(super) active_path: Signal<String>,
        pub(super) active_query: Signal<QueryParams>,
        pub(super) dispatch: Rc<dyn Fn(NavCommand, Option<Rc<str>>)>,
        /// See `NavSyncRegistration::tree`.
        pub(super) tree: Rc<Vec<u64>>,
        pub(super) inside: bool,
        /// See `NavSyncRegistration::in_fragment`.
        pub(super) in_fragment: Rc<dyn Fn(&str) -> bool>,
        /// The front screen as the address has it, and whether it is in the
        /// fragment.
        pub(super) front: Rc<dyn Fn() -> Option<(String, QueryParams, bool)>>,
        /// The screen beneath the ones in the fragment.
        pub(super) page: Rc<dyn Fn() -> Option<(String, QueryParams)>>,
        /// Put an adaptive screen over the page, with the presented parents
        /// between. `None` for a swap, which has no surfaces.
        pub(super) open_over: Option<Rc<dyn Fn(NavCommand, Option<Rc<str>>)>>,
    }

    runtime_tls::thread_local! {
        static LIVE: RefCell<Vec<(u64, Rc<LiveNav>)>> = const { RefCell::new(Vec::new()) };
        static NEXT_ID: Cell<u64> = const { Cell::new(0) };
        static LINK_PATH: RefCell<Option<Rc<str>>> = const { RefCell::new(None) };
        static LAUNCH: RefCell<LaunchHold> = const { RefCell::new(LaunchHold { held: None, reached: false, fragment: None }) };
    }

    /// The cold-start link's path past the root's mount, on a host with
    /// no URL surface. One thread-local (not two) for Android's TLS key
    /// budget.
    pub(super) struct LaunchHold {
        /// The launch path the navigators mounted so far stopped short of,
        /// with the launch fragment. The fragment alone once the path is
        /// reached.
        held: Option<Rc<str>>,
        /// A navigator resolved the end of the launch slot's path during
        /// the current initial mount.
        reached: bool,
        /// The launch address's fragment, when a navigator opened it: the
        /// navigators inside its screen read it.
        fragment: Option<Rc<str>>,
    }

    /// A navigator resolved the launch slot's path to its end (the leaf).
    pub(super) fn note_launch_reached() {
        LAUNCH.with(|l| l.borrow_mut().reached = true);
    }

    /// A navigator opened the launch address's `fragment`.
    pub(super) fn note_launch_fragment(fragment: &str) {
        LAUNCH.with(|l| l.borrow_mut().fragment = Some(Rc::from(fragment)));
    }

    /// The root's initial mount is up and `launch` is the launch slot it
    /// is about to clear. With no URL-sync service (a native host: nothing
    /// a late navigator could read the URL back from) and no navigator
    /// having reached the path's end, hold it for the navigators that
    /// mount later — a screen that builds its nested navigator once its
    /// data loads, which on web reads the same path from the address bar.
    /// `None` (a nested navigator with an empty base, finishing after an
    /// earlier clear) changes nothing.
    pub(super) fn hold_unreached_launch(launch: Option<String>) {
        let Some(launch) = launch else { return };
        let native = url_sync::service().is_none();
        // Opened or not: the stack it is for may mount late too.
        let unopened = || {
            let url = runtime_shared::inbound_link::launch_url()?;
            super::super::nav_address::split(&url).fragment.map(Rc::from)
        };
        LAUNCH.with(|l| {
            let mut l = l.borrow_mut();
            let fragment: Option<Rc<str>> = l.fragment.take().or_else(unopened);
            let path = if l.reached { "" } else { launch.as_str() };
            l.held = (native && (!l.reached || fragment.is_some())).then(|| match fragment {
                Some(fragment) => Rc::from(format!("{path}#{fragment}")),
                None => Rc::from(path),
            });
            l.reached = false;
        });
    }

    /// The held launch path ([`hold_unreached_launch`]), if any.
    pub(super) fn held_launch() -> Option<String> {
        LAUNCH.with(|l| l.borrow().held.as_deref().map(str::to_string))
    }

    /// A navigator reached the end of the held launch path. Its fragment
    /// stays: the stack it opens in may be the one that just mounted.
    pub(super) fn reach_held_launch() {
        LAUNCH.with(|l| {
            let mut l = l.borrow_mut();
            l.held = l.held.as_deref().and_then(|h| h.find('#').map(|at| Rc::from(&h[at..])));
        });
    }

    /// Drop the held launch path: the app navigated (any command supersedes
    /// it — the user has moved on, and a navigator rebuilt later must not
    /// reopen where the app launched).
    pub(super) fn release_launch() {
        let _ = LAUNCH.try_with(|l| l.borrow_mut().held = None);
    }

    /// Register a mounted navigator; it deregisters at navigator teardown
    /// (its signals die with the same `Realized`, so the router never
    /// reads a freed handle).
    pub(super) fn register(nav: LiveNav) {
        let id = NEXT_ID.with(|n| {
            let id = n.get();
            n.set(id + 1);
            id
        });
        LIVE.with(|l| l.borrow_mut().push((id, Rc::new(nav))));
        crate::style_attach::on_teardown(move || {
            let _ = LIVE.try_with(|l| l.borrow_mut().retain(|(i, _)| *i != id));
        });
    }

    /// Restores the previous link path on drop — nested commits (a child
    /// driver running inside its parent's commit) stack correctly.
    pub(super) struct LinkPathGuard {
        prev: Option<Rc<str>>,
    }

    impl LinkPathGuard {
        pub(super) fn set(path: Rc<str>) -> Self {
            let prev = LINK_PATH.with(|l| l.borrow_mut().replace(path));
            LinkPathGuard { prev }
        }
    }

    impl Drop for LinkPathGuard {
        fn drop(&mut self) {
            let prev = self.prev.take();
            let _ = LINK_PATH.try_with(|l| *l.borrow_mut() = prev);
        }
    }

    /// The inbound link path a navigator mounting right now should
    /// resolve, if it is mounting inside an inbound-link commit.
    pub(super) fn pending_link_path() -> Option<String> {
        LINK_PATH.with(|l| l.borrow().as_deref().map(str::to_string))
    }

    /// Move the live navigators to `full` (`/path?query#fragment`). Returns
    /// whether the link landed: some navigator moved, or the screen it names
    /// is already showing. Commands are STAGED — they commit on the world's
    /// next flush, so a caller outside a framework-wrapped handler must flush
    /// afterwards (the hosts' link entry points do).
    ///
    /// Routes match by PREFIX, exactly as at cold start: an index route
    /// (`/`) matches every path and leaves the rest for a nested
    /// navigator. A path no screen consumes therefore resolves the way the
    /// same URL would at launch — usually to the index — and reports
    /// `false` only when that is where the app already is.
    ///
    /// A fragment that names an adaptive route opens that screen over the
    /// page (`nav_address`); any other is an in-page anchor.
    pub fn open_path(full: &str) -> bool {
        use super::super::{nav_address, nav_anchor};
        let address = nav_address::split(full);
        if let Some((opener, screen)) = address.fragment.and_then(claimant) {
            return open_over(address.page, &screen, address.fragment.unwrap_or_default(), &opener);
        }
        // Not an adaptive screen's: it names an anchor on the screen the
        // rest opens (`nav_anchor`). A navigator that moves carries it to
        // its commit; when none moves, the screen is already showing and
        // the anchor is revealed in place.
        let (path, anchor) = nav_anchor::split_fragment(full);
        if split_query(path).0.is_empty() {
            // `#team` alone: this page, whatever it is.
            if let Some(name) = anchor {
                nav_anchor::reveal_in_place(name);
                return true;
            }
        }
        let moved = Cell::new(false);
        // The whole link, fragment and all: a navigator that mounts inside
        // the commit may be the one the fragment is for.
        let link: Rc<str> = Rc::from(full);
        let landed = nav_anchor::with_anchor(anchor.clone(), || route_live(path, &link, &moved, false, |_| true));
        if let Some(name) = anchor {
            if landed && !moved.get() {
                nav_anchor::reveal_in_place(name);
            }
        }
        landed
    }

    /// The live navigators, parents before children. Stable, so equal depths
    /// keep mount order.
    fn live() -> Vec<Rc<LiveNav>> {
        let mut navs: Vec<Rc<LiveNav>> = LIVE.with(|l| l.borrow().iter().map(|(_, n)| n.clone()).collect());
        navs.sort_by_key(|n| (n.tree.len(), n.base.split('/').filter(|s| !s.is_empty()).count()));
        navs
    }

    /// The navigator that opens `fragment` over the page: from the root
    /// down, the first with an adaptive route for it.
    fn claimant(fragment: &str) -> Option<(Rc<LiveNav>, super::super::nav_address::FragmentScreen<'_>)> {
        let screen = super::super::nav_address::screen_of(fragment)?;
        let path = split_query(&screen.screen).0.to_string();
        let opener = live()
            .into_iter()
            .find(|n| !n.inside && n.open_over.is_some() && (n.in_fragment)(&path))?;
        Some((opener, screen))
    }

    /// Open the link to the adaptive screen `screen` over `page`: the page's
    /// navigators first, then the screen in `opener`, then the navigators
    /// inside it that are there already.
    fn open_over(
        page: &str,
        screen: &super::super::nav_address::FragmentScreen<'_>,
        fragment: &str,
        opener: &Rc<LiveNav>,
    ) -> bool {
        use super::super::nav_anchor;
        let anchor = screen.anchor.map(|a| nav_anchor::split_fragment(&format!("#{a}")).1).unwrap_or_default();
        let moved = Cell::new(false);
        nav_anchor::with_anchor(anchor.clone(), || {
            if !split_query(page).0.is_empty() {
                route_live(page, &Rc::from(page), &moved, true, |n| !n.inside);
            }
            let (path, query) = split_query(&screen.screen);
            // For the navigators the screen mounts: the fragment is theirs.
            let link: Rc<str> = Rc::from(format!("#{fragment}"));
            let resolved = (opener.resolve)(path);
            let Some((name, params, rem)) = resolved else { return };
            let owned = consumed_prefix(path, &rem);
            let shown = (opener.front)().filter(|(_, _, in_fragment)| *in_fragment);
            let same = shown.as_ref().is_some_and(|(at, _, _)| url_key(at) == url_key(&owned));
            let same_query = shown.is_some_and(|(_, at, _)| !rem.is_empty() || at == query);
            if same && same_query {
                route_live(&screen.screen, &link, &moved, false, |n| n.inside && n.tree.starts_with(&opener.tree));
                return;
            }
            let url = match_prefix(&owned, &opener.base).map(|(_, rel)| rel).unwrap_or(owned);
            let cmd = match same {
                true => NavCommand::Replace { name, url, params, query },
                false => NavCommand::Push { name, url, params, query },
            };
            moved.set(true);
            if let Some(open) = &opener.open_over {
                open(cmd, Some(link));
            }
        });
        if let Some(name) = anchor {
            if !moved.get() {
                nav_anchor::reveal_in_place(name);
            }
        }
        true
    }

    /// [`open_path`]'s routing of `full` over the live navigators `which`
    /// picks; sets `moved` when it staged a command. `link` is what the
    /// screens a command mounts keep resolving. `beneath`: `full` is the
    /// page of a link whose adaptive screen opens next, so the page beneath
    /// the adaptive screens on show will do. A link to a page alone goes on
    /// top of them, as on top of any other screen.
    fn route_live(
        full: &str,
        link: &Rc<str>,
        moved: &Cell<bool>,
        beneath: bool,
        which: impl Fn(&LiveNav) -> bool,
    ) -> bool {
        let (path, query) = split_query(full);
        let mut landed = false;
        for nav in live().into_iter().filter(|n| which(n)) {
            let Some((name, params, rem)) = (nav.resolve)(path) else { continue };
            let owned = consumed_prefix(path, &rem);
            let leaf = rem.is_empty();
            let covered = beneath && (nav.front)().is_some_and(|(_, _, in_fragment)| in_fragment);
            let under = covered.then(|| (nav.page)()).flatten();
            let (at, at_query) = under.unwrap_or_else(|| (nav.active_path.peek(), nav.active_query.peek()));
            let same_slice = url_key(&owned) == url_key(&at);
            if same_slice && (!leaf || query == at_query) {
                landed |= leaf;
                continue;
            }
            landed = true;
            let url = match_prefix(&owned, &nav.base).map(|(_, rel)| rel).unwrap_or(owned);
            let query = query.clone();
            let cmd = match (nav.kind, same_slice) {
                (url_sync::NavSyncKind::Swap, _) => NavCommand::Select { name, url, params, query },
                // Same screen, new query: re-seat the top rather than
                // stacking a duplicate of it.
                (url_sync::NavSyncKind::Stack, true) => NavCommand::Replace { name, url, params, query },
                (url_sync::NavSyncKind::Stack, false) => NavCommand::Push { name, url, params, query },
            };
            moved.set(true);
            // At the end of the path a link can still have a fragment, for a
            // stack the command mounts to open.
            (nav.dispatch)(cmd, (!leaf || link.contains('#')).then(|| link.clone()));
        }
        landed
    }

    /// What the address bar shows for the screen of navigator `id`, when an
    /// adaptive screen is part of it: the page, then the fragment. `None`
    /// when the navigator's own path and query are the whole of it.
    #[cfg(feature = "robot")]
    pub(super) fn address_of(id: u64) -> Option<String> {
        let navs = live();
        let nav = navs.iter().find(|n| n.tree.last() == Some(&id))?;
        let in_fragment = |n: &LiveNav| (n.front)().is_some_and(|(_, _, f)| f);
        // The navigator the fragment opened in: itself, or the one around
        // it outside every adaptive screen.
        let opener = match nav.inside {
            false => nav,
            true => navs.iter().rev().find(|n| !n.inside && nav.tree.starts_with(&n.tree))?,
        };
        if !in_fragment(opener) {
            return None;
        }
        let within = |n: &LiveNav, inside: bool| {
            n.inside == inside && n.tree.len() > opener.tree.len() && n.tree.starts_with(&opener.tree)
        };
        // Follow the navigators that extend a path, deepest wins.
        let deepest = |mut at: (String, QueryParams), inside: bool| {
            let mut used: Vec<u64> = Vec::new();
            loop {
                let next = navs
                    .iter()
                    .filter(|n| within(n, inside))
                    .filter_map(|n| Some((*n.tree.last()?, (n.front)()?)))
                    .find(|(id, (path, _, _))| {
                        !used.contains(id)
                            && url_key(path) != url_key(&at.0)
                            && match_prefix(path, url_key(&at.0).trim_end_matches('/')).is_some()
                    });
                let Some((id, (path, query, _))) = next else { break at };
                used.push(id);
                at = (path, query);
            }
        };
        let page = deepest((opener.page)()?, false);
        let (path, query, _) = (opener.front)()?;
        let screen = deepest((path, query), true);
        Some(super::super::nav_address::join(
            &with_query(&page.0, &page.1),
            Some(&with_query(&screen.0, &screen.1)),
            None,
        ))
    }

    /// How far the SHOWING navigator chain has resolved toward `full`
    /// (`/path?query`): the deepest active path, and whether it is the
    /// whole of `full` (path and, when the link has one, query).
    ///
    /// [`open_path`] only moves navigators that exist. A navigator that
    /// mounts after the link's commit — inside a lazy chunk, or a region
    /// that waits on data — misses the scoped link path and opens its
    /// configured initial, so one call can stop levels short of the end.
    /// This is how a caller (the robot's `open_link`) finds out, and keeps
    /// routing until the chain reaches the end or stops moving.
    ///
    /// The walk follows what is SHOWN, not every live navigator: starting
    /// at the root(s), the next level is a navigator whose base is the
    /// current level's active path — a navigator kept alive in a hidden
    /// screen (`LazyPersistent`, a stack entry below the top) has a base
    /// no shown screen has, so it never counts. Where several navigators
    /// sit at one level (a navigator inside an index screen shares its
    /// parent's base), the one whose path leads toward `full` wins.
    #[cfg(feature = "robot")]
    pub fn progress(full: &str) -> (String, bool) {
        // The chain runs into the screen a fragment opens, so that is what
        // to reach.
        let fragment = super::super::nav_address::split(full).fragment.and_then(claimant);
        let full = fragment.as_ref().map_or(full, |(_, screen)| screen.screen.as_str());
        let (path, query) = split_query(full);
        let target = url_key(path);
        let navs: Vec<(u64, Rc<LiveNav>)> = LIVE.with(|l| l.borrow().clone());
        let leads_to_target = |active: &str| {
            let a: Vec<&str> = active.split('/').filter(|s| !s.is_empty()).collect();
            let t: Vec<&str> = target.split('/').filter(|s| !s.is_empty()).collect();
            a.len() <= t.len() && a.iter().zip(&t).all(|(x, y)| x == y)
        };
        let mut at = "/".to_string();
        let mut leaf: Option<Rc<LiveNav>> = None;
        let mut visited: Vec<u64> = Vec::new();
        loop {
            let level: Vec<&(u64, Rc<LiveNav>)> = navs
                .iter()
                .filter(|(id, n)| !visited.contains(id) && url_key(&n.base) == at)
                .collect();
            let pick = level
                .iter()
                .filter(|(_, n)| leads_to_target(&n.active_path.peek()))
                .max_by_key(|(_, n)| n.active_path.peek().split('/').filter(|s| !s.is_empty()).count())
                .or_else(|| level.last());
            let Some((id, nav)) = pick else { break };
            visited.push(*id);
            at = url_key(&nav.active_path.peek());
            leaf = Some(nav.clone());
        }
        let complete = at == target
            && (query.is_empty() || leaf.is_some_and(|n| n.active_query.peek() == query));
        (at, complete)
    }
}

/// Native stack transitions — the seam a host uses to drive a real
/// platform navigation container instead of the outlet swap.
///
/// Deliberately shaped like [`url_sync`]: same install-at-boot
/// lifecycle, same `Rc<dyn Any>` node erasure, same "consult if present,
/// behave exactly as before if absent" contract. Both solve the same
/// problem — a capability only some hosts can provide, consulted from a
/// handler that is generic over every host and cannot name their types.
///
/// # Why the stack needs this and the swap does not
///
/// A swap has no depth: "which screen is showing" is the whole story,
/// and `clear_children` + `insert` tells it completely. A stack push and
/// a stack pop produce the *same* outlet content change — the top screen
/// is swapped — and differ only in **direction**. Direction is exactly
/// what `UINavigationController` needs in order to animate, and what the
/// interactive swipe-back gesture needs in order to exist at all. So a
/// single direction-blind reveal cannot be the hook; the five directions
/// of [`Reveal`] are.
///
/// # The two-way contract
///
/// Navigation initiated by the app flows *down*: the handler mutates its
/// `Vec<StackEntry>`, then calls the matching handle fn so the presenter
/// animates. Navigation initiated by the *user* — a completed swipe-back
/// or a system Back press — flows *up*: the native container has already
/// popped, so the presenter calls the closure it was given via
/// [`NativePushHandle::set_user_pop`], which pops the logical stack and
/// republishes state WITHOUT calling back down into the presenter. Going
/// back down on a user-initiated pop would double-pop.
pub mod native_push {
    use super::*;

    /// What a presenter hands back: the content host, the five
    /// direction-tagged reveals the handler drives (and `restack` for what
    /// none of them says), and the reverse channel for a user-initiated
    /// back.
    ///
    /// Every reveal takes the screen node the handler wants visible,
    /// erased to `Rc<dyn Any>` (an `Rc<H::Node>`). A presenter downcasts
    /// to its own node type and ignores anything else.
    pub struct NativePushHandle {
        /// The node the handler should treat as the content host — the
        /// native container the presenter seated inside the outlet.
        pub host: Rc<dyn Any>,
        /// Seat the bottom screen, unanimated.
        pub seat: Rc<dyn Fn(Rc<dyn Any>)>,
        /// Push on top, animated.
        pub push: Rc<dyn Fn(Rc<dyn Any>)>,
        /// Pop the top, animated, revealing the given screen.
        pub pop: Rc<dyn Fn(Rc<dyn Any>)>,
        /// Swap the top for a different screen, keeping the stack below
        /// (Replace). A native container animates it as a navigation
        /// (UIKit plays its push transition). A query-only replace never
        /// reaches the presenter.
        pub replace: Rc<dyn Fn(Rc<dyn Any>)>,
        /// Collapse to a single screen, unanimated (Reset).
        pub reset: Rc<dyn Fn(Rc<dyn Any>)>,
        /// Install the handler's LOGICAL-ONLY pop. The presenter calls
        /// this when the user completed a swipe-back or hit system Back,
        /// i.e. the native stack ALREADY popped. The handler then pops
        /// its `Vec<StackEntry>`, republishes depth/chrome/active_*, and
        /// notifies url-sync — and must NOT call [`Self::pop`] back into
        /// the presenter.
        pub set_user_pop: Rc<dyn Fn(Rc<dyn Fn()>)>,
        /// Allow or deny the platform back affordance (swipe-back, system
        /// Back) for the screen now on top. The handler calls it after
        /// every navigation with the top screen's
        /// [`ScreenBehavior::back_enabled`](crate::prims::ScreenBehavior),
        /// so the presenter only has to apply the flag it is handed.
        pub set_back_enabled: Rc<dyn Fn(bool)>,
        /// Show exactly these screens, bottom first, unanimated. Any of
        /// them may be in the container already, or have been in it
        /// before. Called when a step isn't one of the five moves above: a
        /// breakpoint crossing takes a screen out of the container (it goes
        /// into a surface) or puts it back, and closing a base screen can
        /// uncover several levels at once.
        pub restack: Rc<dyn Fn(Vec<Rc<dyn Any>>)>,
        /// While `Some`, system Back calls it and pops nothing natively: a
        /// surface is open over the container's top screen, and Back is for
        /// the surface. A platform whose back gesture acts on that top
        /// screen itself (iOS) may ignore it, since the handler closes the
        /// surface along with the screen.
        pub set_back_override: Rc<dyn Fn(Option<Rc<dyn Fn()>>)>,
    }

    /// The per-host presenter, installed once at boot.
    pub trait StackPresenter {
        /// One-time setup inside the navigator's outlet, before the
        /// initial screen is seated. Return the handle the stack should
        /// drive, or `None` to decline — declining must leave today's
        /// behavior byte-identical.
        ///
        /// `outlet` is an `Rc<H::Node>` erased to `Rc<dyn Any>`. A
        /// presenter MUST return `None` for a foreign node type: one
        /// presenter is installed per process, but a process can host
        /// more than one backend (a runtime-server sidecar beside the
        /// real one), and attaching to a node it cannot drive would
        /// leave that navigator with no reveal path at all.
        fn attach(&self, outlet: Rc<dyn Any>) -> Option<NativePushHandle>;
    }

    runtime_tls::thread_local! {
        static PRESENTER: RefCell<Option<Rc<dyn StackPresenter>>> =
            const { RefCell::new(None) };
    }

    /// Install the host's stack presenter (idempotent replace). Called
    /// once at boot, BEFORE the app mounts.
    pub fn install_stack_presenter(presenter: Rc<dyn StackPresenter>) {
        PRESENTER.with(|p| *p.borrow_mut() = Some(presenter));
    }

    /// Remove the installed presenter (host teardown / tests).
    pub fn clear_stack_presenter() {
        PRESENTER.with(|p| *p.borrow_mut() = None);
    }

    pub(super) fn presenter() -> Option<Rc<dyn StackPresenter>> {
        PRESENTER.with(|p| p.borrow().clone())
    }
}

use native_push::NativePushHandle;
use url_sync::{CommittedKind, FragmentSource, NavSyncKind, NavSyncRegistration};

/// Which direction a stack reveal is going. A presenter animates on
/// this; the no-presenter path ignores it and performs the same outlet
/// swap for all five (see [`StackShared::reveal`]).
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
enum Reveal {
    /// The bottom screen arriving at mount — never animated.
    Seat,
    Push,
    Pop,
    Replace,
    Reset,
}

/// The per-navigator sync half the dispatch closure and driver share:
/// the service id arrives only after registration (end of mount), while
/// both closures are built earlier — the cell decouples them.
#[derive(Clone, Default)]
struct SyncSlot {
    id: Rc<std::cell::Cell<Option<u64>>>,
}

impl SyncSlot {
    /// Dispatch-time hook. Returns the suppress-after bit (see
    /// [`url_sync::UrlSyncService::before_command`]).
    fn before(&self, cmd: &NavCommand) -> bool {
        match (url_sync::service(), self.id.get()) {
            (Some(svc), Some(id)) => svc.before_command(id, cmd),
            _ => false,
        }
    }

    /// The platform's walk direction for a dispatch [`Self::before`]
    /// reported as the service's echo.
    fn walk(&self) -> url_sync::HistoryWalk {
        match (url_sync::service(), self.id.get()) {
            (Some(svc), Some(_)) => svc.history_walk(),
            _ => url_sync::HistoryWalk::Unknown,
        }
    }

    fn default_address(&self, path: &str, query: &QueryParams, names_default: bool) {
        if let (Some(svc), Some(id)) = (url_sync::service(), self.id.get()) {
            svc.default_address(id, path, query, names_default);
        }
    }

    fn opened(&self, screens: &[String], fragment: &str, source: FragmentSource) {
        if let (Some(svc), Some(id)) = (url_sync::service(), self.id.get()) {
            svc.opened(id, screens, fragment, source);
        }
    }

    /// Commit-time hook (driver).
    fn after(&self, kind: CommittedKind) {
        if let (Some(svc), Some(id)) = (url_sync::service(), self.id.get()) {
            svc.after_commit(id, kind);
        }
    }

    /// Register with the installed service (if any) and arm teardown.
    fn register(&self, reg: NavSyncRegistration) {
        if let Some(svc) = url_sync::service() {
            if let Some(id) = svc.register(reg) {
                self.id.set(Some(id));
                crate::style_attach::on_teardown(move || {
                    if let Some(svc) = url_sync::service() {
                        svc.deregister(id);
                    }
                });
            }
        }
    }
}

// ===========================================================================
// Command channel — queue + tick + driver effect
// ===========================================================================

/// One staged command: the command, the URL-sync suppress-after bit
/// (`SyncSlot`), for an inbound-link navigation the FULL link path the
/// screens it mounts must keep resolving (see [`inbound`]), and how it
/// arrives at its screen ([`Arrival`]).
type Staged = (NavCommand, bool, Option<Rc<str>>, Arrival);

/// How a staged command arrives at its screen, which decides the scroll
/// offset the screen gets (module docs, "Scroll").
#[derive(Clone, Copy, Debug, Default)]
struct Arrival {
    /// It RETURNS to a screen (the navigator going back, or the platform
    /// walking its own history): the screen gets an offset it was left
    /// at instead of starting at the top.
    returning: bool,
    /// The platform's walk direction, when URL sync reported the dispatch
    /// as its echo (`UrlSyncService::history_walk`). A stack reads it to
    /// tell a browser Forward (restore) from a fresh push.
    walk: Option<url_sync::HistoryWalk>,
    /// Swap: the entry of its [`SwapHistory`] the command lands on.
    entry: Option<u64>,
    /// Stack: the next staged command belongs to the same step, and the
    /// driver runs them as one (a `show` is its pops and a replace).
    more: bool,
    /// Stack: the first pop of a step the native container already made.
    popped_natively: bool,
    /// Stack: a push that takes the list's place in the history
    /// (`back_leaves`).
    took_list: bool,
}

/// The handler-safe dispatch half: commands queue here (plain interior
/// state), and the tick signal wakes the driver on the next flush.
struct CommandChannel {
    queue: Rc<RefCell<VecDeque<Staged>>>,
    tick: Signal<u64>,
}

impl CommandChannel {
    /// Stage `cmd`. Safe from event handlers (outside `World::enter`):
    /// the queue is plain interior state and `tick.update` is
    /// handle-routed. Two dispatches in one window compose (tick +2 →
    /// one driver wake draining both, in order).
    fn dispatch(&self, cmd: NavCommand, suppress_sync_after: bool, link: Option<Rc<str>>, arrival: Arrival) {
        // Any navigation supersedes a held launch path (see
        // `inbound::release_launch`).
        inbound::release_launch();
        self.queue.borrow_mut().push_back((cmd, suppress_sync_after, link, arrival));
        self.tick.update(|n| n + 1);
    }
}

/// Rebuild a command's params from its url when they are
/// [`ParamsFromUrl`](crate::prims::ParamsFromUrl) (a remote component's
/// command): match the url against the named screen's pattern and run its
/// own `from_segments`, as a deep link does. The url here is still
/// navigator-relative (before [`compose_url`]).
///
/// `None` when a remote component's command can't be resolved — a screen
/// this navigator doesn't have, or a url its route doesn't match: the
/// remote component and the app disagree, and the command is refused (no
/// navigation), as for an unfilled ref. It came from code the app did not
/// compile, so it must not take the app down.
fn params_from_url(screens: &HashMap<&'static str, NavScreenEntry>, cmd: NavCommand) -> Option<NavCommand> {
    fn resolve(
        screens: &HashMap<&'static str, NavScreenEntry>,
        name: &'static str,
        url: &str,
        params: Box<dyn Any>,
    ) -> Option<Box<dyn Any>> {
        if !params.is::<crate::prims::ParamsFromUrl>() {
            return Some(params);
        }
        let resolved = screens.get(name).map(|entry| {
            match_pattern(split_query(url).0, entry.path).and_then(|segs| (entry.from_segments)(&segs)).ok_or(entry.path)
        });
        match resolved {
            Some(Ok(params)) => Some(params),
            Some(Err(route)) => {
                eprintln!("[remote] navigation refused: `{name}` with url `{url}` doesn't match its route `{route}`");
                None
            }
            None => {
                eprintln!("[remote] navigation refused: this navigator has no screen `{name}`");
                None
            }
        }
    }
    Some(match cmd {
        NavCommand::Push { name, url, params, query } => {
            let params = resolve(screens, name, &url, params)?;
            NavCommand::Push { name, url, params, query }
        }
        NavCommand::Replace { name, url, params, query } => {
            let params = resolve(screens, name, &url, params)?;
            NavCommand::Replace { name, url, params, query }
        }
        NavCommand::Reset { name, url, params, query } => {
            let params = resolve(screens, name, &url, params)?;
            NavCommand::Reset { name, url, params, query }
        }
        NavCommand::Select { name, url, params, query } => {
            let params = resolve(screens, name, &url, params)?;
            NavCommand::Select { name, url, params, query }
        }
        other => other,
    })
}

/// Compose this navigator's base prefix onto a command's
/// (navigator-relative) url.
fn compose_url(base: &str, cmd: NavCommand) -> NavCommand {
    match cmd {
        NavCommand::Push { name, url, params, query } => {
            NavCommand::Push { name, url: join_path(base, &url), params, query }
        }
        NavCommand::Replace { name, url, params, query } => {
            NavCommand::Replace { name, url: join_path(base, &url), params, query }
        }
        NavCommand::Reset { name, url, params, query } => {
            NavCommand::Reset { name, url: join_path(base, &url), params, query }
        }
        NavCommand::Select { name, url, params, query } => {
            NavCommand::Select { name, url: join_path(base, &url), params, query }
        }
        other => other,
    }
}

/// Record a dispatched command in a swap navigator's history: what kind
/// of step it was (`back`: the navigator going back; `walk`: URL sync
/// replaying the platform's own history walk, in that direction), and
/// which entry it lands on. `None` for a command that shows no screen.
fn note_swap_step(
    history: &RefCell<SwapHistory>,
    cmd: &NavCommand,
    back: bool,
    walk: Option<url_sync::HistoryWalk>,
) -> Option<u64> {
    let (step, route, url, query) = match cmd {
        NavCommand::Select { name, url, query, .. } => {
            (walk.map_or(SwapStep::Select, SwapStep::PlatformSelect), *name, url, query)
        }
        NavCommand::Replace { name, url, query, .. } => {
            (if back { SwapStep::Back } else { SwapStep::Replace }, *name, url, query)
        }
        _ => return None,
    };
    let visit = SwapVisit { route, path: split_query(url).0.to_string(), query: query.clone() };
    Some(history.borrow_mut().note(visit, step).entry)
}

/// Mirror a route-carrying command into the active route/path signals
/// BEFORE the handler commits it, so chrome effects and the structural
/// swap land in the same flush. `Pop` carries no route; the driver
/// writes the revealed entry after committing.
fn mirror_command(
    cmd: &NavCommand,
    route: Signal<&'static str>,
    path: Signal<String>,
    query: Signal<QueryParams>,
) {
    match cmd {
        NavCommand::Push { name, url, query: q, .. }
        | NavCommand::Replace { name, url, query: q, .. }
        | NavCommand::Reset { name, url, query: q, .. }
        | NavCommand::Select { name, url, query: q, .. } => {
            route.set(name);
            path.set(url.clone());
            // Published here rather than inside the handlers' commit paths
            // because a navigation to the SAME path with a DIFFERENT query
            // is deliberately not a remount — the swap's `select` and the
            // stack's dedupe both short-circuit on the path key, so this is
            // the only point that observes every navigation. Screens
            // reacting to their state through `SwapNav::query` /
            // `StackNav::query` update; nothing rebuilds.
            query.set(q.clone());
        }
        NavCommand::Pop | NavCommand::Custom(_) => {}
    }
}

/// What [`resolve_initial`] settled on for one navigator's first screen.
struct InitialResolution {
    route: &'static str,
    params: Box<dyn Any>,
    /// The screen's FULL (base-composed, concrete) path.
    path: String,
    query: QueryParams,
    /// The screen came from the COLD-START launch URL, not the live
    /// address bar or the configured initial. Rides out to the URL-sync
    /// registration, which may only synthesize browser-history entries
    /// for a launch resolution — see `NavSyncRegistration::from_launch_url`.
    from_launch_url: bool,
    /// The screen was named by a URL (launch, live address bar, inbound
    /// link) rather than being the configured initial.
    from_url: bool,
    /// An inbound link being committed named it.
    from_link: bool,
}

/// Resolve the initial (route, params, full path) for a navigator from
/// the first URL source that resolves against `base`, falling back to
/// the configured initial. The mirror holds the concrete path, not the
/// route pattern.
///
/// Two sources, in order, because a navigator can mount at two very
/// different moments:
///
/// 1. **The launch slot** ([`peek_initial_path`]) — the cold-start
///    deep link (a pasted link, a reload, a restored tab, an OS deep
///    link, SSR hydration). PEEK, not take: every navigator in the
///    mounting cascade strips its own base off the same launch URL, and
///    the ROOT clears the slot once its subtree is up. One-shot by
///    design — a rebuild an hour later must not reopen the URL the page
///    was *launched* on.
/// 2. **The host's LIVE URL**
///    ([`UrlSyncService::current_url`]) — for a navigator that mounts
///    AFTER boot, when the slot is already empty. A `LazyDisposing`
///    section that is disposed and rebuilt (browser Back into it, an
///    auth-signal remount, any other cause) resolves the address bar as
///    it reads *now*. Without this the rebuilt navigator opens on its
///    configured initial and the URL silently stops describing the
///    screen — the same URL renders two different screens depending on
///    how you arrived.
///
///    Consulted ONLY when the live path extends past `base`: a URL that
///    stops at this navigator's base names nothing for this navigator to
///    decide, so the configured initial stands. That keeps this source to
///    exactly the case it exists for — restoring a slice the URL really
///    does carry — and is why source 1 is not simply re-read from here.
///
/// Both carry the query out alongside the route, so a screen restored
/// from the URL gets exactly the state an in-app navigation would have
/// handed it — the second half of the [`ScreenState`] contract.
///
/// [`ScreenState`]: runtime_shared::primitives::navigator::ScreenState
/// [`UrlSyncService::current_url`]: url_sync::UrlSyncService::current_url
fn resolve_initial(config: &NavConfig, base: &str, place: &NavPlace) -> InitialResolution {
    // Inside an adaptive screen opened from the fragment, the fragment has
    // this navigator's part of the path.
    if place.inside {
        if let Some(hit) = resolve_fragment(config, base) {
            return hit;
        }
    }
    let resolve_from = |raw: Option<String>, from_launch_url: bool| {
        let raw = raw?;
        let (path, query) = split_query(&raw);
        let (route, params, rem) = resolve_entry(&config.screens, base, path)?;
        Some(InitialResolution {
            route,
            params,
            path: consumed_prefix(path, &rem),
            query,
            from_launch_url,
            from_url: true,
            from_link: false,
        })
    };
    let launch = peek_initial_path();
    if let Some(hit) = resolve_from(launch.clone(), true) {
        if launch.is_some_and(|l| url_key(&hit.path) == url_key(split_query(&l).0)) {
            inbound::note_launch_reached();
        }
        return hit;
    }
    // A navigator mounting inside an inbound-link commit (see [`inbound`]):
    // the link names its slice. Gated like the live URL below, for the
    // same reason — a link that stops at this navigator's base leaves the
    // choice to the configured initial.
    if let Some(link) = inbound::pending_link_path() {
        let names_a_screen_below_us = match_prefix(split_query(&link).0, base)
            .is_some_and(|(_, rem)| !rem.is_empty());
        if names_a_screen_below_us {
            if let Some(hit) = resolve_from(Some(link), false) {
                return InitialResolution { from_link: true, ..hit };
            }
        }
    }
    // The launch path the initial mount stopped short of, held by the
    // root on a host with no URL surface ([`inbound::hold_unreached_launch`])
    // — a navigator that mounts once its screen's data loads. Not while a
    // launch is mounting (the slot answers that), and gated like the
    // sources around it. Released once a navigator reaches its end.
    if launch.is_none() {
        if let Some(held) = inbound::held_launch() {
            let held_path = split_query(&held).0.to_string();
            let names_a_screen_below_us =
                match_prefix(&held_path, base).is_some_and(|(_, rem)| !rem.is_empty());
            if names_a_screen_below_us {
                if let Some(hit) = resolve_from(Some(held), false) {
                    if url_key(&hit.path) == url_key(&held_path) {
                        inbound::reach_held_launch();
                    }
                    return hit;
                }
            }
        }
    }
    // Second source, read only when the first missed: the live-URL read
    // is a host call (a `window.location` touch on web), and the launch
    // slot answers every cold mount — the overwhelming majority.
    //
    // Gated on the live path carrying a slice BELOW `base`. When the
    // address bar stops exactly AT this navigator's base, the URL has no
    // opinion about which of THIS navigator's screens to show — the
    // parent consumed all of it — and the configured initial is the
    // answer, same as before the live-URL source existed. Without the
    // gate a nested navigator whose initial is a non-index route would
    // switch to its `""` route the moment a parent pushed the bare base,
    // because an empty relative path matches `""`: a silent change to
    // every such navigator, far outside the deep-URL restoration this
    // source exists for. Pinned by
    // `nested_swap_on_a_non_index_initial_route_keeps_its_initial_at_the_bare_base`.
    if let Some(live) = url_sync::service().and_then(|svc| svc.current_url()) {
        let names_a_screen_below_us = match_prefix(split_query(&live).0, base)
            .is_some_and(|(_, rem)| !rem.is_empty());
        if names_a_screen_below_us {
            if let Some(hit) = resolve_from(Some(live), false) {
                return hit;
            }
        }
    }
    // The configured initial path may itself carry defaults
    // (`initial_path: "/inbox?filter=unread"`).
    let (path, query) = split_query(config.initial_path);
    InitialResolution {
        route: config.initial,
        params: Box::new(()),
        path: join_path(base, path),
        query,
        from_launch_url: false,
        from_url: false,
        from_link: false,
    }
}

/// The fragment of the address a navigator mounting now reads, as written,
/// and where it was read.
fn address_fragment() -> Option<(String, FragmentSource)> {
    use super::nav_address::split;
    let of = |address: &str| split(address).fragment.map(str::to_string);
    if let Some(link) = inbound::pending_link_path() {
        return of(&link).map(|f| (f, FragmentSource::Link));
    }
    let live = || url_sync::service().and_then(|svc| svc.current_fragment());
    if peek_initial_path().is_some() {
        // The launch address: the live one where there is an address bar.
        let fragment = match url_sync::service() {
            Some(_) => live(),
            None => runtime_shared::inbound_link::launch_url().as_deref().and_then(of),
        };
        return fragment.map(|f| (f, FragmentSource::Launch));
    }
    if let Some(held) = inbound::held_launch() {
        return of(&held).map(|f| (f, FragmentSource::Launch));
    }
    live().map(|f| (f, FragmentSource::History))
}

/// A navigator inside an adaptive screen, reading its path from the
/// fragment: `None` when the fragment says nothing below `base`.
fn resolve_fragment(config: &NavConfig, base: &str) -> Option<InitialResolution> {
    let (fragment, source) = address_fragment()?;
    let screen = super::nav_address::screen_of(&fragment)?.screen;
    let (path, query) = split_query(&screen);
    let below = match_prefix(path, base).is_some_and(|(_, rem)| !rem.is_empty());
    if !below {
        return None;
    }
    let (route, params, rem) = resolve_entry(&config.screens, base, path)?;
    Some(InitialResolution {
        route,
        params,
        path: consumed_prefix(path, &rem),
        query,
        from_launch_url: false,
        from_url: true,
        from_link: source == FragmentSource::Link,
    })
}

/// An adaptive screen the address's fragment has a stack open over its
/// page.
struct Claim {
    route: &'static str,
    path: String,
    query: QueryParams,
    /// The fragment as written, and its anchor.
    fragment: String,
    anchor: Option<String>,
    source: FragmentSource,
}

/// The adaptive screen the address's fragment names, when this stack opens
/// it: one of `routes` (the ones it writes in the fragment).
fn claim_fragment(
    screens: &HashMap<&'static str, NavScreenEntry>,
    routes: &HashSet<&'static str>,
    base: &str,
    initial: &str,
) -> Option<Claim> {
    let (fragment, source) = address_fragment()?;
    let read = super::nav_address::screen_of(&fragment)?;
    let (path, query) = split_query(&read.screen);
    let (route, _, rem) = resolve_entry(screens, base, path)?;
    let path = consumed_prefix(path, &rem);
    let root = url_key(&path) == "/" || url_key(&path) == url_key(initial);
    if !routes.contains(route) || root {
        return None;
    }
    let anchor = read.anchor.map(str::to_string);
    Some(Claim { route, path, query, fragment, anchor, source })
}

/// The screens a stack puts over its page for a [`Claim`], until it can.
struct Opening {
    /// `(route, full path, query)`, bottom first.
    over: Vec<(&'static str, String, QueryParams)>,
    fragment: String,
    source: FragmentSource,
}

impl Opening {
    fn paths(&self) -> Vec<String> {
        self.over.iter().map(|(_, path, query)| with_query(path, query)).collect()
    }
}

/// The parents of the screen at full path `path`, bottom first: the
/// registered route matching the longest proper prefix of it, and, while
/// that one is presented too, its own parent. Empty when no route matches a
/// prefix.
fn parents_of(
    screens: &HashMap<&'static str, NavScreenEntry>,
    presented: &HashSet<&'static str>,
    base: &str,
    path: &str,
) -> Vec<(&'static str, Box<dyn Any>, String)> {
    let Some((_, rel)) = match_prefix(path, base) else { return Vec::new() };
    let segments: Vec<&str> = rel.split('/').filter(|s| !s.is_empty()).collect();
    let mut parents = Vec::new();
    for len in (0..segments.len()).rev() {
        let prefix = join_path(base, &segments[..len].join("/"));
        let Some((route, params)) = match_path(screens, base, &prefix) else { continue };
        parents.push((route, params, prefix));
        if !presented.contains(route) {
            break;
        }
    }
    parents.reverse();
    parents
}

/// Trailing-slash-tolerant URL key (`/docs` == `/docs/`) — the swap
/// cache key normalizer (matches the substrate URL layer's tolerance).
/// The screen a navigator being mounted sits in, captured at mount for
/// every screen it will show (`ScreenNav::is_shown` asks it too). Read
/// once here rather than at each later screen realize, before this
/// navigator's own screens provide a `ScreenNav` of their own.
/// Whether a navigator-relative link URL names the screen this navigator
/// shows now (path and query). An anchored route link to it only scrolls:
/// a stack would otherwise push a second copy of the screen.
fn showing(base: String, active_path: Signal<String>, active_query: Signal<QueryParams>) -> impl Fn(&str) -> bool {
    move |url| {
        let (path, query) = split_query(url);
        url_key(&join_path(&base, path)) == url_key(&active_path.peek()) && query == active_query.peek()
    }
}

/// Move the app to `url`, an app path (`/about`, `/items/4?tab=notes`,
/// `/about#team`, or `#team` for this page). The live navigators go where
/// the same link arriving from outside would take them: each navigator
/// whose slice of the path changed moves with its forward verb (a swap
/// selects, a stack pushes), and a navigator whose slice is unchanged
/// stays put.
///
/// A `#fragment` names an in-page anchor (`view(anchor = …)`): once the
/// screen shows and has been laid out, its nearest vertical scroller moves
/// so the anchor sits at the top, less `scroll_padding_top` and
/// `scroll_margin_top`. On web the address bar keeps the fragment. When
/// the path is the screen already showing, nothing navigates and it only
/// scrolls.
///
/// Returns whether a navigator took the path (or, for `#name` alone,
/// `true`). Staged like every navigation: it commits on the world's next
/// flush, which a framework-wrapped handler runs for you.
pub fn navigate(url: &str) -> bool {
    inbound::open_path(url)
}

fn enclosing_screen() -> Option<crate::prims::ScreenNav> {
    runtime_world::inject::<crate::prims::ScreenNav>().filter(|n| n.active_route.is_alive())
}

fn url_key(url: &str) -> String {
    let t = url.trim_end_matches('/');
    if t.is_empty() {
        "/".to_string()
    } else {
        t.to_string()
    }
}

// ===========================================================================
// swap_navigator
// ===========================================================================

/// Shared per-swap-navigator state. Owned by the driver effect's closure
/// (plus any `NavHandle`/`on_select` clones), which the navigator's
/// `Realized` owns — dropping the navigator drops this, which drops
/// every cached screen's `Realized` (cleanups fire). No keepalive
/// effect, no `release_navigator` cycle-break: there is no backend-held
/// handler map to cycle through.
struct SwapShared<H: NavCaps + 'static> {
    backend: Rc<RefCell<H>>,
    registry: Rc<Registry<H>>,
    screens: Rc<HashMap<&'static str, NavScreenEntry>>,
    outlet: RefCell<Option<H::Node>>,
    /// The context frame screens build in: the outlet's (see
    /// [`OUTLET_FRAME`]). `None` until the layout is built, or when the
    /// layout has no outlet.
    outlet_frame: RefCell<Option<runtime_world::ContextFrame>>,
    /// Where screens register in the robot's tree: the outlet's position
    /// (see [`OUTLET_ROBOT`]). `None` until the layout is built.
    #[cfg(feature = "robot")]
    robot_at: RefCell<Option<crate::robot::CapturedParent>>,
    /// Mounted screens keyed by normalized URL — NOT route name: a
    /// parameterized route funnels many screens through one name;
    /// name-keying made same-route selects no-ops and served entry A's
    /// cached screen for entry B (the docs-app catalog bug).
    mounted: RefCell<HashMap<String, LiveScreen<H::Node>>>,
    /// Currently shown `(route name, normalized url)`.
    active: RefCell<Option<(&'static str, String)>>,
    mount_policy: MountPolicy,
    place: NavPlace,
    base: String,
    /// The route mirror, captured for `ScreenNav` provision at screen
    /// mount (the dispatch closure owns the write side).
    active_route: Signal<&'static str>,
    /// The path mirror, captured the same way: a screen is on show while
    /// it equals the screen's own path.
    active_path: Signal<String>,
    /// The query mirror, captured the same way.
    active_query: Signal<QueryParams>,
    /// The screen this navigator is mounted in, if any. See
    /// [`enclosing_screen`].
    enclosing: Option<crate::prims::ScreenNav>,
    /// The ambient route-link seam provided around every screen build
    /// (this navigator's `Select` dispatch). A cell because the
    /// activator closes over `dispatch`, which is built AFTER `shared`
    /// (the robot registration in between needs `shared`); filled
    /// before anything can select.
    link_activator: RefCell<Option<LinkActivator>>,
    /// The scroll surface around the outlet (`nav_scroll`).
    scroll: NavScroll,
    /// The offset each screen was left at, by normalized URL: what an
    /// app selection of a kept screen restores (a tab comes back where it
    /// was), and what a return falls back to when its history entry has
    /// no offset of its own.
    scroll_left_at: RefCell<HashMap<String, (f32, f32)>>,
    /// The history entry the outlet shows (`swap_history`): the entry a
    /// commit records the outgoing screen's offset on.
    shown_entry: std::cell::Cell<u64>,
    /// The navigator's history, holding each entry's offset.
    history: Rc<RefCell<SwapHistory>>,
}

impl<H: NavCaps + 'static> SwapShared<H> {
    /// The place of the screen of route `name`.
    fn screen_place(&self, name: &str) -> NavPlace {
        let mut place = self.place.clone();
        place.param_rooted = self.screens.get(name).is_some_and(|e| self.place.begins_with_param(&self.base, e.path));
        place
    }

    /// This navigator's link activator (filled at mount, module docs).
    fn activator(&self) -> LinkActivator {
        self.link_activator
            .borrow()
            .clone()
            .expect("navigator: link activator installed before any screen mounts")
    }

    /// Insert `node` as the outlet's sole child (clearing the prior
    /// screen's node — its `Realized` survives in `mounted` for
    /// persistent policies).
    fn show_in_outlet(&self, node: &H::Node) {
        if let Some(outlet) = self.outlet.borrow().clone() {
            let mut b = self.backend.borrow_mut();
            b.clear_children(&outlet);
            let mut parent = outlet;
            b.insert(&mut parent, node.clone());
        }
    }

    /// Resolve the screen for `name` (reuse the cached `Realized` for
    /// persistent policies — the route builder is NOT re-run — else
    /// mount fresh) and show it. `LazyDisposing` drops the
    /// previously-active screen's `Realized` first.
    ///
    /// Scroll: the offset the outgoing screen is at is remembered on the
    /// history entry it showed, and for its URL. A `returning` step gives
    /// the incoming screen the offset its own entry was left at (falling
    /// back to its URL's); a kept (cached) screen shown again by the app
    /// gets its URL's; anything else starts at the top.
    fn select(
        &self,
        name: &'static str,
        url: &str,
        params: Box<dyn Any>,
        query: QueryParams,
        arrival: Arrival,
    ) {
        let key = url_key(url);
        // The entry the outlet showed until now, and the one it shows
        // from here (also when the screen stays: the history may have
        // moved to another entry for the same URL).
        let left_entry = match arrival.entry {
            Some(entry) => self.shown_entry.replace(entry),
            None => self.shown_entry.get(),
        };
        // Already showing this exact URL — no-op. URL (not route-name)
        // comparison is what makes parameterized routes swap.
        if self
            .active
            .borrow()
            .as_ref()
            .is_some_and(|(_, active_url)| *active_url == key)
        {
            return;
        }

        // Read while the outlet still shows the screen being left.
        let leaving = self.active.borrow().as_ref().map(|(_, u)| u.clone());
        if let Some(at) = self.scroll.offset() {
            self.history.borrow_mut().set_scroll(left_entry, at);
            if let Some(left) = leaving {
                self.scroll_left_at.borrow_mut().insert(left, at);
            }
        }

        if self.mount_policy == MountPolicy::LazyDisposing {
            // Take the evicted screen OUT of the map and end every
            // borrow before dropping it: the drop runs author cleanups
            // that may navigate (re-entering these cells). A re-entrant
            // navigation only stages a command (the driver picks it up
            // next round), but the borrow hygiene is kept anyway —
            // cleanups can also read state.
            let prev_key = self.active.borrow().as_ref().map(|(_, u)| u.clone());
            let evicted = prev_key.and_then(|k| self.mounted.borrow_mut().remove(&k));
            // Screen teardown: effects die, cleanups fire — and the host
            // frees whatever it kept for the subtree. This is the ONLY
            // unambiguous "really gone" for a swap screen; the
            // `clear_children` that detached it is also what a
            // `LazyPersistent` switch-away does.
            release_and_drop(&self.backend, evicted);
        }

        let cached = self.mounted.borrow().get(&key).map(|live| {
            // Shown again without a rebuild: its page metadata goes back
            // on top, or the screen switched away from keeps the title.
            live.meta.raise();
            live.node.clone()
        });
        let kept = cached.is_some();
        let node = if let Some(n) = cached {
            n
        } else {
            let _enclosing = self.scroll.enclose_screen();
            let live = at_outlet(
                #[cfg(feature = "robot")]
                &self.robot_at,
                || {
                    realize_screen(
                        &self.backend,
                        &self.registry,
                        &self.screens,
                        &key,
                        self.active_route,
                        self.active_path,
                        self.active_query,
                        self.enclosing.clone(),
                        &self.activator(),
                        name,
                        params,
                        query,
                        None,
                        self.outlet_frame.borrow().clone(),
                        None,
                        self.screen_place(name),
                    )
                },
            );
            let node = live.node.clone();
            self.mounted.borrow_mut().insert(key.clone(), live);
            node
        };
        self.show_in_outlet(&node);
        let by_url = || self.scroll_left_at.borrow().get(&key).copied();
        let to = if arrival.returning {
            let by_entry = arrival.entry.and_then(|e| self.history.borrow().scroll_of(e));
            by_entry.or_else(by_url).unwrap_or((0.0, 0.0))
        } else if kept {
            by_url().unwrap_or((0.0, 0.0))
        } else {
            (0.0, 0.0)
        };
        *self.active.borrow_mut() = Some((name, key));
        self.scroll.scroll_to(to);
    }
}

/// Mount a `swap_navigator` (one handler, all backends). See the
/// module docs for the mount-order contract.
pub fn mount_swap_navigator<H: NavCaps + 'static>(
    cx: &mut MountCx<'_, H>,
    prim: SwapNavigatorPrim,
    _children: Vec<Element>,
) -> H::Node {
    let backend = cx.backend().clone();
    let registry = cx.registry().clone();
    let base = current_nav_base();
    let place = NavPlace::enter();

    // Root container + fill-the-container default (a bare root hugs
    // content, collapsing a viewport-height app). The author's style is
    // attached later, onto the same node, so it overrides this.
    let root = backend.borrow_mut().create_view(&prim.a11y);
    backend.borrow_mut().apply_style(&root, &navigator_fill_rules());
    // Identity registration (robot builds): the navigator surfaces as an
    // `ElementKind::Navigator` element; its layout registers under it.
    // Every screen registers where the layout put the outlet (`at_outlet`).
    #[cfg(feature = "robot")]
    let robot_reg = crate::robot::register_mount(
        &backend,
        &root,
        crate::robot::ElementKind::Navigator,
        None,
        None,
        None,
        crate::robot::MountActions::default(),
    );

    // SSG route discovery (`backend_ssr::render_all`): publish this
    // navigator's screen path patterns to the shared route collector, so
    // the crawl harvests nested navigators' routes as their parent screen
    // mounts.
    // No-op when no collector is enabled (live backends).
    record_route_paths(prim.config.screens.values().map(|e| e.path));

    // Resolve the initial BEFORE creating the nav-state signals so a
    // cold-start deep link is their *committed* initial value (writes
    // stage; creating-then-setting would leave chrome's first build
    // reading the configured initial).
    let InitialResolution {
        route: initial_route,
        params: initial_params,
        path: initial_path,
        query: initial_query,
        from_launch_url,
        from_url: _,
        from_link,
    } = resolve_initial(&prim.config, &base, &place);
    // The CONFIGURED initial's full path (vs the resolved, possibly
    // deep-linked `initial_path`) — the URL-sync registration needs both.
    let initial_cfg_full = join_path(&base, split_query(prim.config.initial_path).0);

    // Nav-state mirror. Created inside the handler ⇒ collected into the
    // navigator's Realized ⇒ freed exactly at navigator teardown, so the
    // signals can't be used after their scope drops (a QuillEMR crash
    // when the ownership was arranged by hand).
    let active_route = signal(initial_route);
    let active_path = signal(initial_path.clone());
    let active_query = signal(initial_query.clone());
    // The history (`swap_history`). Back walks it only with the opt-in
    // `back_history`; without it the swap keeps tab semantics (Back
    // walks nothing) and the record, capped, only gives each entry the
    // platform walks back or forward to its own scroll offset.
    let back_history = prim.back_history;
    let history: Rc<RefCell<SwapHistory>> = {
        let first = SwapVisit { route: initial_route, path: initial_path.clone(), query: initial_query.clone() };
        Rc::new(RefCell::new(if back_history { SwapHistory::new(first) } else { SwapHistory::capped(first) }))
    };
    let can_go_back = signal(false);

    let shared = Rc::new(SwapShared {
        backend: backend.clone(),
        registry,
        screens: Rc::new(prim.config.screens),
        outlet: RefCell::new(None),
        outlet_frame: RefCell::new(None),
        #[cfg(feature = "robot")]
        robot_at: RefCell::new(None),
        mounted: RefCell::new(HashMap::new()),
        active: RefCell::new(None),
        mount_policy: prim.mount_policy,
        place: place.clone(),
        base: base.clone(),
        active_route,
        active_path,
        active_query,
        enclosing: enclosing_screen(),
        link_activator: RefCell::new(None),
        scroll: NavScroll::new(prim.scroll_restoration),
        scroll_left_at: RefCell::new(HashMap::new()),
        shown_entry: std::cell::Cell::new(history.borrow().current_entry()),
        history: history.clone(),
    });

    // Robot nav registry: snapshot closure over the mirror signals + a
    // Weak of the shared state (liveness gate: a dead `Weak` prunes the
    // entry); deregistration rides a teardown probe owned by
    // the navigator's Realized. A swap navigator is depth-less: depth 1,
    // no back, stack = its single active entry — unless it keeps a back
    // history, which is then its stack.
    #[cfg(feature = "robot")]
    let nav_id = {
        let weak = Rc::downgrade(&shared);
        let base = base.clone();
        let snapshot_history = history.clone();
        let tree_id = *place.tree.last().expect("this navigator's own");
        let nav_id = crate::robot::register_navigator(
            // Presentation label: the SDK supplies its presentation type
            // name; bare vocabulary mounts fall back to the builder name.
            prim.nav_label.unwrap_or("swap_navigator"),
            Some(robot_reg.id().0),
            Rc::new(move || {
                let _live = weak.upgrade()?;
                let route = active_route.peek().to_string();
                let path = active_path.peek();
                let stack: Vec<(String, String)> = if back_history {
                    snapshot_history.borrow().visits().map(|v| (v.route.to_string(), v.path.clone())).collect()
                } else {
                    vec![(route.clone(), path.clone())]
                };
                let href = inbound::address_of(tree_id).unwrap_or_else(|| with_query(&path, &active_query.peek()));
                Some(crate::robot::NavSnapshotData {
                    href,
                    active_route: route,
                    active_path: path,
                    query: active_query.peek(),
                    depth: stack.len(),
                    can_go_back: stack.len() > 1,
                    base: base.clone(),
                    visible: vec![active_path.peek()],
                    stack,
                })
            }),
        );
        crate::style_attach::on_teardown(move || {
            crate::robot::deregister_navigator(nav_id);
        });
        nav_id
    };

    let channel = Rc::new(CommandChannel {
        queue: Rc::new(RefCell::new(VecDeque::new())),
        tick: signal(0u64),
    });

    // The handler-safe dispatch: compose base, pre-write the mirror,
    // URL-sync before-hook (history write), queue for the driver.
    let sync = SyncSlot::default();
    // `dispatch_linked` additionally carries an inbound link's full path
    // through to the driver (see [`inbound`]); every other caller rides
    // `dispatch`, which carries none.
    let dispatch_linked: Rc<dyn Fn(NavCommand, Option<Rc<str>>)> = {
        let channel = channel.clone();
        let base = base.clone();
        let sync = sync.clone();
        let screens = shared.screens.clone();
        let history = history.clone();
        Rc::new(move |cmd, link| {
            // A navigation with a fragment arms its anchor; any other
            // supersedes an armed one (`nav_anchor`).
            super::nav_anchor::note_dispatch();
            // Last-driven navigator = the inspector's "current".
            #[cfg(feature = "robot")]
            crate::robot::mark_active_navigator(nav_id);
            // Back, on a navigator keeping a back history: show the newest
            // entry. A `Replace`, so on web the address bar swaps in place
            // rather than growing a forward entry. Without a back history
            // (or with none left) a `Pop` reaches the driver, which
            // ignores it.
            let (cmd, back) = match cmd {
                NavCommand::Pop if back_history => {
                    let Some(to) = history.borrow().back_target() else { return };
                    let url = match_prefix(&to.path, &base).map(|(_, rel)| rel).unwrap_or_else(|| to.path.clone());
                    let params: Box<dyn Any> = Box::new(crate::prims::ParamsFromUrl);
                    (NavCommand::Replace { name: to.route, url, params, query: to.query }, true)
                }
                cmd => (cmd, false),
            };
            let Some(cmd) = params_from_url(&screens, cmd) else { return };
            let cmd = compose_url(&base, cmd);
            mirror_command(&cmd, active_route, active_path, active_query);
            let suppress = sync.before(&cmd);
            let walk = suppress.then(|| sync.walk());
            let entry = note_swap_step(&history, &cmd, back, walk);
            can_go_back.set(back_history && history.borrow().can_go_back());
            // Going back, or the platform replaying its own history (web
            // Back/Forward through URL sync), returns to a screen.
            channel.dispatch(cmd, suppress, link, Arrival { returning: back || suppress, walk, entry, ..Arrival::default() });
        })
    };
    let dispatch: Rc<dyn Fn(NavCommand)> = {
        let dispatch_linked = dispatch_linked.clone();
        Rc::new(move |cmd| dispatch_linked(cmd, None))
    };

    // Route links inside this navigator's screens/chrome Select ("links
    // switch, never push"). Handler-safe: rides the staged
    // dispatch.
    let link_activator = {
        let dispatch = dispatch.clone();
        LinkActivator::new(move |name, url, params| {
            // A link may target a route whose pattern carries default query
            // params; split them out so routing never sees the `?`.
            let (path, query) = split_query(&url);
            dispatch(NavCommand::Select { name, url: path.to_string(), params, query });
        })
        .with_showing(showing(base.clone(), active_path, active_query))
    };
    *shared.link_activator.borrow_mut() = Some(link_activator.clone());

    // Robot control: a swap navigator has one verb — select — so every
    // path-carrying action selects, and there is nothing to pop.
    #[cfg(feature = "robot")]
    {
        let dispatch = dispatch.clone();
        let screens = shared.screens.clone();
        let base = base.clone();
        crate::robot::set_navigator_control(
            nav_id,
            Rc::new(move |action| {
                use crate::robot::NavAction;
                let path = match action {
                    NavAction::Push(p) | NavAction::Replace(p) | NavAction::Reset(p) => p,
                    NavAction::Pop if can_go_back.peek() => {
                        dispatch(NavCommand::Pop);
                        return Ok(());
                    }
                    NavAction::Pop => {
                        return Err(
                            "this swap navigator has nothing to go back to (no back_history, or none left)"
                                .to_string(),
                        )
                    }
                };
                let (name, url, params, query) = robot_resolve(&screens, &base, &path)?;
                dispatch(NavCommand::Select { name, url, params, query });
                Ok(())
            }),
        );
    }

    // Driver effect: drains the queue inside the flush (module docs).
    // Owned by the navigator's Realized via the ambient collector.
    {
        let shared = shared.clone();
        let queue = channel.queue.clone();
        let tick = channel.tick;
        let sync = sync.clone();
        let _driver = effect(move || {
            let _ = tick.get(); // subscribe; first run sees an empty queue
            loop {
                let next = queue.borrow_mut().pop_front();
                let Some((cmd, suppress_sync, link, arrival)) = next else { break };
                let kind = CommittedKind::of(&cmd);
                // Screens this commit mounts resolve the rest of an
                // inbound link from here (restored at the end of the
                // iteration — the commit is synchronous).
                let _link = link.map(inbound::LinkPathGuard::set);
                match cmd {
                    // `Replace` shows a screen as `Select` does; the two
                    // differ only in history, which the URL-sync service
                    // decides from the command (replace, not push). Dropping
                    // it left the route mirror on the new screen over the old
                    // one (a redirect from an alias screen showed nothing).
                    NavCommand::Select { name, url, params, query }
                    | NavCommand::Replace { name, url, params, query } => {
                        shared.select(name, &url, params, query, arrival);
                    }
                    // Swap navigators have no stack; the other stack verbs
                    // are ignored, never a panic (a tab handler sending one
                    // must not crash the app).
                    _ => {}
                }
                if !suppress_sync {
                    sync.after(kind);
                }
            }
            // Centralized post-navigation layout guarantee.
            H::schedule_layout_pass();
            shared.scroll.after_layout::<H>();
            // After the restore above: an anchor named by the navigation
            // is the newer intent (`nav_anchor`).
            super::nav_anchor::after_commit::<H>();
        });
    }

    if let Some(style) = prim.style {
        attach_style(&backend, &root, style);
    }
    if let Some(fill) = prim.on_handle {
        fill(NavHandle::new(dispatch.clone()));
    }

    // Author layout (or a bare outlet). Built synchronously — the mount
    // contract has no borrow window to defer around — inside the
    // navigator's Realized collector, so author `effect()`s in chrome are
    // owned by the navigator. `SwapNav` is provided into the world
    // context for `inject` (ownership below).
    let on_select: Rc<dyn Fn(&'static str)> = {
        let dispatch = dispatch.clone();
        let select_args = prim.select_args;
        Rc::new(move |name| {
            // Build the route's REAL url + typed params (recorded by the
            // builder) — `None` ⇒ unregistered or needs path params a
            // bare name can't supply; ignore rather than panic (chrome
            // taps must not crash; use `NavHandle::select` for
            // typed-param routes).
            let Some((url, params)) = select_args.get(name).and_then(|build| build()) else {
                return;
            };
            let (path, query) = split_query(&url);
            dispatch(NavCommand::Select { name, url: path.to_string(), params, query });
        })
    };
    // Owned by the navigator's own mount scope — this handler runs inside
    // the navigator's `Realized` collector, so the entry is retracted
    // when the navigator unmounts. That is the lifetime the contents
    // demand (`SwapNav` carries this navigator's `active_route` /
    // `active_path`), and it keeps the context resolvable for chrome that
    // rebuilds reactively after mount. Don't use a save/restore-`prev`
    // idiom here: it leaves the entry published FOREVER at the top level,
    // so a destroyed navigator's signals stay reachable through `inject`.
    let back: Rc<dyn Fn()> = {
        let dispatch = dispatch.clone();
        Rc::new(move || dispatch(NavCommand::Pop))
    };
    provide(SwapNav { active_route, active_path, query: active_query, on_select, can_go_back, back });
    // The platform's Back (Android's button and gesture, the desktop back
    // shortcut — `runtime_shared::system_back`) takes the history as a
    // navigator handler, ahead of the app's `on_back` handlers, while
    // there is somewhere to go back to: with nothing behind, no handler,
    // so Back passes on and an Android app keeps its predictive
    // back-to-home.
    if back_history {
        let guard: Rc<RefCell<Option<runtime_shared::system_back::BackHandler>>> = Rc::default();
        let held = guard.clone();
        let dispatch = dispatch.clone();
        let history = Rc::downgrade(&history);
        let enclosing = enclosing_screen();
        let _back = effect(move || {
            if !can_go_back.get() {
                drop(held.borrow_mut().take());
                return;
            }
            if held.borrow().is_some() {
                return;
            }
            let (dispatch, history, enclosing) = (dispatch.clone(), history.clone(), enclosing.clone());
            let handler = runtime_shared::system_back::add_navigator_handler(move || {
                use runtime_shared::system_back::BackOutcome;
                // Something is in front of the screen this sits in, so Back
                // is that one's (`StackBackFallback::sync`).
                if enclosing.as_ref().is_some_and(|e| !e.is_front_untracked()) {
                    return BackOutcome::Default;
                }
                match history.upgrade() {
                    Some(h) if h.borrow().can_go_back() => {
                        dispatch(NavCommand::Pop);
                        BackOutcome::Consume
                    }
                    _ => BackOutcome::Default,
                }
            });
            *held.borrow_mut() = Some(handler);
        });
        crate::style_attach::on_teardown(move || drop(guard.borrow_mut().take()));
    }
    // Chrome links target this navigator too (a nav bar of
    // `link(route = …)`s) — same ownership.
    provide(link_activator.clone());
    // Root navigator: the launch path is for the screens' navigators, not
    // for one in the chrome (which never sat on the path) — hide it while
    // the layout builds.
    let launch = base.is_empty().then(|| {
        let launch = peek_initial_path();
        set_initial_path(None);
        launch
    });
    // Under SSR hydration the server document nests the initial screen
    // inside the outlet, which the layout adopts first: reserve the
    // outlet's subtree for the screen build below. See
    // `LifecycleOps::hydrate_nav_outlet_reserve`.
    backend.borrow_mut().hydrate_nav_outlet_reserve(&root, &base);
    let guard = OutletCaptureGuard::<H::Node>::push();
    // `unanchored` for the same reason `realize_screen`'s body build is
    // (module docs): the author's chrome closure is a BUILD, and its
    // teardowns belong to this handler's collector — the navigator's
    // `Realized` — not to whichever effect mounted the navigator. It runs
    // here rather than inside `realize_detached`'s producer because the
    // outlet-capture guard has to bracket the element construction.
    let layout_element = runtime_world::unanchored(|| match &prim.layout {
        Some(f) => f(),
        None => crate::builders::navigator_outlet().build(),
    });
    let (layout_root, chrome) = cx.realize_detached(layout_element);
    #[cfg(feature = "robot")]
    let outlet_robot = guard.robot_position();
    let around_outlet = guard.scroll_target();
    let outlet_content = guard.scroll_content();
    *shared.outlet_frame.borrow_mut() = guard.outlet_frame();
    let outlet = guard.take();
    shared.scroll.seat(around_outlet, outlet_content, || outlet_surface(&backend, outlet.clone()));
    debug_assert!(
        outlet.is_some(),
        "swap_navigator: the author layout must splat `navigator_outlet()` exactly once — \
         no outlet was found in the built layout"
    );
    // SSR: stamp the outlet with the hydration marker so the client can
    // steer its adoption cursor (see `hydrate_nav_screen_begin` above).
    if let Some(outlet) = &outlet {
        backend.borrow_mut().annotate_nav_outlet(outlet, &base);
    }

    // Retain the chrome subtree for the navigator's lifetime. Riding on
    // `shared` (which the driver effect owns) keeps teardown one drop.
    {
        let mut parent = root.clone();
        backend.borrow_mut().insert(&mut parent, layout_root);
    }
    *shared.outlet.borrow_mut() = outlet;
    #[cfg(feature = "robot")]
    {
        *shared.robot_at.borrow_mut() = outlet_robot;
    }
    if let Some(launch) = launch {
        set_initial_path(launch);
    }

    // Initial screen — built AFTER the layout, in the outlet's context
    // frame, so it injects what the layout provides (and this
    // navigator's `SwapNav`). The begin/end pair steers the hydration
    // cursor into the outlet the layout reserved and back. See
    // `LifecycleOps::hydrate_nav_screen_begin`.
    backend.borrow_mut().hydrate_nav_screen_begin(&root, &base);
    let enclosing_scroll = shared.scroll.enclose_screen();
    let initial = at_outlet(
        #[cfg(feature = "robot")]
        &shared.robot_at,
        || {
            realize_screen(
                &shared.backend,
                &shared.registry,
                &shared.screens,
                &initial_path,
                active_route,
                active_path,
                active_query,
                shared.enclosing.clone(),
                &link_activator,
                initial_route,
                initial_params,
                initial_query,
                None,
                shared.outlet_frame.borrow().clone(),
                None,
                shared.screen_place(initial_route),
            )
        },
    );
    drop(enclosing_scroll);
    backend.borrow_mut().hydrate_nav_screen_end();
    // Root navigator: the nested subtree mounted synchronously above, so
    // every nested navigator already peeked the launch URL. Clear the
    // slot so a later rebuild isn't poisoned — holding the path for the
    // navigators that mount later where no address bar can serve them.
    if base.is_empty() {
        inbound::hold_unreached_launch(peek_initial_path());
        set_initial_path(None);
    }

    // Seat the initial screen: cache under the RESOLVED url (deep-link
    // aware) and show it.
    let key = url_key(&initial_path);
    shared.show_in_outlet(&initial.node);
    shared.mounted.borrow_mut().insert(key.clone(), initial);
    *shared.active.borrow_mut() = Some((initial_route, key));

    // URL sync: register with the host's service (no-op when none is
    // installed — non-URL platforms). After seat, so the registration's
    // committed state (active path, outlet) is real.
    {
        let resolve = {
            let screens = shared.screens.clone();
            let base = base.clone();
            Rc::new(move |path: &str| resolve_entry(&screens, &base, path))
                as Rc<dyn Fn(&str) -> Option<(&'static str, Box<dyn Any>, String)>>
        };
        let outlet_erased: Rc<dyn Any> = match shared.outlet.borrow().clone() {
            Some(node) => Rc::new(node),
            None => Rc::new(()),
        };
        inbound::register(inbound::LiveNav {
            base: base.clone(),
            kind: NavSyncKind::Swap,
            resolve: resolve.clone(),
            active_path,
            active_query,
            dispatch: dispatch_linked.clone(),
            tree: place.tree.clone(),
            inside: place.inside,
            in_fragment: Rc::new(|_| false),
            front: {
                let inside = place.inside;
                Rc::new(move || active_path.is_alive().then(|| (active_path.peek(), active_query.peek(), inside)))
            },
            page: Rc::new(move || active_path.is_alive().then(|| (active_path.peek(), active_query.peek()))),
            open_over: None,
        });
        sync.register(NavSyncRegistration {
            kind: NavSyncKind::Swap,
            base: base.clone(),
            initial_full_path: initial_cfg_full,
            active_path: initial_path.clone(),
            seeded_paths: vec![with_query(&initial_path, &active_query.peek())],
            depth: 1,
            from_launch_url,
            resolve_entry: resolve,
            dispatch: dispatch.clone(),
            outlet: outlet_erased,
            tree: place.tree.clone(),
            inside: place.inside,
            in_fragment: Rc::new(|_| false),
            default_detail: None,
            from_link,
        });
    }

    // The chrome Realized must live as long as the navigator: park it on
    // a teardown probe owned by the navigator's Realized.
    crate::style_attach::on_teardown(move || drop(chrome));

    root
}

// ===========================================================================
// stack_navigator
// ===========================================================================

/// One back-stack entry. `live: None` is a **cold** entry — a screen the
/// stack knows by URL only (covered under `Rebuild`, or a deep-link
/// parent never actually visited) that `materialize_top` re-mounts from
/// its URL when a pop reveals it.
struct StackEntry<N> {
    route: &'static str,
    path: String,
    /// The navigation's query params, kept so a cold re-mount seeds the
    /// screen with the same state a live mount did.
    query: QueryParams,
    live: Option<LiveScreen<N>>,
    /// The scroll offset this screen was covered at, restored when a pop
    /// reveals it again (`nav_scroll`).
    scroll: (f32, f32),
    /// The params it was opened with, until it first mounts. `None` for a
    /// cold entry: its URL has them.
    params: Option<Box<dyn Any>>,
    /// What stays with the entry while its screen moves between outlets.
    /// `None` on a stack that presents nothing.
    seat: Option<Rc<ScreenSeat>>,
    /// What had keyboard focus before this entry opened a surface
    /// (`PortalOps::save_focus`).
    return_focus: Option<Box<dyn Any>>,
    /// The default detail, showing: the last entry of the stack, which
    /// nothing that counts, lists or publishes the stack includes.
    default: bool,
    /// This screen has been the default detail, so it stays mounted while
    /// its list is on the stack.
    from_default: bool,
    /// Opened over the default with `back_leaves`: it has the list's place
    /// in the browser history.
    took_list: bool,
    /// The platform's history has an entry below this one, so URL sync can
    /// take it off with a pop.
    history_below: bool,
}

impl<N> StackEntry<N> {
    /// Whether this is the screen `route` at `path`: going there again only
    /// changes its query.
    fn shows(&self, route: &str, path: &str) -> bool {
        self.route == route && self.path == path
    }
}

/// A stack without a native presenter taking the system Back through the
/// app-level handlers (`runtime_shared::system_back`). See the
/// screen-behavior effect in `mount_stack_navigator`.
struct StackBackFallback<H: NavCaps + 'static> {
    /// The front screen locks Back (`ScreenBehavior::back_enabled == false`).
    locked: Rc<std::cell::Cell<bool>>,
    /// The registered handler, `Some` while the top is locked or pushed.
    guard: Rc<RefCell<Option<runtime_shared::system_back::BackHandler>>>,
    /// Weak: the handler must not keep the navigator alive.
    shared: std::rc::Weak<StackShared<H>>,
    dispatch: Rc<dyn Fn(NavCommand)>,
}

impl<H: NavCaps + 'static> StackBackFallback<H> {
    /// Re-evaluate after a publish: hold a handler exactly while Back has
    /// something to do here (keep a locked top, or pop a pushed screen).
    /// An existing handler is kept rather than re-registered, so a nested
    /// stack registered later stays ahead of it (handlers run newest
    /// first).
    fn sync(&self, back_enabled: bool) {
        use runtime_shared::system_back::{add_navigator_handler, BackOutcome};
        self.locked.set(!back_enabled);
        let steps = self.shared.upgrade().map(|s| s.back_steps()).unwrap_or(0);
        let needed = !back_enabled || steps > 0;
        if !needed {
            drop(self.guard.borrow_mut().take());
            return;
        }
        if self.guard.borrow().is_some() {
            return;
        }
        let locked = self.locked.clone();
        let shared = self.shared.clone();
        let dispatch = self.dispatch.clone();
        let handler = add_navigator_handler(move || {
            let Some(shared) = shared.upgrade() else { return BackOutcome::Default };
            // This stack sits in a screen that something else is in front
            // of: a surface over it, or the next screen. Back is theirs,
            // though this handler is newer.
            if shared.enclosing.as_ref().is_some_and(|e| !e.is_front_untracked()) {
                return BackOutcome::Default;
            }
            if locked.get() {
                return BackOutcome::Consume;
            }
            match shared.back_steps() {
                0 => return BackOutcome::Default,
                1 => dispatch(NavCommand::Pop),
                steps => shared.go_back(steps),
            }
            BackOutcome::Consume
        });
        *self.guard.borrow_mut() = Some(handler);
    }
}

struct StackShared<H: NavCaps + 'static> {
    backend: Rc<RefCell<H>>,
    registry: Rc<Registry<H>>,
    screens: Rc<HashMap<&'static str, NavScreenEntry>>,
    base: String,
    outlet: RefCell<Option<H::Node>>,
    /// See `SwapShared::outlet_frame`.
    outlet_frame: RefCell<Option<runtime_world::ContextFrame>>,
    /// See `SwapShared::robot_at`.
    #[cfg(feature = "robot")]
    robot_at: RefCell<Option<crate::robot::CapturedParent>>,
    stack: RefCell<Vec<StackEntry<H::Node>>>,
    /// A `Cell` because a successful presenter attach TIGHTENS it: a
    /// native container retains covered screens by construction, so
    /// `Rebuild` (which disposes the screen a push covers) would tear
    /// down a subtree the container is still displaying. Resolved at
    /// mount, tightened a few lines later once `attach` has answered.
    retention: std::cell::Cell<StackRetention>,
    /// The attached native presenter, when a host installed one AND it
    /// accepted this navigator's outlet node. `None` is the universal
    /// path: outlet swap, no animation, no gesture.
    presenter: RefCell<Option<NativePushHandle>>,
    initial_route: &'static str,
    initial_path: String,
    /// The configured initial route's own query defaults (from a
    /// `initial_path: "/inbox?filter=unread"`), used whenever the stack
    /// seats or re-seats that screen.
    initial_query: QueryParams,
    /// Every mounted stack screen gets these rules layered onto its
    /// root's style override layer (`screen_flow_fill_rules()`; without
    /// it a `flex_grow` screen collapses to content height in the
    /// outlet).
    screen_overlay: Rc<StyleRules>,
    active_route: Signal<&'static str>,
    active_path: Signal<String>,
    active_query: Signal<QueryParams>,
    /// The front screen's path and query: the default detail's while it
    /// shows. The `active_*` signals themselves on a stack without one.
    front_path: Signal<String>,
    front_query: Signal<QueryParams>,
    /// The screen this navigator is mounted in, if any. See
    /// [`enclosing_screen`].
    enclosing: Option<crate::prims::ScreenNav>,
    depth: Signal<usize>,
    can_go_back: Signal<bool>,
    /// The active screen's chrome slot (see [`StackNav::screen_chrome`])
    /// + its rev stamp (`sync_chrome` republishes on EVERY stack change —
    /// screens with identical options still swapped underneath).
    screen_chrome: Signal<ScreenChrome>,
    chrome_rev: std::cell::Cell<u64>,
    /// This navigator's route-link seam (`Push`) — a cell for the same
    /// construction-order reason as [`SwapShared::link_activator`].
    link_activator: RefCell<Option<LinkActivator>>,
    /// The scroll surface around the outlet (`nav_scroll`).
    scroll: NavScroll,
    /// The screens pops took off, the nearest LAST, each with the offset
    /// it was at when it went: what a platform walk forward (browser
    /// Forward, which URL sync replays as a `Push`) returns to. An app
    /// push drops them, as a browser push drops its forward entries; a
    /// replace or reset keeps them, as a browser replace does.
    ahead: RefCell<Vec<(String, (f32, f32))>>,
    /// Where this navigator sits.
    place: NavPlace,
    /// The presented routes it writes in the fragment (`nav_address`).
    fragment_routes: Rc<HashSet<&'static str>>,
    /// It opened the address's fragment.
    claimed: std::cell::Cell<bool>,
    /// The surfaces, on a stack that presents routes.
    presenting: Option<Presenting<H>>,
    /// The routes presented at some width.
    presented_routes: HashSet<&'static str>,
}

impl<H: NavCaps + 'static> StackShared<H> {
    /// Run one command on a stack that shows no surface, before or after.
    fn run(&self, cmd: NavCommand, arrival: Arrival) {
        match cmd {
            NavCommand::Push { name, params, query, url } => self.push(name, params, query, url, arrival.walk),
            NavCommand::Pop => self.pop(),
            NavCommand::Replace { name, params, query, url } => self.replace(name, params, query, url),
            NavCommand::Reset { name, params, query, url } => self.reset(name, params, query, url),
            // A stack never receives Select; ignore.
            NavCommand::Select { .. } | NavCommand::Custom(_) => {}
        }
    }

    /// This navigator's link activator (filled at mount).
    fn activator(&self) -> LinkActivator {
        self.link_activator
            .borrow()
            .clone()
            .expect("navigator: link activator installed before any screen mounts")
    }

    /// Whether the screen `name` at `path`, above the root, is written in
    /// the fragment: an adaptive one, or any inside one.
    fn writes_in_fragment(&self, name: &str, path: &str) -> bool {
        self.place.inside
            || (self.fragment_routes.contains(name)
                && url_key(path) != "/"
                && url_key(path) != url_key(&self.initial_path))
    }

    /// The place of the screen of route `name` at `path`.
    fn screen_place(&self, name: &str, path: &str) -> NavPlace {
        NavPlace {
            tree: self.place.tree.clone(),
            inside: self.writes_in_fragment(name, path),
            taken: self.place.taken || self.claimed.get(),
            param_rooted: self.screens.get(name).is_some_and(|e| self.place.begins_with_param(&self.base, e.path)),
            width_known: self.presenting.as_ref().map_or(self.place.width_known, Presenting::width_known),
        }
    }

    /// `path` is the entry's CONCRETE full path — it becomes the nav
    /// base for any navigator nested in this screen (see
    /// `realize_screen`), so it must be the URL the entry actually
    /// carries, never the registered pattern.
    fn mount(
        &self,
        name: &'static str,
        path: &str,
        params: Box<dyn Any>,
        query: QueryParams,
        seat: Option<&Rc<ScreenSeat>>,
    ) -> LiveScreen<H::Node> {
        if let Some(seat) = seat {
            self.prepare_seat(seat, name);
        }
        let _enclosing = match seat {
            Some(seat) => self.enclose_seat(seat, name),
            None => self.scroll.enclose_screen(),
        };
        let activator = match seat {
            Some(seat) => self.seat_activator(seat.id),
            None => self.activator(),
        };
        let extend = seat.map(|seat| {
            move |nav| {
                self.provide_seat(seat, name);
                self.seat_nav(nav)
            }
        });
        let extend = extend.as_ref().map(|f| f as &dyn Fn(crate::prims::ScreenNav) -> crate::prims::ScreenNav);
        // The flow fill follows the outlet: one that grows with its
        // screen needs a screen that grows with its content.
        let overlay = if self.scroll.screens_are_scroll_content() {
            screen_scroll_content_rules()
        } else {
            self.screen_overlay.clone()
        };
        let build = || {
            realize_screen(
                &self.backend,
                &self.registry,
                &self.screens,
                path,
                self.active_route,
                self.active_path,
                self.active_query,
                self.enclosing.clone(),
                &activator,
                name,
                params,
                query,
                Some(&overlay),
                self.outlet_frame.borrow().clone(),
                extend,
                self.screen_place(name, path),
            )
        };
        at_outlet(
            #[cfg(feature = "robot")]
            &self.robot_at,
            || match seat {
                Some(seat) => self.at_seat(seat, build),
                None => build(),
            },
        )
    }

    /// An entry whose screen isn't built yet: with `params`, it builds from
    /// them, without, from its URL.
    fn cold_entry(
        &self,
        route: &'static str,
        path: String,
        query: QueryParams,
        params: Option<Box<dyn Any>>,
    ) -> StackEntry<H::Node> {
        StackEntry {
            route,
            path,
            query,
            live: None,
            scroll: (0.0, 0.0),
            params,
            seat: self.presenting.as_ref().map(Presenting::new_seat),
            return_focus: None,
            default: false,
            from_default: false,
            took_list: false,
            history_below: true,
        }
    }

    /// An entry with its screen built.
    fn mounted_entry(
        &self,
        route: &'static str,
        path: String,
        query: QueryParams,
        params: Box<dyn Any>,
    ) -> StackEntry<H::Node> {
        let mut entry = self.cold_entry(route, path, query, None);
        entry.live = Some(self.mount(route, &entry.path, params, entry.query.clone(), entry.seat.as_ref()));
        entry
    }

    /// Publish the base screen's options into the scoped `screen_chrome`
    /// signal so an author `StackHeader` re-renders for the current
    /// screen, rev-stamped (module docs on [`ScreenChrome`]). Called after every stack mutation.
    fn sync_chrome(&self) {
        let rev = self.chrome_rev.get() + 1;
        self.chrome_rev.set(rev);
        self.screen_chrome.set(ScreenChrome { rev, options: self.options_at(self.base_index()) });
        self.sync_presented_chrome(rev);
    }

    /// The options of the entry at `at`, if its screen is built.
    fn options_at(&self, at: usize) -> Option<Rc<dyn Any>> {
        self.stack.borrow().get(at)?.live.as_ref()?.options.clone()
    }

    /// Reveal the top entry's node, tagged with the direction the
    /// navigation went. Invariant: the top entry is live whenever this
    /// runs (`materialize_top` before reveal).
    fn reveal(&self, dir: Reveal) {
        let top = self
            .stack
            .borrow()
            .last()
            .and_then(|e| e.live.as_ref().map(|l| l.node.clone()));
        if let Some(node) = top {
            self.reveal_node(dir, node);
        }
    }

    /// The reveal itself, on an explicit node — `seat_initial` needs to
    /// reveal an entry that is not the top one (the synthesized index
    /// below a cold-start deep link).
    ///
    /// With no presenter attached, all five directions collapse to the
    /// same `clear_children` + `insert` — the op stream the
    /// `nav_stack_push_pop` scene-parity golden pins.
    fn reveal_node(&self, dir: Reveal, node: H::Node) {
        if let Some(handle) = self.presenter.borrow().as_ref() {
            // The presenter owns placement: it seated a native container
            // inside the outlet at attach, and screens go into THAT.
            // Inserting into the outlet here as well would parent the
            // screen twice.
            let erased: Rc<dyn Any> = Rc::new(node);
            match dir {
                Reveal::Seat => (handle.seat)(erased),
                Reveal::Push => (handle.push)(erased),
                Reveal::Pop => (handle.pop)(erased),
                Reveal::Replace => (handle.replace)(erased),
                Reveal::Reset => (handle.reset)(erased),
            }
            return;
        }
        let _ = dir;
        if let Some(outlet) = self.outlet.borrow().clone() {
            let mut b = self.backend.borrow_mut();
            b.clear_children(&outlet);
            let mut parent = outlet;
            b.insert(&mut parent, node);
        }
    }

    /// Move the scroll surface after a navigation. Not with a native
    /// presenter: its container keeps every screen in a view of its own,
    /// so there is no shared surface between screens to move.
    fn scroll_to(&self, at: (f32, f32)) {
        if self.presenter.borrow().is_none() {
            self.scroll.scroll_to(at);
        }
    }

    /// The offset a push to `url` returns to: for a platform walk forward
    /// (or one of unknown direction), the nearest screen a pop left ahead
    /// with that URL, which comes off the record with every nearer one
    /// (the walk passed them). An app push (`walk: None`) drops what is
    /// ahead, as does a walk landing on none of it.
    fn take_ahead(&self, url: &str, walk: Option<url_sync::HistoryWalk>) -> Option<(f32, f32)> {
        let mut ahead = self.ahead.borrow_mut();
        let found = match walk {
            Some(url_sync::HistoryWalk::Forward | url_sync::HistoryWalk::Unknown) => {
                ahead.iter().rposition(|(path, _)| url_key(path) == url_key(url))
            }
            Some(url_sync::HistoryWalk::Back) | None => None,
        };
        match found {
            Some(at) => {
                let landed = ahead[at].1;
                ahead.truncate(at);
                Some(landed)
            }
            None => {
                ahead.clear();
                None
            }
        }
    }

    /// Remember the top screen's offset on its entry, before a push
    /// covers it.
    fn remember_top_scroll(&self) {
        if self.presenter.borrow().is_some() {
            return;
        }
        if let Some(at) = self.scroll.offset() {
            if let Some(top) = self.stack.borrow_mut().last_mut() {
                top.scroll = at;
            }
        }
    }

    /// The entries to seat below a screen a URL named, bottom first, as
    /// `(route, full path, query)`.
    ///
    /// A presented route gets its parents (`parents_of`), so Back goes to
    /// its list, over the configured initial. Any other route gets the
    /// configured initial alone.
    fn entries_below(&self, route: &str, path: &str, from_url: bool) -> Vec<(&'static str, String, QueryParams)> {
        let bottom = || (self.initial_route, self.initial_path.clone(), self.initial_query.clone());
        if !(from_url && self.presented_routes.contains(route)) {
            return if route != self.initial_route { vec![bottom()] } else { Vec::new() };
        }
        if url_key(path) == url_key(&self.initial_path) {
            return Vec::new();
        }
        let initial = url_key(&self.initial_path);
        let mut below: Vec<_> = parents_of(&self.screens, &self.presented_routes, &self.base, path)
            .into_iter()
            .map(|(route, _, path)| {
                // The screen's own state isn't its parents'.
                let query = if url_key(&path) == initial { self.initial_query.clone() } else { Default::default() };
                (route, path, query)
            })
            .collect();
        if below.first().is_none_or(|(_, path, _)| url_key(path) != initial) {
            below.insert(0, bottom());
        }
        below
    }

    /// The pushes an inbound link to the presented screen at full path
    /// `path` puts under it: its parents, as far as they aren't already
    /// there. "There" is the top screen and, down through presented ones,
    /// the first pushed one, the same at every width.
    fn link_parents(&self, path: &str) -> Vec<NavCommand> {
        let mut parents = parents_of(&self.screens, &self.presented_routes, &self.base, path);
        if parents.is_empty() {
            if url_key(path) == url_key(&self.initial_path) {
                return Vec::new();
            }
            let params = match_path(&self.screens, &self.base, &self.initial_path)
                .map_or_else(|| Box::new(()) as Box<dyn Any>, |(_, params)| params);
            parents.push((self.initial_route, params, self.initial_path.clone()));
        }
        let have = {
            let stack = self.stack.borrow();
            let mut there: Vec<String> = Vec::new();
            for entry in stack.iter().rev().filter(|e| !e.default) {
                there.push(url_key(&entry.path));
                if !self.presented_routes.contains(entry.route) {
                    break;
                }
            }
            parents.iter().rposition(|(_, _, path)| there.contains(&url_key(path))).map_or(0, |at| at + 1)
        };
        parents
            .into_iter()
            .skip(have)
            .map(|(name, params, path)| {
                let url = match_prefix(&path, &self.base).map(|(_, rel)| rel).unwrap_or(path);
                let query = match name == self.initial_route {
                    true => self.initial_query.clone(),
                    false => Default::default(),
                };
                NavCommand::Push { name, url, params, query }
            })
            .collect()
    }

    /// The stack's entries: the default detail isn't one.
    fn entry_count(&self) -> usize {
        self.stack.borrow().iter().filter(|e| !e.default).count()
    }

    fn publish_depth(&self) {
        self.depth.set(self.entry_count());
        self.can_go_back.set(self.base_index() > 0);
    }

    /// Ensure the top entry has a live surface.
    fn materialize_top(&self) {
        let len = self.stack.borrow().len();
        if len > 0 {
            self.materialize(len - 1);
        }
    }

    /// Build the screen of a cold entry: from the params it was opened with
    /// if it never mounted, else from its URL exactly like a fresh
    /// navigation (browser-refresh semantics). The unit fallback covers
    /// paths that no longer resolve; every entry minted by a real
    /// navigation round-trips.
    fn materialize(&self, at: usize) {
        let cold = {
            let mut s = self.stack.borrow_mut();
            match s.get_mut(at) {
                Some(e) if e.live.is_none() => {
                    Some((e.route, e.path.clone(), e.query.clone(), e.params.take(), e.seat.clone()))
                }
                _ => None,
            }
        };
        let Some((route, path, query, params, seat)) = cold else { return };
        let params = params
            .or_else(|| match_path(&self.screens, &self.base, &path).map(|(_, p)| p))
            .unwrap_or_else(|| Box::new(()));
        let live = self.mount(route, &path, params, query, seat.as_ref());
        if let Some(entry) = self.stack.borrow_mut().get_mut(at) {
            entry.live = Some(live);
        }
    }

    /// Under `Rebuild`, dispose the surface of the screen a push is
    /// about to cover. The `Realized` is taken out before dropping so no
    /// stack borrow is held across author cleanups.
    fn dispose_covered_top(&self) {
        if self.retention.get() != StackRetention::Rebuild {
            return;
        }
        let covered = self.stack.borrow_mut().last_mut().and_then(|e| e.live.take());
        release_and_drop(&self.backend, covered);
    }

    /// Seat the initial screen. When a URL named a screen other than the
    /// configured initial, seat what belongs below it
    /// ([`Self::entries_below`]) so Back returns to the list or the index —
    /// live (`Retain`) or cold (`Rebuild`: those screens were never
    /// visited; they must not run effects until a pop reveals them).
    ///
    /// The screens below get their own query, never the link's: the link's
    /// state describes the screen it addressed, and leaking it down would
    /// make Back land on an index filtered by the detail's parameters.
    ///
    /// `seeded_history`: the platform's history gets an entry for each of
    /// them (a cold start of the root stack).
    ///
    /// `over`: the adaptive screens the address's fragment put above `entry`.
    ///
    /// Returns the path, with query, of an entry the default detail took over
    /// at once (`fold_own_link`), for the URL sync registration.
    fn seat_initial(
        &self,
        entry: StackEntry<H::Node>,
        from_url: bool,
        seeded_history: bool,
        over: Option<&Opening>,
    ) -> Option<String> {
        let below = self.entries_below(entry.route, &entry.path, from_url);
        let count = below.len();
        for (route, path, query) in below {
            let under = self.cold_entry(route, path, query, None);
            self.stack.borrow_mut().push(under);
        }
        self.stack.borrow_mut().push(entry);
        if let Some(opening) = over {
            self.push_cold(opening);
        }
        if !seeded_history {
            self.stack.borrow_mut().iter_mut().for_each(|e| e.history_below = false);
        }
        // For the navigators the fragment's screens mount.
        let _link = over.map(|o| inbound::LinkPathGuard::set(Rc::from(format!("#{}", o.fragment))));
        if self.retention.get() != StackRetention::Rebuild {
            (0..count).for_each(|at| self.materialize(at));
        }
        if let Some(opening) = over {
            // `entry` is built; the screens over it aren't.
            let len = self.stack.borrow().len();
            (len - opening.over.len()..len).for_each(|at| self.materialize(at));
        }
        let folded = self.seat_default();
        if self.seat_presented() {
            return folded;
        }
        // A link synthesized screens BELOW the linked one. With a presenter
        // the native back-stack has to be given all of them, or the
        // container holds fewer entries than the logical stack and
        // swipe-back dead-ends on the linked screen. Seat the bottom one
        // unanimated, then push each screen onto it — which is also what
        // gives the gesture something to pop to.
        //
        // They are live here whenever a presenter is attached: attach
        // tightens retention to `Retain`, and only `Rebuild` leaves them
        // cold.
        let under_top = self.stack.borrow().len() - 1;
        let beneath: Vec<H::Node> = match self.presenter.borrow().as_ref() {
            Some(_) => self.stack.borrow().iter().take(under_top).filter_map(|e| e.live.as_ref().map(|l| l.node.clone())).collect(),
            None => Vec::new(),
        };
        if beneath.is_empty() {
            self.reveal(Reveal::Seat);
        } else {
            for (at, node) in beneath.into_iter().enumerate() {
                self.reveal_node(if at == 0 { Reveal::Seat } else { Reveal::Push }, node);
            }
            self.reveal(Reveal::Push);
        }
        self.publish_depth();
        self.sync_chrome();
        folded
    }

    /// Push `opening`'s screens, unbuilt.
    fn push_cold(&self, opening: &Opening) {
        for (route, path, query) in &opening.over {
            let entry = self.cold_entry(route, path.clone(), query.clone(), None);
            self.stack.borrow_mut().push(entry);
        }
    }

    /// The screens `claim` puts over the page: its own, and the presented
    /// parents between.
    fn opening(&self, claim: &Claim) -> Opening {
        let mut over: Vec<(&'static str, String, QueryParams)> =
            parents_of(&self.screens, &self.presented_routes, &self.base, &claim.path)
                .into_iter()
                .filter(|(route, _, path)| {
                    self.presented_routes.contains(route) && url_key(path) != url_key(&self.initial_path)
                })
                .map(|(route, _, path)| (route, path, Default::default()))
                .collect();
        over.push((claim.route, claim.path.clone(), claim.query.clone()));
        Opening { over, fragment: claim.fragment.clone(), source: claim.source }
    }

    /// The pushes a link to the fragment screen at full path `path` puts
    /// under it: the presented parents that aren't there yet. The page takes
    /// the place of the pushed one (`link_parents`).
    fn fragment_parents(&self, path: &str) -> Vec<NavCommand> {
        let there: Vec<String> = self.stack.borrow().iter().filter(|e| !e.default).map(|e| url_key(&e.path)).collect();
        parents_of(&self.screens, &self.presented_routes, &self.base, path)
            .into_iter()
            .filter(|(route, _, path)| self.presented_routes.contains(route) && !there.contains(&url_key(path)))
            .map(|(name, params, path)| {
                let url = match_prefix(&path, &self.base).map(|(_, rel)| rel).unwrap_or(path);
                NavCommand::Push { name, url, params, query: Default::default() }
            })
            .collect()
    }

    /// The front screen as the address has it, and whether it is in the
    /// fragment. A default detail the address doesn't name leaves the
    /// list's.
    fn address_front(&self) -> Option<(String, QueryParams, bool)> {
        let stack = self.stack.borrow();
        let written = self.presenting.as_ref().is_some_and(Presenting::default_written);
        let (at, e) = stack.iter().enumerate().rev().find(|(_, e)| !e.default || written)?;
        let in_fragment = e.default || (at > 0 && self.writes_in_fragment(e.route, &e.path));
        Some((e.path.clone(), e.query.clone(), in_fragment || self.place.inside))
    }

    /// The screen beneath the ones in the fragment.
    fn address_page(&self) -> Option<(String, QueryParams)> {
        let stack = self.stack.borrow();
        let page = stack
            .iter()
            .enumerate()
            .rev()
            .find(|(at, e)| !e.default && (*at == 0 || !self.writes_in_fragment(e.route, &e.path)))?;
        Some((page.1.path.clone(), page.1.query.clone()))
    }

    /// `walk`: the platform's walk direction when this push replays its
    /// history (URL sync's echo). A walk that isn't back lands on the
    /// screen a pop left ahead when there is one with this URL, and gets
    /// the offset that screen went at; anything else starts at the top.
    fn push(
        &self,
        name: &'static str,
        params: Box<dyn Any>,
        query: QueryParams,
        url: String,
        walk: Option<url_sync::HistoryWalk>,
    ) {
        self.remember_top_scroll();
        let to = self.take_ahead(&url, walk).unwrap_or((0.0, 0.0));
        let entry = self.mounted_entry(name, url, query, params);
        self.dispose_covered_top();
        self.stack.borrow_mut().push(entry);
        self.reveal(Reveal::Push);
        self.scroll_to(to);
        self.publish_depth();
        self.sync_chrome();
    }

    /// App-initiated pop: mutate the logical stack, then drive the
    /// presenter so the native container animates along with us.
    fn pop(&self) {
        self.pop_inner(true);
    }

    /// Presenter-initiated pop — a completed swipe-back or a system Back
    /// press. The native container has ALREADY popped, so this does
    /// everything except call back down into it; driving `pop` here
    /// would pop the container a second time.
    ///
    /// The teardown ordering necessarily differs from the app-initiated
    /// path. There, the popped screen's `Realized` is dropped BEFORE the
    /// revealed screen is shown. Here the transition has already run, so
    /// author cleanups fire with the revealed screen already on screen.
    /// That is inherent to an interactive gesture the user drives (and
    /// may cancel), not a defect — holding the popped subtree alive
    /// across the gesture would be the alternative, and it would leak
    /// for as long as the user hesitates mid-swipe.
    ///
    /// What the container popped is the base screen. Surfaces open over it
    /// go with it.
    fn pop_logical(&self) {
        if !self.presented_native_pop() {
            self.pop_inner(false);
        }
    }

    fn pop_inner(&self, drive_presenter: bool) {
        // Never pop the root.
        if self.stack.borrow().len() <= 1 {
            return;
        }
        // The offset the popped screen goes at, read while it still shows:
        // a walk forward returns to it. Not with a presenter (each screen
        // keeps its own view) or with scroll restoration off.
        let left_at = if self.presenter.borrow().is_none() { self.scroll.offset() } else { None };
        let popped = self.stack.borrow_mut().pop();
        if let (Some(entry), Some(at)) = (&popped, left_at) {
            self.ahead.borrow_mut().push((entry.path.clone(), at));
        }
        // Popped screen teardown FIRST, then reveal (cleanups fire before
        // the revealed screen's insert). Dropped outside any stack borrow.
        release_and_drop(&self.backend, popped.and_then(|e| e.live));
        self.materialize_top();
        // On the presenter-initiated path the container already shows
        // the revealed screen; revealing again would animate a pop that
        // has already happened. Without a presenter there is nothing to
        // have moved, so the outlet swap still has to run.
        if drive_presenter || self.presenter.borrow().is_none() {
            self.reveal(Reveal::Pop);
        }
        let revealed_at = self.stack.borrow().last().map(|e| e.scroll).unwrap_or((0.0, 0.0));
        self.scroll_to(revealed_at);
        self.publish_depth();
        // Pop carries no route through the command — mirror the revealed
        // entry ourselves. Copied out so no stack
        // borrow is held across the signal writes.
        // The revealed entry's query goes back up with it, so a screen
        // reading `StackNav::query` sees the state it was pushed with —
        // not the state of the screen that just went away.
        let revealed = self
            .stack
            .borrow()
            .last()
            .map(|top| (top.route, top.path.clone(), top.query.clone()));
        if let Some((route, path, query)) = revealed {
            // No default detail shows on this path, so the revealed screen
            // is the front one too. Not left to the driver: a native back
            // runs without it.
            self.front_path.set(path.clone());
            self.front_query.set(query.clone());
            self.active_route.set(route);
            self.active_path.set(path);
            self.active_query.set(query);
        }
        self.sync_chrome();
    }

    fn replace(&self, name: &'static str, params: Box<dyn Any>, query: QueryParams, url: String) {
        // Replacing the top screen with the SAME path is a state change, not
        // a navigation: only the query differs. Update the entry in place
        // and let the reactive `query` signal carry the change into the live
        // screen — remounting here would defeat the entire point of
        // `replace_with_state` as the filter-change verb, tearing down and
        // rebuilding the list on every keystroke (and resetting its scroll
        // and focus with it). The swap navigator gets this for free from its
        // url-key dedupe in `select`; the stack needs it stated.
        let same_screen = self
            .stack
            .borrow()
            .last()
            .is_some_and(|top| top.shows(name, &url) && top.live.is_some());
        if same_screen {
            if let Some(top) = self.stack.borrow_mut().last_mut() {
                top.query = query;
            }
            return;
        }
        let entry = self.mounted_entry(name, url, query, params);
        let old = self.stack.borrow_mut().pop();
        let history_below = old.as_ref().is_some_and(|e| e.history_below);
        release_and_drop(&self.backend, old.and_then(|e| e.live));
        self.stack.borrow_mut().push(StackEntry { history_below, ..entry });
        self.reveal(Reveal::Replace);
        self.scroll_to((0.0, 0.0));
        self.publish_depth();
        self.sync_chrome();
    }

    fn reset(&self, name: &'static str, params: Box<dyn Any>, query: QueryParams, url: String) {
        // Release the whole stack, then seat the new single screen.
        let old: Vec<_> = self.stack.borrow_mut().drain(..).collect();
        for entry in old {
            release_and_drop(&self.backend, entry.live);
        }
        let entry = self.mounted_entry(name, url, query, params);
        self.stack.borrow_mut().push(StackEntry { history_below: false, ..entry });
        self.reveal(Reveal::Reset);
        self.scroll_to((0.0, 0.0));
        self.publish_depth();
        self.sync_chrome();
    }
}

/// Mount a `stack_navigator` (one handler, all backends).
pub fn mount_stack_navigator<H: NavCaps + 'static>(
    cx: &mut MountCx<'_, H>,
    prim: StackNavigatorPrim,
    _children: Vec<Element>,
) -> H::Node {
    let backend = cx.backend().clone();
    let registry = cx.registry().clone();
    let base = current_nav_base();
    let place = NavPlace::enter();

    let root = backend.borrow_mut().create_view(&prim.a11y);
    backend.borrow_mut().apply_style(&root, &navigator_fill_rules());
    // Identity registration (robot builds) — see mount_swap_navigator.
    #[cfg(feature = "robot")]
    let robot_reg = crate::robot::register_mount(
        &backend,
        &root,
        crate::robot::ElementKind::Navigator,
        None,
        None,
        None,
        crate::robot::MountActions::default(),
    );

    // Browser semantics on web, native-stack semantics elsewhere
    // (resolved at mount).
    let retention = match prim.retention {
        StackRetention::PlatformDefault => {
            if matches!(runtime_shared::platform(), runtime_shared::Platform::Web) {
                StackRetention::Rebuild
            } else {
                StackRetention::Retain
            }
        }
        resolved => resolved,
    };

    // SSG route discovery — see the swap mount's note (`record_route_paths`).
    record_route_paths(prim.config.screens.values().map(|e| e.path));

    let InitialResolution {
        route: initial_route,
        params: initial_params,
        path: initial_path,
        query: initial_query,
        from_launch_url,
        from_url,
        from_link,
    } = resolve_initial(&prim.config, &base, &place);
    let (cfg_initial_path, cfg_initial_query) = split_query(prim.config.initial_path);

    let active_route = signal(initial_route);
    let active_path = signal(initial_path.clone());
    let active_query = signal(initial_query.clone());
    let configured_initial = join_path(&base, cfg_initial_path);
    let mut fragment_routes: HashSet<&'static str> = HashSet::new();
    for (route, presentation) in &prim.presentations {
        let Some(entry) = prim.config.screens.get(route).filter(|_| presentation.presents()) else { continue };
        if place.begins_with_param(&base, entry.path) {
            if presentation.fragment_setting() == Some(true) && cfg!(debug_assertions) {
                panic!(
                    "`in_fragment(true)` on route `{route}`: its full path begins with a parameter, \
                     so in the fragment it would match any anchor"
                );
            }
        } else if presentation.fragment_setting() != Some(false) {
            fragment_routes.insert(*route);
        }
    }
    let claim = (!place.inside && !place.taken && !fragment_routes.is_empty())
        .then(|| claim_fragment(&prim.config.screens, &fragment_routes, &base, &configured_initial))
        .flatten()
        .filter(|claim| url_key(&claim.path) != url_key(&initial_path));
    if let Some(claim) = &claim {
        // It names a screen, not an anchor.
        super::nav_anchor::claim_fragment(&claim.fragment, claim.anchor.as_deref());
    }
    let default_spec = prim.default_detail.as_ref().map(|d| {
        present::DefaultSpec::new(
            d,
            &prim.config.screens,
            &prim.presentations,
            &base,
            &configured_initial,
            &fragment_routes,
            place.inside,
        )
    });
    // Apart from the active entry's only with a default detail to show.
    let (front_path, front_query) = match default_spec {
        Some(_) => (signal(initial_path.clone()), signal(initial_query.clone())),
        None => (active_path, active_query),
    };
    let depth = signal(1usize);
    let can_go_back = signal(false);
    let screen_chrome = signal(ScreenChrome { rev: 0, options: None });

    let shared = Rc::new(StackShared {
        backend: backend.clone(),
        registry,
        screens: Rc::new(prim.config.screens),
        base: base.clone(),
        outlet: RefCell::new(None),
        outlet_frame: RefCell::new(None),
        #[cfg(feature = "robot")]
        robot_at: RefCell::new(None),
        stack: RefCell::new(Vec::new()),
        retention: std::cell::Cell::new(retention),
        presenter: RefCell::new(None),
        initial_route: prim.config.initial,
        initial_path: configured_initial,
        initial_query: cfg_initial_query,
        screen_overlay: screen_flow_fill_rules(),
        active_route,
        active_path,
        active_query,
        front_path,
        front_query,
        enclosing: enclosing_screen(),
        depth,
        can_go_back,
        screen_chrome,
        chrome_rev: std::cell::Cell::new(0),
        link_activator: RefCell::new(None),
        scroll: NavScroll::new(prim.scroll_restoration),
        ahead: RefCell::new(Vec::new()),
        presented_routes: prim
            .presentations
            .iter()
            // A `Presentation::push()` entry presents at no width.
            .filter(|(_, p)| [Breakpoint::Xs, Breakpoint::Xl].into_iter().any(|bp| p.presenter_at(Some(bp)).is_some()))
            .map(|(route, _)| *route)
            .collect(),
        presenting: Presenting::new(
            &backend,
            &root,
            prim.presentations,
            prim.screen_behavior.clone(),
            prim.screen_header,
            default_spec,
            place.width_known,
        ),
        place: place.clone(),
        fragment_routes: Rc::new(fragment_routes),
        claimed: std::cell::Cell::new(claim.is_some()),
    });

    // Robot nav registry: the stack's snapshot reads the live back-stack
    // through a Weak of the shared state (root-first `(route, path)`
    // pairs).
    #[cfg(feature = "robot")]
    let nav_id = {
        let weak = Rc::downgrade(&shared);
        let base = base.clone();
        let tree_id = *place.tree.last().expect("this navigator's own");
        let nav_id = crate::robot::register_navigator(
            // Presentation label — see the swap mount's note.
            prim.nav_label.unwrap_or("stack_navigator"),
            Some(robot_reg.id().0),
            Rc::new(move || {
                let live = weak.upgrade()?;
                let stack: Vec<(String, String)> = live
                    .stack
                    .borrow()
                    .iter()
                    .filter(|e| !e.default)
                    .map(|e| (e.route.to_string(), e.path.clone()))
                    .collect();
                let href = inbound::address_of(tree_id)
                    .unwrap_or_else(|| with_query(&active_path.peek(), &active_query.peek()));
                Some(crate::robot::NavSnapshotData {
                    href,
                    active_route: active_route.peek().to_string(),
                    active_path: active_path.peek(),
                    query: active_query.peek(),
                    depth: depth.peek(),
                    can_go_back: can_go_back.peek(),
                    base: base.clone(),
                    visible: live.visible_paths(),
                    stack,
                })
            }),
        );
        crate::style_attach::on_teardown(move || {
            crate::robot::deregister_navigator(nav_id);
        });
        nav_id
    };

    let channel = Rc::new(CommandChannel {
        queue: Rc::new(RefCell::new(VecDeque::new())),
        tick: signal(0u64),
    });
    let sync = SyncSlot::default();
    // Every navigation comes through here: commands that make one step (a
    // `show` is its pops and a replace), and for an inbound link its full
    // path, carried through to the driver (see [`inbound`]).
    let dispatch_group: Rc<dyn Fn(Vec<NavCommand>, Option<Rc<str>>)> = {
        let channel = channel.clone();
        let base = base.clone();
        let sync = sync.clone();
        let screens = shared.screens.clone();
        let weak = Rc::downgrade(&shared);
        Rc::new(move |cmds, link| {
            // A navigation with a fragment arms its anchor; any other
            // supersedes an armed one (`nav_anchor`).
            super::nav_anchor::note_dispatch();
            // Last-driven navigator = the inspector's "current".
            #[cfg(feature = "robot")]
            crate::robot::mark_active_navigator(nav_id);
            // One refused command refuses the step: its pops alone would
            // close a screen nobody asked to close.
            let cmds: Option<Vec<NavCommand>> =
                cmds.into_iter().map(|cmd| Some(compose_url(&base, params_from_url(&screens, cmd)?))).collect();
            let Some(cmds) = cmds else { return };
            if let Some(shared) = weak.upgrade() {
                shared.mirror_beneath(&cmds);
            }
            let last = cmds.len().saturating_sub(1);
            for (i, cmd) in cmds.into_iter().enumerate() {
                // What URL sync hears, where `back_leaves` changes it.
                let (instead, in_lists_place) = weak.upgrade().map_or((None, false), |s| s.history_step(&cmd));
                let is_pop = matches!(cmd, NavCommand::Pop);
                mirror_command(&cmd, active_route, active_path, active_query);
                url_sync::set_covered_screen_stays(instead.is_some() && !is_pop);
                let suppress = sync.before(instead.as_ref().unwrap_or(&cmd));
                url_sync::set_covered_screen_stays(false);
                // A stack returns by popping, whatever asked for it; a walk
                // forward is a push the driver matches against what pops
                // left ahead.
                let walk = suppress.then(|| sync.walk());
                // The browser walked back over the one entry a detail and
                // its list share: both go.
                let with_list = suppress && is_pop && in_lists_place;
                let took_list = in_lists_place && !is_pop && !suppress;
                let more = i < last;
                let arrival = Arrival { walk, more: more || with_list, took_list, ..Arrival::default() };
                channel.dispatch(cmd, suppress, link.clone(), arrival);
                if with_list {
                    channel.dispatch(NavCommand::Pop, suppress, link.clone(), Arrival { walk, more, ..Arrival::default() });
                }
            }
        })
    };
    let dispatch_linked: Rc<dyn Fn(NavCommand, Option<Rc<str>>)> = {
        let dispatch_group = dispatch_group.clone();
        Rc::new(move |cmd, link| dispatch_group(vec![cmd], link))
    };
    let dispatch: Rc<dyn Fn(NavCommand)> = {
        let dispatch_linked = dispatch_linked.clone();
        Rc::new(move |cmd| dispatch_linked(cmd, None))
    };
    shared.wire_presenting(
        &channel,
        {
            let dispatch_group = dispatch_group.clone();
            Rc::new(move |cmds| dispatch_group(cmds, None))
        },
        sync.clone(),
    );

    // Route links inside this navigator's screens/chrome PUSH.
    // Handler-safe: rides the staged dispatch.
    let link_activator = {
        let dispatch = dispatch.clone();
        LinkActivator::new(move |name, url, params| {
            // A link may target a route whose pattern carries default query
            // params; split them out so routing never sees the `?`.
            let (path, query) = split_query(&url);
            dispatch(NavCommand::Push { name, url: path.to_string(), params, query });
        })
        .with_showing(showing(base.clone(), active_path, active_query))
    };
    *shared.link_activator.borrow_mut() = Some(link_activator.clone());

    // Robot control: the same commands a link / back press dispatch.
    #[cfg(feature = "robot")]
    {
        let dispatch = dispatch.clone();
        let screens = shared.screens.clone();
        let base = base.clone();
        crate::robot::set_navigator_control(
            nav_id,
            Rc::new(move |action| {
                use crate::robot::NavAction;
                let cmd = match action {
                    NavAction::Pop => {
                        // Not `can_go_back`, which is about the base
                        // screen: a detail over the root pops.
                        if depth.peek() <= 1 {
                            return Err("the navigator is at its root screen".to_string());
                        }
                        NavCommand::Pop
                    }
                    NavAction::Push(p) => {
                        let (name, url, params, query) = robot_resolve(&screens, &base, &p)?;
                        NavCommand::Push { name, url, params, query }
                    }
                    NavAction::Replace(p) => {
                        let (name, url, params, query) = robot_resolve(&screens, &base, &p)?;
                        NavCommand::Replace { name, url, params, query }
                    }
                    NavAction::Reset(p) => {
                        let (name, url, params, query) = robot_resolve(&screens, &base, &p)?;
                        NavCommand::Reset { name, url, params, query }
                    }
                };
                dispatch(cmd);
                Ok(())
            }),
        );
    }

    {
        let shared = shared.clone();
        let queue = channel.queue.clone();
        let tick = channel.tick;
        let sync = sync.clone();
        let _driver = effect(move || {
            let _ = tick.get();
            shared.before_commands();
            loop {
                // One step: a command, or a group that goes together.
                let mut step: Vec<(NavCommand, Arrival)> = Vec::new();
                let mut committed: Vec<CommittedKind> = Vec::new();
                let mut step_link: Option<Rc<str>> = None;
                loop {
                    let next = queue.borrow_mut().pop_front();
                    let Some((cmd, suppress_sync, link, arrival)) = next else { break };
                    if !suppress_sync {
                        committed.push(CommittedKind::of(&cmd));
                    }
                    step_link = step_link.or(link);
                    step.push((cmd, arrival));
                    if !arrival.more {
                        break;
                    }
                }
                if step.is_empty() {
                    break;
                }
                // Screens this commit mounts resolve the rest of an
                // inbound link from here (restored at the end of the
                // iteration — the commit is synchronous).
                let _link = step_link.map(inbound::LinkPathGuard::set);
                // A link's parents go in with it, as one transition.
                let seats_parents = shared.presenting.is_some()
                    && step.iter().any(|(cmd, a)| a.more && matches!(cmd, NavCommand::Push { .. }));
                if seats_parents || shared.presents(&step) {
                    shared.present(step);
                } else {
                    for (cmd, arrival) in step {
                        shared.run(cmd, arrival);
                    }
                }
                for kind in committed {
                    sync.after(kind);
                }
            }
            shared.sync_mirrors();
            H::schedule_layout_pass();
            shared.scroll.after_layout::<H>();
            // After the restore above: an anchor named by the navigation
            // is the newer intent (`nav_anchor`).
            super::nav_anchor::after_commit::<H>();
        });
    }

    if let Some(style) = prim.style {
        attach_style(&backend, &root, style);
    }
    let presents = shared.presenting.is_some();
    if let Some(fill) = prim.on_handle {
        let handle = NavHandle::new(dispatch.clone());
        fill(if presents {
            let weak = Rc::downgrade(&shared);
            handle.with_show(Rc::new(move |push| {
                if let Some(shared) = weak.upgrade() {
                    shared.show(push);
                }
            }))
        } else {
            handle
        });
    }

    // Author layout with StackNav provided (save/restore for nesting).
    let pop: Rc<dyn Fn()> = if presents {
        let weak = Rc::downgrade(&shared);
        Rc::new(move || {
            if let Some(shared) = weak.upgrade() {
                shared.pop_base();
            }
        })
    } else {
        let dispatch = dispatch.clone();
        Rc::new(move || dispatch(NavCommand::Pop))
    };
    // Owned by the navigator's mount scope — see `mount_swap_navigator`.
    provide(StackNav {
        active_route,
        active_path,
        query: active_query,
        front_path,
        depth,
        can_go_back,
        pop,
        screen_chrome: shared.screen_chrome,
        presented: shared.slot_builder(),
    });
    // Chrome links target this navigator too — same ownership.
    provide(link_activator.clone());
    // Root: hide the launch path from the chrome (see the swap mount).
    let launch = base.is_empty().then(|| {
        let launch = peek_initial_path();
        set_initial_path(None);
        launch
    });
    // See `LifecycleOps::hydrate_nav_outlet_reserve` and the swap mount.
    backend.borrow_mut().hydrate_nav_outlet_reserve(&root, &base);
    let guard = OutletCaptureGuard::<H::Node>::push();
    // `unanchored` — the chrome closure is a build, so its teardowns
    // belong to the navigator's `Realized`, not to whatever effect mounted
    // the navigator. See the swap handler's twin for the full note.
    let layout_element = runtime_world::unanchored(|| match &prim.layout {
        Some(f) => f(),
        None => crate::builders::navigator_outlet().build(),
    });
    let (layout_root, chrome) = cx.realize_detached(layout_element);
    #[cfg(feature = "robot")]
    let outlet_robot = guard.robot_position();
    let around_outlet = guard.scroll_target();
    let outlet_content = guard.scroll_content();
    *shared.outlet_frame.borrow_mut() = guard.outlet_frame();
    let outlet = guard.take();
    shared.scroll.seat(around_outlet, outlet_content, || outlet_surface(&backend, outlet.clone()));
    debug_assert!(
        outlet.is_some(),
        "stack_navigator: the author layout must splat `navigator_outlet()`"
    );
    // SSR: stamp the outlet with the hydration marker so the client can
    // steer its adoption cursor (see `hydrate_nav_screen_begin` above).
    if let Some(outlet) = &outlet {
        backend.borrow_mut().annotate_nav_outlet(outlet, &base);
    }

    {
        let mut parent = root.clone();
        backend.borrow_mut().insert(&mut parent, layout_root);
    }
    *shared.outlet.borrow_mut() = outlet;
    #[cfg(feature = "robot")]
    {
        *shared.robot_at.borrow_mut() = outlet_robot;
    }
    if let Some(launch) = launch {
        set_initial_path(launch);
    }

    // Initial screen, after the layout and in the outlet's context frame
    // (see the swap mount). The begin/end pair steers the hydration
    // cursor into the reserved outlet and back. See
    // `LifecycleOps::hydrate_nav_screen_begin`.
    backend.borrow_mut().hydrate_nav_screen_begin(&root, &base);
    let initial = shared.mounted_entry(initial_route, initial_path.clone(), initial_query, initial_params);
    backend.borrow_mut().hydrate_nav_screen_end();
    if let Some(claim) = &claim {
        if peek_initial_path().is_some() {
            inbound::note_launch_fragment(&claim.fragment);
        }
    }
    // Root: clear the launch slot, holding an unreached path for late
    // navigators (see the swap mount).
    if base.is_empty() {
        inbound::hold_unreached_launch(peek_initial_path());
        set_initial_path(None);
    }

    // Native transitions, if a host installed a presenter AND it accepts
    // this outlet's node type. Must run BEFORE `seat_initial`: the seat
    // is the first reveal, and it has to land inside the presenter's
    // container rather than in the outlet it is about to cover.
    if let Some(p) = native_push::presenter() {
        let outlet_erased: Rc<dyn Any> = match shared.outlet.borrow().clone() {
            Some(node) => Rc::new(node),
            None => Rc::new(()),
        };
        if let Some(handle) = p.attach(outlet_erased) {
            // A native container keeps covered screens alive, so the
            // `Rebuild` disposal would tear down a subtree it is still
            // displaying. Tighten before the first reveal.
            shared.retention.set(StackRetention::Retain);
            // The reverse channel: a completed swipe-back or a system
            // Back press has already moved the container, so the
            // presenter tells US, and we reconcile without driving it
            // back. `Weak` so the closure the presenter holds for the
            // navigator's lifetime cannot keep the navigator alive.
            let weak = Rc::downgrade(&shared);
            let user_pop: Rc<dyn Fn()> = Rc::new(move || {
                if let Some(shared) = weak.upgrade() {
                    shared.pop_logical();
                }
            });
            (handle.set_user_pop)(user_pop);
            *shared.presenter.borrow_mut() = Some(handle);
        }
    }

    let seeded_history = base.is_empty() && from_launch_url;
    // The fragment's screens go over the page now where the width is
    // known. Where it isn't (a browser before its first frame, which must
    // draw what a server drew), with the first breakpoint.
    let mut opening = claim.as_ref().map(|claim| shared.opening(claim));
    let deferred = match shared.presenting.as_ref() {
        Some(p) if !p.width_known() => opening.take(),
        _ => None,
    };
    let now = opening;
    let folded = shared.seat_initial(initial, from_url, seeded_history, now.as_ref());
    if let Some(deferred) = deferred {
        shared.defer_opening(deferred);
    }
    // A default the address names isn't a history entry: it is written over
    // the list's.
    let written = shared.presenting.as_ref().is_some_and(Presenting::default_written);
    let mut opened = now.as_ref().map(Opening::paths);
    let folded = folded.filter(|_| {
        if written {
            if let Some(paths) = &mut opened {
                paths.pop();
            }
        }
        !written
    });

    // What the front screen asks of the platform — the back lock and
    // full-screen — re-applied on every publish of its chrome (push,
    // pop, replace, a user swipe-back), so a lock always describes the
    // screen actually in front. Full-screen is driven only on a change, and
    // only on the touch platforms, so an app's own `set_fullscreen`
    // stands between full-screen screens.
    if prim.screen_behavior.is_some() || presents {
        let behavior_of = move |chrome: &ScreenChrome| match (&prim.screen_behavior, chrome.options.as_deref()) {
            (Some(behavior_of), Some(options)) => behavior_of(options),
            _ => Default::default(),
        };
        let native = shared.presenter.borrow().as_ref().map(|h| (h.set_back_enabled.clone(), h.set_back_override.clone()));
        // The native container holds the base, and its gesture acts on it.
        let base_chrome = shared.screen_chrome;
        let front_chrome = shared.presenting.as_ref().map(|p| p.front_chrome);
        let weak = Rc::downgrade(&shared);
        let touch = matches!(
            runtime_shared::host::platform(),
            runtime_shared::host::Platform::Ios | runtime_shared::host::Platform::Android
        );
        let fullscreen_on = Rc::new(std::cell::Cell::new(false));
        let fullscreen_driver = fullscreen_on.clone();
        // No presenter: nothing native routes the system Back to this
        // stack, so it takes Back through the app-level system-Back
        // handlers instead (`runtime_shared::system_back`) — a locked front
        // screen consumes it and a pushed screen pops, the same outcomes a
        // presenter gives. Registered only while one of the two applies,
        // so an unlocked root leaves Back to the platform (and an Android
        // app keeps its predictive back-to-home).
        let fallback = native.is_none().then(|| StackBackFallback {
            locked: Rc::new(std::cell::Cell::new(false)),
            guard: Rc::new(RefCell::new(None)),
            shared: Rc::downgrade(&shared),
            dispatch: dispatch.clone(),
        });
        let fallback_teardown = fallback.as_ref().map(|f| f.guard.clone());
        let _behavior = effect(move || {
            let base = behavior_of(&base_chrome.get());
            let behavior = match front_chrome {
                Some(front) => behavior_of(&front.get()),
                None => base,
            };
            if let Some((set_back, set_override)) = &native {
                set_back(behavior.back_enabled && base.back_enabled);
                if let Some(shared) = weak.upgrade().filter(|s| s.presenting.is_some() || s.enclosing.is_some()) {
                    set_override(shared.back_override());
                }
            }
            if let Some(fallback) = &fallback {
                fallback.sync(behavior.back_enabled);
            }
            if touch && behavior.fullscreen != fullscreen_driver.get() {
                fullscreen_driver.set(behavior.fullscreen);
                runtime_shared::host::set_fullscreen(behavior.fullscreen);
            }
        });
        crate::style_attach::on_teardown(move || {
            if fullscreen_on.get() {
                runtime_shared::host::set_fullscreen(false);
            }
            // The handler must not outlive the navigator: a registered
            // handler keeps the platform routing Back into the app.
            if let Some(guard) = fallback_teardown {
                drop(guard.borrow_mut().take());
            }
        });
    }

    // URL sync registration — after seat, so `depth` reflects any
    // synthesized deep-link back-stack (the service's history seed).
    {
        let resolve = {
            let screens = shared.screens.clone();
            let base = base.clone();
            Rc::new(move |path: &str| resolve_entry(&screens, &base, path))
                as Rc<dyn Fn(&str) -> Option<(&'static str, Box<dyn Any>, String)>>
        };
        let outlet_erased: Rc<dyn Any> = match shared.outlet.borrow().clone() {
            Some(node) => Rc::new(node),
            None => Rc::new(()),
        };
        // A link to a presented screen brings its parents, whatever is on
        // show (`link_parents`).
        let linked: Rc<dyn Fn(NavCommand, Option<Rc<str>>)> = {
            let weak = Rc::downgrade(&shared);
            let dispatch_group = dispatch_group.clone();
            Rc::new(move |cmd, link| {
                let mut group = match (&cmd, weak.upgrade()) {
                    (NavCommand::Push { name, url, .. }, Some(shared)) if shared.presented_routes.contains(name) => {
                        shared.link_parents(&join_path(&shared.base, url))
                    }
                    _ => Vec::new(),
                };
                group.push(cmd);
                dispatch_group(group, link)
            })
        };
        let weak = Rc::downgrade(&shared);
        let front: Rc<dyn Fn() -> Option<(String, QueryParams, bool)>> = {
            let weak = weak.clone();
            Rc::new(move || weak.upgrade()?.address_front())
        };
        let page: Rc<dyn Fn() -> Option<(String, QueryParams)>> = {
            let weak = weak.clone();
            Rc::new(move || weak.upgrade()?.address_page())
        };
        let in_fragment: Rc<dyn Fn(&str) -> bool> = {
            let screens = shared.screens.clone();
            let routes = shared.fragment_routes.clone();
            let base = base.clone();
            let initial = url_key(&shared.initial_path);
            Rc::new(move |path: &str| {
                resolve_entry(&screens, &base, path).is_some_and(|(route, _, rem)| {
                    let at = url_key(&consumed_prefix(path, &rem));
                    routes.contains(route) && at != "/" && at != initial
                })
            })
        };
        let open_over: Rc<dyn Fn(NavCommand, Option<Rc<str>>)> = {
            let dispatch_group = dispatch_group.clone();
            Rc::new(move |cmd, link| {
                let mut group = match (&cmd, weak.upgrade()) {
                    (NavCommand::Push { url, .. }, Some(shared)) => {
                        shared.fragment_parents(&join_path(&shared.base, url))
                    }
                    _ => Vec::new(),
                };
                group.push(cmd);
                dispatch_group(group, link)
            })
        };
        inbound::register(inbound::LiveNav {
            base: base.clone(),
            kind: NavSyncKind::Stack,
            resolve: resolve.clone(),
            active_path,
            active_query,
            dispatch: linked,
            tree: place.tree.clone(),
            inside: place.inside,
            in_fragment: in_fragment.clone(),
            front,
            page,
            open_over: shared.presenting.is_some().then_some(open_over),
        });
        let default_detail = shared.presenting.as_ref().filter(|p| p.default_written()).map(|_| {
            let weak = Rc::downgrade(&shared);
            Rc::new(move || weak.upgrade()?.default_in_address())
                as Rc<dyn Fn() -> Option<url_sync::DefaultAddress>>
        });
        // The history gets the screen the default took over too, so taking
        // it off again is the pop `fold_own_link` promises.
        // The screens over the page are told apart (`opened`).
        let over = now.as_ref().map_or(0, |o| o.over.len());
        let mut seeded_paths: Vec<String> =
            shared.stack.borrow().iter().filter(|e| !e.default).map(|e| with_query(&e.path, &e.query)).collect();
        seeded_paths.truncate(seeded_paths.len().saturating_sub(over).max(1));
        seeded_paths.extend(folded.clone().filter(|_| now.is_none()));
        let depth = seeded_paths.len();
        sync.register(NavSyncRegistration {
            kind: NavSyncKind::Stack,
            base: base.clone(),
            initial_full_path: shared.initial_path.clone(),
            active_path: initial_path,
            seeded_paths,
            depth,
            from_launch_url,
            resolve_entry: resolve,
            dispatch: dispatch.clone(),
            outlet: outlet_erased,
            tree: place.tree.clone(),
            inside: place.inside,
            in_fragment,
            default_detail,
            from_link,
        });
        if let (Some(opening), Some(paths)) = (&now, &opened) {
            sync.opened(paths, &opening.fragment, opening.source);
        }
        if folded.is_some() {
            shared.tell_folded(now.as_ref().map_or(seeded_history, |o| o.source != FragmentSource::History));
        }
        shared.sync_default_address(&sync);
    }

    crate::style_attach::on_teardown(move || drop(chrome));

    root
}

// ===========================================================================
// navigator_outlet
// ===========================================================================

/// The style of an outlet the author gave none: `content` grows with its
/// screen, otherwise it fills its parent (see [`mount_navigator_outlet`]).
///
/// It rides the STATIC-SHEET path (not a raw `StyleProp::Static` apply) so
/// it resolves through `apply_sheet` — which enrolls the outlet in the
/// theme cohort AND fills the theme's default text font.
///
/// The rules sit in the sheet's BASE layer, not behind
/// `with_computed("__navigator_outlet_fill", …)`. `outlet_fill_rules` is a
/// pure constant — no theme read, no runtime input — and
/// `computed.is_some()` is a premint disqualifier (the dump cannot
/// enumerate an arbitrary closure's key), so a computed wrapper would send
/// EVERY navigator outlet in every app to the live style engine. As a plain
/// constant sheet it premints, and the class it wears is identical on SSR
/// and on the client because both mint it from this one definition.
fn outlet_default_style(content: bool) -> StyleProp {
    fn outlet_sheet() -> Rc<runtime_shared::StyleSheet> {
        static KEY: u8 = 0;
        runtime_shared::cached_stylesheet(&KEY as *const u8 as usize, || {
            runtime_shared::StyleSheet::r#static(outlet_fill_rules()).premint_as("__navigator_outlet_fill")
        })
    }
    fn outlet_content_sheet() -> Rc<runtime_shared::StyleSheet> {
        static KEY: u8 = 0;
        runtime_shared::cached_stylesheet(&KEY as *const u8 as usize, || {
            runtime_shared::StyleSheet::r#static(outlet_scroll_content_rules())
                .premint_as("__navigator_outlet_scroll_content")
        })
    }
    let sheet = if content { outlet_content_sheet() } else { outlet_sheet() };
    crate::style_attach::IntoStyleProp::into_style_prop(runtime_shared::StyleApplication::new(sheet))
}

/// Mount a `navigator_outlet`: an empty container view (`mark_container`, like a plain container
/// view) whose sole child the enclosing navigator swaps. Style-less
/// outlets get the bounded, fillable flex default (`outlet_fill_rules`);
/// an author style REPLACES it entirely.
///
/// The outlet of a presented surface (`Presented::outlet`) is one too, with
/// the surface's screen as its child.
pub fn mount_navigator_outlet<H: NavCaps + 'static>(
    cx: &mut MountCx<'_, H>,
    prim: NavigatorOutletPrim,
    children: Vec<Element>,
) -> H::Node {
    let backend = cx.backend().clone();
    let mut node = backend.borrow_mut().create_view(&prim.a11y);
    backend.borrow_mut().mark_container(&node);
    cx.realize_children_into(&mut node, children);
    // Two defaults, one per placement (`outlet_fill_rules`): filling a
    // bounded parent, or, in scroll content (an outlet in a page
    // scroller with a footer after it), growing with its screen. An
    // author style replaces either and opts out of the choice.
    let content = prim.style.is_none() && nav_scroll::in_scroll_content();
    let style = prim.style.unwrap_or_else(|| outlet_default_style(content));
    attach_style(&backend, &node, style);
    if let Some(surface) = prim.surface {
        present::seat_surface_outlet::<H>(&backend, &node, surface);
        return node;
    }
    // Record into the innermost active capture cell so the enclosing
    // navigator can address this node for screen swaps.
    outlet_capture_record::<H::Node>(&node);
    OUTLET_SCROLL.with(|s| {
        if let Some(top) = s.borrow().last() {
            *top.borrow_mut() = OutletScroll { around: nav_scroll::innermost(), content };
        }
    });
    OUTLET_FRAME.with(|s| {
        if let Some(top) = s.borrow().last() {
            *top.borrow_mut() = Some(runtime_world::context_frame());
        }
    });
    #[cfg(feature = "robot")]
    OUTLET_ROBOT.with(|s| {
        if let Some(top) = s.borrow().last() {
            *top.borrow_mut() = Some(crate::robot::capture_parent());
        }
    });
    node
}

#[cfg(test)]
mod route_rank_tests {
    //! Route resolution specificity. The bug was a
    //! tie broken by `HashMap` iteration order, which std seeds randomly
    //! PER MAP — so each case below builds a fresh map many times, in
    //! both registration orders. Pre-fix, every map whose iteration
    //! reached the param route first resolved to it; the chance that all
    //! `ROUNDS` maps happened to iterate the literal first is 2^-ROUNDS.
    //! Post-fix the ranking is total, so the result never depends on
    //! the seed.
    use super::*;
    use crate::prims::NavConfig;

    const ROUNDS: usize = 64;

    fn entry(path: &'static str) -> NavScreenEntry {
        NavScreenEntry {
            path,
            build: Rc::new(|_| panic!("route_rank tests never build a screen")),
            from_segments: Rc::new(|_| Some(Box::new(()) as Box<dyn Any>)),
            order: 0,
        }
    }

    /// Regression: a remote component's command naming a screen this
    /// navigator lacks, or a url its route doesn't match, PANICKED the app.
    /// It is refused now (no navigation); a matching one still resolves.
    #[test]
    fn regression_an_unresolvable_remote_command_is_refused_not_a_panic() {
        let screens = screens(&[("home", "/"), ("item", "/item/:id")]);
        let push = |name: &'static str, url: &str| NavCommand::Push {
            name,
            url: url.to_string(),
            params: Box::new(crate::prims::ParamsFromUrl),
            query: Default::default(),
        };
        assert!(params_from_url(&screens, push("missing", "/x")).is_none(), "no such screen");
        assert!(params_from_url(&screens, push("item", "/other/3")).is_none(), "url doesn't match the route");
        assert!(params_from_url(&screens, push("item", "/item/3")).is_some());
    }

    fn screens(routes: &[(&'static str, &'static str)]) -> HashMap<&'static str, NavScreenEntry> {
        let mut config = NavConfig { initial: routes[0].0, initial_path: routes[0].1, screens: HashMap::new() };
        for (name, path) in routes {
            config.insert_screen(name, entry(path));
        }
        config.screens
    }

    /// Resolve `path` against `routes` in both registration orders,
    /// `ROUNDS` fresh maps each, through BOTH resolvers; every
    /// resolution must name `want`.
    fn assert_resolves(routes: [(&'static str, &'static str); 2], path: &str, want: &str) {
        let reversed = [routes[1], routes[0]];
        for order in [routes, reversed] {
            for _ in 0..ROUNDS {
                let map = screens(&order);
                let (prefix, _, rem) = resolve_entry(&map, "", path).expect("resolves");
                assert_eq!((prefix, rem.as_str()), (want, ""), "resolve_entry {path} with {order:?}");
                let (full, _) = match_path(&map, "", path).expect("matches");
                assert_eq!(full, want, "match_path {path} with {order:?}");
            }
        }
    }

    #[test]
    fn regression_literal_route_beats_param_sibling_at_equal_length() {
        assert_resolves([("new", "/new"), ("item", "/:id")], "/new", "new");
        // The param route still owns every other value.
        assert_resolves([("new", "/new"), ("item", "/:id")], "/p1", "item");
    }

    #[test]
    fn regression_nested_literal_route_beats_param_sibling() {
        assert_resolves([("new", "/users/new"), ("user", "/users/:id")], "/users/new", "new");
        assert_resolves([("new", "/users/new"), ("user", "/users/:id")], "/users/u1", "user");
    }

    #[test]
    fn regression_equally_specific_routes_resolve_in_registration_order() {
        // Neither pattern is more specific — the first registered wins,
        // every time, instead of whichever the map seed iterates first.
        for _ in 0..ROUNDS {
            let map = screens(&[("by-id", "/:id"), ("by-slug", "/:slug")]);
            assert_eq!(resolve_entry(&map, "", "/x").unwrap().0, "by-id");
            assert_eq!(match_path(&map, "", "/x").unwrap().0, "by-id");
            let map = screens(&[("by-slug", "/:slug"), ("by-id", "/:id")]);
            assert_eq!(resolve_entry(&map, "", "/x").unwrap().0, "by-slug");
            assert_eq!(match_path(&map, "", "/x").unwrap().0, "by-slug");
        }
    }

    #[test]
    fn more_segments_still_outrank_more_literals() {
        // `/:org/:id` consumes two segments; `/new` only one. Prefix
        // resolution keeps preferring the longer consumption (the nested
        // navigator contract), literal count only breaks ties below it.
        let map = screens(&[("new", "/new"), ("deep", "/:org/:id")]);
        assert_eq!(resolve_entry(&map, "", "/new/x").unwrap().0, "deep");
    }

    #[test]
    fn re_registering_a_route_keeps_its_original_order() {
        let mut config = NavConfig { initial: "a", initial_path: "/:a", screens: HashMap::new() };
        config.insert_screen("a", entry("/:a"));
        config.insert_screen("b", entry("/:b"));
        config.insert_screen("a", entry("/:a"));
        config.insert_screen("c", entry("/:c"));
        let orders: Vec<_> = ["a", "b", "c"].iter().map(|n| config.screens[n].order).collect();
        assert_eq!(orders, [0, 1, 2]);
    }
}
