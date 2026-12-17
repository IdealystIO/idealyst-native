# Migrating to request cancellation

A request that only feeds the screen now stops when nothing can use its
answer, with no code in the app: a `resource` drops its fetch when its
inputs change, when `refetch()` runs, or when its screen closes, and
dropping the fetch aborts its `net` request or `#[server]` call on every
target. User actions get a named policy for what a second trigger does
(`mutation(…).concurrency(…)`), and loops and streams get `spawn_scoped`,
which stops them when their screen closes.

Nothing here is a breaking change. Existing `resource`, `mutation`,
`async_reducer`, `spawn_then` and `server::with_cancel` code compiles and
behaves as before, with one exception, which is the point of the change: a
superseded or orphaned `resource` fetch now stops at its next `.await`
instead of running to the end. This guide shows, for each shape apps write
today, what to change and why.

## What changed

| Piece | Now |
| --- | --- |
| `resource(deps, fetcher)` | Drops the in-flight fetch future on dep change, `refetch()` and unmount. The request inside it aborts. |
| `ResourceCancel` | Holds the shared `cancel::CancelToken`. `cancel.token()`, `cancel.cancelled()`, and `From<&ResourceCancel> for CancelToken`, so `.cancel_on(&cancel)` and `server::with_cancel(&cancel, …)` take it in one argument. |
| `net::cancel_token`, `CancelHandle`, `CancelToken`, `Cancelled` | Moved to the dependency-free `cancel` crate; `net` re-exports them unchanged. New: `CancelToken::run_until_cancelled(fut)`, `CancelHandle::token()`. |
| `RequestBuilder::cancel_on` | Takes `impl Into<CancelToken>`. |
| `server::with_cancel` | Takes `impl Into<CancelToken>` (a token, or a `ResourceCancel` by value or reference). `with_cancel_token` is unchanged. |
| `mutation(handler)` / `async_reducer(…)` | `.concurrency(Concurrency::…)`, `.named(id)`, `try_trigger` (returns whether it ran or queued) and `try_run` (returns `None` when ignored or dropped). |
| `mutation_with_cancel(handler)` | A mutation whose handler gets the run's `ResourceCancel`. |
| `spawn_scoped(fut)` → `ScopedTask` | Runs a future while its scope lives and drops it when the scope ends; `ScopedTask::abort()` stops it early. |
| `load-in-effect` lint (warn) | Flags a load spawned from an effect that reads signals. |

## The rule a resource fetcher now follows

**A fetcher is a read, and it may be stopped at any `.await`.** When its
inputs change, `refetch()` runs or its screen closes, the fetch future is
dropped. Anything in the fetcher after that `.await` does not run.

So a fetcher must not write. A cache write after the request, a save, an
"also mark as read" call: move it into a `mutation` (whose default policy
never drops a run) or into `spawn_then` from the place that triggers it.
A fetcher whose result was going to be thrown away (the stale-result guard
already discarded it) loses nothing.

## Which tool for which request

| Request | Tool | Stops on |
| --- | --- | --- |
| Data a screen shows, keyed on state (list, detail, search) | `resource` | dep change, `refetch()`, unmount |
| A user action that writes (save, delete, upload) | `mutation` (default `All`, or `Queue` for order) | never |
| A user action whose earlier run is now useless (filter, preview, go to page N) | `mutation(…).concurrency(Concurrency::Latest)` | a newer trigger, unmount |
| A user action that must not run twice (submit, load more, refresh, send) | `mutation(…).concurrency(Concurrency::IgnoreWhileBusy)` | never (an extra trigger is ignored) |
| A one-off follow-up from a handler | `spawn_then` | never (the result is skipped after unmount) |
| A stream, poll or loop | `use_socket` / `use_sse`, else `spawn_scoped` | unmount, `ScopedTask::abort()` |

## Before and after

### A resource that calls `net` directly

Before, a fetcher had to wire its token into the request by hand, and in
practice none did:

```rust
let user = resource(id, move |id, cancel| async move {
    let (handle, token) = net::cancel_token();
    cancel.on_cancel(move || handle.cancel());
    client.get(format!("/users/{id}")).cancel_on(token).send().await?.json().await
});
```

Now dropping the fetch aborts the request. Delete the wiring:

```rust
let user = resource(id, move |id, _| async move {
    client.get(format!("/users/{id}")).send().await?.json().await
});
```

The old code still compiles and still works. The three lines are now dead
weight.

### A resource that calls a server function

```rust
// before: bridged by hand
let results = resource(query, move |q, cancel| async move {
    server::with_cancel(cancel, search(q)).await
});

// after: the drop aborts the call
let results = resource(query, move |q, _| search(q));
```

`server::with_cancel` still compiles with a `ResourceCancel`. Keep it only
for a call the fetch future does not own (see "Work the future doesn't
own" below). Calls inside a `server::batch` scope share one HTTP request,
so dropping one does not stop that request: the call goes out with its
batch and its answer is discarded.

### Leaving a screen mid-load

```rust
let report = resource(month, move |m, _| load_report(m));
```

No change. Before, unmount fired the token but the request ran until the
server answered, and the robot counted it as in flight the whole time.
Now unmount drops it.

### The `effect!` + `spawn_then` load

This is the shape `docs/server-functions.md` used to teach for loads and
reloads. It has no "latest wins": each re-run starts another request,
nothing cancels the one already out, and both callbacks run, so an older
answer can land last and overwrite a newer one.

```rust
// before
let reload = signal(0u32);
let rows = signal(Vec::<Row>::new());
let error = signal(None::<String>);
effect!({
    let _ = reload.get();
    let f = filter.get();
    spawn_then(list_rows(f), move |r| match r {
        Ok(v) => rows.set(v),
        Err(e) => error.set(Some(e.to_string())),
    });
});
// Reload button: reload.update(|n| n + 1)
```

```rust
// after
let rows = resource(filter, move |f, _| list_rows(f));
// rows.data(), rows.error(), rows.loading()
// Reload button: rows.refetch()
```

The resource keeps the previous rows while the next ones load, clears the
error when a fetch starts, writes only the latest answer, and drops the
superseded request. The `load-in-effect` lint flags the old shape (as a
warning). An effect that reads no signal runs once and is not flagged.

### Hand-rolled latest-wins (a ticket counter)

```rust
// before
let seq = Rc::new(Cell::new(0u64));
let on_change = move |q: String| {
    let mine = seq.get() + 1;
    seq.set(mine);
    let seq = seq.clone();
    spawn_then(search(q), move |r| {
        if seq.get() == mine {
            results.set(r);
        }
    });
};
```

If the trigger is a signal (the query a field writes), this is a resource:

```rust
// after
let results = resource(query, move |q, _| search(q));
```

If the trigger is a press (jump to page N, apply this filter, preview this
change), use a `Latest` mutation. A newer trigger drops the run in flight,
which aborts its request:

```rust
// after
let page = mutation(load_page).concurrency(Concurrency::Latest);
// on_click = move || page.trigger(n)
// page.data(), page.loading()
```

### Search as you type

```rust
// before: each keystroke's request runs to the end
let results = resource(query, move |q, cancel| async move {
    server::with_cancel(cancel, search(q)).await
});
// Field(value = query, on_change = move |v| query.set(v))
```

```rust
// after: debounce the input; the resource drops superseded fetches
let typed = signal(String::new());
let query = signal(String::new());
let settle = Debounce::new(SEARCH_DEBOUNCE_MS, move || query.set(typed.peek()));
let results = resource(query, move |q, _| search(q));
// Field(value = typed, on_change = move |v| { typed.set(v); settle.trigger(); })
```

`Debounce` counts as pending work for the robot while a run is armed, so a
test's settle waits for it.

### A busy flag against double submit

```rust
// before: a flag, and every path to the action has to check it
let busy = signal(false);
let submit = move || {
    if busy.peek() {
        return;
    }
    busy.set(true);
    spawn_then(create_order(form.peek()), move |r| {
        busy.set(false);
        result.set(Some(r));
    });
};
```

```rust
// after
let submit = mutation(create_order)
    .concurrency(Concurrency::IgnoreWhileBusy)
    .named("order-submit");
// Button(label = "Place order", loading = rx!(submit.loading()),
//        on_click = move || submit.trigger(form.peek()))
// submit.data(), submit.error()
```

A trigger that arrives while a run is in flight is ignored, from any path:
the button, a keyboard shortcut, a second button, a robot call.
`try_trigger` returns `false` for an ignored trigger. The run in flight is
never cut off, at a second press or at unmount. `.named(id)` lets a test
wait for it: `app.wait_settled(&["order-submit"])`. Load more and refresh
are the same shape.

### Saves that must arrive in order

```rust
// before: two quick toggles can land out of order
spawn_then(set_done(id, done), move |_| {});
```

```rust
// after
let save = mutation(move |(id, done)| set_done(id, done)).concurrency(Concurrency::Queue);
save.trigger((id, done));
```

`Queue` runs one at a time, in order, and each run writes its result as it
settles (`loading` stays on while more wait). At unmount the run on the
network finishes and the queued ones never start. A save that must run
even after its screen closes stays on the default `All` (each trigger runs
to completion, at unmount too), or on `spawn_then`.

### A follow-up after an action

`spawn_then` keeps its job: run this once, then apply the result.

```rust
spawn_then(export_report(id), move |r| toast.set(Some(r)));
```

When the follow-up belongs to a mutation, `run` / `try_run` return the
result inline:

```rust
let create = mutation(create_note).concurrency(Concurrency::IgnoreWhileBusy);
let on_save = move || {
    let create = create.clone();
    spawn_then(create.try_run(draft.peek()), move |r| {
        if let Some(Ok(note)) = r {
            nav.push(Route::Note(note.id));
        }
    });
};
```

`try_run` is `None` when the policy ignored or dropped the run. `run` keeps
its old signature (`Result<T, E>`). Under `All` it always resolves; under
another policy, when its run is ignored, dropped or never started, it
never resolves, so a follow-up chained on it does not run.

### A raw stream, long poll or polling loop

```rust
// before: a liveness flag checked by hand, a close on scope drop
let alive = Rc::new(Cell::new(true));
on_scope_drop({ let alive = alive.clone(); move || alive.set(false) });
spawn_detached(async move {
    let mut events = EventSource::connect(&url).await.unwrap();
    while let Some(msg) = events.recv().await {
        if !alive.get() { break; }
        // ...
    }
});
```

```rust
// after
spawn_scoped(async move {
    let mut events = EventSource::connect(&url).await?;
    while let Some(msg) = events.recv().await {
        feed.update(|f| f.push(msg?));
    }
    Ok::<_, net::Error>(())
});
```

The future is dropped when its scope ends (a component's unmount, the
handler's node going away, or the re-run of the effect that started it),
so the `EventSource` closes. It is never polled again after that, which
makes the signal write after the `.await` safe; the
`signal-across-await` lint does not scan `spawn_scoped` bodies. Use
`use_sse` / `use_socket` when they fit; `spawn_scoped` is for the loops
they don't cover. Never put a save in it.

### Work the future doesn't own

Dropping a future stops what the future owns. A request sent from a task
the fetch spawned is not owned by it; give it the token, which converts
from the `ResourceCancel` in one argument:

```rust
let r = resource(id, move |id, cancel| {
    let client = client.clone();
    // A warm-up request on its own task: the fetch future doesn't own it.
    let token = cancel.token();
    let warm = client.clone();
    spawn_detached(async move {
        let _ = warm.post(format!("/rows/{id}/warm")).cancel_on(token).send().await;
    });
    async move { client.get(format!("/rows/{id}")).send().await?.json().await }
});
```

For a callback-based API, register what stops it with
`cancel.on_cancel(move || …)`; to race some other future against the
cancel by hand, await `cancel.cancelled()`.

A mutation's handler gets the same token through `mutation_with_cancel`.
It fires when the policy drops the run (`Latest`: a newer trigger,
unmount, `reset`).

## In tests

- A superseded fetch leaves the robot's in-flight list at once, so a
  `wait_settled` no longer sits out requests whose answers were going to be
  discarded.
- A `robot::busy(id)` guard held in a fetcher is released when the fetch is
  dropped.
- `mutation(…).named(id)` is pending work from the trigger until its runs
  (queued ones included) settle: `app.wait_settled(&["order-submit"])`.
