//! `/core/effects`

use docs_kit::{Code, DocPage, Example, Note, Prose, Section};
use idealyst::{component, ui, Element};

use crate::examples::after_typing::AfterTyping;
use crate::examples::change_log::ChangeLog;
use crate::examples::follow_when::FollowWhen;
use crate::examples::last_change::LastChange;

/// Run code when a value changes.
#[component(declarative)]
pub fn EffectsPage() -> Element {
    ui! {
        DocPage(title = "Effects", summary = "Run code when a value changes.") {
            Prose(md = r#"
                An effect is a block of code that runs again when a signal it reads changes. Use one for work
                that happens outside your `ui!`, such as writing to a log, saving a file or controlling a video
                player.
            "#)

            Section(id = "make", title = "Make an effect") {
                Prose(md = r#"
                    Put the code in `effect!({ … })` inside your component. It runs once right away, and then
                    each time one of the signals it read changes. It stops when the component is removed.
                "#)
                Example(file = "change_log") { ChangeLog() }
                Prose(md = r#"
                    You often don't need one. `ui!` already updates the values it shows, a
                    [memo](/core/derived-values) computes a value from others, and a
                    [resource](/core/async-and-lifecycle#load) loads data.

                    Write a block inside the macro, and not a closure. `effect!(move || { … })` compiles, but
                    the closure never runs.
                "#)
            }

            Section(id = "follow", title = "When it runs") {
                Prose(md = r#"
                    Each time an effect runs, idealyst notes which signals it reads, and those are the ones that
                    will run it again. This matters when a read is inside an `if`. The effect below reads `count`
                    only when `follow` is true, so pressing Add one doesn't run it until you press Follow.
                "#)
                Example(file = "follow_when") { FollowWhen() }
                Prose(md = r#"
                    To use a signal's value without running again when it changes, read it with `peek`. If the
                    read happens inside a function you call, wrap the call in `untrack(|| …)`.
                "#)
            }

            Section(id = "changes", title = "Skip the first run") {
                Prose(md = r#"
                    If you only care about changes, use `on_defer`. You name the signal to watch, and it calls
                    your closure with the new value and the old one each time that signal changes.
                "#)
                Example(file = "last_change") { LastChange() }
                Prose(md = r#"
                    Other signals you read in the closure don't cause it to run. `on` works the same way, but
                    also runs once at the start.
                "#)
            }

            Section(id = "clean-up", title = "Clean up after a run") {
                Prose(md = r#"
                    When an effect starts something, such as a timer, it usually has to stop it before starting
                    the next one. Pass `on_cleanup` a closure that does this. It runs before the effect runs
                    again, and once more when the component is removed.

                    This effect waits half a second after each key you type. Typing another letter cancels the
                    timer from the one before, so the text only updates when you pause:
                "#)
                Example(file = "after_typing") { AfterTyping() }
                Prose(md = r#"
                    You can also use the function `effect(move || …)` and return the clean-up closure from it.

                    `on_cleanup` only works inside an effect, and panics anywhere else. To clean up when a
                    component is removed, use [`on_scope_drop`](/core/async-and-lifecycle#leave).
                "#)
            }

            Section(id = "loops", title = "Avoid loops") {
                Note(kind = "warning") {
                    Prose(md = r#"
                        If an effect writes to a signal that it also reads, each run causes another one. After
                        100 runs in a row the app panics with `flush did not settle`. To avoid this, read the
                        value with `peek`, or change it with `update`. Neither one subscribes the effect to the
                        signal.
                    "#)
                }
            }

            Section(id = "watch", title = "Effects outside a component") {
                Prose(md = r#"
                    An effect made with `effect!` stops when its component is removed. For a service that you
                    start with the app, there is no component to tie it to, so use `watch`. It returns a
                    `Subscription`, and the effect runs until you drop that.
                "#)
                Code(file = "insets")
                Prose(md = r#"
                    If the effect should run for as long as the app does, call `.leak()` on the subscription.
                    Like `effect!`, you can only call `watch` while the app or a component is being built, and
                    not in a handler.
                "#)
            }
        }
    }
}
