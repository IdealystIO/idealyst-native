//! `/core/effects`

use docs_kit::{Code, DocPage, Example, Note, Prose, Section};
use idealyst::{component, ui, Element};

use crate::examples::after_typing::AfterTyping;
use crate::examples::change_log::ChangeLog;
use crate::examples::follow_when::FollowWhen;
use crate::examples::last_change::LastChange;

/// Do something when a value changes.
#[component(declarative)]
pub fn EffectsPage() -> Element {
    ui! {
        DocPage(title = "Effects", summary = "Do something when a value changes.") {
            Section(id = "make", title = "Make an effect") {
                Prose(md = r#"
                    `effect!({ … })` runs its block once, and again each time a signal it read changes. It
                    belongs to the component it is made in, and stops when that component goes.
                "#)
                Example(file = "change_log") { ChangeLog() }
                Prose(md = r#"
                    Use one to reach something outside the screen: a log, a saved file, a player. You rarely
                    need one to show a value, because `ui!` already follows what it reads. To work a value
                    out from others use a [memo](/core/derived-values), and to load data use a
                    [resource](/core/async-and-lifecycle#load).

                    The macro takes a block. `effect!(move || { … })` compiles, but it only makes a closure
                    that nothing runs.
                "#)
            }

            Section(id = "follow", title = "What it follows") {
                Prose(md = r#"
                    An effect follows what it read the last time it ran. This one reads `count` only while
                    `follow` is true, so until then a new count doesn't run it.
                "#)
                Example(file = "follow_when") { FollowWhen() }
                Prose(md = r#"
                    To read a signal and not follow it, use `peek`. `untrack(|| …)` does the same for
                    everything read inside it, including in functions you call.
                "#)
            }

            Section(id = "changes", title = "Only on a change") {
                Prose(md = r#"
                    `on_defer(signal, |now, before| …)` skips the first run. It follows only the signal you
                    name, whatever the closure reads. `on` is the same, but also runs at the start.
                "#)
                Example(file = "last_change") { LastChange() }
            }

            Section(id = "clean-up", title = "Clean up") {
                Prose(md = r#"
                    `on_cleanup` runs a closure before the effect runs again, and when it stops. Use it to
                    let go of what this run started. Here, each key cancels the timer of the one before.
                "#)
                Example(file = "after_typing") { AfterTyping() }
                Prose(md = r#"
                    The function `effect(move || …)` lets the closure return its clean-up, which does the
                    same as `on_cleanup`.

                    `on_cleanup` works only inside an effect, and panics elsewhere. To clean up after a
                    component, use [`on_scope_drop`](/core/async-and-lifecycle#leave).
                "#)
            }

            Section(id = "watch", title = "Outside a component") {
                Prose(md = r#"
                    `watch` is for something no component owns, such as a service you make when the app
                    starts. It returns a `Subscription`. Keep that for as long as the effect should run:
                    dropping it stops the effect and runs its clean-up.
                "#)
                Code(file = "insets")
                Prose(md = r#"
                    For an effect that should last as long as the app, call `.leak()` on the subscription.
                    Like `effect!`, `watch` has to be made while the app or a component is being built.
                "#)
            }

            Section(id = "loops", title = "Loops") {
                Note(kind = "warning") {
                    Prose(md = r#"
                        An effect that writes to a signal it follows runs itself again. After 100 rounds the
                        app panics with `flush did not settle`, so a loop can't hang it. Read the value with
                        `peek`, or change it with `update`, and the effect doesn't follow it.
                    "#)
                }
            }
        }
    }
}
