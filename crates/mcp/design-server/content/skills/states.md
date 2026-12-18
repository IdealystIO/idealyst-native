+++
title = "Loading, empty, error and success states"
summary = "The five states of a data screen and the states of an action. A list's loading, error-with-retry, empty and no-results states come from idea-ui-layout's ListStates; the rest from idea-ui (Skeleton, Spinner, Alert, Toast), driven from resource/mutation."
when = "Any screen that loads data or any action that can be slow or fail."
order = 50
tags = ["states", "loading", "empty", "error", "retry", "no results", "list", "ListStates", "skeleton", "toast", "resource", "feedback"]
+++
# Loading, empty, error and success states

## Data screens: five states

**A list or table: use `idea_ui_layout::ListStates`.** It draws the
loading, error (with retry), first-run empty and no-results states in
the room the rows stand in, in the screen's own words. Don't hand-build
them; the `collection_states` recipe is the whole screen.

| State | Show | Built by |
| --- | --- | --- |
| loading (first load) | a table: its header row with one spinner under it; a list without a header: placeholder rows in the data's shape | `ListStates(loading_mode = ListLoading::Spinner)` for a table; `ListStates(loading = …)` with `Skeleton` rows otherwise (a centred spinner when neither is set) |
| refreshing (data already shown) | keep the data; a small inline indicator | `Spinner(size = Small)` by the title, or `Progress(Indeterminate)` at the top |
| error | what failed + retry, where the data would be | `ListStates(failed_title, on_retry, retry_label)`; off a list, `Alert(tone = Danger, variant = Soft, action = Retry)` |
| empty — first run | what belongs here + the action that adds it | `ListStates(blank = Blank::new(…).action(…))` |
| empty — no results | which filter/search matched nothing + "Clear" | `ListStates(no_match, no_match_action)`, told apart by `narrowed` |
| data | the content | `ListStates(rows = …)` |

- **The frame stays put.** Header, actions, search and filters render in
  every state; only the region below them changes, so nothing jumps.
- **Never a full-screen spinner** for content. A table's first-load
  spinner sits under its header row, inside the frame; elsewhere a
  skeleton says "this is coming, shaped like this".
- **Errors are inline, not toasts.** A toast disappears before it's read;
  a failed load must stay visible with a retry.
- **First-run empty ≠ no results.** Telling a user with 400 customers
  "No customers yet — add one!" because their search missed is a bug.

## Driving it from `resource`

```rust
let customers = resource(query, move |q, _cancel| api::customers(q));
ui! {
    ListStates(
        phase = rx!(ListPhase::of(customers.loading(), customers.error())),
        is_empty = rx!(customers.data().is_none_or(|rows| rows.is_empty())),
        narrowed = rx!(!query.get().is_empty()),
        blank = Blank::new("No customers yet").action(Action::new("Add customer", add.clone())),
        no_match = rx!(format!("No customers match “{}”.", query.get())),
        no_match_action = Some(Action::new("Clear search", clear.clone())),
        failed_title = "Couldn't load customers".to_string(),
        on_retry = Some(Rc::new(move || customers.refetch())),
        retry_label = "Try again".to_string(),
        rows = move || ui! { List { for c in customers.data().unwrap_or_default(), key = c.id { … } } },
    )
}
```

- When `query` changes, `refetch()` runs or the screen closes, the resource
  drops the fetch in flight, which aborts its request.
- `ListPhase::of(loading, error)` maps a `resource` onto the phase.
- `narrowed` is what tells first-run empty from no results: whether any
  search or filter is on.
- Every line (`Blank::new`, `no_match`, `failed_title`) takes a signal or
  `rx!`, so it can name the team or quote the search.
- `rows` is built when the list goes from no rows to some; keep the rows
  inside it reactive (`for …, key = …`).
- Retry is `customers.refetch()`.
- Off a list (a dashboard tile, a detail page), `match` on
  `customers.network_state()` inside `ui!` and draw `Alert` /
  `Skeleton` yourself.

## Actions: four states

| State | Show |
| --- | --- |
| idle | the button |
| pending | `Button(loading = true)` — same size, spinner inside, no double-submit |
| succeeded | navigate to the result, or a success toast for in-place changes |
| failed | inline error next to what failed; keep the user's input |

- **Toasts** (`push_toast(msg, tone)`) are for confirmations that need no
  action: "Profile saved", "Link copied". One `ToastHost` per app, mounted
  at the root (in the shell). `BottomCenter` on phones is thumb-visible.
  Set the look once on the host, never per call: `ToastHost(variant =
  Some(ToastVariant::Inverse))` is the snackbar look (dark surface, the
  tone on the icon only); `ToastStyles::restyle` changes toasts without
  touching Alerts; `ToastHost(render = …)` draws them your own way.
- **Undo beats confirm** for reversible actions (archive, remove from a
  list): do it, toast "Archived — Undo" with
  `Toast::new("Archived").action_button("Undo", undo).push()`. Confirm only what can't be undone
  (read_design_skill("overlays")).
- **Optimistic updates** only when the failure path is designed: roll
  back and say so.

## Long work

- Known progress → `Progress(value = …)` with a label ("3 of 12 uploaded").
- Unknown duration over ~1s → `Progress(mode = Indeterminate)` or a
  spinner with what's happening ("Importing customers…").
- Work that outlives the screen → let the user leave; notify when done.
