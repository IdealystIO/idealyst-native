//! Real-browser layout of a long unbroken text value: a path, a URL or
//! an id wider than its column breaks inside the column, as a native
//! label breaks it (`css::TEXT_WRAP_RESET`). Run as `tests.rs`'s module
//! docs describe.

use std::cell::RefCell;
use std::rc::Rc;

use runtime_scene::{realize, Registry};
use runtime_vocabulary::view;
use runtime_world::World;
use wasm_bindgen_test::*;

use crate::WebBackend;

wasm_bindgen_test_configure!(run_in_browser);

/// The reported value: a path with no space to break at.
const PATH: &str = "/Users/nicho/Development/crewforge-rs/crates/app-main/src/screens";

/// LumiTask #2872 (ade's session panel): `LabelValue`'s value column was
/// 172px wide, but a path in it with no space to break at ran 231px past
/// it, and the panel's clip cut it off. The value breaks inside its
/// column.
#[wasm_bindgen_test]
async fn regression_a_long_unbroken_label_value_wraps_inside_its_column() {
    use idea_ui_layout::{LabelValue, LabelValueProps};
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
        let tree = LabelValue(LabelValueProps {
            label: "Folder".into(),
            value: runtime_vocabulary::glue::Reactive::Static(Some(PATH.into())),
            ..Default::default()
        });
        realize(&backend, &registry, view().child(tree).build())
    });
    let root = realized.collect_nodes().pop().expect("one root");
    let host = document.create_element("div").unwrap();
    host.set_attribute("style", "width:200px;overflow:hidden;display:flex;flex-direction:column").unwrap();
    host.append_child(&root).unwrap();
    app.append_child(&host).unwrap();
    for _ in 0..4 {
        world.flush();
        let promise = web_glue::js::Promise::new(&mut |resolve, _reject| {
            web_glue::dom::window().unwrap().set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, 20).unwrap();
        });
        let _ = web_glue::JsFuture::new(&promise).await;
    }

    // The deepest element holding the path's text.
    let all = host.query_selector_all("*").unwrap();
    let value = (0..all.length())
        .filter_map(|i| all.item(i))
        .filter_map(|n| web_glue::JsCast::dyn_into::<web_glue::dom::Element>(n).ok())
        .filter(|e| e.text_content().as_deref() == Some(PATH))
        .last()
        .unwrap_or_else(|| panic!("no element holds the path: {}", host.inner_html()));
    let host_right = host.get_bounding_client_rect().right();
    assert!(
        value.scroll_width() <= value.client_width() + 1,
        "the path breaks inside its box: scrollWidth {} > clientWidth {}\n{}",
        value.scroll_width(),
        value.client_width(),
        host.inner_html()
    );
    assert!(
        value.get_bounding_client_rect().right() <= host_right + 0.5,
        "the path's box stays inside the column"
    );
    assert!(value.get_bounding_client_rect().height() > 30.0, "the path takes more than one line");
    drop(realized);
}
