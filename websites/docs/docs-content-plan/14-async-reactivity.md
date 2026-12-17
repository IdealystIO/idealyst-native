# Async work as reactive state

The [Reactivity](./03-reactivity.md) page covers signals and effects
— the synchronous mechanism that makes everything else work. This
page is about the async layer on top: how to model "fetch this
data", "submit this form", "save and then navigate" in a way that
plays well with signals and survives across re-renders.

## The model in one paragraph

There are four reactive primitives for async work. Each one wraps a
future, manages its lifecycle (idle / loading / error), and exposes
its state as a signal so the UI can bind to it the same way it
binds to anything else. The four primitives split along two axes:
**when** the work fires (reactively on dep change, or explicitly on
trigger) and **where** the result lives (on the primitive's own
handle, or in a caller-owned state signal).

| | State on the handle | State in a caller signal |
|---|---|---|
| **Reactive on deps** | `resource(deps, fetcher)` | — |
| **Explicit trigger** | `mutation(handler)` | `async_reducer(state, perform, apply)` |

That's the whole surface. Every async pattern most apps need —
load-on-mount, refresh-on-input-change, submit-form, optimistic
update, retry-on-error — composes from one of these three.

> **`mutation` vs `async_reducer`.** They look similar at the call
> site. The difference is where the response goes. `mutation` stores
> the last response on its own handle (`MutationState::data`) — fine
> for fire-and-forget where you mostly care that it happened.
> `async_reducer` folds the response into a `Signal<S>` the caller
> already owns — the right tool when the response is part of your
> app's state (a list grows, a record toggles, a counter increments).
> Most app code wants the second shape.

## `resource(deps, fetcher)` — load on dep change

The dep-driven primitive. Use it for reads.

```rust
use runtime_core::{resource, signal, Resource, ResourceState};

let user_id = signal(1u64);

let user: Resource<User, ServerError> = resource(
    user_id,                                 // dep — tracked
    |id, _cancel| async move {
        get_user(id).await                   // returns Result<User, ServerError>
    },
);
```

Mechanically:

- The fetcher runs **once at construction**, then **again any time
  `deps` change** — tracked via the same signal-subscription
  machinery that powers `Effect`.
- The handle is `Copy`. Pass it freely into child components.
- The handle exposes the lifecycle as a signal (`Resource::state()`
  returns `Signal<ResourceState<T, E>>`), so a UI binding re-renders
  on every transition.

`ResourceState<T, E>` is a struct, not an enum:

```rust
pub struct ResourceState<T, E> {
    pub data:    Option<T>,
    pub error:   Option<E>,
    pub loading: bool,
}
```

All three fields are populated independently. That sounds weird
until you see why: during a re-fetch (`loading: true`, dep changed),
the *prior* `data` is still around. The UI doesn't have to flash
empty while the new fetch is in flight. This is the canonical
"stale-while-revalidate" experience React Query and SWR popularised
— Idealyst's `resource` is the same idea, smaller.

For UIs that don't need that subtlety, project to the simpler
[`NetworkState`](#networkstate--asyncstatus) enum:

```rust
match user.network_state() {
    NetworkState::Loading      => ui! { activity_indicator() },
    NetworkState::Success(u)   => ui! { text { u.name } },
    NetworkState::Error(e)     => ui! { text { format!("{e}") } },
    NetworkState::Idle         => unreachable!(),  // resource always starts Loading
}
```

### Cancellation

When the dep changes, when `refetch()` runs, or when the owning scope
drops (the component unmounted), the resource drops the in-flight fetch
future. Dropping it aborts the `net` request or `#[server]` call inside
the fetcher on every target, so the fetcher needs no cancel wiring:

```rust
let user = resource(user_id, |id, _| get_user(id));
```

The fetcher may stop at any `.await`, so it must not write (a save or a
cache update after the request). Put writes in a `mutation`. The
fetcher's second argument, a `ResourceCancel`, has `.token()`,
`.cancelled()` and `.on_cancel(f)` for work the fetch future does not
own. It converts into a `net::CancelToken` (`.cancel_on(&cancel)` on a
request, `server::with_cancel(&cancel, fut)` for a call). The stale-
result guard still discards a result that arrives after a newer fetch
has started.

See [Server functions](./16-server-functions.md#cancellation) for
server-fn calls inside a resource fetcher.

### Refetch on demand

For pull-to-refresh and retry-after-error:

```rust
resource_handle.refetch();
```

Same machinery as a dep change: drop the previous fetch, start a fresh one.

## `mutation(handler)` — explicit trigger, response on handle

The simplest async primitive. Use it for writes whose response is a
*notification* you don't need to keep — analytics pings, save
operations whose success is acknowledged by the UI flipping a
checkmark, anything where the response is its own state.

```rust
use runtime_core::{mutation, Mutation};

let log_event: Mutation<EventName, (), AnalyticsError> =
    mutation(|name| async move {
        analytics::send(name).await
    });

// `Mutation` is `Clone`, not `Copy`: clone it for each closure.
let log = log_event.clone();
ui! {
    button(label = "Sign up", on_click = move || log.trigger("clicked_cta".into()))
}
```

- `.trigger(input)` fires the handler. State transitions to `Loading`,
  then to `Success(T)` or `Error(E)` when the future settles.
- `.run(input).await` does the same but returns the result inline —
  useful in event handlers that want to navigate / commit a
  follow-up only on success.
- `.concurrency(Concurrency::…)` sets what a second trigger does while a
  run is in flight (default `All`); `.named("id")` gives tests a name to
  wait on. `try_trigger(input)` returns whether the trigger ran or
  queued, and `try_run(input)` returns `None` when it was ignored or
  dropped. `mutation_with_cancel(|input, cancel| …)` gives the handler
  the run's `ResourceCancel`. `async_reducer(…)` takes the same two
  methods.

  | Policy | A trigger while a run is in flight |
  | --- | --- |
  | `All` | Starts another run (default) |
  | `Latest` | Drops the run in flight, which aborts its request |
  | `IgnoreWhileBusy` | Is ignored |
  | `Queue` | Waits and runs in order |
- `.state()` returns a `MutationState<T, E>` snapshot (a tracked
  read) with the same fields as `ResourceState`; before the first
  trigger `loading` is `false` and there is no data.
  `.state_signal()` hands out the backing
  `Signal<MutationState<T, E>>` for memos or children.

### When you should reach for `async_reducer` instead

If you find yourself writing this in `Mutation::trigger`'s
on-success path:

```rust
mutation(|todo| async move {
    save_todo(todo).await
});
// ... then somewhere reading the mutation's data and copying it
// into a Signal<Vec<Todo>>
```

— you want `async_reducer`. `mutation` is the right primitive only
when the response really is the state, not a step toward updating
some larger state.

## `async_reducer(state, perform, apply)` — fold response into state

The reducer shape, async. This is the workhorse for any mutation
whose response is a piece of state your app already manages.

```rust
use runtime_core::{async_reducer, signal, AsyncReducer, AsyncStatus};

let todos: Signal<Vec<Todo>> = signal(Vec::new());

let create: AsyncReducer<CreateTodo, ServerError> = async_reducer(
    todos,                                                      // state
    |input| async move { create_todo(input).await },            // perform
    |list, new_todo| list.push(new_todo),                       // apply
);

ui! {
    button(
        label = "Add",
        on_click = move || create.trigger(CreateTodo { title: "buy milk".into() }),
    )
}
```

The three pieces:

| | Lives where | Job |
|---|---|---|
| `state: Signal<S>` | caller-owned | the data your UI binds to |
| `perform: I → Future<Result<R, E>>` | passed in | the async action |
| `apply: Fn(&mut S, R)` | passed in | how to fold the response into state (mutates a copy of the current state) |

On trigger:
1. The handle's status flips to `Loading`.
2. `perform(input)` is spawned.
3. On `Ok(r)`: `apply` runs on a clone of the current state and the
   result is staged into the signal. Status flips to `Idle`.
4. On `Err(e)`: status flips to `Error(e)`. State is **not touched**.

Notably the handle's `AsyncStatus<E>` has no `Success(T)` variant —
successful responses have already gone into your state signal, so
there's nowhere else to keep them.

### The three apply shapes

Most apps need three patterns. They all fit `apply`:

```rust
// PUSH — create returns the new item
async_reducer(todos, create_todo, |list, t| list.push(t));

// REPLACE-BY-KEY — toggle returns the updated item
async_reducer(todos, toggle_todo, |list, t| {
    if let Some(slot) = list.iter_mut().find(|x| x.id == t.id) {
        *slot = t;
    }
});

// REMOVE-BY-KEY — delete returns the id it removed
async_reducer(todos, delete_todo, |list, id| list.retain(|t| t.id != id));
```

The remove case is the interesting one. If your "delete" returns
`()` you'd have to capture the id in the trigger closure to use it
in `apply`. Better: return the id from the server side. Convention:
**mutations that act by identity should echo that identity back on
success.** Keeps `apply` a one-arg fn and reads as a self-describing
reducer step.

### When to reach for it

If you have a list / map / record you mutate via async ops, this
is the right shape. Several actions can target the same `Signal<S>`
— they all fold into one source of truth. Status is per-action;
data is shared.

```rust
let refresh = async_reducer(todos, |_| list_todos(), |s, list| *s = list);
let create  = async_reducer(todos, create_todo, |s, t| s.push(t));
let toggle  = async_reducer(todos, toggle_todo, /* replace-by-id */);
let delete  = async_reducer(todos, delete_todo, /* remove-by-id */);
```

This is exactly the shape `crates/api/server/examples/server-fn-demo` uses for a
todo app with create/toggle/delete + a refresh button.

## `NetworkState` / `AsyncStatus`

Two enums for the lifecycle, used in different places.

### `NetworkState<T, E>` — `Resource` and `Mutation` projection

```rust
pub enum NetworkState<T, E> {
    Idle,         // mutations only — resources start Loading
    Loading,
    Success(T),
    Error(E),
}
```

This is the "collapse rich state into one of four cases" projection.
Both `Resource` and `Mutation` expose `.network_state()` returning
it. Useful when your UI doesn't need refetch-while-stale subtlety
and you just want a tidy `match`:

```rust
match user_resource.network_state() {
    NetworkState::Loading      => /* spinner */,
    NetworkState::Success(u)   => /* render */,
    NetworkState::Error(e)     => /* show error */,
    NetworkState::Idle         => unreachable!(),
}
```

The collapse precedence is `Loading > Error > Success > Idle`.
Refetch-while-stale (data present + loading: true) collapses to
`Loading` — if you need the stale data during the new fetch, read
the underlying `ResourceState` instead.

### `AsyncStatus<E>` — `AsyncReducer` status

```rust
pub enum AsyncStatus<E> {
    Idle,
    Loading,
    Error(E),
}
```

Three variants, not four — there's no `Success` because the data
lives in the caller's state signal, not on the handle. The
`AsyncReducer::status()` signal carries one of these:

```rust
match create.status().get() {
    AsyncStatus::Loading => ui! { activity_indicator() },
    AsyncStatus::Error(e) => ui! { text { format!("Couldn't save: {e}") } },
    _ => ui! { view() },  // nothing — the list is up-to-date
}
```

## Choosing between the primitives

A flowchart, since the choice usually pivots on two questions:

1. **Is the work driven by deps or by an explicit user action?**
   - Deps → `resource`
   - Explicit → `mutation` or `async_reducer`
2. **For explicit work, does the response feed into existing app
   state, or is the response itself the state?**
   - Feeds existing state → `async_reducer`
   - Response is the state → `mutation`

In practice, most "read" code uses `resource` and most "write" code
uses `async_reducer`. `mutation` is the exception, not the default.

## Cancellation across the family

A `resource` drops its in-flight fetch on dep change, `refetch()` and
unmount, and the drop aborts the request inside it. A `mutation` drops
a run in flight only under `Concurrency::Latest` (a newer trigger or
unmount); its default never cuts off a write. For a loop or a poll, `spawn_scoped(fut)` returns a
`ScopedTask` (`.abort()`, `.is_stopped()`): the future runs while its
scope lives, is dropped at teardown, and may write signals after an
`.await`.

For server-fn calls, see
[Server functions → cancellation](./16-server-functions.md#cancellation).

## Performance properties

- Every primitive is built on `Signal` + `Effect` + `spawn_detached`.
  No special scheduler, no extra arenas.
- A `Resource` is `Copy` (two signal handles). `Mutation` and
  `AsyncReducer` are `Rc`-cheap to clone. State signals are `Copy`.
- The stale-result guard adds one `Rc<Cell<u64>>` counter increment
  per trigger. Negligible.
- Lifecycle transitions are signal writes — same cost as any other
  signal `set`.

## Where to read more

- [Reactivity](./03-reactivity.md) — the synchronous foundation
  these primitives build on.
- [Net](./15-net.md) — the cross-platform HTTP client used by
  default for server-fn transport. Has its own cancellation
  primitive (`CancelToken`).
- [Server functions](./16-server-functions.md) — the macro and SDK
  that produces typed async fns from a single declaration. Every
  example on this page maps onto a `#[server]` function call.
