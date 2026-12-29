//! Regions: publishing content into a place an ancestor owns.
//!
//! A component often needs to contribute UI to a place it does not
//! render: a page adding buttons to the app shell's header, a screen
//! adding breadcrumbs to a toolbar, a form adding a "Save" action to a
//! sticky footer. Props can't carry that when the region's owner is
//! several levels up and the intermediate components know nothing about
//! the content.
//!
//! Regions close that gap without a portal. This is pure scene-level
//! composition: a signal, a context entry, and a keyed list. No new
//! primitive, no backend method, no window-level mount. (A `portal`
//! escapes to the *host root*; a region renders inside the ordinary layout
//! tree, wherever the outlet sits.)
//!
//! "Slot" means something else: UI passed *into* a component. These names
//! were `Slot` / `fill_slot` / `slot_outlet`; the old ones are deprecated
//! and go at the next major (see [`Slot`]).
//!
//! # Why this is in the framework, not a component library
//!
//! A region is an **interop protocol** between components that don't know
//! each other. If it shipped inside one component library, a page built
//! on library A could not fill a region rendered by library B, and an app
//! using neither would have to invent a third incompatible copy. A
//! protocol belongs below the libraries that speak it.
//!
//! It earns the placement without growing the parts of the framework that
//! CLAUDE.md §3 protects: no primitive, no payload type, no `Host` method,
//! no capability-trait method, no backend work. It sits in `glue` next to
//! `reducer` / `watch` / `when` / `each_keyed` (authoring composition over
//! the kernel) and, being generic over the region type, codegens nothing at
//! all for an app that never names one.
//!
//! # Usage
//!
//! A region is identified by a marker **type**, not a string: the same
//! rule `provide`/`inject` documents for disambiguation. Two crates can
//! both ship a `HeaderActions` region without colliding, and a typo is a
//! compile error rather than a silently-empty region.
//!
//! ```ignore
//! use runtime_core::{fill_region, region_outlet, Region};
//!
//! // 1. Declare the region (one line, anywhere both sides can name it).
//! pub struct HeaderActions;
//! impl Region for HeaderActions {}
//!
//! // 2. The owner renders the outlet.
//! #[component]
//! fn AppShell(children: Vec<Element>) -> Element {
//!     ui! {
//!         view(style = shell) {
//!             view(style = header) {
//!                 Typography(content = "My App".to_string())
//!                 region_outlet::<HeaderActions>()
//!             }
//!             view(style = body) { children }
//!         }
//!     }
//! }
//!
//! // 3. Any descendant fills it, from its component body.
//! #[component]
//! fn SettingsPage() -> Element {
//!     let dirty = signal(false);
//!     fill_region::<HeaderActions>(move || ui! {
//!         Button(label = "Save", disabled = !dirty.get(), on_click = save)
//!     });
//!     ui! { view() { /* …page body… */ } }
//! }
//! ```
//!
//! The fill is withdrawn automatically when `SettingsPage` unmounts:
//! navigate away and the header button disappears with the page.
//!
//! # What a fill actually stores
//!
//! A **builder**, `Rc<dyn Fn() -> Element>` — never an `Element`. An
//! `Element` is a single-use blueprint that `realize` consumes; it isn't
//! `Clone` and can't be parked in a signal and re-rendered. Every
//! render-elsewhere mechanism in this repo carries a builder for that
//! reason (see `ToastEntry::render`).
//!
//! Because the builder is a closure, reactivity works the way it does
//! everywhere else: capture the filler's signals and the region content
//! re-renders on its own. Conditional content goes *inside* the builder
//! (`ui!`'s `if` / `when`), not around the `fill_region` call — the call
//! runs once, at build.
//!
//! # Ordering, and why the feed is world-lifetime
//!
//! Publish and render are order-independent: the feed for a region type is
//! created lazily at world root by whichever side touches it first, so it
//! does not matter whether the filler or the outlet runs first. Scoping
//! the feed to the outlet's component instead would have made
//! `ui! { AppShell { SettingsPage() } }` fail outright: a `ui!` children
//! block builds bottom-up, so `SettingsPage`'s body runs *before*
//! `AppShell`'s and would find no provider to inject.
//!
//! A fill is an ordinary staged write, so content appears on the next
//! flush — including on the very first mount. That is not a visible
//! flash: an app's boot path realizes the tree and flushes before the
//! first paint (`backend_web::start_in` does exactly this), so the region
//! is populated by the time anything renders. In a test harness it means
//! `mount` then `flush` before asserting.
//!
//! World-lifetime is the same call the toast queue makes, for the same
//! reason, and it carries the same consequence: **one outlet per region
//! type per world.** Mount two and both render the same content. Two
//! regions that should hold different content are two region types — which
//! costs one line each. [`region_outlet`] logs a warning if it catches a
//! second live outlet.
//!
//! The feed holds one arena slot per region type for the life of the
//! world. Entries themselves are reclaimed on withdrawal.
//!
//! # Scope inversion — the one sharp edge
//!
//! The content subtree is realized inside the **outlet's** scope, while
//! the builder captures signals owned by the **filler**. The filler is
//! usually the shorter-lived of the two, so withdrawal has to be exact:
//! if a dead filler's entry stayed in the feed, a later rebuild would
//! read through a freed handle and abort with `stale-signal-handle`.
//!
//! [`fill_region`] anchors withdrawal with `on_scope_drop`, so the entry
//! leaves the feed in the same flush that tears the filler down and the
//! content unrealizes with it. That is why filling is a call in a
//! component *body* — the body's scope is the lifetime being tracked.
//! Calling it from a detached position (outside any world) is inert.
//!
//! # When NOT to use a region
//!
//! If the region's owner is reachable through props, pass an element or a
//! builder prop instead — `Alert`'s `action`, `List`'s `leading`, or
//! `Autocomplete`'s `header`/`footer` builders. Those are direct, need no
//! shared key, and place no constraint on how many hosts exist. Regions are
//! for the case where props genuinely cannot reach.

use std::cell::Cell;
use std::marker::PhantomData;
use std::rc::Rc;

use runtime_scene::Element;
use runtime_shared::log_warn;
use runtime_world::{inject, on_scope_drop, provide, signal, unscoped, Signal};

use crate::glue::{each_keyed, EachKey, EachRowBuild};

// =============================================================================
// Region identity
// =============================================================================

/// Marks a type as a region key.
///
/// Implement it on a unit struct; the type is the region's identity, so
/// nothing else is needed:
///
/// ```ignore
/// pub struct HeaderActions;
/// impl Region for HeaderActions {}
/// ```
///
/// The trait is an explicit opt-in rather than a blanket `T: 'static`
/// bound so a region key can't be confused with an unrelated context type,
/// and so `fill_region::<String>(…)` doesn't compile.
pub trait Region: 'static {}

/// The deprecated name of [`Region`].
///
/// A real trait rather than a `pub use` alias: `#[deprecated]` does nothing
/// on a re-export, and apps have `impl Slot for Marker {}`, which keeps
/// compiling (and makes `Marker` a [`Region`]) through the blanket impl
/// below. Goes at the next major.
#[deprecated(note = "renamed to `Region`; `Slot` goes at the next major")]
pub trait Slot: 'static {}

#[allow(deprecated)]
impl<T: Slot> Region for T {}

// =============================================================================
// Feed
// =============================================================================

/// One published contribution to a region.
#[derive(Clone)]
struct RegionEntry {
    /// Process-unique, monotonic. Doubles as the keyed list's row key and
    /// as the tie-break that keeps equal-`order` fills in publish order.
    seq: u64,
    order: i32,
    build: Rc<dyn Fn() -> Element>,
}

/// The feed's signal carries `Vec<RegionEntry>`, and the kernel's guarded
/// `set` needs `PartialEq` on the payload. `seq` alone identifies an
/// entry (it is monotonic and never reused), but `order` and closure
/// identity are compared too so a same-`seq` rewrite can't be mistaken
/// for a no-op write. Closure identity is pointer equality — the only
/// honest comparison available for an `Rc<dyn Fn>`. Same shape as
/// `ToastEntry`'s impl, for the same reason.
impl PartialEq for RegionEntry {
    fn eq(&self, other: &Self) -> bool {
        self.seq == other.seq
            && self.order == other.order
            && Rc::ptr_eq(&self.build, &other.build)
    }
}

/// The per-region-type context entry: the published entries plus a live
/// count of mounted outlets (for the duplicate-outlet diagnostic).
struct RegionFeed<S: Region> {
    entries: Signal<Vec<RegionEntry>>,
    outlets: Rc<Cell<usize>>,
    /// `fn() -> S` rather than `S` so the marker imposes no variance or
    /// auto-trait obligations on the key type.
    _region: PhantomData<fn() -> S>,
}

// Hand-written: `#[derive(Clone)]` on a generic struct would demand
// `S: Clone`, which a marker type has no reason to be.
impl<S: Region> Clone for RegionFeed<S> {
    fn clone(&self) -> Self {
        RegionFeed {
            entries: self.entries,
            outlets: Rc::clone(&self.outlets),
            _region: PhantomData,
        }
    }
}

runtime_tls::thread_local! {
    static NEXT_SEQ: Cell<u64> = const { Cell::new(0) };
}

fn next_seq() -> u64 {
    NEXT_SEQ.with(|n| {
        let v = n.get();
        n.set(v.wrapping_add(1));
        v
    })
}

/// The feed for region `S` in the ambient world, created on first touch.
///
/// World-rooted via `unscope` — see the module docs. A scope-owned
/// provision would die with whichever side happened to touch the region
/// first, and the other side would then build a second, unrendered feed.
///
/// Requires an ambient world (`inject` and `signal` both do). Every
/// public entry point here is documented as body/render-position only.
fn feed<S: Region>() -> RegionFeed<S> {
    if let Some(existing) = inject::<RegionFeed<S>>() {
        return existing;
    }
    unscoped(|| {
        let created = RegionFeed::<S> {
            entries: signal(Vec::new()),
            outlets: Rc::new(Cell::new(0)),
            _region: PhantomData,
        };
        provide(created.clone());
        created
    })
}

// =============================================================================
// Filling
// =============================================================================

/// Publish `content` into region `S`, withdrawing it when the calling
/// scope drops.
///
/// Call from a component body. The closure is the *content builder* — it
/// runs where the outlet renders, not here, and re-runs only if the
/// contribution is remounted, so reactive content should read its
/// signals inside the closure (or inside the `ui!` tree it returns).
///
/// Several components may fill the same region; all of them render. Use
/// [`fill_region_at`] to control their relative order.
///
/// ```ignore
/// fill_region::<HeaderActions>(move || ui! {
///     Button(label = "Save", on_click = save.clone())
/// });
/// ```
pub fn fill_region<S: Region>(content: impl Fn() -> Element + 'static) {
    fill_region_at::<S>(0, content);
}

/// [`fill_region`] with an explicit sort key.
///
/// Entries render by ascending `order`; ties break by publish order, so
/// equal-`order` fills keep the sequence they were published in. Order is
/// a plain `i32` so a contribution can deliberately sit before the
/// default-`0` ones (`-10`) without every other call site being renumbered.
pub fn fill_region_at<S: Region>(order: i32, content: impl Fn() -> Element + 'static) {
    let entries = feed::<S>().entries;
    let seq = next_seq();
    let entry = RegionEntry {
        seq,
        order,
        build: Rc::new(content),
    };
    // `update`, not `set(get() + …)`: it reads the STAGED value (falling
    // back to the committed one), so two fills published in the same turn
    // compose instead of the second clobbering the first. Two sibling
    // components filling one region during a single build is the normal
    // case, not an edge case.
    entries.update(move |list| {
        let mut next = list.clone();
        next.push(entry);
        next
    });
    // The withdrawal is the load-bearing half: the builder captures this
    // scope's signals, and they are freed when the scope drops. Removing
    // the entry in the same flush is what keeps the outlet from rebuilding
    // a row over freed handles (`stale-signal-handle`).
    //
    // `on_scope_drop`, not `on_cleanup`: a component body is not an effect
    // run, and `on_cleanup` panics there. Inside an effect, `on_scope_drop`
    // defers to `on_cleanup` on its own, which is also correct — a fill
    // made during an effect run belongs to that run.
    on_scope_drop(move || {
        entries.update(move |list| list.iter().filter(|e| e.seq != seq).cloned().collect());
    });
}

// =============================================================================
// Rendering
// =============================================================================

/// Render everything published into region `S`, in order.
///
/// Returns an element to drop wherever the content belongs — no wrapper
/// needed, so the entries become children of whatever encloses it:
///
/// ```ignore
/// ui! {
///     view(style = header_bar) {
///         Typography(content = title)
///         region_outlet::<HeaderActions>()
///     }
/// }
/// ```
///
/// The outlet is a keyed list, which inherits the same host-dependent
/// behavior every `for` in `ui!` has. Where the host splices children —
/// web, iOS, Android, macOS — the entries are spliced directly into the
/// enclosing parent, an empty region occupies nothing at all, and a fill
/// that stays published keeps its live subtree (and its local state)
/// while a *different* fill arrives or leaves. On a host without splice
/// support (`Host::supports_splice() == false`, e.g. the wgpu scene) the
/// list lives under one anchor node and rebuilds wholesale on every
/// change. Region content should therefore not assume its subtree survives
/// an unrelated fill on every backend — put state that must persist in
/// the *filler's* scope, where the builder captures it, rather than
/// inside the built content.
///
/// Mount exactly one outlet per region type; see the module docs on why the
/// feed is world-lifetime. A second live outlet renders duplicate content
/// and logs a warning.
pub fn region_outlet<S: Region>() -> Element {
    let feed = feed::<S>();
    let entries = feed.entries;

    // Duplicate-outlet diagnostic. The counter tracks LIVE outlets, so a
    // remount (route swap back to the same shell) doesn't accumulate.
    let outlets = feed.outlets;
    outlets.set(outlets.get() + 1);
    if outlets.get() > 1 {
        log_warn!(
            "region_outlet::<{}>: {} outlets are mounted for this region — every one of \
             them renders the same content. A region's feed is world-lifetime, so two \
             regions that should hold different content need two region types.",
            std::any::type_name::<S>(),
            outlets.get()
        );
    }
    let release = Rc::clone(&outlets);
    on_scope_drop(move || release.set(release.get().saturating_sub(1)));

    each_keyed(move || {
        let mut list = entries.get();
        // `seq` is monotonic, so it is also the publish order — the tie
        // break that makes equal-`order` fills stable rather than
        // dependent on whatever order the feed happens to hold.
        list.sort_by_key(|e| (e.order, e.seq));
        list.into_iter()
            .map(|entry| {
                let build = entry.build;
                let row: EachRowBuild = Box::new(move || vec![build()]);
                (EachKey::new(entry.seq), row)
            })
            .collect()
    })
}

/// Whether region `S` currently has any content, as a **tracked** read.
///
/// For chrome that should collapse when nothing is published — a header
/// bar with padding and a border shouldn't render an empty strip:
///
/// ```ignore
/// ui! {
///     view() {
///         if region_is_filled::<HeaderActions>() {
///             view(style = header_bar) { region_outlet::<HeaderActions>() }
///         }
///     }
/// }
/// ```
///
/// Because the read is tracked, the branch re-evaluates as fills come and
/// go — no manual subscription.
pub fn region_is_filled<S: Region>() -> bool {
    feed::<S>().entries.with(|list| !list.is_empty())
}

// =============================================================================
// Deprecated names (go at the next major)
// =============================================================================

/// The deprecated name of [`fill_region`].
#[deprecated(note = "renamed to `fill_region`; `fill_slot` goes at the next major")]
pub fn fill_slot<S: Region>(content: impl Fn() -> Element + 'static) {
    fill_region::<S>(content);
}

/// The deprecated name of [`fill_region_at`].
#[deprecated(note = "renamed to `fill_region_at`; `fill_slot_at` goes at the next major")]
pub fn fill_slot_at<S: Region>(order: i32, content: impl Fn() -> Element + 'static) {
    fill_region_at::<S>(order, content);
}

/// The deprecated name of [`region_outlet`].
#[deprecated(note = "renamed to `region_outlet`; `slot_outlet` goes at the next major")]
pub fn slot_outlet<S: Region>() -> Element {
    region_outlet::<S>()
}

/// The deprecated name of [`region_is_filled`].
#[deprecated(note = "renamed to `region_is_filled`; `slot_is_filled` goes at the next major")]
pub fn slot_is_filled<S: Region>() -> bool {
    region_is_filled::<S>()
}
