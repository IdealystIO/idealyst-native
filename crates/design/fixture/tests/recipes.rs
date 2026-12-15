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
fn generated(path: String, code: String) {
    if std::env::var_os("DESIGN_FIXTURE_WRITE").is_some() {
        std::fs::write(&path, &code).unwrap();
    }
    assert_eq!(std::fs::read_to_string(path).unwrap(), code);
}
use design_mcp::starters::create;
use design_model::app::App;
use mcp_design_server::content;
use std::path::Path;

#[test]
fn copy_models() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let files = create(
        root,
        "design/members.screen.json",
        "Directory",
        "design/copy.json",
    )
    .unwrap();
    let copy = Model::load(&files["design/copy.json"]).unwrap();
    assert_eq!(copy.name, "Directory");
    assert_eq!(copy.output_path(), "src/design/directory.rs");
    let app = create(
        root,
        "design/workspace.app.json",
        "Office",
        "design/copy.json",
    )
    .unwrap();
    let app: App = serde_json::from_str(&app["design/copy.json"]).unwrap();
    assert_eq!(app.name, "Office");
    assert_eq!(app.routes[0].screen, "design/projects.screen.json");
    assert!(create(root, "bogus", "Office", "design/copy.json").is_err());
    assert!(create(root, "sign_in", "Demo", "design/members.screen.json").is_err());
}

#[test]
fn twins() {
    let v = vocab();
    let host = Host(v.clone());
    assert_eq!(content::recipes().len(), 9);
    for recipe in content::recipes() {
        twin(recipe, &v, &host);
    }
}
fn twin(recipe: &content::Recipe, v: &Vocabulary, host: &Host) {
    let slug = recipe.slug;
    let name: String = slug
        .split('_')
        .map(|part| format!("{}{}", &part[..1].to_uppercase(), &part[1..]))
        .collect();
    let path = format!("design/{slug}.json");
    let files = create(Path::new("empty_project"), slug, &name, &path).unwrap();
    let app = serde_json::from_str::<App>(&files[&path]).ok();
    let mut models = BTreeMap::new();
    for (file, text) in &files {
        generated(file.clone(), text.clone());
        if file == &path && app.is_some() {
            continue;
        }
        let m = Model::load(text).unwrap();
        if file.ends_with("collection_states_customers.screen.json") {
            design_host::probe::compare(&m, v, design_fixture::brand::install, 390.).unwrap();
        }
        let found = check(&m, v);
        assert!(found.is_empty(), "{file} {found:?}");
        let issues = design_rules::rules(&m, &v);
        assert!(issues.is_empty(), "{file} {issues:?}");
        let out = design_codegen::generate(&m, v, host, file).unwrap();
        generated(out.module_path, out.module);
        models.insert(file.clone(), m);
    }
    if let Some(app) = &app {
        let ordered = app.resolve(|p| Ok(models[p].clone())).unwrap();
        generated(
            format!("src/design/{slug}.rs"),
            design_codegen::generate_app(app, &ordered, &v, &path),
        );
    }
    for case in &recipe.renders {
        let (width, height) = case.viewport.size();
        let route = app.as_ref().map(|a| a.route(Some(&case.path)).unwrap());
        let model = &models[route.map_or(&path, |r| &r.screen)];
        let frame = route.map(|r| (app.clone().unwrap(), r.id.clone()));
        let req = RenderRequest {
            width,
            height,
            theme: ThemeChoice::App,
            state: BTreeMap::new(),
        };
        let preview = design_host::render::render_route(
            model,
            &v,
            design_fixture::brand::install,
            &req,
            frame,
        )
        .unwrap();
        let text = compiled(slug, case.path.clone(), width, height);
        for expected in &case.expect {
            assert_eq!(
                text.contains(expected.trim_start_matches('!')),
                !expected.starts_with('!'),
                "{slug} {} {width} {expected} compiled {text}",
                case.path
            );
            let word = expected.trim_start_matches('!');
            assert_eq!(
                preview.text.contains(word),
                word == expected,
                "{slug} {} {width} {expected}: {}",
                case.path,
                preview.text
            );
        }
    }
}
fn compiled(slug: &'static str, path: String, width: f32, height: f32) -> String {
    let html = std::thread::Builder::new()
        .stack_size(32 << 20)
        .spawn(move || {
            backend_ssr::newcore::render_path(&path, move || {
                runtime_shared::set_viewport_size(runtime_shared::ViewportSize::new(width, height));
                design_fixture::brand::install();
                use design_fixture::design::*;
                match slug {
                    "app_shell_sidebar" => runtime_core::ui! {app_shell_sidebar::AppShellSidebar()},
                    "app_shell_tabs" => runtime_core::ui! {app_shell_tabs::AppShellTabs()},
                    "brand_module" => runtime_core::ui! {brand_module::BrandModule()},
                    "collection_states" => {
                        runtime_core::ui! {collection_states::CollectionStates()}
                    }
                    "dashboard" => runtime_core::ui! {dashboard::Dashboard()},
                    "list_detail_adaptive" => {
                        runtime_core::ui! {list_detail_adaptive::ListDetailAdaptive()}
                    }
                    "page_layout" => runtime_core::ui! {page_layout::PageLayout()},
                    "settings_form" => runtime_core::ui! {settings_form::SettingsForm()},
                    "sign_in" => runtime_core::ui! {sign_in::SignIn()},
                    _ => panic!("missing compiled recipe {slug}"),
                }
            })
        })
        .unwrap()
        .join()
        .unwrap();
    design_host::render::rendered_text(&html.html, &html.head_css)
}
