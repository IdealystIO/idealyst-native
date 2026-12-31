//! T-30 points 3, 4 and 7 (docs/specs/3868-design-primitives.md §12): a
//! project's own `#[theme]` fns, read from source with no build.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use design_model::v3::{resolve, Definition, Library, PropType, ResolvedTheme, Scope, TokenUses, ToneGroup};
use design_source::{Reader, Snapshot};
use serde_json::{json, Value as Json};

/// An app over a kit, each with its own theme, and stand-ins for the crates
/// that make them ones to read.
struct Project(tempfile::TempDir);

const KIT: &str = r##"
use runtime_core::{derived, theme, Color, Derived, Length, ToneGroup, Tokenized, Tokens};

const NO_GLOW: &str = "transparent";

#[derive(Tokens)]
#[tokens(prefix = "acme", default = acme)]
pub struct AcmeTheme {
    #[tokens(tones)]
    pub intent: ToneGroup<AcmeTone>,
    pub color: AcmeColors,
    pub space: AcmeSpace,
    #[tokens(skip)]
    pub label: String,
}

#[derive(Tokens)]
pub struct AcmeTone {
    pub bg: Tokenized<Color>,
    pub hover: Derived<Color>,
}

#[derive(Tokens)]
pub struct AcmeColors {
    pub ink: Tokenized<Color>,
    pub paper: Tokenized<Color>,
    pub glow: Tokenized<Color>,
    pub edge: Derived<Color>,
}

#[derive(Tokens)]
pub struct AcmeSpace {
    pub md: Tokenized<Length>,
    pub leading: Tokenized<f32>,
}

fn tone(bg: &str) -> AcmeTone {
    AcmeTone { bg: bg.into(), hover: derived!(mix(self.bg, #000000, 20%)) }
}

/// Acme, by day.
#[theme(name = "acme", mode = "light", scheme = "light")]
pub fn acme() -> AcmeTheme {
    AcmeTheme {
        intent: ToneGroup::new().tone("primary", tone("#336699")).tone("danger", tone("#CC0000")),
        color: AcmeColors {
            ink: "#111111".into(),
            paper: "#FFFFFF".into(),
            glow: NO_GLOW.into(),
            edge: derived!(mix(color.ink, color.paper, 50%)),
        },
        space: AcmeSpace { md: 12.0.into(), leading: 1.5.into() },
        label: String::from("Acme"),
    }
}

#[theme(name = "acme", mode = "dark", scheme = "dark")]
pub fn acme_dark() -> AcmeTheme {
    AcmeTheme { color: AcmeColors { ink: "#EEEEEE".into(), paper: "#000000".into(), ..acme().color }, ..acme() }
}
"##;

const APP: &str = r##"
use kit::{acme, acme_dark, AcmeColors, AcmeTheme};
use runtime_core::theme;

#[theme(name = "ocean", mode = "light", scheme = "light")]
pub fn ocean() -> AcmeTheme {
    AcmeTheme { color: AcmeColors { ink: "#002244".into(), ..acme().color }, ..acme() }
}

#[theme(name = "ocean", mode = "dark", scheme = "dark")]
pub fn ocean_dark() -> AcmeTheme {
    AcmeTheme { color: AcmeColors { ink: "#88CCFF".into(), ..acme_dark().color }, ..acme_dark() }
}
"##;

impl Project {
    fn new(kit: &str, app: &str) -> Project {
        let p = Project(tempfile::tempdir().unwrap());
        let package = |name: &str, deps: &str| format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[dependencies]\n{deps}\n");
        let macros = "runtime-macros = { path = \"../macros\" }\n";
        p.write("macros/Cargo.toml", &package("runtime-macros", ""));
        p.write("macros/src/lib.rs", "");
        p.write("kit/Cargo.toml", &package("acme-kit", macros));
        p.write("kit/src/lib.rs", kit);
        p.write("app/Cargo.toml", &(package("my-app", &format!("kit = {{ package = \"acme-kit\", path = \"../kit\" }}\n{macros}")) + "[workspace]\n"));
        p.write("app/src/lib.rs", "mod theme;\n");
        p.write("app/src/theme.rs", app);
        p
    }

    fn write(&self, path: &str, text: &str) {
        let file = self.0.path().join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }

    fn read(&self) -> Arc<Snapshot> {
        Reader::new(&self.app(), design_manifest::generate()).read()
    }

    fn app(&self) -> PathBuf {
        self.0.path().join("app").canonicalize().unwrap()
    }

    /// `(line, message)` of each problem; every one of them in `file`.
    fn problems(&self, file: &Path) -> Vec<(usize, String)> {
        self.read()
            .problems
            .iter()
            .map(|p| {
                assert!(Path::new(&p.file).ends_with(file), "{p:?}");
                (p.line, p.message.clone())
            })
            .collect()
    }
}

fn resolved(s: &Snapshot, name: &str) -> ResolvedTheme {
    let mut lib = Library::new();
    for t in &s.catalog.themes {
        lib.add(t.theme.clone(), t.tokens.clone());
    }
    let (r, found) = resolve(name, &lib, &design_manifest::generate());
    assert!(!design_model::has_errors(&found), "{name}: {found:#?}");
    r.unwrap_or_else(|| panic!("{name}: {:?}", s.problems))
}

fn value<'a>(t: &'a ResolvedTheme, mode: &str, token: &str) -> &'a Json {
    t.mode(mode).unwrap().values.get(token).unwrap_or_else(|| panic!("no {token} in {:?}", t.mode(mode).unwrap().values))
}

#[test]
fn a_dependencys_theme_reads_in_both_modes() {
    let s = Project::new(KIT, APP).read();
    assert_eq!(s.problems, Vec::new());
    let acme = s.catalog.theme("kit::acme").expect("under the project's name for the crate");
    assert_eq!(acme.fns["dark"], "kit::acme_dark");
    // Shared values once, the dark mode's own in it, the formulas in
    // `derive`.
    let json = serde_json::to_value(&acme.theme).unwrap();
    assert_eq!(json["tokens"]["acme-space-md"], json!({"px": 12}));
    assert_eq!(json["modes"]["dark"], json!({"scheme": "dark", "tokens": {"acme-color-ink": {"color": "#EEEEEE"}, "acme-color-paper": {"color": "#000000"}}}));
    assert_eq!(
        json["derive"],
        json!({"acme-color-edge": "mix(acme-color-ink, acme-color-paper, 50%)", "acme-intent.*.hover": "mix(acme-intent.*.bg, black, 20%)"})
    );
    let kinds = |token: &str| resolved(&s, "kit::acme").kinds[token].clone();
    assert_eq!((kinds("acme-space-md"), kinds("acme-space-leading"), kinds("acme-color-edge")), ("length".into(), "number".into(), "color".into()));
}

/// T-30.3: a Rust theme that takes the rest from a dependency's moves the
/// shades made from what it changes, in both modes.
#[test]
fn an_app_theme_moves_a_derived_shade_with_its_base() {
    let s = Project::new(KIT, APP).read();
    assert_eq!(s.problems, Vec::new());
    let ocean = s.catalog.theme("app::ocean").unwrap();
    assert_eq!(ocean.theme.extends.as_deref(), Some("kit::acme"));
    assert!(ocean.theme.derive.is_empty(), "the formula stays the base's: {:?}", ocean.theme.derive);
    let (acme, ocean) = (resolved(&s, "kit::acme"), resolved(&s, "app::ocean"));
    assert_eq!(value(&acme, "light", "acme-color-edge"), &json!({"color": "#888888"}));
    assert_eq!(value(&ocean, "light", "acme-color-edge"), &json!({"color": "#8091A2"}));
    assert_eq!(value(&ocean, "dark", "acme-color-edge"), &json!({"color": "#446680"}));
    assert_eq!(value(&ocean, "dark", "acme-intent-danger-hover"), value(&acme, "dark", "acme-intent-danger-hover"));
}

/// T-30.4: what 9.7 leaves out is reported where it is written, and the
/// theme isn't in the catalog.
#[test]
fn a_value_that_isnt_data_is_refused_at_its_place() {
    let refused = |from: &str, to: &str| {
        assert!(KIT.contains(from), "{from}");
        let kit = KIT.replacen(from, to, 1);
        let line = kit.lines().position(|l| l.contains(to)).unwrap() + 1;
        let p = Project::new(&kit, APP);
        assert!(p.read().catalog.theme("kit::acme").is_none(), "{to}");
        let found = p.problems(Path::new("kit/src/lib.rs"));
        assert!(found.iter().any(|(l, _)| *l == line), "{to}: line {line} in {found:?}");
        found.into_iter().find(|(l, _)| *l == line).unwrap().1
    };
    let mut said = Vec::new();
    for value in ["ink()", "if cfg!(debug_assertions) { \"#111\" } else { \"#222\" }.into()", "INK.into()", "format!(\"#{}\", 111111).into()", "\"#11111Z\".into()"] {
        said.push(refused("ink: \"#111111\".into()", &format!("ink: {value}")));
    }
    said.push(refused("md: 12.0.into()", "md: (4.0 * 3.0).into()"));
    said.push(refused("paper: \"#FFFFFF\".into()", "paper: shade().into()"));
    assert!(said[0].contains("ink"), "{said:?}");
    assert!(said[2].contains("INK"), "{said:?}");
}

/// T-30.4: the reader names the places the compiler does. The file is
/// runtime-vocabulary's compile test, and its snapshot is what the compiler
/// says of it.
#[test]
fn the_reader_refuses_a_value_where_the_compiler_does() {
    let ui = "../../runtime/vocabulary/tests/theme_ui/values";
    let text = |ext: &str| std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("{ui}.{ext}"))).unwrap();
    // `error…: message` and, below it, `--> path:line:column`.
    let compiler: std::collections::BTreeSet<usize> = text("stderr")
        .lines()
        .filter_map(|l| l.trim_start().strip_prefix("--> tests/theme_ui/values.rs:"))
        .map(|at| at.split(':').next().unwrap().parse().unwrap())
        .collect();
    let p = Project::new(&text("rs"), "");
    let reader = p.problems(Path::new("kit/src/lib.rs"));
    assert_eq!(reader.iter().map(|(line, _)| *line).collect::<std::collections::BTreeSet<_>>(), compiler, "{reader:#?}");
    assert_eq!(compiler.len(), 11);
}

/// A struct the derive refuses is reported on it, not as one that is
/// missing.
#[test]
fn a_token_set_the_derive_refuses_is_reported_on_it() {
    let kit = KIT.replacen(", default = acme", "", 1);
    let line = kit.lines().position(|l| l.contains("prefix = ")).unwrap() + 1;
    let p = Project::new(&kit, "");
    let found = p.problems(Path::new("kit/src/lib.rs"));
    assert!(matches!(&found[..], [(l, m)] if *l == line && m.contains("`prefix` applies to a theme")), "{line}: {found:?}");
}

/// A definition that places nothing asks its scope for nothing.
struct Nothing;

impl Scope for Nothing {
    fn token_kind(&self, _: &str) -> Option<String> {
        None
    }
    fn tone_group(&self, _: &str) -> Option<ToneGroup> {
        None
    }
    fn definition(&self, _: &str) -> Option<&Definition> {
        None
    }
    fn native(&self, _: &str) -> Option<Vec<String>> {
        None
    }
    fn function(&self, _: &str) -> Option<Vec<PropType>> {
        None
    }
}

/// T-30.7: a theme with no `#[theme]` on it is a fn like any other. A
/// definition that names its tokens is told they have no value to draw with.
#[test]
fn an_unmarked_theme_isnt_read() {
    const RULE: &str = r##"
use runtime_core::{component, component_styles, ui, Element};

component_styles! {
    pub Rule<AcmeTheme> {
        slot root {
            base(t) { background: t.color.ink() }
        }
    }
}

#[component(declarative)]
pub fn Rule() -> Element {
    ui! { view(style = RuleStyles::root()) }
}
"##;
    let unread = |kit: &str| {
        let s = Project::new(kit, "").read();
        assert_eq!(s.problems, Vec::new());
        let rule = s.catalog.component("kit::Rule").and_then(|c| c.definition.as_ref()).unwrap_or_else(|| panic!("{:?}", s.catalog.components));
        let tokens = s.catalog.krate("kit").unwrap().tokens.pick(&TokenUses::of(rule, &design_manifest::generate(), &Nothing));
        (s.catalog.themes.len(), tokens.lacking(None).unread)
    };
    let marked = format!("{KIT}{RULE}");
    assert_eq!(unread(&marked), (1, Vec::new()));
    let unmarked = marked.lines().filter(|l| !l.starts_with("#[theme(")).collect::<Vec<_>>().join("\n");
    assert_eq!(unread(&unmarked), (0, vec!["acme-color-ink".to_string()]));
}
