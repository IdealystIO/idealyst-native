//! Format-3 codegen against the lowering (docs/specs/3868-design-primitives.md
//! T-4, and the round-trip half of T-9): every definition under
//! `v3/design/`, generated as Rust (`design_mcp::format3::generate`, the
//! path `design_generate` takes) and lowered again by
//! `runtime-macros-declarative`, is the definition: `lower(codegen(D)) == D`.
//!
//! The lowering sees one fn and one `component_styles!`, as the macros do,
//! so this test does what the catalog does with their output: resolves
//! the choice and record placeholders from the generated enums, structs
//! and axes, names component nodes by path (`app::Badge`, or a native
//! component's `use` path with `"native": true`) and attaches the sheets.
//! What it normalises on both sides, each a difference of spelling with
//! no meaning: node ids (the lowering numbers nodes `n0…` in preorder; the
//! format's ids are per file), nested `and`/`or` (Rust's `a && b && c` is
//! two binary `&&`s), an empty `_` match arm (codegen adds one when the
//! arms don't cover every key, which Rust requires), the order of `uses`,
//! and a screen's kind (a screen generates as a component, routes being
//! the app's).
//!
//! The generated modules are committed under `v3/src/design/`;
//! `generated_modules_are_the_committed_ones` fails when codegen's output
//! changes. Rerun it with `UPDATE_GENERATED=1` to rewrite them. This crate
//! compiles them too, so when the committed ones don't build, empty the
//! files first.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use design_mcp::format3::{self, Catalogued, Generated, Project};
use design_model::v3::{resolve, Definition, Library, PropType, ResolvedTheme};
use runtime_core::{Length, TokenEntry, TokenValue, Tokens};
use runtime_macros_declarative::sheet::{attach, lower_sheets, SheetLowering};
use serde_json::{json, Value as Json};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("v3")
}

fn catalogued() -> Catalogued {
    Catalogued {
        natives: BTreeMap::from([
            ("idea_ui::Button".to_string(), vec!["label".into(), "tone".into(), "on_click".into()]),
            ("idea_ui::Card".to_string(), vec![]),
        ]),
        functions: BTreeMap::from([
            ("app::actions::archive".to_string(), vec![PropType::Text, PropType::Bool]),
            ("app::actions::take_u32".to_string(), vec![PropType::Number]),
            ("app::actions::take_i32".to_string(), vec![PropType::Number]),
            ("app::actions::take_f32".to_string(), vec![PropType::Number, PropType::List(Box::new(PropType::Number))]),
        ]),
        numbers: ["u32", "i32"]
            .iter()
            .map(|t| (format!("app::actions::take_{t}"), vec![t.to_string()]))
            .chain([("app::actions::take_f32".to_string(), vec!["f32".to_string(), "f32".to_string()])])
            .collect(),
        actions: BTreeMap::from([("toast.show".to_string(), vec![PropType::Text])]),
        native_events: BTreeMap::from([("idea_ui::Button".to_string(), BTreeMap::from([("on_click".to_string(), vec![])]))]),
        ..Catalogued::default()
    }
}

/// Every file `design_generate` writes for the fixture, by path.
fn generate_all(project: &Project) -> BTreeMap<String, Generated> {
    let mut out = BTreeMap::new();
    for (path, _) in project.definitions() {
        let options = design_codegen::v3::Options {
            numbers: catalogued().numbers,
            native_events: catalogued().native_events,
            ..Default::default()
        };
        let (files, _) = format3::generate(project, path, &options).unwrap_or_else(|e| panic!("{path}: {e}"));
        for f in files {
            out.insert(f.path.clone(), f);
        }
    }
    out
}

#[test]
fn fixture_design_files_check_clean() {
    let project = Project::load(&root());
    assert!(project.unreadable.is_empty(), "{:?}", project.unreadable);
    for path in project.files.keys() {
        let (text, errors) = format3::report(&project, path, &catalogued());
        assert!(!errors, "{path}: {text}");
    }
}

#[test]
fn generated_modules_are_the_committed_ones() {
    let project = Project::load(&root());
    let files = generate_all(&project);
    let update = std::env::var_os("UPDATE_GENERATED").is_some();
    let mut stale = Vec::new();
    for (path, f) in &files {
        let on_disk = root().join(path);
        if update {
            std::fs::create_dir_all(on_disk.parent().unwrap()).unwrap();
            std::fs::write(&on_disk, &f.text).unwrap();
        } else if std::fs::read_to_string(&on_disk).ok().as_deref() != Some(f.text.as_str()) {
            stale.push(path.clone());
        }
    }
    assert!(stale.is_empty(), "stale generated modules (rerun with UPDATE_GENERATED=1): {stale:?}");
    // Every module the fixture's design files make, and no other file.
    let mut committed: Vec<String> = std::fs::read_dir(root().join(format3::GENERATED_DIR))
        .unwrap()
        .map(|e| format!("{}/{}", format3::GENERATED_DIR, e.unwrap().file_name().to_string_lossy()))
        .collect();
    committed.sort();
    assert_eq!(committed, files.keys().cloned().collect::<Vec<_>>());
}

/// T-4: lowering each generated module gives its definition back.
#[test]
fn lowering_generated_rust_gives_each_definition_back() {
    let project = Project::load(&root());
    let files = generate_all(&project);
    let mut seen = 0;
    for (path, def) in project.definitions() {
        let module = &files[&format!("{}/{}.rs", format3::GENERATED_DIR, design_model::snake_case(&def.name))];
        let modules: Vec<&str> = files.values().map(|f| f.text.as_str()).collect();
        let lowered = lower(&module.text, &project, &modules);
        let want = normalize(serde_json::to_value(def).unwrap(), true);
        let got = normalize(serde_json::to_value(Definition::load(&lowered.to_string()).unwrap()).unwrap(), false);
        assert!(
            got == want,
            "{path}: lower(codegen(D)) != D\n--- D\n{}\n--- lowered\n{}\n--- generated\n{}",
            serde_json::to_string_pretty(&want).unwrap(),
            serde_json::to_string_pretty(&got).unwrap(),
            module.text
        );
        seen += 1;
    }
    assert_eq!(seen, 13, "every fixture definition round-trips");
}

/// A registered action round-trips from Rust and back, with `uses`.
#[test]
fn a_registered_action_round_trips() {
    let source = r#"
        #[component(declarative)]
        pub fn Saver(#[prop(default = "Saved")] message: String) -> Element {
            ui! { pressable(on_click = move || action::toast::show(message)) { text { "Save" } } }
        }
    "#;
    round_trip(source, &["action::toast::show(message)"]);
}

/// T-9's round-trip half: a pure `let` lowers to its value, substituted
/// where it's read; codegen writes that value back inline, and lowering
/// the result gives the same definition.
#[test]
fn a_let_select_is_written_back_inline() {
    let source = r#"
        /// Says hello.
        #[component(declarative)]
        pub fn Greeting(#[prop(default = "")] name: String, #[prop(default = false)] loud: bool) -> Element {
            let shown = loud.select("HELLO", "hello");
            ui! { view { text { shown } text { name } } }
        }
    "#;
    round_trip(source, &[r#"loud.select("HELLO", "hello")"#]);
}

/// Lower `source`, generate the definition, check the module holds each
/// of `spelled` and no `let`, and lower it again: the same definition.
fn round_trip(source: &str, spelled: &[&str]) {
    let project = Project::default();
    let first = lower(source, &project, &[]);
    let def = Definition::load(&first.to_string()).unwrap();
    let defs = BTreeMap::from([(def.name.clone(), &def)]);
    let cg = design_codegen::v3::Project {
        manifest: format3::manifest(),
        tokens: None,
        themes: &[],
        definitions: defs,
        options: Default::default(),
    };
    let module = design_codegen::v3::generate_definition(&def, &cg, &["source.component.json"]).unwrap().module;
    assert!(!module.text.contains("let "), "{}", module.text);
    for s in spelled {
        assert!(module.text.contains(s), "`{s}` in\n{}", module.text);
    }
    let second = lower(&module.text, &project, &[]);
    assert_eq!(normalize(second, false), normalize(first, false), "{}", module.text);
}

// ---- lowering a generated module, as the macros and the catalog do -----

/// The definition `text`'s `#[component]` fn lowers to, its placeholders
/// resolved and its `component_styles!` attached. `modules` are the other
/// generated ones, whose types it may import.
fn lower(text: &str, project: &Project, modules: &[&str]) -> Json {
    let file = syn::parse_file(text).unwrap_or_else(|e| panic!("the generated module doesn't parse: {e}\n{text}"));
    let mut def = None;
    let mut sheets = None;
    let mut types = Types::default();
    for other in modules {
        types.read(&syn::parse_file(other).unwrap());
    }
    types.read(&file);
    let mut uses: BTreeMap<String, String> = BTreeMap::new();
    for item in &file.items {
        match item {
            syn::Item::Fn(f) if f.attrs.iter().any(|a| a.path().is_ident("component")) => {
                let l = runtime_macros_declarative::lower_component(f, &[]).unwrap_or_else(|reasons| {
                    panic!("the generated fn doesn't lower: {:?}\n{text}", reasons.iter().map(|r| (&r.at, &r.message)).collect::<Vec<_>>())
                });
                def = Some(l.definition);
            }
            syn::Item::Macro(m) if m.mac.path.is_ident("component_styles") => {
                match lower_sheets(m.mac.tokens.clone()) {
                    SheetLowering::Sheets(s) => sheets = Some(s.to_json()),
                    SheetLowering::Refused(r) => {
                        panic!("the generated sheets don't lower: {:?}\n{text}", r.iter().map(|r| (&r.at, &r.message)).collect::<Vec<_>>())
                    }
                }
            }
            syn::Item::Use(u) => use_paths(&u.tree, String::new(), &mut uses),
            _ => {}
        }
    }
    let mut def = def.expect("a #[component] fn");
    if let Some(s) = &sheets {
        assert!(attach(&mut def, s), "the sheets attach");
    }
    for p in def.get_mut("props").and_then(Json::as_array_mut).into_iter().flatten() {
        types.resolve(&mut p["type"]);
        // The catalog's to read; a definition doesn't have it.
        p.as_object_mut().unwrap().remove("required");
    }
    // A project's own function is `app::…` in a design, whatever its crate.
    in_calls(&mut def["body"]);
    let names: Vec<String> = project.definitions().map(|(_, d)| d.name.clone()).collect();
    visit_nodes(&mut def["body"], &mut |n| {
        let Some(c) = n.get("c").and_then(Json::as_str).map(str::to_string) else { return };
        if design_model::v3::def::is_primitive_name(&c) {
            return;
        }
        if names.contains(&c) {
            n["c"] = json!(format!("{}{c}", format3::PROJECT_PREFIX));
        } else {
            n["c"] = json!(uses.get(&c).unwrap_or_else(|| panic!("`{c}` is neither a definition nor imported")));
            n["native"] = json!(true);
        }
    });
    def
}

fn in_calls(v: &mut Json) {
    match v {
        Json::Object(o) => {
            if let Some(path) = o.get("call").and_then(Json::as_str).and_then(|p| p.strip_prefix("crate::")) {
                let path = format!("{}{path}", format3::PROJECT_PREFIX);
                o.insert("call".into(), path.into());
            }
            o.values_mut().for_each(in_calls);
        }
        Json::Array(a) => a.iter_mut().for_each(in_calls),
        _ => {}
    }
}

/// The `axis name { #[default] a, b }` declarations of a
/// `component_styles!`, as `(axis type, keys)`: what the catalog reads an
/// axis type's keys from.
fn axis_decls(tokens: proc_macro2::TokenStream) -> Vec<(String, Vec<String>)> {
    use proc_macro2::TokenTree;
    let top: Vec<TokenTree> = tokens.into_iter().collect();
    let name = top.iter().find_map(|t| match t {
        TokenTree::Ident(i) if i != "pub" => Some(i.to_string()),
        _ => None,
    });
    let name = name.expect("a declared name");
    let Some(TokenTree::Group(body)) = top.last() else { return Vec::new() };
    let items: Vec<TokenTree> = body.stream().into_iter().collect();
    let mut out = Vec::new();
    for w in items.windows(3) {
        if let [TokenTree::Ident(kw), TokenTree::Ident(axis), TokenTree::Group(values)] = w {
            if kw == "axis" {
                let keys = values
                    .stream()
                    .into_iter()
                    .filter_map(|t| match t {
                        TokenTree::Ident(i) => Some(i.to_string()),
                        _ => None,
                    })
                    .filter(|k| k != "default")
                    .collect();
                out.push((format!("{name}{}", design_manifest::pascal_case(&axis.to_string())), keys));
            }
        }
    }
    out
}

fn use_paths(tree: &syn::UseTree, prefix: String, out: &mut BTreeMap<String, String>) {
    match tree {
        syn::UseTree::Path(p) => use_paths(&p.tree, format!("{prefix}{}::", p.ident), out),
        syn::UseTree::Name(n) => {
            out.insert(n.ident.to_string(), format!("{prefix}{}", n.ident));
        }
        syn::UseTree::Rename(r) => {
            out.insert(r.rename.to_string(), format!("{prefix}{}", r.ident));
        }
        syn::UseTree::Group(g) => g.items.iter().for_each(|t| use_paths(t, prefix.clone(), out)),
        _ => {}
    }
}

#[derive(Default)]
struct Types {
    enums: BTreeMap<String, Vec<String>>,
    structs: BTreeMap<String, Vec<(String, syn::Type)>>,
}

impl Types {
    fn read(&mut self, file: &syn::File) {
        for item in &file.items {
            match item {
                syn::Item::Macro(m) if m.mac.path.is_ident("component_styles") => {
                    self.enums.extend(axis_decls(m.mac.tokens.clone()));
                }
                syn::Item::Enum(e) => {
                    let keys = e.variants.iter().map(|v| design_manifest::choice_key(&v.ident.to_string()).unwrap()).collect();
                    self.enums.insert(e.ident.to_string(), keys);
                }
                syn::Item::Struct(s) => {
                    let fields = s.fields.iter().map(|f| (f.ident.as_ref().unwrap().to_string(), f.ty.clone())).collect();
                    self.structs.insert(s.ident.to_string(), fields);
                }
                _ => {}
            }
        }
    }

    /// `{"choice_type": T}` / `{"record_type": T}` → the type's keys or
    /// fields, as the catalog resolves them.
    fn resolve(&self, ty: &mut Json) {
        let Json::Object(o) = ty else { return };
        if let Some(name) = o.get("choice_type").or_else(|| o.get("record_type")).and_then(Json::as_str).map(str::to_string) {
            *ty = self.named(&name);
            return;
        }
        for v in o.values_mut() {
            match v {
                Json::Array(items) => items.iter_mut().for_each(|v| self.resolve(v)),
                other => self.resolve(other),
            }
        }
    }

    fn named(&self, name: &str) -> Json {
        if let Some(keys) = self.enums.get(name) {
            return json!({ "choice": keys });
        }
        let fields = self.structs.get(name).unwrap_or_else(|| panic!("no type `{name}` in the module"));
        let record: serde_json::Map<String, Json> = fields.iter().map(|(n, t)| (n.clone(), self.rust(t))).collect();
        json!({ "record": record })
    }

    /// A record field's Rust type as a prop type.
    fn rust(&self, ty: &syn::Type) -> Json {
        let syn::Type::Path(p) = ty else { panic!("a field type") };
        let seg = p.path.segments.last().unwrap();
        match seg.ident.to_string().as_str() {
            "String" => json!("text"),
            "bool" => json!("bool"),
            "f32" => json!("number"),
            "IconData" => json!("icon"),
            "ImageSource" => json!("image"),
            "ToneRef" => json!({ "tone": "intent" }),
            "Vec" => {
                let syn::PathArguments::AngleBracketed(a) = &seg.arguments else { panic!("Vec<T>") };
                let Some(syn::GenericArgument::Type(inner)) = a.args.first() else { panic!("Vec<T>") };
                json!({ "list": self.rust(inner) })
            }
            other => self.named(other),
        }
    }
}

// ---- normalising ---------------------------------------------------------

/// The spelling differences that carry no meaning (the module docs).
/// `design` is the design file's side.
fn normalize(mut def: Json, design: bool) -> Json {
    if design && def["kind"] == "screen" {
        def["kind"] = json!("component");
    }
    if let Some(uses) = def.get_mut("uses").and_then(Json::as_array_mut) {
        uses.sort_by_key(|u| u.to_string());
    }
    let mut next = 0;
    renumber(&mut def["body"], &mut next);
    flatten(&mut def);
    def
}

/// Node ids by one preorder walk, in the model's child-list order.
fn renumber(list: &mut Json, next: &mut usize) {
    for n in list.as_array_mut().into_iter().flatten() {
        n["id"] = json!(format!("n{next}"));
        *next += 1;
        if let Some(arms) = n.get_mut("arms").and_then(Json::as_object_mut) {
            if arms.get("_").is_some_and(|a| a.as_array().is_some_and(Vec::is_empty)) {
                arms.remove("_");
            }
        }
        for key in ["children", "slots", "then", "else", "arms", "body"] {
            match n.get_mut(key) {
                Some(Json::Array(_)) => renumber(&mut n[key], next),
                Some(Json::Object(map)) => {
                    for v in map.values_mut() {
                        renumber(v, next);
                    }
                }
                _ => {}
            }
        }
    }
}

/// `{"and": [{"and": [a, b]}, c]}` → `{"and": [a, b, c]}`, likewise `or`.
fn flatten(v: &mut Json) {
    match v {
        Json::Object(o) => {
            o.values_mut().for_each(flatten);
            for op in ["and", "or"] {
                if o.len() == 1 {
                    if let Some(Json::Array(items)) = o.get_mut(op) {
                        let mut flat = Vec::new();
                        for item in items.drain(..) {
                            match item {
                                Json::Object(inner) if inner.len() == 1 && inner.contains_key(op) => {
                                    flat.extend(inner[op].as_array().cloned().unwrap_or_default());
                                }
                                other => flat.push(other),
                            }
                        }
                        *items = flat;
                    }
                }
            }
        }
        Json::Array(a) => a.iter_mut().for_each(flatten),
        _ => {}
    }
}

fn visit_nodes(list: &mut Json, f: &mut dyn FnMut(&mut Json)) {
    for n in list.as_array_mut().into_iter().flatten() {
        f(n);
        for key in ["children", "slots", "then", "else", "arms", "body"] {
            match n.get_mut(key) {
                Some(Json::Array(_)) => visit_nodes(&mut n[key], f),
                Some(Json::Object(map)) => {
                    for v in map.values_mut() {
                        visit_nodes(v, f);
                    }
                }
                _ => {}
            }
        }
    }
}

/// Write `file` at `v3/<folder>/`, or hold it to what is there.
fn committed(folder: &str, file: &design_codegen::v3::File) {
    let on_disk = root().join(folder).join(&file.path);
    if std::env::var_os("UPDATE_GENERATED").is_some() {
        std::fs::create_dir_all(on_disk.parent().unwrap()).unwrap();
        std::fs::write(&on_disk, &file.text).unwrap();
    }
    assert_eq!(
        std::fs::read_to_string(&on_disk).ok().as_deref(),
        Some(file.text.as_str()),
        "stale {} (rerun with UPDATE_GENERATED=1)",
        on_disk.display()
    );
}

/// What `theme` installs in `mode` is what its file resolves to.
fn installs(theme: &ResolvedTheme, mode: &str, tokens: Vec<TokenEntry>) {
    let values = &theme.mode(mode).unwrap().values;
    let ours: BTreeMap<&str, Json> = tokens
        .iter()
        .map(|e| {
            let value = match &e.value {
                TokenValue::Color(c) => serde_json::json!({ "color": c.0 }),
                TokenValue::Length(Length::Px(px)) => serde_json::json!({ "px": px }),
                TokenValue::Length(Length::Full) => serde_json::json!({ "full": true }),
                TokenValue::Number(n) => serde_json::json!({ "number": n }),
                other => panic!("{other:?}"),
            };
            (e.name, value)
        })
        .collect();
    let number = |v: &Json| v.as_object().and_then(|o| o.values().next()?.as_f64()).map(|n| n as f32);
    for (name, value) in values {
        let same = ours.get(name.as_str()).is_some_and(|o| o == value || (number(o).is_some() && number(o) == number(value)));
        assert!(same, "{} {mode} {name}: {:?}, not {value}", theme.name, ours.get(name.as_str()));
    }
    assert_eq!(ours.len(), values.len());
}

/// The design files of `v3/<folder>`, with the module generated for them.
fn tokens_of(folder: &str) -> (Project, design_codegen::v3::File) {
    let project = Project::load(&root().join(folder));
    for path in project.files.keys() {
        let (text, errors) = format3::report(&project, path, &catalogued());
        assert!(!errors, "{path}: {text}");
    }
    let (files, _) = format3::generate(&project, format3::TOKENS_FILE, &Default::default()).unwrap();
    let [file] = &files[..] else { panic!("{files:?}") };
    let name = file.path.rsplit('/').next().unwrap().to_string();
    (project, design_codegen::v3::File { path: name, text: file.text.clone() })
}

/// T-30.6: every fixture theme's Rust compiles (it is a module of this
/// crate), installs what the file resolves to, and reads back from source as
/// the same theme: its values and formulas in every mode, its default mode
/// and what it extends.
#[test]
fn generated_themes_install_and_read_back_as_their_files() {
    use design_fixture::{v3_app_tokens as app, v3_extended_tokens as extended, v3_starter_tokens as starter};
    let (project, file) = tokens_of("extended");
    committed("extended", &file);
    let mut starters = Library::new();
    starters.add(format3::starter_theme(), format3::starter_tokens());
    let resolved = |lib: &Library, name: &str| {
        let (theme, diags) = resolve(name, lib, format3::manifest());
        assert!(!design_model::has_errors(&diags), "{diags:?}");
        theme.unwrap()
    };
    let own = |name: &str| resolved(&Project::load(&root()).library(), name);
    let (shore, ocean, reef) = (resolved(&project.library(), "shore"), resolved(&project.library(), "ocean"), resolved(&project.library(), "reef"));
    let (brand, default) = (own("brand"), resolved(&starters, "default"));
    for (theme, mode, tokens) in [
        (&shore, "light", extended::shore_light().token_entries()),
        (&shore, "dark", extended::shore_dark().token_entries()),
        (&ocean, "light", extended::ocean_light().token_entries()),
        (&ocean, "dark", extended::ocean_dark().token_entries()),
        (&reef, "light", extended::reef_light().token_entries()),
        (&reef, "dark", extended::reef_dark().token_entries()),
        (&reef, "dim", extended::reef_dim().token_entries()),
        (&brand, "light", app::brand_light().token_entries()),
        (&brand, "dark", app::brand_dark().token_entries()),
        (&default, "light", starter::default_light().token_entries()),
        (&default, "dark", starter::default_dark().token_entries()),
    ] {
        installs(theme, mode, tokens);
    }

    let read = design_source::Reader::new(Path::new(env!("CARGO_MANIFEST_DIR")), format3::manifest().clone()).read();
    assert_eq!(read.problems, Vec::new());
    let mut rust = Library::new();
    for t in &read.catalog.themes {
        rust.add(t.theme.clone(), t.tokens.clone());
    }
    for file in [&shore, &ocean, &reef, &brand, &default] {
        let back = resolved(&rust, &format!("app::{}", file.name));
        assert_eq!(back.modes, file.modes, "{}", file.name);
        assert_eq!((&back.kinds, &back.groups, &back.default_mode), (&file.kinds, &file.groups, &file.default_mode), "{}", file.name);
    }
    let extends = |name: &str| read.catalog.theme(name).unwrap().theme.extends.clone();
    assert_eq!(extends("app::ocean").as_deref(), Some("app::shore"));
    // It has a mode its base lacks, so its values are written out.
    assert_eq!(extends("app::reef"), None);
}

/// G-7: `design_new`'s starter token set, whose `type` group is a Rust
/// keyword, generates a token module (`pub r#type: AppTokensType`), and
/// that module compiles: it is committed at `v3/starter/app_tokens.rs` and
/// built into this crate as `v3_starter_tokens`. The derive names the
/// group's tokens `type-…`, the model's names, not `r#type-…` or `type--…`.
#[test]
fn g7_the_starter_token_set_generates_a_module_that_compiles() {
    let set = format3::starter_tokens();
    let theme = format3::starter_theme();
    let mut lib = Library::new();
    lib.add(theme.clone(), set.clone());
    let (resolved, diags) = resolve(&theme.name, &lib, format3::manifest());
    assert!(!design_model::has_errors(&diags), "{diags:?}");
    let sources = [format3::TOKENS_FILE, "design/themes/default.theme.json"];
    let resolved = resolved.unwrap();
    let files = [design_codegen::v3::ThemeFile { theme: &theme, resolved: &resolved }];
    let file = design_codegen::v3::generate_tokens(&set, &files, format3::manifest(), &Default::default(), &sources)
        .unwrap_or_else(|e| panic!("the starter token set doesn't generate: {e}"));
    assert!(file.text.contains("pub r#type: AppTokensType,"), "{}", file.text);
    committed("starter", &file);

    use design_fixture::v3_starter_tokens::{default_dark, default_light, AppTokens};
    use runtime_vocabulary::glue::TokenTheme;
    let light = default_light();
    assert_eq!(light.r#type.body_size, Length::Px(15.0));
    assert_eq!(light.r#type.body_line, 22.0);
    assert_eq!(default_dark().color.surface.0, "#171A20");
    let names = AppTokens::NAMES;
    assert!(names.contains(&"type-body-size") && names.contains(&"type-body-line"), "{names:?}");
    assert!(!names.iter().any(|n| n.starts_with("r#") || n.contains("--")), "{names:?}");
    // The accessor a sheet reads (`t.r#type.body_size()`) names the same token.
    assert_eq!(AppTokens::tokens().r#type.body_size().name(), Some("type-body-size"));
}

/// G-12: every generated definition is a module of this crate
/// (`v3_design`), so a build of this test is the proof that it compiles.
#[test]
fn generated_definition_modules_compile() {
    let project = Project::load(&root());
    let lib = syn::parse_file(include_str!("../src/lib.rs")).unwrap();
    let modules = lib.items.iter().find_map(|i| match i {
        syn::Item::Mod(m) if m.ident == "v3_design" => m.content.as_ref().map(|(_, items)| items),
        _ => None,
    });
    let gated: BTreeMap<String, bool> = modules
        .expect("`mod v3_design { … }`")
        .iter()
        .filter_map(|i| match i {
            syn::Item::Mod(m) => Some((m.ident.to_string(), m.attrs.iter().any(|a| a.path().is_ident("cfg")))),
            _ => None,
        })
        .collect();
    for (_, def) in project.definitions() {
        assert_eq!(gated.get(&design_model::snake_case(&def.name)), Some(&false), "`{}` is compiled, and always", def.name);
    }
}

/// T-22: a definition's handlers come out in 5.13's forms, each event under
/// the name an author would give it.
#[test]
fn t22_handlers_are_written_as_data() {
    let project = Project::load(&root());
    let files = generate_all(&project);
    let module = |name: &str| &files[&format!("{}/{name}.rs", format3::GENERATED_DIR)].text;
    for line in [
        "#[prop(updates = checked)] change: Event<bool>,",
        "remove: Event<()>,",
        // `open` is a prop and `save` a function: the event keeps its prefix.
        "on_open: Event<()>,",
        "#[prop(required)] on_save: Event<String>,",
        "#[prop(args(id, name))] rename: Event<(String, String)>,",
        // The payload keeps the type of the component it comes from.
        "picked: Event<PickerOptionsItem>,",
        "if remove.is_set() {",
        "if open.and(!remove.is_set()) {",
        "on_click = remove",
        "on_click = change(checked.not())",
        "toggle(on_change = change, value = checked)",
        "toggle(on_change = change(payload), value = checked)",
        "toggle(on_change = remove(), value = checked)",
        "on_change = rename(id, payload)",
        "pressable(on_click = save(id))",
        "pressable(on_click = crate::actions::archive(id, true))",
        "pressable(on_click = navigate(\"settings\"))",
        "pressable(on_click = open_url(url))",
        "pressable(on_click = action::toast::show(\"Saved\"))",
        "on_click = [save(id), on_save(id), remove]",
        "pressable(on_click = [on_open])",
        "on_pick = [picked, log_pick(payload, payload.kind)]",
        "on_move = moved(payload.1, payload.0)",
        "on_pick = on_save(payload.id)",
        "on_move = moved, ",
    ] {
        assert!(module("row").contains(line), "`{line}` in\n{}", module("row"));
    }
    for line in [
        "pick: Event<PickerOptionsItem>,",
        "kind: Event<PickerOptionsItemKind>,",
        "#[prop(updates = size)] resize: Event<PickerSize>,",
        "#[prop(updates = count)] on_count: Event<i32>,",
        // `move` is a keyword.
        "#[prop(args(x, y))] on_move: Event<(f32, f32)>,",
        "draft: Event<PickerOnDraftArg0>,",
        "on_click = on_move(1.0, 2.5)",
        "on_click = on_count(0)",
    ] {
        assert!(module("picker").contains(line), "`{line}` in\n{}", module("picker"));
    }
    assert!(module("panel").contains("pressable(on_click = [])"), "{}", module("panel"));
    let slots = module("row_slots");
    assert!(slots.contains("#[declarative_fn]\npub fn log_pick(_arg0: PickerOptionsItem, _arg1: PickerOptionsItemKind)"), "{slots}");
    assert!(!slots.contains("#[declarative_fn]\npub fn navigate"), "{slots}");
}

/// T-22, for the callback props of older components and the closures those
/// write: the definition is the same, and comes back out as events.
#[test]
fn t22_callback_props_and_closures_round_trip_as_events() {
    let source = r#"
        #[component(declarative)]
        pub fn Old(
            #[prop(default = false)] checked: bool,
            #[prop(default = "")] id: String,
            on_change: Option<Rc<dyn Fn(bool)>>,
            #[prop(required)] on_remove: Rc<dyn Fn()>,
            on_rename: Option<Rc<dyn Fn(String, String)>>,
        ) -> Element {
            ui! {
                view {
                    if let Some(on_change) = on_change { pressable(on_click = move || on_change(checked.not())) }
                    toggle(value = checked, on_change = move |v| on_change(v))
                    text_input(value = id, on_change = move |v: String| on_rename(id, v))
                    pressable(on_click = on_remove)
                    pressable(on_click = move || {})
                }
            }
        }
    "#;
    round_trip(
        source,
        &[
            "change: Event<bool>,",
            "#[prop(required)] remove: Event<()>,",
            "rename: Event<(String, String)>,",
            "if change.is_set() {",
            "on_click = change(checked.not())",
            "on_change = change(payload)",
            "on_change = rename(id, payload)",
            "on_click = remove",
            "on_click = []",
        ],
    );
}

/// T-22: a format-3 file released before `call` says `slot_fn`. It loads,
/// and generates the same module.
#[test]
fn t22_slot_fn_generates_as_call() {
    let text = |form: &str| {
        let def = Definition::load(&format!(
            r#"{{"format":3,"kind":"component","name":"Old","props":[{{"name":"id","type":"text"}}],"body":[
                {{"id":"p","c":"pressable","props":{{"on_click":{{"{form}":"save","args":[{{"prop":"id"}}]}}}}}}]}}"#
        ))
        .unwrap();
        let cg = design_codegen::v3::Project {
            manifest: format3::manifest(),
            tokens: None,
            themes: &[],
            definitions: BTreeMap::from([(def.name.clone(), &def)]),
            options: Default::default(),
        };
        design_codegen::v3::generate_definition(&def, &cg, &["old.component.json"]).unwrap()
    };
    let old = text("slot_fn");
    assert!(old.module.text.contains("on_click = save(id)"), "{}", old.module.text);
    assert_eq!(old, text("call"));
}
