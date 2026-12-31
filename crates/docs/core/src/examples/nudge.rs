use std::time::Duration;

use idealyst::animation::{AnimProp, SpringTo, TweenTo};
use idealyst::{animated, component, ui, Element, Ref, ViewHandle};

use crate::examples::look::LookStyles;

/// Moves a box that is already on the screen.
#[component]
pub fn Nudge() -> Element {
    let panel: Ref<ViewHandle> = Ref::new();
    let x = animated!(0.0_f32);
    x.bind(panel, AnimProp::TranslateX);

    let (left, right) = (x.clone(), x);
    ui! {
        view(style = LookStyles::column()) {
            view(style = LookStyles::panel(), bind = panel) { text { "Move me" } }
            view(style = LookStyles::row()) {
                button(
                    label = "Glide left",
                    on_click = move || {
                        let there = TweenTo::new(-60.0, Duration::from_millis(400));
                        left.animate(there.ease_out())
                    },
                    style = LookStyles::button(),
                )
                button(
                    label = "Spring right",
                    on_click = move || right.animate(SpringTo::new(60.0)),
                    style = LookStyles::button(),
                )
            }
        }
    }
}
