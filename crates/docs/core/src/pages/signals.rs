//! `/core/signals`

use docs_kit::{Code, DocPage, Example, Figure, Note, Prose, Section};
use idealyst::{component, ui, Element};

use crate::examples::counter::Counter;
use crate::examples::greeting::Greeting;
use crate::examples::started_at::StartedAt;
use crate::examples::two_writes::TwoWrites;
use crate::figures::signal_write::SignalWrite;

/// Hold a value, and update what reads it.
#[component(declarative)]
pub fn SignalsPage() -> Element {
    ui! {
        DocPage(
            title = "Signals",
            summary = "A signal holds a value. Whatever reads it updates when it changes.",
        ) {
            Section(id = "make", title = "Make a signal") {
                Prose(md = r#"
                    `signal(value)` makes one. Make it in the component's body, read it in `ui!`, and write
                    to it in a handler.
                "#)
                Example(file = "counter") { Counter() }
                Prose(md = r#"
                    A component's body runs once, when the component is built. A press doesn't run it
                    again: it changes `count`, and the one text that shows `count` updates.

                    A `Signal<T>` is a small handle to the value, and it is `Copy`. Move it into as many
                    closures as you like, with no `.clone()`.
                "#)
            }

            Section(id = "who", title = "What updates") {
                Prose(md = r#"
                    A signal knows what read it. A write runs those readers again, and nothing else: not
                    the component, its parent or the rest of the screen.
                "#)
                Figure(alt = "A handler writes to the signal count. The text and the effect that read count run again. A text that reads another signal, name, does not.") {
                    SignalWrite()
                }
                Prose(md = r#"
                    You never list what a reader depends on. Reading a signal is what makes it one, in any of
                    these places:

                    - a name in braces in a `text`, such as `text { "Hello, {name}" }`
                    - a closure given to a prop
                    - the condition of an `if` or `match` in `ui!`
                    - a [memo](/core/derived-values) or an [effect](/core/effects)
                "#)
            }

            Section(id = "text", title = "Show it in text") {
                Prose(md = r#"
                    Braces take a name, or one field of it: `"{name}"`, `"{item.name}"`. A signal there is
                    followed. A plain value is written once. For anything more, such as a call or a number
                    format, give `text` a closure.
                "#)
                Example(file = "greeting") { Greeting() }
                Prose(md = r#"
                    `with` lends you the value, where `get` copies it out. Use it for a long `String` or a
                    `Vec` that you only want to look at.
                "#)
            }

            Section(id = "peek", title = "Read without following") {
                Prose(md = r#"
                    `peek` gives the value now and follows nothing. In a component's body even `get` does
                    that, because the body doesn't run again.
                "#)
                Example(file = "started_at") { StartedAt() }
                Note(kind = "warning") {
                    Prose(md = r#"
                        A `let` is worked out once. `let long = name.get().len() > 20;` in a component's body
                        never changes again, and an `if long` that uses it never does either. Write
                        `memo(move || name.get().len() > 20)`, or put the read in the condition itself. The
                        `snapshot-condition` lint finds the first form. Where you want the value from now and
                        no other, `peek` says so, and the lint leaves it alone.
                    "#)
                }
            }

            Section(id = "write", title = "Write") {
                Prose(md = r#"
                    A write doesn't show at once. It waits until your handler returns, and then every write
                    lands together. So a handler that sets five signals causes one update, and nothing ever
                    sees half of them.

                    It also means that `get` right after `set` gives the old value. `update` starts from the
                    value just written. Try both:
                "#)
                Example(file = "two_writes") { TwoWrites() }
                Prose(md = r#"
                    | Call | What it does |
                    |---|---|
                    | `set(value)` | Writes. Readers run if the value is different. |
                    | `update(\|now\| next)` | Writes what the closure returns, given the latest value. Readers run if it is different. |
                    | `set_always(value)` | Writes. Readers run even if the value is the same. |
                    | `touch()` | Writes nothing. Readers run. |
                    | `set_untracked(value)` | Writes at once. No reader runs. |

                    `set` and `update` compare the old value with the new one, so a signal's type needs
                    `PartialEq`. For a type that can't have it, wrap the value in
                    [`ByIdentity`](/core/in-depth#compare).

                    In a debug build, reading back a value you just wrote logs `idealyst[staged-read]` with
                    the line it happened on.
                "#)
            }

            Section(id = "look", title = "The look of these examples") {
                Prose(md = r#"
                    The examples on these pages use only what `idealyst` itself has. On the web its `button`
                    and `text_input` come with no look of their own, so the examples share this stylesheet:
                "#)
                Code(file = "look")
            }
        }
    }
}
