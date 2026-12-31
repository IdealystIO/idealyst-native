+++
title = "Reactivity In Depth"
order = 32
tags = ["core", "reactivity", "advanced", "patterns"]
+++

# Reactivity In Depth

[[reactivity]] covers the everyday surface — `signal`, `effect!`, `watch`.
This guide is the layer beneath it: the derived-state primitives, the tracking
controls, the reactive control-flow builders, and the sharp edges you only hit
sometimes but need to recognize when you do. The kernel is
`crates/runtime/world/src/lib.rs` (`signal`, `effect`, `memo`, `untrack`,
`on_cleanup`, `provide`/`inject`) and the author surface that wraps it is
`crates/runtime/vocabulary/src/glue.rs` (`memo_with`, `reducer`, `watch`,
`when`/`switch`) plus `async_reactive.rs` (`resource`, `mutation`), `async_runs.rs`
(`Concurrency`) and `scoped_spawn.rs` (`spawn_then`, `spawn_scoped`); everything
is re-exported under `idealyst::…`. Reach for these when the plain
signal/effect pair isn't enough.

## Derived state

### `memo` — cached, change-gated derivation

`memo(move || expr)` returns a `ReadSignal<T>` that recomputes when the signals
the closure reads change, and **notifies subscribers only when the new value
differs** (`T: PartialEq`). Use it for derived state read in several places or
expensive to compute — the work runs once per dependency change, not once per
read. (A `memo!` macro used to exist; it was removed — write the `move ||`
yourself.)

```rust
let count = signal(0);
let doubled = memo(move || count.get() * 2);   // ReadSignal<i32>, cached until count changes
```

The return is the **read half only** — a memo is a pure derivation, so its
output cannot be `.set()` (the old writable return invited values that were
silently clobbered on the next dependency change).

### `split` / `read_only` / `write_only` — capability halves

Any `Signal<T>` can hand out capability-restricted views over the same slot:

```rust
let (count, set_count) = signal(0).split();   // (ReadSignal<i32>, WriteSignal<i32>)
let view_of = my_state.read_only();           // observe-only handle
let report  = my_state.write_only();          // write-only handle (reads impossible)
```

Semantics are unchanged — same tracking, same generational stale-write no-op,
still `Copy`; only the TYPE narrows. Use `ReadSignal<T>` for props a component
observes without mutating (the signature then *proves* it), `WriteSignal<T>`
for children that report values upward without subscribing themselves. The
unified `Signal<T>` stays the right type for genuinely two-way props
(`TextInput.value` and friends).

- For a "close enough" comparison (float tolerance, trait-object contents),
  call `memo_with(eq, f)` directly. It does not lift the `PartialEq` bound —
  world signal storage is `PartialEq`-bounded end to end — so a type with no
  equality at all needs the impl on the type, or `idealyst::ByIdentity<T>`
  when it is not yours to change.
- A memo's body must be a **pure derivation** — calling `.set()`/`.update()`
  inside it panics loudly (a `MemoComputeGuard` catches the side effect).
- For a cheap one-off derivation, a plain closure or `rx!` is lighter than a
  memo — don't cache what's trivial to recompute.

### `rx!` — an inline reactive prop value

`rx!(expr)` wraps a computed expression as a live value: it expands to
`LiveValue::derive(move || expr)`, an owned closure that converts into any
`Reactive<T>` prop and into any `LiveValue<T>` data field. Because it makes no
arena slot, `rx!` also works outside a build (a fetch continuation, a handler).
A `LiveValue<String>` fills an optional-text prop (`Reactive<Option<String>>`)
as it is, so `error = rx!(message.get())` needs no `Some`.
A `let x: Reactive<T> = rx!(…)` or a fn returning `Reactive<T>` adds `.into()`.
It's the reactive-prop analog of an f-string text slot:
reach for it when a component's `Reactive<T>` prop should track a *computed*
expression rather than a bare signal (a bare `Signal` is already live — its
`From<Signal<T>> for Reactive<T>` impl produces a dynamic one, no `rx!` needed).

A `Reactive<T>` is a `Copy` handle into the world's arena, the way a `Signal`
is: its slot holds the value or the closure ([`LiveValue`]) and belongs to
the scope current when it was made, which frees it. Reads clone the value out
(or run the closure) and subscribe only through the signals the closure reads.
A read after the owning scope dropped panics with
`idealyst[stale-signal-handle]`; making one outside any world panics with
`idealyst[created-outside-build]`, as `signal()` does: in an event handler not
made with `handle(…)`, a timer or a task, keep an `rx!(…)` or the plain value
(the `create-in-handler` lint flags the others). Branch on
`r.live()` (`LiveValue::Static(v)` / `LiveValue::Dynamic(f)`), never on
the handle; there is no `==` on a `Reactive`.

**Expressions over props are combinators.** `a.not()`, `a.and(b)`, `a.or(b)`,
`a.eq(b)`, `a.ne(b)`, `a.is_some()`, `a.is_empty()` and `on.select(x, y)` on a
`Reactive` give a `Reactive` that follows its operands (each may be a plain
value, a signal or another handle). In a component's `ui!`, `if`,
`if let Some(x) = title`, `match size { … }` and `for tab in tabs` (a
`#[prop(reactive)]` list) take a prop as it is and follow it:

```rust
ui! {
    if tabs.is_empty().not() { text { "Pick one" } }
    if let Some(title) = title { text { title } }   // `title` is a Reactive<String>
    TabButton(on = active.eq("home"), size = compact.select(TabSize::Sm, TabSize::Md))
}
```

`match` and `if let` do this for the names `#[component]` knows are handles:
props, and `let`s typed `Reactive<…>` or bound to a handle or a combinator. On
any other name they are plain Rust. In a helper fn, or on a field
(`props.size`), write `match size.get() { … }`; a bare `match` on a handle
there is a type error.

Data that is built outside a build or kept past it (a `SelectOption` in a
`Signal<Vec<…>>`, rows built when a fetch lands) holds `LiveValue<T>`, the
owned form: `Clone`, no world needed, alive as long as what holds it. Its
closure still keeps what it captured: a closure over a signal or a
`Reactive` made in some build dies with that build, like any signal read.

```rust
Typography(content = rx!(format!("clicked {}×", count.get())))
```

### `derived(...)` — the style-sink cousin (don't confuse them)

`derived(f)` (from `style.rs`) produces a `Derive<F>` **variant source** for a
stylesheet sink — this is the one you saw in `divider.rs`/`stack.rs` routing a
reactive style axis. It is a different type from the reactive-condition
`Derived<T>` that `when`/`switch` consume. Rule of thumb: `derived(...)` at a
`sheet.axis(...)` call site = style variant; `rx!`/`memo(...)` = reactive value.

## Tracking control

### `untrack` — read without subscribing

`untrack(|| signal.get())` reads current values **without** subscribing the
enclosing effect to them. Use it when an effect needs a value but shouldn't
re-run when that value changes — e.g. reading "current" state inside a
dispatcher that's meant to *cause* changes, not react to them.

### Coalescing — automatic, and there is no `batch` to call

`a.set(…); b.set(…); c.set(…);` already fans out to each subscriber **once**.
A write *stages* a pending value; the world commits every staged write and runs
the affected effects in one **flush** at the end of the turn, so intermediate
states are never observed. There is no explicit `batch(f)` on the author
surface — the writes inside one already coalesce.

Every backend installs a **flush driver** that closes the turn: the capability
impls wrap each author callback (press, input, toggle, scroll, key, …) and call
`schedule_flush()` after it returns, and a post-dispatch hook does the same for
`after_ms` timers, animation-frame callbacks, and async continuations. So a
handler that writes five signals produces one commit, one deduped effect pass,
and one paint.

Change detection happens **at commit**, against the committed value: a signal
set `A → B → A` within one turn nets to no change and never wakes its
subscribers. `set_always` / `touch` force-taint the entry, so the flush
notifies regardless of the net comparison.

> Edge: reads see the **committed** value, so `s.set(v)` followed by `s.get()`
> in the same handler still returns the old value. `update(|cur| …)` is the
> exception — it composes on the staged value, which is why two increments in
> one turn net `+2`.

Full model: the `automatic-batching` design doc
(`docs/automatic-batching.md`).

## Derived-state machines

### `reducer` — action-dispatched state

`reducer(initial, |&state, action| next_state)` returns `(Signal<S>, dispatch)`.
Each `dispatch(action)` folds against the **staged** value, so two dispatches in
one turn compose (`0 → 1 → 2`) instead of both reading the committed `0`, and it
always notifies — a fold back to an equal state still wakes subscribers, even
though the underlying write is equality-guarded. It never subscribes the caller,
so dispatching from inside an effect doesn't make that effect depend on the
state.

```rust
let (count, dispatch) = reducer(0i32, |&n, a| match a {
    Msg::Inc => n + 1,
    Msg::Reset => 0,
});
button("+", move || dispatch(Msg::Inc));
```

### `resource` — async derived state

`resource(deps, fetcher)` drives an async fetch keyed on reactive `deps`,
exposing a `Resource<T, E>` whose status is `Loading`/`Error`/`Success`/`Idle`
(precedence `Loading > Error > Success > Idle`; a refetch-while-stale collapses
to `Loading`). Use it for data that depends on signals and lives off a future:

```rust
let rows = resource(filter, move |f, _| list_rows(f));
// rows.data(), rows.loading(), rows.error(); a Reload button: rows.refetch()
```

When `deps` change, `refetch()` runs or the scope tears down, the in-flight
fetch future is **dropped**. A `net` request or `#[server]` call inside it
aborts, and only the latest fetch's answer is ever written. So a fetcher is a
read that may stop at any `.await`: never put a save or a cache write in it
(that is a `mutation`). The second argument is the fetch's `ResourceCancel`,
for work the future does not own: `client.get(url).cancel_on(&cancel)` for a
request sent from another task, `cancel.on_cancel(move || …)` for a
callback-based API, `cancel.cancelled().await` to race by hand.

Don't load in an `effect!` that reads signals and calls `spawn_then`: a re-run
starts another request without stopping the one already out, and an older
answer can land last. The `load-in-effect` lint flags it.

Don't make a `Reactive` in an effect's body either. No scope owns what a
re-run makes, so each run adds a slot that lasts until the world drops. Make it
once outside, or use the plain value or `rx!(…)`. The `reactive-in-effect` lint
flags it, and debug builds warn once per line.

### `mutation` — triggered async work, with a concurrency policy

`mutation(handler)` runs `handler(input)` on each `m.trigger(input)` and
exposes `data()` / `error()` / `loading()`. What a trigger does while an
earlier run is in flight is its `Concurrency` policy, chosen once:

```rust
let save = mutation(save_note);                                   // All
let submit = mutation(create_order).concurrency(Concurrency::IgnoreWhileBusy).named("order-submit");
let page = mutation(load_page).concurrency(Concurrency::Latest);
let toggle = mutation(move |(id, done)| set_done(id, done)).concurrency(Concurrency::Queue);
```

| Policy | A trigger while busy | At unmount | For |
| --- | --- | --- | --- |
| `All` (default) | starts another run; only the latest writes | runs finish, nothing is written | saves |
| `Latest` | drops the run in flight (its request aborts) | the run is dropped | filters, previews, go to page N |
| `IgnoreWhileBusy` | ignored (`try_trigger` returns `false`) | the run finishes | submit, load more, refresh |
| `Queue` | waits its turn; runs one at a time, in order | the run finishes; queued ones never start | writes that must arrive in order |

`.named(id)` makes the mutation pending robot work from the trigger until its
runs settle (`wait_settled(["order-submit"])`). `m.run(input).await` /
`m.try_run(input).await` return the result inline; `try_run` is `None` when the
policy ignored or dropped the run. `mutation_with_cancel(|input, cancel| …)`
hands the handler the run's `ResourceCancel`. `async_reducer(state, perform,
apply)` takes the same `.concurrency(…)` / `.named(…)`.

### `spawn_scoped` — a loop or stream that stops with its screen

`spawn_scoped(fut)` runs `fut` while the spawning scope lives and drops it when
the scope ends (the component unmounts, the handler's node goes away, or the
effect that started it re-runs). `ScopedTask::abort()` stops it early. Because
the future is never polled after its scope ends, it may write the scope's
signals after an `.await`:

```rust
spawn_scoped(async move {
    let mut events = EventSource::connect(&url).await?;
    while let Some(msg) = events.recv().await {
        feed.update(|f| f.push(msg?));
    }
    Ok::<_, net::Error>(())
});
```

Never put a save in it: a write in flight is cut off at teardown.

## Context — `provide` / `inject`

Pass values down the scope tree without threading props:

```rust
provide(Theme::dark());                       // at a scope root
let theme: Option<Theme> = inject::<Theme>(); // anywhere in the subtree
let locale = inject_or(Locale("en-US".into()));
with_inject::<Theme, _>(|t| t.background);    // borrow, no clone
```

- Keyed by Rust **type** — disambiguate two providers of the same underlying
  type with distinct newtypes (`struct PrimaryColor(Color)` vs
  `struct AccentColor(Color)`).
- Inner provisions shadow outer ones for their subtree.
- Context follows the tree: a provision reaches what its provider builds
  (including regions that rebuild later and effects created there), not a
  sibling built after it or a part of the tree built elsewhere.
  `unscoped(|| provide(v))` makes a world-wide service instead.
- In an event handler (outside any build) `inject` returns the newest live
  provision of the type, which need not be this component's: inject in the
  body and move the value into the handler.
- `provide` **panics** outside any active scope or inside a memo compute.

## Reactive control flow

These build `Element`s whose subtree the scene's structural drivers rebuild
reactively. All three
follow the **dispose-on-hide** model: when a branch goes away, its effects are
dropped and its signal subscriptions released — **state in the hidden branch is
lost.**

- `when(cond, then, otherwise)` — two-way. `cond` reads signals and returns
  `bool`; the active branch rebuilds from scratch on change. **This is what
  `ui!`'s `if` lowers to** — write `if open.get() { … }` inside the macro.
- `switch(scrutinee, |&key| …)` — multi-way. `scrutinee` returns any
  `PartialEq + 'static` value (usually an enum); the subtree rebuilds only when
  the key actually changes. **This is what `ui!`'s `match` lowers to** — write
  `match mode.get() { … }` inside the macro. (A `ui!` `match` / `if let` whose
  scrutinee isn't `PartialEq` still lowers: its arm rebuilds on every change.)
- `fragment(children)` — a **layout-transparent** sibling group. It is what several
  nodes in a `ui!` body or branch become, so `ui! { A() B() }` and
  `if open.get() { A() B() }` add no node: the children join the parent, whatever
  its layout. Where one box is wanted, write the `view`. Built once,
  **not** reconciled — for a reactive child set use `ui!` `if` / `match` / keyed `for`
  (`for item in items, key = item.id` — the SIGNAL itself in the header, never
  `items.get()`, which freezes a build-time snapshot; see the
  `keyed_list_add_remove` recipe).

Author code writes the `ui!` form, not these calls: the macro decides static
vs reactive per condition, and a missing `else` mounts nothing. A hand call is flagged by the `prefer-ui-control-flow` lint. The
two shapes the macro can't express — a **static-prop fast path** (branching on
a value derived from a `Reactive<T>` prop without a reactive hole when the
prop is static) and a **keyed rebuild of one shape** (one subtree rebuilt when
a derived key changes) — keep the direct call with a reasoned
`// idealyst-lint-disable-next-line prefer-ui-control-flow -- <why>`. See
[[idiomatic-components]].

## Lifecycle — `on_cleanup`

Register teardown for the surrounding reactive context:

```rust
effect!({
    let task = after_ms(500, || tick());
    on_cleanup(move || drop(task));   // fires before next re-run AND on disposal
    deps.get();
});
```

- Inside an effect: fires **before the next re-run** and **on disposal** —
  release timers/listeners/in-flight requests acquired last pass.
- Anywhere else it **panics** ("on_cleanup called outside an effect …"),
  including a `#[component]` body, which is not an effect body. For teardown
  when a component or scope unmounts, use `on_scope_drop(f)`: it fires once
  when the owning scope drops (inside an effect it behaves like `on_cleanup`;
  outside any world it is inert).

## Out-of-tree reactivity — `watch` / `Subscription`

`watch(f) -> Subscription` is the counterpart to `effect!` for reactivity wired
up *outside* the component tree (app init, async callbacks, platform installs),
where no scope owns the effect. The `Subscription` is **`#[must_use]` and
caller-owned**: store it where its lifetime should match, or call `.leak()` for
a deliberate, greppable process-lifetime pin. Dropping it disposes the effect
and runs its cleanups.

```rust
self.insets_sub = Some(watch(move || apply_insets(safe_area_insets().get())));
```

The raw `Effect::new` constructor is `pub(crate)` — author code can't call it.
`effect!` (in-tree) and `watch` (out-of-tree) are the only surface, and
`idealyst lint`'s `prefer-effect-macro` flags a raw `Effect` where the macro was
intended.

## Sharp edges worth knowing

- **Make handlers with `handle(…)`.** A handler runs after the build, with
  no component building, so creating state in a plain closure (`signal()`,
  `memo()`) panics with `idealyst[created-outside-build]`: nothing would
  own it. `handle(move || …)`, called in the component body, remembers the
  component; when the handler runs, what it creates belongs to that
  component and is freed when it unmounts. So a handler can build a list
  of items that each keep their own signal. It returns a `Handler` (an
  alias of `Rc<dyn Fn…>`), the type handler props are declared with. Even
  in `handle`, create effects and `watch` in the body (each event would
  start another), and `inject` in the body: inside `handle` it does not
  panic, but after the build it returns whichever live component provided
  that type last, which need not be this one. The `create-in-handler` lint
  flags all of it, through same-file helpers and methods too. A handler
  kept past its component (in an app-wide store) frees what it creates at
  once, so a signal it stores there panics with
  `idealyst[stale-signal-handle]` when read later. A timer or task callback
  (`after_ms`, `spawn_then`) can't create state at all, even when a `handle`
  started it: it runs later, with no world entered. The lint flags those too.
  Converting an existing
  `Rc::new(move || …)` handler to `handle(move || …)` is otherwise safe:
  see `docs/reactivity.md`, "Converting existing handlers".
- **`set` is equality-guarded — a same-value write wakes nobody.** The default
  `.set(v)` (`T: PartialEq`) skips the fan-out when the value is unchanged.
  Code that used a same-value write as a *retrigger* (re-firing a `switch`
  discriminant, forcing a re-render) must say so explicitly: `touch()`
  notifies without writing, `set_always(v)` writes and always notifies.
  `set_always` does NOT admit non-`PartialEq` payloads — the bound is on the
  whole handle, so such a type cannot be stored at all; give it a
  pointer-identity `PartialEq`, or wrap it in `idealyst::ByIdentity<T>` if
  you do not own it. `set_untracked(v)` is the
  inverse — write silently, notify never. `update(|&cur| next)` is guarded the
  same way, and composes on the *staged* value, which is why two increments in
  one turn net `+2`. This deliberately diverges from Leptos, whose `set` never
  compares.
- **A write after the world is gone is a no-op; a stale handle in a live world
  panics.** An async callback completing after its world dropped writes
  harmlessly into the void (reads from a dead world do panic). But a write
  through a handle whose slot was recycled *while the world is still alive* is
  a use-after-unmount logic error, and panics rather than silently poking the
  slot's new occupant.
- **Never touch a component-scoped signal after an `.await` — use
  `spawn_then`.** Every `.await` is a flush boundary: the host flushes after
  each future poll, so the world commits, structural drivers run, and scopes
  are torn down *between two adjacent lines of one async block*. A `Signal<T>`
  is `Copy` and captures into an `async move` with nothing in the types
  objecting, so the resumed continuation writes a slot its scope already freed
  and raises the panic above. Split the halves instead:

  ```rust
  // NO — the tail runs after navigation dropped the screen
  spawn_detached(async move {
      let saved = save_report(id).await;
      nav.push(Route::Report(saved.id));
      busy.set(false);                     // stale-signal-handle
  });

  // YES — IO in the future, every signal touch in the callback
  spawn_then(
      async move { save_report(id).await },
      move |saved| {
          nav.push(Route::Report(saved.id));
          busy.set(false);
      },
  );
  ```

  The callback is `FnOnce`, not a future, so it cannot suspend: it runs
  inside a single turn with the liveness check immediately before it. That
  makes the update **atomic** — every write lands or none does, which no
  per-write guard can promise. Reads are covered too, and that matters more:
  a stale *read* can never be made benign (there is no `T` to synthesize).
  The IO itself still completes; only its result is discarded, so an
  in-flight save is never abandoned. `resource(deps, fetcher)` and
  `mutation(handler)` carry the same guard for fetch-and-store and
  submit-and-settle (a resource also drops a fetch nobody can use; see
  above), and `spawn_scoped` is the form for a loop that should stop with
  its screen. The `signal-across-await` lint flags the raw form —
  including writes through a closure or callback the task calls, signal
  props, and struct-held signals.

  `spawn_detached` is for work that must outlive the scope that started it:
  a storage write-through, a sync loop, a background upload. It was called
  `spawn_async`; that name still compiles, deprecated, because it read as
  "the way to run async code" and handlers reached for it to update the
  screen.

  Two more edges of the same bug. **The prelude is not safe either on web:**
  the task's first poll is queued behind the spawning event's flush, so a
  `busy.set(true)` *before* the first `.await` can still land on a freed
  slot — do it before calling `spawn_detached`. **A handler whose own write
  rebuilds its control drops a bare `spawn_then`:** a call spawned from a
  handler is anchored to the node that mounted it, so `busy.set(true)` with
  `busy` driving that control's `loading` / `disabled` / `if` tears the
  anchor down and the result is discarded. Anchor to the component instead:

  ```rust
  let alive = ScopeAlive::current();          // in the component body
  let save = Rc::new(move || {
      busy.set(true);                          // rebuilds the control
      spawn_then_in(&alive, save_report(id), move |_| busy.set(false));
  });
  ```

  idea-ui's `Button` already does this for its `on_click`; the
  `spawn-then-handler-anchor` lint flags the unanchored shape elsewhere.
  A press that closes its own dialog, menu or popover needs nothing: those
  overlays call `mark_overlay`, so the reply still runs while whatever
  opened the overlay is mounted, and writes to the closed overlay's own
  state land harmlessly. A custom overlay built from primitives calls
  `idealyst::mark_overlay()` in its body to get the same.
- **Never `.set()` inside a `Ref::with` / `handle.with` closure.** That closure
  holds the arena borrow; a signal write inside it aborts with *"RefCell already
  borrowed"* (the `is_reactive_busy` guard does **not** catch this). Read the
  value out, close the `with`, then `set` after.
- **`.get()` outside a reactive context is a one-shot read.** It returns the
  current value and subscribes nothing. Subscription only happens inside an
  effect / `ui!` closure / f-string slot / `rx!` body.
- **The hoisted-snapshot trap.** The commonest form of the previous point,
  and it *looks* reactive:

  ```rust
  let too_short = name.get().len() < 3;   // runs ONCE at build — frozen bool
  ui! { if too_short { … } }              // static branch, silently never updates
  ```

  The component body is not a tracked context, so a derivation hoisted into a
  plain `let` is a build-time snapshot; the `if` then dispatches on a plain
  `bool` → static. Keep derivations behind `move ||`:
  `let too_short = memo(move || name.get().len() < 3);` (a `ReadSignal<bool>`
  condition dispatches to the reactive path by type), or inline the read into
  the condition — under the 0.4.0 inverted gate any `ui!` `if`/`match` condition
  that *might read a signal* (a `.get()`, or **any** call anywhere in the
  condition — `if name.get().len() < 3`, `if is_short(name)`) lowers to a
  reactive `when`/`switch`; only a *provably signal-free* condition (a literal,
  a bare `bool` path, or a comparison of call-free operands) stays static —
  `.clone()` / `.as_ref()` and the other no-argument value adapters don't
  count as calls, so `if let Some(cb) = props.on_add.clone()` is static. Rule
  of thumb: **a `let` freezes, a closure — or a call in the condition — flows.**
  The `snapshot-condition` lint flags the pattern at the `let`; nothing
  warns at runtime (a component body is untracked by construction, so a
  bare `.get()` there is unremarkable to the kernel). Build-time snapshots
  are legitimate when intentional — a structural choice that shouldn't
  rebuild — declare them with `.peek()` (reads without subscribing,
  silences the lint; `.get_untracked()` is the same intent on a
  `Reactive<T>` prop and does not exist on a signal).
- **A branch never runs on the state that closes it.** In
  `if user.get().is_some() { text { user.get().unwrap().name } }`, setting
  `user` to `None` switches the branch away and frees the text binding before
  it runs, so the `unwrap` is safe. A `memo` made inside the branch waits for
  the branch's driver too, so `memo(move || user.get().unwrap().name.len())`
  in the branch is safe as well. A handle to such a memo passed OUT of the
  branch and read by an effect outside it can show its previous value for
  one run.
- **A mutual write-loop panics, it doesn't hang.** A > B > A cascade trips the
  flush's round limit (100 rounds) with a recognizable backtrace instead of
  spinning forever. A memo that sets a signal it reads trips the same panic
  after 100 runs in one round. A long chain of memos is not a loop: memos
  settle in order, each after the memos it reads, in one round.
- **Reactive text interpolation is an f-string literal** (`text { "count:
  {count}" }`) — slots are live by TYPE. For a live prop value, use `rx!` or
  pass the signal itself.
- **On wasm, don't self-rewake a task in a poll loop.** A future that
  `wake_by_ref()`s itself and returns `Pending` spins the single-threaded event
  loop so DOM events never fire (the tab freezes). Park the task and wake it
  from the event instead.

See [[idiomatic-components]] for how these plug into a component body, and
[[reactivity]] for the everyday surface.
