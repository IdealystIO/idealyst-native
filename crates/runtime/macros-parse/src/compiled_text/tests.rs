//! T-32 (docs/specs/3868-design-primitives.md §12.4): one case per row of
//! §8.7's table.

use super::*;

/// What the real expansions declare, by name alone: `component_styles!` its
/// styles type and one axis, `stylesheet!` its builder and constructor.
fn declares(kind: &str, tokens: TokenStream) -> Option<Vec<String>> {
    let name = sheet_name(&tokens);
    match kind {
        "component_styles" => name.map(|n| vec![format!("{n}Styles"), format!("{n}Tone")]),
        "stylesheet" => name.map(|n| vec![format!("{}_style", n.to_lowercase()), n]),
        _ => Some(Vec::new()),
    }
}

fn text_of(files: &[(&str, &str)], manifests: &[(&str, &str)]) -> CompiledText {
    let read: Vec<(&str, SourceFile)> = files.iter().map(|(n, t)| (*n, SourceFile::read(t, &declares).expect(n))).collect();
    compiled_text(read.iter().map(|(n, f)| (*n, f)), manifests.iter().copied())
}

const LIB: &str = "pub mod badge;\npub mod chart;\npub use badge::{Badge, BadgeSize};\npub fn app() -> Element { ui! { chart::SalesChart() } }\n";
const BADGE: &str = r##"
use idealyst::*;
component_styles! { pub Badge<Theme> { slot root { base(t) { padding: t.spacing.sm() } } } }
#[derive(Clone, PropControl)]
pub enum BadgeSize { Sm, Lg }
#[theme]
pub fn acme() -> Acme { Acme { primary: "#112233" } }
/// A badge.
#[component(declarative)]
pub fn Badge(label: String, size: BadgeSize) -> Element { ui! { view(style = BadgeStyles::root()) { text { label } } } }
"##;
const CHART: &str = r#"
use crate::badge::Badge;
/// The chart.
#[component]
pub fn SalesChart() -> Element { helper(); ui! { Badge(label = "new") } }
// Not a component.
fn helper() {}
"#;
const PLAIN: &str = "pub struct Money { pub cents: i64 }\n";

fn base() -> Vec<(&'static str, &'static str)> {
    vec![("app/lib.rs", LIB), ("app/badge.rs", BADGE), ("app/chart.rs", CHART), ("money/lib.rs", PLAIN)]
}

/// The project with `from` in `file` replaced by `to`.
fn edited(file: &str, from: &str, to: &str) -> CompiledText {
    let files: Vec<(&str, String)> = base()
        .into_iter()
        .map(|(name, text)| {
            assert!(name != file || text.contains(from), "{from} is in {file}");
            (name, if name == file { text.replace(from, to) } else { text.to_string() })
        })
        .collect();
    let files: Vec<(&str, &str)> = files.iter().map(|(n, t)| (*n, t.as_str())).collect();
    text_of(&files, MANIFESTS)
}

const MANIFESTS: &[(&str, &str)] = &[("app/Cargo.toml", "[package]\nname = \"app\"\n"), ("Cargo.lock", "version = 4\n")];

fn before() -> CompiledText {
    text_of(&base(), MANIFESTS)
}

#[test]
fn a_wrapper_edit_keeps_the_digest() {
    let before = before();
    for (what, from, to) in [
        ("body", "text { label }", "text { label } text { \"!\" }"),
        ("props", "label: String,", "label: String, count: f64,"),
        ("sheet", "t.spacing.sm()", "t.spacing.lg()"),
        ("theme value", "#112233", "#445566"),
        ("a choice nothing compiled names", "Sm, Lg", "Sm, Md, Lg"),
    ] {
        let after = edited("app/badge.rs", from, to);
        assert_eq!(after.digest, before.digest, "{what}");
        assert_ne!(after.data, before.data, "{what}: the item's own hash says it changed");
    }
}

#[test]
fn a_new_declarative_file_with_its_mod_line_keeps_the_digest() {
    let mut files = base();
    let lib = LIB.replace("pub mod badge;", "pub mod badge;\n/// New.\npub mod panel;");
    files[0].1 = &lib;
    files.push(("app/panel.rs", "//! A panel.\n#![allow(non_snake_case)]\nuse idealyst::*;\nuse crate::badge::Badge as B;\n#[component(declarative)]\npub fn Panel() -> Element { ui! { B(label = \"x\") } }\n"));
    let after = text_of(&files, MANIFESTS);
    assert_eq!(after.digest, before().digest);
    assert!(after.data.contains_key("Panel"));
}

#[test]
fn comments_docs_and_formatting_keep_everything() {
    let before = before();
    for (from, to) in [("/// The chart.", "/// Another doc.\n#[doc(alias = \"x\")]"), ("// Not a component.", ""), ("fn helper() {}", "fn helper()\n{\n}\n")] {
        assert_eq!(edited("app/chart.rs", from, to), before, "{from}");
    }
    assert_eq!(edited("app/badge.rs", "/// A badge.", "/// The badge."), before);
}

#[test]
fn hand_written_rust_moves_the_digest() {
    let before = before();
    for (what, file, from, to) in [
        ("a component's body", "app/chart.rs", "label = \"new\"", "label = \"old\""),
        ("a function", "app/chart.rs", "fn helper() {}", "fn helper() { log() }"),
        ("a path crate's file", "money/lib.rs", "i64", "i128"),
        ("an attribute", "app/chart.rs", "fn helper", "#[inline] fn helper"),
    ] {
        assert_ne!(edited(file, from, to).digest, before.digest, "{what}");
    }
}

#[test]
fn a_manifest_or_the_lockfile_moves_the_digest() {
    let changed = |i: usize, text| {
        let mut manifests = MANIFESTS.to_vec();
        manifests[i].1 = text;
        text_of(&base(), &manifests).digest
    };
    assert_ne!(changed(0, "[package]\nname = \"app\"\nversion = \"2.0.0\"\n"), before().digest);
    assert_ne!(changed(1, "version = 5\n"), before().digest);
}

/// Rule 2: an item of a wrapper's file is compiled as soon as something that
/// is compiled says its name, or a name its expansion declares.
#[test]
fn a_type_or_sheet_both_sides_name_moves_the_digest() {
    for (named, from, to) in [("BadgeSize::Lg", "Sm, Lg", "Sm, Md, Lg"), ("BadgeStyles::root()", "t.spacing.sm()", "t.spacing.lg()")] {
        let chart = CHART.replace("fn helper() {}", &format!("fn helper() {{ let _ = {named}; }}"));
        let badge = BADGE.replace(from, to);
        let mut files = base();
        files[2].1 = &chart;
        let before = text_of(&files, MANIFESTS);
        files[1].1 = &badge;
        assert_ne!(text_of(&files, MANIFESTS).digest, before.digest, "{named}");
    }
}

#[test]
fn a_name_used_only_inside_a_macro_is_a_mention() {
    let chart = CHART.replace("label = \"new\"", "label = \"new\", size = BadgeSize::Lg");
    let mut files = base();
    files[2].1 = &chart;
    let before = text_of(&files, MANIFESTS);
    assert!(before.mentions.contains("BadgeSize"));
    let badge = BADGE.replace("Sm, Lg", "Sm, Md, Lg");
    files[1].1 = &badge;
    assert_ne!(text_of(&files, MANIFESTS).digest, before.digest);
}

/// `use badge::BadgeSize as Size` hides the name from an identifier match.
#[test]
fn a_renamed_import_is_followed() {
    let chart = CHART.replace("use crate::badge::Badge;", "use crate::badge::{Badge, BadgeSize as Size};").replace("fn helper() {}", "fn helper() { let _ = Size::Lg; }");
    let mut files = base();
    files[2].1 = &chart;
    let before = text_of(&files, MANIFESTS);
    let badge = BADGE.replace("Sm, Lg", "Sm, Md, Lg");
    files[1].1 = &badge;
    assert_ne!(text_of(&files, MANIFESTS).digest, before.digest);
}

/// The re-export in `lib.rs` is no use of the name: with it counted, every
/// sheet and choice a crate exports would compile on each edit.
#[test]
fn re_exporting_a_name_does_not_compile_it() {
    let before = before();
    assert!(!before.mentions.contains("BadgeSize"));
    assert!(before.data.contains_key("BadgeSize"));
}

#[test]
fn what_a_hand_written_component_places_is_named() {
    let before = before();
    assert!(before.mentions.contains("Badge"));
    let holders = |t: &CompiledText| t.placed_by.get("Badge").into_iter().flatten().cloned().collect::<Vec<_>>();
    assert_eq!(holders(&before), ["SalesChart"], "`app`, which places the chart, is no component");
    // Through a function it calls, too.
    let through = edited("app/chart.rs", "helper(); ui! { Badge(label = \"new\") } }", "helper() }\nfn draw() -> Element { ui! { Badge(label = \"new\") } }");
    assert_eq!(holders(&through), [""; 0]);
    let through = edited("app/chart.rs", "helper(); ui! { Badge(label = \"new\") } }", "draw() }\nfn draw() -> Element { ui! { Badge(label = \"new\") } }");
    assert_eq!(holders(&through), ["SalesChart"]);
    // The component's hash covers the sheet and the choice it uses.
    let after = edited("app/badge.rs", "t.spacing.sm()", "t.spacing.lg()");
    assert_ne!(after.data["Badge"], before.data["Badge"]);
    assert_eq!(after.data["BadgeSize"], before.data["BadgeSize"]);
}

#[test]
fn a_file_that_does_not_parse_reads_as_none_and_its_last_text_keeps_the_digest() {
    let broken = CHART.replace("fn helper() {}", "fn helper() {");
    assert!(SourceFile::read(&broken, &declares).is_none());
    let read: Vec<(&str, SourceFile)> = base().into_iter().map(|(n, t)| (n, SourceFile::read(t, &declares).unwrap())).collect();
    let next: Vec<(&str, SourceFile)> =
        read.iter().map(|(n, last)| (*n, if *n == "app/chart.rs" { SourceFile::read(&broken, &declares).unwrap_or_else(|| last.clone()) } else { last.clone() })).collect();
    assert_eq!(compiled_text(next.iter().map(|(n, f)| (*n, f)), MANIFESTS.iter().copied()), before());
}

#[test]
fn a_mod_line_with_an_attribute_counts_and_every_one_is_followed() {
    let plain = SourceFile::read("mod a;\nmod outer { #[path = \"other.rs\"] mod b; }\n#[cfg(target_arch = \"wasm32\")] mod web;\n#[cfg(test)] mod tests;\n", &declares).unwrap();
    let mods: Vec<(&str, usize, Option<&str>)> = plain.mods.iter().map(|m| (m.name.as_str(), m.inside.len(), m.path.as_deref())).collect();
    assert_eq!(mods, [("a", 0, None), ("b", 1, Some("other.rs")), ("web", 0, None)]);
    let chosen = SourceFile::read("#[cfg_attr(target_arch = \"wasm32\", path = \"web.rs\")] mod imp;\ncfg_if! { if #[cfg(unix)] { mod unix; } }", &declares).unwrap();
    let mods: Vec<(&str, Vec<String>)> = chosen.mods.iter().map(|m| (m.name.as_str(), m.cfg_paths.clone())).collect();
    assert_eq!(mods, [("imp", vec!["web.rs".to_string()]), ("unix", vec![])]);
    let digest = |text: &str| text_of(&[("lib.rs", text)], &[]).digest;
    assert_eq!(digest("mod a;"), digest(""));
    assert_ne!(digest("#[cfg(unix)] mod a;"), digest(""));
}

/// A wrapper's own tests name its types; a build has neither.
#[test]
fn a_wrappers_tests_are_not_compiled_text() {
    let tested = format!("{BADGE}\n#[cfg(test)]\nmod tests {{ use super::*; #[test] fn t() {{ let _ = BadgeSize::Lg; }} }}\n");
    let mut files = base();
    files[1].1 = &tested;
    assert_eq!(text_of(&files, MANIFESTS), before());
}

#[test]
fn a_theme_in_an_impl_is_data_and_the_rest_of_the_block_is_not() {
    let text = |theme: &str, other: &str| format!("pub struct Brand;\nimpl Brand {{ #[theme] pub fn light() -> Acme {{ Acme {{ primary: \"{theme}\" }} }} pub fn name() -> &'static str {{ \"{other}\" }} }}\n");
    let of = |theme, other| text_of(&[("lib.rs", &text(theme, other))], &[]);
    assert_eq!(of("#111111", "a").digest, of("#222222", "a").digest);
    assert_ne!(of("#111111", "a").data["Brand::light"], of("#222222", "a").data["Brand::light"]);
    assert_ne!(of("#111111", "a").digest, of("#111111", "b").digest);
}

#[test]
fn an_expansion_that_fails_leaves_the_sheet_compiled() {
    assert_eq!(declared_names("pub struct A; pub mod b {} const _: () = (); macro_rules! c { () => {} }".parse().unwrap()), Some(vec!["A".into(), "b".into(), "c".into()]));
    assert_eq!(declared_names("::core::compile_error! { \"no\" }".parse().unwrap()), None);
    let read = SourceFile::read("component_styles! { pub Badge { } }", &|_, _| None).unwrap();
    let text = compiled_text([("lib.rs", &read)], []);
    assert!(text.data.is_empty() && text.mentions.contains("Badge"));
}
