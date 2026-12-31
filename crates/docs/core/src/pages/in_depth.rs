//! `/core/in-depth`

use docs_kit::{Code, DocPage, Example, Note, Prose, Section};
use idealyst::{component, ui, Element};

use crate::examples::cart::CartButtons;
use crate::examples::load_more::LoadMore;
use crate::examples::reader_name::Profile;
use crate::examples::save_button::SaveButton;

/// How updates run, less common tools, and errors.
#[component(declarative)]
pub fn InDepthPage() -> Element {
    ui! {
        DocPage(
            title = "Reactivity in depth",
            summary = "How an update runs, tools you'll need less often, and what each error means.",
        ) {
            Prose(md = r#"
                [Signals](/core/signals), [derived values](/core/derived-values) and
                [effects](/core/effects) are enough for most apps. Come here when you want to know more about how
                they work, or when something isn't updating as you expect.
            "#)

            Section(id = "errors", title = "Errors and what to do") {
                Note() {
                    Prose(md = "Start with `idealyst lint`. It finds most of these before you run the app.")
                }
                Prose(md = r#"
                    | What you see | What happened | What to do |
                    |---|---|---|
                    | `idealyst[created-outside-build]` | You created a signal, memo or effect, or called `inject`, in a plain handler, a timer or a task | Wrap the handler in [`handle`](/core/async-and-lifecycle#handlers), or create the signal in the component's body |
                    | `idealyst[stale-signal-handle]` | You used a signal after its component was removed | Use `spawn_then` when you wait for something. If the value should outlive the component, create it further up |
                    | `idealyst[staged-read]` in the log | You called `get` right after `set` | Use `update`, or keep the new value in a `let` |
                    | `on_cleanup called outside an effect` | You called `on_cleanup` in a component's body | Use `on_scope_drop` |
                    | `flush did not settle` | An effect keeps triggering itself, or two effects trigger each other | Read the signal with `peek` in one of them |
                    | `RefCell already borrowed` | You wrote to a signal inside `some_ref.with(…)` | Return the value from `with`, then write it |
                    | Part of the screen doesn't update | A signal was read once, into a `let` | Use a `memo`, or read the signal in the condition itself |
                    | The web page freezes | A future wakes itself every time it's polled | Wake it from the event it's waiting for |

                    Writing to a signal after the whole app has closed does nothing. Reading one panics.
                "#)
            }

            Section(id = "update", title = "How an update runs") {
                Prose(md = r#"
                    When you write to a signal, idealyst holds on to the new value until the handler, timer or
                    task that wrote it returns. Reads give you the old value until then. After that:

                    1. All the new values are stored. A signal that ends up with the value it started with
                       doesn't cause any updates, even if it changed in between.
                    2. Memos that read a changed signal are recomputed. If one memo reads another, they run in the
                       right order.
                    3. Effects run, and text, props, branches and lists update. Each one runs once, even if several
                       of its signals changed.
                    4. If any of those wrote to a signal, the steps repeat from the start.

                    This means you don't need a `batch` function, because all the writes in one handler are already
                    applied together. `set_always` and `touch` cause an update even when the value is the same.

                    In async code, an `.await` counts as returning. Values you wrote before it are applied while you
                    wait, and by the time the code continues, other values may have changed too.
                "#)
            }

            Section(id = "compare", title = "Compare values your own way") {
                Prose(md = r#"
                    A memo updates what reads it when its result is no longer equal to the last one. To decide for
                    yourself what counts as equal, use `memo_with`. Here, small changes are ignored:
                "#)
                Code(file = "close_enough")
                Prose(md = r#"
                    The type still has to implement `PartialEq`, as it does for every signal. If it comes from
                    another crate and doesn't, wrap it in `ByIdentity`, which treats two values as equal when they
                    are the same object in memory. Use `ByIdentityArc` for an `Arc`.
                "#)
                Code(file = "by_identity")
            }

            Section(id = "context", title = "Share a value without passing it down") {
                Prose(md = r#"
                    When many components need the same value, such as the signed-in user, passing it through every
                    layer gets tedious. Call `provide` in a component near the top, and `inject` in any component
                    below it.
                "#)
                Example(file = "reader_name") { Profile() }
                Prose(md = r#"
                    `inject` looks the value up by its type and returns the nearest one, or `None`. That's why the
                    name above has a type of its own: if you provided two plain `String`s, the second would hide
                    the first.

                    Only components built inside the provider can find the value. A dialog that is built at the top
                    of the app doesn't see what a screen provides. The value is removed along with the component that
                    provided it.

                    Call `inject` in the component's body, and use the result in your handlers. Inside a handler,
                    `inject` returns whichever value was provided last anywhere in the app, which may not be the one
                    you want.

                    To share something with the entire app, create it inside `unscope`, so that it doesn't belong to
                    any one component:
                "#)
                Code(file = "app_wide")
            }

            Section(id = "reducer", title = "Keep every change in one place") {
                Prose(md = r#"
                    When a value can change in many ways, it helps to describe them all in one function. `reducer`
                    takes a starting state and a function that receives the state and an action, and returns the new
                    state. It gives you a signal to read and a function to send actions with.
                "#)
                Example(file = "cart") { CartButtons() }
                Prose(md = r#"
                    If one handler sends two actions, the second one starts from the result of the first. Every
                    action causes an update, even if the state stays the same.

                    `async_reducer` does the same for work that takes time. You give it a signal, a function that
                    does the work, and a function that adds the result to the signal's value.
                "#)
                Example(file = "load_more") { LoadMore() }
                Prose(md = "It accepts the same [`.concurrency(…)`](/core/async-and-lifecycle#save) policies as a mutation.")
            }

            Section(id = "props", title = "How props work") {
                Prose(md = r#"
                    When you declare a prop as `label: String`, your component receives a `Reactive<String>`. It holds
                    either a fixed value or one that changes, depending on what the caller passed. Call `get` to read
                    it. Like a signal, it belongs to a component and is freed with it.

                    `LiveValue<T>` is similar, but doesn't belong to a component, so you can create one in a handler
                    or store it in a signal. Use it for props inside your own data, such as the options of a select.
                    `rx!(…)` creates one, and it converts to a `Reactive` when you pass it to a prop.

                    - To handle fixed and changing values differently, match on `prop.live()`. It returns
                      `LiveValue::Static(value)` or `LiveValue::Dynamic(read)`.
                    - In a component, `if`, `if let` and `match` in `ui!` update when a prop changes. In a plain
                      function, or for a field such as `props.size`, call `get` yourself: `match size.get() { … }`.
                    - `for` updates when a `Vec` prop changes only if you declare it `#[prop(reactive)]`.
                    - Don't create a `Reactive` in an effect. Each run would add one that is never freed while the
                      app is open. The `reactive-in-effect` lint warns you about this.

                    You may also come across `derived(…)`. It isn't for props: it chooses a stylesheet's variant from
                    a signal.
                "#)
            }

            Section(id = "branches", title = "How if and match work in ui!") {
                Prose(md = r#"
                    `ui!` turns an `if` into a call to `when`, and a `match` into a call to `switch`. You could call
                    those yourself, but the `prefer-ui-control-flow` lint will ask you not to, because `ui!` also works
                    out whether the condition can change:

                    - A condition can change if it reads a signal or calls a function. A literal, a plain `bool` or a
                      comparison without a call is checked once. Calls to `.clone()` and `.as_ref()` don't count.
                    - When a condition becomes false, the branch is removed before anything inside it updates. In
                      `if user.get().is_some() { text { move || user.get().unwrap().name } }`, the `unwrap` is safe,
                      because the text is gone before it could see `None`.
                    - If a branch contains several elements, they're added directly to the parent. If you want a box
                      around them, add a `view`.
                    - Calling `touch()` on a signal doesn't rebuild a `match` on it, because the value is the same. To
                      force a rebuild, match on a pair that includes a counter, and increase the counter.
                "#)
            }

            Section(id = "cancel", title = "Cancel work that runs elsewhere") {
                Prose(md = r#"
                    When idealyst cancels a resource or a mutation, it drops the future. Requests made with `net` and
                    calls to server functions inside it stop too. Other work might carry on, for example a job you
                    handed to the platform with a callback. To stop that as well, use the cancel token.
                "#)
                Code(file = "preview")
                Prose(md = r#"
                    A resource passes the token to your function as the second argument. For a mutation, use
                    `mutation_with_cancel`. You can run a closure on cancellation with `cancel.on_cancel(…)`, wait for
                    it with `cancel.cancelled().await`, or attach a request to it with
                    `client.get(url).cancel_on(&cancel)`.
                "#)
            }

            Section(id = "anchor", title = "When a result never arrives") {
                Prose(md = r#"
                    `spawn_then` ties its closure to the button or other control whose handler called it. If that
                    control is removed while you wait, the closure doesn't run. This can catch you out when the handler
                    itself removes the control, as it does here by replacing the button with "Saving…". With
                    `spawn_then`, that text would stay forever.

                    To tie the closure to the component instead, get its `ScopeAlive` in the body and pass it to
                    `spawn_then_in`:
                "#)
                Example(file = "save_button") { SaveButton() }
                Prose(md = r#"
                    idea-ui's `Button` does this for you. The `spawn-then-handler-anchor` lint finds places where you
                    need it.

                    A button that closes its own dialog or menu isn't a problem. The closure runs as long as whatever
                    opened the dialog is still there. If you build your own overlay from the basic elements, call
                    `mark_overlay()` in its body to get the same behavior.

                    For work that must finish even if the person leaves the screen, such as an upload, use
                    `spawn_detached`, and don't write to any signals in it.
                "#)
            }
        }
    }
}
