//! `/core/lists-and-conditions`

use docs_kit::{DocPage, Example, Note, Prose, Section};
use idealyst::{component, ui, Element};

use crate::examples::notice::Notice;
use crate::examples::nudge::Nudge;
use crate::examples::shopping_list::ShoppingList;
use crate::examples::show_details::ShowDetails;
use crate::examples::steps::Steps;

/// Show, hide and repeat parts of a screen.
#[component(declarative)]
pub fn ListsAndConditionsPage() -> Element {
    ui! {
        DocPage(
            title = "Lists and conditions",
            summary = "Show, hide and repeat parts of a screen with if, match and for.",
        ) {
            Section(id = "if", title = "Show and hide") {
                Prose(md = r#"
                    Write `if` in `ui!` as you would in Rust. When its condition changes, the old branch is
                    dropped and the new one is built.
                "#)
                Example(file = "show_details") { ShowDetails() }
                Prose(md = r#"
                    Count up, hide the details, and show them again: they start from 0. A branch that closes
                    takes its signals with it. To keep a value, make its signal in the component outside the
                    `if` and pass it in.

                    The condition can be a signal, a memo, a prop, or anything that reads one:
                    `if name.get().is_empty()`. A condition that only uses a plain `bool` is decided once.
                    `else` is optional.
                "#)
            }

            Section(id = "match", title = "Pick one of several") {
                Prose(md = r#"
                    `match` works the same way. It builds a new arm only when the value is different, so
                    setting `step` to what it already is changes nothing.
                "#)
                Example(file = "steps") { Steps() }
                Prose(md = r#"
                    `if let Some(name) = title` works for a prop that is an `Option`. While it stays `Some`,
                    the branch is kept and `name` follows the value inside.
                "#)
            }

            Section(id = "for", title = "Repeat") {
                Prose(md = r#"
                    `for item in items, key = item.id` repeats its block for each item of a signal that holds
                    a `Vec`. The key says which row is which. Rows whose key is still there stay as they are,
                    even if they move, and only the others are built or dropped.
                "#)
                Example(file = "shopping_list") { ShoppingList() }
                Prose(md = r#"
                    - Use an id for the key, and not the position. No two rows can have the same one.
                    - To change a list, build the new `Vec` and return it from `update`.
                    - Inside the loop, `item` is the row's own value.
                    - A list that never changes needs no key.
                "#)
                Note(kind = "warning") {
                    Prose(md = r#"
                        Loop over the signal itself. `for item in items.get()` reads the list once, and never
                        shows a later one. The `snapshot-loop` lint finds it.
                    "#)
                }
                Prose(md = r#"
                    A row that keeps its key keeps the `item` it was built with. For a list whose rows are
                    edited in place, give each item [a signal of its own](/core/async-and-lifecycle#handlers).
                "#)
            }

            Section(id = "appear", title = "Animate in and out") {
                Prose(md = r#"
                    An `if` removes its branch at once. `presence` keeps it until it has finished leaving.
                    `enter` is where the block starts from, and `exit` is where it goes. Both can change the
                    opacity, the position and the scale.
                "#)
                Example(file = "notice") { Notice() }
                Prose(md = r#"
                    For a plain fade, `PresenceAnim::fade(200, Easing::EaseOut)` is shorter.

                    The `presence` itself has to stay for its exit to play. If the whole screen closes, the
                    block goes with it at once.
                "#)
            }

            Section(id = "move", title = "Move something that stays") {
                Prose(md = r#"
                    To move something that is already there, make a value with `animated!`, bind it to a view,
                    and tell it where to go. A move that is under way turns from where it is.
                "#)
                Example(file = "nudge") { Nudge() }
                Prose(md = r#"
                    Fading something to nothing this way doesn't remove it: it is still there, and still takes
                    up its place. Use `presence` for what comes and goes.

                    `timeline!` starts several animations at set times. Its timers stop when the component
                    goes.
                "#)
            }
        }
    }
}
