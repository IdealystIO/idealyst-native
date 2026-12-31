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
            Prose(md = r#"
                Inside `ui!` you can use Rust's own `if`, `match` and `for`. When a signal they depend on
                changes, idealyst adds and removes the elements for you.
            "#)

            Section(id = "if", title = "Show and hide") {
                Prose(md = r#"
                    Use `if` to show something only while a condition is true. You can leave out the `else`.
                "#)
                Example(file = "show_details") { ShowDetails() }
                Prose(md = r#"
                    Try counting up, then hide the details and show them again. The count is back at 0. Hiding
                    a branch removes its components along with their signals, and showing it builds new ones. If
                    a value should survive, create its signal outside the `if` and pass it in.

                    The condition can be a signal, a memo or a prop, or an expression that reads one, such as
                    `if name.get().is_empty()`. If it only uses a plain `bool`, it's checked once and never
                    again.
                "#)
            }

            Section(id = "match", title = "Choose between several") {
                Prose(md = "Use `match` when there are more than two possibilities, like the steps of a form.")
                Example(file = "steps") { Steps() }
                Prose(md = r#"
                    The current arm stays in place until the value changes. Setting `step` to the value it
                    already has doesn't rebuild anything.

                    For a prop that is an `Option`, write `if let Some(name) = title`. As long as there is a
                    value, the branch stays and `name` updates inside it.
                "#)
            }

            Section(id = "for", title = "Repeat for each item") {
                Prose(md = r#"
                    To show a list, loop over a signal that holds a `Vec`, and give each item a key that
                    identifies it.
                "#)
                Example(file = "shopping_list") { ShoppingList() }
                Prose(md = r#"
                    When the list changes, idealyst compares the new keys with the old ones. It builds rows for
                    new keys, removes the rows whose keys are gone, and moves the rest without rebuilding them.
                    That's why a row keeps what someone typed in it when another row is removed.

                    For this to work, the key has to stay with its item. Use an id, and not the position in the
                    list, and make sure no two items share one. A list that never changes doesn't need a key.

                    To change the list, use `update` to return a new `Vec`, as `add` does above.
                "#)
                Note(kind = "warning") {
                    Prose(md = r#"
                        Write `for item in items`, and not `for item in items.get()`. The second one reads the
                        list once and doesn't show later changes. The `snapshot-loop` lint warns you about it.
                    "#)
                }
                Prose(md = r#"
                    A row isn't rebuilt when its item changes but its key doesn't, so it would keep showing the
                    old item. If people can edit the items in place, store the part that changes in
                    [a signal inside each item](/core/async-and-lifecycle#handlers).
                "#)
            }

            Section(id = "appear", title = "Animate something in and out") {
                Prose(md = r#"
                    An `if` removes its branch immediately, which leaves no time for a closing animation. Use
                    `presence` instead. It takes the same kind of condition, and waits for the exit animation to
                    finish before removing the content.
                "#)
                Example(file = "notice") { Notice() }
                Prose(md = r#"
                    `enter` describes where the content animates from, and `exit` where it animates to. Both can
                    change its opacity, position and scale. For a simple fade, use
                    `PresenceAnim::fade(200, Easing::EaseOut)`.

                    The exit animation only plays if the `presence` itself is still there. If the screen that
                    contains it closes, everything disappears together.
                "#)
            }

            Section(id = "move", title = "Animate something that stays") {
                Prose(md = r#"
                    To move something that's already on the screen, create a value with `animated!`, bind it to a
                    property of a view, and call `animate` with where it should go.
                "#)
                Example(file = "nudge") { Nudge() }
                Prose(md = r#"
                    You can start a new animation while another is still running. It continues from wherever the
                    view is at that moment. To start several at set times, use `timeline!`.

                    If you fade something out this way, it's invisible but still takes up space and responds to
                    presses. Use `presence` if it should be removed.
                "#)
            }
        }
    }
}
