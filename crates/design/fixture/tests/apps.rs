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

use design_model::app::App;

fn load(path: &str) -> Result<Model, String> {
    Model::load(&std::fs::read_to_string(path).map_err(|e| e.to_string())?)
}
fn app(path: &str) -> App {
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}
fn generated(path: String, code: String) {
    if std::env::var_os("DESIGN_FIXTURE_WRITE").is_some() {
        std::fs::write(&path, &code).unwrap();
    }
    assert_eq!(std::fs::read_to_string(path).unwrap(), code);
}

#[test]
fn app_modules() {
    let v = vocab();
    for file in ["workspace", "portfolio"] {
        let path = format!("design/{file}.app.json");
        let app = app(&path);
        let models = app.resolve(load).unwrap();
        for (m, r) in models.iter().zip(&app.routes) {
            assert!(check(m, &v).is_empty(), "{:?}", check(m, &v));
            let out = design_codegen::generate(m, &v, &Host(v.clone()), &r.screen).unwrap();
            generated(out.module_path, out.module);
        }
        generated(
            format!("src/design/{file}.rs"),
            design_codegen::generate_app(&app, &models, &v, &path),
        );
    }
}

#[test]
fn app_edits_are_atomic() {
    use serde_json::json;
    let app = app("design/workspace.app.json");
    let op = json!({"op":"set_file","field":"navigator","value":"stack"});
    let invalid = json!({"op":"set_file","field":"name","value":42});
    assert!(app.edit(vec![op.clone(), invalid]).is_err());
    assert_eq!(app.navigator, design_model::app::Navigator::Swap);
    let next = app.edit(vec![op]).unwrap();
    assert_eq!(next.navigator, design_model::app::Navigator::Stack);
    assert_eq!(next.resolve(load).unwrap().len(), 2);
}

#[test]
fn rejects_bad_destinations_and_references() {
    let original = app("design/portfolio.app.json");
    assert!(original.route(Some("missing")).is_err());
    for (file, why) in [
        ("design/missing.json", "missing"),
        ("design/setup.screen.json", "unknown navigation target"),
    ] {
        let mut invalid = original.clone();
        invalid.routes[1].screen = file.into();
        if why == "unknown navigation target" {
            invalid.routes[1].id = "other".into();
        }
        assert!(invalid.resolve(load).unwrap_err().contains(why));
    }
    let mut invalid = original.clone();
    invalid.routes[1].path = "/".into();
    assert!(invalid.resolve(load).unwrap_err().contains("duplicate"));
    assert!(original
        .resolve(|path| {
            let mut m = load(path)?;
            m.kind = design_model::ModelKind::Component;
            Ok(m)
        })
        .is_err());
}

#[test]
fn deep_links_match_the_selected_preview() {
    let v = vocab();
    for (file, expected) in [
        ("workspace", ["Projects", "Team"]),
        ("portfolio", ["Portfolio", "Roadmap"]),
    ] {
        let app = app(&format!("design/{file}.app.json"));
        let models = app.resolve(load).unwrap();
        for (i, r) in app.routes.iter().enumerate() {
            assert_eq!(app.route(Some(&r.path)).unwrap().id, r.id);
            for width in [390., 1280.] {
                let req = RenderRequest {
                    width,
                    height: 900.,
                    theme: ThemeChoice::App,
                    state: BTreeMap::new(),
                };
                let preview = design_host::render::render_route(
                    &models[i],
                    &v,
                    design_fixture::brand::install,
                    &req,
                    Some((app.clone(), r.id.clone())),
                )
                .unwrap();
                let path = r.path.clone();
                let rendered = std::thread::Builder::new()
                    .stack_size(32 << 20)
                    .spawn(move || {
                        backend_ssr::newcore::render_path(&path, move || {
                            runtime_shared::set_viewport_size(runtime_shared::ViewportSize::new(
                                width, 900.,
                            ));
                            design_fixture::brand::install();
                            use design_fixture::design::*;
                            match file {
                                "workspace" => runtime_core::ui! {workspace::Workspace()},
                                _ => runtime_core::ui! {portfolio::Portfolio()},
                            }
                        })
                        .html
                    })
                    .unwrap()
                    .join()
                    .unwrap();
                let text = design_host::render::visible_text(&rendered);
                assert!(
                    text.contains(expected[i])
                        && text.split_whitespace().eq(preview.text.split_whitespace()),
                    "{file} {} at {width} compiled {text:?}, preview {:?}",
                    r.path,
                    preview.text
                );
            }
        }
    }
}
