//! #4242: a safe-area constant and a framework enum as a prop type are
//! values a declarative component may hold.

use runtime_macros::{component, ui};
#[allow(unused_imports)]
use runtime_vocabulary::glue::*;

#[component(declarative)]
pub fn Seat(#[prop(static)] target: LinkTarget, #[prop(static)] side: ElementSide, keyboard: KeyboardKind) -> Element {
    ui! {
        view(safe_area = SafeAreaSides::BOTTOM) {
            if side == ElementSide::Above { text { "Above" } }
            if keyboard.eq(KeyboardKind::Email) { text { "Email" } }
            link(external = "https://example.com", target = target) { text { "Docs" } }
        }
    }
}

fn main() {
    let _ = Seat;
}
