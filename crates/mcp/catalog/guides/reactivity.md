+++
# generated from crates/docs/core/src/pages by `cargo run -p docs-build -- export`
title = "Reactivity: Signals, Effects, Bindings"
order = 30
tags = ["core", "reactivity"]
+++

# Signals

Store a value that can change, and update the screen when it does.

A signal stores a value that changes while your app runs, such as a count, the text in a field
or a list from a server. When you change the value, idealyst updates the parts of the screen
that show it.

## Make a signal

Call `signal` with a starting value inside your component. You can then show it in `ui!`
and change it when something happens, like a button press.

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

The `Counter` function runs once, when the component is first shown. Pressing the button
doesn't run it again. It changes `count`, and idealyst then updates the text that shows
`count`.

## How the screen updates

When something in `ui!` calls `get` on a signal, or names it in braces like `{count}`,
idealyst subscribes that piece of the screen to the signal. Writing a new value reruns
everything that is subscribed. The rest of the screen isn't touched.

A handler writes to the signal count. The text and the effect that read count run again. A text that reads another signal, name, does not.

You don't need to list these subscriptions anywhere. Reading a signal creates one in:

- text, such as `text { "Hello, {name}" }`
- a closure passed to a prop, such as `label = move || …`
- the condition of an `if` or `match` in `ui!`
- a memo, which computes a value from signals
- an effect, which runs code when signals change

## Show a signal in text

For a value on its own, put its name in braces: `"{name}"`. A field works too, as in
`"{item.name}"`. To format the value or compute something from it, pass `text` a closure
instead.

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

The second text uses `with` to read the name. `get` gives you a copy of the value, while
`with` lets you look at it in place. That saves copying a long string or list when you only
need its length.

## Change the value

Use `set` to replace the value, or `update` to compute the new value from the current one.

New values take effect after your handler returns. If a handler changes five signals, the
screen updates once, with all five changes. Until then, `get` still returns the old value,
so calling `set(count.get() + 1)` twice only adds one. `update` always starts from the
latest value, so calling it twice adds two:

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

Setting a signal to the value it already has doesn't update anything. To compare the two,
idealyst needs the type to implement `PartialEq`. If yours can't, wrap the value in
[[reactivity-in-depth]].

These are all the ways to write:

| Call | What it does |
|---|---|
| `set(value)` | Replaces the value, and updates what reads it if the value is different |
| `update(\|now\| next)` | The same, with a new value computed from the latest one |
| `set_always(value)` | Replaces the value, and updates even if it's the same |
| `touch()` | Updates what reads the signal without changing the value |
| `set_untracked(value)` | Replaces the value right away, without updating anything |

If you read a signal right after writing to it, a debug build logs
`idealyst[staged-read]` and the line it happened on.

## Read without subscribing

Sometimes you want the value as it is now, and don't want an update when it changes. Use
`peek` for that. Here the first line keeps the starting value and the second one follows the
count:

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

> **Warning.** `get` in a `let` has the same result, which is a common mistake. In
> `let long = name.get().len() > 20;` the length is checked once, when the component is
> first shown, so an `if long` in your `ui!` never changes. Use a memo instead:
> `let long = memo(move || name.get().len() > 20);`. The `snapshot-condition` lint warns
> you about this.

## Share a signal

You can pass a signal to another component. Both then work with the same value, so a change
in one shows up in the other. Here the parent owns the two counts, and each `Stepper`
changes the one it was given:

```rust
use idealyst::{component, signal, ui, Element, Signal};

use crate::examples::look::LookStyles;

/// Changes a count that belongs to whoever placed it.
#[component]
fn Stepper(count: Signal<i32>) -> Element {
    ui! {
        view(style = LookStyles::row()) {
            button(
                label = "Less",
                on_click = move || count.update(|n| n - 1),
                style = LookStyles::button(),
            )
            button(
                label = "More",
                on_click = move || count.update(|n| n + 1),
                style = LookStyles::button(),
            )
        }
    }
}

/// Orders tickets for two groups, and shows the total.
#[component]
pub fn SharedCount() -> Element {
    let adults = signal(2);
    let children = signal(1);

    ui! {
        view(style = LookStyles::column()) {
            text { "Adults: {adults}" }
            Stepper(count = adults)
            text { "Children: {children}" }
            Stepper(count = children)
            text { move || format!("{} tickets", adults.get() + children.get()) }
        }
    }
}
```

Each `Stepper` uses its `count` in two closures. With a `String` you would have to clone it
for the second one. A signal is `Copy`, so you can use it in as many closures as you like.

## The styles in these examples

The examples on these pages use only `idealyst`, without a component library. On the web,
its `button` and `text_input` come unstyled, so the examples share this stylesheet:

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

Compute a value from signals, and keep it up to date.

Some values depend on others: a total depends on the items in a cart, and whether a form can be
sent depends on its fields. You could store these in signals too, but then you'd have to
remember to update them. A derived value is computed from the signals it depends on, and
idealyst recomputes it when they change.

## Compute with a memo

`memo` takes a closure that reads one or more signals and returns a value. It stores the
result, and runs the closure again when one of those signals changes.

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

You read a memo the same way as a signal. Here both the `if` and the button read
`too_short`. They only update when its result changes: going from three letters to four
recomputes the memo, but the answer is still `false`, so nothing on the screen updates.

You can't write to a memo, and its closure shouldn't write to a signal either. If you want
to do something when a value changes, use an effect.

A memo can read other memos. idealyst recomputes all of them before it updates the screen,
so the screen never shows a new value next to an outdated one.

## When a closure is enough

If you need the value in only one place and it's quick to compute, you don't need a memo.
Pass a closure where you use it:
`text { move || format!("{} left", total.get() - done.get()) }`. Most props of the
built-in elements accept a closure too.

Use a memo when several places need the result, when it takes a while to compute, or when it
changes much less often than the signals it reads.

## Pass one to a component

To pass a computed value to your own component, wrap the expression in `rx!(…)`. The prop
then updates whenever a signal in the expression changes.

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

You can pass a signal or a memo directly, without `rx!`.

## Combine props

A component can't tell whether a prop it was given is fixed or changes over time, and it
doesn't have to. These methods combine props into a new value that updates if any of them
do:

| On | Methods |
|---|---|
| `bool` | `a.not()`, `a.and(b)`, `a.or(b)`, `a.select(x, y)` |
| any type you can compare | `a.eq(b)`, `a.ne(b)` |
| `Option` | `a.is_some()` |
| `String`, `Vec` | `a.is_empty()` |

`a.select(x, y)` gives you `x` while `a` is true and `y` while it's false. The values you
pass in can be plain values, signals or other props.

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

The operators `!` and `==` don't work on props, so write `a.not()` and `a.eq(b)`. You can
use a prop directly as the condition of an `if` or `match` in `ui!`.

## Limit what a component can do

If you pass a `Signal` to a component, it can both read and change the value. To allow only
one of those, split the signal and pass a `ReadSignal` or a `WriteSignal`.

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

If you want to keep the signal whole, `read_only` and `write_only` give you one half of it.
`read_only` also turns a memo into a `ReadSignal`.

A component that needs both, such as a text field that shows a value and edits it, should
take the whole `Signal`.

# Effects

Run code when a value changes.

An effect is a block of code that runs again when a signal it reads changes. Use one for work
that happens outside your `ui!`, such as writing to a log, saving a file or controlling a video
player.

## Make an effect

Put the code in `effect!({ … })` inside your component. It runs once right away, and then
each time one of the signals it read changes. It stops when the component is removed.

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

You often don't need one. `ui!` already updates the values it shows, a
memo computes a value from others, and a
resource loads data.

Write a block inside the macro, and not a closure. `effect!(move || { … })` compiles, but
the closure never runs.

## When it runs

Each time an effect runs, idealyst notes which signals it reads, and those are the ones that
will run it again. This matters when a read is inside an `if`. The effect below reads `count`
only when `follow` is true, so pressing Add one doesn't run it until you press Follow.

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

To use a signal's value without running again when it changes, read it with `peek`. If the
read happens inside a function you call, wrap the call in `untrack(|| …)`.

## Skip the first run

If you only care about changes, use `on_defer`. You name the signal to watch, and it calls
your closure with the new value and the old one each time that signal changes.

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

Other signals you read in the closure don't cause it to run. `on` works the same way, but
also runs once at the start.

## Clean up after a run

When an effect starts something, such as a timer, it usually has to stop it before starting
the next one. Pass `on_cleanup` a closure that does this. It runs before the effect runs
again, and once more when the component is removed.

This effect waits half a second after each key you type. Typing another letter cancels the
timer from the one before, so the text only updates when you pause:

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

You can also use the function `effect(move || …)` and return the clean-up closure from it.

`on_cleanup` only works inside an effect, and panics anywhere else. To clean up when a
component is removed, use `on_scope_drop`.

## Avoid loops

> **Warning.** If an effect writes to a signal that it also reads, each run causes another one. After
> 100 runs in a row the app panics with `flush did not settle`. To avoid this, read the
> value with `peek`, or change it with `update`. Neither one subscribes the effect to the
> signal.

## Effects outside a component

An effect made with `effect!` stops when its component is removed. For a service that you
start with the app, there is no component to tie it to, so use `watch`. It returns a
`Subscription`, and the effect runs until you drop that.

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

If the effect should run for as long as the app does, call `.leak()` on the subscription.
Like `effect!`, you can only call `watch` while the app or a component is being built, and
not in a handler.

# Lists and conditions

Show, hide and repeat parts of a screen with if, match and for.

Inside `ui!` you can use Rust's own `if`, `match` and `for`. When a signal they depend on
changes, idealyst adds and removes the elements for you.

## Show and hide

Use `if` to show something only while a condition is true. You can leave out the `else`.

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

Try counting up, then hide the details and show them again. The count is back at 0. Hiding
a branch removes its components along with their signals, and showing it builds new ones. If
a value should survive, create its signal outside the `if` and pass it in.

The condition can be a signal, a memo or a prop, or an expression that reads one, such as
`if name.get().is_empty()`. If it only uses a plain `bool`, it's checked once and never
again.

## Choose between several

Use `match` when there are more than two possibilities, like the steps of a form.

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

The current arm stays in place until the value changes. Setting `step` to the value it
already has doesn't rebuild anything.

For a prop that is an `Option`, write `if let Some(name) = title`. As long as there is a
value, the branch stays and `name` updates inside it.

## Repeat for each item

To show a list, loop over a signal that holds a `Vec`, and give each item a key that
identifies it.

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

When the list changes, idealyst compares the new keys with the old ones. It builds rows for
new keys, removes the rows whose keys are gone, and moves the rest without rebuilding them.
That's why a row keeps what someone typed in it when another row is removed.

For this to work, the key has to stay with its item. Use an id, and not the position in the
list, and make sure no two items share one. A list that never changes doesn't need a key.

To change the list, use `update` to return a new `Vec`, as `add` does above.

> **Warning.** Write `for item in items`, and not `for item in items.get()`. The second one reads the
> list once and doesn't show later changes. The `snapshot-loop` lint warns you about it.

A row isn't rebuilt when its item changes but its key doesn't, so it would keep showing the
old item. If people can edit the items in place, store the part that changes in
a signal inside each item.

## Animate something in and out

An `if` removes its branch immediately, which leaves no time for a closing animation. Use
`presence` instead. It takes the same kind of condition, and waits for the exit animation to
finish before removing the content.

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

`enter` describes where the content animates from, and `exit` where it animates to. Both can
change its opacity, position and scale. For a simple fade, use
`PresenceAnim::fade(200, Easing::EaseOut)`.

The exit animation only plays if the `presence` itself is still there. If the screen that
contains it closes, everything disappears together.

## Animate something that stays

To move something that's already on the screen, create a value with `animated!`, bind it to a
property of a view, and call `animate` with where it should go.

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

You can start a new animation while another is still running. It continues from wherever the
view is at that moment. To start several at set times, use `timeline!`.

If you fade something out this way, it's invisible but still takes up space and responds to
presses. Use `presence` if it should be removed.

# Async and lifecycle

Load and save data in the background, and clean up when a component is removed.

Loading and saving take time, and the person using your app may do something else before they
finish: type another letter, press the button again, or leave the screen. The functions on this
page handle those cases for you.

## Load data

Use `resource` to load something that depends on a signal. It calls your function with the
signal's value, and calls it again whenever the value changes. `loading`, `error` and `data`
tell you what to show.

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

If the value changes while a request is still running, idealyst cancels that request and
starts a new one. A slow answer to an old search can't replace the newer result. The request
is also cancelled when the component is removed. To load again with the same value, call
`refetch()`.

Because a request can be cancelled partway, use a resource only for reading. For saving, use
a mutation, described next.

Don't load data from an effect. Each run would start another request without cancelling the
one before. The `load-in-effect` lint warns you about this.

## Save, send or submit

Use `mutation` for work that starts when someone asks for it, like pressing a button. Call
`trigger` to start it, and show its progress with `loading`, `error` and `data`. Try
pressing this button several times:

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

It places one order, because `IgnoreWhileBusy` ignores a press while an order is being sent.
`.concurrency(…)` accepts four policies:

| Policy | Triggering it again while it's busy | If the component is removed | Good for |
|---|---|---|---|
| `All`, the default | Starts another. `data` shows the latest one's result | Everything finishes | Saves |
| `Latest` | Cancels the one that is running | It's cancelled | Filters, previews |
| `IgnoreWhileBusy` | Does nothing | It finishes | Submit, load more |
| `Queue` | Waits for the one before it | The current one finishes, and the waiting ones are dropped | Saves that must arrive in order |

If you need the result in your own async code, `m.run(input).await` returns it. `reset()`
clears the last result. In tests, `.named("order")` lets you wait for the work by name.

## Do something once

When you just need to wait for one result, use `spawn_then`. The first argument is the work
to wait for, and the second is a closure that receives the result.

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

If the component is removed while you're waiting, the work still finishes, but the closure
doesn't run. So it's safe to write to the component's signals in the closure.

> **Warning.** Don't write to a signal after an `.await` in a task started with `spawn_detached`. If the
> component has been removed by then, its signals no longer exist and the write panics. The
> `signal-across-await` lint warns you about this.

## Keep something running

For a loop or a stream that should run for as long as the component is on the screen, use
`spawn_scoped`. idealyst stops it when the component is removed, so you can write to signals
after an `.await` here.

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

It can stop at any `.await`, so don't use it for saving. To stop it earlier yourself, call
`abort()` on the `ScopedTask` it returns.

For a timer, use `after_ms_scoped(ms, …)`, and to run code on every frame, use
`raf_loop_scoped(…)`. Both stop when the component is removed.

If your app also renders pages on a server, make sure the loop can end. The server waits for
all tasks to finish before it sends the page.

## Clean up when a component is removed

idealyst frees a component's signals, memos and effects, and handles its tasks as described
above. If you've opened something else, such as a connection, close it in `on_scope_drop`.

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

## Create signals in a handler

You normally create signals while a component is being built, and they are freed with it.
Sometimes you need one later, for example when a press adds a row that has its own text. Wrap
that handler in `handle(…)` so that the signals it creates also belong to the component.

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

You don't need `handle` for a closure that you write directly in a component's prop, such as
`Button(on_click = move || …)`, because idealyst adds it for you. In other handlers, creating
a signal without it panics with `idealyst[created-outside-build]`.

Create effects in the component's body only. In a handler, each press would add another one.
The `create-in-handler` lint finds both mistakes.

## The server in these examples

The examples don't use a real server. They call these functions, which wait a moment and then
return an answer:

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
