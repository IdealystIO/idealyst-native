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
fn generate_invite() {
    let v = vocab();
    let path = "design/invite.screen.json";
    let m = load(path).unwrap();
    assert_eq!(check(&m, &v), vec![]);
    let out = design_codegen::generate(&m, &v, &Host(v.clone()), path).unwrap();
    generated("src/design/invite_screen.rs".into(), out.module);
}

#[test]
fn signatures_are_checked_before_generation() {
    use design_model::{Action, Value};
    let v = vocab();
    assert_eq!(v.server_fns["crate::directory::invite"].args[0].0, "name");
    let mut m = load("design/invite.screen.json").unwrap();
    let Action::Call { args, .. } = &mut m.handlers[0].actions[0] else {
        panic!()
    };
    args.insert("notify".into(), Value::Read("query".into()));
    m.resources[0].fetch = "crate::directory::invite".into();
    let found = check(&m, &v);
    for code in ["resource", "server-call"] {
        assert!(found.iter().any(|d| d.code == code));
    }
}

#[test]
fn preview_uses_only_sample_data() {
    let v = vocab();
    let mut m = load("design/invite.screen.json").unwrap();
    m.resources[0].preview = design_model::model::ResourcePreview::Rows(vec!["Sample".into()]);
    for width in [390., 1280.] {
        let req = RenderRequest {
            width,
            height: 900.,
            theme: ThemeChoice::App,
            state: BTreeMap::new(),
        };
        let page = design_host::render(&m, &v, design_fixture::brand::install, &req).unwrap();
        assert!(page.text.contains("Sample") && !page.text.contains("Ada"));
    }
}
#[cfg(feature = "server")]
#[test]
fn compiled_query_and_preview_agree() {
    let m = load("design/invite.screen.json").unwrap();
    let v = vocab();
    for width in [390., 1280.] {
        let req = RenderRequest {
            width,
            height: 900.,
            theme: ThemeChoice::App,
            state: BTreeMap::new(),
        };
        let preview = design_host::render(&m, &v, design_fixture::brand::install, &req).unwrap();
        let page = std::thread::spawn(move || {
            let page = backend_ssr::newcore::render_path("/", move || {
                runtime_shared::set_viewport_size(runtime_shared::ViewportSize::new(width, 900.));
                design_fixture::brand::install();
                runtime_core::ui! {design_fixture::design::invite_screen::InviteScreen()}
            });
            assert_eq!(design_fixture::directory::CALLS.get(), 1);
            page
        })
        .join()
        .unwrap();
        for word in ["Invite", "Ada"] {
            assert!(preview.text.contains(word) && page.html.contains(word));
        }
    }
}
