//! `/core/async-and-lifecycle`

use docs_kit::{Code, DocPage, Example, Note, Prose, Section};
use idealyst::{component, ui, Element};

use crate::examples::answers::Answers;
use crate::examples::check_stock::CheckStock;
use crate::examples::find_people::FindPeople;
use crate::examples::place_order::PlaceOrder;
use crate::examples::seconds::SecondsShown;
use crate::examples::visits::Visits;

/// Load and save data, and clean up after a component.
#[component(declarative)]
pub fn AsyncAndLifecyclePage() -> Element {
    ui! {
        DocPage(
            title = "Async and lifecycle",
            summary = "Load and save data in the background, and clean up when a component is removed.",
        ) {
            Prose(md = r#"
                Loading and saving take time, and the person using your app may do something else before they
                finish: type another letter, press the button again, or leave the screen. The functions on this
                page handle those cases for you.
            "#)

            Section(id = "load", title = "Load data") {
                Prose(md = r#"
                    Use `resource` to load something that depends on a signal. It calls your function with the
                    signal's value, and calls it again whenever the value changes. `loading`, `error` and `data`
                    tell you what to show.
                "#)
                Example(file = "find_people") { FindPeople() }
                Prose(md = r#"
                    If the value changes while a request is still running, idealyst cancels that request and
                    starts a new one. A slow answer to an old search can't replace the newer result. The request
                    is also cancelled when the component is removed. To load again with the same value, call
                    `refetch()`.

                    Because a request can be cancelled partway, use a resource only for reading. For saving, use
                    a mutation, described next.

                    Don't load data from an effect. Each run would start another request without cancelling the
                    one before. The `load-in-effect` lint warns you about this.
                "#)
            }

            Section(id = "save", title = "Save, send or submit") {
                Prose(md = r#"
                    Use `mutation` for work that starts when someone asks for it, like pressing a button. Call
                    `trigger` to start it, and show its progress with `loading`, `error` and `data`. Try
                    pressing this button several times:
                "#)
                Example(file = "place_order") { PlaceOrder() }
                Prose(md = r#"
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
                "#)
            }

            Section(id = "once", title = "Do something once") {
                Prose(md = r#"
                    When you just need to wait for one result, use `spawn_then`. The first argument is the work
                    to wait for, and the second is a closure that receives the result.
                "#)
                Example(file = "check_stock") { CheckStock() }
                Prose(md = r#"
                    If the component is removed while you're waiting, the work still finishes, but the closure
                    doesn't run. So it's safe to write to the component's signals in the closure.
                "#)
                Note(kind = "warning") {
                    Prose(md = r#"
                        Don't write to a signal after an `.await` in a task started with `spawn_detached`. If the
                        component has been removed by then, its signals no longer exist and the write panics. The
                        `signal-across-await` lint warns you about this.
                    "#)
                }
            }

            Section(id = "loop", title = "Keep something running") {
                Prose(md = r#"
                    For a loop or a stream that should run for as long as the component is on the screen, use
                    `spawn_scoped`. idealyst stops it when the component is removed, so you can write to signals
                    after an `.await` here.
                "#)
                Example(file = "seconds") { SecondsShown() }
                Prose(md = r#"
                    It can stop at any `.await`, so don't use it for saving. To stop it earlier yourself, call
                    `abort()` on the `ScopedTask` it returns.

                    For a timer, use `after_ms_scoped(ms, …)`, and to run code on every frame, use
                    `raf_loop_scoped(…)`. Both stop when the component is removed.

                    If your app also renders pages on a server, make sure the loop can end. The server waits for
                    all tasks to finish before it sends the page.
                "#)
            }

            Section(id = "leave", title = "Clean up when a component is removed") {
                Prose(md = r#"
                    idealyst frees a component's signals, memos and effects, and handles its tasks as described
                    above. If you've opened something else, such as a connection, close it in `on_scope_drop`.
                "#)
                Example(file = "visits") { Visits() }
            }

            Section(id = "handlers", title = "Create signals in a handler") {
                Prose(md = r#"
                    You normally create signals while a component is being built, and they are freed with it.
                    Sometimes you need one later, for example when a press adds a row that has its own text. Wrap
                    that handler in `handle(…)` so that the signals it creates also belong to the component.
                "#)
                Example(file = "answers") { Answers() }
                Prose(md = r#"
                    You don't need `handle` for a closure that you write directly in a component's prop, such as
                    `Button(on_click = move || …)`, because idealyst adds it for you. In other handlers, creating
                    a signal without it panics with `idealyst[created-outside-build]`.

                    Create effects in the component's body only. In a handler, each press would add another one.
                    The `create-in-handler` lint finds both mistakes.
                "#)
            }

            Section(id = "server", title = "The server in these examples") {
                Prose(md = r#"
                    The examples don't use a real server. They call these functions, which wait a moment and then
                    return an answer:
                "#)
                Code(file = "server")
            }
        }
    }
}
