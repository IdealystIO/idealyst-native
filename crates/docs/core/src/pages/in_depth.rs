//! `/core/in-depth`

use docs_kit::{Code, DocPage, Example, Note, Prose, Section};
use idealyst::{component, ui, Element};

use crate::examples::cart::CartButtons;
use crate::examples::load_more::LoadMore;
use crate::examples::reader_name::Profile;
use crate::examples::save_button::SaveButton;

/// How updates run, and what to do when one doesn't.
#[component(declarative)]
pub fn InDepthPage() -> Element {
    ui! {
        DocPage(
            title = "Reactivity in depth",
            summary = "How an update runs, the tools you need now and then, and what each error means.",
        ) {
            Prose(md = r#"
                [Signals](/core/signals), [derived values](/core/derived-values) and
                [effects](/core/effects) cover most apps. This page is for when they aren't enough.
            "#)

            Section(id = "update", title = "How an update runs") {
                Prose(md = r#"
                    A write is staged. The value you gave it waits, and every read still gives the old one.
                    When the handler, timer or task that made the write returns, idealyst does this:

                    1. It commits every staged write. A signal whose value ends up the same as before wakes
                       nobody, even if it changed and changed back on the way.
                    2. It runs the memos that read a changed signal. Each runs after the memos it reads.
                    3. It runs the effects, and updates the text, props, branches and lists in the same way.
                       Each runs once, however many of its signals changed.
                    4. If any of those wrote to a signal, it starts again from 1.

                    There is no `batch` to call: writes in one handler already land together. `set_always` and
                    `touch` wake their readers whatever the comparison says.

                    An `.await` ends a handler's turn. What was written before it lands there, so the lines
                    on either side of an `.await` can see different values, or a component that has gone.
                "#)
            }

            Section(id = "compare", title = "Compare values your own way") {
                Prose(md = r#"
                    `memo_with` takes the comparison that decides whether its readers run.
                "#)
                Code(file = "close_enough")
                Prose(md = r#"
                    It still needs `PartialEq` on the type, as every signal does. For a type from another
                    crate that has none, `ByIdentity` compares which object it is. `ByIdentityArc` does the
                    same for an `Arc`.
                "#)
                Code(file = "by_identity")
            }

            Section(id = "props", title = "What a prop is") {
                Prose(md = r#"
                    A component's prop declared as `label: String` arrives as a `Reactive<String>`: a fixed
                    value, or one that follows something. It is `Copy`, and `get` reads it. Like a signal, it
                    belongs to the component that made it, and it is gone when that component is.

                    `LiveValue<T>` is the same choice as a value you own. It is `Clone`, and belongs to
                    nobody. `rx!(…)` makes one. Use it in data that is built in a handler or kept in a signal,
                    such as the options of a select. It turns into a `Reactive` wherever a prop asks for one.

                    - To treat a fixed value and a live one differently, match on `prop.live()`, which is
                      `LiveValue::Static(value)` or `LiveValue::Dynamic(read)`. `Reactive` has no `==`.
                    - `if`, `if let` and `match` in `ui!` follow a prop of the component they are in. In a
                      plain function, or on a field such as `props.size`, write `match size.get() { … }`.
                    - `for` follows a `Vec` prop declared `#[prop(reactive)]`.
                    - Don't make a `Reactive` in an effect. Each run adds one that lasts as long as the app.
                      The `reactive-in-effect` lint finds it.

                    `derived(…)` is something else, despite its name: it picks a stylesheet's variant from a
                    signal.
                "#)
            }

            Section(id = "reducer", title = "Put every change in one place") {
                Prose(md = r#"
                    `reducer(start, next)` returns a signal and a function to send it actions. `next` takes
                    the state and an action, and returns the new state. Two actions sent from one handler add
                    up, and every action wakes the readers, even one that changes nothing.
                "#)
                Example(file = "cart") { CartButtons() }
                Prose(md = r#"
                    `async_reducer(state, perform, apply)` does it for work that takes time. `perform` does
                    the work, and `apply` puts its result into a signal you already have. It takes the same
                    [`.concurrency(…)`](/core/async-and-lifecycle#save) as a mutation.
                "#)
                Example(file = "load_more") { LoadMore() }
            }

            Section(id = "context", title = "Reach a value from anywhere below") {
                Prose(md = r#"
                    `provide(value)` offers a value to everything the component builds. `inject::<T>()` finds
                    the nearest one, or `None`.
                "#)
                Example(file = "reader_name") { Profile() }
                Prose(md = r#"
                    - It is found by its type. Give each value a type of its own, or two `String`s would
                      hide each other.
                    - It reaches what the component builds, now or later, and nothing beside it. A dialog
                      built at the top of the app doesn't see what a screen provides.
                    - It goes when the component that provided it does.
                    - Call `inject` in the component's body, and move the value into your handlers. In a
                      handler it finds whichever one was provided last, anywhere in the app.

                    For something the whole app shares, `unscope` makes it belong to the app:
                "#)
                Code(file = "app_wide")
            }

            Section(id = "cancel", title = "Stop work a future doesn't own") {
                Prose(md = r#"
                    Stopping a resource or a mutation drops its future, and a `net` request or a server
                    function inside it stops too. For work that goes on without the future, such as a callback
                    you gave a platform, use the cancel token. A resource passes it to `fetch` as the second
                    argument, and `mutation_with_cancel` does for an action.
                "#)
                Code(file = "preview")
                Prose(md = r#"
                    `cancel.on_cancel(…)` runs a closure, `cancel.cancelled().await` waits for it, and
                    `client.get(url).cancel_on(&cancel)` ties a request sent from elsewhere to it.
                "#)
            }

            Section(id = "anchor", title = "When a reply is lost") {
                Prose(md = r#"
                    `spawn_then` belongs to the control whose handler called it. If that control goes, the
                    closure doesn't run. That matters when the handler itself replaces the control, as this
                    one does with its button. Take the component's `ScopeAlive` in the body and pass it to
                    `spawn_then_in`, and the reply belongs to the component.
                "#)
                Example(file = "save_button") { SaveButton() }
                Prose(md = r#"
                    With `spawn_then` here, "Saving…" would never go away. The `spawn-then-handler-anchor`
                    lint finds it. idea-ui's `Button` does this for you.

                    A press that closes its own dialog or menu is covered as well: the reply runs while
                    whatever opened it is still there. If you build an overlay of your own from primitives,
                    call `mark_overlay()` in its body to get the same.

                    `spawn_detached` belongs to nothing. Use it for work that has to finish wherever the
                    reader goes, such as an upload, and write to no signal in it.
                "#)
            }

            Section(id = "branches", title = "How branches are built") {
                Prose(md = r#"
                    `if` in `ui!` becomes a call to `when`, and `match` a call to `switch`. Write the `ui!`
                    form: it works out for you whether a condition can change. The `prefer-ui-control-flow`
                    lint points out a direct call.

                    - A condition can change if it reads a signal or calls anything. A literal, a plain
                      `bool`, or a comparison with no call in it is decided once. `.clone()` and `.as_ref()`
                      don't count as calls.
                    - A branch never sees the state that closes it. In
                      `if user.get().is_some() { text { move || user.get().unwrap().name } }`, setting `user`
                      to `None` drops the text before it could run.
                    - Several nodes in a branch join the parent as they are. If you want a box around them,
                      write a `view`.
                    - `touch()` doesn't rebuild a `match`, because the value is the same. To force it, match
                      on a pair with a counter in it, and add one to the counter.
                "#)
            }

            Section(id = "errors", title = "What each error means") {
                Prose(md = r#"
                    | You see | Why | Do this |
                    |---|---|---|
                    | `idealyst[created-outside-build]` | A signal, memo, effect or `inject` in a plain handler, a timer or a task | Make the handler with [`handle`](/core/async-and-lifecycle#handlers), or make the signal in the component's body |
                    | `idealyst[stale-signal-handle]` | A signal was used after its component went | Use `spawn_then` for work that waits. Keep a value that has to outlive a component further up |
                    | `idealyst[staged-read]`, logged | `get` right after `set` | Use `update`, or keep the new value in a `let` |
                    | `on_cleanup called outside an effect` | `on_cleanup` in a component's body | Use `on_scope_drop` |
                    | `flush did not settle` | Two effects set each other off, or one sets itself off | Read with `peek` in one of them |
                    | `RefCell already borrowed` | A write to a signal inside `some_ref.with(…)` | Return the value from `with`, then write |
                    | Nothing: a part of the screen stays as it was | A `let` read the signal once | Use a `memo`, or read it in the condition |
                    | Nothing: the web page freezes | A future that wakes itself each time it is polled | Wake it from the event it waits for |

                    A write to a signal after the whole app has closed does nothing. A read panics.
                "#)
                Note() {
                    Prose(md = r#"
                        Run `idealyst lint` first. It finds most of these before the app does.
                    "#)
                }
            }
        }
    }
}
