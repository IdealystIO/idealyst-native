//! The want's "done when" on web (DOM backend, headless Chrome): the
//! settings fixture drawn live, each component built through the preview
//! table (a wasm bundle has no `inventory`), found by its node ids, and a
//! press running the model's `set` action.
//!
//! `idealyst build --web` writes the table from the linked module's
//! preview exports and installs it from `main`; a `cargo test` binary has
//! no such step, so the test reads the same exports through JS.
#![cfg(target_arch = "wasm32")]

use design_live::DesignView;
use design_live_web::{model, palette};
use js_sys::{Function, Object, Reflect};
use runtime_core::{signal, ui};
use runtime_vocabulary::previews::{self, PreviewFn};
use runtime_vocabulary::robot::{Query, Robot};
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_test::*;

wasm_bindgen_test_configure!(run_in_browser);

/// Install the preview table from this module's own exports: each
/// `__idealyst_table_preview__…` export returns its entry's address.
fn install_previews_from_own_exports() -> usize {
    let exports: Object = wasm_bindgen::exports().unchecked_into();
    let mut entries = Vec::new();
    for name in Object::keys(&exports).iter() {
        let name = name.as_string().unwrap();
        if !name.starts_with("__idealyst_table_preview__") {
            continue;
        }
        let f: Function = Reflect::get(&exports, &JsValue::from_str(&name)).unwrap().unchecked_into();
        let addr = f.call0(&JsValue::UNDEFINED).unwrap().as_f64().unwrap() as u32 as usize;
        // SAFETY: a preview registration export returns a `&'static
        // PreviewFn` (`__preview_fn_entry!`).
        entries.push(unsafe { &*(addr as *const PreviewFn) });
    }
    previews::install_table(&entries);
    entries.len()
}

fn mount_point(id: &str) -> String {
    let document = web_glue::dom::window().unwrap().document().unwrap();
    let el = document.create_element("div").unwrap();
    el.set_id(id);
    document.body().unwrap().append_child(&el).unwrap();
    format!("#{id}")
}

async fn microtask() {
    let promise = web_glue::js::Promise::resolve(&web_glue::JsValue::UNDEFINED);
    let _ = web_glue::JsFuture::new(&promise).await;
}

#[wasm_bindgen_test]
async fn live_renders_fixture_settings_screen_on_web() {
    // A crate nothing names is not linked, and then nothing of it is
    // exported: an app links its kit by using it, a test by naming it.
    let _ = idea_ui_layout::PageVariant::Content;
    let installed = install_previews_from_own_exports();
    assert!(installed > 20, "the kit's preview builders are exported: {installed}");
    Robot::new().reset();
    let selector = mount_point("design");
    let (model, palette) = (model(), palette());
    backend_web::newcore::start_in(&selector, |_| {}, move || {
        idea_ui::install_idea_theme(idea_ui::light_theme());
        let model = signal(model.clone());
        ui! { DesignView(model = model.read_only(), palette = palette.clone()) }
    });
    microtask().await;

    let robot = Robot::new();
    for label in ["Settings", "Profile", "Product updates", "Delete workspace"] {
        assert!(robot.find(Query::label_contains(label)).is_some(), "{label} is drawn");
    }
    for id in ["page", "hdr", "sw1", "del"] {
        assert!(robot.find(Query::test_id(id)).is_some(), "node `{id}` is tagged");
    }
    assert!(robot.find(Query::label_contains("Delete this workspace?")).is_none(), "the dialog starts closed");
    let del = robot.find(Query::test_id("del")).unwrap();
    robot.click(&del).expect("clicks");
    microtask().await;
    assert!(robot.find(Query::label_contains("Delete this workspace?")).is_some(), "ask_delete opened the dialog");
}
