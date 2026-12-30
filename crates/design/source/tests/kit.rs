//! T-29 point 1: every declarative component of the kit reads from source to
//! the definition its compiled catalog gives, and passes the check.

use std::collections::BTreeMap;
use std::path::Path;

use design_model::v3::{self, Definition, ResolvedTheme, Scope, TokenUses, ToneGroup};
use design_model::vocab::SourceCatalog;
use design_source::Reader;
use mcp_catalog::ResolvedCatalog;

/// The stock preview's crate depends on the kit, under its own names.
fn read() -> SourceCatalog {
    let s = Reader::new(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../preview").canonicalize().unwrap(), design_manifest::generate()).read();
    assert_eq!(s.problems, Vec::new());
    s.catalog.clone()
}

struct Library<'a> {
    catalog: &'a SourceCatalog,
    theme: ResolvedTheme,
}

impl Scope for Library<'_> {
    fn token_kind(&self, name: &str) -> Option<String> {
        self.theme.token_kind(name)
    }
    fn tone_group(&self, group: &str) -> Option<ToneGroup> {
        self.theme.tone_group(group)
    }
    fn definition(&self, path: &str) -> Option<&Definition> {
        self.catalog.component(path)?.definition.as_ref()
    }
    fn native(&self, path: &str) -> Option<Vec<String>> {
        self.catalog.component(path).map(|c| c.prop_names())
    }
    fn function(&self, path: &str) -> Option<Vec<v3::PropType>> {
        self.catalog.functions.iter().find(|f| f.path == path).map(|f| f.args.iter().map(|(_, t)| t.clone()).collect())
    }
}

#[test]
fn every_kit_declarative_component_reads_as_its_compiled_catalog_has_it() {
    use {idea_ui as _, idea_ui_layout as _};
    let source = read();
    let compiled = ResolvedCatalog::build();
    let mut seen = 0;
    for entry in compiled.entries() {
        let krate = mcp_catalog::origin_crate(entry.module_path);
        if !["idea_ui", "idea_ui_layout"].contains(&krate) {
            continue;
        }
        let Some(want) = compiled.declarative_definition_with_defaults(entry) else { continue };
        seen += 1;
        let full = format!("{}::{}", entry.module_path, entry.name);
        let found = source.component(&format!("{krate}::{}", entry.name)).unwrap_or_else(|| panic!("{full} isn't read"));
        let mut want = Definition::load(&want.to_string()).unwrap();
        // The catalog's names are module paths.
        for n in &mut want.body {
            n.visit_mut(&mut |n| {
                if let Some(c) = n.c.as_mut().filter(|c| c.contains("::")) {
                    *c = format!("{}::{}", c.split("::").next().unwrap(), c.rsplit("::").next().unwrap());
                }
            });
        }
        // As JSON: the compiled crate wrote its sheets in name order, a
        // source read keeps the file's.
        let json = |d: &Definition| serde_json::to_value(d).unwrap();
        let got = found.definition.as_ref().unwrap_or_else(|| panic!("{full}: {:?}", found.errors));
        assert_eq!(json(got), json(&want), "{full}");
        assert!(!found.private || krate == "idea_ui_layout", "{full} is the kit's to use");
    }
    assert!(seen >= 14, "only {seen} declarative components in the compiled kit");
    let read = source.components.iter().filter(|c| c.krate.starts_with("idea_ui") && c.definition.is_some()).count();
    assert_eq!(read, seen, "the reader finds no others");
}

#[test]
fn every_kit_definition_passes_the_check_with_its_librarys_tokens() {
    let catalog = read();
    let manifest = design_manifest::generate();
    let mut unread: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for c in catalog.components.iter().filter(|c| c.definition.is_some()) {
        let def = c.definition.as_ref().unwrap();
        let bare = Library { catalog: &catalog, theme: ResolvedTheme::bare() };
        let uses = TokenUses::of(def, &manifest, &bare);
        let tokens = catalog.krate(&c.krate).unwrap().tokens.pick(&uses);
        for name in tokens.lacking(None).unread {
            unread.entry(name).or_default().push(c.path.clone());
        }
        let scope = Library { catalog: &catalog, theme: ResolvedTheme::bare().with_library(&tokens) };
        let errors: Vec<_> = v3::check_rust(def, &manifest, &scope).into_iter().filter(|d| d.severity == design_model::Severity::Error).collect();
        assert!(errors.is_empty(), "{}: {errors:#?}", c.path);
    }
    // idea-ui-layout's own theme ships no design data (WP-X8c reads it).
    unread.retain(|token, _| !token.starts_with("layout-"));
    assert!(unread.is_empty(), "{unread:?}");
}

/// A design may leave out what Rust may: a prop with no `default` of its own
/// that isn't `#[prop(required)]` starts from its type's `Default`.
#[test]
fn a_kit_prop_left_out_has_its_types_default() {
    use design_model::v3::Literal;
    let catalog = read();
    let default = |path: &str, prop: &str| {
        let def = catalog.component(path).unwrap().definition.as_ref().unwrap();
        def.prop(prop).unwrap_or_else(|| panic!("{path} has no {prop}")).default.clone()
    };
    let choice = |key: &str| Some(Literal::Choice(key.into()));
    assert_eq!(default("idea_ui::Divider", "axis"), choice("horizontal"), "a sheet axis");
    assert_eq!(default("idea_ui::Spinner", "size"), choice("small"));
    assert_eq!(default("idea_ui::Link", "target"), choice("auto"), "a framework enum");
    assert_eq!(default("idea_ui::Link", "label"), Some(Literal::Text(String::new())));
    // What the catalog gives a `ToneRef` prop.
    assert_eq!(idea_ui::ToneRef::default().key(), "primary");
}

/// What `design_generate` writes for a placed component.
#[test]
fn a_kit_component_has_its_import_and_its_choice_types() {
    let catalog = read();
    let divider = catalog.component("idea_ui::Divider").unwrap();
    assert_eq!(divider.import, "idea_ui::Divider");
    assert_eq!(divider.choices["axis"], "idea_ui::DividerAxis");
    assert!(divider.reactive.contains("axis"), "{:?}", divider.reactive);
    let link = catalog.component("idea_ui::Link").unwrap();
    assert_eq!(link.choices["target"], "runtime_core::LinkTarget");
    assert!(link.reactive.contains("url") && !link.reactive.contains("target"), "{:?}", link.reactive);
    let button = catalog.component("idea_ui::Button").unwrap();
    assert!(!button.declarative && !button.private);
    assert_eq!(button.choices["variant"], "idea_ui::ButtonVariant");
    assert!(button.prop_names().contains(&"on_click".to_string()));
}
