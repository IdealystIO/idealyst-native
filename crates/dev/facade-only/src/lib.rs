//! An app written against the `idealyst` facade alone. It compiles only if
//! every path the framework macros emit, and every author item it imports,
//! resolves through `idealyst`. Built for the host and for wasm32 by
//! `cargo check -p facade-only [--target wasm32-unknown-unknown]`.

pub mod macros;

use idealyst::scene::{Host, Registry};
use idealyst::{component, declarative_fn, effect, handle, memo, signal, ui, Element, Event, Handler, Signal};

/// A component with inline props, one optional handler.
#[component]
fn Badge(label: String, on_press: Option<Handler>) -> Element {
    let pressed = signal(0u32);
    let press: Handler = handle(move || {
        pressed.set(pressed.peek() + 1);
        if let Some(cb) = &on_press {
            cb();
        }
    });
    ui! {
        view {
            text { "[ {label} ]" }
            button(label = "press".to_string(), on_click = press)
            text { move || format!("pressed {}", pressed.get()) }
        }
    }
}

#[declarative_fn]
fn archive(_id: String) {}

/// A declarative component: its handlers and the check of the function one
/// calls resolve through the facade too.
#[component(declarative)]
fn Row(id: String, checked: bool, change: Event<bool>) -> Element {
    ui! {
        view {
            toggle(value = checked, on_change = change)
            pressable(on_click = [archive(id), change(checked.not())])
        }
    }
}

/// State, a memo, an effect, a keyed list, a branch, a task, and a
/// handler that creates state the component owns.
#[component]
fn Root() -> Element {
    let items: Signal<Vec<u32>> = signal(vec![1, 2, 3]);
    let total = memo(move || items.get().iter().sum::<u32>());
    let note = signal(String::new());
    effect!({
        note.set(format!("total {}", total.get()));
    });
    idealyst::spawn_then(async { 4u32 }, move |n: u32| {
        items.update(|v| {
            let mut v = v.clone();
            v.push(n);
            v
        })
    });
    let add: Handler = handle(move || {
        let extra = signal(10u32);
        items.update(|v| {
            let mut v = v.clone();
            v.push(extra.peek());
            v
        })
    });
    ui! {
        view {
            Badge(label = "facade".to_string())
            text { move || note.get() }
            button(label = "add".to_string(), on_click = add)
            Row(id = "a", checked = false, on_change = move |_: bool| note.set("changed".into()))
            if total.get() > 5 {
                text { "big" }
            }
            for n in items, key = n {
                text { "{n}" }
            }
        }
    }
}

pub fn app() -> Element {
    ui! { Root() }
}

/// The registration seam, named through `idealyst::scene`.
pub fn register_scene_extensions<H: Host>(_registry: &mut Registry<H>) {}
