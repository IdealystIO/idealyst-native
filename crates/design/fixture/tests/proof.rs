//! The design model's phase 1 proof (`docs/proposals/design-mcp.md` §8),
//! on the settings screen in `design/settings.screen.json`:
//!
//! 1. the model checks clean against this app's vocabulary, with no kit
//!    or house rule warnings;
//! 2. its preview at phone and desktop width shows the kit's two forms;
//! 3. under the probe theme every kit node changes, and the project
//!    component's hard-coded colour is caught by the probe and by the
//!    `theme-only` lint;
//! 4. the committed module is exactly what the model generates, it and
//!    the filled-in slots pass `idealyst lint`, and the compiled screen
//!    renders the text the preview showed. The dialog body exercises
//!    a built-in tone on Typography’s optional tone prop.
//!
//! `DESIGN_FIXTURE_WRITE=1 cargo test -p design-fixture --test proof`
//! rewrites the generated module (and writes the slot stub if missing).

use std::collections::BTreeMap;
use std::path::PathBuf;

use design_host::render::{outline_text, RenderRequest, ThemeChoice};
use design_model::spell::{SpellItem, Spelled};
use design_model::{check, Model, Value, Vocabulary};

const MODEL: &str = "design/settings.screen.json";

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn model() -> Model {
    Model::load(&std::fs::read_to_string(root().join(MODEL)).unwrap()).unwrap()
}

fn vocab() -> Vocabulary {
    let mut v = design_host::vocabulary::build("design_fixture");
    design_host::exports::fill(&mut v, &root());
    v
}

/// The host's speller, in process.
struct Host(Vocabulary);

impl design_codegen::Speller for Host {
    fn spell(&self, items: &[SpellItem]) -> Result<Vec<Spelled>, String> {
        design_host::spell::spell(&self.0, items)
    }
}

fn render(width: f32, theme: ThemeChoice, state: &[(&str, Value)]) -> design_host::Rendered {
    let request = RenderRequest {
        width,
        height: 900.0,
        theme,
        state: state.iter().map(|(k, v)| (k.to_string(), v.clone())).collect::<BTreeMap<_, _>>(),
    };
    design_host::render(&model(), &vocab(), design_fixture::brand::install, &request).unwrap_or_else(|e| panic!("{e:?}"))
}

#[test]
fn one_the_model_checks_clean_with_no_rule_warnings() {
    let v = vocab();
    let m = model();
    let found = check(&m, &v);
    assert!(found.is_empty(), "{found:#?}");
    let warnings = design_rules::rules(&m, &v);
    assert!(warnings.is_empty(), "{warnings:#?}");
    assert_eq!(
        design_model::outside_kit(&m, &v),
        [("n1".to_string(), design_model::Tier::Code), ("u1".to_string(), design_model::Tier::Project)]
    );
}

#[test]
fn two_the_preview_shows_the_kits_phone_and_desktop_forms() {
    let open = [("confirm_delete", Value::Bool(true))];
    let phone = render(390.0, ThemeChoice::App, &open);
    let desktop = render(1280.0, ThemeChoice::App, &open);
    for r in [&phone, &desktop] {
        for want in ["Settings", "Profile", "Display name", "Usage", "This month", "Product updates", "Delete this workspace?"] {
            assert!(r.text.contains(want), "{want}:\n{}", outline_text(&r.outline));
        }
    }
    // Header verbs fold on the phone: the secondary verb is in the ⋮.
    assert!(desktop.text.contains("Export") && !phone.text.contains("Export"));
    // The dialog is a bottom sheet on the phone and a card on the desktop.
    assert_ne!(phone.html, desktop.html);
    let closed = render(390.0, ThemeChoice::App, &[]);
    assert!(!closed.text.contains("Delete this workspace?"), "closed until its state opens it");
}

#[test]
fn three_the_probe_theme_moves_every_kit_node_and_catches_the_fixed_colour() {
    let report = design_host::probe::compare(&model(), &vocab(), design_fixture::brand::install, 1280.0).unwrap();
    assert!(report.kit_unchanged.is_empty(), "kit nodes that ignore the theme: {:?}", report.kit_unchanged);
    let fixed: Vec<(&str, &str, &str)> = report.fixed.iter().map(|f| (f.node.as_str(), f.property.as_str(), f.value.as_str())).collect();
    assert!(
        fixed.iter().any(|(node, prop, value)| *node == "u1" && prop.contains("background") && value.contains("ff6a00")),
        "the chart's hard-coded colour comes out the same under both themes: {fixed:?}"
    );
    let charts = lint::lint_file(&root().join("src/charts.rs"), &lint::Config::default()).unwrap().unwrap();
    let theme_only: Vec<usize> = charts.iter().filter(|d| d.rule == "theme-only").map(|d| d.line_start).collect();
    assert_eq!(theme_only.len(), 1, "theme-only finds the one hard-coded colour: {charts:?}");
}

#[test]
fn four_the_committed_module_is_what_the_model_generates_and_renders_the_same_text() {
    let v = vocab();
    let out = design_codegen::generate(&model(), &v, &Host(v.clone()), MODEL).unwrap();
    let module_file = root().join(&out.module_path);
    let slots_file = root().join(&out.slots_path);
    if std::env::var_os("DESIGN_FIXTURE_WRITE").is_some() {
        std::fs::write(&module_file, &out.module).unwrap();
        if std::fs::read_to_string(&slots_file).unwrap_or_default().trim().is_empty() {
            std::fs::write(&slots_file, &out.slots_stub).unwrap();
        }
    }
    let committed = std::fs::read_to_string(&module_file).unwrap();
    assert_eq!(committed, out.module, "regenerate with DESIGN_FIXTURE_WRITE=1:\n{}", out.module);

    for file in [&module_file, &slots_file] {
        let found = lint::lint_file(file, &lint::Config::default()).unwrap().unwrap();
        assert!(found.is_empty(), "{} has lint findings: {found:#?}", file.display());
    }

    for width in [390.0, 1280.0] {
        let preview = render(width, ThemeChoice::App, &[]);
        let html = std::thread::Builder::new()
            .stack_size(32 << 20)
            .spawn(move || {
                backend_ssr::newcore::render_path_with("/", |_| {}, move || {
                    runtime_shared::set_viewport_size(runtime_shared::ViewportSize::new(width, 900.0));
                    design_fixture::brand::install();
                    runtime_core::ui! { design_fixture::design::settings_screen::SettingsScreen() }
                })
                .html
            })
            .unwrap()
            .join()
            .unwrap();
        let app = design_host::render::visible_text(&html);
        // The preview draws a `code` node as its slot's name; the app runs
        // the filled-in slot.
        let previewed = preview.text.replace("⟨name_note⟩", "Teammates see you as Ada.");
        assert_eq!(words(&app), words(&previewed), "at {width}: the app shows what the preview showed");
    }
}

// The fixture library compiles SettingsScreen with Typography's optional tone.
// Require the generator to emit that same compiled module.
#[test]
fn regression_optional_tone_generates_compilable_code() {
    let v = vocab();
    let out = design_codegen::generate(&model(), &v, &Host(v.clone()), MODEL).unwrap();
    assert_eq!(out.module, include_str!("../src/design/settings_screen.rs"));
}

/// LumiTask #3271: a `code` node's slot was stubbed as `pub fn
/// name_note(state: &State) -> Element`, a component outside
/// `#[component]` that `prefer-component` flagged in every app that filled
/// one. The stub is a `#[component]` the generated module calls through
/// `ui!`, and a filled-in one lints clean.
#[test]
fn regression_a_filled_code_slot_lints_clean() {
    let v = vocab();
    let out = design_codegen::generate(&model(), &v, &Host(v.clone()), MODEL).unwrap();
    let slot = out.slot_fns.iter().find(|s| s.name == "name_note").expect("the code node's slot");
    assert_eq!(slot.item, "NameNote");
    assert!(slot.signature.starts_with("#[component]\npub fn NameNote(#[prop(required)] state: State) -> Element"), "{}", slot.signature);
    assert!(out.module.contains("NameNote(state = state)") && out.module.contains("settings_screen_slots::{self as slots, NameNote}"), "{}", out.module);
    assert!(out.slots_stub.contains("use runtime_core::{Element, Signal, component};"), "{}", out.slots_stub);

    // The committed slot module fills the slot in; the stub as written
    // lints clean too.
    let slots = std::fs::read_to_string(root().join(&out.slots_path)).unwrap();
    for (name, code) in [("filled", slots.as_str()), ("stub", out.slots_stub.as_str())] {
        let found = lint::lint_source(code, std::path::Path::new(&out.slots_path), &lint::Config::default()).unwrap();
        assert!(found.is_empty(), "the {name} slot module has lint findings: {found:#?}");
    }
}

/// A `code` slot's component is imported into the generated module by
/// name, so a slot whose component name is already taken there (the
/// screen's own, or a kit component it uses) is refused with a message
/// naming the slot, not left to a confusing rustc error.
#[test]
fn a_code_slot_named_like_a_component_the_screen_uses_is_refused() {
    let v = vocab();
    for taken in ["settings_screen", "typography"] {
        let renamed = std::fs::read_to_string(root().join(MODEL)).unwrap().replace("\"name_note\"", &format!("\"{taken}\""));
        let model = Model::load(&renamed).unwrap();
        let err = design_codegen::generate(&model, &v, &Host(v.clone()), MODEL).unwrap_err();
        assert!(err.contains(&format!("`{taken}`")) && err.contains("rename the slot"), "{err}");
    }
}

/// An `idealyst new` app depends only on `idealyst`; generated code that
/// named `runtime_core` didn't compile there. With the surface set (the
/// MCP sets it from the project's dependencies), nothing names it.
#[test]
fn regression_generated_code_for_an_idealyst_new_app_imports_only_idealyst() {
    let mut v = vocab();
    v.surface = "idealyst".to_string();
    let out = design_codegen::generate(&model(), &v, &Host(v.clone()), MODEL).unwrap();
    for (name, code) in [("module", &out.module), ("slot stub", &out.slots_stub)] {
        assert!(!code.contains("runtime_core"), "the {name} names runtime_core:\n{code}");
    }
    assert!(out.module.contains("use idealyst::{"), "{}", out.module);
    assert!(out.slots_stub.contains("use idealyst::{Element, Signal, component};"), "{}", out.slots_stub);
}

fn words(s: &str) -> Vec<&str> {
    s.split_whitespace().collect()
}

