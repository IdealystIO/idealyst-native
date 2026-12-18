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
fn generate_members() {
    let v = vocab();
    let path = "design/members.screen.json";
    let m = load(path).unwrap();
    assert_eq!(check(&m, &v), vec![]);
    let out = design_codegen::generate(&m, &v, &Host(v.clone()), path).unwrap();
    assert!(out.slots_stub.contains("pub async fn fetch_members(query: String) -> Result<Vec<String>, String>"));
    assert!(!out.module.contains("let member = member.clone()"));
    generated("src/design/members_screen.rs".into(), out.module);
}

#[test]
fn checks_resource_and_list_contract() {
    let v = vocab();
    let mut m = load("design/members.screen.json").unwrap();
    let resources = std::mem::take(&mut m.resources);
    let op = design_model::Op::SetFile {
        field: "resources".into(),
        value: serde_json::to_value(resources).unwrap(),
    };
    m = design_model::apply(&m, &[op]).unwrap();
    assert!(check(&m, &v).is_empty());
    m.resources[0].query = "missing".into();
    m.tree.find_mut("states").unwrap().resource = None;
    let found = check(&m, &v);
    for code in ["resource", "list-states"] {
        assert!(found.iter().any(|d| d.code == code));
    }
    m.tree.find_mut("states").unwrap().resource = Some("unknown".into());
    assert!(design_model::has_errors(&check(&m, &v)));
}

/// #3679: a resource-bound ListStates takes `loading_mode` (rule
/// `loading-state`: a table's header with one spinner under it), and the
/// generated call carries it. Any other prop still breaks the contract.
#[test]
fn a_bound_list_takes_its_loading_mode() {
    use design_model::Value;
    let v = vocab();
    let path = "design/members.screen.json";
    let mut m = load(path).unwrap();
    m.tree.find_mut("states").unwrap().props.insert("loading_mode".into(), Value::Choice("Spinner".into()));
    assert_eq!(check(&m, &v), vec![]);
    let out = design_codegen::generate(&m, &v, &Host(v.clone()), path).unwrap();
    assert!(out.module.contains("loading_mode = ListLoading::Spinner"), "{}", out.module);
    m.tree.find_mut("states").unwrap().props.insert("retry_label".into(), Value::Text("Again".into()));
    assert!(check(&m, &v).iter().any(|d| d.code == "list-states"));
}

#[test]
fn directory_states() {
    use design_model::{model::ResourcePreview::*, Value};
    let v = vocab();
    for width in [390., 1280.] {
        for (preview, query, expected) in [
            (Loading, "", "Loading members"),
            (Failed("Offline".into()), "", "Try again"),
            (Rows(vec![]), "", "No members yet"),
            (Rows(vec![]), "Bob", "No matching members"),
            (Rows(vec!["Ada".into(), "Lin".into()]), "", "Lin"),
        ] {
            let mut m = load("design/members.screen.json").unwrap();
            m.resources[0].preview = preview;
            m.state[0].init = Value::Text(query.into());
            let req = RenderRequest {
                width,
                height: 900.,
                theme: ThemeChoice::App,
                state: BTreeMap::new(),
            };
            let page = design_host::render(&m, &v, design_fixture::brand::install, &req).unwrap();
            assert!(page.text.contains(expected), "{expected} in {}", page.text);
        }
    }
}

#[test]
fn compiled_directory_ssr() {
    for width in [390., 1280.] {
        for expected in ["Try again", "No members yet", "Lin"] {
            let page = std::thread::spawn(move || {
                use design_fixture::design::members_screen_slots::{EMPTY, FAIL};
                FAIL.set(expected == "Try again");
                EMPTY.set(expected == "No members yet");
                backend_ssr::newcore::render_path("/", move || {
                    runtime_shared::set_viewport_size(runtime_shared::ViewportSize::new(
                        width, 900.,
                    ));
                    design_fixture::brand::install();
                    runtime_core::ui! {design_fixture::design::members_screen::MembersScreen()}
                })
            })
            .join()
            .unwrap();
            assert!(page.html.contains(expected), "missing {expected}");
        }
    }
}
