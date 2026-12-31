//! `/core/async-and-lifecycle`

use docs_kit::{Code, DocPage, Example, Note, Prose, Section};
use idealyst::{component, ui, Element};

use crate::examples::answers::Answers;
use crate::examples::check_stock::CheckStock;
use crate::examples::find_people::FindPeople;
use crate::examples::place_order::PlaceOrder;
use crate::examples::seconds::SecondsShown;
use crate::examples::visits::Visits;

/// Load, save, and stop when a component goes.
#[component(declarative)]
pub fn AsyncAndLifecyclePage() -> Element {
    ui! {
        DocPage(
            title = "Async and lifecycle",
            summary = "Load and save without holding up the screen, and stop when a component goes.",
        ) {
            Section(id = "load", title = "Load data") {
                Prose(md = r#"
                    `resource(signal, fetch)` calls `fetch` with the signal's value now, and again each time
                    it changes. Read the answer with `data`, `error` and `loading`.
                "#)
                Example(file = "find_people") { FindPeople() }
                Prose(md = r#"
                    A new value stops the request before it, so a slow old answer can't replace a new one.
                    Leaving the screen stops it too. `refetch()` asks again with the same value.

                    That makes `fetch` a place to read and never to save: it can stop at any `.await`. Don't
                    load in an effect. An effect that runs again starts another request and leaves the first
                    one going. The `load-in-effect` lint finds it.
                "#)
            }

            Section(id = "save", title = "Save, send, submit") {
                Prose(md = r#"
                    `mutation(action)` is work that starts when you say so. `trigger` starts it, and `data`,
                    `error` and `loading` follow it. Press this one several times:
                "#)
                Example(file = "place_order") { PlaceOrder() }
                Prose(md = r#"
                    `.concurrency(…)` says what a second `trigger` does while the first is still going:

                    | Policy | A trigger while busy | When the component goes | Use it for |
                    |---|---|---|---|
                    | `All`, the default | Starts too. Only the latest result is kept. | All finish. | Saves |
                    | `Latest` | Stops the one before it. | It stops. | Filters, previews |
                    | `IgnoreWhileBusy` | Is ignored. | It finishes. | Submit, load more |
                    | `Queue` | Waits its turn. | The current one finishes. The waiting ones never start. | Saves that have to arrive in order |

                    To do something with the result, `m.run(input).await` returns it. `reset()` clears it.
                    `.named("order")` lets a test wait for the work by that name.
                "#)
            }

            Section(id = "once", title = "Run something once") {
                Prose(md = r#"
                    `spawn_then(future, then)` waits for the future and gives its result to a closure. If the
                    component is gone by then, the work still finishes, but the closure doesn't run.
                "#)
                Example(file = "check_stock") { CheckStock() }
                Note(kind = "warning") {
                    Prose(md = r#"
                        Don't write to a signal after an `.await` in a task you started with
                        `spawn_detached`. The component may be gone by then, its signals with it, and the
                        write panics. Put the waiting in the future and every signal in the closure. The
                        `signal-across-await` lint finds the other way.
                    "#)
                }
            }

            Section(id = "loop", title = "Run while it's on the screen") {
                Prose(md = r#"
                    `spawn_scoped` runs a future until the component goes, and then drops it. It is the one
                    kind of task that can write to signals after an `.await`. Use it for a stream or a loop,
                    and never for a save, which it could cut in half.

                    If your app also draws its pages on a server, the loop has to be able to end. The server
                    waits for every task before it sends the page.
                "#)
                Example(file = "seconds") { SecondsShown() }
                Prose(md = r#"
                    It returns a `ScopedTask`, whose `abort()` stops it early. For a timer,
                    `after_ms_scoped(ms, …)` runs once and `raf_loop_scoped(…)` runs every frame. Both stop
                    with the component.
                "#)
            }

            Section(id = "leave", title = "When a component goes") {
                Prose(md = r#"
                    A component's signals, memos, effects and tasks go when it does. There is nothing for you
                    to call. For something else you opened, `on_scope_drop` runs a closure at that moment.
                "#)
                Example(file = "visits") { Visits() }
            }

            Section(id = "handlers", title = "Make signals in a handler") {
                Prose(md = r#"
                    A handler runs long after its component was built. It can read and write any signal, but
                    a signal made there would belong to nothing. `handle(…)`, called in the component's body,
                    gives it an owner: what the handler makes is freed with the component.
                "#)
                Example(file = "answers") { Answers() }
                Prose(md = r#"
                    A closure written straight into a component's handler prop, such as
                    `Button(on_click = move || …)`, already has this. Without it, `signal` panics with
                    `idealyst[created-outside-build]`.

                    Make effects in the component's body and not in a handler, where each press would start
                    another. The `create-in-handler` lint finds both.
                "#)
            }

            Section(id = "server", title = "The server in these examples") {
                Prose(md = "The examples above ask this file, which waits a moment and answers.")
                Code(file = "server")
            }
        }
    }
}
