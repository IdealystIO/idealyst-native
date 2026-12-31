use idealyst::{component, reducer, ui, Element};

use crate::examples::look::LookStyles;

#[derive(Clone, PartialEq)]
struct Cart {
    count: u32,
}

enum Change {
    Add(u32),
    Empty,
}

/// Every change to a cart, in one place.
fn next(cart: &Cart, change: Change) -> Cart {
    match change {
        Change::Add(more) => Cart { count: cart.count + more },
        Change::Empty => Cart { count: 0 },
    }
}

/// Changes a cart by saying what happened.
#[component]
pub fn CartButtons() -> Element {
    let (cart, dispatch) = reducer(Cart { count: 0 }, next);
    let dispatch = std::rc::Rc::new(dispatch);
    let empty = dispatch.clone();

    ui! {
        view(style = LookStyles::column()) {
            text { move || format!("{} in the cart", cart.with(|c| c.count)) }
            view(style = LookStyles::row()) {
                button(
                    label = "Add three",
                    on_click = move || dispatch(Change::Add(3)),
                    style = LookStyles::button(),
                )
                button(
                    label = "Empty",
                    on_click = move || empty(Change::Empty),
                    style = LookStyles::button(),
                )
            }
        }
    }
}
