//! `/core/signals`

use docs_kit::{Code, DocPage, Example, Figure, Note, Prose, Section};
use idealyst::{component, ui, Element};

use crate::examples::counter::Counter;
use crate::examples::greeting::Greeting;
use crate::examples::shared_count::SharedCount;
use crate::examples::started_at::StartedAt;
use crate::examples::two_writes::TwoWrites;
use crate::figures::signal_write::SignalWrite;

/// Store a value, and update the screen when it changes.
#[component(declarative)]
pub fn SignalsPage() -> Element {
    ui! {
        DocPage(
            title = "Signals",
            summary = "Store a value that can change, and update the screen when it does.",
        ) {
            Prose(md = r#"
                A signal stores a value that changes while your app runs, such as a count, the text in a field
                or a list from a server. When you change the value, idealyst updates the parts of the screen
                that show it.
            "#)

            Section(id = "make", title = "Make a signal") {
                Prose(md = r#"
                    Call `signal` with a starting value inside your component. You can then show it in `ui!`
                    and change it when something happens, like a button press.
                "#)
                Example(file = "counter") { Counter() }
                Prose(md = r#"
                    The `Counter` function runs once, when the component is first shown. Pressing the button
                    doesn't run it again. It changes `count`, and idealyst then updates the text that shows
                    `count`.
                "#)
            }

            Section(id = "who", title = "How the screen updates") {
                Prose(md = r#"
                    When something in `ui!` calls `get` on a signal, or names it in braces like `{count}`,
                    idealyst subscribes that piece of the screen to the signal. Writing a new value reruns
                    everything that is subscribed. The rest of the screen isn't touched.
                "#)
                Figure(alt = "A handler writes to the signal count. The text and the effect that read count run again. A text that reads another signal, name, does not.") {
                    SignalWrite()
                }
                Prose(md = r#"
                    You don't need to list these subscriptions anywhere. Reading a signal creates one in:

                    - text, such as `text { "Hello, {name}" }`
                    - a closure passed to a prop, such as `label = move || …`
                    - the condition of an `if` or `match` in `ui!`
                    - a [memo](/core/derived-values), which computes a value from signals
                    - an [effect](/core/effects), which runs code when signals change
                "#)
            }

            Section(id = "text", title = "Show a signal in text") {
                Prose(md = r#"
                    For a value on its own, put its name in braces: `"{name}"`. A field works too, as in
                    `"{item.name}"`. To format the value or compute something from it, pass `text` a closure
                    instead.
                "#)
                Example(file = "greeting") { Greeting() }
                Prose(md = r#"
                    The second text uses `with` to read the name. `get` gives you a copy of the value, while
                    `with` lets you look at it in place. That saves copying a long string or list when you only
                    need its length.
                "#)
            }

            Section(id = "write", title = "Change the value") {
                Prose(md = r#"
                    Use `set` to replace the value, or `update` to compute the new value from the current one.

                    New values take effect after your handler returns. If a handler changes five signals, the
                    screen updates once, with all five changes. Until then, `get` still returns the old value,
                    so calling `set(count.get() + 1)` twice only adds one. `update` always starts from the
                    latest value, so calling it twice adds two:
                "#)
                Example(file = "two_writes") { TwoWrites() }
                Prose(md = r#"
                    Setting a signal to the value it already has doesn't update anything. To compare the two,
                    idealyst needs the type to implement `PartialEq`. If yours can't, wrap the value in
                    [`ByIdentity`](/core/in-depth#compare).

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
                "#)
            }

            Section(id = "peek", title = "Read without subscribing") {
                Prose(md = r#"
                    Sometimes you want the value as it is now, and don't want an update when it changes. Use
                    `peek` for that. Here the first line keeps the starting value and the second one follows the
                    count:
                "#)
                Example(file = "started_at") { StartedAt() }
                Note(kind = "warning") {
                    Prose(md = r#"
                        `get` in a `let` has the same result, which is a common mistake. In
                        `let long = name.get().len() > 20;` the length is checked once, when the component is
                        first shown, so an `if long` in your `ui!` never changes. Use a memo instead:
                        `let long = memo(move || name.get().len() > 20);`. The `snapshot-condition` lint warns
                        you about this.
                    "#)
                }
            }

            Section(id = "share", title = "Share a signal") {
                Prose(md = r#"
                    You can pass a signal to another component. Both then work with the same value, so a change
                    in one shows up in the other. Here the parent owns the two counts, and each `Stepper`
                    changes the one it was given:
                "#)
                Example(file = "shared_count") { SharedCount() }
                Prose(md = r#"
                    Each `Stepper` uses its `count` in two closures. With a `String` you would have to clone it
                    for the second one. A signal is `Copy`, so you can use it in as many closures as you like.
                "#)
            }

            Section(id = "look", title = "The styles in these examples") {
                Prose(md = r#"
                    The examples on these pages use only `idealyst`, without a component library. On the web,
                    its `button` and `text_input` come unstyled, so the examples share this stylesheet:
                "#)
                Code(file = "look")
            }
        }
    }
}
