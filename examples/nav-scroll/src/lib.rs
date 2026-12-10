//! `nav-scroll` — navigators moving the scroll view around their outlet.
//!
//! One page scroller (`test_id = "page"`) wraps a swap navigator's outlet,
//! as a website's layout does. Its screens:
//!
//! - `/a` and `/b`: tall tabs, kept mounted (`LazyPersistent`). Selecting
//!   one starts a tab never shown at its top; going back to a tab returns
//!   to where it was left.
//! - `/stack`: a nested stack with no scroller of its own, so it scrolls
//!   the page. Its list is tall and its detail short: popping back to a
//!   deep offset has to be written again after the layout pass, because
//!   until then the page scroller still has the short detail's height.
//! - `/off`: a nested swap with `scroll_restoration(false)` and its own
//!   scroller (`test_id = "off-scroll"`), which keeps its offset across
//!   its screens.
//!
//! Driven by the Robot: `set_scroll` on the scrollers, `navigate` on the
//! navigators, `inspect_element(state)` for the offset.

use idealyst::builders::{navigator_outlet, scroll_view, stack_navigator, swap_navigator, view};
use runtime_core::{stylesheet, ui, Color, Element, Route};

const TAB_A: Route<()> = Route::new("tab_a", "/a");
const TAB_B: Route<()> = Route::new("tab_b", "/b");
const STACK: Route<()> = Route::new("stack", "/stack");
const OFF: Route<()> = Route::new("off", "/off");

const LIST: Route<()> = Route::new("list", "/");
const DETAIL: Route<()> = Route::new("detail", "/detail");

const OFF_X: Route<()> = Route::new("off_x", "/");
const OFF_Y: Route<()> = Route::new("off_y", "/y");

stylesheet! {
    pub Root<()> {
        base(_t) {
            flex_grow: 1.0,
            background: Color("#f7f8fb".into()),
        }
    }
}

stylesheet! {
    pub Fill<()> {
        base(_t) {
            flex_grow: 1.0,
        }
    }
}

stylesheet! {
    pub Rows<()> {
        base(_t) {
            padding: 12,
            gap: 12,
        }
    }
}

/// A screen `rows` rows tall, each row naming the screen and its index.
fn tall(label: &'static str, rows: usize) -> Element {
    ui! {
        view(style = Rows()) {
            for i in 0..rows {
                text { format!("{label} row {i}") }
            }
        }
    }
}

/// The stack nested in `/stack`: a long list and a short detail.
fn stack_section() -> Element {
    stack_navigator(&LIST)
        .screen(LIST, |_| tall("List", 120))
        .screen(DETAIL, |_| tall("Detail", 3))
        .nav_label("stack")
        .build()
}

/// The swap nested in `/off`: it owns its scroller and opts out.
fn off_section() -> Element {
    swap_navigator(&OFF_X)
        .screen(OFF_X, |_| tall("Off X", 120))
        .screen(OFF_Y, |_| tall("Off Y", 120))
        .scroll_restoration(false)
        .nav_label("off")
        .layout(|| {
            scroll_view()
                .test_id("off-scroll")
                .style(Fill())
                .child(navigator_outlet())
                .build()
        })
        .build()
}

pub fn app() -> Element {
    swap_navigator(&TAB_A)
        .screen(TAB_A, |_| tall("Tab A", 120))
        .screen(TAB_B, |_| tall("Tab B", 120))
        .screen(STACK, |_| stack_section())
        .screen(OFF, |_| off_section())
        .nav_label("tabs")
        .layout(|| {
            view()
                .style(Root())
                .child(
                    scroll_view()
                        .test_id("page")
                        .style(Fill())
                        .child(navigator_outlet())
                        .build(),
                )
                .build()
        })
        .build()
}

/// The Android wrapper's entry.
pub fn scene_app() -> Element {
    app()
}

/// SDK-handler registration seam. This app registers nothing.
pub fn register_scene_extensions<H: runtime_scene::Host>(
    _registry: &mut runtime_scene::Registry<H>,
) {
}
