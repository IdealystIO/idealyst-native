use std::collections::BTreeMap;

use design_host::render::{RenderRequest, ThemeChoice};
use design_model::spell::{SpellItem, Spelled};
use design_model::{check, Model, Vocabulary};

fn vocab() -> Vocabulary {
    let mut v = design_host::vocabulary::build("design_fixture");
    design_host::exports::fill(&mut v, std::path::Path::new(env!("CARGO_MANIFEST_DIR")));
    v
}

struct Host(Vocabulary);

impl design_codegen::Speller for Host {
    fn spell(&self, items: &[SpellItem]) -> Result<Vec<Spelled>, String> {
        design_host::spell::spell(&self.0, items)
    }
}

fn load(path: &str) -> Result<Model, String> {
    Model::load(&std::fs::read_to_string(path).map_err(|e| e.to_string())?)
}
fn generated(path: String, code: String) {
    if std::env::var_os("DESIGN_FIXTURE_WRITE").is_some() {
        std::fs::write(&path, &code).unwrap();
    }
    assert_eq!(std::fs::read_to_string(path).unwrap(), code);
}
#[test]
fn primitive_module() {
    let v = vocab();
    let path = "design/tile.screen.json";
    let m = load(path).unwrap();
    assert!(check(&m, &v).is_empty(), "{:?}", check(&m, &v));
    assert_eq!(design_model::outside_kit(&m, &v).len(), 2);
    let out = design_codegen::generate(&m, &v, &Host(v.clone()), path).unwrap();
    generated(out.module_path, out.module);
}

#[test]
fn only_registered_theme_sheets() {
    let mut v = vocab();
    let mut m = load("design/tile.screen.json").unwrap();
    let has = |m: &Model, v: &Vocabulary, code: &str| check(m, v).iter().any(|d| d.code == code);
    m.palette.clear();
    assert!(has(&m, &v, "palette"));
    m.palette.push(design_model::Tier::Primitives);
    v.sheets
        .get_mut("crate::tiles::ProjectTile")
        .unwrap()
        .vocabulary = "ForeignTheme".into();
    assert!(has(&m, &v, "sheet-vocabulary"));
    m.tree.props.insert(
        "style".into(),
        design_model::Value::Sheet("crate::Missing".into()),
    );
    assert!(has(&m, &v, "unknown-sheet"));
    m.tree
        .props
        .insert("style".into(), design_model::Value::Text("#f00".into()));
    assert!(has(&m, &v, "sheet"));
    m.tree
        .props
        .insert("padding".into(), design_model::Value::Number(10.));
    assert!(has(&m, &v, "unknown-prop"));
    assert!(design_codegen::generate(&m, &v, &Host(v.clone()), "bad").is_err());
}
#[test]
fn branded_tile_preview_matches_compiled_sheets() {
    let v = vocab();
    let m = load("design/tile.screen.json").unwrap();
    for width in [390., 1280.] {
        let req = RenderRequest {
            width,
            height: 900.,
            theme: ThemeChoice::App,
            state: BTreeMap::new(),
        };
        let preview = design_host::render(&m, &v, design_fixture::brand::install, &req).unwrap();
        let page = std::thread::spawn(move || {
            backend_ssr::newcore::render_path("/", move || {
                runtime_shared::set_viewport_size(runtime_shared::ViewportSize::new(width, 900.));
                design_fixture::brand::install();
                runtime_core::ui! {design_fixture::design::tile_screen::TileScreen()}
            })
        })
        .join()
        .unwrap();
        assert!(preview.text.contains("Roadmap"));
        assert_eq!(
            design_host::probe::resolve(&page.html, &page.head_css),
            design_host::probe::resolve(&preview.html, &preview.head_css)
        );
        let probe =
            design_host::probe::compare(&m, &v, design_fixture::brand::install, width).unwrap();
        assert_eq!(probe.compared, 2);
    }
}

#[test]
fn scrolling_media_preview_uses_the_catalog_icon() {
    let v = vocab();
    let m = Model::load(
        r#"{
        "format":1, "kind":"screen", "name":"MediaScreen", "palette":["primitives"],
        "tree":{"id":"body","c":"scroll_view","children":[
            {"id":"logo","c":"image","props":{"src":{"text":"/logo.png"},"alt":{"text":"Logo"}}},
            {"id":"home","c":"icon","props":{"data":{"icon":"icons-lucide::house"}}}
        ]}
    }"#,
    )
    .unwrap();
    let out = design_codegen::generate(&m, &v, &Host(v.clone()), "design/media.json").unwrap();
    assert!(out.module.contains("icon(data = icons_lucide::HOUSE)"));
    let request = RenderRequest {
        width: 390.,
        height: 900.,
        theme: ThemeChoice::App,
        state: BTreeMap::new(),
    };
    let page = design_host::render(&m, &v, design_fixture::brand::install, &request).unwrap();
    assert!(
        page.html.contains("/logo.png") && page.html.contains("<svg"),
        "{}",
        page.html
    );
}
