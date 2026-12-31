---
name: idealyst-reactivity
description: The deeper reactivity surface in THIS repo — memo/rx!, untrack, staged writes + flush, reducer/resource, provide/inject context, when/switch/fragment, watch/Subscription, on_cleanup, and the sharp edges (stale-handle write panic, Ref::with borrow abort, no set-in-memo, dispose-on-hide). Use when the plain signal()/effect! pair isn't enough, when debugging "my signal stopped updating" / "RefCell already borrowed" / a frozen wasm tab, or when reaching for derived state, context, or reactive control flow. Complements the idealyst-components skill.
---

# Reactivity in depth

See the [reactivity guide](../../../crates/mcp/catalog/guides/reactivity.md) for everyday usage and
[idealyst-components](../idealyst-components/SKILL.md) for prop and rendering conventions. **This** skill is the layer beneath: derived state,
tracking control, reactive control flow, and the edges you hit only sometimes.

Authoritative long-form reference (kept in sync, also served by the MCP):
[`crates/mcp/catalog/guides/reactivity-in-depth.md`](../../../crates/mcp/catalog/guides/reactivity-in-depth.md).
Ground truth is the source below — read it before guessing at semantics.

## Ground-truth source files

Everything is re-exported under `runtime_core::…`, but `runtime-core` is now a
thin root over `runtime_vocabulary::glue` — the implementations live here:

| Surface | File |
| --- | --- |
| The kernel: `signal()`, `effect`, `memo`, `untrack`, `on_cleanup`, `provide`/`inject`, `Signal` methods, staged writes + `World::flush` | `crates/runtime/world/src/lib.rs` |
| `memo_with`, `reducer`, `watch`/`Subscription`, `when`/`switch` constructors, the whole author surface | `crates/runtime/vocabulary/src/glue.rs` |
| `resource(...)` / `mutation(...)` async state | `crates/runtime/vocabulary/src/async_reactive.rs` |
| `Concurrency` (mutation / async_reducer trigger policies) | `crates/runtime/vocabulary/src/async_runs.rs` |
| `spawn_then` / `spawn_scoped` | `crates/runtime/vocabulary/src/scoped_spawn.rs` |
| `fragment(children)` | `crates/runtime/scene/src/element.rs` |
| `derived(...)` style-variant source (NOT the reactive one) | `crates/runtime/shared/src/style.rs` |
| `Ref` generational-slot semantics + the `with` borrow rule (a shared-substrate arena, deliberately outside the world kernel) | `crates/runtime/shared/src/reactive.rs` |
| `rx!`, `effect!`, `node_ref!` macros (the `signal!` and `memo!` macros were REMOVED — plain fns now) | `crates/runtime/core/src/lib.rs` (re-export), bodies in `runtime-vocabulary` / `runtime-shared` |

## Reach-for table

| You need… | Use | Notes |
| --- | --- | --- |
| Derived value read in many places / expensive | `memo(move \|\| expr)` → `Memo<T>` (use `.read_only()` for `ReadSignal<T>`) | change-gated (`PartialEq`); `memo_with(eq,f)` picks the comparison (the type still needs `PartialEq`; wrap one that has none in `ByIdentity`). Body must be pure: **no `.set()` inside**. Nothing catches one, unless it makes the memo feed itself. Output is read-only by type. |
| Prove a prop/handle only reads (or only writes) | `.read_only()` / `.write_only()` / `.split()` | zero-cost newtypes over the same slot; `ReadSignal` props for observe-only, `WriteSignal` for report-up. Unified `Signal` stays right for two-way (`CheckboxProps.value`). |
| Inline live prop value from a computed expr | `rx!(expr)` | = `LiveValue::derive(move \|\| expr)`: owned, converts into a `Reactive` prop or a `LiveValue` data field, works outside a build. `let x: Reactive<T> = rx!(…)` needs `.into()`. Bare `Signal` prop is already live. |
| Read a signal without subscribing | `untrack(\|\| s.get())` | |
| Coalesce several writes into one fan-out | nothing — it's automatic | Writes **stage** and commit in one `World::flush` at the end of the turn. There is no `batch(…)` on the author surface. |
| Action-dispatched state | `reducer(init, \|&s,a\| next)` → `(Signal, dispatch)` | folds on the staged value (dispatches compose); always notifies; never subscribes the caller. |
| Async data keyed on signals | `resource(deps, \|v, _\| fetch(v))` → `Resource<T,E>` | `Loading/Error/Success/Idle`. Dep change, `refetch()` and unmount DROP the in-flight fetch (its request aborts): a fetcher may stop at any `.await`, so no writes in it. Not an `effect!` + `spawn_then` load (lint `load-in-effect`). |
| A user action (save, submit, filter, load more) | `mutation(handler).concurrency(Concurrency::…)` | `All` (default, never drops), `Latest` (newer trigger / unmount drops the run), `IgnoreWhileBusy` (extra triggers ignored), `Queue` (one at a time, in order). `.named(id)` for robot waits; `try_trigger` / `try_run`. |
| A loop / stream / long poll that stops with its screen | `spawn_scoped(fut)` → `ScopedTask` | dropped at scope teardown (and at the re-run of the effect that spawned it); may write signals after `.await`. Never for saves. |
| Pass a value down the scope tree | `provide(v)` / `inject::<T>()` (an `Option`) | keyed by TYPE — newtype to disambiguate; panics outside a scope. Follows the tree: visible to what the provider builds, not to siblings built after it. The entry is **owned by the providing scope** (retracted on its drop), like a signal. World-lifetime service ⇒ `unscope(\|\| provide(v))`; bounded region ⇒ wrap the `provide` in its own `collect_owned`. |
| Two-way reactive subtree | `if cond.get() { … } else { … }` inside `ui!` | lowers to `when`; dispose-on-hide. Don't hand-call `when` (lint `prefer-ui-control-flow`). |
| Multi-way reactive subtree | `match key.get() { … }` inside `ui!` | lowers to `switch`; key is `PartialEq`. Hand-call `switch` only for the two cases in `idea-ui/src/components/mod.rs`, with a `-- reason` suppression. |
| Several siblings from one `#[component]` | `fragment(children)` | layout-transparent, built once, not reconciled. |
| Reactivity OUTSIDE the tree | `watch(f)` → `Subscription` | `#[must_use]`; store it or `.leak()`. |
| Teardown | `on_cleanup(f)` | effect: before re-run + on disposal; scope: on drop. |

## Model: dispose-on-hide

`when` and `switch` rebuild the active branch when it changes and
**drop** the hidden branch's effects and subscriptions. State in a branch that
goes away is **lost** — hoist state that must survive a toggle into the parent
scope. Keyed lists retain rows across reordering on hosts with splice support.
The anchored fallback rebuilds rows and loses their state.

## Sharp edges (recognize these in the wild)

- **"My signal stopped updating"** → usually a raw `Effect::new` where the
  scope-owned `effect!` was needed, or a stale handle. (Signal creation is the
  plain `signal(value)` fn; scope anchoring happens inside the constructor, so
  `Signal::new` is merely redundant, not broken.) `idealyst lint`
  (`prefer-signal-fn`/`prefer-effect-macro`) flags both spellings.
- **`set` is equality-guarded** — `.set(v)` (`T: PartialEq`) skips the fan-out
  when the value is unchanged. A same-value write used as a retrigger must be
  explicit: `touch()` (notify, no write), `set_always(v)` (write + always
  notify), `set_untracked(v)`
  (write, never notify). `update(|&cur| next)` is guarded the same way and
  composes on the staged value. Diverges from Leptos.
- **Writes are staged; reads see the committed value** — `s.set(v)` then
  `s.get()` in the same handler still returns the old value. The world commits
  and fans out once, at the flush that closes the turn. `update` is the
  exception: its closure sees the staged value. Debug builds warn on the
  stale read (`idealyst[staged-read]`, naming the read site, the signal's
  creation site and the `update` fix; once per call site, never a panic).
  Reads that subscribe the running effect are exempt — they re-run when the
  write commits — so what it reports is handlers, component bodies, `peek` /
  `with_untracked` and cross-world reads.
- **A write after the world dropped is a no-op; a stale handle in a LIVE world
  panics** — an async callback completing after unmount of its world is
  harmless, but writing through a recycled slot's handle while the world is
  alive is a use-after-unmount error and says so.
- **A `Reactive<T>` prop is a scope-owned handle** — `Copy`, like a
  `Signal`; its value (or closure) lives in the arena slot of the scope
  that made it. Reading it after that scope dropped panics with
  `idealyst[stale-signal-handle]`; making one outside a world panics like
  `signal()`. Branch with `r.live()` (`LiveValue::Static` / `Dynamic`),
  not by matching the handle. Derive with the combinators (`a.not()`,
  `a.and(b)`, `a.eq(b)`, `opt.is_some()`, `on.select(x, y)`), and pass a
  prop as it is to `ui!`'s `if`, `if let Some(x)`, `match` and `for`: they
  follow it ([docs](../../../docs/reactivity.md)). Data built outside a build or kept past it
  (`SelectOption`, `Tab`, `MenuEntry`, `Action` fields) holds the owned
  `LiveValue<T>` instead; a prop handle stored in a longer-lived signal
  goes stale with its scope. Made in an effect's re-run it has no owner but
  the world, and each run adds one: debug builds warn once per call site
  (`idealyst[reactive-in-effect]`), and the lint of that name flags what it
  can see. Storage: `runtime_world::Stored<T>` (per-type slab, `native.rs`).
- **"RefCell already borrowed" abort** → you called `.set()` inside a
  `Ref::with` / `handle.with` closure, which holds the arena borrow. Read the
  value out, close the `with`, then `set`. The `is_reactive_busy` guard does NOT
  catch this.
- **A `memo` that panics after 100 runs** → its body writes a signal it also
  reads. A write to any other signal goes unnoticed, so keep the body pure.
- **A mutual write-loop panics (flush round limit 100), not hangs** — look for
  A→B→A. Re-entering `flush` on the same world from inside its own effect also
  panics; writes staged during a flush land in that flush's next round.
- **Frozen wasm tab** → a future self-rewaking (`wake_by_ref` + `Pending`) spins
  the single-thread event loop. Park the task; wake from the event.
- **`text_fmt!` and `bind!` were REMOVED in 0.3** — reactive text is an
  f-string literal: `text { "count: {count}" }` — a signal slot is live by
  TYPE (a `Display` value bakes in), no closure/`.get()`/sentinel needed, and
  signal slots get the web JS-binding fast path automatically. A hole is a
  binding or one field of it (`"Tab {tab.label}"`); deeper paths, indexing,
  calls, positional or Debug formatting → `text { move || format!(…) }`; live prop values → `rx!`.
  The `prefer-text-fstring` lint flags leftovers.
- **`.get()` outside a reactive context** is a one-shot read that subscribes
  nothing. Commonest form is the **hoisted-snapshot trap**: `let ok =
  x.get()…;` at component-body level then `if ok { … }` in `ui!` — `ok` is a
  frozen `bool`, the branch is static, silently. Keep derivations behind
  `move ||` (`memo(move || …)`) or inline the read into the condition — under
  the 0.4.0 inverted gate any `if`/`match` condition that might read a signal (a
  `.get()` or any call anywhere) lowers to `when`/`switch`; only a provably
  signal-free condition stays static. "A `let` freezes, a closure — or a call
  in the condition — flows." GUARDED: the `snapshot-condition` lint flags it
  (ambient in `idealyst dev`; nothing warns at runtime — the kernel runs a
  component body untracked by construction). `.peek()` declares an
  intentional snapshot on a signal (the lint and the `ui!` inverted gate
  both accept it by name); on a `Reactive<T>` prop the spelling is
  `.get_untracked()`, and that name does NOT exist on a signal — the
  component-hygiene guide used to say `.get_untracked()` unqualified,
  which does not compile against a `Signal`.

## Keep docs aligned ([AGENTS.md](../../../AGENTS.md) §2)

If you change reactive semantics, update
`crates/mcp/catalog/guides/reactivity-in-depth.md` (and `reactivity.md` for the
surface) in the same change, and add/extend tests in
`crates/runtime/world/src/tests.rs` (kernel semantics) or
`crates/runtime/vocabulary/tests/glue_reactive_surface.rs` /
`async_reactive.rs` (author surface) ([AGENTS.md](../../../AGENTS.md) §1, §8).
