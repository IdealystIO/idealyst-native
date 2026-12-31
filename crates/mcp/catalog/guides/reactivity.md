+++
# generated from crates/docs/core/src/pages by `cargo run -p docs-build -- export`
title = "Reactivity: Signals, Effects, Bindings"
order = 30
tags = ["core", "reactivity"]
+++

# Signals

A signal holds a value. Whatever reads it updates when it changes.

## Make a signal

`signal(value)` makes one. Make it in the component's body, read it in `ui!`, and write
to it in a handler.

```rust
use idealyst::{component, signal, ui, Element};

use crate::examples::look::LookStyles;

/// Counts its own presses.
#[component]
pub fn Counter() -> Element {
    let count = signal(0);

    ui! {
        view(style = LookStyles::row()) {
            button(
                label = "Add one",
                on_click = move || count.update(|n| n + 1),
                style = LookStyles::button(),
            )
            text { "Pressed {count} times" }
        }
    }
}
```

A component's body runs once, when the component is built. A press doesn't run it
again: it changes `count`, and the one text that shows `count` updates.

A `Signal<T>` is a small handle to the value, and it is `Copy`. Move it into as many
closures as you like, with no `.clone()`.

## What updates

A signal knows what read it. A write runs those readers again, and nothing else: not
the component, its parent or the rest of the screen.

A handler writes to the signal count. The text and the effect that read count run again. A text that reads another signal, name, does not.

You never list what a reader depends on. Reading a signal is what makes it one, in any of
these places:

- a name in braces in a `text`, such as `text { "Hello, {name}" }`
- a closure given to a prop
- the condition of an `if` or `match` in `ui!`
- a memo or an effect

## Show it in text

Braces take a name, or one field of it: `"{name}"`, `"{item.name}"`. A signal there is
followed. A plain value is written once. For anything more, such as a call or a number
format, give `text` a closure.

```rust
use idealyst::{component, signal, ui, Element};

use crate::examples::look::LookStyles;

/// Greets whoever is typed in.
#[component]
pub fn Greeting() -> Element {
    let name = signal("Ada".to_string());

    ui! {
        view(style = LookStyles::column()) {
            text_input(
                value = name,
                on_change = move |typed: String| name.set(typed),
                a11y_label = "Your name",
                style = LookStyles::field(),
            )
            text { "Hello, {name}" }
            text {
                move || format!("That is {} letters", name.with(|n| n.chars().count()))
            }
        }
    }
}
```

`with` lends you the value, where `get` copies it out. Use it for a long `String` or a
`Vec` that you only want to look at.

## Read without following

`peek` gives the value now and follows nothing. In a component's body even `get` does
that, because the body doesn't run again.

```rust
use idealyst::{component, signal, ui, Element};

use crate::examples::look::LookStyles;

/// One line that stays as it was, and one that follows.
#[component]
pub fn StartedAt() -> Element {
    let count = signal(10);
    let first = count.peek();

    ui! {
        view(style = LookStyles::column()) {
            text { "Started at {first}" }
            text { "Now at {count}" }
            button(
                label = "Add one",
                on_click = move || count.update(|n| n + 1),
                style = LookStyles::button(),
            )
        }
    }
}
```

> **Warning.** A `let` is worked out once. `let long = name.get().len() > 20;` in a component's body
> never changes again, and an `if long` that uses it never does either. Write
> `memo(move || name.get().len() > 20)`, or put the read in the condition itself. The
> `snapshot-condition` lint finds the first form. Where you want the value from now and
> no other, `peek` says so, and the lint leaves it alone.

## Write

A write doesn't show at once. It waits until your handler returns, and then every write
lands together. So a handler that sets five signals causes one update, and nothing ever
sees half of them.

It also means that `get` right after `set` gives the old value. `update` starts from the
value just written. Try both:

```rust
use idealyst::{component, signal, ui, Element};

use crate::examples::look::LookStyles;

/// Adds one twice, in two ways.
#[component]
pub fn TwoWrites() -> Element {
    let count = signal(0);

    let with_set = move || {
        count.set(count.get() + 1);
        // `get` still gives the value from before this handler.
        count.set(count.get() + 1);
    };
    let with_update = move || {
        count.update(|n| n + 1);
        // `update` starts from the value just written.
        count.update(|n| n + 1);
    };

    ui! {
        view(style = LookStyles::column()) {
            text { "{count}" }
            view(style = LookStyles::row()) {
                button(
                    label = "set, twice",
                    on_click = with_set,
                    style = LookStyles::button(),
                )
                button(
                    label = "update, twice",
                    on_click = with_update,
                    style = LookStyles::button(),
                )
            }
        }
    }
}
```

| Call | What it does |
|---|---|
| `set(value)` | Writes. Readers run if the value is different. |
| `update(\|now\| next)` | Writes what the closure returns, given the latest value. Readers run if it is different. |
| `set_always(value)` | Writes. Readers run even if the value is the same. |
| `touch()` | Writes nothing. Readers run. |
| `set_untracked(value)` | Writes at once. No reader runs. |

`set` and `update` compare the old value with the new one, so a signal's type needs
`PartialEq`. For a type that can't have it, wrap the value in
[[reactivity-in-depth]].

In a debug build, reading back a value you just wrote logs `idealyst[staged-read]` with
the line it happened on.

## The look of these examples

The examples on these pages use only what `idealyst` itself has. On the web its `button`
and `text_input` come with no look of their own, so the examples share this stylesheet:

```rust
use idealyst::{component_styles, AlignItems, Color, FlexDirection, FlexWrap};

// idealyst-lint-disable-file theme-only -- no theme, so the examples need nothing but idealyst
component_styles! {
    pub Look<()> {
        slot column {
            base(_t) {
                flex_direction: FlexDirection::Column,
                align_items: AlignItems::Center,
                gap: 16.0,
            }
        }
        slot row {
            base(_t) {
                flex_direction: FlexDirection::Row,
                flex_wrap: FlexWrap::Wrap,
                align_items: AlignItems::Center,
                gap: 12.0,
            }
        }
        slot button {
            base(_t) {
                padding_vertical: 8.0,
                padding_horizontal: 14.0,
                border_radius: 8.0,
                border_width: 1.0,
                border_color: Color("rgba(128, 128, 128, 0.5)".into()),
            }
            state hovered(_t) { background: Color("rgba(128, 128, 128, 0.16)".into()) }
            state disabled(_t) { opacity: 0.5 }
        }
        slot field {
            base(_t) {
                width: 240.0,
                padding_vertical: 8.0,
                padding_horizontal: 12.0,
                border_radius: 8.0,
                border_width: 1.0,
                border_color: Color("rgba(128, 128, 128, 0.5)".into()),
            }
        }
        slot panel {
            base(_t) {
                flex_direction: FlexDirection::Column,
                align_items: AlignItems::Center,
                gap: 12.0,
                padding: 16.0,
                border_radius: 8.0,
                background: Color("rgba(128, 128, 128, 0.16)".into()),
            }
        }
    }
}
```

# Derived values

Work a value out from signals, and let it follow them.

## Keep a result

`memo` works a value out from signals and keeps the result. It runs again when a signal
it read changes.

```rust
use idealyst::{component, memo, signal, ui, Element};

use crate::examples::look::LookStyles;

/// Asks for a longer name while it is too short.
#[component]
pub fn NameCheck() -> Element {
    let name = signal(String::new());
    let too_short = memo(move || name.with(|n| n.trim().chars().count() < 3));

    ui! {
        view(style = LookStyles::column()) {
            text_input(
                value = name,
                on_change = move |typed: String| name.set(typed),
                placeholder = "Project name",
                a11y_label = "Project name",
                style = LookStyles::field(),
            )
            if too_short {
                text { "Use at least 3 letters" }
            } else {
                text { "Good name" }
            }
            button(
                label = "Create",
                disabled = too_short,
                on_click = || {},
                style = LookStyles::button(),
            )
        }
    }
}
```

Read a memo as you would a signal. Its readers run only when the result is different: you
can type a fourth and a fifth letter here, and the `if` isn't touched.

A memo can't be written to. Its closure should only work the value out. If it also needs
to write to a signal, you want an effect.

Memos can read other memos. Each one is settled before any effect or text sees it, so
nothing is ever shown a new value beside an old one.

## Use a closure

For a value that is quick to work out and read in one place, a closure is enough:
`text { move || format!("{} left", total.get() - done.get()) }`. Most props of a
primitive take one. Use a memo when several places read the result, when it is slow to
work out, or when it changes less often than what it is worked out from.

## Pass one to a component

`rx!(…)` makes a value for a component's prop that follows whatever it reads. A signal or
a memo needs no `rx!`: pass it as it is.

```rust
use idealyst::{component, rx, signal, ui, Element};

use crate::examples::look::LookStyles;

/// A name and a value beside it.
#[component]
fn Reading(name: String, value: String) -> Element {
    ui! {
        view(style = LookStyles::row()) {
            text { name }
            text { value }
        }
    }
}

/// One temperature, read in two units.
#[component]
pub fn Degrees() -> Element {
    let celsius = signal(20);

    ui! {
        view(style = LookStyles::column()) {
            Reading(name = "Celsius", value = rx!(format!("{}°", celsius.get())))
            Reading(
                name = "Fahrenheit",
                value = rx!(format!("{}°", celsius.get() * 9 / 5 + 32)),
            )
            view(style = LookStyles::row()) {
                button(
                    label = "Colder",
                    on_click = move || celsius.update(|c| c - 5),
                    style = LookStyles::button(),
                )
                button(
                    label = "Warmer",
                    on_click = move || celsius.update(|c| c + 5),
                    style = LookStyles::button(),
                )
            }
        }
    }
}
```

## Combine props

Inside a component, a prop may be fixed or may follow something, and you don't need to
know which. These methods combine props into a value that follows them:

| On | Method |
|---|---|
| `bool` | `a.not()`, `a.and(b)`, `a.or(b)`, `a.select(x, y)` |
| any type that can be compared | `a.eq(b)`, `a.ne(b)` |
| `Option` | `a.is_some()` |
| `String`, `Vec` | `a.is_empty()` |

`a.select(x, y)` is `x` while `a` is true, and `y` otherwise. The other side of each can
be a plain value, a signal or another prop.

```rust
use idealyst::{component, signal, ui, Element, Handler};

use crate::examples::look::LookStyles;

/// Off while there is nothing to send, or while something is on its way.
#[component]
fn SendButton(
    message: String,
    sending: bool,
    #[prop(required)] on_send: Handler,
) -> Element {
    let off = message.is_empty().or(sending);

    ui! {
        button(
            label = sending.select("Sending…", "Send"),
            disabled = off,
            on_click = on_send,
            style = LookStyles::button(),
        )
    }
}

/// A message and its button.
#[component]
pub fn Message() -> Element {
    let message = signal(String::new());
    let sending = signal(false);

    ui! {
        view(style = LookStyles::column()) {
            text_input(
                value = message,
                on_change = move |typed: String| message.set(typed),
                placeholder = "Message",
                a11y_label = "Message",
                style = LookStyles::field(),
            )
            SendButton(
                message = message,
                sending = sending,
                on_send = move || sending.set(true),
            )
            if sending {
                button(
                    label = "Stop",
                    on_click = move || sending.set(false),
                    style = LookStyles::button(),
                )
            }
        }
    }
}
```

There is no `!a` or `a == b`. Write `a.not()` and `a.eq(b)`. In `ui!`, an `if` or `match`
takes a prop as it is.

## Give out half a signal

`split` turns a signal into a half that reads and a half that writes. `read_only` and
`write_only` give one of them. A component's props then say what it can do to your value.

```rust
use idealyst::{component, signal, ui, Element, ReadSignal, WriteSignal};

use crate::examples::look::LookStyles;

/// Can show the total, and can't change it.
#[component]
fn Total(total: ReadSignal<i32>) -> Element {
    ui! { text { "Total {total}" } }
}

/// Can change the total, and can't read it.
#[component]
fn AddTen(total: WriteSignal<i32>) -> Element {
    ui! {
        button(
            label = "Add ten",
            on_click = move || total.update(|n| n + 10),
            style = LookStyles::button(),
        )
    }
}

/// Holds the signal and gives each child one half.
#[component]
pub fn Totals() -> Element {
    let (total, set_total) = signal(0).split();

    ui! {
        view(style = LookStyles::row()) {
            AddTen(total = set_total)
            Total(total = total)
        }
    }
}
```

Take a whole `Signal<T>` when a component does both, as a text field does with its value.
For a memo, `read_only` gives the `ReadSignal<T>`.

# Effects

Do something when a value changes.

## Make an effect

`effect!({ … })` runs its block once, and again each time a signal it read changes. It
belongs to the component it is made in, and stops when that component goes.

```rust
use idealyst::{component, effect, signal, ui, Element};

use crate::examples::look::LookStyles;

/// Writes a line each time the count changes.
#[component]
pub fn ChangeLog() -> Element {
    let count = signal(0);
    let log = signal(String::new());

    effect!({
        let line = format!("count is {}", count.get());
        log.update(|earlier| match earlier.as_str() {
            "" => line,
            _ => format!("{earlier}, {line}"),
        });
    });

    ui! {
        view(style = LookStyles::column()) {
            button(
                label = "Add one",
                on_click = move || count.update(|n| n + 1),
                style = LookStyles::button(),
            )
            text { "{log}" }
        }
    }
}
```

Use one to reach something outside the screen: a log, a saved file, a player. You rarely
need one to show a value, because `ui!` already follows what it reads. To work a value
out from others use a memo, and to load data use a
resource.

The macro takes a block. `effect!(move || { … })` compiles, but it only makes a closure
that nothing runs.

## What it follows

An effect follows what it read the last time it ran. This one reads `count` only while
`follow` is true, so until then a new count doesn't run it.

```rust
use idealyst::{component, effect, signal, ui, Element};

use crate::examples::look::LookStyles;

/// Counts how often an effect runs.
#[component]
pub fn FollowWhen() -> Element {
    let count = signal(0);
    let follow = signal(false);
    let runs = signal(0);

    effect!({
        // `count` is read only while `follow` is true.
        if follow.get() {
            count.get();
        }
        runs.update(|n| n + 1);
    });

    ui! {
        view(style = LookStyles::column()) {
            view(style = LookStyles::row()) {
                button(
                    label = "Add one",
                    on_click = move || count.update(|n| n + 1),
                    style = LookStyles::button(),
                )
                button(
                    label = move || if follow.get() { "Stop following" } else { "Follow" },
                    on_click = move || follow.update(|f| !f),
                    style = LookStyles::button(),
                )
            }
            text { "count: {count}, runs of the effect: {runs}" }
        }
    }
}
```

To read a signal and not follow it, use `peek`. `untrack(|| …)` does the same for
everything read inside it, including in functions you call.

## Only on a change

`on_defer(signal, |now, before| …)` skips the first run. It follows only the signal you
name, whatever the closure reads. `on` is the same, but also runs at the start.

```rust
use idealyst::{component, on_defer, signal, ui, Element};

use crate::examples::look::LookStyles;

/// Says what the size was before, once it has changed.
#[component]
pub fn LastChange() -> Element {
    let size = signal(10);
    let changed = signal("Not changed yet".to_string());

    on_defer(size, move |now, before| {
        if let Some(before) = before {
            changed.set(format!("Changed from {before} to {now}"));
        }
    });

    ui! {
        view(style = LookStyles::column()) {
            text { "{changed}" }
            view(style = LookStyles::row()) {
                button(
                    label = "Smaller",
                    on_click = move || size.update(|s| s - 1),
                    style = LookStyles::button(),
                )
                button(
                    label = "Larger",
                    on_click = move || size.update(|s| s + 1),
                    style = LookStyles::button(),
                )
            }
        }
    }
}
```

## Clean up

`on_cleanup` runs a closure before the effect runs again, and when it stops. Use it to
let go of what this run started. Here, each key cancels the timer of the one before.

```rust
use idealyst::{after_ms, component, effect, signal, ui, Element};

use crate::examples::look::LookStyles;

/// Repeats what was typed, half a second after the last key.
#[component]
pub fn AfterTyping() -> Element {
    let typed = signal(String::new());
    let settled = signal(String::new());

    effect!({
        let text = typed.get();
        let timer = after_ms(500, move || settled.set(text));
        // Runs before the effect runs again, and when the component goes.
        // Dropping the timer cancels it.
        idealyst::on_cleanup(move || drop(timer));
    });

    ui! {
        view(style = LookStyles::column()) {
            text_input(
                value = typed,
                on_change = move |text: String| typed.set(text),
                placeholder = "Type quickly",
                a11y_label = "Text",
                style = LookStyles::field(),
            )
            text { "Settled on: {settled}" }
        }
    }
}
```

The function `effect(move || …)` lets the closure return its clean-up, which does the
same as `on_cleanup`.

`on_cleanup` works only inside an effect, and panics elsewhere. To clean up after a
component, use `on_scope_drop`.

## Outside a component

`watch` is for something no component owns, such as a service you make when the app
starts. It returns a `Subscription`. Keep that for as long as the effect should run:
dropping it stops the effect and runs its clean-up.

```rust
use idealyst::{safe_area_insets, watch, Subscription};

/// Something of your own that no component owns.
pub struct Toolbar {
    /// The subscription lasts as long as the toolbar does.
    _insets: Subscription,
}

impl Toolbar {
    /// Call it while the app is built, for example in your `app` function.
    pub fn new(set_top_margin: impl Fn(f32) + 'static) -> Self {
        let insets = watch(move || set_top_margin(safe_area_insets().get().top));
        Self { _insets: insets }
    }
}
```

For an effect that should last as long as the app, call `.leak()` on the subscription.
Like `effect!`, `watch` has to be made while the app or a component is being built.

## Loops

> **Warning.** An effect that writes to a signal it follows runs itself again. After 100 rounds the
> app panics with `flush did not settle`, so a loop can't hang it. Read the value with
> `peek`, or change it with `update`, and the effect doesn't follow it.

# Lists and conditions

Show, hide and repeat parts of a screen with if, match and for.

## Show and hide

Write `if` in `ui!` as you would in Rust. When its condition changes, the old branch is
dropped and the new one is built.

```rust
use idealyst::{component, signal, ui, Element};

use crate::examples::look::LookStyles;

/// Has a count of its own, made when it is built.
#[component]
fn Details() -> Element {
    let own = signal(0);
    ui! {
        view(style = LookStyles::panel()) {
            text { "My own count: {own}" }
            button(
                label = "Add one",
                on_click = move || own.update(|n| n + 1),
                style = LookStyles::button(),
            )
        }
    }
}

/// Builds the details when they open, and drops them when they close.
#[component]
pub fn ShowDetails() -> Element {
    let open = signal(true);

    ui! {
        view(style = LookStyles::column()) {
            button(
                label = move || if open.get() { "Hide details" } else { "Show details" },
                on_click = move || open.update(|o| !o),
                style = LookStyles::button(),
            )
            if open {
                Details()
            }
        }
    }
}
```

Count up, hide the details, and show them again: they start from 0. A branch that closes
takes its signals with it. To keep a value, make its signal in the component outside the
`if` and pass it in.

The condition can be a signal, a memo, a prop, or anything that reads one:
`if name.get().is_empty()`. A condition that only uses a plain `bool` is decided once.
`else` is optional.

## Pick one of several

`match` works the same way. It builds a new arm only when the value is different, so
setting `step` to what it already is changes nothing.

```rust
use idealyst::{component, signal, ui, Element};

use crate::examples::look::LookStyles;

#[derive(Clone, Copy, PartialEq)]
enum Step {
    Address,
    Payment,
    Done,
}

/// Shows one step at a time.
#[component]
pub fn Steps() -> Element {
    let step = signal(Step::Address);

    ui! {
        view(style = LookStyles::column()) {
            match step.get() {
                Step::Address => {
                    text { "Where should it go?" }
                    button(
                        label = "Next",
                        on_click = move || step.set(Step::Payment),
                        style = LookStyles::button(),
                    )
                }
                Step::Payment => {
                    text { "How will you pay?" }
                    button(
                        label = "Pay",
                        on_click = move || step.set(Step::Done),
                        style = LookStyles::button(),
                    )
                }
                Step::Done => {
                    text { "Thank you" }
                    button(
                        label = "Start again",
                        on_click = move || step.set(Step::Address),
                        style = LookStyles::button(),
                    )
                }
            }
        }
    }
}
```

`if let Some(name) = title` works for a prop that is an `Option`. While it stays `Some`,
the branch is kept and `name` follows the value inside.

## Repeat

`for item in items, key = item.id` repeats its block for each item of a signal that holds
a `Vec`. The key says which row is which. Rows whose key is still there stay as they are,
even if they move, and only the others are built or dropped.

```rust
use idealyst::{component, signal, ui, Element};

use crate::examples::look::LookStyles;

#[derive(Clone, PartialEq)]
struct Item {
    id: u32,
    name: String,
}

/// A list that grows and shrinks.
#[component]
pub fn ShoppingList() -> Element {
    let items = signal(vec![Item { id: 0, name: "Bread".into() }]);
    let next_id = signal(1);

    let add = move || {
        let id = next_id.get();
        next_id.set(id + 1);
        items.update(|now| {
            let mut now = now.clone();
            now.push(Item { id, name: format!("Item {id}") });
            now
        });
    };

    ui! {
        view(style = LookStyles::column()) {
            for item in items, key = item.id {
                view(style = LookStyles::row()) {
                    text { "{item.name}" }
                    button(
                        label = "Remove",
                        on_click = move || items.update(|now| {
                            now.iter().filter(|i| i.id != item.id).cloned().collect()
                        }),
                        style = LookStyles::button(),
                    )
                }
            }
            button(
                label = "Add an item",
                on_click = add,
                style = LookStyles::button(),
            )
        }
    }
}
```

- Use an id for the key, and not the position. No two rows can have the same one.
- To change a list, build the new `Vec` and return it from `update`.
- Inside the loop, `item` is the row's own value.
- A list that never changes needs no key.

> **Warning.** Loop over the signal itself. `for item in items.get()` reads the list once, and never
> shows a later one. The `snapshot-loop` lint finds it.

A row that keeps its key keeps the `item` it was built with. For a list whose rows are
edited in place, give each item a signal of its own.

## Animate in and out

An `if` removes its branch at once. `presence` keeps it until it has finished leaving.
`enter` is where the block starts from, and `exit` is where it goes. Both can change the
opacity, the position and the scale.

```rust
use idealyst::{component, signal, ui, Easing, Element, PresenceAnim, PresenceState};

use crate::examples::look::LookStyles;

/// A notice that fades and slides in, and out again.
#[component]
pub fn Notice() -> Element {
    let open = signal(true);
    let below = PresenceState::rest().opacity(0.0).translate_y(8.0);

    ui! {
        view(style = LookStyles::column()) {
            button(
                label = move || if open.get() { "Dismiss" } else { "Save" },
                on_click = move || open.update(|o| !o),
                style = LookStyles::button(),
            )
            presence(
                present = open,
                enter = PresenceAnim::new(below, 200, Easing::EaseOut),
                exit = PresenceAnim::new(below, 150, Easing::EaseIn),
            ) {
                view(style = LookStyles::panel()) { text { "Saved" } }
            }
        }
    }
}
```

For a plain fade, `PresenceAnim::fade(200, Easing::EaseOut)` is shorter.

The `presence` itself has to stay for its exit to play. If the whole screen closes, the
block goes with it at once.

## Move something that stays

To move something that is already there, make a value with `animated!`, bind it to a view,
and tell it where to go. A move that is under way turns from where it is.

```rust
use std::time::Duration;

use idealyst::animation::{AnimProp, SpringTo, TweenTo};
use idealyst::{animated, component, ui, Element, Ref, ViewHandle};

use crate::examples::look::LookStyles;

/// Moves a box that is already on the screen.
#[component]
pub fn Nudge() -> Element {
    let panel: Ref<ViewHandle> = Ref::new();
    let x = animated!(0.0_f32);
    x.bind(panel, AnimProp::TranslateX);

    let (left, right) = (x.clone(), x);
    ui! {
        view(style = LookStyles::column()) {
            view(style = LookStyles::panel(), bind = panel) { text { "Move me" } }
            view(style = LookStyles::row()) {
                button(
                    label = "Glide left",
                    on_click = move || {
                        let there = TweenTo::new(-60.0, Duration::from_millis(400));
                        left.animate(there.ease_out())
                    },
                    style = LookStyles::button(),
                )
                button(
                    label = "Spring right",
                    on_click = move || right.animate(SpringTo::new(60.0)),
                    style = LookStyles::button(),
                )
            }
        }
    }
}
```

Fading something to nothing this way doesn't remove it: it is still there, and still takes
up its place. Use `presence` for what comes and goes.

`timeline!` starts several animations at set times. Its timers stop when the component
goes.

# Async and lifecycle

Load and save without holding up the screen, and stop when a component goes.

## Load data

`resource(signal, fetch)` calls `fetch` with the signal's value now, and again each time
it changes. Read the answer with `data`, `error` and `loading`.

```rust
use idealyst::{component, resource, signal, ui, Element};

use crate::examples::look::LookStyles;
use crate::examples::server;

/// Asks the server again whenever the text changes.
#[component]
pub fn FindPeople() -> Element {
    let query = signal("a".to_string());
    let people = resource(query, |query, _| server::find_people(query));

    ui! {
        view(style = LookStyles::column()) {
            text_input(
                value = query,
                on_change = move |typed: String| query.set(typed),
                a11y_label = "Name",
                style = LookStyles::field(),
            )
            if people.loading() {
                text { "Looking…" }
            } else if let Some(error) = people.error() {
                text { error }
            } else {
                text { move || people.data().unwrap_or_default().join(", ") }
            }
        }
    }
}
```

A new value stops the request before it, so a slow old answer can't replace a new one.
Leaving the screen stops it too. `refetch()` asks again with the same value.

That makes `fetch` a place to read and never to save: it can stop at any `.await`. Don't
load in an effect. An effect that runs again starts another request and leaves the first
one going. The `load-in-effect` lint finds it.

## Save, send, submit

`mutation(action)` is work that starts when you say so. `trigger` starts it, and `data`,
`error` and `loading` follow it. Press this one several times:

```rust
use idealyst::{component, mutation, ui, Concurrency, Element};

use crate::examples::look::LookStyles;
use crate::examples::server;

/// Sends one order, however often it is pressed.
#[component]
pub fn PlaceOrder() -> Element {
    let order = mutation(server::place_order).concurrency(Concurrency::IgnoreWhileBusy);
    let (place, busy, status) = (order.clone(), order.clone(), order);

    ui! {
        view(style = LookStyles::column()) {
            button(
                label = move || if busy.loading() { "Ordering…" } else { "Order tea" },
                on_click = move || place.trigger("tea".into()),
                style = LookStyles::button(),
            )
            text {
                move || match (status.data(), status.error()) {
                    (_, Some(error)) => error,
                    (Some(number), _) => format!("Order {number} is placed"),
                    _ => "Nothing ordered yet".into(),
                }
            }
        }
    }
}
```

`.concurrency(…)` says what a second `trigger` does while the first is still going:

| Policy | A trigger while busy | When the component goes | Use it for |
|---|---|---|---|
| `All`, the default | Starts too. Only the latest result is kept. | All finish. | Saves |
| `Latest` | Stops the one before it. | It stops. | Filters, previews |
| `IgnoreWhileBusy` | Is ignored. | It finishes. | Submit, load more |
| `Queue` | Waits its turn. | The current one finishes. The waiting ones never start. | Saves that have to arrive in order |

To do something with the result, `m.run(input).await` returns it. `reset()` clears it.
`.named("order")` lets a test wait for the work by that name.

## Run something once

`spawn_then(future, then)` waits for the future and gives its result to a closure. If the
component is gone by then, the work still finishes, but the closure doesn't run.

```rust
use idealyst::{component, signal, spawn_then, ui, Element};

use crate::examples::look::LookStyles;
use crate::examples::server;

/// Asks once, and shows the answer.
#[component]
pub fn CheckStock() -> Element {
    let answer = signal("Not checked".to_string());

    let check = move || {
        answer.set("Checking…".into());
        spawn_then(
            // The waiting. It touches no signal.
            async { server::find_people("a".into()).await },
            // The answer. It runs only if this component is still there.
            move |found| {
                answer.set(match found {
                    Ok(people) => format!("{} people", people.len()),
                    Err(error) => error,
                })
            },
        );
    };

    ui! {
        view(style = LookStyles::column()) {
            button(
                label = "Count people",
                on_click = check,
                style = LookStyles::button(),
            )
            text { "{answer}" }
        }
    }
}
```

> **Warning.** Don't write to a signal after an `.await` in a task you started with
> `spawn_detached`. The component may be gone by then, its signals with it, and the
> write panics. Put the waiting in the future and every signal in the closure. The
> `signal-across-await` lint finds the other way.

## Run while it's on the screen

`spawn_scoped` runs a future until the component goes, and then drops it. It is the one
kind of task that can write to signals after an `.await`. Use it for a stream or a loop,
and never for a save, which it could cut in half.

If your app also draws its pages on a server, the loop has to be able to end. The server
waits for every task before it sends the page.

```rust
use idealyst::{component, signal, spawn_scoped, ui, Element};

use crate::examples::look::LookStyles;
use crate::examples::server::wait;

/// Counts seconds for as long as it is on the screen.
#[component]
fn Seconds() -> Element {
    let seconds = signal(0);
    spawn_scoped(async move {
        while wait(1000).await {
            seconds.update(|s| s + 1);
        }
    });
    ui! { text { "Here for {seconds} seconds" } }
}

/// Shows and hides the counter above. Hiding it ends its loop.
#[component]
pub fn SecondsShown() -> Element {
    let shown = signal(true);

    ui! {
        view(style = LookStyles::column()) {
            if shown {
                Seconds()
            }
            button(
                label = move || if shown.get() { "Hide" } else { "Show" },
                on_click = move || shown.update(|s| !s),
                style = LookStyles::button(),
            )
        }
    }
}
```

It returns a `ScopedTask`, whose `abort()` stops it early. For a timer,
`after_ms_scoped(ms, …)` runs once and `raf_loop_scoped(…)` runs every frame. Both stop
with the component.

## When a component goes

A component's signals, memos, effects and tasks go when it does. There is nothing for you
to call. For something else you opened, `on_scope_drop` runs a closure at that moment.

```rust
use idealyst::{component, on_scope_drop, signal, ui, Element, Signal};

use crate::examples::look::LookStyles;

/// Counts itself in when it is built, and out when it goes.
#[component]
fn Visitor(open: Signal<i32>) -> Element {
    open.update(|n| n + 1);
    on_scope_drop(move || open.update(|n| n - 1));
    ui! { text { "Hello" } }
}

/// Shows and hides a visitor.
#[component]
pub fn Visits() -> Element {
    let open = signal(0);
    let shown = signal(false);

    ui! {
        view(style = LookStyles::column()) {
            button(
                label = move || if shown.get() { "Leave" } else { "Enter" },
                on_click = move || shown.update(|s| !s),
                style = LookStyles::button(),
            )
            text { "Visitors: {open}" }
            if shown {
                Visitor(open = open)
            }
        }
    }
}
```

## Make signals in a handler

A handler runs long after its component was built. It can read and write any signal, but
a signal made there would belong to nothing. `handle(…)`, called in the component's body,
gives it an owner: what the handler makes is freed with the component.

```rust
use idealyst::{component, handle, signal, ui, Element, Signal};

use crate::examples::look::LookStyles;

/// One answer. Its text is a signal of its own, so typing in one row updates
/// that row alone.
#[derive(Clone, Copy, PartialEq)]
struct Answer {
    id: usize,
    text: Signal<String>,
}

/// A list whose rows are made by a press.
#[component]
pub fn Answers() -> Element {
    let answers = signal(Vec::<Answer>::new());

    // `handle` gives what the handler makes an owner: this component.
    let add = handle(move || {
        let text = signal(String::new());
        answers.update(|now| {
            let mut now = now.clone();
            now.push(Answer { id: now.len(), text });
            now
        });
    });

    ui! {
        view(style = LookStyles::column()) {
            for answer in answers, key = answer.id {
                text_input(
                    value = answer.text,
                    on_change = move |typed: String| answer.text.set(typed),
                    a11y_label = "Answer",
                    style = LookStyles::field(),
                )
            }
            button(
                label = "Add an answer",
                on_click = add,
                style = LookStyles::button(),
            )
        }
    }
}
```

A closure written straight into a component's handler prop, such as
`Button(on_click = move || …)`, already has this. Without it, `signal` panics with
`idealyst[created-outside-build]`.

Make effects in the component's body and not in a handler, where each press would start
another. The `create-in-handler` lint finds both.

## The server in these examples

The examples above ask this file, which waits a moment and answers.

```rust
//! Stands in for a server, so the examples work with no network. Each answer
//! takes a moment, as a real one does.

use futures_channel::oneshot;
use idealyst::after_ms;

const PEOPLE: [&str; 6] = ["Ada", "Alan", "Barbara", "Edsger", "Grace", "Katherine"];

/// Everyone whose name holds `query`.
pub async fn find_people(query: String) -> Result<Vec<&'static str>, String> {
    wait(600).await;
    let query = query.to_lowercase();
    Ok(PEOPLE.into_iter().filter(|name| name.to_lowercase().contains(&query)).collect())
}

/// Takes an order and gives its number.
pub async fn place_order(item: String) -> Result<u32, String> {
    wait(1200).await;
    match item.as_str() {
        "" => Err("Nothing to order".into()),
        _ => Ok(1042),
    }
}

/// Finishes after `ms`, and says whether it waited: a page drawn on a server
/// has no timers. Dropping it cancels the timer.
pub async fn wait(ms: i32) -> bool {
    let (done, finished) = oneshot::channel();
    let _timer = after_ms(ms, move || {
        let _ = done.send(());
    });
    finished.await.is_ok()
}
```
