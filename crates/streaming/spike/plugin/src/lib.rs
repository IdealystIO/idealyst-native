//! A plugin implementing `spike-points`' points under its own names: `Tab`
//! twice, `Changed` against the older version of its parameters, and the
//! point the app never offers.

use runtime_core::{implements, signal, ui, Element, ReadSignal, Signal};
use spike_points::{Changed, Head, Tab, Unoffered};

/// A tab with state of its own, the app's live `title`, and a button that
/// writes the app's `picks`.
#[implements(Tab, name = "pr")]
fn PullRequestTab(head: Head, title: ReadSignal<String>, picks: Signal<i64>) -> Element {
    let taps = signal(0i64);
    let id = head.id;
    ui! {
        view() {
            text { "pr {id} sees {title}" }
            text { "pr taps {taps}" }
            button(label = "pr tap", on_click = move || taps.update(|t| t + 1))
            button(label = "pr pick", on_click = move || picks.update(|p| p + 1))
            button(label = "pr boom", on_click = move || panic!("pr exploded"))
        }
    }
}

/// The same point again, under another name.
#[implements(Tab, name = "checks")]
fn ChecksTab(head: Head, title: ReadSignal<String>, picks: Signal<i64>) -> Element {
    let name = head.title;
    ui! {
        view() {
            text { "checks for {name}: {title}" }
            button(label = "checks pick", on_click = move || picks.update(|p| p + 10))
        }
    }
}

/// Built against the point's older parameters (no `extra`).
#[implements(Changed)]
fn Old(title: String) -> Element {
    ui! { text { "old {title}" } }
}

#[implements(Unoffered, name = "u")]
fn Stray(title: String) -> Element {
    ui! { text { "stray {title}" } }
}
