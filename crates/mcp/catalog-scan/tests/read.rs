//! Reading crates again and again (`catalog_scan::read`): what a save
//! costs, what a broken file keeps, and what another crate can name.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use catalog_scan::read::{link, read, CrateRead};
use catalog_scan::{Cfg, ScanCrate};

/// Source files in memory. (`mod name;` looks for `name.rs` on disk to tell
/// it from `name/mod.rs`, so every file here is a `#[path]` or a `mod.rs`.)
struct Files(RefCell<HashMap<PathBuf, String>>);

impl Files {
    fn new(files: &[(&str, &str)]) -> Files {
        Files(RefCell::new(files.iter().map(|(p, t)| (Path::new("/k/src").join(p), t.to_string())).collect()))
    }

    fn write(&self, path: &str, text: &str) {
        self.0.borrow_mut().insert(Path::new("/k/src").join(path), text.to_string());
    }

    fn read(&self, krate: &ScanCrate, previous: Option<&CrateRead>) -> CrateRead {
        read(krate, &[], previous, &|p| self.0.borrow().get(p).cloned().ok_or_else(|| std::io::Error::other("no such file")))
    }
}

fn krate(name: &str) -> ScanCrate {
    ScanCrate { name: name.into(), root: "/k/src/lib.rs".into(), cfg: Cfg::default(), renames: Vec::new() }
}

const DOT: &str = "#[component(declarative)]\npub fn Dot() -> Element { ui! { view() } }\n";

fn names(krate: &ScanCrate, read: &CrateRead) -> Vec<String> {
    let mut v: Vec<String> = link(&[(krate, read)]).parts.declarative.iter().map(|d| format!("{}::{}", d.module_path, d.name)).collect();
    v.sort();
    v
}

#[test]
fn a_second_read_expands_only_what_changed() {
    let k = krate("kit");
    let files = Files::new(&[("lib.rs", "pub mod dot;\npub mod other;\n"), ("dot/mod.rs", DOT), ("other/mod.rs", "fn plain() {}\n")]);
    let first = files.read(&k, None);
    assert_eq!(first.expanded, 3);
    assert_eq!(names(&k, &first), ["kit::dot::Dot"]);

    let second = files.read(&k, Some(&first));
    assert_eq!(second.expanded, 0, "nothing changed");
    assert_eq!(names(&k, &second), ["kit::dot::Dot"]);

    files.write("other/mod.rs", &DOT.replace("Dot", "Ring"));
    let third = files.read(&k, Some(&second));
    assert_eq!(third.expanded, 1, "one file changed");
    assert_eq!(names(&k, &third), ["kit::dot::Dot", "kit::other::Ring"]);
}

/// Mid-edit, a file and its child modules keep what they last gave, and the
/// problem says where; the next good save replaces both.
#[test]
fn a_broken_file_keeps_its_last_components_and_says_where() {
    let k = krate("kit");
    let files = Files::new(&[("lib.rs", "pub mod dot;\n"), ("dot/mod.rs", &format!("{DOT}pub mod inner;\n")), ("dot/inner/mod.rs", &DOT.replace("Dot", "Inner"))]);
    let good = files.read(&k, None);
    let all = ["kit::dot::Dot", "kit::dot::inner::Inner"];
    assert_eq!(names(&k, &good), all);

    // It doesn't even tokenize.
    files.write("dot/mod.rs", "fn fine() {}\n\n#[component(declarative)]\npub fn Dot( { \n");
    let broken = files.read(&k, Some(&good));
    assert_eq!(names(&k, &broken), all);
    let problems: Vec<_> = broken.problems().collect();
    assert_eq!(problems.len(), 1);
    assert!(problems[0].file.ends_with("dot/mod.rs") && problems[0].line == 4, "{problems:?}");

    // It tokenizes, and the macro refuses the component.
    files.write("dot/mod.rs", "\n\n#[component(declarative)]\npub fn Dot(#[prop(nonsense)] a: u8) -> Element { ui! { view() } }\n");
    let refused = files.read(&k, Some(&broken));
    assert!(names(&k, &refused).contains(&"kit::dot::Dot".to_string()));
    let problems: Vec<_> = refused.problems().collect();
    assert_eq!((problems.len(), problems[0].line), (1, 4), "{problems:?}");

    // Still broken on the next look, with nothing expanded for it.
    let again = files.read(&k, Some(&refused));
    assert_eq!((again.expanded, again.problems().count()), (0, 1));

    files.write("dot/mod.rs", &DOT.replace("Dot", "Dash"));
    let fixed = files.read(&k, Some(&again));
    assert_eq!(names(&k, &fixed), ["kit::dot::Dash"]);
    assert_eq!(fixed.problems().count(), 0);
}

/// #4317: a token theme or a hand registration made the scan refuse
/// idea-ui-layout and idea-ui whole, their declarative components with it.
#[test]
fn regression_4317_an_unreadable_item_costs_only_itself() {
    let k = krate("kit");
    let theme = "#[derive(Tokens)]\n#[tokens(default = T::standard, prefix = \"layout\")]\npub struct T { a: Length }\n";
    let files = Files::new(&[("lib.rs", &format!("{theme}inventory::submit! {{ mcp_catalog::GuideEntry {{ slug: x() }} }}\n{DOT}"))]);
    let read = files.read(&k, None);
    assert_eq!(names(&k, &read), ["kit::Dot"]);
    assert_eq!(read.skipped().count(), 1, "the hand registration");
    assert_eq!(read.problems().count(), 0, "neither is a mistake in the source");
    // The theme's row carries its vocabulary and prefix.
    let parts = link(&[(&k, &read)]).parts;
    let row = parts.style_tokens[0];
    assert_eq!((row.vocabulary, row.name, row.path), ("T", "layout-t", "t"));
}

/// A component whose text didn't change is read again when the macro that
/// writes it did.
#[test]
fn a_changed_macro_rereads_the_files_that_call_macros() {
    let k = krate("kit");
    let lib = |name: &str| {
        format!("macro_rules! make {{ () => {{ #[component(declarative)] pub fn {name}() -> Element {{ ui! {{ view() }} }} }} }}\nmod uses;\nmod plain;\n")
    };
    let files = Files::new(&[("lib.rs", &lib("One")), ("uses/mod.rs", "make!();\n"), ("plain/mod.rs", DOT)]);
    let first = files.read(&k, None);
    assert_eq!(names(&k, &first), ["kit::plain::Dot", "kit::uses::One"]);
    files.write("lib.rs", &lib("Two"));
    let second = files.read(&k, Some(&first));
    assert_eq!(names(&k, &second), ["kit::plain::Dot", "kit::uses::Two"]);
    assert_eq!(second.expanded, 2, "lib.rs and the caller, not plain");
}

#[test]
fn a_public_path_follows_re_exports_and_a_private_one_is_said_to_be() {
    let k = krate("kit");
    let files = Files::new(&[
        ("lib.rs", "mod parts;\npub mod open;\npub use parts::{card, chip::Chip as Tag};\npub use parts::all::*;\n"),
        ("parts/mod.rs", "pub mod card;\npub mod chip;\npub mod all;\nmod hidden;\n"),
        ("parts/card/mod.rs", &DOT.replace("Dot", "Card")),
        ("parts/chip/mod.rs", &DOT.replace("Dot", "Chip")),
        ("parts/all/mod.rs", &DOT.replace("Dot", "Glob")),
        ("parts/hidden/mod.rs", &DOT.replace("Dot", "Hidden")),
        ("open/mod.rs", &format!("{DOT}{}", DOT.replace("pub fn Dot", "pub(crate) fn Near"))),
    ]);
    let read = files.read(&k, None);
    let linked = link(&[(&k, &read)]);
    let public = |path: &str| linked.public("kit", path);
    assert_eq!(public("kit::parts::card::Card"), Some("kit::card::Card"));
    assert_eq!(public("kit::parts::chip::Chip"), Some("kit::Tag"));
    assert_eq!(public("kit::parts::all::Glob"), Some("kit::Glob"));
    assert_eq!(public("kit::open::Dot"), Some("kit::open::Dot"));
    for private in ["kit::parts::hidden::Hidden", "kit::open::Near"] {
        assert!(linked.is_private("kit", private), "{private}");
    }
}
