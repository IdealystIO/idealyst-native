//! Real-browser layout of idea-ui-layout's `PageHeader` at a phone's
//! width: what only a browser's flex sizing of a `<button>` shows (a
//! Taffy row keeps an icon button at its content width, the browser
//! squeezes it). Run as `tests.rs`'s module docs describe.

use std::cell::RefCell;
use std::rc::Rc;

use runtime_scene::{realize, Registry};
use runtime_vocabulary::view;
use runtime_world::World;
use wasm_bindgen_test::*;

use crate::WebBackend;

wasm_bindgen_test_configure!(run_in_browser);

fn harness() -> (Rc<RefCell<WebBackend>>, Rc<Registry<WebBackend>>, World) {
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
    (backend, Rc::new(registry), World::new())
}

async fn settle(world: &World) {
    for _ in 0..4 {
        world.flush();
        let promise = web_glue::js::Promise::new(&mut |resolve, _reject| {
            web_glue::dom::window().unwrap().set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, 20).unwrap();
        });
        let _ = web_glue::JsFuture::new(&promise).await;
    }
}

fn noop() -> Rc<dyn Fn()> {
    Rc::new(|| {})
}

/// Mount `build` in a 390px host, the viewport reported as a phone's.
async fn mount_phone(build: impl FnOnce() -> runtime_scene::Element) -> (web_glue::dom::Element, World, runtime_scene::Realized<web_glue::dom::Node>) {
    let (backend, registry, world) = harness();
    let realized = world.enter(|| {
        // A theme whose `spacing.sm` (an icon button's padding) is 4px, as
        // the reporting app's is: the 32px button's content is then 26px
        // wide, so the browser can squeeze the button to it. With the
        // default 8px the content is wider than the button and it cannot.
        let mut theme = idea_theme::theme::light_theme();
        theme.spacing.sm = 4.0;
        idea_theme::theme::install_idea_theme(theme);
        runtime_vocabulary::glue::viewport_size().set(runtime_vocabulary::glue::ViewportSize::new(390.0, 800.0));
        let tree = build();
        realize(&backend, &registry, view().child(tree).build())
    });
    let root = realized.collect_nodes().pop().expect("one root");
    let doc = web_glue::dom::window().unwrap().document().unwrap();
    let host = doc.create_element("div").unwrap();
    host.set_attribute("style", "width:390px;display:flex;flex-direction:column").unwrap();
    host.append_child(&root).unwrap();
    doc.get_element_by_id("app").unwrap().append_child(&host).unwrap();
    settle(&world).await;
    (host, world, realized)
}

fn labelled(host: &web_glue::dom::Element, label: &str) -> web_glue::dom::DomRect {
    host.query_selector(&format!("[aria-label=\"{label}\"]"))
        .unwrap()
        .unwrap_or_else(|| panic!("no control named {label:?}: {}", host.inner_html()))
        .get_bounding_client_rect()
}

/// CrewForge: on a phone, a long title ("US Customs Invoice (USMCA)", the
/// last crumb of a trail) squeezed the primary's glyph button to about
/// 26×34 beside a 34×34 ⋮: a flex row shrinks every item in proportion to
/// its size, the title and the buttons together, and the button had
/// content narrower than itself to shrink to. The verbs keep their size;
/// the title gives.
#[wasm_bindgen_test]
async fn regression_a_long_title_does_not_squeeze_the_phone_header_buttons() {
    use idea_ui_layout::{layout_labels, Action, PageHeader, PageHeaderProps};
    let (host, _world, realized) = mount_phone(|| {
        PageHeader(PageHeaderProps {
            title: runtime_vocabulary::glue::Reactive::Static("US Customs Invoice (USMCA) for shipment 4471".into()),
            actions: vec![
                Action::new("Add line", noop()).icon(icons_lucide::PLUS).primary(),
                Action::new("Export", noop()).icon(icons_lucide::DOWNLOAD),
            ],
            menu: vec![Action::new("Archive", noop())],
            ..Default::default()
        })
    })
    .await;
    let primary = labelled(&host, "Add line");
    let more = labelled(&host, &layout_labels().more_actions);
    assert!(
        (primary.width() - more.width()).abs() < 0.5 && primary.width() >= primary.height() - 0.5,
        "the primary's glyph button keeps the ⋮'s size: {}x{} vs {}x{}",
        primary.width(),
        primary.height(),
        more.width(),
        more.height()
    );
    assert!(more.right() <= host.get_bounding_client_rect().right() + 0.5, "the ⋮ stays inside the row");
    drop(realized);
}
