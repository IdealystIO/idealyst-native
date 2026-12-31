//! T-29 points 2, 5 and 8 (docs/specs/3868-design-primitives.md §12):
//! a project read across files, a renamed path dependency, a crate only
//! that one depends on, and one in a registry's source folder.

use std::path::Path;
use std::sync::Arc;

use design_model::v3::{Definition, PropType};
use design_model::vocab::SourceComponent;
use design_source::{Reader, Snapshot};

const NONE: &str = "";

/// A project whose crates reach a stand-in for the framework's macros crate
/// by its package name, which is what the graph goes by.
struct Fixture(tempfile::TempDir);

impl Fixture {
    fn new() -> Fixture {
        let f = Fixture(tempfile::tempdir().unwrap());
        let package = |name: &str, deps: &str| format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[dependencies]\n{deps}\n");
        let macros = "runtime-macros = { path = \"../macros\" }\n";
        f.write("app/Cargo.toml", &(package("my-app", &format!("kit = {{ package = \"acme-kit\", path = \"../kit\" }}\nstore-ui = \"1\"\nplain = {{ path = \"../plain\" }}\n{macros}")) + "[workspace]\n"));
        f.write(
            "app/.cargo/config.toml",
            &format!("[source.crates-io]\nreplace-with = \"vendored\"\n[source.vendored]\ndirectory = {:?}\n", f.0.path().join("vendor")),
        );
        f.write("app/src/lib.rs", "mod ui;\nmod actions;\n");
        f.write("app/src/ui/mod.rs", "mod badge;\nmod screen;\n");
        f.write("app/src/ui/badge.rs", BADGE);
        f.write(
            "app/src/ui/screen.rs",
            "use kit::Panel;\nuse store_ui::Star;\nuse super::badge::{Badge, BadgeSize};\nuse crate::actions::save;\n\
             /// The home screen.\n#[component(declarative)]\npub fn Home() -> Element {\n    ui! { Panel(on_done = save()) { Badge(size = BadgeSize::Lg) Star() } }\n}\n",
        );
        f.write("app/src/actions.rs", "#[declarative_fn]\npub fn save() {}\n");

        f.write("kit/Cargo.toml", &package("acme-kit", &format!("base = {{ path = \"../base\" }}\n{macros}")));
        f.write("kit/src/lib.rs", "mod panel;\nmod inner;\npub use panel::Panel;\npub mod chart;\n");
        f.write(
            "kit/src/panel.rs",
            "use base::Rule;\nuse crate::inner::Hidden;\n\
             /// A titled box.\n#[component(declarative)]\npub fn Panel(done: Event<()>, children: Children) -> Element {\n    ui! { view(on_layout = done) { Rule() Hidden() children } }\n}\n"
                .replace("on_layout = done", "test_id = \"panel\"")
                .as_str(),
        );
        f.write("kit/src/inner.rs", "#[component(declarative)]\npub fn Hidden() -> Element { ui! { view() } }\n");
        f.write(
            "kit/src/chart.rs",
            "#[component]\npub fn Chart(title: String, points: Vec<f32>, on_pick: Rc<dyn Fn(String)>, paint: Painter) -> Element { draw() }\n",
        );

        f.write("base/Cargo.toml", &package("base", macros));
        f.write("base/src/lib.rs", "/// A thin line.\n#[component(declarative)]\npub fn Rule() -> Element { ui! { view() } }\n");

        f.write("vendor/store-ui/Cargo.toml", "[package]\nname = \"store-ui\"\nversion = \"1.2.0\"\nedition = \"2021\"\n[dependencies]\nruntime-macros = \"1\"\n");
        f.write("vendor/store-ui/.cargo-checksum.json", "{\"files\":{}}");
        f.write("vendor/store-ui/src/lib.rs", "#[component(declarative)]\npub fn Star() -> Element { ui! { view() } }\n");
        f.write("vendor/runtime-macros/Cargo.toml", "[package]\nname = \"runtime-macros\"\nversion = \"1.0.0\"\nedition = \"2021\"\n");
        f.write("vendor/runtime-macros/.cargo-checksum.json", "{\"files\":{}}");
        f.write("vendor/runtime-macros/src/lib.rs", NONE);

        // Never says it uses the macros, though its text looks like it.
        f.write("plain/Cargo.toml", &package("plain", NONE));
        f.write("plain/src/lib.rs", "#[component(declarative)]\npub fn Fake() -> Element { ui! { view() } }\n");
        f.write("macros/Cargo.toml", &package("runtime-macros", NONE));
        f.write("macros/src/lib.rs", NONE);
        f
    }

    fn write(&self, path: &str, text: &str) {
        let file = self.0.path().join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        // The stamps are times: two writes in one tick would look the same.
        std::thread::sleep(std::time::Duration::from_millis(5));
        std::fs::write(file, text).unwrap();
    }

    fn reader(&self) -> Reader {
        Reader::new(&self.0.path().join("app").canonicalize().unwrap(), design_manifest::generate())
    }
}

const BADGE: &str = "#[derive(PropControl)]\npub enum BadgeSize { Sm, Lg }\n\n\
    /// A count.\n#[component(declarative)]\npub fn Badge(size: BadgeSize, label: String) -> Element {\n    ui! { text { label } }\n}\n";

fn at<'a>(s: &'a Arc<Snapshot>, path: &str) -> &'a SourceComponent {
    let all = || s.catalog.components.iter().map(|c| c.path.as_str()).collect::<Vec<_>>();
    s.catalog.component(path).unwrap_or_else(|| panic!("no {path} in {:?}; {:?} {:?}", all(), s.notes, s.problems))
}

fn definition<'a>(s: &'a Arc<Snapshot>, path: &str) -> &'a Definition {
    at(s, path).definition.as_ref().unwrap_or_else(|| panic!("{path}: {:?}", at(s, path).errors))
}

#[test]
fn a_project_reads_across_files_crates_and_a_renamed_dependency() {
    let f = Fixture::new();
    let s = f.reader().read();
    assert_eq!(s.notes, Vec::<String>::new());

    let home = definition(&s, "app::Home");
    let placed: Vec<(&str, bool)> = home.nodes().iter().filter_map(|n| Some((n.c.as_deref()?, n.native))).collect();
    assert_eq!(placed, [("kit::Panel", false), ("app::Badge", false), ("store_ui::Star", false)]);
    assert_eq!(home.body[0].props["on_done"]["call"], "app::actions::save");
    assert!(s.catalog.functions.iter().any(|f| f.path == "app::actions::save"));

    let badge = at(&s, "app::Badge");
    assert_eq!((badge.file.as_str(), badge.line, badge.doc.as_str()), ("src/ui/badge.rs", 5, "A count."));
    assert_eq!(badge.import, "crate::ui::badge::Badge");
    assert_eq!(badge.choices["size"], "crate::ui::badge::BadgeSize");
    assert_eq!(definition(&s, "app::Badge").prop("size").unwrap().ty, PropType::Choice(vec!["sm".into(), "lg".into()]));

    // The dependency under the project's name for it, and what it places:
    // a crate the project can't name, and a component nobody else can.
    let panel = at(&s, "kit::Panel");
    assert_eq!((panel.krate.as_str(), panel.import.as_str(), panel.private), ("kit", "kit::Panel", false));
    let inside: Vec<&str> = definition(&s, "kit::Panel").nodes().iter().filter_map(|n| n.c.as_deref()).collect();
    assert_eq!(inside, ["view", "base::Rule", "kit::Hidden"]);
    assert!(at(&s, "kit::Hidden").private);
    let krate = |name: &str| s.catalog.krate(name).unwrap_or_else(|| panic!("{name}"));
    assert_eq!((krate("kit").package.as_str(), krate("kit").direct), ("acme-kit", true));
    assert_eq!((krate("kit").lib(), krate("store_ui").lib()), ("acme_kit", "store_ui"));
    assert!(!krate("base").direct);
    assert_eq!((krate("store_ui").version.as_str(), krate("store_ui").direct), ("1.2.0", true));
}

/// Only a prop Rust insists on is needed: the rest start from their type's
/// `Default`, where the source says what it is.
#[test]
fn a_prop_is_required_only_when_rust_requires_it() {
    let f = Fixture::new();
    f.write(
        "app/src/ui/badge.rs",
        "/// A size.\n#[derive(PropControl, Default)]\npub enum BadgeSize { Sm, #[default] Lg }\n#[derive(PropControl)]\npub enum Kind { A, B }\n\
         #[component(declarative)]\npub fn Badge(#[prop(required)] title: String, #[prop(required)] kind: Kind, size: BadgeSize, count: i32, \
         live: bool, tags: Vec<String>, tone: ToneRef, other: Kind) -> Element { ui! { view() } }\n",
    );
    let s = f.reader().read();
    let badge = definition(&s, "app::Badge");
    let needed: Vec<&str> = badge.props.iter().filter(|p| p.required()).map(|p| p.name.as_str()).collect();
    // `Kind` marks no default, so nothing in the source says what `other` is.
    assert_eq!(needed, ["title", "kind", "other"]);
    let default = |name: &str| serde_json::to_value(&badge.prop(name).unwrap().default).unwrap();
    assert_eq!(default("size"), serde_json::json!({"choice": "lg"}));
    assert_eq!(default("count"), serde_json::json!({"number": 0}));
    assert_eq!(default("live"), serde_json::json!({"bool": false}));
    assert_eq!(default("tags"), serde_json::json!({"list": []}));
    assert_eq!(default("tone"), serde_json::json!({"tone": "primary"}));
}

/// A Rust component is known by its props, those the format has with their
/// types.
#[test]
fn a_rust_component_gives_its_props() {
    let f = Fixture::new();
    let s = f.reader().read();
    let chart = at(&s, "kit::chart::Chart".replace("chart::", "").as_str());
    assert!(!chart.declarative && chart.definition.is_none());
    let props: Vec<(&str, &PropType)> = chart.props.iter().map(|p| (p.name.as_str(), &p.ty)).collect();
    assert_eq!(
        props,
        [("title", &PropType::Text), ("points", &PropType::List(Box::new(PropType::Number))), ("on_pick", &PropType::Event(vec![PropType::Text]))]
    );
    assert_eq!(chart.rust_props, ["paint"]);
    assert_eq!(chart.import, "kit::chart::Chart");
}

/// T-29.8: what a read opens, and what a second one costs.
#[test]
fn a_second_read_expands_nothing_and_a_crate_without_the_macros_is_never_opened() {
    let f = Fixture::new();
    let reader = f.reader();
    let first = reader.read();
    assert!(first.expanded > 0);
    assert!(!first.opened.contains(&"plain".to_string()), "{:?}", first.opened);
    assert!(first.catalog.components.iter().all(|c| c.name != "Fake"));

    let second = reader.read();
    assert_eq!((second.expanded, second.generation), (0, first.generation));
    f.write("kit/src/inner.rs", "/// Changed.\n#[component(declarative)]\npub fn Hidden() -> Element { ui! { view() } }\n");
    let third = reader.read();
    assert_eq!((third.expanded, third.generation), (1, first.generation + 1));
    assert_eq!(at(&third, "kit::Hidden").doc, "Changed.");
}

/// T-29.5: a save that doesn't parse keeps the drawing and says where; the
/// next good one replaces it.
#[test]
fn a_file_that_does_not_parse_keeps_its_component_and_names_the_line() {
    let f = Fixture::new();
    let reader = f.reader();
    let good = definition(&reader.read(), "app::Badge").clone();

    f.write("app/src/ui/badge.rs", &BADGE.replace("-> Element {", "-> Element {{"));
    let broken = reader.read();
    assert_eq!(*definition(&broken, "app::Badge"), good);
    assert_eq!(broken.problems.len(), 1, "{:?}", broken.problems);
    assert_eq!(broken.problems[0].file, "src/ui/badge.rs");
    assert!(broken.problems[0].line > 0, "{:?}", broken.problems);
    assert!(at(&broken, "app::Badge").errors[0].starts_with("src/ui/badge.rs:"), "{:?}", at(&broken, "app::Badge").errors);

    f.write("app/src/ui/badge.rs", &BADGE.replace("A count.", "Fixed."));
    let fixed = reader.read();
    assert!(fixed.problems.is_empty() && at(&fixed, "app::Badge").errors.is_empty());
    assert_eq!(at(&fixed, "app::Badge").doc, "Fixed.");
}

/// A poll sees a save once it has held still, and not before.
#[test]
fn a_poll_reads_a_save_once_it_settles() {
    let f = Fixture::new();
    let reader = f.reader();
    let first = reader.poll().generation;
    f.write("kit/src/inner.rs", "/// Changed.\n#[component(declarative)]\npub fn Hidden() -> Element { ui! { view() } }\n");
    std::thread::sleep(design_source::POLL);
    assert_eq!(reader.poll().generation, first, "it may still be being written");
    std::thread::sleep(design_source::POLL);
    assert_eq!(reader.poll().generation, first + 1);
}

/// A dependency added to `Cargo.toml` is read without a restart.
#[test]
fn a_changed_manifest_reads_the_graph_again() {
    let f = Fixture::new();
    let reader = f.reader();
    assert!(!reader.read().catalog.krate("base").unwrap().direct);
    let manifest = std::fs::read_to_string(f.0.path().join("app/Cargo.toml")).unwrap();
    f.write("app/Cargo.toml", &manifest.replace("plain =", "base = { path = \"../base\" }\nplain ="));
    assert!(reader.read().catalog.krate("base").unwrap().direct);
    f.write("app/Cargo.toml", "[package");
    let broken = reader.read();
    assert!(broken.notes[0].contains("dependencies can't be read"), "{:?}", broken.notes);
    assert!(broken.catalog.component("app::Home").is_some(), "the last graph is kept");
}

#[test]
fn a_folder_without_a_cargo_project_reads_empty() {
    let dir = tempfile::tempdir().unwrap();
    let reader = Reader::new(dir.path(), design_manifest::generate());
    let s = reader.read();
    assert!(!reader.is_cargo() && s.catalog.is_empty() && s.notes.is_empty());
    assert!(Path::new(dir.path()).read_dir().unwrap().next().is_none(), "reading writes nothing");
}

/// T-32 through the reader, with the macros' own expansions: what the text
/// of a build is made of, and what isn't.
#[test]
fn the_compiled_text_moves_with_what_a_build_would_see() {
    let f = Fixture::new();
    f.write(
        "app/src/lib.rs",
        "mod ui;\nmod actions;\nmod meter;\n#[cfg_attr(target_arch = \"wasm32\", path = \"glue_web.rs\")]\nmod glue;\n",
    );
    f.write("app/src/glue.rs", "pub fn draw() {}\n");
    f.write("app/src/glue_web.rs", "pub fn draw() { web() }\n");
    let meter = "use crate::ui::badge::{Badge, Tone};\n#[component]\npub fn Meter() -> Element { plain::helper(Tone::Hot); ui! { Badge(label = \"4\") } }\n";
    f.write("app/src/meter.rs", meter);
    let badge = format!("{BADGE}#[derive(PropControl)]\npub enum Tone {{ Hot, Cold }}\ncomponent_styles! {{ pub Badge<Theme> {{ slot root {{ base(t) {{ gap: 1.0 }} }} }} }}\n");
    f.write("app/src/ui/badge.rs", &badge);
    let reader = f.reader();
    let first = reader.read();
    let digest = || reader.read().compiled.digest.clone();
    assert_eq!(first.notes, Vec::<String>::new());

    // Declarative alone: the body, a prop, a type and a sheet nothing
    // hand-written names, docs, and a new file with its `mod` line.
    let edits = [
        ("label: String) -> Element", "label: String, bold: bool) -> Element"),
        ("Sm, Lg", "Sm, Md, Lg"),
        ("gap: 1.0", "gap: 9.0"),
        ("/// A count.", "/// How many."),
        ("text { label }", "text { \"none\" }"),
    ];
    for (from, to) in edits {
        assert!(badge.contains(from), "{from}");
        f.write("app/src/ui/badge.rs", &badge.replace(from, to));
        assert_eq!(digest(), first.compiled.digest, "{to}");
    }
    f.write("app/src/ui/mod.rs", "mod badge;\nmod screen;\nmod row;\n");
    f.write("app/src/ui/row.rs", "/// A row.\n#[component(declarative)]\npub fn Row() -> Element { ui! { view() } }\n");
    let grown = reader.read();
    assert_eq!(grown.compiled.digest, first.compiled.digest);
    assert!(grown.catalog.component("app::Row").is_some());
    assert_eq!(first.compiled.placed_by["Badge"].iter().collect::<Vec<_>>(), ["Meter"]);
    assert_ne!(grown.compiled.data["Badge"], first.compiled.data["Badge"]);

    // What only a build can show, wherever it is: a type both sides name,
    // the web's own file, a crate that never reaches the macros, a
    // proc-macro crate's source, and a manifest.
    let mut last = digest();
    let mut moves = |path: &str, text: &str| {
        f.write(path, text);
        let now = digest();
        assert_ne!(now, last, "{path}");
        last = now;
    };
    moves("app/src/ui/badge.rs", &badge.replace("Hot, Cold", "Hot, Warm, Cold"));
    moves("app/src/meter.rs", &meter.replace("\"4\"", "\"5\""));
    moves("app/src/glue_web.rs", "pub fn draw() { web(1) }\n");
    moves("plain/src/lib.rs", "pub fn helper() {}\n");
    moves("macros/src/lib.rs", "pub fn expand() {}\n");
    let manifest = std::fs::read_to_string(f.0.path().join("plain/Cargo.toml")).unwrap();
    moves("plain/Cargo.toml", &(manifest + "[features]\nmore = []\n"));

    // One that doesn't parse builds nothing until it does.
    f.write("app/src/meter.rs", "#[component]\npub fn Meter() -> Element {");
    assert_eq!(digest(), last);
    let before = reader.read().generation;
    f.write("app/src/meter.rs", &meter.replace("\"4\"", "\"6\""));
    let fixed = reader.read();
    assert!(fixed.compiled.digest != last && fixed.generation > before);
}

/// A poll sees a hand-written file of a crate the catalog never opens.
#[test]
fn a_poll_sees_an_edit_in_a_crate_without_components() {
    let f = Fixture::new();
    let reader = f.reader();
    let first = reader.poll().compiled.digest.clone();
    f.write("plain/src/lib.rs", "pub fn helper() {}\n");
    for _ in 0..2 {
        std::thread::sleep(design_source::POLL);
        reader.poll();
    }
    assert_ne!(reader.poll().compiled.digest, first);
}
