# Proposal: request cancellation as the default

> **Status: D1-D4 built (2026-12-17); D5 (retries) and D6's paged
> `resource` are not.** Nicho's answers: Q1 yes; Q2 yes, a leaf crate
> named `cancel`; Q3 as written; Q4 yes; Q5 later; Q6 a separate item;
> Q7 keep `All`; Q8 a CrewForge issue. The `load-in-effect` lint (D6)
> ships as a warning. Two API details differ from the text below so that
> existing code keeps compiling: `trigger` still returns `()` and `run`
> still returns `Result<T, E>`; the new `try_trigger` returns `bool` and
> `try_run` returns `Option<Result<T, E>>`. `spawn_scoped` returns a
> `ScopedTask`, and spawned from an effect body it also ends at that
> effect's re-run. How to move existing code:
> [Migrating to request cancellation](../migrating-to-request-cancellation.md).
> The "Gaps" sections describe the behaviour before this change.

An app author should not have to think about cancelling a request. A
request that only feeds the screen should stop when nothing can use its
answer: the screen left, the search changed, or a newer press replaced
it. A request that writes data (a save, an upload) should never be cut off
halfway. Today the framework has every part needed for this, but they
are not connected. Each app has to wire them together by hand, and in
practice no app does.

## What exists

| Piece | Where | What it does |
| --- | --- | --- |
| `net::cancel_token()` → `(CancelHandle, CancelToken)`, `RequestBuilder::cancel_on` | `crates/sdk/client/net/src/cancel.rs`, `request.rs` | Aborts the exchange with `Error::Cancelled`. `Arc`-based, `Send`. Covered by `tests/cancellation.rs`, `foreign_executor.rs`, `web_fetch.rs` and the Android device suite. |
| Dropping a `send()` future | `net/src/{native,web,ios,android}.rs` `Drop` impls | Also aborts the exchange on every target: reqwest aborts its task, web aborts the `fetch`, NSURLSession cancels the task, HttpURLConnection disconnects. Regressions: `regression_dropping_the_request_future_closes_the_connection` (desktop), `regression_dropping_the_send_future_aborts_the_fetch` (web), `regression_apple_dropping_request_future_cancels_task` (Apple). |
| `resource(deps, \|v, cancel\| …)` | `crates/runtime/vocabulary/src/async_reactive.rs` (world kernel); legacy mirror in `runtime/shared/src/resource.rs` | Fires `ResourceCancel` on dep change, `refetch()` and scope teardown. A sequence guard discards stale results. `Rc`-based, `!Send`, callbacks via `on_cancel`. |
| `mutation(handler)` / `async_reducer` | same file | Triggered async work. A sequence guard means only the latest trigger writes state. A liveness sentinel skips writes after unmount. |
| `server::with_cancel(cancel, fut)` / `with_cancel_token` | `crates/api/server/src/cancel.rs`, `batch.rs` | Bridges `ResourceCancel` → `net::CancelToken` through a per-poll thread-local that `#[server]` stubs read. |
| `spawn_then(io, then)` | `crates/runtime/vocabulary/src/scoped_spawn.rs` | Runs IO detached and applies the result in a turn, or skips it after teardown. **Never cancels on purpose**, so saves can't abort mid-flight. |
| `use_socket` / `use_sse` | `crates/api/server/src/socket.rs` | Close on unmount through an effect cleanup. No reconnect. |
| `Debounce` | `crates/runtime/vocabulary/src/debounce.rs` | Debounced action. Holds a robot busy guard while a run is pending. |
| Robot settle | `crates/runtime/vocabulary/src/robot/settle.rs` | "Everything" waits for every non-background `net` request on the network (`test_net::in_flight`) and every foreground `busy` guard. |
| Timeouts | `RequestBuilder::timeout`, `ClientBuilder::timeout`, `server::configure` timeout | One deadline on the whole exchange, on every target. |

## The gaps

### G1. A resource's cancel token does not cancel anything unless the app wires it

`ResourceCancel` and `net::CancelToken` are different types, and nothing
connects them. To make a `net` call in a fetcher cancellable, the author
writes this every time:

```rust
let r = resource(query, move |q, cancel| async move {
    let (handle, token) = net::cancel_token();
    cancel.on_cancel(move || handle.cancel());
    client.get(url(q)).cancel_on(token).send().await?.json().await
});
```

`net`'s own docs (`cancel.rs` header) call this "a one-liner on the
consumer side". In practice it is three lines that no call site writes.
Every `resource` call site outside the runtime's tests ignores the token:

- `crates/mcp/design-server/content/recipes/collection_states.rs:92-93`:
  the design recipe the generator teaches. The comment says *"the
  previous request is cancelled"*, but the code binds `_cancel`, so the
  request is not cancelled.
- `crates/mcp/design-server/content/skills/states.md:38`: the same
  pattern, in the skill doc.
- `crates/sdk/client/graphql/src/hooks.rs:71`: `use_query` binds
  `_cancel`, so no GraphQL query in any app can be cancelled.
- `examples/login-demo/src/lib.rs:260`: `resource(session.user, |_user, _cancel| me())`.
- `crates/ui/idea-ui-layout/src/list_states.rs:37`: the doc example
  passes a one-argument fetcher (`|team| …`), which does not compile
  against `resource`'s two-argument fetcher.

For server fns the bridge is a one-liner (`server::with_cancel`), but it is
opt-in, documented only in `docs/server-functions.md` § Cancellation, and
used by no call site in this repo.

### G2. A cancelled fetch keeps running to completion

`resource` spawns `fetcher(..)` with `spawn_detached` and awaits it to the
end (`async_reactive.rs:413-425`). Cancelling only flips a flag and runs
`on_cancel` callbacks; the future is never dropped. So when the token is
not wired up (G1), which is every call site:

- the request stays on the network until the server answers. On
  search-as-you-type, every keystroke's request runs to completion and
  then its answer is thrown away.
- the robot keeps counting each abandoned request as in flight, so
  `wait_settled` and every action's default wait sit out requests whose
  answers will be discarded.
- a `robot::busy` guard held in the fetcher is not released at cancel.
  `crates/mcp/catalog/guides/testing.md` (≈ line 596) says to *"hold
  `robot::busy(id)` in the future that does it so cancellation releases
  it"*. That is only true when the fetch is wired as in G1.
- non-`net` awaits in the fetcher (a backoff sleep, a retry loop, a
  second request) keep going.

`regression_teardown_drops_pending_completion_safely`
(`vocabulary/tests/async_reactive.rs:313`) shows this: after the scope
drops and the token fires, the fetch future is still pending until the
test completes its gate by hand.

This is the main gap. `net` already aborts on drop on every target, so
dropping the future would cancel the request with no wiring at all.

### G3. Unmount cancels a resource only as far as G1/G2 allow

Scope teardown does fire the token (pinned by the test above) and the
completion is discarded safely. But for the same reasons as G2, the
request itself runs on. Leaving a screen mid-load costs the full request,
and robot waits block on it.

### G4. User-triggered requests have no concurrency policy

`mutation` has one fixed behavior: every trigger runs to completion, and
only the latest result is written. The handler gets no cancel signal,
nothing can be dropped, and there is no way to say any of these:

- **ignore while busy**: submit, load-more, refresh. Today this relies
  on the button being disabled (`Button(loading = …)`), so a keyboard
  shortcut, a second button or a robot call can still double-submit.
- **latest wins, abort the rest**: applying a filter, previewing a
  change, jumping to page N.
- **queue**: saves that must reach the server in order (reorder, toggle
  twice).
- **never cancel**: saves. This is today's behavior, but it is not
  named, so nothing tells an author which policy they are getting.

`spawn_then`, which `docs/server-functions.md` § Calling from UI code
teaches for handlers, also has no policy. Apps build these behaviors with
busy flags and generation counters (see CrewForge below). A mutation's
work also has no name a robot test can wait on, unlike `Debounce::named`.

### G5. Long-lived streams outside the hooks have no teardown story

`use_socket` / `use_sse` close on unmount. A raw `net::WebSocket` /
`EventSource` read loop, a long poll, or a hand-written polling task in
`spawn_detached` stays alive after its screen is gone. The only tools are
`EventSourceCloser` plus a hand-registered cleanup, or a hand-checked
liveness flag. No primitive says "run this future while the scope lives".

### G6. Retries are hand-rolled; timeouts are fine

Timeouts are uniform and documented (`net` per request and per client,
`server::configure`). There is no client-side retry or backoff helper
(the only `retry` in `net` is the browser's own EventSource reconnect).
Apps write loops, and per G2 those loops, including their sleeps, cannot
be cancelled.

### G7. Docs teach the wrong thing in places

- The recipe comment and the testing guide claim cancellation happens
  where it doesn't (G1, G2).
- The guides (`reactivity-in-depth.md` § resource, `utilities.rs` catalog
  entry) never show a fetcher that cancels.
- No guide says which pattern to use for which request (resource vs
  mutation vs `spawn_then`) by cancellation need.

### What CrewForge does by hand

### G8. The load shape the docs teach has no "latest wins"

`docs/server-functions.md` § Calling from UI code teaches the reload
shape: an `effect!` that reads a counter and calls a stub through
`spawn_then`. A re-run of that effect "does *not* cancel a request that
already went out". Both requests' callbacks then run while the owner
lives, so the older answer can land last and overwrite the newer one.
`resource` has the sequence guard; this shape doesn't. Apps that follow
the docs get out-of-order results unless they add their own counter.

### What CrewForge does by hand

CrewForge (`~/Development/crewforge-rs`, read on 2026-12-17) is the
biggest consumer, and it shows the gaps at scale. It does not call the
framework's `resource()` at all. Every load is an `effect!` or handler
plus `spawn_then`, which is the G8 shape. Counts are from grep;
"about" marks a heuristic scan.

- **Almost nothing is cancelled.** There are 751 `spawn_then` and 154
  `spawn_then_in` sites, and 1018 `#[server]` fns. Exactly one helper
  cancels anything: `app-checkin/src/connection.rs:125-129`
  `within_deadline` (`net::cancel_token` + `after_ms_detached` +
  `server::with_cancel_token`), used 3 times as a 10 s timeout. Its
  comment, *"The server-fn client has no timeout of its own"*, is out of
  date: `server::configure` now takes one. So the right tool exists, but
  CrewForge found and built a different one by hand.
- **"Latest wins" is rebuilt about 25 times under 6 names**: `seq`,
  `generation`, `epoch`, `req`, `run_generation`, `attempt`. Examples:
  `ui-shared/src/record_picker.rs:116-122`,
  `hours_report/src/lib.rs:177-186`,
  `custom_fields/controls/address.rs:200-221`,
  `schedule/src/body.rs:136-150`. One central version,
  `app-kit/src/layout/list_source.rs` `ListSource::paged`, combines a `seq`
  ticket with a hand-written `WhileAlive` future that stops polling at
  scope drop but lets the HTTP request finish (`:134-211`, `:414-433`). 32
  files use it. About 260 of the about 280 effect-driven loads have no
  guard at all. For example, `crew/src/payroll.rs:183-195` refetches on
  three date and filter signals, and nothing stops an older answer from
  landing last.
- **Search debounce is hand-written about 11 times**, each with its own
  `SEARCH_DEBOUNCE_MS` and a replaced `ScheduledTask` (for example
  `projects/list/mod.rs:409-422`, `search/palette/loader.rs:207-219`).
  The request already out is never cancelled.
- **Double-submit guards are hand-rolled everywhere**: about 316 busy-flag
  `set(true)` sites, about 128 `if busy.peek() { return; }` guards and
  about 220 `loading`/`disabled = busy` props. Load-more has its own
  `appending`/`wanted` flags (`list_source.rs:610-623`).
- **Teardown is guarded by hand**: about 133 `is_alive()` checks, 63
  `on_scope_drop` sites, and the live-update EventSource
  (`app-kit/src/live.rs`) closes through `on_scope_drop` + an `attempt`
  counter with hand-written 1 s → 30 s backoff. The voice WebSocket
  (`ui-shared/src/voice_stream.rs:280-291`) closes from a `Drop` impl.
  Polls are self-re-arming `after_ms_detached` chains that check
  `is_alive()`. D4's `spawn_scoped` replaces this pattern.
- **One deliberate write after unmount**:
  `ui-shared/custom_fields/saved_field.rs:119-126` flushes a draft from
  `on_scope_drop` ("Leaving the screen mid-word keeps the word"). This is
  the case D3's `All` default protects. A save must outlive its screen.

So for CrewForge, D1 on its own changes nothing: it has no `resource`.
The gain comes from giving it a primitive it will actually use instead of
its tickets. That means `resource` has to cover what `ListSource::paged`
does (D6), and the docs have to stop teaching the effect + `spawn_then`
load (G8).

### The arena

No arena scenario checks cancellation. `arena/scenarios/data-fetch`
and `server-guestbook` score the loading, error and empty states only, and
`DATA-FETCH-DESIGN.md` doesn't mention stale results or abort. So the
MCP docs' silence on cancellation (G7) has never cost a run points, and
it isn't measured.

## Recommended design

D1 does most of the work and needs no app code. D2 and D3 are small,
opt-in additions to existing APIs. D4-D6 cover streams, retries and
steering apps away from hand-rolled loads. Everything stays at the runtime and SDK level:
no new builtin (§3). Cancellation means dropping a future, and `net`
already turns a drop into a real abort on every target, so the behavior
is the same on every backend (§7) with no new per-platform code.

### D1. A resource drops its fetch when it cancels (fixes G1-G3)

`resource` races the fetcher future against its own cancel signal. When
the token fires (dep change, `refetch`, unmount), the future is
**dropped**, not left running:

```rust
// inside resource's effect, replacing `let result = fut.await;`
let result = match select(fut, cancel_for_spawn.cancelled()).await {
    Either::Left(r) => r,
    Either::Right(()) => return,   // future dropped here → net aborts
};
```

What this gives with no app change:

- every `net` request in a fetcher aborts on supersede and on unmount
  (the drop paths are already tested on desktop, web, Apple and Android).
- every non-batched `#[server]` call aborts the same way: the stub's
  future owns the `net` future (`batch.rs::send_direct`).
  `server::with_cancel` is no longer needed inside a resource.
- busy guards, sleeps and retry loops in the fetcher stop. The robot
  stops counting the request at once, so `testing.md`'s claim becomes
  true.
- `graphql::use_query`, the design recipe and every `_cancel` call site
  become correct as written.

The rule it sets: **a resource fetcher is a read, and it may be stopped
at any `.await`.** Anything that must finish belongs in a mutation
(D3) or `spawn_then`. Today no fetcher depends on running past cancel,
because nothing can use its result after cancel anyway (the stale guard
drops it).

`ResourceCancel` gains `cancelled()` (a future, like
`net::CancelToken::cancelled`) for the race and for authors who
`select!` by hand. Both kernels get the change: the world-kernel
`resource` and the legacy `runtime_shared::resource` mirror.

### D2. One cancel type, so the token passes as one argument (covers what drop can't)

Dropping covers anything the fetch future owns. It does not cover work
the future does not own: a task it spawned, a callback-based platform API,
or a request started elsewhere that this fetch should stop. For those the
token must reach `net` directly, in one argument.

Move `CancelHandle` / `CancelToken` / `Cancelled` out of `net` into a
dependency-free leaf crate, the way `test-net` and `origin-headers` are
already shared between the runtime and `net`. `net` re-exports them, so
`net::cancel_token()` keeps working. The runtime depends on the leaf, not
on `net` (§7a: the OS service stays in its SDK). Then:

- `ResourceCancel` holds a `CancelHandle`/`CancelToken` pair instead of a
  bare `Cell<bool>`. `on_cancel` callbacks stay local (`Rc`, `!Send`); the
  handle fires with them.
- `ResourceCancel::token() -> CancelToken` clones the `Arc`. No allocation
  per call and no callback registration.
- `RequestBuilder::cancel_on(impl Into<CancelToken>)`, with
  `From<&ResourceCancel> for CancelToken` in the runtime (legal: the
  runtime owns `ResourceCancel`).
- `server::with_cancel` accepts the same `impl Into<CancelToken>`.
  `with_cancel_token` stays as an alias.

Cost: one `Arc` allocation per fetch, the same order as the
`Rc<ResourceCancelInner>` it replaces, and small next to a network round
trip. A `ResourceCancel` built lazily (create the pair on the first
`token()`) is possible if the allocation ever shows up in a profile. It
isn't worth the extra state now.

### D3. `mutation` gets a named concurrency policy (fixes G4)

Keep `mutation(handler)`: its default stays today's behavior, so no app
changes meaning. Add a policy, chosen once at creation:

```rust
pub enum Concurrency {
    /// Every trigger runs to completion; only the latest writes state.
    /// Never aborts in-flight work, on a newer trigger or on unmount.
    /// The default, and the one for saves.
    All,
    /// A new trigger drops the in-flight run (its future, so its request
    /// aborts). Unmount drops it too. Filters, previews, "go to page N".
    Latest,
    /// A trigger while a run is in flight is ignored. Submit, load-more,
    /// refresh, "send".
    IgnoreWhileBusy,
    /// Triggers run one at a time, in order. Writes that must reach the
    /// server in sequence.
    Queue,
}

let save   = mutation(save_note);                                  // All
let submit = mutation(create_order).concurrency(Concurrency::IgnoreWhileBusy);
let page   = mutation(load_page).concurrency(Concurrency::Latest);
```

- **Unmount.** `Latest` drops in-flight work at unmount; the other three
  let it finish and skip the state write (today's `live` sentinel). The
  rule is: a policy that may drop work for a newer trigger may also drop
  it when nobody is left to see it. A policy that never drops never does.
  `Queue` finishes the run in flight and discards the queued triggers
  that haven't started (see open question Q3).
- **Inline callers.** `trigger` returns `bool` (whether it ran or queued).
  `run` returns `Option<Result<T, E>>`: `None` when ignored or dropped. A
  dropped `run` cannot return its value, since its future is gone.
- **Handler signature unchanged.** Dropping covers `net` and server fns.
  Work the future doesn't own uses `mutation_with_cancel(|input, cancel| …)`,
  which hands the handler the same `ResourceCancel` type as D2.
- **Robot.** Requests already count while on the network. Add
  `.named(id)` (like `Debounce::named`) to hold a busy guard from trigger
  to settle, including queued runs, so a test can wait for "the save"
  by name. An `IgnoreWhileBusy` press during a run counts as a no-op
  action, not new work.
- **`spawn_then` stays as it is.** It is the one-off tool ("run this
  once, apply the result"), and its no-cancel guarantee is right for it.
  The guides send repeated user actions to `mutation`.

`async_reducer` gets the same `concurrency` builder, since it shares the
trigger machinery.

### D4. `spawn_scoped(fut)` for loops and streams (fixes G5)

The read-side sibling of `spawn_then`: it runs a future while the
spawning scope lives and **drops it on teardown**. It anchors the same way
`spawn_then` does (`ScopeAlive::current`: build, handler or effect owner).
It returns a `Task` handle whose `abort()` also drops it. It is for raw
socket or SSE read loops, long polls and polling tasks:

```rust
spawn_scoped(async move {
    let mut es = EventSource::connect(&url).await?;
    while let Some(msg) = es.recv().await { feed.update(|f| f.push(msg?)); }
    Ok::<_, net::Error>(())
});
```

Drop closes the stream: `EventSource` and `WebSocket` close on drop on
every target. Signal writes inside are safe for the same reason
`resource`'s are: the future is dropped at teardown, so it can never
resume into a freed scope. (This is the one place a future may touch
signals after an `.await`, so the `signal-across-await` lint must learn
it. See Q4.)

### D5. Retries: a combinator, cancellable for free (G6)

A small `net::retry(policy, || request)` (count, backoff, which errors
retry) is worth having. With D1, D3 and D4, a retry loop inside any of
them is cancelled at its sleep by the drop, so it needs no cancel
plumbing of its own. This can ship later than D1-D4. See Q5.

### D6. Steer loads to `resource`, and make it fit paged lists (G8)

- The docs' reload shape (effect + `spawn_then`) becomes `resource` +
  `refetch()` in `server-functions.md`, the reactivity guide and the
  catalog. `spawn_then` stays the tool for one-off follow-ups.
- A lint, `load-in-effect`, flags `spawn_then` / `spawn_detached` called
  from an `effect!` body that reads signals. Its fix is `resource`.
- `resource` gains what CrewForge's `ListSource::paged` needed and had to
  build: **keep the old rows while the next page loads, and append a
  page** (`resource_paged(deps, |deps, page, cancel| …)` with
  `.load_more()`, which ignores a call while one is pending). Built on D1,
  it supersedes and unmount-cancels with no tickets. This is the largest
  item and can land after D1-D4. See Q6.

### Which tool for which request

| Request | Tool | Cancels on |
| --- | --- | --- |
| Data a screen shows, keyed on state (list, detail, search) | `resource` | dep change, `refetch`, unmount |
| A user action that writes (save, delete, upload) | `mutation` (`All` or `Queue`) | never |
| A user action whose earlier run is now useless (filter, preview, page jump) | `mutation` + `Latest` | newer trigger, unmount |
| A user action that must not run twice (submit, load-more, refresh) | `mutation` + `IgnoreWhileBusy` | never (the extra press is ignored) |
| A one-off follow-up from a handler | `spawn_then` | never (the result is skipped after unmount) |
| A stream, poll or loop | `use_socket` / `use_sse`, else `spawn_scoped` | unmount, `Task::abort` |

## Before and after

### 1. A resource that calls `net` directly

```rust
// before: three lines of wiring that no call site writes
let user = resource(id, move |id, cancel| async move {
    let (handle, token) = net::cancel_token();
    cancel.on_cancel(move || handle.cancel());
    client.get(format!("/users/{id}")).cancel_on(token).send().await?.json().await
});

// after (D1): nothing to wire. Dep change and unmount drop the future,
// and the drop aborts the request.
let user = resource(id, move |id, _| async move {
    client.get(format!("/users/{id}")).send().await?.json().await
});
```

### 2. Search as you type (latest wins)

```rust
// before: each keystroke's request runs to the end, and the robot waits for all of them
let results = resource(query, move |q, cancel| async move {
    server::with_cancel(cancel, search(q)).await
});

// after: debounce the input, then let the resource drop superseded fetches
let typed = signal(String::new());
let query = signal(String::new());
let settle = Debounce::new(SEARCH_DEBOUNCE_MS, move || query.set(typed.peek()));
let results = resource(query, move |q, _| search(q));
// Field(value = typed, on_change = move |v| { typed.set(v); settle.trigger(); })
```

### 3. Leaving a screen mid-load

```rust
// before: the token fires, but the request runs to completion and the
// robot counts it until the server answers
let report = resource(month, move |m, _cancel| load_report(m));

// after: same code; unmount drops the fetch and aborts the request
let report = resource(month, move |m, _| load_report(m));
```

### 4. Submit and load-more (must not run twice)

```rust
// before: a busy flag, plus hoping every path to the action checks it
let busy = signal(false);
let submit = move || {
    if busy.peek() { return; }
    busy.set(true);
    spawn_then(create_order(form.peek()), move |r| { busy.set(false); result.set(Some(r)); });
};

// after
let submit = mutation(create_order).concurrency(Concurrency::IgnoreWhileBusy).named("order-submit");
// Button(loading = rx!(submit.loading()), on_click = move || { submit.trigger(form.peek()); })
let more = mutation(load_page).concurrency(Concurrency::IgnoreWhileBusy);
```

### 5. Saves that must never be cut off, in order

```rust
// before: spawn_then per change; two quick toggles can land out of order
spawn_then(set_done(id, done), move |_| {});

// after: the default never cancels; Queue adds ordering
let save = mutation(move |(id, done)| set_done(id, done)).concurrency(Concurrency::Queue);
save.trigger((id, done));
```

## Tests this needs (when built)

- `regression_cancelled_fetch_future_is_dropped`: a fetcher holding a
  drop sentinel; a dep change drops it before its gate completes. Also
  the unmount case. Both kernels.
- `regression_superseded_fetch_leaves_robot_in_flight`: with a held
  `test_net` request, a dep change releases the in-flight count without
  the test releasing the request.
- A `net` integration test: a resource-shaped drop over the real
  transport aborts the exchange (the existing drop regressions cover
  each arm; this pins the composition).
- A mutation policy matrix: `All` / `Latest` / `IgnoreWhileBusy` /
  `Queue`, each × (newer trigger, unmount), asserting run counts,
  drops and state.
- `spawn_scoped`: dropped at teardown for each anchor (build, handler,
  effect re-run), mirroring `scoped_spawn.rs`'s anchoring regressions.
- Docs: the resource and server-fn guides, `testing.md`, the
  `collection_states` recipe and `states.md` skill, `list_states.rs`'s
  doc example (G1's arity bug), and the catalog entries for `resource` and
  `mutation`. Add an arena rubric item on the data-fetch scenario: a
  superseded search does not stay on the network.

## Open questions for Nicho

Each question has a recommendation.

**Q1. May a resource fetcher be stopped at any `.await` (D1)?** This
makes cancellation the default with no app code, but a fetcher that
writes a cache after its request would lose that write when cancelled.
*Recommend yes.* A fetcher is a read. Its result is already thrown away
after cancel, so only side effects inside it could be lost, and those
belong in a mutation. Document the rule on `resource`.

**Q2. Should the cancel token move to a leaf crate shared by `net` and the
runtime (D2), or stay two types with a `.token()` bridge in the runtime
only?** The leaf crate is the only way to get one type without the runtime
depending on `net`. *Recommend the leaf crate*, re-exported from `net` so
nothing breaks. It is the `test-net` / `origin-headers` pattern again.
Naming it is part of the go: `cancel`? (no `idealyst-` prefix).

**Q3. Policy names and unmount rules (D3).** `All` / `Latest` /
`IgnoreWhileBusy` / `Queue`, with "only `Latest` drops at unmount". When
`Queue` unmounts, queued runs that haven't started are dropped and the
one running finishes. *Recommend as written.* For `Queue`, the
alternative is "finish the whole queue". That is safer for saves, but it
makes requests the user can't see anymore. Pick one; I lean to dropping
unstarted runs, because a save triggered from a screen that's gone has
no UI left to report its failure.

**Q4. `spawn_scoped` (D4) lets a future write signals after an `.await`,
which the `signal-across-await` lint forbids today.** It is safe there
because the future is dropped at teardown. *Recommend shipping it*, with
the lint taught that a `spawn_scoped` body is exempt. The alternative,
"read loops call `spawn_then` per message", fights the shape of a stream.

**Q5. Retries (D5): `net::retry` now, or later?** *Recommend later*,
after D1-D3. With drop-based cancellation, a retry loop needs no
cancellation of its own, so it doesn't block anything. CrewForge's
backoffs are all stream reconnects, which `use_sse` / `spawn_scoped`
would want first (a reconnect option on `use_sse` may be the better
first step).

**Q6. A paged `resource` (D6): in this effort or a separate one?**
CrewForge's `ListSource::paged` (32 files) is the clearest case for it,
and without it CrewForge keeps its tickets. *Recommend a separate item
after D1-D3*, designed with CrewForge's list screens open. idea-ui's
virtualized lists are the other consumer.

**Q7. Default policy for `mutation`.** Keeping `All` changes no app's
behavior, but a new author's submit button can still double-fire unless
they choose `IgnoreWhileBusy`. *Recommend keeping `All`* (no write is ever dropped or
cut off under it), and having
`Button(loading = m.loading())` plus the guide's table make the choice
visible. Minor-version change (additive).

**Q8. Who carries it into CrewForge?** The framework part is D1-D4 here.
Moving CrewForge's ~25 tickets and ~11 debounces onto it is consumer
work. Per the framework-scope rule, nothing would be built in
crewforge-rs unasked. *Recommend* a CrewForge issue listing the sites
above once D1-D3 ship.
