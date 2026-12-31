//! The native engine: the in-process arena every app runs. See
//! [`crate::engine`] for the seam this implements and why it exists.
//!
//! Values arrive and leave type-erased (`Box<dyn AnySignal>`), and creation
//! returns raw `(slot, gen)` pairs that the typed layer wraps into handles;
//! a one-entry world cache sits in front of the registry (see
//! `Tls::cached_arena`); `world_drop` is keyed by id (a `World` does not
//! hold its arena), running cleanups before the world unregisters; and the
//! thread-local's own `Drop` runs the cleanups of worlds still registered
//! when the thread ends.

use std::any::{Any, TypeId};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};

use rustc_hash::FxHashMap;

use crate::engine::{Access, AnySignal, EffectClass, Engine, StoredKey, WorldId};
#[cfg(feature = "hot-reload")]
use crate::engine::ValueType;
use crate::SiteLoc;

/// The native engine. Zero-sized: its state is the thread-local below.
pub(crate) struct Native;

/// A context key. The typed layer keys context by `TypeId`; the bridge
/// (`crate::bridge`) keys a remote bundle's context by an id the bundle
/// assigns, because the bundle's `TypeId`s mean nothing in this binary.
/// The two never collide: they are different variants.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) enum CtxKey {
    Type(TypeId),
    #[cfg_attr(not(any(test, feature = "bridge")), allow(dead_code))]
    Foreign(u64),
}

/// Where the code running now sits in a tree, as `inject` sees it.
///
/// Context follows the tree: a provision made while a tree builds is
/// visible to the part of the tree built inside its provider, and to
/// nothing else. The kernel cannot see the tree, so the layers that walk
/// it carry this frame along: a component body builds inside one, a
/// realize walk and every reactive region re-enter the frame they were
/// created in, and an effect runs inside the frame it was created in.
#[derive(Clone, Default)]
pub(crate) enum CtxFrame {
    /// Not building or realizing a tree (app setup, a test, an event
    /// handler): `inject` sees the newest live provision in the world.
    #[default]
    Outside,
    /// Inside a tree: the owned provisions this spot is inside of,
    /// innermost first. `inject` walks it, then falls back to the
    /// world-wide provisions (see [`CtxEntry::global`]).
    Tree(Option<Rc<CtxLink>>),
}

impl CtxFrame {
    /// The same frame: both outside, or the same chain.
    pub(crate) fn same(&self, other: &CtxFrame) -> bool {
        match (self, other) {
            (CtxFrame::Outside, CtxFrame::Outside) => true,
            (CtxFrame::Tree(a), CtxFrame::Tree(b)) => match (a, b) {
                (None, None) => true,
                (Some(a), Some(b)) => Rc::ptr_eq(a, b),
                _ => false,
            },
            _ => false,
        }
    }

    /// This frame if it is inside a tree, else the root of a new one.
    pub(crate) fn into_tree(self) -> CtxFrame {
        match self {
            CtxFrame::Outside => CtxFrame::Tree(None),
            tree => tree,
        }
    }
}

/// One owned provision on a [`CtxFrame`] chain. Names the entry by id, so
/// a retracted entry is skipped and what it shadowed shows through.
pub(crate) struct CtxLink {
    world: WorldId,
    key: CtxKey,
    id: u64,
    parent: Option<Rc<CtxLink>>,
}

// ============================================================================
// The one thread-local — registry of live worlds + every transient stack.
// Consulted at handle use time (routing) and at creation time (ambient).
// Nothing here owns reactive state except the registry's arena Rcs; the
// stacks are empty at rest.
// ============================================================================

/// `(effect slot, effect generation)` — how a signal's subscriber list and
/// the running-effect stack identify an effect without owning it.
type EffectKey = (u32, u32);

struct Tls {
    /// Live worlds. A handle whose id is absent here belongs to a dead world.
    worlds: FxHashMap<WorldId, Rc<WorldArena>>,
    /// Ambient *creation* context: the world the free `signal()`/`effect()`/
    /// `provide()` fns create into. A stack, so worlds nest.
    enter_stack: Vec<WorldId>,
    /// The effects currently executing, innermost last (they nest when an
    /// effect body creates another effect, or flushes another world). A
    /// tracked read subscribes the TOP entry — and only if that effect lives
    /// in the signal's world; see `maybe_subscribe` for why.
    effect_stack: Vec<(WorldId, u32, u32)>,
    /// Per-running-effect dependency collection frames, parallel to
    /// `effect_stack`. A tracked read appends `(signal_slot, signal_gen)`
    /// to the TOP frame; the run's end RECONCILES the frame against the
    /// effect's previous dep set (`reconcile_deps`). This is the
    /// stable-deps fast path: an effect whose reads are identical run to
    /// run (the overwhelmingly common shape — style bindings, text
    /// bindings) touches NO subscriber list on re-run. Not
    /// unsubscribe-all + re-subscribe: that is O(subscribers) per
    /// operation — quadratic for N same-signal subscribers per commit,
    /// measured as the dominant cost of the js-framework-bench
    /// shared-style fan-out (1k effects × 1k entry scans).
    pending_deps: Vec<Vec<(u32, u32)>>,
    /// Every running effect with its world, innermost last. A new effect's
    /// creator is the innermost running effect of its world, and its depth
    /// one more than the creator's. Unlike `effect_stack`, [`unanchored`]
    /// leaves this alone: the scene builds a branch unanchored inside its
    /// driver's run, and the branch's effects are still the driver's.
    owners: Vec<(WorldId, Rc<EffectData>)>,
    /// In-flight ownership collectors (see [`collect_owned`]), innermost
    /// last. Signal/effect creations register into the top collector; with
    /// none active they are world-root-owned.
    collectors: Vec<Vec<OwnedItem>>,
    /// One id per entry of `collectors`, in step with it: which collection
    /// is the innermost one (`collector_id`). Never reused on a thread.
    collector_ids: Vec<u64>,
    /// The id the next collection gets.
    next_collector_id: u64,
    /// Depth of nested [`untrack`] scopes. Tracking is suspended globally
    /// (across all worlds) while non-zero — see `untrack` for the rationale.
    untrack_depth: u32,
    /// Depth of in-progress flushes across all worlds on this thread.
    /// Non-zero ⇒ [`is_flushing`] is true.
    flush_depth: u32,
    /// One-entry cache in front of `worlds`: the last world resolved and its
    /// arena. Almost every access on a thread is to the same world, so the
    /// common case is a compare instead of a hash + probe.
    ///
    /// Why it exists: before the engine seam the optimizer happened to
    /// inline the `worlds` lookup into every signal operation; after it, at
    /// opt-level "z" without LTO (the web release profile) it stopped, and
    /// the lookup's out-of-line calls measured +14% on untracked reads.
    /// Inlining hints moved the cost between profiles rather than removing
    /// it. The cache makes the hot path independent of that decision.
    ///
    /// INVARIANT: never names a dead world. `world_drop` clears it in the
    /// same step that unregisters the world, and world ids are never
    /// reused, so a cache hit is exactly as live as a `worlds` hit. `Cell` /
    /// `RefCell` so a lookup can refresh it under the shared borrow that
    /// lookups take.
    cached_id: Cell<WorldId>,
    cached_arena: RefCell<Option<Rc<WorldArena>>>,
    /// The thread's end is the process's: see
    /// [`leave_worlds_at_thread_end`].
    leave_at_end: bool,
    /// Where the running code sits in a tree, for `inject` (see
    /// [`CtxFrame`]).
    ctx_frame: CtxFrame,
}

impl Tls {
    /// Resolve `world` through the cache, falling back to the registry and
    /// caching the result. Clones the `Rc` out; never runs user code.
    #[inline]
    fn lookup(&self, world: WorldId) -> Option<Rc<WorldArena>> {
        if self.cached_id.get() == world {
            if let Some(arena) = &*self.cached_arena.borrow() {
                return Some(Rc::clone(arena));
            }
        }
        let arena = self.worlds.get(&world).cloned()?;
        self.cached_id.set(world);
        // The replaced entry is a clone of a registered world's Rc (it is
        // cleared on unregister), so dropping it here frees nothing.
        *self.cached_arena.borrow_mut() = Some(Rc::clone(&arena));
        Some(arena)
    }
}

/// The thread is ending with worlds still registered (held past the
/// kernel's own thread-locals, e.g. in an app thread-local): run their
/// effects' cleanups now, as `world_drop` would have. A `World` is only an
/// id, so one dropped AFTER this point finds no arena and can't run them —
/// before the engine seam it held its arena, and its cleanups ran at that
/// drop. Cleanups run once either way (`run_cleanups` takes them). Kernel
/// access from a cleanup here sees dead worlds: the thread-local is being
/// destroyed, as it was at a post-teardown drop.
impl Drop for Tls {
    fn drop(&mut self) {
        if self.leave_at_end {
            std::mem::forget(std::mem::take(&mut self.worlds));
            std::mem::forget(self.cached_arena.take());
            return;
        }
        let worlds: Vec<Rc<WorldArena>> = self.worlds.values().cloned().collect();
        for arena in worlds {
            let datas: Vec<Rc<EffectData>> =
                arena.effects.borrow().iter().filter_map(|slot| slot.data.clone()).collect();
            for data in datas {
                run_cleanups(&data);
            }
        }
    }
}

impl Tls {
    fn new() -> Self {
        Tls {
            worlds: FxHashMap::default(),
            enter_stack: Vec::new(),
            effect_stack: Vec::new(),
            pending_deps: Vec::new(),
            owners: Vec::new(),
            collectors: Vec::new(),
            collector_ids: Vec::new(),
            next_collector_id: 1,
            untrack_depth: 0,
            flush_depth: 0,
            cached_id: Cell::new(0),
            cached_arena: RefCell::new(None),
            leave_at_end: false,
            ctx_frame: CtxFrame::Outside,
        }
    }
}

runtime_tls::thread_local! {
    static TLS: RefCell<Tls> = RefCell::new(Tls::new());
}

/// The next world id. Process-wide, not a field of [`Tls`]: Android's
/// thread-locals re-initialise when touched after their destructor
/// (`runtime_tls::table`), so one thread can go through two `Tls` values. A
/// count that restarted with the second would give a new world the id of a
/// dead one, and a handle left over from the dead world, read by another
/// thread-local's destructor, would resolve into the new world's arena.
static NEXT_WORLD: AtomicU32 = AtomicU32::new(1);

/// See the crate root's `leave_worlds_at_thread_end`.
pub(crate) fn leave_worlds_at_thread_end() {
    with_tls(|t| t.leave_at_end = true);
}

/// Short-lived TLS access. Never call user code inside `f` — the RefCell
/// borrow is held for its duration.
fn with_tls<R>(f: impl FnOnce(&mut Tls) -> R) -> R {
    TLS.with(|t| f(&mut t.borrow_mut()))
}

/// Resolve a handle's world to its arena. `None` means the world is dead
/// (dropped, or the handle crossed to another thread, or the thread is
/// tearing down its TLS) — callers decide whether that is a panic (reads)
/// or a silent no-op (writes, frees).
pub(crate) fn arena_of(world: WorldId) -> Option<Rc<WorldArena>> {
    TLS.try_with(|t| t.borrow().lookup(world)).ok().flatten()
}

/// The ambient world's arena, if code is running inside a live one. Only the
/// bridged engine asks without panicking.
#[cfg(any(test, feature = "bridge", feature = "loopback-engine", idealyst_stream_guest))]
pub(crate) fn try_ambient() -> Option<Rc<WorldArena>> {
    TLS.try_with(|t| {
        let t = t.borrow();
        t.enter_stack.last().and_then(|&id| t.lookup(id))
    })
    .ok()
    .flatten()
}

/// Run `f` against the ambient world, or panic with
/// [`outside_world_message`] naming `what` (`"signal()"`, `"inject()"`, …)
/// when no world is entered. Only *creation*-side APIs (free `signal()`,
/// `effect()`, `provide()`, …) consult the ambient world; handle *use*
/// routes through the handle's own world id.
pub(crate) fn with_ambient<R>(what: &str, f: impl FnOnce(&Rc<WorldArena>) -> R) -> R {
    let arena = TLS.with(|t| {
        let t = t.borrow();
        t.enter_stack.last().and_then(|&id| t.lookup(id))
    });
    match arena {
        Some(arena) => f(&arena),
        None => panic!("{}", outside_world_message(what)),
    }
}

/// The panic for creating reactive state, or injecting context, with no
/// world entered. Almost always a call from an event handler or another
/// callback (a timer, a task, a platform listener): those run outside any
/// build, so there is nothing to own what they would create, and entering
/// a world for them would only turn the panic into a leak. The message
/// says that and names the fix, because the bare fact ("outside
/// World::enter") does not tell an app author what they did. Keeps the
/// phrase "called outside World::enter", which tests and docs match on.
pub(crate) fn outside_world_message(what: &str) -> String {
    format!(
        "idealyst[created-outside-build] {what} called outside World::enter: reactive state can only \
         be created while a component builds. This is usually a call in an event handler or \
         another callback (on_click, on_select, on_key, a timer, an async task), which runs \
         after the build with nothing to own what it creates. Make the handler with \
         `handle(move || …)` in the component body: it remembers the component, which then owns \
         what the handler creates. Or create the state in the component body and set it from the \
         callback. For inject(), inject in the body and move the value into the callback. The \
         `create-in-handler` lint flags the direct cases."
    )
}


pub(crate) struct WorldArena {
    pub(crate) id: WorldId,
    pub(crate) signals: RefCell<Vec<SignalSlot>>,
    free_signals: RefCell<Vec<u32>>,
    effects: RefCell<Vec<EffectSlot>>,
    free_effects: RefCell<Vec<u32>>,
    /// Signal slots with a staged `next` (or a forced notify), awaiting
    /// commit. Deduped via `SignalSlot::queued`. Empty at rest.
    staged: RefCell<Vec<u32>>,
    /// World context: for each type, every live provision, newest last.
    /// Which one `inject` sees depends on where it runs (see
    /// [`CtxFrame`]): inside a tree, the innermost one on its chain, else
    /// the newest world-wide one; outside any tree, the newest. A list
    /// rather than a single slot because provisions are owned (see
    /// [`CtxEntry`]): retracting a shadowed entry must leave its shadower
    /// in place, and retracting a shadower must re-expose what it shadowed.
    context: RefCell<FxHashMap<CtxKey, Vec<CtxEntry>>>,
    /// Hands out [`CtxEntry::id`]. Monotonic per world; never reused, so an
    /// id identifies one provision for the world's whole life.
    next_ctx_id: Cell<u64>,
    flushing: Cell<bool>,
    /// The rank the next Derivation gets (see `DerivationState::rank`). Starts
    /// at 1, so every derivation outranks the plain signals' 0.
    next_rank: Cell<u64>,
    /// Counts flush rounds for the world's whole life, so a per-round tally
    /// (`DerivationState::settle`) can tell a new round from the last one without
    /// being reset.
    round: Cell<u64>,
    /// Bumped whenever a signal that has readers gets a higher rank, so a
    /// derivation's cached rank check (`DerivationState::ranked_at`) knows to
    /// look again.
    rank_epoch: Cell<u64>,
    /// Stored values (`Stored<T>`, the storage of `Reactive<T>`), one slab
    /// per value type. See [`StoredArena`].
    stored: RefCell<StoredArena>,
}

/// One `provide`d value.
///
/// `id` is what an owning scope retracts on teardown. It has to be an id
/// and not "the top of the stack": between a provision and its retraction,
/// other scopes may have provided the same type (shadowing) or the same
/// scope may have re-provided it, and a drop must remove exactly the entry
/// it created — never a stranger's.
struct CtxEntry {
    id: u64,
    /// Visible everywhere in the world, not only through a tree's chain:
    /// a `World::provide`, a `provide` with no owning scope (`unscoped`,
    /// a lazily created per-world service), or one made outside any tree
    /// (app setup, a test).
    global: bool,
    value: Box<dyn Any>,
}

pub(crate) struct SignalSlot {
    /// Bumped on free. A handle is valid iff its gen matches AND `data` is
    /// occupied (an empty slot with a matching gen is mid-operation — its
    /// storage is temporarily moved out; see `with_signal_data`).
    gen: u32,
    /// Already in `staged`? Collapses N sets into one commit.
    queued: bool,
    /// A `set_always`/`touch` happened this staging window: commit must
    /// notify subscribers even if the value nets to "unchanged".
    forced: bool,
    /// Written by a Derivation that is waiting in the current flush
    /// (`FlushQueues::wait`): a Derivation reading it waits too.
    waiting: bool,
    /// Effects subscribed as of their latest run. Entries carry the effect's
    /// generation so a freed-and-reused effect slot can never be woken by a
    /// stale subscription (and `free_effect` eagerly unlinks, keeping lists
    /// tight).
    subscribers: Vec<EffectKey>,
    /// The highest rank of a Derivation that wrote this signal: 0 for a
    /// plain signal, its memo's rank for a memo's cache. A derivation that
    /// reads this signal runs only once its own rank is above this (see
    /// `flush_arena`).
    rank: u64,
    /// The typed value storage, `None` when the slot is free or mid-op.
    data: Option<Box<dyn AnySignal>>,
    /// Where this signal was created — the staged-read warning names it so
    /// the author can find the state, not just the read. A `SiteLoc`, so
    /// this field is a ZST (zero bytes, no initializer) in release.
    pub(crate) created_at: SiteLoc,
}


struct EffectSlot {
    gen: u32,
    /// `Rc` so the runner can clone the effect out and execute its body with
    /// zero arena borrows held (bodies read/write signals re-entrantly).
    data: Option<Rc<EffectData>>,
}



struct EffectData {
    /// Self-identity, for subscriber entries and liveness checks.
    slot: u32,
    gen: u32,
    /// How many running effects of its world it was created inside: 0 for
    /// one made outside any effect (an app's setup, a handler), its creator's
    /// depth + 1 for one a running effect made (a branch's bindings, made by
    /// the branch's driver). A round runs its Reactions shallowest first, so
    /// a driver that switches its branch away runs, and frees the branch's
    /// effects, before any of them can run against state the branch no
    /// longer handles (`user.unwrap()` once `user` is `None`).
    depth: u32,
    /// The running effect it was created inside (`depth`'s creator), held
    /// weakly: an effect built `unanchored` can outlive it. A Derivation
    /// waits while a Reaction up this chain is still to run in the round,
    /// so a memo in a branch is never run on the state that closes the
    /// branch (`DerivationHold`).
    creator: Option<std::rc::Weak<EffectData>>,
    /// The context frame the effect was created in; every run re-enters
    /// it, so an `inject` in the body (or in a subtree a driver effect
    /// realizes) sees the provisions around the effect's creation, not
    /// whatever happens to be ambient when the flush runs it.
    frame: CtxFrame,
    /// The body. `None` once the effect is freed: `free_effect` takes it so
    /// the closure — and everything it captures — dies WITH THE SLOT, not
    /// whenever the last `Rc<EffectData>` lets go. A flush holds its own
    /// `Rc` for every queued effect until that effect's turn, so without
    /// the take a freed structural driver's closure kept its subtree's
    /// `Owned` alive for the rest of the flush; the subtree's effects still
    /// looked live to `effect_is_live`, ran, and read signals their parent
    /// scope had already freed (Wave-43 stale-handle crash —
    /// `regression_freed_effect_queued_in_same_flush_never_runs`).
    f: RefCell<Option<Box<dyn FnMut()>>>,
    /// Dedup flag: already collected into the current flush round?
    queued: Cell<bool>,
    /// A Derivation waits on this Reaction in the current flush
    /// (`FlushQueues::wait`); taken at its turn.
    has_waiters: Cell<bool>,
    /// Reverse edges: every `(signal_slot, signal_gen)` (of this effect's
    /// own world — subscriptions are always intra-world) subscribed as of
    /// the latest run. The INVARIANT is exact correspondence: this list is
    /// precisely the set of subscriber entries carrying this effect's key
    /// (modulo slots since freed, whose gen mismatch makes them inert).
    /// `reconcile_deps` diffs the next run's collected reads against it —
    /// identical sequences (stable deps) skip all subscriber-list work.
    /// The gen rides along so a reconcile after the body freed-and-reused
    /// a dep's slot can never subscribe to (or unsubscribe from) the
    /// slot's NEW occupant.
    deps: RefCell<Vec<(u32, u32)>>,
    /// Cleanups registered via `on_cleanup()` (or returned from the body)
    /// during the latest run. Run before the next re-run, or at teardown —
    /// whichever comes first.
    cleanups: RefCell<Vec<Box<dyn FnOnce()>>>,
    /// Set for a Derivation (a memo's recompute), `None` for a Reaction:
    /// the effect's class. See [`DerivationState`].
    derivation: Option<Box<DerivationState>>,
}

/// What only a Derivation carries: where it runs in a flush and what it
/// writes. Boxed, so a Reaction (by far the commoner effect) pays one
/// pointer for it.
struct DerivationState {
    /// Derivations run lowest rank first, and one runs only once it
    /// outranks every signal it read last time. Set from the world's
    /// creation counter, so a memo outranks every memo that existed when it
    /// first ran (all it could read then). Raised in a flush when the memo
    /// has since read a newer one.
    rank: Cell<u64>,
    /// The signals it writes, so raising its rank raises theirs and their
    /// readers keep running after it. A memo writes exactly one (its
    /// cache), held in `output`; `more_outputs` holds any others (a memo
    /// body that sets a signal) and stays unallocated otherwise.
    output: Cell<Option<(u32, u32)>>,
    more_outputs: RefCell<Vec<(u32, u32)>>,
    /// The `rank_epoch` at which it last outranked everything it read:
    /// until its reads change or a signal's rank rises, the flush skips the
    /// check. `NOT_RANKED` when it must look.
    ranked_at: Cell<u64>,
    /// Runs and rank raises in the current flush round, for the cycle
    /// guard in `flush_arena`.
    settle: Cell<SettleCount>,
}

/// `DerivationState::ranked_at` before a check, or after its reads changed. No
/// epoch reaches it: one bump per rank rise would take centuries.
const NOT_RANKED: u64 = u64::MAX;

/// How often one Derivation ran, and how often its rank was raised, in one
/// flush round (`round` names it; a stale `round` means zero of each).
#[derive(Clone, Copy, Default)]
struct SettleCount {
    round: u64,
    runs: u16,
    raises: u16,
}

fn run_cleanups(data: &EffectData) {
    // take() the Vec first so no borrow is held while user code runs.
    let cleanups = std::mem::take(&mut *data.cleanups.borrow_mut());
    for cleanup in cleanups {
        cleanup();
    }
}


// ============================================================================
// Slot allocation and freeing.
// ============================================================================

pub(crate) fn create_signal(arena: &Rc<WorldArena>, data: Box<dyn AnySignal>, site: SiteLoc) -> (u32, u32, bool) {
    let (slot, gen) = {
        let mut signals = arena.signals.borrow_mut();
        if let Some(slot) = arena.free_signals.borrow_mut().pop() {
            let s = &mut signals[slot as usize];
            debug_assert!(s.data.is_none(), "free-listed slot still occupied");
            s.data = Some(data);
            s.created_at = site;
            s.rank = 0;
            s.waiting = false;
            (slot, s.gen)
        } else {
            let slot = signals.len() as u32;
            signals.push(SignalSlot {
                gen: 0,
                queued: false,
                forced: false,
                waiting: false,
                subscribers: Vec::new(),
                rank: 0,
                data: Some(data),
                created_at: site,
            });
            (slot, 0)
        }
    };
    let collected = register_owned(OwnedItem::Signal { world: arena.id, slot, gen });
    (slot, gen, collected)
}

/// The value type of a live signal slot, without touching the value.
/// `None` when the slot is gone or the generation moved on.
#[cfg(feature = "hot-reload")]
pub(crate) fn signal_value_type(world: WorldId, slot: u32, gen: u32) -> Option<ValueType> {
    let arena = arena_of(world)?;
    let signals = arena.signals.borrow();
    let s = signals.get(slot as usize)?;
    if s.gen != gen {
        return None;
    }
    Some(s.data.as_ref()?.value_type())
}

/// Take a signal's payload box out of its arena, erased, and retire the
/// slot.
///
/// The dev-time hot-reload harvest ([`crate::hot_state::harvest`]) is the only
/// caller. It MOVES the value rather than cloning it, which is what
/// keeps `Clone` off `signal`'s bounds — the cost is that the slot is
/// finished afterwards, so the generation is bumped exactly as
/// `free_signal` would. Any handle still pointing here is stale from
/// this moment, and stale is the kernel's loud state, not its silent
/// one.
///
/// The index goes back on the free list, exactly as `free_signal` would
/// put it: the generation is already bumped, so a handle still pointing
/// here is stale and fails loudly rather than reading the next occupant.
/// Recycling matters since the web rebuild KEEPS its world (see
/// [`crate::hot_state::harvest_owned`]); a slot retired without it would leak
/// once per signal per patch. The owning scope's later `free_signal`
/// for the old generation finds the mismatch and does nothing.
#[cfg(feature = "hot-reload")]
pub(crate) fn steal_signal_data(
    world: WorldId,
    slot: u32,
    gen: u32,
) -> Option<(ValueType, Box<dyn Any>)> {
    let arena = arena_of(world)?;
    let data = {
        let mut signals = arena.signals.borrow_mut();
        let s = signals.get_mut(slot as usize)?;
        if s.gen != gen {
            return None;
        }
        let data = s.data.take()?;
        s.gen = s.gen.wrapping_add(1);
        s.queued = false;
        s.forced = false;
        s.subscribers.clear();
        arena.free_signals.borrow_mut().push(slot);
        data
    };
    let value_type = data.value_type();
    Some((value_type, data.into_any()))
}

pub(crate) fn create_effect(arena: &Rc<WorldArena>, class: EffectClass, f: Box<dyn FnMut()>) -> (u32, u32) {
    let (slot, gen, data) = {
        let mut effects = arena.effects.borrow_mut();
        let (slot, gen) = if let Some(slot) = arena.free_effects.borrow_mut().pop() {
            (slot, effects[slot as usize].gen)
        } else {
            let slot = effects.len() as u32;
            effects.push(EffectSlot { gen: 0, data: None });
            (slot, 0)
        };
        let (frame, depth, creator) = with_tls(|t| {
            let owner = t.owners.iter().rev().find(|(world, _)| *world == arena.id);
            let depth = owner.map_or(0, |(_, o)| o.depth + 1);
            (t.ctx_frame.clone(), depth, owner.map(|(_, o)| Rc::downgrade(o)))
        });
        let derivation = match class {
            EffectClass::Derivation => {
                let rank = arena.next_rank.get();
                arena.next_rank.set(rank + 1);
                Some(Box::new(DerivationState {
                    rank: Cell::new(rank),
                    output: Cell::new(None),
                    more_outputs: RefCell::new(Vec::new()),
                    ranked_at: Cell::new(NOT_RANKED),
                    settle: Cell::new(SettleCount::default()),
                }))
            }
            EffectClass::Reaction => None,
        };
        let data = Rc::new(EffectData {
            slot,
            gen,
            depth,
            creator,
            frame,
            f: RefCell::new(Some(f)),
            queued: Cell::new(false),
            has_waiters: Cell::new(false),
            deps: RefCell::new(Vec::new()),
            cleanups: RefCell::new(Vec::new()),
            derivation,
        });
        effects[slot as usize].data = Some(Rc::clone(&data));
        (slot, gen, data)
    };
    // Register BEFORE the first run: if the body panics, the enclosing
    // collector's guard still frees this slot.
    register_owned(OwnedItem::Effect { world: arena.id, slot, gen });
    run_effect(arena, &data);
    (slot, gen)
}

/// Free one signal slot: bump its generation, clear staging metadata and
/// subscriptions, recycle the index. The value box is dropped OUTSIDE the
/// arena borrow (its `Drop` may touch other signals).
fn free_signal(arena: &WorldArena, slot: u32, gen: u32) {
    let data = {
        let mut signals = arena.signals.borrow_mut();
        let Some(s) = signals.get_mut(slot as usize) else { return };
        if s.gen != gen {
            return; // already freed (double-drop safety through gen check)
        }
        let Some(data) = s.data.take() else { return };
        s.gen = s.gen.wrapping_add(1);
        s.queued = false;
        s.forced = false;
        // Clear subscriptions: any subscriber still holding a reverse edge to
        // this slot will harmlessly retain-nothing when it later re-runs
        // (its (slot, gen) entry is gone, and the slot's next occupant starts
        // with a fresh list).
        s.subscribers.clear();
        arena.free_signals.borrow_mut().push(slot);
        data
    };
    drop(data);
}

/// Free one effect slot: unlink its subscriptions eagerly (keeps subscriber
/// lists tight), bump the generation, recycle the index, then run its
/// cleanups and drop its body with no arena borrows held.
fn free_effect(arena: &WorldArena, slot: u32, gen: u32) {
    let data = {
        let mut effects = arena.effects.borrow_mut();
        let Some(s) = effects.get_mut(slot as usize) else { return };
        if s.gen != gen {
            return;
        }
        let Some(data) = s.data.take() else { return };
        s.gen = s.gen.wrapping_add(1);
        arena.free_effects.borrow_mut().push(slot);
        data
    };
    {
        let deps: Vec<(u32, u32)> = data.deps.borrow_mut().drain(..).collect();
        let mut signals = arena.signals.borrow_mut();
        for (dep, dep_gen) in deps {
            if let Some(s) = signals.get_mut(dep as usize) {
                // Gen check: a since-freed-and-reused slot's NEW occupant
                // never held this subscription (free_signal cleared it).
                if s.gen == dep_gen {
                    s.subscribers.retain(|&(es, eg)| !(es == slot && eg == gen));
                }
            }
        }
    }
    run_cleanups(&data);
    // Drop the body NOW (see `EffectData::f`). Its captures' `Drop`s run
    // here — typically a nested scope's `Owned`, which frees that subtree's
    // effects before any of them can get a turn in the running flush. If
    // the body is executing (the effect is freeing itself from inside its
    // own run, e.g. a driver that drops the scope owning it), its `RefCell`
    // is borrowed; `run_effect` drops it as soon as that run returns.
    let body = data.f.try_borrow_mut().ok().and_then(|mut f| f.take());
    drop(body);
}


/// True when `(world, slot, gen)` still names a live signal. Never panics
/// and never subscribes — the non-committal form of the check
/// `with_signal_data` performs before it aborts.
fn signal_is_alive(world: WorldId, slot: u32, gen: u32) -> bool {
    // A slot whose `data` is temporarily `None` is mid-operation, not dead
    // (see `with_signal_data`), so the generation alone is the liveness
    // test — matching exactly what `stale_signal_panic` keys on.
    arena_of(world).is_some_and(|arena| {
        arena.signals.borrow().get(slot as usize).is_some_and(|s| s.gen == gen)
    })
}

// ============================================================================
// Stored values — per-world, per-type slabs behind `Stored<T>` handles.
//
// What `Reactive<T>` props live in, so the costs are the prop costs: making
// one is a slot in a typed `Vec` (no `Box`, none of a signal slot's
// subscriber/staging bookkeeping) plus the collector push; reading one is
// the world lookup and ONE `RefCell` guard, on the world's `stored` table.
// Values never change and are never subscribed, so a slab is only slots, a
// free list and a generation per slot (stale handles panic, like stale
// signals).
//
// One guard covers every slab of a world: a slab's slots sit in an
// `UnsafeCell`, and the only code that touches them does so while holding
// `WorldArena::stored` (shared to read, exclusive to fill or free). The
// rules that keep that sound:
// - a read runs its closure under the shared guard, so a read inside a
//   read works (shared guards nest);
// - making or freeing a stored value needs the exclusive guard, so doing
//   either inside a read's closure panics with
//   `idealyst[stored-reentrant]` before any slot is touched;
// - freed values are parked in the slab's own `freed` cell and dropped
//   with no guard held (`drop_freed_stored`), because a value's drop is
//   author code that may itself make or free stored values.
// ============================================================================

/// What finds the slab for a value type at creation.
///
/// Under `hot-reload` the `TypeId` is not enough. A patch can emit a type
/// with the running program's `TypeId` and another layout (see
/// [`crate::engine::ValueType`]), and a rebuild that keeps its world (the
/// web page's) keeps the slabs, so the patched code would fill slots cut
/// for the old layout and write past the end of their buffer. The key
/// therefore also holds the address of a constant emitted with the code
/// creating the value. A patch links its own copy of every constant and is
/// never unloaded, so code compiled in another run of rustc never shares an
/// address, whatever the two layouts look like, and old code still running
/// after the patch keeps finding its own slab.
///
/// One type may get several slabs this way (each codegen unit can hold its
/// own copy of the constant). That costs a dev build a little memory: a
/// handle names its slab by index, so reads don't care which one it is in.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct SlabKey {
    type_id: TypeId,
    #[cfg(feature = "hot-reload")]
    code: usize,
}

impl SlabKey {
    #[inline]
    fn of<T: 'static>() -> Self {
        SlabKey {
            type_id: TypeId::of::<T>(),
            #[cfg(feature = "hot-reload")]
            code: {
                // Any constant of `T`'s would do. Types whose constants are
                // equal may be given one address; their `TypeId`s differ.
                let layout: &'static (usize, usize) = const { &(size_of::<T>(), align_of::<T>()) };
                std::ptr::from_ref(layout) as usize
            },
        }
    }
}

/// One world's stored values: a slab per value type, found by [`SlabKey`]
/// at creation and by the index the handle carries afterwards.
#[derive(Default)]
pub(crate) struct StoredArena {
    slabs: Vec<Rc<dyn AnySlab>>,
    by_type: FxHashMap<SlabKey, u32>,
    /// Slabs holding freed values not yet dropped.
    dirty: Vec<u32>,
}

/// The type-erased face of a [`Slab`].
trait AnySlab: Any {
    fn as_any(&self) -> &dyn Any;
    /// Retire `(slot, gen)` (a no-op if already retired), parking its
    /// value. Returns whether the slab just turned dirty. Call only under
    /// the table's exclusive guard.
    fn free(&self, slot: u32, gen: u32) -> bool;
    /// Drop every parked value, holding no borrow while they drop.
    fn drop_freed(&self);
    /// Is `(slot, gen)` a live value? Call only under the table's guard.
    fn is_live(&self, slot: u32, gen: u32) -> bool;
    /// How many slots hold a value. Call only under the table's guard.
    #[cfg(debug_assertions)]
    fn live_count(&self) -> usize;
    /// The value type as the code that made this slab knew it.
    #[cfg(feature = "hot-reload")]
    fn value_type(&self) -> ValueType;
}

/// One type's stored values in one world.
///
/// `slots` is guarded by the owning arena's `stored` `RefCell`, not by a
/// cell of its own (see the section comment): access it only through
/// [`Slab::slots`] / [`Slab::slots_mut`], whose callers hold that guard.
/// `freed` keeps its own cell so parked values can drop with no guard
/// held: a value's drop is author code (a `Reactive`'s closure captures
/// anything, an `Element`, an `Owned`) and may free or create stored
/// values itself. Held in an `Rc` so that drop pass can keep the slab
/// alive with the table unborrowed.
struct Slab<T> {
    slots: std::cell::UnsafeCell<SlabSlots<T>>,
    /// Freed values waiting to drop. Separate from `slots` so dropping them
    /// can free or create more values of this type.
    freed: RefCell<Vec<T>>,
}

struct SlabSlots<T> {
    slots: Vec<StoredSlot<T>>,
    free: Vec<u32>,
}

struct StoredSlot<T> {
    gen: u32,
    value: Option<T>,
}

impl<T> Slab<T> {
    /// The slots, for reading.
    ///
    /// # Safety
    /// The caller holds a shared (or exclusive) borrow of the owning
    /// arena's `stored` table for as long as the reference lives, so no
    /// `slots_mut` reference exists meanwhile.
    #[inline]
    unsafe fn slots(&self) -> &SlabSlots<T> {
        // SAFETY: per the contract, every `&mut` to the slots is made
        // under the exclusive guard, which cannot coexist with ours.
        unsafe { &*self.slots.get() }
    }

    /// The slots, for filling or freeing.
    ///
    /// # Safety
    /// The caller holds the exclusive borrow of the owning arena's
    /// `stored` table for as long as the reference lives, and runs no
    /// author code (no value drop) while holding it.
    #[inline]
    #[allow(clippy::mut_from_ref)]
    unsafe fn slots_mut(&self) -> &mut SlabSlots<T> {
        // SAFETY: the exclusive guard rules out every other reference.
        unsafe { &mut *self.slots.get() }
    }
}

impl<T: 'static> AnySlab for Slab<T> {
    fn as_any(&self) -> &dyn Any {
        self
    }

    fn free(&self, slot: u32, gen: u32) -> bool {
        let value = {
            // SAFETY: `AnySlab::free` is only called by `free_stored`,
            // under the table's exclusive guard; `entry.value.take()` moves
            // the value out without dropping it.
            let s = unsafe { self.slots_mut() };
            let Some(entry) = s.slots.get_mut(slot as usize) else { return false };
            if entry.gen != gen {
                return false; // already freed: the generation moved on
            }
            let Some(value) = entry.value.take() else { return false };
            entry.gen = entry.gen.wrapping_add(1);
            s.free.push(slot);
            value
        };
        let mut freed = self.freed.borrow_mut();
        freed.push(value);
        freed.len() == 1
    }

    fn drop_freed(&self) {
        // Taken out, emptied with no borrow held, and the (now empty)
        // buffer put back to keep its capacity — unless dropping parked
        // more values meanwhile, which then wait for the next pass.
        let mut parked = std::mem::take(&mut *self.freed.borrow_mut());
        parked.clear();
        let mut freed = self.freed.borrow_mut();
        if freed.is_empty() {
            *freed = parked;
        }
    }

    fn is_live(&self, slot: u32, gen: u32) -> bool {
        // SAFETY: only called by `stored_is_alive`, under the table's
        // shared guard.
        unsafe { self.slots() }.slots.get(slot as usize).is_some_and(|e| e.gen == gen && e.value.is_some())
    }

    #[cfg(debug_assertions)]
    fn live_count(&self) -> usize {
        // SAFETY: only called by `stored_count`, under the table's shared
        // guard.
        unsafe { self.slots() }.slots.iter().filter(|e| e.value.is_some()).count()
    }

    #[cfg(feature = "hot-reload")]
    fn value_type(&self) -> ValueType {
        ValueType::of::<T>()
    }
}

/// `Engine::stored_create`: one TLS borrow resolves the ambient world,
/// fills a slot and registers the key with the innermost collector.
/// Panics outside any world, after every borrow is released (on a
/// `panic = "abort"` target a panic under a borrow would leave the TLS
/// borrowed for good).
fn stored_create<T: 'static>(value: T) -> StoredKey {
    stored_create_in(SlabKey::of::<T>(), value)
}

/// [`stored_create`] with the slab's key given, so a test can present the
/// key a hot patch would. `slab_key` must be `SlabKey::of::<T>()`, or a key
/// no other type creates under.
#[inline]
fn stored_create_in<T: 'static>(slab_key: SlabKey, value: T) -> StoredKey {
    enum Refused<T> {
        Outside(T),
        InRead(T),
    }
    let made = TLS.with(|t| {
        // A read holds the thread state shared while its closure runs, so
        // a create inside one finds it borrowed: refuse by name rather
        // than with `RefCell`'s generic message.
        let Ok(mut t) = t.try_borrow_mut() else { return Err(Refused::InRead(value)) };
        let t = &mut *t;
        let Some(&world) = t.enter_stack.last() else { return Err(Refused::Outside(value)) };
        let cached = t.cached_arena.borrow();
        let arena = match &*cached {
            Some(arena) if t.cached_id.get() == world => arena,
            _ => match t.worlds.get(&world) {
                Some(arena) => arena,
                None => return Err(Refused::Outside(value)),
            },
        };
        let (slab, slot, gen) = {
            let Ok(mut stored) = arena.stored.try_borrow_mut() else { return Err(Refused::InRead(value)) };
            let stored = &mut *stored;
            let slab = match stored.by_type.get(&slab_key) {
                Some(&slab) => slab,
                None => {
                    let slab = stored.slabs.len() as u32;
                    let fresh: Rc<dyn AnySlab> = Rc::new(Slab::<T> {
                        slots: std::cell::UnsafeCell::new(SlabSlots { slots: Vec::new(), free: Vec::new() }),
                        freed: RefCell::new(Vec::new()),
                    });
                    stored.slabs.push(fresh);
                    stored.by_type.insert(slab_key, slab);
                    slab
                }
            };
            let typed = slab_of::<T>(&stored.slabs[slab as usize]);
            // SAFETY: `stored` is the exclusive guard, held to the end of
            // this block; filling a slot drops nothing (a reused slot's
            // value was taken out when it was freed).
            let s = unsafe { typed.slots_mut() };
            let (slot, gen) = match s.free.pop() {
                Some(slot) => {
                    let entry = &mut s.slots[slot as usize];
                    entry.value = Some(value);
                    (slot, entry.gen)
                }
                None => {
                    let slot = s.slots.len() as u32;
                    s.slots.push(StoredSlot { gen: 0, value: Some(value) });
                    (slot, 0)
                }
            };
            (slab, slot, gen)
        };
        let key = StoredKey { world: arena.id, slab, slot, gen };
        if let Some(top) = t.collectors.last_mut() {
            top.push(OwnedItem::Stored(key));
        }
        Ok(key)
    });
    match made {
        Ok(key) => key,
        Err(Refused::Outside(value)) => {
            drop(value);
            panic!(
                "{}",
                outside_world_message("a Reactive value (Reactive::Static / Reactive::Dynamic / .into())")
            )
        }
        Err(Refused::InRead(value)) => {
            drop(value);
            panic!("{}", stored_reentrant_message("made"))
        }
    }
}

/// Making or freeing a stored value from inside a read's closure. The read
/// holds the world's stored table (and the thread state) shared while the
/// closure runs, so the exclusive borrow either needs is refused before
/// any slot is touched.
fn stored_reentrant_message(what: &str) -> String {
    format!(
        "idealyst[stored-reentrant] a stored value (a Reactive's slot) was {what} inside \
         `Stored::read`'s closure. The closure runs while the read holds the world's stored \
         values; read what you need, return it, and make or drop values after the read."
    )
}

/// The typed slab behind `slab`, for a key minted by `stored_create::<T>`.
///
/// No runtime type check in release builds: a key's `slab` index was taken
/// from `by_type[SlabKey::of::<T>()]` in the arena of `key.world`, a world
/// id is never reused (see [`NEXT_WORLD`]), and a slab is
/// never removed or moved while its arena lives. So the slab at that index
/// in that world is a `Slab<T>` for the `T` of the `Stored<T>` holding the
/// key. Skipping `downcast_ref` saves its two virtual calls on every prop
/// read; debug builds still check. A hot patch can break the premise (the
/// `T` reading may be a patched one), which `stored_read` checks first.
#[inline]
fn slab_of<T: 'static>(slab: &Rc<dyn AnySlab>) -> &Slab<T> {
    debug_assert!(slab.as_any().is::<Slab<T>>(), "runtime-world: stored slab type mismatch — kernel bug");
    // SAFETY: see above — the data pointer of this `dyn AnySlab` is a
    // `Slab<T>`, so the thin-pointer cast names its real type, and the
    // borrow keeps the lifetime of `slab`.
    unsafe { &*(Rc::as_ptr(slab) as *const Slab<T>) }
}

/// `Engine::stored_read`: two `RefCell` guards in all, the thread state's
/// (shared) and the world's stored table's (shared), with `f` run under
/// both (see the section comment for what that allows inside `f`).
///
/// The thread-state guard is what keeps the arena alive: while it is
/// held, `world_drop` (which needs it exclusively) can't unregister the
/// world, so the registry's `Rc` outlives the read. That is why the arena
/// is taken through the lookup cache with `try_borrow_unguarded` (no
/// borrow counter) and turned straight into a `&WorldArena`: code inside
/// `f` may refresh the cache to another world, replacing the cached `Rc`,
/// but never frees this arena, which the registry still holds.
#[inline]
fn stored_read<T: 'static, R>(key: StoredKey, f: impl FnOnce(&T) -> R) -> Access<R> {
    enum Found<R> {
        Done(R),
        Dead,
        Stale,
        #[cfg(feature = "hot-reload")]
        Repatched,
    }
    let found = TLS.try_with(|t| {
        let t = t.borrow();
        let arena: &WorldArena = if t.cached_id.get() == key.world {
            // SAFETY: the cache is only written by `Tls::lookup` and by
            // `world_drop` / the thread-local's teardown. This reference
            // is dropped at the end of this statement, before any of them
            // can run (none is called here), and only the arena pointer
            // read through the `Rc` is kept, alive per the doc above.
            match unsafe { t.cached_arena.try_borrow_unguarded() } {
                Ok(Some(arena)) => unsafe { &*Rc::as_ptr(arena) },
                _ => match t.worlds.get(&key.world) {
                    Some(arena) => arena,
                    None => return Found::Dead,
                },
            }
        } else {
            match t.worlds.get(&key.world) {
                Some(arena) => arena,
                None => return Found::Dead,
            }
        };
        let stored = arena.stored.borrow();
        let Some(slab) = stored.slabs.get(key.slab as usize) else { return Found::Stale };
        // A handle kept across a hot patch (in a `thread_local`, in the
        // kept world's context) read by patched code whose `T` has another
        // layout: see `ValueType`.
        #[cfg(feature = "hot-reload")]
        if slab.value_type() != ValueType::of::<T>() {
            return Found::Repatched;
        }
        // SAFETY: `stored` (the table's shared guard) outlives `s`.
        let s = unsafe { slab_of::<T>(slab).slots() };
        match s.slots.get(key.slot as usize) {
            Some(entry) if entry.gen == key.gen => match &entry.value {
                Some(v) => Found::Done(f(v)),
                None => Found::Stale,
            },
            _ => Found::Stale,
        }
    });
    match found {
        Ok(Found::Done(r)) => Access::Done(r),
        Ok(Found::Dead) | Err(_) => Access::DeadWorld,
        Ok(Found::Stale) => stale_signal_panic(key.world, key.slot),
        #[cfg(feature = "hot-reload")]
        Ok(Found::Repatched) => panic!(
            "idealyst[hot-patch-layout] a value of `{}` made before a hot patch was read by code \
             patched since, and the patch changed the type's layout. The value can't be read as the \
             new type; restart the app to rebuild it.",
            std::any::type_name::<T>()
        ),
    }
}

fn stored_is_alive(key: StoredKey) -> bool {
    arena_of(key.world).is_some_and(|arena| {
        let stored = arena.stored.borrow();
        stored.slabs.get(key.slab as usize).is_some_and(|slab| slab.is_live(key.slot, key.gen))
    })
}

#[cfg(debug_assertions)]
fn stored_count(world: WorldId) -> usize {
    arena_of(world).map_or(0, |arena| arena.stored.borrow().slabs.iter().map(|slab| slab.live_count()).sum())
}

/// Retire one stored value, parking it on its slab (see `drop_freed_stored`).
fn free_stored(arena: &WorldArena, key: StoredKey) {
    let Ok(mut stored) = arena.stored.try_borrow_mut() else {
        panic!("{}", stored_reentrant_message("freed"))
    };
    let Some(slab) = stored.slabs.get(key.slab as usize) else { return };
    if slab.free(key.slot, key.gen) {
        stored.dirty.push(key.slab);
    }
}

/// Drop the values `free_stored` parked, with the arena's stored table
/// unborrowed (each slab's `Rc` is cloned out first), so a value's drop may
/// free or create stored values.
fn drop_freed_stored(arena: &WorldArena) {
    loop {
        let slab = {
            let mut stored = arena.stored.borrow_mut();
            match stored.dirty.pop() {
                Some(i) => Rc::clone(&stored.slabs[i as usize]),
                None => break,
            }
        };
        slab.drop_freed();
    }
}

/// How many effects are subscribed to `(world, slot, gen)` as of their
/// latest run; `0` for a dead handle. Never panics, never subscribes.
fn signal_subscriber_count(world: WorldId, slot: u32, gen: u32) -> usize {
    arena_of(world).map_or(0, |arena| {
        arena
            .signals
            .borrow()
            .get(slot as usize)
            .filter(|s| s.gen == gen)
            .map_or(0, |s| s.subscribers.len())
    })
}

/// True when `(world, slot, gen)` still names a live effect.
fn effect_is_alive(world: WorldId, slot: u32, gen: u32) -> bool {
    arena_of(world).is_some_and(|arena| {
        arena.effects.borrow().get(slot as usize).is_some_and(|e| e.gen == gen)
    })
}


/// A signal touched from inside its own get/with/set/update window — the
/// bridge's copy of the diagnostic `with_signal_data` expands inline (same
/// slug, same text; kept identical so `should_panic` tests hold on both
/// engines).
#[cfg_attr(not(any(test, feature = "bridge")), allow(dead_code))]
pub(crate) fn reentrant_signal_panic(world: WorldId, slot: u32) -> ! {
    diag_panic!(
        "reentrant-signal-read",
        "signal (world {}, slot {}) accessed re-entrantly while mid-operation: its \
         storage is moved out of the arena for the duration of its own \
         get/with/set/update, so an access reaching it from inside that window (e.g. \
         reading a signal from inside its own update() closure) finds the slot empty. \
         Read the value out first, then operate.",
        world,
        slot
    )
}

pub(crate) fn stale_signal_panic(world: WorldId, slot: u32) -> ! {
    diag_panic!(
        "stale-signal-handle",
        "signal used through a stale handle (world {}, slot {}): the Owned scope that \
         collected this signal/effect/Reactive value was dropped and its slot freed — a \
         handle or closure outlived its component scope (a Reactive prop belongs to the \
         scope that made it, like a signal). Hoist the state to a longer-lived scope (created \
         outside collect_owned it is world-root-owned), or keep the Owned alive as long as \
         the handle.",
        world,
        slot
    )
}

/// Move the slot's storage out, run `f` against it borrow-free, put it back.
/// Panics on stale handles; a slot whose storage is already out (gen matches
/// but data is `None`) gets the reentrancy diagnostic. If `f` itself frees
/// the slot (drops an `Owned`, drops the world), the put-back quietly drops
/// the box instead. If `f` panics, the box is lost and later access reports
/// reentrancy — acceptable for a poisoned tree.
#[inline]
fn with_signal_data<R>(
    arena: &WorldArena,
    world: WorldId,
    slot: u32,
    gen: u32,
    f: impl FnOnce(&mut dyn AnySignal) -> R,
) -> R {
    // Decide under the borrow, panic OUTSIDE it. Both diagnostics below are
    // fatal, and on a `panic = "abort"` target (wasm) there is no unwinding
    // to run the `RefCell` guard's `Drop` — so panicking with `signals`
    // still borrowed leaves the borrow flag set forever. Every later signal
    // operation in the module then dies with "already borrowed" from
    // whatever event or promise happens to touch the world next, burying
    // the one diagnostic that actually described the bug under a cascade of
    // ones that don't. Formatting the message needs the arena too, so the
    // panic has to happen after the guard is dropped, not merely on a
    // different line.
    enum Taken {
        Got(Box<dyn AnySignal>),
        Stale,
        Reentrant,
    }
    let taken = {
        let mut signals = arena.signals.borrow_mut();
        match signals.get_mut(slot as usize) {
            Some(s) if s.gen == gen => match s.data.take() {
                Some(b) => Taken::Got(b),
                None => Taken::Reentrant,
            },
            _ => Taken::Stale,
        }
    };
    let mut boxed: Box<dyn AnySignal> = match taken {
        Taken::Got(b) => b,
        Taken::Stale => stale_signal_panic(world, slot),
        // Expanded here rather than calling `reentrant_signal_panic` (which
        // says the same thing, for the bridge): outlining it measured +6-8%
        // on untracked reads at opt-level 3 without LTO (cargo's default
        // release profile) — it changed how this hot body was laid out.
        Taken::Reentrant => diag_panic!(
            "reentrant-signal-read",
            "signal (world {}, slot {}) accessed re-entrantly while mid-operation: its \
             storage is moved out of the arena for the duration of its own \
             get/with/set/update, so an access reaching it from inside that window (e.g. \
             reading a signal from inside its own update() closure) finds the slot empty. \
             Read the value out first, then operate.",
            world,
            slot
        ),
    };
    let result = f(&mut *boxed);
    let mut signals = arena.signals.borrow_mut();
    if let Some(s) = signals.get_mut(slot as usize) {
        if s.gen == gen && s.data.is_none() {
            s.data = Some(boxed);
        }
        // else: freed (or even reallocated) during f — drop the box.
    }
    result
}


/// Replace live slot `(world, slot, gen)`'s storage with `data`, returning
/// what it held — the bridge's PROMOTION of a bundle-owned value into a
/// native one (`remote::receive_signal`). Subscribers, queue state and
/// ownership stay with the slot. `Err(data)` when the slot is not live and
/// occupied. Not a hot path: bridge-only, once per promoted signal.
#[cfg(feature = "bridge")]
#[cfg_attr(idealyst_stream_guest, allow(dead_code))]
pub(crate) fn swap_signal_data(
    world: WorldId,
    slot: u32,
    gen: u32,
    data: Box<dyn AnySignal>,
) -> Result<Box<dyn AnySignal>, Box<dyn AnySignal>> {
    let Some(arena) = arena_of(world) else { return Err(data) };
    let mut signals = arena.signals.borrow_mut();
    match signals.get_mut(slot as usize) {
        Some(s) if s.gen == gen && s.data.is_some() => Ok(s.data.replace(data).expect("occupied")),
        _ => Err(data),
    }
}

/// Subscribe the innermost RUNNING effect to this signal — but only if that
/// effect lives in the signal's world.
///
/// Why "innermost running effect", not "the ambient world's current effect":
/// the running effect is a property of the thread's dynamic extent, not of
/// whichever world happens to be ambient (`enter` changes the CREATION
/// context only). And why intra-world only: a B-world effect reading an
/// A-world signal must create no subscription (the design's Weak<Scheduler>
/// reproduction) — A flushing later must not run B's effect, whose re-run is
/// B's flush's business. Cross-world dataflow is expressed by a B-effect
/// *writing* A-signals (stages into A), never by cross-world subscriptions.
/// Returns whether the read DID subscribe — i.e. whether a later commit of
/// this signal is guaranteed to re-deliver the value to this reader.
/// `read_signal` forks the staged-read diagnostic on it (a subscribed read
/// of a staged value self-corrects at the flush; an unsubscribed one is
/// final).
pub(crate) fn maybe_subscribe(world: WorldId, slot: u32, gen: u32) -> bool {
    // Record the read into the running effect's PENDING frame only — no
    // subscriber list is touched here. `reconcile_deps` (at the run's
    // end) turns the collected frame into subscription adds/removes by
    // diff; a dep set identical to the previous run's does zero work.
    // This also makes the tracked-read hot path allocation- and
    // arena-borrow-free (no O(subscribers) `contains` per first read).
    TLS.with(|t| {
        let mut t = t.borrow_mut();
        if t.untrack_depth > 0 {
            return false;
        }
        let Some(&(eworld, _eslot, _egen)) = t.effect_stack.last() else {
            return false;
        };
        if eworld != world {
            return false; // cross-world read: never subscribes
        }
        let frame = t
            .pending_deps
            .last_mut()
            .expect("pending frame exists whenever an effect is on the stack");
        // Same-run dedupe — frames
        // are small (an effect's distinct reads), so the scan is cheap.
        if !frame.contains(&(slot, gen)) {
            frame.push((slot, gen));
        }
        true
    })
}


pub(crate) fn enqueue(arena: &WorldArena, slot: u32, gen: u32, force: bool) {
    let mut signals = arena.signals.borrow_mut();
    let Some(s) = signals.get_mut(slot as usize) else { return };
    if s.gen != gen {
        return; // freed during the write's own closure — nothing to notify
    }
    if force {
        s.forced = true;
    }
    if !s.queued {
        s.queued = true;
        arena.staged.borrow_mut().push(slot);
    }
}


/// Run one effect: tear down the previous run (cleanups fire, subscriptions
/// drop via the reverse edges so this run re-collects exactly what it
/// reads), then execute the body with this effect on the running-effect
/// stack and its world entered (so the ambient API works inside bodies even
/// when re-run from flush, outside any user `enter`).
///
/// The body runs with `untrack_depth` reset to 0 (saved + restored): an
/// effect body is its own tracking context. `untrack` suspends tracking for
/// the *enclosing* code region, but an effect CREATED inside an untracked
/// region still runs its first body there — and that first run is the only
/// dependency-collection pass it gets. Without the reset, the scene's
/// structural drivers (which realize subtrees inside `untrack`) would
/// create nested driver/binding effects that never subscribe anything and
/// never re-fire. This is Solid/Leptos
/// semantics; regression: `effect_created_inside_untrack_still_tracks`.
fn run_effect(arena: &Rc<WorldArena>, data: &Rc<EffectData>) {
    run_cleanups(data);
    // NB: the previous subscriptions are deliberately NOT torn down here.
    // Reads collect into a fresh pending frame; `reconcile_deps` after the
    // body diffs it against the old set — identical deps (the stable-deps
    // steady state) touch no subscriber list at all. See `Tls::pending_deps`.
    let (saved_untrack, saved_frame) = with_tls(|t| {
        t.enter_stack.push(arena.id);
        t.effect_stack.push((arena.id, data.slot, data.gen));
        t.pending_deps.push(Vec::new());
        t.owners.push((arena.id, Rc::clone(data)));
        (
            std::mem::replace(&mut t.untrack_depth, 0),
            std::mem::replace(&mut t.ctx_frame, data.frame.clone()),
        )
    });
    struct Guard {
        saved_untrack: u32,
        saved_frame: Option<CtxFrame>,
        /// Set once the body returned normally; a panic unwind pops the
        /// frames and DISCARDS the pending deps — the old subscriptions
        /// stay installed and stay consistent with `EffectData::deps`.
        completed: bool,
    }
    impl Drop for Guard {
        fn drop(&mut self) {
            if self.completed {
                return; // popped explicitly on the normal path
            }
            let saved = self.saved_untrack;
            let frame = self.saved_frame.take().unwrap_or_default();
            let _ = TLS.try_with(|t| {
                let mut t = t.borrow_mut();
                t.enter_stack.pop();
                t.effect_stack.pop();
                t.pending_deps.pop();
                t.owners.pop();
                t.untrack_depth = saved;
                t.ctx_frame = frame;
            });
        }
    }
    let mut guard = Guard { saved_untrack, saved_frame: Some(saved_frame), completed: false };
    // A Derivation's writes are what it stages during its body: nothing
    // commits while a body runs, so they are the entries past this mark.
    let staged_from = data.derivation.as_ref().map(|_| arena.staged.borrow().len());
    // The body borrow is held across the run; a re-entrant run of the SAME
    // effect is impossible by construction (only flush runs effects, and a
    // world's flush cannot re-enter itself — see the reentrant-flush guard).
    //
    // A freed effect never gets here (`effect_is_live` gates every flush
    // run, and creation runs the body before anything can free it), so a
    // `None` body is unreachable in practice; skipping is the safe answer.
    {
        let mut body = data.f.borrow_mut();
        if let Some(f) = body.as_mut() {
            f();
        }
    }
    guard.completed = true;
    let frame = guard.saved_frame.take().unwrap_or_default();
    let new_deps = with_tls(|t| {
        t.enter_stack.pop();
        t.effect_stack.pop();
        t.owners.pop();
        t.untrack_depth = guard.saved_untrack;
        t.ctx_frame = frame;
        t.pending_deps.pop().expect("pending frame pushed above")
    });
    if !effect_is_live(arena, data) {
        // The body freed its own effect mid-run: `free_effect` could not
        // take the (then-borrowed) body, so release it here, and do not
        // subscribe a dead effect to what this last run read.
        let body = data.f.borrow_mut().take();
        drop(body);
        return;
    }
    reconcile_deps(arena, data, new_deps);
    if let (Some(from), Some(dv)) = (staged_from, data.derivation.as_deref()) {
        note_outputs(arena, dv, from);
    }
}

/// Record what a Derivation's run wrote (the staged entries from `from`
/// on) as its outputs, and rank each at least as high as the derivation, so
/// whatever reads them ranks above it.
fn note_outputs(arena: &WorldArena, data: &DerivationState, from: usize) {
    let staged = arena.staged.borrow();
    let Some(written) = staged.get(from..).filter(|w| !w.is_empty()) else { return };
    if let ([slot], Some((known, _))) = (written, data.output.get()) {
        if *slot == known {
            // The steady state: a memo wrote its cache again. The cache
            // took the memo's rank on the first run and `raise_rank` keeps
            // it there.
            return;
        }
    }
    let rank = data.rank.get();
    let mut signals = arena.signals.borrow_mut();
    for &slot in written {
        let Some(s) = signals.get_mut(slot as usize) else { continue };
        if s.rank < rank {
            s.rank = rank;
            // Nobody reads a memo's cache on its first run; a signal that
            // has readers must make their cached checks look again.
            if !s.subscribers.is_empty() {
                arena.rank_epoch.set(arena.rank_epoch.get() + 1);
            }
        }
        let key = (slot, s.gen);
        let live = |&(o, g): &(u32, u32)| signals.get(o as usize).is_some_and(|s| s.gen == g);
        match data.output.get() {
            Some(first) if first == key => {}
            Some(first) if live(&first) => {
                let mut more = data.more_outputs.borrow_mut();
                if !more.contains(&key) {
                    // Drop entries for signals since freed before it grows.
                    more.retain(live);
                    more.push(key);
                }
            }
            _ => data.output.set(Some(key)),
        }
    }
}

/// Every signal `data` writes, as `note_outputs` recorded them.
fn for_each_output(data: &DerivationState, mut f: impl FnMut((u32, u32))) {
    if let Some(first) = data.output.get() {
        f(first);
        data.more_outputs.borrow().iter().copied().for_each(f);
    }
}

/// The rank `data` must have to run after everything it read last run:
/// one above the highest-ranked of those signals. Its own outputs don't
/// count: a memo that reads what it writes can't run after itself, and the
/// cycle guard deals with it.
fn rank_needed(arena: &WorldArena, data: &EffectData, dv: &DerivationState) -> u64 {
    let signals = arena.signals.borrow();
    let more = dv.more_outputs.borrow();
    let output = dv.output.get();
    data.deps
        .borrow()
        .iter()
        .filter(|&dep| Some(*dep) != output && !more.contains(dep))
        .filter_map(|&(slot, gen)| signals.get(slot as usize).filter(|s| s.gen == gen))
        .map(|s| s.rank + 1)
        .max()
        .unwrap_or(0)
}

/// Raise a Derivation to `rank`, and its outputs with it.
fn raise_rank(arena: &WorldArena, data: &DerivationState, rank: u64) {
    data.rank.set(rank);
    arena.rank_epoch.set(arena.rank_epoch.get() + 1);
    let mut signals = arena.signals.borrow_mut();
    for_each_output(data, |(slot, gen)| {
        if let Some(s) = signals.get_mut(slot as usize).filter(|s| s.gen == gen) {
            s.rank = s.rank.max(rank);
        }
    });
}

/// Swap an effect's dependency set to `new_deps`, adjusting subscriber
/// lists by DIFF. The fast path — `new_deps` identical to the previous
/// run's (stable closures read the same signals in the same order) —
/// does nothing. Otherwise: entries only in the old set unsubscribe
/// (`retain`), entries only in the new set subscribe (plain `push` — the
/// `deps` invariant guarantees the effect isn't already in those lists,
/// so no O(subscribers) `contains` scan is needed).
fn reconcile_deps(arena: &WorldArena, data: &EffectData, new_deps: Vec<(u32, u32)>) {
    let mut old = data.deps.borrow_mut();
    if *old == new_deps {
        return;
    }
    if let Some(dv) = data.derivation.as_deref() {
        dv.ranked_at.set(NOT_RANKED);
    }
    let mut signals = arena.signals.borrow_mut();
    for &(slot, dep_gen) in old.iter() {
        if !new_deps.contains(&(slot, dep_gen)) {
            if let Some(s) = signals.get_mut(slot as usize) {
                if s.gen == dep_gen {
                    s.subscribers
                        .retain(|&(es, eg)| !(es == data.slot && eg == data.gen));
                }
            }
        }
    }
    for &(slot, dep_gen) in new_deps.iter() {
        if !old.contains(&(slot, dep_gen)) {
            if let Some(s) = signals.get_mut(slot as usize) {
                // Gen + occupancy check: the body may have freed (and a
                // successor reused) a slot AFTER reading it — never
                // subscribe to the new occupant.
                if s.gen == dep_gen && s.data.is_some() {
                    s.subscribers.push((data.slot, data.gen));
                }
            }
        }
    }
    *old = new_deps;
}


/// Push `value` into the ambient world's context and return its entry id,
/// which is what an owning scope later retracts.
pub(crate) fn push_context(key: CtxKey, value: Box<dyn Any>, global: bool) -> (WorldId, CtxKey, u64) {
    with_ambient("provide()", |arena| {
        let id = arena.next_ctx_id.get();
        arena.next_ctx_id.set(id.wrapping_add(1));
        arena
            .context
            .borrow_mut()
            .entry(key)
            .or_default()
            .push(CtxEntry { id, global, value });
        (arena.id, key, id)
    })
}

/// Remove the context entry `id` (a no-op if already gone — double
/// retraction is safe). The boxed value is dropped OUTSIDE the arena
/// borrow: it may hold signal handles whose `Drop` re-enters the world,
/// the same discipline `free_signal` follows.
fn retract_context(arena: &WorldArena, key: CtxKey, id: u64) {
    let removed = {
        let mut ctx = arena.context.borrow_mut();
        let Some(stack) = ctx.get_mut(&key) else { return };
        let Some(pos) = stack.iter().position(|e| e.id == id) else { return };
        let entry = stack.remove(pos);
        if stack.is_empty() {
            ctx.remove(&key);
        }
        entry.value
    };
    drop(removed);
}


// ============================================================================
// Flush — commit staged writes, run Derivations to settlement, then
// Reactions once each. See World::flush for the full algorithm docs.
// ============================================================================

/// Safety valve for cyclic updates: the most outer rounds one flush runs
/// (reaction A sets a signal reaction B reads, B sets one A reads, values
/// never settle), and the most times one Derivation runs, or has its rank
/// raised, in one round (a memo that writes what it, or a memo upstream of
/// it, reads). Either limit panics instead of hanging.
const FLUSH_ROUND_LIMIT: usize = 100;

/// A dirty Derivation waiting for its turn in `flush_arena`, ordered lowest
/// rank first, then first queued first.
struct Pending {
    rank: u64,
    seq: u64,
    data: Rc<EffectData>,
}

impl PartialEq for Pending {
    fn eq(&self, other: &Self) -> bool {
        (self.rank, self.seq) == (other.rank, other.seq)
    }
}
impl Eq for Pending {}
impl PartialOrd for Pending {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Pending {
    /// Reversed, so `BinaryHeap` (a max-heap) pops the lowest rank.
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        (other.rank, other.seq).cmp(&(self.rank, self.seq))
    }
}

/// The flush's queues: dirty Derivations by rank, and the Reactions held
/// until every derivation has settled. A Reaction's `queued` flag stays set
/// while it is held, deduplicating it across commits.
///
/// Derivations live in two places. Those a round's first commit dirties
/// arrive together and nearly in rank order (a signal's subscribers are in
/// the order they subscribed, which is mostly creation order), so they go
/// in `batch`, sorted once. Those dirtied while the round settles arrive
/// one or a few at a time and go in the `later` heap. Measured on a
/// hundred memos of one signal, a heap for all of them spent about a fifth
/// of the flush in `BinaryHeap::pop`.
#[derive(Default)]
struct FlushQueues {
    /// Sorted so the next to run is LAST (`Pending`'s order is reversed).
    batch: Vec<Pending>,
    later: std::collections::BinaryHeap<Pending>,
    reactions: Vec<Rc<EffectData>>,
    seq: u64,
    /// Derivations held by [`DerivationHold::Wait`], by the Reaction they
    /// wait on (keyed by its address, which the held `Rc` keeps unique).
    /// They keep `queued` set, so a commit doesn't queue them twice.
    /// Their outputs carry `SignalSlot::waiting`.
    waiting: FxHashMap<*const EffectData, Waiters>,
}

/// The Derivations waiting on one Reaction. The first sits inline: a driver
/// often holds a single memo, and a `Vec` for it would allocate on every
/// wait (measured: a hundred drivers each holding one memo made 200 more
/// allocations a flush, two a memo with the staged-queue take below).
struct Waiters {
    reaction: Rc<EffectData>,
    first: Rc<EffectData>,
    rest: Vec<Rc<EffectData>>,
}

impl Waiters {
    fn into_derivations(self) -> impl Iterator<Item = Rc<EffectData>> {
        std::iter::once(self.first).chain(self.rest)
    }
}

impl FlushQueues {
    fn pending(&mut self, rank: u64, data: Rc<EffectData>) -> Pending {
        let p = Pending { rank, seq: self.seq, data };
        self.seq += 1;
        p
    }

    /// Queue a derivation dirtied (or raised) while the round settles.
    fn push_later(&mut self, rank: u64, data: Rc<EffectData>) {
        let p = self.pending(rank, data);
        self.later.push(p);
    }

    /// Sort what a commit dirtied. `first` is the round's first commit.
    fn take_dirty(&mut self, dirty: &mut Vec<Rc<EffectData>>, first: bool) {
        for e in dirty.drain(..) {
            match e.derivation.as_ref().map(|dv| dv.rank.get()) {
                Some(rank) if first => {
                    let p = self.pending(rank, e);
                    self.batch.push(p);
                }
                Some(rank) => self.push_later(rank, e),
                None => self.reactions.push(e),
            }
        }
        if first {
            self.batch.sort_unstable();
        }
    }

    /// Hold `derivation` until `reaction` has had its turn.
    fn wait(&mut self, arena: &WorldArena, reaction: Rc<EffectData>, derivation: Rc<EffectData>) {
        mark_outputs(arena, &derivation, true);
        reaction.has_waiters.set(true);
        match self.waiting.entry(Rc::as_ptr(&reaction)) {
            std::collections::hash_map::Entry::Occupied(mut held) => held.get_mut().rest.push(derivation),
            std::collections::hash_map::Entry::Vacant(slot) => {
                slot.insert(Waiters { reaction, first: derivation, rest: Vec::new() });
            }
        }
    }

    /// Queue again every Derivation waiting on `reaction` (`None`: on any),
    /// which has had its turn. Each is checked again when it comes up, as
    /// another Reaction up its chain may still be to run. True if any was.
    fn release(&mut self, arena: &WorldArena, reaction: Option<*const EffectData>) -> bool {
        let requeue = |queues: &mut Self, d: Rc<EffectData>| {
            mark_outputs(arena, &d, false);
            let rank = d.derivation.as_deref().expect("only Derivations wait").rank.get();
            queues.push_later(rank, d);
        };
        match reaction {
            Some(r) => {
                let Some(held) = self.waiting.remove(&r) else { return false };
                for d in held.into_derivations() {
                    requeue(self, d);
                }
                true
            }
            None => {
                let all = std::mem::take(&mut self.waiting);
                let any = !all.is_empty();
                for (_, held) in all {
                    held.reaction.has_waiters.set(false);
                    for d in held.into_derivations() {
                        requeue(self, d);
                    }
                }
                any
            }
        }
    }

    /// The Reaction that a waiting Derivation writing `output` waits on.
    /// Scans: it is asked only when a Derivation reads a waiting one (a
    /// memo read outside the branch it was made in).
    fn waiting_on(&self, output: (u32, u32)) -> Option<Rc<EffectData>> {
        let writes = |d: &Rc<EffectData>| {
            let mut hit = false;
            if let Some(dv) = d.derivation.as_deref() {
                for_each_output(dv, |out| hit |= out == output);
            }
            hit
        };
        self.waiting.values().find_map(|held| {
            (writes(&held.first) || held.rest.iter().any(writes)).then(|| Rc::clone(&held.reaction))
        })
    }

    /// The lowest-ranked queued derivation.
    fn pop_derivation(&mut self) -> Option<Pending> {
        // `Pending` orders lowest rank greatest: take the greater.
        match (self.batch.last(), self.later.peek()) {
            (Some(b), Some(l)) if l > b => self.later.pop(),
            (Some(_), _) => self.batch.pop(),
            (None, _) => self.later.pop(),
        }
    }
}

/// Set or clear `SignalSlot::waiting` on everything `derivation` writes.
fn mark_outputs(arena: &WorldArena, derivation: &EffectData, waiting: bool) {
    let Some(dv) = derivation.derivation.as_deref() else { return };
    let mut signals = arena.signals.borrow_mut();
    for_each_output(dv, |(slot, gen)| {
        if let Some(s) = signals.get_mut(slot as usize).filter(|s| s.gen == gen) {
            s.waiting = waiting;
        }
    });
}

/// What keeps a dirty Derivation from running at its turn.
enum DerivationHold {
    /// A Reaction up its creator chain reads a signal that ranks as high as
    /// the Derivation, so that Reaction could still be dirtied this round:
    /// its rank has to rise past the signal's first.
    Raise(u64),
    /// This Reaction is still to run this round and may free the
    /// Derivation: it is up the creator chain, or it holds a Derivation
    /// this one reads. The Derivation runs, if it is still live, after it.
    Wait(Rc<EffectData>),
}

/// Whether the dirty Derivation `d` must wait (see [`DerivationHold`]).
///
/// A memo built inside a branch is created during the branch's driver's
/// run, so the driver is up its chain. When the driver's condition turns
/// false, the memo is dirty too (it reads what the condition read), and
/// running it first would run it on the state that closes the branch
/// (`user.unwrap()` once `user` is `None`). Waiting for the driver, which
/// frees it, means it never runs on that state. Whether a Reaction is to
/// run is final once every Derivation ranked below what it reads has
/// settled, so a Derivation that ranks no higher than one of those signals
/// is raised first.
///
/// Only Derivations wait. A Reaction that reads a waiting memo (a memo
/// passed out of its branch) runs with its previous value, and runs again
/// this round if the memo then changes.
fn derivation_hold(
    arena: &WorldArena,
    d: &EffectData,
    dv: &DerivationState,
    queues: &FlushQueues,
) -> Option<DerivationHold> {
    let any_waiting = !queues.waiting.is_empty();
    if d.creator.is_none() && !any_waiting {
        return None;
    }
    let signals = arena.signals.borrow();
    let waiting_dep = |deps: &[(u32, u32)]| {
        deps.iter()
            .copied()
            .find(|&(slot, gen)| signals.get(slot as usize).is_some_and(|s| s.gen == gen && s.waiting))
    };
    if any_waiting {
        if let Some(reaction) = waiting_dep(&d.deps.borrow()).and_then(|dep| queues.waiting_on(dep)) {
            return Some(DerivationHold::Wait(reaction));
        }
    }
    let mut up = d.creator.as_ref().and_then(std::rc::Weak::upgrade);
    let mut floor = 0;
    while let Some(a) = up {
        if !effect_is_live(arena, &a) {
            break;
        }
        match a.derivation.as_deref() {
            Some(adv) => floor = floor.max(adv.rank.get()),
            None => {
                if a.queued.get() {
                    return Some(DerivationHold::Wait(a));
                }
                let deps = a.deps.borrow();
                if any_waiting {
                    if let Some(reaction) = waiting_dep(&deps).and_then(|dep| queues.waiting_on(dep)) {
                        return Some(DerivationHold::Wait(reaction));
                    }
                }
                for &(slot, gen) in deps.iter() {
                    if let Some(sig) = signals.get(slot as usize).filter(|sig| sig.gen == gen) {
                        floor = floor.max(sig.rank);
                    }
                }
            }
        }
        up = a.creator.as_ref().and_then(std::rc::Weak::upgrade);
    }
    (floor >= dv.rank.get()).then_some(DerivationHold::Raise(floor + 1))
}

/// Run every queued Derivation, lowest rank first, unless it must wait
/// ([`derivation_hold`]). Each one's writes commit as soon as it returns,
/// so the next derivation reads them: a memo reading a source AND a memo of
/// that source runs once, with both fresh, and a chain of any length
/// settles in this one round.
fn settle(arena: &Rc<WorldArena>, queues: &mut FlushQueues, dirty: &mut Vec<Rc<EffectData>>, round: u64) {
    while let Some(Pending { data: d, .. }) = queues.pop_derivation() {
        if !effect_is_live(arena, &d) {
            d.queued.set(false);
            continue;
        }
        let dv = d.derivation.as_deref().expect("only Derivations are queued here");
        let mut count = dv.settle.get();
        if count.round != round {
            count = SettleCount { round, ..SettleCount::default() };
        }
        // It last read a signal that ranks as high as it does (a memo
        // created after it): run it after that signal's memo instead.
        // Past the limit (a cycle among memos, which no rank satisfies)
        // it runs where it is, and the run limit below decides.
        let epoch = arena.rank_epoch.get();
        if dv.ranked_at.get() != epoch {
            let need = rank_needed(arena, &d, dv);
            if need > dv.rank.get() && (count.raises as usize) < FLUSH_ROUND_LIMIT {
                count.raises += 1;
                dv.settle.set(count);
                raise_rank(arena, dv, need);
                queues.push_later(need, d);
                continue;
            }
            dv.ranked_at.set(epoch);
        }
        match derivation_hold(arena, &d, dv, queues) {
            Some(DerivationHold::Raise(need)) if (count.raises as usize) < FLUSH_ROUND_LIMIT => {
                count.raises += 1;
                dv.settle.set(count);
                raise_rank(arena, dv, need);
                queues.push_later(need, d);
                continue;
            }
            Some(DerivationHold::Wait(reaction)) => {
                dv.settle.set(count);
                queues.wait(arena, reaction, d);
                continue;
            }
            _ => {}
        }
        count.runs += 1;
        if count.runs as usize > FLUSH_ROUND_LIMIT {
            panic!(
                "flush did not settle: a memo ran {FLUSH_ROUND_LIMIT} times in one round — \
                 cyclic signal updates? (a memo that writes a signal it reads, directly or \
                 through other memos)"
            );
        }
        dv.settle.set(count);
        d.queued.set(false);
        run_effect(arena, &d);
        commit_derivation_writes(arena, dirty);
        if !dirty.is_empty() {
            queues.take_dirty(dirty, false);
        }
    }
}

/// Queue again the Derivations that waited on `reaction` (`None`: all of
/// them) and settle them. They run mid-way through the Reactions, whose
/// writes are staged for the next round: those are set aside, so only the
/// Derivations' own writes commit now. The Reactions their writes dirty
/// join `list` after `from`, at their depth.
fn settle_released(
    arena: &Rc<WorldArena>,
    queues: &mut FlushQueues,
    dirty: &mut Vec<Rc<EffectData>>,
    round: u64,
    reaction: Option<*const EffectData>,
    list: &mut Vec<Rc<EffectData>>,
    from: usize,
) -> bool {
    if !queues.release(arena, reaction) {
        return false;
    }
    // Set aside only a queue that holds something: taking an empty one
    // would leave the Derivations' writes a fresh buffer to allocate.
    let next_round = {
        let mut staged = arena.staged.borrow_mut();
        (!staged.is_empty()).then(|| std::mem::take(&mut *staged))
    };
    settle(arena, queues, dirty, round);
    if let Some(next_round) = next_round {
        let mut staged = arena.staged.borrow_mut();
        let left = std::mem::replace(&mut *staged, next_round);
        staged.extend(left);
    }
    for r in queues.reactions.drain(..) {
        let at = from + list[from..].partition_point(|x| x.depth <= r.depth);
        list.insert(at, r);
    }
    true
}

fn flush_arena(arena: &Rc<WorldArena>) {
    if arena.flushing.get() {
        diag_panic!(
            "reentrant-flush",
            "World::flush called re-entrantly from inside one of this world's own effects. \
             Writes made during a flush are staged and committed by the SAME flush's next \
             round — never call flush from effect bodies. (Flushing a DIFFERENT world from \
             an effect is fine; worlds are independent.)"
        );
    }
    arena.flushing.set(true);
    let _ = TLS.try_with(|t| t.borrow_mut().flush_depth += 1);
    struct Guard(Rc<WorldArena>);
    impl Drop for Guard {
        fn drop(&mut self) {
            self.0.flushing.set(false);
            let _ = TLS.try_with(|t| t.borrow_mut().flush_depth -= 1);
        }
    }
    let _guard = Guard(Rc::clone(arena));

    let mut queues = FlushQueues::default();
    let mut dirty: Vec<Rc<EffectData>> = Vec::new();
    for _ in 0..FLUSH_ROUND_LIMIT {
        let round = arena.round.get() + 1;
        arena.round.set(round);
        commit_staged(arena, &mut dirty);
        queues.take_dirty(&mut dirty, true);
        settle(arena, &mut queues, &mut dirty, round);
        if queues.reactions.is_empty() && queues.waiting.is_empty() {
            return; // settled: nothing staged, nothing to run
        }
        // Every derivation has settled, except those waiting on a Reaction:
        // run each held Reaction once against the consistent snapshot,
        // shallowest first (see `EffectData::depth`), in the order found
        // within one depth. Their writes stage for the next round. After
        // each, the Derivations that waited on it settle, and the
        // Reactions they wake join the list.
        let mut reactions = std::mem::take(&mut queues.reactions);
        if reactions.windows(2).any(|pair| pair[0].depth > pair[1].depth) {
            reactions.sort_by_key(|r| r.depth); // stable
        }
        let mut next = 0;
        loop {
            while next < reactions.len() {
                let waited_on = {
                    let r = &reactions[next];
                    r.queued.set(false);
                    if effect_is_live(arena, r) {
                        run_effect(arena, r);
                    }
                    r.has_waiters.take().then_some(Rc::as_ptr(r))
                };
                next += 1;
                if let Some(r) = waited_on {
                    settle_released(arena, &mut queues, &mut dirty, round, Some(r), &mut reactions, next);
                }
            }
            // Each Reaction a Derivation waited on was to run this round, so
            // none is left waiting; release any that is all the same.
            if queues.waiting.is_empty()
                || !settle_released(arena, &mut queues, &mut dirty, round, None, &mut reactions, next)
            {
                break;
            }
        }
    }
    panic!("flush did not settle after {FLUSH_ROUND_LIMIT} rounds — cyclic signal updates?");
}

/// Drain the staged queue, commit each signal, and push the deduplicated
/// dirty effects onto `dirty`. No user code runs here except `T: PartialEq`
/// and old-value `Drop` — both executed with the storage box moved out of
/// the arena.
fn commit_staged(arena: &Rc<WorldArena>, dirty: &mut Vec<Rc<EffectData>>) {
    let mut staged: Vec<u32> = std::mem::take(&mut *arena.staged.borrow_mut());
    for &slot in &staged {
        commit_slot(arena, slot, dirty);
    }
    // Hand the buffer back: a flush commits after every Derivation, and the
    // next write should not allocate. Unless an old value's `Drop` staged
    // something meanwhile, in which case that queue stays.
    staged.clear();
    let mut queue = arena.staged.borrow_mut();
    if queue.is_empty() {
        *queue = staged;
    }
}

/// `commit_staged` after a Derivation's run. Almost every run staged one
/// signal (a memo's cache), so that one commits directly, without the
/// queue's take and hand-back (measured: a tenth of a flush over a hundred
/// memos whose values didn't change).
fn commit_derivation_writes(arena: &Rc<WorldArena>, dirty: &mut Vec<Rc<EffectData>>) {
    let one = {
        let mut queue = arena.staged.borrow_mut();
        if queue.len() == 1 { queue.pop() } else { None }
    };
    match one {
        Some(slot) => commit_slot(arena, slot, dirty),
        None => commit_staged(arena, dirty),
    }
}

/// Commit one staged signal and push the effects it wakes onto `dirty`.
fn commit_slot(arena: &Rc<WorldArena>, slot: u32, dirty: &mut Vec<Rc<EffectData>>) {
    // Phase 1: pull staging metadata + the storage box out.
    let (mut data, gen, forced) = {
        let mut signals = arena.signals.borrow_mut();
        let Some(s) = signals.get_mut(slot as usize) else { return };
        s.queued = false;
        let forced = std::mem::take(&mut s.forced);
        match s.data.take() {
            Some(d) => (d, s.gen, forced),
            None => return, // freed while staged: nothing to commit
        }
    };
    // Phase 2: commit borrow-free (runs T::eq; drops the old value).
    let changed = data.commit(forced);
    // Phase 3: put the box back and snapshot subscribers if notifying.
    // The gen guard covers the pathological case of the slot being freed
    // by a T::eq / Drop side effect during phase 2.
    let subs: Vec<EffectKey> = {
        let mut signals = arena.signals.borrow_mut();
        match signals.get_mut(slot as usize) {
            Some(s) if s.gen == gen && s.data.is_none() => {
                s.data = Some(data);
                if changed { s.subscribers.clone() } else { Vec::new() }
            }
            _ => Vec::new(),
        }
    };
    for (eslot, egen) in subs {
        let ed = {
            let effects = arena.effects.borrow();
            effects
                .get(eslot as usize)
                .and_then(|e| if e.gen == egen { e.data.clone() } else { None })
        };
        if let Some(ed) = ed {
            if !ed.queued.get() {
                ed.queued.set(true);
                dirty.push(ed);
            }
        }
    }
}

/// Is this effect's slot still occupied by this exact effect? Guards against
/// running an effect that was freed (its Owned dropped) after being
/// collected as dirty but before its turn.
fn effect_is_live(arena: &WorldArena, data: &EffectData) -> bool {
    arena
        .effects
        .borrow()
        .get(data.slot as usize)
        .is_some_and(|s| s.gen == data.gen && s.data.is_some())
}


#[derive(Clone, Copy)]
pub(crate) enum OwnedItem {
    Signal { world: WorldId, slot: u32, gen: u32 },
    Effect { world: WorldId, slot: u32, gen: u32 },
    /// A `provide`d context entry (see [`provide`]). Retracted on drop so
    /// a provision cannot outlive the scope-owned handles it carries.
    Context { world: WorldId, key: CtxKey, id: u64 },
    /// A stored value (see [`StoredArena`]). Freed with the signals, last.
    Stored(StoredKey),
}


/// Returns whether a collector took the item. `false` means world-root:
/// freed only when the world drops.
pub(crate) fn register_owned(item: OwnedItem) -> bool {
    with_tls(|t| {
        if let Some(top) = t.collectors.last_mut() {
            top.push(item);
            true
        } else {
            // No collector: world-root-owned; freed when the world drops.
            false
        }
    })
}

pub(crate) fn collect_begin() {
    with_tls(|t| {
        t.collectors.push(Vec::new());
        let id = t.next_collector_id;
        t.next_collector_id += 1;
        t.collector_ids.push(id);
    });
}

/// Pop the innermost collector. `None` only when the TLS is gone.
pub(crate) fn collect_end() -> Option<Vec<OwnedItem>> {
    TLS.try_with(|t| {
        let mut t = t.borrow_mut();
        t.collector_ids.pop();
        t.collectors.pop()
    })
    .ok()
    .flatten()
}

/// Run `f`, collecting every signal and effect it creates (in any world)
/// into the returned items. Collectors stack: an inner collection's
/// creations belong to the INNER scope only. If `f` panics, everything
/// collected so far is freed before the panic propagates.
fn collect<R>(f: impl FnOnce() -> R) -> (R, Vec<OwnedItem>) {
    collect_begin();
    struct Guard {
        armed: bool,
    }
    impl Drop for Guard {
        fn drop(&mut self) {
            if self.armed {
                // Panic path: pop the collector and free what it gathered.
                drop_items(collect_end().unwrap_or_default());
            }
        }
    }
    let mut guard = Guard { armed: true };
    let result = f();
    guard.armed = false;
    let items = collect_end().expect("collector stack imbalance");
    (result, items)
}

/// Tear down a scope's items: retract context, free effects (cleanups
/// first), then free signals. Items whose world is already dead are skipped
/// (the world drop already tore them down).
pub(crate) fn drop_items(items: Vec<OwnedItem>) {
    // Context entries first, BEFORE any slot is freed: an effect
    // cleanup (next pass) that injects must not be handed a provision
    // whose signals this same drop is about to free. Retracted first,
    // it gets `None` — or the outer scope's still-live provision — and
    // can act on that. Retracted last, it would read freed slots.
    for item in &items {
        if let OwnedItem::Context { world, key, id } = *item {
            if let Some(arena) = arena_of(world) {
                retract_context(&arena, key, id);
            }
        }
    }
    // Effects next, in creation order: every cleanup can still read the
    // scope's sibling signals (freed only in the final pass).
    for item in &items {
        if let OwnedItem::Effect { world, slot, gen } = *item {
            if let Some(arena) = arena_of(world) {
                free_effect(&arena, slot, gen);
            }
        }
    }
    for item in &items {
        if let OwnedItem::Signal { world, slot, gen } = *item {
            if let Some(arena) = arena_of(world) {
                free_signal(&arena, slot, gen);
            }
        }
    }
    // Stored values last, like signals: a cleanup above may have read one.
    // Freeing parks each value; dropping them waits until every slot of
    // the scope is free and no storage borrow is held (`drop_freed_stored`).
    let mut last: Option<Rc<WorldArena>> = None;
    for item in &items {
        if let OwnedItem::Stored(key) = *item {
            if last.as_ref().is_none_or(|a| a.id != key.world) {
                if let Some(prev) = last.take() {
                    drop_freed_stored(&prev);
                }
                last = arena_of(key.world);
            }
            if let Some(arena) = &last {
                free_stored(arena, key);
            }
        }
    }
    if let Some(arena) = last {
        drop_freed_stored(&arena);
    }
}


// ============================================================================
// The parts of the public API whose bodies were engine work, and the
// `Engine` impl over all of the above.
// ============================================================================

fn world_new() -> WorldId {
    with_tls(|t| {
        // 0 is never a world. The count wraps after 2^32 worlds, so step over
        // any that is still alive here.
        let id = loop {
            let id = NEXT_WORLD.fetch_add(1, Ordering::Relaxed);
            if id != 0 && !t.worlds.contains_key(&id) {
                break id;
            }
        };
        let arena = Rc::new(WorldArena {
            id,
            signals: RefCell::new(Vec::new()),
            free_signals: RefCell::new(Vec::new()),
            effects: RefCell::new(Vec::new()),
            free_effects: RefCell::new(Vec::new()),
            staged: RefCell::new(Vec::new()),
            context: RefCell::new(FxHashMap::default()),
            next_ctx_id: Cell::new(0),
            flushing: Cell::new(false),
            next_rank: Cell::new(1),
            round: Cell::new(0),
            rank_epoch: Cell::new(0),
            stored: RefCell::new(StoredArena::default()),
        });
        t.worlds.insert(id, arena);
        id
    })
}

fn world_drop(world: WorldId) {
    let Some(arena) = arena_of(world) else { return };
    // Run every live effect's cleanups while the world is STILL
    // registered, so cleanup code can read/write sibling signals (writes
    // stage into a queue that will simply never flush). Only then remove
    // the registry entry — after that, handle reads see "dead world".
    let datas: Vec<Rc<EffectData>> = arena
        .effects
        .borrow()
        .iter()
        .filter_map(|slot| slot.data.clone())
        .collect();
    for data in datas {
        run_cleanups(&data);
    }
    // try_with: this drop may run during thread TLS teardown, where
    // touching a destroyed TLS key would abort (see the runtime-core
    // thread-death guards this mirrors).
    // The registry entry and the cache entry are taken out under the
    // borrow and dropped after it: they are clones of `arena` (still held
    // here), so nothing frees yet, but the discipline is the kernel's —
    // no Drop runs while the TLS borrow is held.
    let removed = TLS
        .try_with(|t| {
            let t = &mut *t.borrow_mut();
            let entry = t.worlds.remove(&world);
            let cached = if t.cached_id.get() == world {
                t.cached_id.set(0);
                t.cached_arena.borrow_mut().take()
            } else {
                None
            };
            (entry, cached)
        })
        .ok();
    drop(removed);
}

// Each region guard is a begin/end pair with a closure form built on it.
// The closure forms are what the typed layer uses; the pairs exist for the
// bridge, whose closures live on the far side of a boundary that only plain
// values cross. Ends tolerate a torn-down TLS (`try_with`) because they run
// from guards that may fire during thread teardown.

pub(crate) fn enter_push(world: WorldId) {
    with_tls(|t| t.enter_stack.push(world));
}

pub(crate) fn enter_pop() {
    let _ = TLS.try_with(|t| {
        t.borrow_mut().enter_stack.pop();
    });
}

fn world_enter<R>(world: WorldId, f: impl FnOnce() -> R) -> R {
    enter_push(world);
    struct Guard;
    impl Drop for Guard {
        fn drop(&mut self) {
            enter_pop();
        }
    }
    let _guard = Guard;
    f()
}

pub(crate) fn untrack_push() {
    with_tls(|t| t.untrack_depth += 1);
}

#[cfg(test)]
pub(crate) fn live_effects(world: WorldId) -> usize {
    arena_of(world).map_or(0, |a| a.effects.borrow().iter().filter(|e| e.data.is_some()).count())
}

#[cfg(test)]
pub(crate) fn untrack_depth() -> u32 {
    with_tls(|t| t.untrack_depth)
}

pub(crate) fn untrack_pop() {
    let _ = TLS.try_with(|t| {
        t.borrow_mut().untrack_depth -= 1;
    });
}

fn untrack<R>(f: impl FnOnce() -> R) -> R {
    untrack_push();
    struct Guard;
    impl Drop for Guard {
        fn drop(&mut self) {
            untrack_pop();
        }
    }
    let _guard = Guard;
    f()
}

/// The collector stack an `unscoped` region suspended.
pub(crate) type SavedCollectors = (Vec<Vec<OwnedItem>>, Vec<u64>);

pub(crate) fn unscoped_begin() -> SavedCollectors {
    with_tls(|t| (std::mem::take(&mut t.collectors), std::mem::take(&mut t.collector_ids)))
}

pub(crate) fn unscoped_end(saved: SavedCollectors) {
    let _ = TLS.try_with(|t| {
        let mut t = t.borrow_mut();
        // Anything the suspended region pushed (it starts empty, so
        // only a nested `collect_owned` that itself panicked could
        // leave residue) is world-root-owned by construction; the
        // outer stack is restored verbatim.
        debug_assert!(
            t.collectors.is_empty(),
            "unscoped: collector stack not empty on exit — a nested \
             collect_owned failed to pop"
        );
        (t.collectors, t.collector_ids) = saved;
    });
}

fn unscoped<R>(f: impl FnOnce() -> R) -> R {
    // Tell the hot-reload state carrier this region creates
    // world-lifetime services, not component state. See the typed
    // layer's `signal_in`.
    #[cfg(feature = "hot-reload")]
    let _world_lifetime = crate::hot_state::WorldLifetimeRegion::enter();
    struct Guard {
        saved: SavedCollectors,
    }
    impl Drop for Guard {
        fn drop(&mut self) {
            unscoped_end(std::mem::take(&mut self.saved));
        }
    }
    let _guard = Guard { saved: unscoped_begin() };
    f()
}

/// The running-effect stack and its parallel pending-dependency frames —
/// what `unanchored` suspends and restores as one unit.
pub(crate) type EffectFrames = (Vec<(WorldId, u32, u32)>, Vec<Vec<(u32, u32)>>);

pub(crate) fn unanchored_begin() -> EffectFrames {
    with_tls(|t| (std::mem::take(&mut t.effect_stack), std::mem::take(&mut t.pending_deps)))
}

pub(crate) fn unanchored_end(saved: EffectFrames) {
    let (effects, pending) = saved;
    let _ = TLS.try_with(|t| {
        let mut t = t.borrow_mut();
        // Anything the suspended region pushed is popped by the
        // same `run_effect` that pushed it; the outer stacks are
        // restored verbatim.
        debug_assert!(
            t.effect_stack.is_empty() && t.pending_deps.is_empty(),
            "unanchored: effect stack not empty on exit — a nested \
             effect run failed to pop"
        );
        t.effect_stack = effects;
        t.pending_deps = pending;
    });
}

fn unanchored<R>(f: impl FnOnce() -> R) -> R {
    struct Guard {
        saved: EffectFrames,
    }
    impl Drop for Guard {
        fn drop(&mut self) {
            unanchored_end(std::mem::take(&mut self.saved));
        }
    }
    let _guard = Guard { saved: unanchored_begin() };
    f()
}

// Keep the leading sentence stable: docs and downstream comments quote
// it. The rest names the fix for the everyday way to get here — a
// `#[component]` body or mount handler, which never runs inside an effect.
pub(crate) const ON_CLEANUP_OUTSIDE_EFFECT: &str = "on_cleanup called outside an effect. It registers on the \
    innermost RUNNING effect, and component bodies, mount handlers and the initial realize are not effect \
    bodies. For teardown when a component or scope unmounts, use `on_scope_drop(f)` instead; inside an \
    effect, `on_cleanup` (or returning the cleanup closure) is correct.";

pub(crate) fn on_cleanup(f: Box<dyn FnOnce()>) {
    let top = TLS.with(|t| t.borrow().effect_stack.last().copied());
    let Some((world, slot, gen)) = top else {
        panic!("{ON_CLEANUP_OUTSIDE_EFFECT}");
    };
    let Some(arena) = arena_of(world) else { return };
    let data = {
        let effects = arena.effects.borrow();
        effects
            .get(slot as usize)
            .and_then(|e| if e.gen == gen { e.data.clone() } else { None })
    };
    if let Some(data) = data {
        data.cleanups.borrow_mut().push(f);
    }
}

/// `World::provide`'s body, for any key.
pub(crate) fn world_provide(world: WorldId, key: CtxKey, value: Box<dyn Any>) {
    let Some(arena) = arena_of(world) else { return };
    let id = arena.next_ctx_id.get();
    arena.next_ctx_id.set(id.wrapping_add(1));
    arena.context.borrow_mut().entry(key).or_default().push(CtxEntry { id, global: true, value });
}

/// `provide`'s body, for any key: add the entry to the ambient world,
/// owned by the innermost collector. Inside a tree and owned, it goes on
/// the ambient frame's chain, so only code built inside the provider sees
/// it; otherwise it is world-wide (see [`CtxEntry::global`]).
pub(crate) fn ctx_provide(key: CtxKey, value: Box<dyn Any>) {
    let lexical =
        with_tls(|t| matches!(t.ctx_frame, CtxFrame::Tree(_)) && !t.collectors.is_empty());
    let (world, key, id) = push_context(key, value, !lexical);
    register_owned(OwnedItem::Context { world, key, id });
    if lexical {
        with_tls(|t| {
            if let CtxFrame::Tree(chain) = &mut t.ctx_frame {
                let parent = chain.take();
                *chain = Some(Rc::new(CtxLink { world, key, id, parent }));
            }
        });
    }
}

/// `inject`'s body, for any key: the provision of `key` visible from the
/// ambient frame (see [`CtxFrame`]).
pub(crate) fn context_lookup<R>(arena: &WorldArena, key: CtxKey, f: impl FnOnce(&dyn Any) -> R) -> Option<R> {
    let frame = TLS.try_with(|t| t.borrow().ctx_frame.clone()).unwrap_or_default();
    let ctx = arena.context.borrow();
    let entries = ctx.get(&key)?;
    let entry = match &frame {
        CtxFrame::Outside => entries.last(),
        CtxFrame::Tree(chain) => {
            let mut link = chain.as_deref();
            let mut found = None;
            while let Some(l) = link {
                if l.key == key && l.world == arena.id {
                    // Absent once its scope retracted it: what it shadowed
                    // further up the chain shows through.
                    if let Some(entry) = entries.iter().rev().find(|e| e.id == l.id) {
                        found = Some(entry);
                        break;
                    }
                }
                link = l.parent.as_deref();
            }
            found.or_else(|| entries.iter().rev().find(|e| e.global))
        }
    }?;
    Some(f(&*entry.value))
}

/// The ambient context frame.
pub(crate) fn ctx_frame() -> CtxFrame {
    TLS.try_with(|t| t.borrow().ctx_frame.clone()).unwrap_or_default()
}

/// Make `frame` the ambient context frame, returning the one it replaces.
pub(crate) fn ctx_frame_swap(frame: CtxFrame) -> CtxFrame {
    TLS.try_with(|t| std::mem::replace(&mut t.borrow_mut().ctx_frame, frame)).unwrap_or_default()
}

impl Engine for Native {
    type Scope = Vec<OwnedItem>;

    #[inline]
    fn world_new() -> WorldId {
        world_new()
    }
    #[inline]
    fn world_drop(world: WorldId) {
        world_drop(world)
    }
    #[inline]
    fn world_enter<R>(world: WorldId, f: impl FnOnce() -> R) -> R {
        world_enter(world, f)
    }
    #[inline]
    fn ambient_world() -> Option<WorldId> {
        TLS.try_with(|t| t.borrow().enter_stack.last().copied()).ok().flatten()
    }
    #[inline]
    fn world_flush(world: WorldId) {
        if let Some(arena) = arena_of(world) {
            flush_arena(&arena);
        }
    }
    #[inline]
    fn world_is_flushing(world: WorldId) -> bool {
        arena_of(world).is_some_and(|a| a.flushing.get())
    }
    #[inline]
    fn world_provide(world: WorldId, key: TypeId, value: Box<dyn Any>) {
        world_provide(world, CtxKey::Type(key), value)
    }
    #[inline]
    fn world_inject<R>(world: WorldId, key: TypeId, f: impl FnOnce(&dyn Any) -> R) -> Option<R> {
        let arena = arena_of(world)?;
        context_lookup(&arena, CtxKey::Type(key), f)
    }

    #[inline]
    fn is_flushing() -> bool {
        TLS.try_with(|t| t.borrow().flush_depth > 0).unwrap_or(false)
    }
    #[inline]
    fn is_entered() -> bool {
        TLS.try_with(|t| {
            let t = t.borrow();
            t.enter_stack.last().map(|id| t.worlds.contains_key(id)).unwrap_or(false)
        })
        .unwrap_or(false)
    }
    #[inline]
    fn in_effect() -> bool {
        TLS.try_with(|t| !t.borrow().effect_stack.is_empty()).unwrap_or(false)
    }
    #[inline]
    fn effect_depth() -> usize {
        TLS.try_with(|t| t.borrow().effect_stack.len()).unwrap_or(0)
    }
    #[inline]
    fn current_effect() -> Option<(WorldId, u32, u32)> {
        TLS.try_with(|t| t.borrow().effect_stack.last().copied()).ok()?
    }
    #[inline]
    fn in_collector() -> bool {
        TLS.try_with(|t| !t.borrow().collectors.is_empty()).unwrap_or(false)
    }
    #[inline]
    fn collector_id() -> Option<u64> {
        TLS.try_with(|t| t.borrow().collector_ids.last().copied()).ok().flatten()
    }

    #[inline]
    fn signal_create(world: Option<WorldId>, data: Box<dyn AnySignal>, site: SiteLoc) -> (WorldId, u32, u32, bool) {
        let create = |arena: &Rc<WorldArena>| {
            let (slot, gen, collected) = create_signal(arena, data, site);
            (arena.id, slot, gen, collected)
        };
        match world {
            None => with_ambient("signal()", create),
            Some(world) => match arena_of(world) {
                Some(arena) => create(&arena),
                None => panic!("runtime-world: signal created in a dead world {world}"),
            },
        }
    }
    #[inline]
    fn signal_access<R>(
        world: WorldId,
        slot: u32,
        gen: u32,
        f: impl FnOnce(&mut dyn AnySignal) -> R,
    ) -> Access<R> {
        match arena_of(world) {
            Some(arena) => Access::Done(with_signal_data(&arena, world, slot, gen, f)),
            None => Access::DeadWorld,
        }
    }
    #[inline]
    fn signal_read<R>(
        world: WorldId,
        slot: u32,
        gen: u32,
        track: bool,
        f: impl FnOnce(&mut dyn AnySignal, bool) -> R,
    ) -> Access<R> {
        // The pre-seam order: resolve the arena, subscribe, access.
        let Some(arena) = arena_of(world) else { return Access::DeadWorld };
        let subscribed = track && maybe_subscribe(world, slot, gen);
        Access::Done(with_signal_data(&arena, world, slot, gen, |d| f(d, subscribed)))
    }
    #[inline]
    fn signal_write<R>(
        world: WorldId,
        slot: u32,
        gen: u32,
        force: bool,
        f: impl FnOnce(&mut dyn AnySignal) -> R,
    ) -> Access<R> {
        // The pre-seam shape: resolve once, write, enqueue.
        let Some(arena) = arena_of(world) else { return Access::DeadWorld };
        let r = with_signal_data(&arena, world, slot, gen, f);
        enqueue(&arena, slot, gen, force);
        Access::Done(r)
    }
    #[inline]
    fn signal_touch(world: WorldId, slot: u32, gen: u32) {
        let Some(arena) = arena_of(world) else { return };
        let live = arena.signals.borrow().get(slot as usize).is_some_and(|s| s.gen == gen);
        if !live {
            stale_signal_panic(world, slot);
        }
        enqueue(&arena, slot, gen, true);
    }
    #[inline]
    fn stored_create<T: 'static>(value: T, _site: SiteLoc) -> StoredKey {
        stored_create(value)
    }
    #[inline]
    fn stored_read<T: 'static, R>(key: StoredKey, f: impl FnOnce(&T) -> R) -> Access<R> {
        stored_read(key, f)
    }
    fn stored_is_alive(key: StoredKey) -> bool {
        stored_is_alive(key)
    }
    #[cfg(debug_assertions)]
    fn stored_count(world: WorldId) -> usize {
        stored_count(world)
    }
    #[inline]
    fn signal_is_alive(world: WorldId, slot: u32, gen: u32) -> bool {
        signal_is_alive(world, slot, gen)
    }
    #[inline]
    fn signal_subscriber_count(world: WorldId, slot: u32, gen: u32) -> usize {
        signal_subscriber_count(world, slot, gen)
    }
    #[cfg(debug_assertions)]
    #[inline]
    fn signal_created_at(world: WorldId, slot: u32) -> Option<SiteLoc> {
        let arena = arena_of(world)?;
        let signals = arena.signals.borrow();
        signals.get(slot as usize).map(|s| s.created_at)
    }

    #[inline]
    fn effect_create(world: Option<WorldId>, class: EffectClass, body: Box<dyn FnMut()>) -> (WorldId, u32, u32) {
        let create = |arena: &Rc<WorldArena>| {
            let (slot, gen) = create_effect(arena, class, body);
            (arena.id, slot, gen)
        };
        match world {
            None => with_ambient("effect()", create),
            Some(world) => match arena_of(world) {
                Some(arena) => create(&arena),
                None => panic!("runtime-world: effect created in a dead world {world}"),
            },
        }
    }
    #[inline]
    fn effect_is_alive(world: WorldId, slot: u32, gen: u32) -> bool {
        effect_is_alive(world, slot, gen)
    }
    #[inline]
    fn on_cleanup(f: Box<dyn FnOnce()>) {
        on_cleanup(f)
    }

    #[inline]
    fn untrack<R>(f: impl FnOnce() -> R) -> R {
        untrack(f)
    }
    #[inline]
    fn unscoped<R>(f: impl FnOnce() -> R) -> R {
        unscoped(f)
    }
    #[inline]
    fn unanchored<R>(f: impl FnOnce() -> R) -> R {
        unanchored(f)
    }

    #[inline]
    fn collect<R>(f: impl FnOnce() -> R) -> (R, Self::Scope) {
        collect(f)
    }
    #[inline]
    fn scope_merge(into: &mut Self::Scope, mut other: Self::Scope) {
        into.append(&mut other);
    }
    #[inline]
    fn scope_len(scope: &Self::Scope) -> usize {
        scope.len()
    }
    #[inline]
    fn scope_drop(scope: &mut Self::Scope) {
        drop_items(std::mem::take(scope));
    }
    const RETIRES_SIGNALS: bool = true;
    fn scope_retire(scope: &mut Self::Scope) -> Option<Self::Scope> {
        let (signals, rest): (Vec<OwnedItem>, Vec<OwnedItem>) =
            std::mem::take(scope)
                .into_iter()
                .partition(|item| matches!(item, OwnedItem::Signal { .. } | OwnedItem::Stored(_)));
        drop_items(rest);
        Some(signals)
    }

    #[inline]
    fn ctx_provide(key: TypeId, value: Box<dyn Any>) {
        ctx_provide(CtxKey::Type(key), value)
    }

    type CtxFrame = CtxFrame;
    fn ctx_frame() -> CtxFrame {
        ctx_frame()
    }
    fn ctx_tree_frame() -> CtxFrame {
        ctx_frame().into_tree()
    }
    fn ctx_frame_swap(frame: CtxFrame) -> CtxFrame {
        ctx_frame_swap(frame)
    }
    fn ctx_frame_same(a: &CtxFrame, b: &CtxFrame) -> bool {
        a.same(b)
    }
    #[inline]
    fn ctx_inject<R>(key: TypeId, f: impl FnOnce(&dyn Any) -> R) -> Option<R> {
        with_ambient("inject()", |arena| context_lookup(arena, CtxKey::Type(key), f))
    }
}

/// Stored values across a hot patch. A test binary holds one compile of
/// each type, so the patched one is played by a second type presenting the
/// first one's `TypeId`, which is what rustc gives an edited function-local
/// type (see [`ValueType`]). `build-runtime-server` builds real patches.
#[cfg(all(test, feature = "hot-reload"))]
mod hot_patch_tests {
    use super::*;
    use crate::{collect_owned, stored, Stored, World};
    use std::marker::PhantomData;

    /// `struct Row { v: u8 }`, in the running program.
    struct Before(u8);
    /// `struct Row { v: [u8; 64] }`, in the patch.
    struct After([u8; 64]);

    /// The key the patch's `stored::<Row>` computes: the running program's
    /// `TypeId`, and a constant of its own.
    fn patched_key() -> SlabKey {
        SlabKey { type_id: TypeId::of::<Before>(), ..SlabKey::of::<After>() }
    }

    fn stored_after(value: After) -> Stored<After> {
        Stored { key: stored_create_in(patched_key(), value), _marker: PhantomData }
    }

    /// The kept world of a web rebuild: the old rows are freed, their slab
    /// stays, and the patched component makes rows of the new layout. Put in
    /// the old slab they were written past the end of its buffer.
    #[test]
    fn regression_hot_patch_layout_change_never_reuses_slab_3990() {
        let world = World::new();
        let kept = world.enter(|| stored(Before(9)));
        let (old, owned) = world.enter(|| collect_owned(|| (0..4).map(|i| stored(Before(i))).collect::<Vec<_>>()));
        drop(owned);

        let new: Vec<_> = world.enter(|| (0..8).map(|i| stored_after(After([i; 64]))).collect());
        for (i, s) in new.iter().enumerate() {
            assert_ne!(s.key.slab, kept.key.slab, "the patched type was put in the old layout's slab");
            assert_eq!(s.key.slab, new[0].key.slab, "the patched type has one slab of its own");
            assert_eq!(s.read(|v| v.0), [i as u8; 64]);
        }

        // Old code still running after the patch keeps its own slab.
        let late = world.enter(|| stored(Before(7)));
        assert_eq!(late.key.slab, old[0].key.slab);
        assert_eq!(late.read(|v| v.0), 7);
        assert_eq!(kept.read(|v| v.0), 9);
    }

    /// A handle that outlived the rebuild (a `thread_local` cache), read by
    /// patched code: the bytes are the old layout's, so the read refuses.
    #[test]
    #[should_panic(expected = "idealyst[hot-patch-layout]")]
    fn a_handle_from_before_the_patch_refuses_a_read_at_another_layout() {
        let world = World::new();
        let old = world.enter(|| stored(Before(9)));
        let patched: Stored<After> = Stored { key: old.key, _marker: PhantomData };
        patched.read(|_| ());
    }
}

/// The kernel's thread-local initialised a second time on one thread, as
/// Android's does when something touches it after its destructor. std's
/// refuses that access, so the test swaps in the fresh value by hand.
#[cfg(all(test, not(feature = "loopback-engine")))]
mod second_thread_local_tests {
    use super::*;
    use crate::{signal, stored, World};
    use std::panic::{catch_unwind, AssertUnwindSafe};

    #[test]
    fn regression_a_second_thread_local_never_reuses_a_world_id_3990() {
        let old_world = World::new();
        let (old_stored, old_signal) = old_world.enter(|| (stored(1u8), signal(1u8)));

        let ended = with_tls(|t| std::mem::replace(t, Tls::new()));
        drop(ended);

        let world = World::new();
        let (kept, count) = world.enter(|| (stored([7u64; 8]), signal(7u64)));
        assert_ne!(old_stored.key.world, kept.key.world);

        // The old handles name a dead world, not the new one's slots.
        assert!(catch_unwind(AssertUnwindSafe(|| old_stored.read(|v| *v))).is_err());
        assert!(catch_unwind(AssertUnwindSafe(|| old_signal.peek())).is_err());
        // Nor does the old world's drop end the new world.
        drop(old_world);
        assert_eq!(kept.read(|v| *v), [7; 8]);
        assert_eq!(count.peek(), 7);
    }
}
