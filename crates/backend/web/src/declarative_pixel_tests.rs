//! What Chromium paints for idea-ui and idea-ui-layout components that
//! moved (or are about to move) to `#[component(declarative)]`: the pixel
//! half of the migration's look check, beside the server snapshots in each
//! crate's `tests/declarative_snapshots.rs`. Those show the rules; this shows the client's own style path, laid out and painted.
//!
//! The pictures are compared between two runs on one machine, one built
//! before a rewrite and one after. They aren't committed, because fonts
//! differ from machine to machine:
//!
//! ```sh
//! WASM_TEST_SCREENSHOTS=/tmp/before scripts/wasm-test-headless.sh --filter declarative_pixels -p backend-web --lib
//! # rewrite, then the same with /tmp/after
//! for f in /tmp/before/*.png; do cmp "$f" "/tmp/after/$(basename "$f")"; done
//! ```
//!
//! Without `WASM_TEST_SCREENSHOTS` the test only checks that every state
//! mounts and has a size.

use std::cell::RefCell;
use std::rc::Rc;

use icons_lucide::LIST_FILTER;
use idea_ui::{
    tone, variant, Button, Center, Divider, DividerAxis, Field, Link, Spacer, Spinner, SpinnerSize, Stack, StackAxis,
    StackGap,
};
use idea_ui_layout::{
    BottomInset, DialogFooter, FieldGrid, FieldGridRow, Flow, FlowStep, SheetHeading, Toolbar, ToolbarButton, ToolbarSearch,
};
use runtime_core::{signal, ui, Element};
use runtime_scene::{realize, Registry};
use runtime_vocabulary::view;
use runtime_world::World;
use wasm_bindgen_test::*;
use web_glue::JsValue;

use crate::WebBackend;

wasm_bindgen_test_configure!(run_in_browser);

async fn sleep_ms(ms: i32) {
    let promise = web_glue::js::Promise::new(&mut |resolve, _reject| {
        web_glue::dom::window().unwrap().set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, ms).unwrap();
    });
    let _ = web_glue::JsFuture::new(&promise).await;
}

/// Ask the script that drives this browser for a picture of a
/// `width`×`height` window, and wait until it is taken. Does nothing when
/// the run asked for no pictures.
async fn screenshot(name: &str, width: u32, height: u32) {
    let window: JsValue = web_glue::dom::window().unwrap().into();
    let wanted = web_glue::js::Reflect::get(&window, &JsValue::from_str("__wasmTestScreenshots"));
    if !wanted.is_ok_and(|v| v.as_bool() == Some(true)) {
        return;
    }
    let root = web_glue::dom::window().unwrap().document().unwrap().document_element().unwrap();
    root.set_attribute("data-screenshot", &format!("{name} {width} {height}")).unwrap();
    for _ in 0..200 {
        sleep_ms(50).await;
        if root.get_attribute("data-screenshot").is_none() {
            return;
        }
    }
    panic!("the driver never took {name}");
}

fn field(label: &'static str) -> Element {
    ui! { Field(label = Some(label.to_string()), value = signal(String::new()), on_change = |_: String| {}) }
}

fn toolbar_button(count: usize, compact: bool) -> Element {
    ui! { ToolbarButton(label = "Filter".to_string(), icon = Some(LIST_FILTER), count = count, compact = compact) }
}

fn search(term: &'static str) -> Element {
    let term = signal(term.to_string());
    ui! { ToolbarSearch(value = term, placeholder = "Search".to_string()) }
}

/// One component state a line, in the order the pictures show them.
fn states() -> Vec<Element> {
    let grid = |columns: usize| {
        ui! {
            FieldGrid(columns = columns) {
                field("First name")
                field("Last name")
                FieldGridRow { field("Notes") }
            }
        }
    };
    vec![
        grid(1),
        grid(2),
        grid(3),
        ui! {
            Toolbar(
                start = Some(ui! { text { "42 headings" } }),
                end = Some(ui! {
                    Stack(axis = StackAxis::Row, gap = StackGap::Sm) {
                        search("north")
                        toolbar_button(2, false)
                    }
                }),
                below = Some(ui! { text { "This week" } }),
            )
        },
        ui! { Toolbar(end = Some(toolbar_button(0, false))) },
        ui! {
            DialogFooter {
                Button(label = "Cancel", variant = variant::Ghost, tone = tone::Neutral)
                Button(label = "Save")
            }
        },
        ui! { SheetHeading(text = "Group by".to_string()) },
        // In a row each, so a badge stands on its own glyph's corner.
        ui! {
            Stack(axis = StackAxis::Row, gap = StackGap::Lg) {
                toolbar_button(0, false)
                toolbar_button(1, false)
                search("")
                search("north")
            }
        },
        ui! {
            Stack(axis = StackAxis::Row, gap = StackGap::Lg) {
                toolbar_button(0, true)
                toolbar_button(3, true)
                toolbar_button(12, true)
            }
        },
    ]
}

/// idea-ui's layout pieces and spinners.
fn basics() -> Vec<Element> {
    vec![
        ui! { Center { text { "Centred" } Button(label = "Under it") } },
        ui! { Stack(axis = StackAxis::Row) { text { "Title" } Spacer() text { "Save" } } },
        ui! { Divider() },
        ui! {
            Stack(axis = StackAxis::Row, gap = StackGap::Lg) {
                text { "Left" }
                Divider(axis = DividerAxis::Vertical)
                text { "Right" }
            }
        },
        ui! {
            Stack(axis = StackAxis::Row, gap = StackGap::Lg) {
                Spinner()
                Spinner(size = SpinnerSize::Large)
            }
        },
    ]
}

/// A flow's step list: a done row that goes back, the step on show and one
/// ahead. A phone keeps the list in a closed sheet.
fn flow() -> Vec<Element> {
    let steps = vec![
        FlowStep::new("Shifts").status(Some("Two shifts".to_string())),
        FlowStep::new("Crew"),
        FlowStep::new("Notes").optional(),
    ];
    let on_step: Option<Rc<dyn Fn(usize)>> = Some(Rc::new(|_| {}));
    vec![ui! {
        view {
            Flow(
                header = ui! { text { "New day" } },
                steps = steps,
                current = 1_usize,
                on_step = on_step,
                body = ui! { text { "The step's content" } },
                actions = ui! { Button(label = "Next") },
            )
        }
    }]
}

/// Links of both kinds, and the block that keeps a scroller clear of the
/// bottom safe area, between two lines so that its height shows.
fn links() -> Vec<Element> {
    let on_press: Option<Rc<dyn Fn()>> = Some(Rc::new(|| {}));
    vec![
        ui! { Link(label = "Read the docs", url = "https://example.com/docs") },
        ui! { Link(label = "Show 1 archived", on_press = on_press) },
        ui! {
            Stack(axis = StackAxis::Row, gap = StackGap::Lg) {
                text { "Before" }
                Link(label = "In a row", url = "mailto:info@example.com")
                text { "After" }
            }
        },
        ui! { view { text { "Last row" } BottomInset() text { "Under the inset" } } },
    ]
}

async fn draw(name: &str, width: u32, height: u32, states: fn() -> Vec<Element>) {
    crate::tests::install_mount();
    crate::scheduler::install_scheduler();
    let backend = Rc::new(RefCell::new(WebBackend::new("#app")));
    crate::install_global_self(&backend);
    let mut registry: Registry<WebBackend> = Registry::new();
    runtime_vocabulary::register_builtins(&mut registry);
    let registry = Rc::new(registry);
    let world = World::new();
    // A spinner turns for ever: hold every animation at its first frame.
    let still = web_glue::dom::window().unwrap().document().unwrap().create_element("style").unwrap();
    still.set_text_content(Some("*, *::before, *::after { animation-play-state: paused !important; }"));
    web_glue::dom::window().unwrap().document().unwrap().head().unwrap().append_child(&still).unwrap();
    let mut count = 0;
    let realized = world.enter(|| {
        idea_theme::theme::install_idea_theme(idea_theme::theme::light_theme());
        runtime_vocabulary::glue::viewport_size()
            .set(runtime_vocabulary::glue::ViewportSize::new(width as f32, height as f32));
        let states = states();
        count = states.len();
        let sheet = states.into_iter().fold(view(), |sheet, state| sheet.child(view().child(state).build()));
        realize(&backend, &registry, sheet.build())
    });
    let root = realized.collect_nodes().pop().expect("one root");
    let document = web_glue::dom::window().unwrap().document().unwrap();
    // Over the test runner's own page, whose text grows as tests finish,
    // and without its scrollbar.
    let page = document.document_element().unwrap();
    page.set_attribute("style", "overflow:hidden").unwrap();
    let host = document.create_element("div").unwrap();
    host.set_attribute(
        "style",
        "position:fixed;inset:0;z-index:2147483647;background:#fff;padding:16px;overflow:hidden",
    )
    .unwrap();
    host.append_child(&root).unwrap();
    document.get_element_by_id("app").unwrap().append_child(&host).unwrap();
    for _ in 0..4 {
        world.flush();
        sleep_ms(20).await;
    }

    let sheet = host.first_element_child().expect("the sheet is mounted");
    let rows = sheet.children();
    assert_eq!(rows.length() as usize, count, "every state mounts");
    for at in 0..rows.length() {
        let row = rows.item(at).unwrap();
        assert!(row.get_bounding_client_rect().height() > 0.0, "state {at} draws something: {}", row.outer_html());
    }
    screenshot(name, width, height).await;
    drop(realized);
    host.remove();
    page.remove_attribute("style").unwrap();
    still.remove();
}

#[wasm_bindgen_test]
async fn declarative_pixels_on_a_desktop() {
    draw("layout-desktop", 1280, 800, states).await;
}

#[wasm_bindgen_test]
async fn declarative_pixels_on_a_phone() {
    draw("layout-phone", 390, 1200, states).await;
}

#[wasm_bindgen_test]
async fn declarative_pixels_of_basics_on_a_desktop() {
    draw("basics-desktop", 1280, 800, basics).await;
}

#[wasm_bindgen_test]
async fn declarative_pixels_of_basics_on_a_phone() {
    draw("basics-phone", 390, 800, basics).await;
}

#[wasm_bindgen_test]
async fn declarative_pixels_of_a_flow_on_a_desktop() {
    draw("flow-desktop", 1280, 800, flow).await;
}

#[wasm_bindgen_test]
async fn declarative_pixels_of_a_flow_on_a_phone() {
    draw("flow-phone", 390, 800, flow).await;
}

#[wasm_bindgen_test]
async fn declarative_pixels_of_links_on_a_desktop() {
    draw("links-desktop", 1280, 800, links).await;
}

#[wasm_bindgen_test]
async fn declarative_pixels_of_links_on_a_phone() {
    draw("links-phone", 390, 800, links).await;
}
