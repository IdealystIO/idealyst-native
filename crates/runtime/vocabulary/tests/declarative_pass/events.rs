// Every row of spec 5.13's handler table in a declarative body, for `Event`
// props and for the callback props of older components, with the closures
// those write. Functions are marked, and reached by name, by path, through
// a `use`, a glob and a crate path.
use std::rc::Rc;

use runtime_macros::{component, declarative_fn, ui};
#[allow(unused_imports)]
use runtime_vocabulary::glue::*;

mod actions {
    use runtime_macros::declarative_fn;

    /// Save the row.
    #[declarative_fn]
    pub fn save(_id: String) {}

    #[declarative_fn]
    pub fn save_as(_id: String, _name: String) {}

    pub mod more {
        #[runtime_macros::declarative_fn]
        pub fn log(_count: u32, _on: bool) {}

        #[runtime_macros::declarative_fn]
        pub fn archive() {}
    }
}
mod action {
    pub mod toast {
        #[runtime_macros::declarative_fn(name = "toast.show")]
        pub fn show(_message: String) {}
    }
}
use actions::more::*;
use actions::save;

#[declarative_fn]
fn close() {}

fn navigate(_route: &str) {}

#[derive(Clone, PartialEq)]
pub struct SignupForm {
    pub id: String,
}

#[component(declarative)]
pub fn Pad(#[prop(args(x, y))] dragged: Event<(f32, f32)>, #[prop(required)] submit: Event<SignupForm>) -> Element {
    ui! { SignupBox(on_dragged = dragged, on_submit = submit) }
}

#[component]
pub fn SignupBox(dragged: Event<(f32, f32)>, submit: Event<SignupForm>) -> Element {
    ui! { pressable(on_click = move || { dragged.emit((1.0, 2.0)); submit.emit(SignupForm { id: "a".into() }) }) }
}

#[component(declarative)]
pub fn Row(
    #[prop(default = false)] checked: bool,
    id: String,
    url: String,
    #[prop(updates = checked)] change: Event<bool>,
    remove: Event<()>,
    #[prop(args(id, name))] rename: Event<(String, String)>,
    moved: Event<(f32, f32)>,
    picked: Event<String>,
) -> Element {
    ui! {
        view {
            if remove.is_set() { pressable(on_click = remove) }
            pressable(on_click = change(checked.not()))
            toggle(value = checked, on_change = change)
            toggle(value = checked, on_change = change(payload))
            toggle(value = checked, on_change = remove())
            text_input(value = id, on_change = rename(id, payload))
            Pad(on_dragged = moved(payload.1, payload.0), on_submit = picked(payload.id))
            Pad(on_dragged = moved, on_submit = [picked(payload.id), save(payload.id)])
            pressable(on_click = save(id))
            pressable(on_click = actions::save_as(id, "copy"))
            pressable(on_click = crate::actions::more::log(3, checked))
            pressable(on_click = navigate("settings"))
            pressable(on_click = open_url(url))
            pressable(on_click = action::toast::show("Saved"))
            pressable(on_click = [save(id), archive(), close(), remove])
        }
    }
}

#[component(declarative)]
pub fn OldRow(
    #[prop(default = false)] checked: bool,
    on_change: Option<Rc<dyn Fn(bool)>>,
    #[prop(required)] on_remove: Rc<dyn Fn()>,
    on_moved: Option<Rc<dyn Fn(f32, f32)>>,
) -> Element {
    ui! {
        view {
            pressable(on_click = on_change(checked.not()))
            Pad(on_dragged = on_moved(payload.1, payload.0), on_submit = on_remove())
            pressable(on_click = [close(), on_remove])
            // A callback isn't `Copy`: named alone or in a closure, it moves.
            toggle(value = checked, on_change = on_change)
            pressable(on_click = move || on_remove())
        }
    }
}

fn main() {}
