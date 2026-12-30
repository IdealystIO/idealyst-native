//! The source scan against small on-disk crates: module-tree resolution,
//! `cfg`, files mid-edit, `macro_rules!` expansion, and the cases that
//! must refuse (and send the caller to the compiled extractor) rather
//! than guess. Exactness of the entries themselves against a real build
//! is pinned by `mcp-catalog`'s `source_scan_reads_exactly_what_the_
//! compiled_macros_register`.

use std::path::{Path, PathBuf};

use catalog_scan::{scan, Cfg, MacroCrate, ScanCrate};

/// A fresh directory with `files` (path → contents) written into it.
fn tree(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join("scan-tests").join(name);
    let _ = std::fs::remove_dir_all(&root);
    for (path, text) in files {
        let p = root.join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
    root
}

fn host() -> Cfg {
    Cfg::from_print_cfg("unix\ntarget_os=\"linux\"\ntarget_arch=\"x86_64\"\n")
}

fn krate(name: &str, root: &Path) -> ScanCrate {
    ScanCrate { name: name.into(), root: root.join("src/lib.rs"), cfg: host().with_features(["on"]), renames: Vec::new() }
}

fn components(parts: &mcp_catalog::CatalogParts) -> Vec<String> {
    let mut v: Vec<String> = parts.components.iter().map(|c| format!("{}::{}@{}", c.module_path, c.name, c.line)).collect();
    v.sort();
    v
}

const COMPONENT: &str = "#[component]\npub fn NAME() -> Element { ui! { view() } }\n";

fn component(name: &str) -> String {
    COMPONENT.replace("NAME", name)
}

#[test]
fn follows_the_module_tree_the_way_rustc_does() {
    let root = tree(
        "modtree",
        &[
            ("src/lib.rs", "mod flat;\nmod nested;\n#[path = \"elsewhere/odd.rs\"]\nmod renamed;\nmod inline {\n    mod child;\n}\n#[cfg(feature = \"off\")]\nmod gated;\n#[cfg(feature = \"on\")]\nmod enabled;\n"),
            ("src/flat.rs", &format!("mod grandchild;\n{}", component("Flat"))),
            ("src/flat/grandchild.rs", &component("Grandchild")),
            ("src/nested/mod.rs", &component("Nested")),
            ("src/elsewhere/odd.rs", &component("Renamed")),
            ("src/inline/child.rs", &component("InlineChild")),
            ("src/gated.rs", &component("Gated")),
            ("src/enabled.rs", &component("Enabled")),
            // Not reachable from the module tree: never read.
            ("src/orphan.rs", &component("Orphan")),
        ],
    );
    let out = scan(&[krate("app", &root)], &[]);
    assert!(out.refused.is_empty(), "{:?}", out.refused);
    assert!(out.skipped.is_empty(), "{:?}", out.skipped);
    assert_eq!(
        components(&out.parts),
        [
            "app::enabled::Enabled@1",
            "app::flat::Flat@2",
            "app::flat::grandchild::Grandchild@1",
            "app::inline::child::InlineChild@1",
            "app::nested::Nested@1",
            "app::renamed::Renamed@1",
        ]
    );
    let file = out.parts.components.iter().find(|c| c.name == "Grandchild").unwrap().file;
    assert_eq!(file, root.join("src/flat/grandchild.rs").to_string_lossy());
}

/// A file mid-edit is skipped and reported; its siblings still count, and
/// so do its child modules (its `mod` lines are recovered).
#[test]
fn a_file_that_does_not_parse_is_skipped_not_fatal() {
    let root = tree(
        "midedit",
        &[
            ("src/lib.rs", "mod broken;\nmod fine;\n"),
            ("src/broken.rs", &format!("mod kid;\n{}\nfn half( {{", component("Lost"))),
            ("src/broken/kid.rs", &component("Kid")),
            ("src/fine.rs", &component("Fine")),
        ],
    );
    let out = scan(&[krate("app", &root)], &[]);
    assert!(out.refused.is_empty(), "{:?}", out.refused);
    assert_eq!(components(&out.parts), ["app::broken::kid::Kid@1", "app::fine::Fine@1"]);
    assert_eq!(out.skipped.len(), 1);
    assert!(out.skipped[0].file.ends_with("src/broken.rs"), "{:?}", out.skipped);
}

/// CrewForge's `state_props!` shape: a local `macro_rules!` stamping out
/// `#[props] #[derive(IdealystSchema)]` structs. Their schemas must
/// appear, and a component's `line!()` inside a macro is the
/// invocation's line, as rustc reports it.
#[test]
fn expands_local_macro_rules_that_emit_catalog_macros() {
    let root = tree(
        "localmacro",
        &[(
            "src/lib.rs",
            r#"
macro_rules! state_props {
    ($name:ident) => {
        #[runtime_core::props]
        #[derive(IdealystSchema)]
        struct $name {
            #[prop(static)]
            state: AccessState,
        }
    };
}

macro_rules! screen {
    ($name:ident) => {
        #[component]
        fn $name() -> Element { ui! { view() } }
    };
}

// Not a catalog macro: never expanded (its input would not match).
macro_rules! unrelated { (x) => {}; }

state_props!(DoorsProps);
state_props!(WhoProps);
screen!(Doors);
unrelated!(this does not match);
"#,
        )],
    );
    let out = scan(&[krate("app", &root)], &[]);
    assert!(out.refused.is_empty(), "{:?}", out.refused);
    let mut schemas: Vec<&str> = out.parts.props_schemas.iter().map(|s| s.short_name).collect();
    schemas.sort();
    assert_eq!(schemas, ["DoorsProps", "WhoProps"]);
    // `#[prop(static)]` kept the field type unwrapped.
    assert_eq!(out.parts.props_schemas[0].fields[0].type_str, "AccessState");
    assert_eq!(components(&out.parts), ["app::Doors@25"]);
}

/// LumiTask #4280: a component whose props are its parameters registered
/// each prop's name and type and dropped its docs. The struct it generates
/// is registered as a hand-written `#[derive(IdealystSchema)]` one is.
#[test]
fn regression_inline_props_register_their_docs_4280() {
    let root = tree(
        "inlinedocs",
        &[(
            "src/lib.rs",
            r#"
#[component]
fn Grid(
    /// Columns from `Sm` up.
    #[prop(static, default = 2usize)] columns: usize,
    /// Called with the row.
    pick: Event<usize>,
    title: String,
) -> Element { ui! { view() } }

#[component]
fn Bare() -> Element { ui! { view() } }
"#,
        )],
    );
    let out = scan(&[krate("app", &root)], &[]);
    assert!(out.refused.is_empty(), "{:?}", out.refused);
    let schemas: Vec<&str> = out.parts.props_schemas.iter().map(|s| s.short_name).collect();
    assert_eq!(schemas, ["GridProps"], "a component with no props has no struct to document");
    let fields: Vec<(&str, &str)> = out.parts.props_schemas[0].fields.iter().map(|f| (f.name, f.doc)).collect();
    assert_eq!(fields, [("columns", "Columns from `Sm` up."), ("on_pick", "Called with the row."), ("title", "")]);
    assert!(out.parts.types.iter().any(|t| t.short_name == "GridProps"), "`describe` finds the struct by name");
}

/// An app invoking a dependency's exported catalog macro (idea-theme's
/// `tone!`), bare or through a renamed crate path.
#[test]
fn expands_a_dependencys_exported_macro_even_through_a_renamed_crate() {
    let dep = tree(
        "depmacro-dep",
        &[(
            "src/macros.rs",
            r#"
#[macro_export]
macro_rules! tone {
    ($vis:vis $name:ident) => {
        #[derive(Copy, Clone, Default, ::runtime_core::IdealystSchema)]
        #[schema(value_of = "ToneRef")]
        $vis struct $name;
    };
}
"#,
        )],
    );
    let app = tree("depmacro-app", &[("src/lib.rs", "tone!(pub Brand);\ntheme::tone!(Accent);\n")]);
    let deps = [MacroCrate { name: "idea_theme".into(), src_dir: dep.join("src") }];
    let out = scan(&[krate("app", &app)], &deps);
    assert!(out.refused.is_empty(), "{:?}", out.refused);
    let mut values: Vec<(&str, &str)> = out.parts.values.iter().map(|v| (v.short_name, v.value_of)).collect();
    values.sort();
    assert_eq!(values, [("Accent", "ToneRef"), ("Brand", "ToneRef")]);
}

/// What the scan cannot reproduce refuses the crate holding it — never
/// silently missing entries — and only that crate: a catalog type
/// registered by hand, a catalog macro invocation no rule matches.
#[test]
fn refuses_what_it_cannot_reproduce_crate_by_crate() {
    let handwritten = tree(
        "handwritten",
        &[(
            "src/lib.rs",
            "inventory::submit! { ::runtime_core::__mcp::IconSetEntry { name: \"mine\", icons: ICONS } }\n",
        )],
    );
    let nomatch = tree(
        "nomatch",
        &[(
            "src/lib.rs",
            "macro_rules! m { ($n:ident) => { #[component] fn $n() -> Element { todo!() } }; }\nm!(1 2 3);\n",
        )],
    );
    // A dependency's token macro, invoked through a local wrapper, the
    // way idea-theme's `catalog_token!` reaches `register_style_token!`.
    let tokens = tree(
        "tokens",
        &[(
            "src/lib.rs",
            "macro_rules! catalog_token { ($n:expr) => { ::runtime_core::register_style_token!($n, {}); }; }\ncatalog_token!(\"gap\");\n",
        )],
    );
    let vocab = tree(
        "tokens-dep",
        &[(
            "src/lib.rs",
            "#[macro_export]\nmacro_rules! register_style_token { ($n:expr, $d:block) => { $crate::glue::__mcp::inventory::submit! { $crate::glue::__mcp::StyleTokenEntry { name: $n, default_value: $crate::glue::__mcp::TokenDefault::Resolver(|| $d) } } }; }\n",
        )],
    );
    let fine = tree("fine", &[("src/lib.rs", &component("Fine"))]);
    let deps = [MacroCrate { name: "runtime_vocabulary".into(), src_dir: vocab.join("src") }];
    let out = scan(
        &[krate("handwritten", &handwritten), krate("nomatch", &nomatch), krate("tokens", &tokens), krate("fine", &fine)],
        &deps,
    );
    let refused: Vec<(usize, String)> = out.refused.iter().map(|r| (r.krate, r.error.message.clone())).collect();
    assert_eq!(refused.len(), 3, "{refused:?}");
    assert!(refused[0].0 == 0 && refused[0].1.contains("IconSetEntry"), "{refused:?}");
    assert!(refused[1].0 == 1 && refused[1].1.contains("no rule"), "{refused:?}");
    assert!(refused[2].0 == 2 && refused[2].1.contains("StyleTokenEntry"), "{refused:?}");
    // The scannable crate is read, and nothing of the refused ones is.
    assert_eq!(components(&out.parts), ["fine::Fine@1"]);

    // A catalog type registered under its bare (imported) name is still a
    // hand registration — refused, not skipped as someone else's.
    let bare = tree("bare", &[("src/lib.rs", "use mcp_catalog::ScopeEntry;\ninventory::submit! { ScopeEntry { slug: \"core\", title: \"Core\", docs: \"\", module_path: \"x\", order: CORE_ORDER } }\n")]);
    let out = scan(&[krate("bare", &bare)], &[]);
    assert_eq!(out.refused.len(), 1, "{:?}", out.refused);

    // A `#[derive(Tokens)]` THEME registers a token set whose names and
    // defaults exist only after compilation: refused. A SHAPE (no
    // `default`) registers nothing and scans clean.
    let theme = tree(
        "theme",
        &[("src/lib.rs", "#[derive(Tokens, Clone)]\n#[tokens(default = light, prefix = \"app\")]\npub struct AppTheme { pub surface: Color }\n")],
    );
    let out = scan(&[krate("theme", &theme)], &[]);
    assert_eq!(out.refused.len(), 1, "{:?}", out.refused);
    assert!(out.refused[0].error.message.contains("derive(Tokens)"), "{:?}", out.refused);
    // …and so is one a local `macro_rules!` stamps out.
    let stamped = tree(
        "stamped",
        &[("src/lib.rs", "macro_rules! theme { ($n:ident) => { #[derive(Tokens, Clone)] #[tokens(default = light)] pub struct $n { pub surface: Color } }; }\ntheme!(AppTheme);\n")],
    );
    let out = scan(&[krate("stamped", &stamped)], &[]);
    assert_eq!(out.refused.len(), 1, "{:?}", out.refused);
    let shape = tree("shape", &[("src/lib.rs", "#[derive(Tokens, Clone)]\npub struct Swatch { pub soft_bg: Color }\n")]);
    let out = scan(&[krate("shape", &shape)], &[]);
    assert!(out.refused.is_empty(), "{:?}", out.refused);

    // An inventory registration of something else entirely is not ours.
    let root = tree("otherinventory", &[("src/lib.rs", "inventory::submit! { crate::Plugin { name: \"x\" } }\n")]);
    let out = scan(&[krate("app", &root)], &[]);
    assert!(out.refused.is_empty() && out.parts.components.is_empty());
}

/// A file with no catalog code is only tokenized for its `mod`
/// declarations; those must still be read exactly — attributes over
/// several lines, visibility, two declarations on one line, nested
/// inline modules.
#[test]
fn a_lightly_read_file_still_yields_every_module() {
    let root = tree(
        "lightmods",
        &[
            (
                "src/lib.rs",
                "//! No catalog code here.\npub(crate) mod a; mod b;\n#[cfg(all(\n    unix,\n    feature = \"on\"\n))]\npub mod c;\n#[cfg(windows)]\nmod gone;\nmod outer {\n    pub(super) mod d;\n}\nfn helper() -> u32 { 1 }\n",
            ),
            ("src/a.rs", &component("A")),
            ("src/b.rs", &component("B")),
            ("src/c.rs", &component("C")),
            ("src/gone.rs", &component("Gone")),
            ("src/outer/d.rs", &component("D")),
        ],
    );
    let out = scan(&[krate("app", &root)], &[]);
    assert!(out.refused.is_empty() && out.skipped.is_empty(), "{:?} {:?}", out.refused, out.skipped);
    assert_eq!(components(&out.parts), ["app::a::A@1", "app::b::B@1", "app::c::C@1", "app::outer::d::D@1"]);
}

/// A `stylesheet!` is read like the compiled macro registers it: its
/// vocabulary, axes, overrides, states and the properties it sets. One
/// `cfg`'d off registers nothing.
#[test]
fn reads_a_stylesheet_and_skips_one_cfgd_off() {
    let root = tree(
        "stylesheets",
        &[(
            "src/lib.rs",
            "stylesheet! {\n    /// A card.\n    pub Card<IdeaThemeRef> {\n        base(t) { background: t.color.surface(), padding: 4.0 }\n        variant size {\n            #[default]\n            small(_t) {}\n            large(_t) { padding: 8.0 }\n        }\n        override padding: f32\n        state hovered(t) { border_color: t.color.border() }\n    }\n}\n#[cfg(feature = \"off\")]\nstylesheet! { pub Gone<()> { base(_t) { opacity: 0.5 } } }\n",
        )],
    );
    let out = scan(&[krate("app", &root)], &[]);
    assert!(out.refused.is_empty(), "{:?}", out.refused);
    let sheets: Vec<_> = out.parts.stylesheets.iter().map(|s| s.name).collect();
    assert_eq!(sheets, ["Card"], "the cfg'd-off sheet registers nothing");
    let card = out.parts.stylesheets[0];
    assert_eq!((card.module_path, card.line, card.docs, card.vocabulary), ("app", 1, "A card.", "IdeaThemeRef"));
    assert_eq!(card.axes.len(), 1);
    assert_eq!((card.axes[0].name, card.axes[0].type_name, card.axes[0].default), ("size", "CardSize", "small"));
    assert_eq!(card.axes[0].values, ["small", "large"]);
    assert_eq!((card.overrides[0].name, card.overrides[0].type_str), ("padding", "f32"));
    assert_eq!(card.states, ["hovered"]);
    assert!(card.properties.contains(&"padding_left") && card.properties.contains(&"border_top_color"), "{:?}", card.properties);
    assert!(!card.properties.contains(&"padding"), "shorthands are expanded: {:?}", card.properties);
}

/// A `component_styles!` is read like the compiled macro registers it:
/// its slots with the axes, states and properties of each, its merged
/// axes, and the value markers of each axis.
#[test]
fn reads_a_component_styles_declaration() {
    let root = tree(
        "component-styles",
        &[(
            "src/lib.rs",
            "component_styles! {\n    /// A field.\n    pub Field<AppTheme> {\n        axis appearance { #[default] contained, outlined }\n        /// The box.\n        slot input {\n            base(t) { background: t.color.surface(), padding: 4.0 }\n            variant size { #[default] sm(_t) {} md(_t) { padding: 8.0 } }\n            state focused(t) { border_color: t.color.primary() }\n        }\n        slot label { base(t) { color: t.color.text() } }\n    }\n}\n",
        )],
    );
    let out = scan(&[krate("app", &root)], &[]);
    assert!(out.refused.is_empty(), "{:?}", out.refused);
    assert_eq!(out.parts.component_styles.len(), 1);
    let field = out.parts.component_styles[0];
    assert_eq!(
        (field.name, field.docs, field.vocabulary, field.styles, field.slot_styles),
        ("Field", "A field.", "AppTheme", "FieldStyles", "FieldSlotStyles")
    );
    let axes: Vec<(&str, &str, &str)> = field.axes.iter().map(|a| (a.name, a.type_name, a.default)).collect();
    assert_eq!(axes, [("appearance", "FieldAppearance", "contained"), ("size", "FieldSize", "sm")]);
    let input = &field.slots[0];
    assert_eq!((input.name, input.docs, input.axes, input.states), ("input", "The box.", &["size"][..], &["focused"][..]));
    assert!(input.properties.contains(&"padding_top") && input.properties.contains(&"border_left_color"), "{:?}", input.properties);
    assert_eq!(field.slots[1].properties, ["color"]);
    let values: Vec<&str> = out.parts.values.iter().filter(|v| v.value_of == "FieldAppearance").map(|v| v.short_name).collect();
    assert_eq!(values, ["Contained", "Outlined"], "each axis value is a marker, as compiled");
}

/// T-3, scan half (docs/specs/3868-design-primitives.md §9.1): every
/// component gets a `DeclarativeVerdict`, a refused one names its reason
/// kind, an opted-in one that lowers registers its definition, and a
/// `#[derive(PropControl)]` enum registers its keys, as compiled.
#[test]
fn records_a_declarative_verdict_per_refusal_kind() {
    let cases: &[(&str, &str)] = &[
        ("shape", "pub fn Shape() -> Element { log(); ui! { view() } }"),
        ("needs_signals", "pub fn NeedsSignals(value: Signal<bool>) -> Element { ui! { view() } }"),
        ("handle", "pub fn Handle(r: Ref<ViewHandle>) -> Element { ui! { view(bind = r) } }"),
        ("closure_child", "pub fn ClosureChild() -> Element { ui! { view { move || ui! { view() } } } }"),
        ("code_expression", "pub fn CodeExpression() -> Element { ui! { view(gap = 4.0 * 2.0) } }"),
        ("event_returns_value", "pub fn EventReturnsValue(on_key: Rc<dyn Fn(u32) -> bool>) -> Element { ui! { view() } }"),
        (
            "borrowed_event",
            "pub fn BorrowedEvent(on_paste: Rc<dyn Fn()>) -> Element { ui! { text_input(on_paste = move |e: &PasteEvent| on_paste()) } }",
        ),
        ("generic_type", "pub fn GenericType<T: Clone>(x: T) -> Element { ui! { view() } }"),
        ("builder_primitive", "pub fn BuilderPrimitive() -> Element { view().child(text(\"x\")) }"),
        ("sheet_not_data", "pub fn SheetNotData(s: StyleSource) -> Element { ui! { view(style = s) } }"),
        ("unknown_primitive", "pub fn UnknownPrimitive() -> Element { ui! { view { portal(target) } } }"),
        ("impure_let", "pub fn ImpureLet(x: String) -> Element { let y = x.len(); ui! { view() } }"),
        ("animation", "pub fn Animation() -> Element { let a = animated!(0.0); ui! { view() } }"),
        ("reactive_read", "pub fn ReactiveRead(n: f32) -> Element { ui! { view(gap = n * 2.0) } }"),
        ("set_once_reactive", "pub fn SetOnceReactive(focused: bool) -> Element { ui! { text_input(autofocus = focused) } }"),
    ];
    let mut src = String::from(
        "#[derive(Clone, Copy, PartialEq, PropControl)]\npub enum Tone { Neutral, Danger }\n\n\
         /// A label.\n#[component(declarative)]\npub fn Badge(label: String, tone: Tone) -> Element { ui! { text { \"{label}\" } } }\n",
    );
    for (_, f) in cases {
        src.push_str(&format!("#[component]\n{f}\n"));
    }
    let root = tree("declarative", &[("src/lib.rs", &src)]);
    let out = scan(&[krate("app", &root)], &[]);
    assert!(out.refused.is_empty(), "{:?}", out.refused);

    let verdicts = &out.parts.declarative_verdicts;
    assert_eq!(verdicts.len(), cases.len() + 1, "one verdict per component");
    for (kind, f) in cases {
        let name = f.trim_start_matches("pub fn ").split(['(', '<']).next().unwrap();
        let v = verdicts.iter().find(|v| v.name == name).unwrap_or_else(|| panic!("no verdict for {name}"));
        assert!(!v.declarative, "{name}");
        assert!(v.reasons.iter().any(|r| r.kind == *kind), "{name}: {:?}", v.reasons.iter().map(|r| r.kind).collect::<Vec<_>>());
    }
    // `function_not_declarative` takes the whole catalog: which functions
    // are marked is known once every file is read.
    let root = tree(
        "declarative-calls",
        &[(
            "src/lib.rs",
            "/// Saves.\n#[declarative_fn]\npub fn save(id: String) {}\npub fn close() {}\n\
             #[component]\npub fn Saver(id: String) -> Element { ui! { button(on_click = save(id)) } }\n\
             #[component]\npub fn Closer() -> Element { ui! { button(on_click = close()) } }\n",
        )],
    );
    let called = scan(&[krate("app", &root)], &[]).parts;
    let f = called.declarative_fns[0];
    assert_eq!((f.module_path, f.name, f.action, f.doc, f.args[0].name, f.args[0].ty), ("app", "save", "", "Saves.", "id", "\"text\""));
    let cat = mcp_catalog::ResolvedCatalog::build_from_json(&called.to_json().to_string()).unwrap();
    let verdict = |name: &str| cat.declarative_verdict(cat.entries().iter().find(|e| e.name == name).unwrap()).unwrap();
    assert!(verdict("Saver").declarative);
    assert_eq!(verdict("Closer").reasons[0].kind, "function_not_declarative");

    let badge = verdicts.iter().find(|v| v.name == "Badge").unwrap();
    assert!(badge.declarative && badge.reasons.is_empty());
    assert_eq!(badge.choice_types, ["Tone"]);

    assert_eq!(out.parts.declarative.len(), 1, "only the opted-in component registers a definition");
    let def: serde_json::Value = serde_json::from_str(out.parts.declarative[0].json).unwrap();
    assert_eq!(def["name"], "Badge");
    assert_eq!(def["doc"], "A label.");
    let tone_prop = def["props"].as_array().unwrap().iter().find(|p| p["name"] == "tone").unwrap();
    assert_eq!(tone_prop["type"], serde_json::json!({"choice_type": "Tone"}));

    let tone = out.parts.choice_types.iter().find(|c| c.name == "Tone").expect("derive(PropControl) registers its keys");
    assert_eq!((tone.module_path, tone.keys), ("app", &["neutral", "danger"][..]));
}

/// #4122: a handler's call is looked up by what the source's imports make
/// it name, not by its last segment.
#[test]
fn a_4122_calls_are_resolved_through_imports() {
    let lib = "mod actions;\nmod api;\nmod ui;\n";
    let actions = "#[declarative_fn]\npub fn save() {}\n";
    let api = "pub use crate::actions::save;\n";
    let component = |name: &str, call: &str| {
        format!("#[component]\npub fn {name}() -> Element {{ ui! {{ pressable(on_click = {call}()) }} }}\n")
    };
    let cases = [
        ("renamed", "use crate::actions::save as keep;\n", "keep", None),
        ("module_renamed", "use crate::actions as acts;\n", "acts::save", None),
        ("shadowed", "pub fn save() {}\n", "save", Some("function_not_declarative")),
        ("reexported", "use crate::api::save;\n", "save", None),
        ("glob", "use crate::api::*;\n", "save", None),
        ("through_super", "use super::super::actions::save as s;\n", "s", None),
        ("elsewhere", "use other::save;\n", "save", Some("function_unresolved")),
    ];
    let ui: String = cases.iter().map(|(m, _, _, _)| format!("mod {m};\n")).collect();
    let mut files = vec![
        ("src/lib.rs".to_string(), lib.to_string()),
        ("src/actions.rs".to_string(), actions.to_string()),
        ("src/api.rs".to_string(), api.to_string()),
        ("src/ui.rs".to_string(), ui),
    ];
    for (module, imports, call, _) in &cases {
        files.push((format!("src/ui/{module}.rs"), format!("{imports}{}", component("Host", call))));
    }
    let files: Vec<(&str, &str)> = files.iter().map(|(p, t)| (p.as_str(), t.as_str())).collect();
    let root = tree("declarative-imports", &files);
    let out = scan(&[krate("app", &root)], &[]);
    assert!(out.refused.is_empty(), "{:?}", out.refused);
    let cat = mcp_catalog::ResolvedCatalog::build_from_json(&out.parts.to_json().to_string()).unwrap();
    for (module, _, call, want) in cases {
        let path = format!("app::ui::{module}");
        let entry = cat.entries().iter().find(|e| e.module_path == path).unwrap();
        let verdict = cat.declarative_verdict(entry).unwrap();
        let got = verdict.reasons.first().map(|r| r.kind.as_str());
        assert_eq!(got, want, "{module}: `{call}()`");
    }
}

/// A declarative definition names each component it places by the path its
/// `use` item gives, through a renamed dependency, so two crates' `Card`s
/// stay apart. One of the same module stays as written.
#[test]
fn declarative_component_tags_are_resolved_through_imports_and_renames() {
    let root = tree(
        "component_paths",
        &[(
            "src/lib.rs",
            "use ui::Card;\nuse kit::Pill as Chip;\n#[component]\npub fn Local() -> Element { ui! { view() } }\n\
             #[component(declarative)]\npub fn Host() -> Element { ui! { view { Card() Chip() Local() } } }\n",
        )],
    );
    let mut krate = krate("app", &root);
    krate.renames = vec![("ui".to_string(), "idea_ui".to_string())];
    let out = scan(&[krate], &[]);
    assert!(out.refused.is_empty(), "{:?}", out.refused);
    let def = out.parts.declarative.iter().find(|d| d.name == "Host").expect("Host's definition").json;
    for tag in ["\"=idea_ui::Card\"", "\"=kit::Pill\"", "\"Local\""] {
        assert!(def.contains(tag), "{tag} in {def}");
    }
}
