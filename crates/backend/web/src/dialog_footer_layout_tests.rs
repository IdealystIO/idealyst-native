//! Real-browser layout of idea-ui-layout's `DialogFooter` (LumiTask #4380):
//! two `block` buttons share a row in equal widths by the browser shrinking
//! their two `width: 100%` boxes alike, which the Taffy host test
//! (`dialog_footer_layout.rs`) can't show for a `<button>`. The runner's
//! window is wider than `Sm`, whose arm is also a row, so this is the row
//! both forms draw; the phone-only column is the host test's.

use std::cell::RefCell;
use std::rc::Rc;

use runtime_scene::{realize, Registry};
use runtime_vocabulary::view;
use runtime_world::World;
use wasm_bindgen_test::*;

use crate::WebBackend;

wasm_bindgen_test_configure!(run_in_browser);

async fn settle(world: &World) {
    for _ in 0..4 {
        world.flush();
        let promise = web_glue::js::Promise::new(&mut |resolve, _reject| {
            web_glue::dom::window().unwrap().set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, 20).unwrap();
        });
        let _ = web_glue::JsFuture::new(&promise).await;
    }
}

#[wasm_bindgen_test]
async fn regression_4380_two_footer_buttons_share_a_row_equally() {
    use idea_ui::{Button, ButtonProps};
    use idea_ui_layout::DialogFooter;
    use runtime_vocabulary::glue::Reactive;

    let document = web_glue::dom::window().unwrap().document().unwrap();
    if let Some(prior) = document.get_element_by_id("app") {
        prior.remove();
    }
    let app = document.create_element("div").unwrap();
    app.set_id("app");
    document.body().unwrap().append_child(&app).unwrap();
    crate::scheduler::install_scheduler();
    let backend = Rc::new(RefCell::new(WebBackend::new("#app")));
    crate::install_global_self(&backend);
    let mut registry: Registry<WebBackend> = Registry::new();
    runtime_vocabulary::register_builtins(&mut registry);
    let registry = Rc::new(registry);
    let world = World::new();

    let realized = world.enter(|| {
        idea_theme::theme::install_idea_theme(idea_theme::theme::light_theme());
        runtime_vocabulary::glue::viewport_size().set(runtime_vocabulary::glue::ViewportSize::new(390.0, 800.0));
        let button = |label: &'static str| {
            Button(&ButtonProps {
                label: Reactive::Static(label.into()),
                accessibility_label: Some(label.into()),
                block: idea_ui_layout::dialog_block(),
                ..Default::default()
            })
        };
        let footer = DialogFooter(vec![button("Cancel"), button("Delete permanently")]);
        realize(&backend, &registry, view().child(footer).build())
    });
    let root = realized.collect_nodes().pop().expect("one root");
    let host = document.create_element("div").unwrap();
    host.set_attribute("style", "width:358px;display:flex;flex-direction:column").unwrap();
    host.append_child(&root).unwrap();
    document.get_element_by_id("app").unwrap().append_child(&host).unwrap();
    settle(&world).await;

    let rect = |label: &str| {
        host.query_selector(&format!("[aria-label=\"{label}\"]"))
            .unwrap()
            .unwrap_or_else(|| panic!("no control named {label:?}: {}", host.inner_html()))
            .get_bounding_client_rect()
    };
    let (cancel, delete) = (rect("Cancel"), rect("Delete permanently"));
    assert!((cancel.top() - delete.top()).abs() < 0.5, "one row");
    assert!(
        (cancel.width() - delete.width()).abs() < 1.0,
        "equal widths: {} vs {}",
        cancel.width(),
        delete.width()
    );
    assert!(cancel.left() < delete.left(), "the way out on the left");
    assert!(cancel.width() > 150.0, "the two fill the row: {}", cancel.width());
}
