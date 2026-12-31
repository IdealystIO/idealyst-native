//! `/core/derived-values`

use docs_kit::{DocPage, Example, Prose, Section};
use idealyst::{component, ui, Element};

use crate::examples::degrees::Degrees;
use crate::examples::name_check::NameCheck;
use crate::examples::read_and_write::Totals;
use crate::examples::send_button::Message;

/// Compute a value from others.
#[component(declarative)]
pub fn DerivedValuesPage() -> Element {
    ui! {
        DocPage(
            title = "Derived values",
            summary = "Compute a value from signals, and keep it up to date.",
        ) {
            Prose(md = r#"
                Some values depend on others: a total depends on the items in a cart, and whether a form can be
                sent depends on its fields. You could store these in signals too, but then you'd have to
                remember to update them. A derived value is computed from the signals it depends on, and
                idealyst recomputes it when they change.
            "#)

            Section(id = "memo", title = "Compute with a memo") {
                Prose(md = r#"
                    `memo` takes a closure that reads one or more signals and returns a value. It stores the
                    result, and runs the closure again when one of those signals changes.
                "#)
                Example(file = "name_check") { NameCheck() }
                Prose(md = r#"
                    You read a memo the same way as a signal. Here both the `if` and the button read
                    `too_short`. They only update when its result changes: going from three letters to four
                    recomputes the memo, but the answer is still `false`, so nothing on the screen updates.

                    You can't write to a memo, and its closure shouldn't write to a signal either. If you want
                    to do something when a value changes, use an [effect](/core/effects).

                    A memo can read other memos. idealyst recomputes all of them before it updates the screen,
                    so the screen never shows a new value next to an outdated one.
                "#)
            }

            Section(id = "closure", title = "When a closure is enough") {
                Prose(md = r#"
                    If you need the value in only one place and it's quick to compute, you don't need a memo.
                    Pass a closure where you use it:
                    `text { move || format!("{} left", total.get() - done.get()) }`. Most props of the
                    built-in elements accept a closure too.

                    Use a memo when several places need the result, when it takes a while to compute, or when it
                    changes much less often than the signals it reads.
                "#)
            }

            Section(id = "props", title = "Pass one to a component") {
                Prose(md = r#"
                    To pass a computed value to your own component, wrap the expression in `rx!(…)`. The prop
                    then updates whenever a signal in the expression changes.
                "#)
                Example(file = "degrees") { Degrees() }
                Prose(md = "You can pass a signal or a memo directly, without `rx!`.")
            }

            Section(id = "combine", title = "Combine props") {
                Prose(md = r#"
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
                "#)
                Example(file = "send_button") { Message() }
                Prose(md = r#"
                    The operators `!` and `==` don't work on props, so write `a.not()` and `a.eq(b)`. You can
                    use a prop directly as the condition of an `if` or `match` in `ui!`.
                "#)
            }

            Section(id = "halves", title = "Limit what a component can do") {
                Prose(md = r#"
                    If you pass a `Signal` to a component, it can both read and change the value. To allow only
                    one of those, split the signal and pass a `ReadSignal` or a `WriteSignal`.
                "#)
                Example(file = "read_and_write") { Totals() }
                Prose(md = r#"
                    If you want to keep the signal whole, `read_only` and `write_only` give you one half of it.
                    `read_only` also turns a memo into a `ReadSignal`.

                    A component that needs both, such as a text field that shows a value and edits it, should
                    take the whole `Signal`.
                "#)
            }
        }
    }
}
