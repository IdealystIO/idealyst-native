# Reactivity

The reactivity system is the substrate everything else assumes. Scene
drivers use it to wire backend updates to signal changes; the styling
system uses it to re-resolve stylesheets when the theme changes;
navigation stages its commands into it. Understanding this layer makes
the rest of the framework legible.

The kernel lives in `crates/runtime/world` (`runtime_world`). Author code
reaches it through `idealyst::…`: the `idealyst` crate re-exports
`runtime_core`, whose root is a paper-thin re-export of
`runtime_vocabulary::glue`.

## Model

The framework's reactivity is **fine-grained, single-threaded,
arena-backed, and staged-commit**.

- **Fine-grained**: a committed change re-runs only the effects that read
  the signal on their last run. No virtual DOM, no diff pass, no
  component-level re-render. The unit of update is "the closure that
  read this signal."
- **Single-threaded**: all signal reads, effect runs, and arena
  operations happen on one thread. UIs aren't compute-bound; the
  ergonomics gain from skipping `Send` / `Sync` is large.
- **Arena-backed**: signals and effects live in a per-world arena.
  Handles (`Signal<T>`, `ReadSignal<T>`, `WriteSignal<T>`, `Effect`,
  `Memo<T>`) are `Copy` triples of `(world id, slot, generation)` — not
  `Rc`-style owning references. This eliminates the `.clone()`
  boilerplate at closure boundaries typical of Rust reactive systems.
- **Staged-commit**: a write records a *pending* value and changes
  nothing observable. The world's flush commits every staged write as one
  logical update. See
  [`automatic-batching.md`](automatic-batching.md) for the flush
  algorithm and the per-backend drivers.

### `World` — the reactive runtime instance

Reactive state belongs to a `World` (`crates/runtime/world/src/lib.rs`).
A world owns an arena of generational signal/effect slots, a staged
queue, and a typed context map. Several worlds coexist on a thread and
flush independently: `World::enter` sets the *creation* context, while
handle *use* routes through the handle's own world id
(`tests.rs::worlds_are_discrete`, `parallel_worlds_flush_and_drop_independently`).
That is what lets SSR build one world per request and drop it after
serializing (`crates/backend/ssr/tests/newcore_isolation.rs`), and what
lets an embedded app mounted inside a host page write into the host's
world.

A single thread-local holds the whole registry (`world id → arena`)
plus every transient stack. Like every framework thread-local it is
declared with `runtime_tls::thread_local!`: on Android, where std gives
each `thread_local!` its own pthread key and bionic aborts past 128, that
macro puts all of them in one per-thread table (`crates/runtime/tls`).

Slots are **generational**: freeing a slot bumps its generation, so a
stale `Copy` handle whose scope was dropped can never alias the slot's
next occupant — it panics with a diagnostic
(`tests.rs::stale_signal_read_panics`, `stale_signal_write_panics`).

## The primitives

### `Signal<T>: Copy`

A `Copy` handle to an arena cell of type `T`, where `T: PartialEq` (the
guarded-commit bound). Reads see the committed value and subscribe the
running effect; writes stage.

```rust
let count = signal(0);        // Signal<i32>, created in the ambient world
let _ = count.get();          // committed read; subscribes the running effect
count.set(5);                 // stages 5; nothing observable yet
count.update(|n| n + 1);      // read-modify-write on the staged value
```

`signal(v)` creates into the **ambient** world and therefore requires
`World::enter` — component bodies and effect bodies are entered, event
handlers are not (`tests.rs::ambient_api_requires_a_world`). See
[Handlers run outside the world](#handlers-run-outside-the-world).

#### The read surface

| method | tracks | sees |
|---|---|---|
| `get()` | yes | committed value (`T: Clone`) |
| `peek()` | no | committed value (`T: Clone`) |
| `with(\|&T\| …)` | yes | committed value, borrowed — no clone |
| `with_untracked(\|&T\| …)` | no | committed value, borrowed |

No read ever returns a staged value. `peek()` is the untracked read.
Use it for
self-referential writes inside an effect (`set(peek() + 1)` with `get()`
would re-trigger the effect forever) and `with()` for large values
(`Vec` rows) where the clone is the cost
(`tests.rs::peek_never_subscribes`, `with_reads_without_cloning_and_tracks`).

Reading the *same* signal again from inside a `with` closure is a
reentrancy error — the storage is moved out for the closure's duration.
Other signals are fine.

#### The write surface

| method | writes | notifies | on |
|---|---|---|---|
| `set(v)` | stages | at commit, only if the committed value changed | `T: PartialEq` |
| `set_always(v)` | stages | at commit, always | `T: PartialEq` |
| `touch()` | no | at commit, always | any signal |
| `set_untracked(v)` | commits directly | never | `T: PartialEq` |
| `update(\|&T\| -> T)` | stages, composing on the staged value | at commit, only if changed | `T: PartialEq` |

`set` being equality-guarded is the default the other fine-grained
frameworks ship (Solid, Vue, React's bail-out): a same-value write wakes
nobody, which also starves the echo loops two-way-bound signal props
could otherwise feed. Guarding is evaluated **at commit**, so an
`A→B→A` round trip inside one turn nets to zero fan-out
(`tests.rs::set_net_zero_flush_window_skips_fanout`). `set_always` is
the retrigger spelling when the value stays equal; `touch()` is the
retrigger spelling when there is no value to write (shared interior
state the signal's value points to). `set_untracked` writes the
committed cell silently — dependents keep a stale view until something
else notifies, so treat it as deliberate bookkeeping only.

`update` takes `&T` and **returns** the new value; it composes on the
staged value, which is what makes two increments in one turn net `+2`
(`tests.rs::update_composes_on_the_staged_value`). This is the shape
event handlers should use. There is no in-place `&mut T` form.

Leptos note: Leptos's `set` never compares — ported code relying on
same-value sets as retriggers must switch those sites to `set_always` or
`touch`.

#### The staged-read diagnostic (dev builds)

Staging means `set(v)` followed by `get()` in the same turn returns the
value from *before* the set. That is the one 0.5 → 1.0 break with no
compile error and no panic, so debug builds warn about it:

```
[WARN] idealyst[staged-read]: the read at src/counter.rs:42:21 returns the
COMMITTED value — a write staged earlier in this turn (signal created at
src/counter.rs:31:17; world 1, slot 0) has not been flushed yet. …
```

**What arms it.** Only a pending staged *value*: `set`, `set_always`,
`update`. `touch()` stages no value, and `set_untracked` writes the
committed cell in place, so neither can make a later read stale and
neither arms the diagnostic. A staged value EQUAL to the committed one
does not arm it either: the read already returns what the flush will
commit. That is what keeps a fresh `memo` quiet — its derivation runs
once at creation and stages the value it just computed on top of the
identical initial one, so an untracked read before the first flush
(a component body reading a memo passed as a prop) is correct. The armed
state clears at the flush that commits the write — there is no per-turn
bookkeeping, the condition *is* "the slot still holds a staged value that
differs from the committed one".

**What it reports.** `get`, `peek`, `with` and `with_untracked` all
return the committed value, so all four warn. `peek` is not exempt: it
declares "do not subscribe me", never "I know this is pre-commit", and
the staleness surprise is identical to `get`'s.

**What it stays quiet about.** A read that *subscribed* the running
effect. When the staged write commits, that effect re-runs with the
fresh value, so the stale read is transient and self-correcting — this
is how the kernel itself settles memo chains, and how a binding effect
created just after its signal was seeded behaves. What is left after
that exclusion is exactly the shape that cannot self-correct: event
handlers (which run outside any effect), component bodies (which run
untracked), `peek` / `with_untracked` anywhere, and cross-world reads
(which never subscribe by design).

`update` never warns, in any context. It composes on the staged value
and does not go through the read path at all — it is the fix, not a
symptom.

**Noise control.** One message per source location, for the process
lifetime. A raf loop that reads-after-staging every frame reports once,
not sixty times a second.

**Delivery.** Debug builds only, gated on `debug_assertions` with no
cargo feature and no opt-in — release builds compile the whole thing
away, including the per-signal creation-site field. Messages go through
the host's log channel (`console.warn` on web, the platform logger on
native, stderr under `cargo test`).

**Blind spot.** The location comes from `#[track_caller]`, which only
propagates through frames that also declare it. A thin wrapper of your
own around `get()`/`peek()` will be named as the read site unless you
add `#[cfg_attr(debug_assertions, track_caller)]` to it — worth doing
for any accessor authors call directly, since otherwise every call site
in the app collapses into one dedupe key. A wrapper that reads through
a boxed `dyn Fn` (`Reactive<T>::get`) cannot forward at all.

Pinned by `crates/runtime/world/src/tests.rs::staged_read_diagnostic`
(fourteen cases) and `staged_read_diagnostic_is_debug_build_only`.

`Copy` is the ergonomic centerpiece: `count` moves into every closure
that needs it without `.clone()` ceremony
(`tests.rs::handles_are_copy`).

### `ReadSignal` / `WriteSignal` — capability halves

`signal.split()` (or `.read_only()` / `.write_only()`) hands out
zero-cost views over the same slot whose TYPE permits only reading or
only writing — same tracking, same staleness checks, still `Copy`
(`tests.rs::capability_halves_share_the_signal`). Use them to encode
least privilege in signatures: a `ReadSignal<T>` prop proves the
component observes without mutating (every `Memo` exposes one), a
`WriteSignal<T>` lets a child report upward without subscribing itself.
The unified `Signal<T>` is the right type for genuinely two-way props.
Deliberately no `Deref` between them — deref would hand the other
capability back.

### `Reactive<T>`: a prop's handle

A data prop reaches a component as a `Reactive<T>`: a fixed value or a
closure that computes one. It is a `Copy` handle like `Signal`, for every
`T`, so a body moves one prop into several closures without `.clone()`
(`crates/runtime/vocabulary/tests/reactive_handle.rs`). The contents sit
in the world's arena as a `runtime_world::Stored`, and follow the signal
rules:

- The slot belongs to the scope current when the `Reactive` is made (the
  caller's component, branch or keyed row) and is freed with it. A read
  after that panics with `idealyst[stale-signal-handle]`.
- Making one with no world entered panics with
  `idealyst[created-outside-build]`. Tests build props inside
  `World::new().enter(…)`.
- Making one directly in an `effect` body gives it no owner but the world
  root, as it does for `signal()`: each re-run adds a slot that stays
  until the world drops. Make it in the component body, or use a
  `LiveValue` in the effect. Debug builds warn once per call site
  (`idealyst[reactive-in-effect]`), and `idealyst lint` reports the ones it
  can see (`reactive-in-effect`). `unscoped` says the world-long life is
  meant, so neither speaks up there.

A component's body runs once, so `if checked.get() { … }` outside `ui!`
fixes the answer for good. Two things follow a prop instead:

**Combinators** make a handle from handles. Each operand after the first
may be a plain value, a signal or another handle. The result is fixed when
every operand is, and otherwise follows them; it belongs to the scope it
is made in.

| On | Method | Gives |
|---|---|---|
| `Reactive<bool>` | `a.not()`, `a.and(b)`, `a.or(b)` | `Reactive<bool>` |
| `Reactive<bool>` | `a.select(x, y)`: `x` while true, else `y` | `Reactive<T>` |
| `Reactive<T>`, `T: PartialEq` | `a.eq(b)`, `a.ne(b)` | `Reactive<bool>` |
| `Reactive<Option<T>>` | `a.is_some()` | `Reactive<bool>` |
| `Reactive<String>`, `Reactive<Vec<T>>` | `a.is_empty()` | `Reactive<bool>` |

There is no `!a`, `a == b` or `a.is_none()`: write `a.not()`, `a.eq(b)`,
`a.is_some().not()`.

**`ui!` control flow** in a component takes a prop as it is and follows
it:

```rust
#[component]
fn TabList(
    #[prop(reactive)] tabs: Vec<TabItem>,
    active: String,
    title: Option<String>,
    size: ListSize,
) -> Element {
    ui! {
        view {
            if tabs.is_empty().not() { text { "Pick one" } }
            if let Some(title) = title { text { title } }
            match size { ListSize::Sm => { text { "compact" } } _ => {} }
            for tab in tabs, key = tab.id.clone() {
                TabButton(on = active.eq(tab.id.clone()), label = tab.label.clone())
            }
        }
    }
}
```

- `if let Some(x) = prop` builds its branch when the prop goes from
  `None` to `Some`, and drops it on the way back. A change of the value
  inside keeps the branch: `x` is a `Reactive<T>` that follows it. `x`
  belongs to the branch, so a copy kept outside panics as a stale handle
  once the prop is `None`.
- `match prop { … }` switches arms by value when no arm binds anything or
  has a guard.
- `match` and `if let` follow the names `#[component]` knows are handles:
  its wrapped props, parameters and `let`s typed `Reactive<…>`, a `let`
  bound to a handle, to a combinator on one or to `Reactive::Static(…)`,
  and the `x` of an `if let Some(x)` that follows. On any other name, one
  rebound with `let size = size.get()` included, they are plain Rust, so
  their arms borrow and move locals as usual. In a helper fn, or on a
  field, a bare `match` on a handle doesn't compile: write
  `match size.get() { … }` or `if let Some(x) = title.get()`, where `x` is
  the value and the branch is rebuilt when it changes. `if` and `for` take
  a handle anywhere.
- `for x in prop, key = …` follows the list, reusing rows by key. A `Vec`
  prop is a plain `Vec` unless it says `#[prop(reactive)]`.
- `x` in a `for` is the row's own value, so `.clone()` a field that is
  used twice.

(`crates/runtime/vocabulary/tests/reactive_combinators.rs`.)

`Reactive` has no `==`, because two handles compare unlike their values.
To branch on which kind a prop holds, match `prop.live()`, which copies
the contents out as a `LiveValue<T>`.

`LiveValue<T>` is the same choice as owned data: `Clone`, no world needed,
no scope. `rx!` builds one, and data structs hold them (`SelectOption`,
`Tab`, `MenuEntry`), because data is often built in a handler or kept in a
signal longer than one build. It converts into a `Reactive` with
`.into()`. There is no conversion the other way except `prop.live()`,
because a handle hidden in data would go stale with its scope.

### `Effect`

A unit of reactive work: a closure that re-runs when a signal it read on
its last run commits a change.

```rust
let _e = effect(move || {
    log::info!("count is {}", count.get());
});
```

`effect(f)` creates into the ambient world and runs the body once
immediately to collect dependencies. The returned handle is `Copy` and
**non-owning** — the effect's lifetime belongs to the enclosing
ownership scope (see [Ownership](#ownership-and-teardown)), not to the
binding. Authors normally write `effect!({ … })`, the macro form
re-exported at the `idealyst` root.

Four properties worth internalizing:

- **Dependencies re-collect every run.** Whatever the body actually read
  on a given run is its dependency set for the next one; a branch not
  taken this run does not subscribe
  (`tests.rs::dependencies_recollect_each_run`,
  `conditional_dep_switch_unsubscribes_the_dropped_signal`). Reads are
  reconciled by diff, so an effect whose reads are stable run-to-run
  touches no subscriber list on re-run
  (`stable_deps_rerun_keeps_delivering`).
- **Effects run during the flush, not inside `set()`**, and once per
  flush no matter how many dependencies changed
  (`an_effect_runs_once_per_flush_even_with_two_changed_deps`).
- **An effect body is its own tracking context.** An effect *created*
  inside `untrack(…)` still tracks its own reads — the body resets the
  untrack window (`effect_created_inside_untrack_still_tracks`).
- **Bodies may return a cleanup.** `()`, a `FnOnce()`, or
  `Option<FnOnce()>` (the sealed `IntoCleanup` trait). A returned
  cleanup runs before the next re-run and at teardown, identically to
  `on_cleanup` (`returned_closures_are_cleanups`,
  `optional_cleanups_only_register_when_some`).

### `Memo<T>`

`memo(move || …)` creates a derived signal: `T: PartialEq + Clone`,
computed once and shared by all consumers. A `Memo<T>` is `Copy` and
exposes the read surface; it is a `ReadSignal` half plus the recompute
effect (`crates/runtime/world/src/lib.rs`).

Memos are a distinct effect class — **Derivations** — and the flush
settles every dirty Derivation before running any user effect, which is
what makes the diamond glitch-free
(`tests.rs::diamond_effect_runs_once_with_consistent_pair`). Memos also
settle among themselves in order: each runs after the memos it reads and
sees their new values, so a memo reading both a signal and a memo of that
signal runs once and never sees one fresh and the other stale, and a
chain of any length settles in one flush. The order is creation order,
corrected when a memo reads one created after it. See
[automatic batching](automatic-batching.md). They are
equality-guarded: a recompute producing an equal value does not wake
consumers (`memo_equality_cut_stops_propagation`).

For a *single* consumer a plain closure (`move || src.get() * 2`) is
lighter and needs no machinery — every reactive prop already accepts one.
`memo` earns its slot when the derivation is shared, expensive, or
should cut propagation.

### `untrack` and `unscope`

`untrack(f)` runs `f` with dependency tracking suspended: reads inside
subscribe nothing, even within an effect. Suspension is global for the
code region rather than per-world, so it means the same thing in every
cross-world composition
(`tests.rs::untrack_suspends_tracking_globally_across_worlds`). It does
not extend into nested effect *bodies* (see above).

`unscope(f)` (kernel: `runtime_world::unscoped`) suspends the *ownership*
collector instead, so everything created inside is world-root-owned. Use
it for world-lifetime services whose first use lands inside some
subtree's build — a per-world theme-version signal collected into that
subtree's scope would be freed on the subtree's unmount, leaving its
`Copy` handles dangling (`tests.rs::unscoped_creations_survive_the_enclosing_collector`).

That covers `provide`d context entries too, which are collected like any
other creation (see [Context](#context--provide--inject)). A service that
publishes itself must wrap the `provide` as well as the signal —
`unscope(|| { let s = signal(0); provide(Ctx(s)); s })` — or the
world-root signal ends up announced through a scope-owned entry and stops
being *findable* on that subtree's unmount
(`tests.rs::unscoped_provide_is_world_lifetime`).

### Context — `provide` / `inject`

`provide(v)` stores `v` in the ambient world's context keyed by
`TypeId`; `inject::<T>()` returns the innermost live provision around the
reader in the tree. Newtype-wrap to disambiguate values of the same
underlying type.

**A provision is owned by the scope that made it**, exactly like a signal
created at the same point: when that `collect_owned` scope drops, the
entry is retracted and whatever it shadowed becomes visible again
(`tests.rs::regression_context_entry_is_retracted_when_its_scope_drops`,
`retracting_a_provision_re_exposes_the_one_it_shadowed`).

That ownership is load-bearing, not hygiene. Context values routinely
*contain* scope-owned `Copy` handles — a navigator publishing its
`active_route` — and a handle carries no liveness of its own. An unowned
entry outlives its own contents: the providing scope drops, its slots are
freed, and the next `inject` hands out handles onto freed slots whose
first read aborts with `stale-signal-handle`. Retraction makes that
unrepresentable. Two variants for when scope ownership isn't what you
want:

| Need | Form |
| --- | --- |
| World-lifetime service (theme ctx, i18n ctx, toast queue) | `unscope(\|\| provide(v))` |
| Visible only for a bounded region, with no ambient scope to use | wrap the `provide` in its own `collect_owned` and hold the `Owned` |

Prefer either to the `let prev = inject(); provide(x); …; provide(prev)`
save/restore idiom. Restoring by re-providing publishes a *fresh,
unowned* copy of `prev`, so a value whose own scope died in the meantime
gets reinstated as a live-looking entry full of freed handles — which is
how the navigator/portal crash reproduced.

**Context follows the tree.** A provision made while a tree builds is
visible to what is built inside its provider — the rest of the providing
body, the components it builds, the nodes they mount, the regions among
them when they rebuild later, and the effects created there — and to
nothing else: not a sibling built after the provider returns, not a part
of the tree built elsewhere. A dialog at the app root sees the root's
context, not that of whichever screen provided most recently
(`navigator_kept_screens.rs::regression_a_root_dialog_opened_after_navigating_back_is_not_hidden`).

The kernel cannot see the tree, so the code that walks it carries a
`ContextFrame`: `component_scope` builds a body inside the frame around it
and attaches the frame it ends in to its `Owned`; the scene's realize walk
re-enters that frame for the body's nodes, and walls each mount handler
off with `context_scope`; every `Dyn`/`Keyed` region captures the frame it
was created in and re-enters it on each rebuild; an effect runs inside the
frame it was created in.

A provision with no owner (`unscope(|| provide(v))`, `World::provide`) or
made outside any tree (app setup, a test) is world-wide: every `inject`
sees it below any tree provision of the type. Outside any tree — an event
handler, a timer — `inject` returns the newest live provision of the type.

Navigator contexts (`SwapNav`, `StackNav`, `LinkActivator`) are owned by
the navigator's mount scope and `ScreenNav` by its screen's, so each stays
injectable for exactly as long as the signals it carries — including from
regions that rebuild reactively after mount — and is retracted the moment
that navigator or screen unmounts.

### `Ref<H>` — the imperative handle slot

`Ref<H>` slots live in the shared substrate's legacy arena
(`crates/runtime/shared/src/reactive.rs`), not in the world kernel.
`.bind(r)` on a primitive builder installs a `ref_fill` closure that the
primitive's handler calls with the minted handle at mount
(`crates/runtime/vocabulary/src/glue.rs`, e.g. `GlueView::bind`;
`ref_fill` slots on the payloads in
`crates/runtime/vocabulary/src/prims/`), so `r.get()` / `r.with(|h| …)`
resolve after mount.

Two caveats that follow from the slot living outside the world:

- **A `Ref::new()` slot is not freed.** Its lifetime is bound to a
  legacy-arena `Scope`, and no such scope is ever active, so the slot
  leaks until the thread exits (`Ref::new`'s own docs
  state the rule). Refs are per-component, so this is a bounded leak, not
  a per-update one — but a `Ref` created inside a frequently-remounted
  subtree accumulates slots.
- **Anchoring is the detached sentinel only.** For
  `anchored_overlay(target = …)` the sanctioned surface is
  `AnchorTarget::from(Ref::default())` — the detached sentinel, whose
  `get()` is `None`, so the overlay falls back to unresolved positioning
  (`crates/runtime/vocabulary/src/glue.rs`, the `AnchorTarget`
  re-export comment).

## Ownership and teardown

**Dropping is the entire teardown story.** There is no dispose call.

`collect_owned(f)` runs `f` and gathers every signal and effect created
inside it (in any world) into an `Owned` handle; dropping the `Owned`
runs the collected effects' cleanups and frees the slots
(`tests.rs::dropping_owned_runs_cleanups_and_frees_slots`). Collectors
stack, so an inner `collect_owned`'s creations belong to the inner scope
only (`nested_collectors_own_their_scopes_independently`). Creations with
no active collector are world-root-owned and live until the world drops.

Three consumers of that mechanism:

1. **Component bodies.** `#[component]` wraps the body in
   `component_scope` = "collect everything created, run untracked"
   (`crates/runtime/scene/src/element.rs::component_scope`). The
   collected scope rides on the returned `Element::Owned` and is folded
   into the enclosing `Realized` at realize time, so it lives exactly as
   long as the subtree stays mounted
   (`tests.rs::component_scope_collects_effects_into_owned`,
   `component_bodies_run_untracked`).
2. **Structural holes.** Each reactive region (`if`, `match`, keyed
   `for`, navigator slot) owns its current subtree's scope; swapping the
   region drops it (`tests.rs::dyn_slot_swap_tears_down_previous_scope`,
   `keyed_scopes_reconcile_by_identity`).
3. **`watch(f)`** — a caller-owned subscription. It runs `f` now,
   re-runs it on change, and disposes the effect when the returned
   `Subscription` drops; `.leak()` pins it for the world's lifetime
   (`crates/runtime/vocabulary/src/glue.rs`). Its effect goes into a
   *private* scope, never the caller's, so `watch` is the right tool
   when the lifetime must be explicit.

A freed effect is gone at once, even in the middle of a flush. Freeing
it runs its cleanups and also drops its body closure, which releases
everything the closure captured. For a structural driver that is its
current subtree's `Owned`, so the nested effects are freed in the same
step. None of them runs again, including ones already queued in the
flush that freed them. Before this, the flush kept its own reference to
every queued effect, so a freed driver's closure lived until the flush
ended. Its subtree's effects still looked live, ran, and read signals
the parent scope had already freed: the `stale-signal-handle` crash of a
control that re-keys the `if` / `match` region containing it
(`tests.rs::regression_freed_effect_queued_in_same_flush_never_runs`,
`regression_freed_effect_closure_drops_at_free_time_not_end_of_flush`).
An effect whose own run drops the scope that owns it keeps its body until
that run returns, then releases it and never runs again
(`effect_that_frees_itself_mid_run_drops_its_body_after_the_run`).

### Component bodies run once, untracked

A component body runs exactly once. A bare `sig.get()` in a body is a
build-time snapshot that can never subscribe anything, even accidentally
— the same authoring rule the 0.3 snapshot-trap warning taught
(`migration-0.2-to-0.3.md`), now structural. Reactive reads belong in
`ui!` slots, `rx!`, `move ||` closures, memos, and effects.

### `on_cleanup` requires a running effect

`on_cleanup(f)` registers a cleanup on the innermost **running effect**
and panics anywhere else, including a component body. The message starts
`"on_cleanup called outside an effect"` and points at `on_scope_drop`
(`crates/runtime/world/src/lib.rs::on_cleanup`,
`tests.rs::on_cleanup_outside_an_effect_panic_points_at_on_scope_drop`). Cleanups run before
that effect's next re-run, or when its owning scope drops, in
registration order (`tests.rs::on_cleanup_runs_before_rerun_and_on_drop`,
`cleanups_run_in_registration_order`). Two shapes:

```rust
// Register inside an effect…
effect!({
    on_cleanup(move || timer.cancel());
});

// …or return the cleanup from the effect body.
effect!({
    let t = start_timer();
    move || t.cancel()
});
```

The effect-owned shape closes a bug class: the cleanup cancels its
timers when the component unmounts, so a detached callback cannot
outlive a remounted world.

## Handlers run outside the world

A component's body runs once, while it builds. Its event handlers
(`on_click`, `on_change`, …) run later, called by the platform whenever
the user acts, with no component building and no world entered (the
world is entered during builds and flushes only). Because signal handles
are `Copy` and route to their own world, the everyday surface works in a
plain handler: `get`, `peek`, `with`, `set`, `set_always`, `touch`,
`update` on any signal captured at build time.

**Creating** reactive state is different. `signal()`, `memo()`,
`effect()` and `provide`/`inject` need the build: it is what owns the
state, and frees it when the component goes. In a plain handler there is
no owner, so they panic with `idealyst[created-outside-build]`, which
names the call and the fix.

### What `handle` does

Make handlers with `handle(…)`:

```rust
#[component]
fn NewColumn() -> Element {
    let options = signal(Vec::<OptionDraft>::new());
    let add: Handler = handle(move || {
        // Allowed: this signal belongs to NewColumn from now on.
        let label = signal(String::new());
        options.update(|l| { let mut l = l.clone(); l.push(OptionDraft { label }); l });
    });
    ui! { Button(label = "Add option", on_click = add) }
}
```

`handle` is called in the build, and it remembers the component: its
world and its ownership scope. When the handler runs, it enters that
world, and what it creates is added to the component's scope, freed when
the component unmounts. A list that keeps one signal per item, which
updates only the row that reads it when edited, is the case this exists
for. Concretely (`crates/runtime/vocabulary/src/handle.rs`):

- **Ownership:** what a handler creates lives as long as the component
  that called `handle`, not as long as the item it was made for. Removing
  an option does not free its signal until the component goes. A handler
  made inside a row component makes the row the owner, so the row's
  state goes with the row.
- **A handler kept longer than its component** (stored somewhere that
  outlives it) still runs, but no one owns what it creates then, so that
  is freed straight away. The handler holds its component's list only
  weakly. A signal it creates and puts somewhere long-lived (an app-wide
  store) is therefore already freed, and whatever reads it later panics
  with `idealyst[stale-signal-handle]`, far from the handler. Make such a
  handler where its state should live, or give the state an explicit
  owner (`unscope`).
- **Cost:** about 25 ns per handler to make on web (12 ns native), shared
  per component, and about 50 ns (12 ns native) per call to enter the
  world. Measured against `Rc::new` under both shipped profiles.
- **What it returns** is the [`Handler`](#handler-props) for the
  closure's signature, `Handler` for `move || …`, `Handler<dyn Fn(A)>`
  for one argument, up to three. An argument the body only calls methods
  on needs its type written (`move |v: String| n.set(v.len())`): the
  prop's type does not reach the closure through `handle`. Handlers taking
  a reference (`&KeyEvent`) are made with `Rc::new`.

Use `handle` for every handler, not only the ones that create state:
it is one rule, and it costs a few nanoseconds when nothing is created.
Effects are the exception to "create anything": an `effect()` or
`watch` in a handler would start another reaction each time the event
fires, running until the component unmounts, so create those in the
component body. And call `inject` in the body and move the value in, never
in a handler. Inside `handle` it does not panic as it does in a plain
handler, but its answer is unreliable: a handler runs outside the tree, so
`inject` returns whichever live component provided that type most
recently, which need not be this one.

A `Reactive` is one of the things a plain handler can't make:
`Reactive::derive(…)`, `Reactive::from(…)` and `let x: Reactive<…> =
v.into()` take a slot the world holds, and panic there as `signal()`
does. Use `rx!(…)` or a `LiveValue`, which take none, or the plain value.
A library fn that text or data may be asked of anywhere (an i18n message)
returns a `LiveValue` for that reason.

A timer or a task (`after_ms`, `raf_loop`, `spawn_then`,
`spawn_detached`, …) runs outside every build too, also when it was started
inside a `handle`, whose world is left by the time the callback runs.

The `create-in-handler` lint (an error by default) flags creation, a
`Reactive` included, in a timer, a task or a handler that isn't made with
`handle`, through same-file fns and methods too (`draft.pick()` →
`OptionDraft::new()` → `signal()`), and effects or context inside one that
is. State made inside `unscope(…)` or
`world_local(…)` is app-lifetime on purpose and is not flagged.

Free fns that resolve ambient per-world state (the theme-install family,
`install_tokens(…)` & co.) need the build too: capture the ctx at build
time and call its methods, which are handler-safe
(`crates/runtime/vocabulary/src/theme.rs`).

### Converting existing handlers

Replacing `Rc::new(move || …)` with `handle(move || …)` keeps a handler's
behaviour as long as it only reads and sets signals: writes stage and
flush exactly as before, a panic still propagates (anything it created is
freed first), and it costs about 50 ns more per call on web. What changes
is that the handler now runs with its component's world entered, so check
each one for:

- **`inject` or `provide`.** A plain handler panicked on them; in `handle`
  `inject` returns a value that may belong to another component (see
  above). Move it to the body. The `create-in-handler` lint flags both.
- **`effect()` / `watch` / `resource`.** These panicked too; in `handle`
  each event starts another reaction that runs until the component
  unmounts. Create them in the body. Flagged by the lint.
- **A handler stored beyond its component** (passed to an app-wide store,
  a global callback list): see "A handler kept longer than its component"
  above. The lint cannot see this one.
- **Code that branches on `runtime_world::is_entered()`**, such as the
  theme-install free fns' fallback to a context captured at build time,
  takes its "entered" path in a `handle` handler. It is the component's
  own world, so the outcome is the same; the path is different.

Some conversions do not compile, which is the point at which to decide:

- A handler taking a reference (`Handler<dyn Fn(&KeyEvent) -> KeyOutcome>`)
  stays `Rc::new`.
- An argument the body only calls methods on needs its type written
  (`move |v: String| …`).
- An existing `Handler` / `Rc<dyn Fn()>` value is not a closure, so
  `handle(existing)` does not compile. `handle(move || existing())` does,
  and its owner is the component where that line runs, which is not
  necessarily the one that made `existing`.

Where `handle` is called decides the owner: a component body (that
component), a row (the row), the app root or a `static` (the world, for
the app's lifetime).

### Handler props

A component takes a handler as a `Handler` prop: `Handler` for one with
no arguments, `Handler<dyn Fn(String)>` with one, any signature
(`Handler<dyn Fn(&KeyEvent) -> KeyOutcome>`). An optional one is
`Option<Handler…>`, attached only when present. `Handler` is an alias of
`Rc<dyn Fn(…)>`, so `Rc::new(closure)` still makes one and existing props
written as `Rc<dyn Fn()>` accept a `handle(…)`. The props macros leave
`Handler` props unwrapped, like any other handler.

A closure written inline for a handler prop in `ui!`
(`Tabs(on_change = move |key| active.set(key.to_uppercase()))`) is made
with `handle` for you, and takes its argument types from the prop, so
unlike a `handle(…)` call it needs none written. It covers zero to three
owned arguments and `Option<Handler…>` props (it becomes `Some(…)`). A
handler taking a reference is still made with `Rc::new`.

`runtime_world::is_entered()` is the probe code that must serve both
callers forks on; `runtime_world::in_effect()` is the equivalent probe
for `on_cleanup` legality (`tests.rs::is_entered_tracks_ambient_world`,
`in_effect_tracks_effect_bodies_only`). For a foreign entry point (JS
interop, a native callback you own) that must create state, web exposes
`backend_web::newcore::with_world_entered(f)`.

### After the world is gone

Per-world lifetime is strict. **Writes** to a dropped world are silent
no-ops (`tests.rs::writes_to_a_dead_world_are_noops`) — an async task
completing after unmount is harmless — while **reads** panic
(`reads_from_a_dead_world_panic`), surfacing the handle leak instead of
returning garbage. Writes through a *stale handle* in a live world still
panic: that is a use-after-unmount logic error worth seeing
(`stale_signal_write_panics`).

## Reactivity at the framework's seams

The framework uses reactivity at four layers, and in each the
dependencies are whatever the closure read — nothing is declared:

1. **Primitive props.** A prop carrying a closure or signal
   (`IntoValue<T>` → `Value::Dyn`) gets a binding effect that calls the
   matching capability method on change: `TextOps::update_text`,
   `ImageOps::update_image_src`, `ToggleOps::update_toggle_value`, and
   so on. The native widget exists once and is mutated in place; there is
   no diff pass (`tests.rs::dyn_values_bind_reactively_until_dropped`,
   `const_values_bind_once_with_no_effect` — a constant prop creates no
   effect at all).
2. **Reactive control flow.** `when(cond, …)` lowers to the scene's
   *guarded* hole keyed on the predicate's boolean, and `switch` /
   reactive `match` keys on the scrutinee **value** with `PartialEq`
   dedup: a dependency re-fire producing an equal key keeps the mounted
   arm instead of rebuilding it
   (`crates/runtime/vocabulary/src/glue.rs::when`/`switch`). Consequence:
   `touch()` on a signal used as a match scrutinee is inert — to force a
   rebuild, change the value (e.g. fold a generation counter into the
   scrutinee tuple). Keyed `for` reconciles rows by `Key` identity, and
   duplicate keys panic (`tests.rs::keyed_scopes_reconcile_by_identity`,
   `duplicate_keys_panic`). A row whose key changes is a remove plus a
   fresh mount at that row's own position. Regions that share a parent
   (several `for` lists, `if`s, a static `for` in between) work out where
   they start each time they splice, from the current size of every
   region before them, so one list growing or emptying never displaces
   the next (`runtime-scene` `tests.rs::regression_keyed_*`,
   `ui-lowering-parity/tests/keyed_position.rs`).
3. **Style resolution.** Each styled node has a binding effect that
   resolves its `StyleApplication` against the active theme and applies
   the resulting `StyleRules` through `StyleOps`. The theme is itself
   per-world reactive state, so signals read inside variant/override
   closures subscribe naturally. See [`styling.md`](./styling.md).
4. **Navigation.** `on_select`, `pop`, and `NavHandle` dispatch stage a
   command into a queue; a driver effect commits it on the flush, so one
   navigation is one logical update
   (`crates/runtime/vocabulary/src/handlers/navigator.rs`).

## `schedule_microtask` and deferred teardown

`idealyst::scheduling::schedule_microtask` is the single-shot
microtask helper (`crates/runtime/shared/src/scheduling.rs`, re-exported
through glue). The web build uses
`js_sys::Promise::resolve().then(...)`; native builds install a
trampoline equivalent. The flush drivers ride it — `schedule_flush()` is
one deduped microtask — and backends use it when *synchronous* teardown
would create lifecycle hazards:

- **`release_virtualizer`** (web): a two-phase release sets a JS
  `_released` flag synchronously, then defers the heavy release (which
  calls back into Rust to drop per-row scopes) so the outer cleanup's
  borrow on the backend `RefCell` is released before re-entry.
- **Navigator mount** on backends whose platform call would re-enter the
  backend borrow.

The general rule: **if your cleanup invokes platform code that may
synchronously call back into Rust, defer the cleanup to a microtask.**

## Profiling reactive updates

The `debug-stats` feature (`runtime_core::debug`, implemented in
`crates/runtime/shared/src/debug.rs`) carries two instrument families,
and they do not currently have equal coverage on this core:

- **Phase counters** — `PhaseTimer::start("phase_name")` spans, drained
  with `debug::take_phase_counters()`. These are live: the backends'
  apply paths and the new flush driver record into them (e.g.
  `"nc_flush_total"` in `crates/backend/web/src/newcore.rs`). Per-phase
  conventions are in the [profiling skill](../.claude/skills/profiling/SKILL.md).
- **The reactive transaction stream** — `debug::take_events()`,
  `txn_report()`, `slow_signals()`, `format_reactive_profile()`. The
  events these fold (`record_txn_enter`, `record_effect_run`,
  `record_commit`, `record_signal_created`) are emitted from
  `crates/runtime/shared/src/reactive.rs` — the legacy arena — and
  **`runtime-world` emits none of them**. The transaction report is
  therefore empty of signal/effect data; the surviving
  contributions are `#[component]` enter/exit spans (emitted by
  `crates/runtime/macros-expand/src/lib.rs`) and the style-cache counters.
  Attribute a slow turn with phase counters until the kernel is
  instrumented.

On web, `backend_web::install_time_source()` must run at startup or every
timing reads `0` (the wasm32 monotonic-clock fallback). Turn
`debug-stats` **off** before quoting benchmark numbers — the spans
inflate per-op cost.

## Pitfalls

- **Reading back a signal you just wrote.** `set(v)` then `get()` in the
  same handler returns the *previous* value. Use `update(|cur| …)` for
  read-modify-write, or keep the intended value in a local. Debug builds
  warn about this one — see
  [The staged-read diagnostic](#the-staged-read-diagnostic-dev-builds).
- **Creating state in a handler panics.** Create at build time, capture
  the handle. `signal()`/`effect()`/`memo()`/`provide()`/`inject()` all
  need `World::enter`.
- **`on_cleanup` in a component body panics.** Put it inside an effect,
  or return the cleanup from the effect body.
- **Reading a stale handle panics.** Look for a handle that outlived its
  owning scope — typically a closure handed to a platform API that fired
  after the scope dropped. Fix by registering a cleanup that detaches the
  listener. When the handle arrived from `inject`, the reader legitimately
  has no lifetime relationship with the provider; `handle.is_alive()` is a
  non-panicking, non-subscribing probe to gate the read on. Treat it as a
  guard for that case, not a substitute for real ownership.
- **`touch()` on a `match` scrutinee does nothing.** The reactive
  `match` dedupes equal scrutinees; change the value instead.
- **Re-entrant `RefCell::borrow_mut`.** Common with backends holding
  state behind `Rc<RefCell<B>>` whose platform callbacks re-enter the
  framework. Restructure, or defer to a microtask so the outer borrow
  releases first.
- **`get()` clones.** `Signal<T>::get` requires `T: Clone` and clones out
  of the cell. Use `with(|v| …)` for a borrowed read.
