+++
# generated from crates/docs/core/src/pages by `cargo run -p docs-build -- export`
title = "Reactivity In Depth"
order = 32
tags = ["core", "reactivity", "advanced", "patterns"]
+++

# Reactivity in depth

How an update runs, tools you'll need less often, and what each error means.

[[reactivity]], [[reactivity]] and
[[reactivity]] are enough for most apps. Come here when you want to know more about how
they work, or when something isn't updating as you expect.

## Errors and what to do

> Start with `idealyst lint`. It finds most of these before you run the app.

| What you see | What happened | What to do |
|---|---|---|
| `idealyst[created-outside-build]` | You created a signal, memo or effect, or called `inject`, in a plain handler, a timer or a task | Wrap the handler in [[reactivity]], or create the signal in the component's body |
| `idealyst[stale-signal-handle]` | You used a signal after its component was removed | Use `spawn_then` when you wait for something. If the value should outlive the component, create it further up |
| `idealyst[staged-read]` in the log | You called `get` right after `set` | Use `update`, or keep the new value in a `let` |
| `on_cleanup called outside an effect` | You called `on_cleanup` in a component's body | Use `on_scope_drop` |
| `flush did not settle` | An effect keeps triggering itself, or two effects trigger each other | Read the signal with `peek` in one of them |
| `RefCell already borrowed` | You wrote to a signal inside `some_ref.with(…)` | Return the value from `with`, then write it |
| Part of the screen doesn't update | A signal was read once, into a `let` | Use a `memo`, or read the signal in the condition itself |
| The web page freezes | A future wakes itself every time it's polled | Wake it from the event it's waiting for |

Writing to a signal after the whole app has closed does nothing. Reading one panics.

## How an update runs

When you write to a signal, idealyst holds on to the new value until the handler, timer or
task that wrote it returns. Reads give you the old value until then. After that:

1. All the new values are stored. A signal that ends up with the value it started with
   doesn't cause any updates, even if it changed in between.
2. Memos that read a changed signal are recomputed. If one memo reads another, they run in the
   right order.
3. Effects run, and text, props, branches and lists update. Each one runs once, even if several
   of its signals changed.
4. If any of those wrote to a signal, the steps repeat from the start.

This means you don't need a `batch` function, because all the writes in one handler are already
applied together. `set_always` and `touch` cause an update even when the value is the same.

In async code, an `.await` counts as returning. Values you wrote before it are applied while you
wait, and by the time the code continues, other values may have changed too.

## Compare values your own way

A memo updates what reads it when its result is no longer equal to the last one. To decide for
yourself what counts as equal, use `memo_with`. Here, small changes are ignored:

```rust
use idealyst::{memo_with, ReadSignal, Signal};

/// Follows `width`, and ignores changes of less than a pixel.
pub fn steady(width: Signal<f32>) -> ReadSignal<f32> {
    memo_with(|before: &f32, now: &f32| (before - now).abs() < 1.0, move || width.get())
}
```

The type still has to implement `PartialEq`, as it does for every signal. If it comes from
another crate and doesn't, wrap it in `ByIdentity`, which treats two values as equal when they
are the same object in memory. Use `ByIdentityArc` for an `Arc`.

```rust
use std::rc::Rc;

use idealyst::{signal, ByIdentity, Signal};

/// From another crate, and it can't be compared.
pub struct Session;

/// Two are equal only when they are the same session.
pub fn session(open: Rc<Session>) -> Signal<ByIdentity<Session>> {
    signal(ByIdentity::from_ptr(open))
}
```

## Share a value without passing it down

When many components need the same value, such as the signed-in user, passing it through every
layer gets tedious. Call `provide` in a component near the top, and `inject` in any component
below it.

```rust
use idealyst::{component, inject, provide, signal, ui, Element, Signal};

use crate::examples::look::LookStyles;

/// What is provided is found by its type, so it gets a type of its own.
#[derive(Clone, Copy)]
struct ReaderName(Signal<String>);

/// Far down the tree, with nothing passed to it.
#[component]
fn Badge() -> Element {
    let name = inject::<ReaderName>().expect("Profile provides it").0;
    ui! { text { "Signed in as {name}" } }
}

/// Provides the name to everything it builds.
#[component]
pub fn Profile() -> Element {
    let name = signal("Ada".to_string());
    provide(ReaderName(name));

    ui! {
        view(style = LookStyles::column()) {
            Badge()
            button(label = "Switch", style = LookStyles::button(), on_click = move || {
                name.update(|n| if n == "Ada" { "Grace".into() } else { "Ada".into() })
            })
        }
    }
}
```

`inject` looks the value up by its type and returns the nearest one, or `None`. That's why the
name above has a type of its own: if you provided two plain `String`s, the second would hide
the first.

Only components built inside the provider can find the value. A dialog that is built at the top
of the app doesn't see what a screen provides. The value is removed along with the component that
provided it.

Call `inject` in the component's body, and use the result in your handlers. Inside a handler,
`inject` returns whichever value was provided last anywhere in the app, which may not be the one
you want.

To share something with the entire app, create it inside `unscope`, so that it doesn't belong to
any one component:

```rust
use idealyst::{inject, provide, signal, unscope, Signal};

/// How many messages wait to be read, anywhere in the app.
#[derive(Clone, Copy)]
pub struct Unread(pub Signal<u32>);

/// The app's one count. Whichever component asks first makes it, and it stays
/// when that component goes.
pub fn unread() -> Unread {
    inject::<Unread>().unwrap_or_else(|| {
        unscope(|| {
            let unread = Unread(signal(0));
            provide(unread);
            unread
        })
    })
}
```

## Keep every change in one place

When a value can change in many ways, it helps to describe them all in one function. `reducer`
takes a starting state and a function that receives the state and an action, and returns the new
state. It gives you a signal to read and a function to send actions with.

```rust
use idealyst::{component, reducer, ui, Element};

use crate::examples::look::LookStyles;

#[derive(Clone, PartialEq)]
struct Cart {
    count: u32,
}

enum Change {
    Add(u32),
    Empty,
}

/// Every change to a cart, in one place.
fn next(cart: &Cart, change: Change) -> Cart {
    match change {
        Change::Add(more) => Cart { count: cart.count + more },
        Change::Empty => Cart { count: 0 },
    }
}

/// Changes a cart by saying what happened.
#[component]
pub fn CartButtons() -> Element {
    let (cart, dispatch) = reducer(Cart { count: 0 }, next);
    let dispatch = std::rc::Rc::new(dispatch);
    let empty = dispatch.clone();

    ui! {
        view(style = LookStyles::column()) {
            text { move || format!("{} in the cart", cart.with(|c| c.count)) }
            view(style = LookStyles::row()) {
                button(
                    label = "Add three",
                    on_click = move || dispatch(Change::Add(3)),
                    style = LookStyles::button(),
                )
                button(
                    label = "Empty",
                    on_click = move || empty(Change::Empty),
                    style = LookStyles::button(),
                )
            }
        }
    }
}
```

If one handler sends two actions, the second one starts from the result of the first. Every
action causes an update, even if the state stays the same.

`async_reducer` does the same for work that takes time. You give it a signal, a function that
does the work, and a function that adds the result to the signal's value.

```rust
use idealyst::{async_reducer, component, signal, ui, Element};

use crate::examples::look::LookStyles;
use crate::examples::server;

/// Adds each answer to a list the component already has.
#[component]
pub fn LoadMore() -> Element {
    let people = signal(Vec::<&'static str>::new());
    let more = async_reducer(people, server::find_people, |now: &mut Vec<_>, found| {
        now.extend(found)
    });
    let status = more.clone();

    ui! {
        view(style = LookStyles::column()) {
            text { move || people.with(|p| p.join(", ")) }
            button(
                label = move || if status.is_loading() { "Loading…" } else { "Load more" },
                on_click = move || more.trigger("a".into()),
                style = LookStyles::button(),
            )
        }
    }
}
```

It accepts the same [[reactivity]] policies as a mutation.

## How props work

When you declare a prop as `label: String`, your component receives a `Reactive<String>`. It holds
either a fixed value or one that changes, depending on what the caller passed. Call `get` to read
it. Like a signal, it belongs to a component and is freed with it.

`LiveValue<T>` is similar, but doesn't belong to a component, so you can create one in a handler
or store it in a signal. Use it for props inside your own data, such as the options of a select.
`rx!(…)` creates one, and it converts to a `Reactive` when you pass it to a prop.

- To handle fixed and changing values differently, match on `prop.live()`. It returns
  `LiveValue::Static(value)` or `LiveValue::Dynamic(read)`.
- In a component, `if`, `if let` and `match` in `ui!` update when a prop changes. In a plain
  function, or for a field such as `props.size`, call `get` yourself: `match size.get() { … }`.
- `for` updates when a `Vec` prop changes only if you declare it `#[prop(reactive)]`.
- Don't create a `Reactive` in an effect. Each run would add one that is never freed while the
  app is open. The `reactive-in-effect` lint warns you about this.

You may also come across `derived(…)`. It isn't for props: it chooses a stylesheet's variant from
a signal.

## How if and match work in ui!

`ui!` turns an `if` into a call to `when`, and a `match` into a call to `switch`. You could call
those yourself, but the `prefer-ui-control-flow` lint will ask you not to, because `ui!` also works
out whether the condition can change:

- A condition can change if it reads a signal or calls a function. A literal, a plain `bool` or a
  comparison without a call is checked once. Calls to `.clone()` and `.as_ref()` don't count.
- When a condition becomes false, the branch is removed before anything inside it updates. In
  `if user.get().is_some() { text { move || user.get().unwrap().name } }`, the `unwrap` is safe,
  because the text is gone before it could see `None`.
- If a branch contains several elements, they're added directly to the parent. If you want a box
  around them, add a `view`.
- Calling `touch()` on a signal doesn't rebuild a `match` on it, because the value is the same. To
  force a rebuild, match on a pair that includes a counter, and increase the counter.

## Cancel work that runs elsewhere

When idealyst cancels a resource or a mutation, it drops the future. Requests made with `net` and
calls to server functions inside it stop too. Other work might carry on, for example a job you
handed to the platform with a callback. To stop that as well, use the cancel token.

```rust
use idealyst::{mutation_with_cancel, Concurrency, Mutation};

use crate::examples::server;

/// Draws a preview. A newer one stops the one before it.
pub fn preview(stop_drawing: fn()) -> Mutation<String, Vec<&'static str>, String> {
    mutation_with_cancel(move |name: String, cancel| {
        // For work this future doesn't own, such as a platform call.
        cancel.on_cancel(stop_drawing);
        server::find_people(name)
    })
    .concurrency(Concurrency::Latest)
}
```

A resource passes the token to your function as the second argument. For a mutation, use
`mutation_with_cancel`. You can run a closure on cancellation with `cancel.on_cancel(…)`, wait for
it with `cancel.cancelled().await`, or attach a request to it with
`client.get(url).cancel_on(&cancel)`.

## When a result never arrives

`spawn_then` ties its closure to the button or other control whose handler called it. If that
control is removed while you wait, the closure doesn't run. This can catch you out when the handler
itself removes the control, as it does here by replacing the button with "Saving…". With
`spawn_then`, that text would stay forever.

To tie the closure to the component instead, get its `ScopeAlive` in the body and pass it to
`spawn_then_in`:

```rust
use idealyst::{component, handle, signal, spawn_then_in, ui, Element, ScopeAlive};

use crate::examples::look::LookStyles;
use crate::examples::server;

/// Its handler replaces the very button that was pressed.
#[component]
pub fn SaveButton() -> Element {
    let busy = signal(false);
    let alive = ScopeAlive::current();

    let save = handle(move || {
        busy.set(true);
        spawn_then_in(&alive, server::place_order("tea".into()), move |_| busy.set(false));
    });

    ui! {
        view(style = LookStyles::column()) {
            if busy {
                text { "Saving…" }
            } else {
                button(
                    label = "Save",
                    on_click = save.clone(),
                    style = LookStyles::button(),
                )
            }
        }
    }
}
```

idea-ui's `Button` does this for you. The `spawn-then-handler-anchor` lint finds places where you
need it.

A button that closes its own dialog or menu isn't a problem. The closure runs as long as whatever
opened the dialog is still there. If you build your own overlay from the basic elements, call
`mark_overlay()` in its body to get the same behavior.

For work that must finish even if the person leaves the screen, such as an upload, use
`spawn_detached`, and don't write to any signals in it.
