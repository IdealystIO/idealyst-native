//! A plugin implementing `spike-points`' points under its own names: `Tab`
//! twice, `Changed` against the older version of its parameters, the point
//! the app never offers, and `Panel` from the app's idea-ui components.

use idea_ui::components::card;
use idea_ui::{tone, Button, Card, Tag};
use runtime_core::{handle, implements, inject, signal, ui, Element, ReadSignal, Signal};
use spike_points::{Accent, Changed, Head, Panel, Tab, Unoffered};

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

/// The app's idea-ui components (each an import of the app's copy), keyed
/// values (a card variant, tones) and context (`Accent`): everything a
/// bundle reaches through the app's component table, which on web is the
/// table the build generates.
#[implements(Panel, name = "card")]
fn CardPanel(title: String) -> Element {
    let accent = inject::<Accent>().map(|a| a.name).unwrap_or_else(|| "none".to_string());
    let presses = signal(0i64);
    ui! {
        Card(variant = card::variant::Elevated, tone = Some(tone::Info.into())) {
            text { "{title}" }
            Tag(label = format!("accent {accent}"), tone = tone::Success)
            Button(label = "card press".to_string(), tone = tone::Primary, on_click = handle(move || presses.update(|p| p + 1)))
            text { "presses {presses}" }
        }
    }
}
