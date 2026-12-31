//! `/core/derived-values`

use docs_kit::{DocPage, Example, Prose, Section};
use idealyst::{component, ui, Element};

use crate::examples::degrees::Degrees;
use crate::examples::name_check::NameCheck;
use crate::examples::read_and_write::Totals;
use crate::examples::send_button::Message;

/// Work a value out from others.
#[component(declarative)]
pub fn DerivedValuesPage() -> Element {
    ui! {
        DocPage(
            title = "Derived values",
            summary = "Work a value out from signals, and let it follow them.",
        ) {
            Section(id = "memo", title = "Keep a result") {
                Prose(md = r#"
                    `memo` works a value out from signals and keeps the result. It runs again when a signal
                    it read changes.
                "#)
                Example(file = "name_check") { NameCheck() }
                Prose(md = r#"
                    Read a memo as you would a signal. Its readers run only when the result is different: you
                    can type a fourth and a fifth letter here, and the `if` isn't touched.

                    A memo can't be written to. Its closure should only work the value out. If it also needs
                    to write to a signal, you want an [effect](/core/effects).

                    Memos can read other memos. Each one is settled before any effect or text sees it, so
                    nothing is ever shown a new value beside an old one.
                "#)
            }

            Section(id = "closure", title = "Use a closure") {
                Prose(md = r#"
                    For a value that is quick to work out and read in one place, a closure is enough:
                    `text { move || format!("{} left", total.get() - done.get()) }`. Most props of a
                    primitive take one. Use a memo when several places read the result, when it is slow to
                    work out, or when it changes less often than what it is worked out from.
                "#)
            }

            Section(id = "props", title = "Pass one to a component") {
                Prose(md = r#"
                    `rx!(…)` makes a value for a component's prop that follows whatever it reads. A signal or
                    a memo needs no `rx!`: pass it as it is.
                "#)
                Example(file = "degrees") { Degrees() }
            }

            Section(id = "combine", title = "Combine props") {
                Prose(md = r#"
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
                "#)
                Example(file = "send_button") { Message() }
                Prose(md = r#"
                    There is no `!a` or `a == b`. Write `a.not()` and `a.eq(b)`. In `ui!`, an `if` or `match`
                    takes a prop as it is.
                "#)
            }

            Section(id = "halves", title = "Give out half a signal") {
                Prose(md = r#"
                    `split` turns a signal into a half that reads and a half that writes. `read_only` and
                    `write_only` give one of them. A component's props then say what it can do to your value.
                "#)
                Example(file = "read_and_write") { Totals() }
                Prose(md = r#"
                    Take a whole `Signal<T>` when a component does both, as a text field does with its value.
                    For a memo, `read_only` gives the `ReadSignal<T>`.
                "#)
            }
        }
    }
}
