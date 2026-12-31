//! T-2: each way a docs crate can be wrong fails with the file and the line.
//!
//! Every case is the same good crate with one thing changed, written to its own
//! folder, so a case shows only what breaks.

use std::path::{Path, PathBuf};

use docs_build::{read, Block, Docs, Problem};

const DOCS_TOML: &str = r#"title = "Keep"
group = "Data"
kind = "sdk"
sdk = "sdk"
path = "/sdk/keep"

[[page]]
component = "pages::keep::KeepPage"

[[page]]
component = "pages::more::MorePage"
slug = "more"
"#;

const KEEP_PAGE: &str = r##"use docs_kit::*;

/// The first page.
#[component(declarative)]
pub fn KeepPage() -> Element {
    ui! {
        DocPage(title = "Keep", summary = "Keep a value.") {
            Install()
            Section(id = "use", title = "Use it") {
                Prose(md = "Call `keep`. See [more](/sdk/keep/more#deep) and [files](/sdk/files).")
                Example(file = "counter") { Counter() }
            }
            Platforms(web = "localStorage", ios = "NSUserDefaults")
            Section(id = "limits", title = "Limits") {
                Prose(md = r#"
                    Text only.

                    ```toml
                    keep = "2"
                    ```
                "#)
            }
            Api(items = "keep, Store")
        }
    }
}
"##;

const MORE_PAGE: &str = r#"#[component(declarative)]
pub fn MorePage() -> Element {
    ui! {
        DocPage(title = "More", summary = "The rest.") {
            Section(id = "deep", title = "Deep") {
                Figure(alt = "A value moving.") { Moving() }
                Note(kind = "warning") { Prose(md = "Back to [use](/sdk/keep#use).") }
            }
        }
    }
}
"#;

const COUNTER: &str = "#[component]\npub fn Counter() -> Element { ui! { text { \"0\" } } }\n";

const SDK_LIB: &str = r#"
/// Keeps `value`.
pub fn keep(value: &str) -> Result<(), String> { Ok(()) }

/// Where values go.
pub trait Store {
    /// The value at `key`.
    fn get(&self, key: &str) -> Option<String>;
}

fn hidden() {}
"#;

/// A docs crate on disk, gone when it is dropped.
struct Crate(PathBuf);

impl Crate {
    fn new(case: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("docs-build-{}-{case}", std::process::id()));
        let new = Self(dir);
        new.write("docs.toml", DOCS_TOML);
        new.write("src/pages/keep.rs", KEEP_PAGE);
        new.write("src/pages/more.rs", MORE_PAGE);
        new.write("src/examples/counter.rs", COUNTER);
        new.write("sdk/Cargo.toml", "[package]\nname = \"keep\"\nversion = \"2.3.1\"\n");
        new.write("sdk/src/lib.rs", SDK_LIB);
        new
    }

    fn write(&self, file: &str, text: &str) {
        let path = self.0.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn read(&self) -> Result<Docs, Vec<Problem>> {
        read(&self.0)
    }
}

impl Drop for Crate {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Changes `from` to `to` in `file`, and expects one problem there, on the line
/// that holds `at`, with `message` in it.
#[track_caller]
fn breaks(case: &str, file: &str, from: &str, to: &str, at: &str, message: &str) {
    let docs = Crate::new(case);
    let text = std::fs::read_to_string(docs.0.join(file)).unwrap();
    assert!(text.contains(from), "the fixture no longer has {from:?}");
    let text = text.replacen(from, to, 1);
    docs.write(file, &text);
    let line = 1 + text.lines().position(|l| l.contains(at)).expect("the line to blame is in the file");
    let problems = docs.read().expect_err("a broken page was accepted");
    let list: Vec<String> = problems.iter().map(Problem::to_string).collect();
    let found = problems.iter().any(|p| p.file == docs.0.join(file) && p.line == line && p.message.contains(message));
    assert!(found, "expected {file}:{line}: …{message}…\nfound:\n{}", list.join("\n"));
    assert_eq!(problems.len(), 1, "one mistake, several problems:\n{}", list.join("\n"));
}

const KEEP: &str = "src/pages/keep.rs";
const MORE: &str = "src/pages/more.rs";

#[test]
fn a_good_crate_reads_whole() {
    let docs = Crate::new("good").read().unwrap_or_else(|p| panic!("{p:#?}"));
    let [keep, more] = &docs.pages[..] else { panic!("two pages") };
    assert_eq!((keep.route.as_str(), more.route.as_str()), ("/sdk/keep", "/sdk/keep/more"));
    assert_eq!(keep.headings, [("use".into(), "Use it".into()), ("limits".into(), "Limits".into())]);
    assert_eq!(keep.sources.iter().map(|(f, _)| f.as_str()).collect::<Vec<_>>(), ["counter"]);
    assert_eq!(keep.platforms.as_deref(), Some(&["web", "ios"][..]));
    assert_eq!(more.platforms, None);
    assert_eq!(keep.links.iter().map(|l| l.href.as_str()).collect::<Vec<_>>(), ["/sdk/keep/more#deep", "/sdk/files"]);
    assert!(keep.search.contains("Call keep"), "{}", keep.search);
    let sdk = docs.sdk.as_ref().unwrap();
    assert_eq!((sdk.name.as_str(), sdk.version.as_str()), ("keep", "2"));
    let store = keep.api.iter().find(|i| i.name == "Store").unwrap();
    assert_eq!(store.members[0].name, "get");
    assert!(matches!(&more.blocks[0], Block::Section { blocks, .. } if blocks.len() == 2));
}

#[test]
fn a_page_that_is_not_declarative() {
    breaks("plain", MORE, "#[component(declarative)]", "#[component]", "pub fn MorePage", "declarative");
}

#[test]
fn a_page_whose_top_node_is_not_a_doc_page() {
    breaks("top", MORE, "DocPage(title = \"More\", summary = \"The rest.\")", "view", "pub fn MorePage", "top node");
}

#[test]
fn code_in_a_page() {
    let code = "Moving(steps = names.iter().count())";
    breaks("code", MORE, "Moving()", code, code, "Moving.steps");
}

#[test]
fn rust_written_in_prose() {
    breaks("fence", KEEP, "```toml", "```rust", "```rust", "a rust fence in Prose");
}

#[test]
fn a_fence_with_no_language() {
    breaks("bare-fence", KEEP, "```toml", "```", "                    ```", "no language");
}

#[test]
fn an_example_whose_file_is_missing() {
    breaks("missing", KEEP, "file = \"counter\"", "file = \"count\"", "Example(", "no src/examples/count.rs");
}

#[test]
fn an_example_that_shows_another_components_source() {
    breaks("other", KEEP, "{ Counter() }", "{ Clock() }", "Example(", "doesn't define Clock");
}

#[test]
fn two_sections_with_one_id() {
    let extra = "Section(id = \"use\", title = \"Again\") {}\n            Section(id = \"limits\"";
    breaks("twice", KEEP, "Section(id = \"limits\"", extra, "Again", "two sections have the id \"use\"");
}

#[test]
fn a_link_to_a_page_that_is_not_there() {
    breaks("page-link", MORE, "/sdk/keep#use", "/sdk/keep/gone", "gone", "no such page");
}

#[test]
fn a_link_to_a_section_that_is_not_there() {
    breaks("section-link", KEEP, "more#deep", "more#shallow", "shallow", "no section with that id");
}

#[test]
fn a_figure_nobody_can_hear() {
    breaks("alt", MORE, "Figure(alt = \"A value moving.\")", "Figure()", "Figure()", "Figure needs alt");
}

#[test]
fn an_api_name_the_sdk_does_not_have() {
    breaks("api", KEEP, "keep, Store", "keep, Shelf", "Api(", "Shelf");
}

/// `charts` re-exports its specs from `charts-core`.
#[test]
fn an_api_name_from_a_crate_the_sdk_re_exports() {
    let docs = Crate::new("parts");
    docs.write("docs.toml", &DOCS_TOML.replacen("path =", "sdk_parts = [\"core\"]\npath =", 1));
    docs.write("core/Cargo.toml", "[package]\nname = \"keep-core\"\nversion = \"1.0.0\"\n");
    docs.write("core/src/lib.rs", "/// A key.\npub struct Key;\n/// Inner.\npub struct Inner;\n");
    docs.write("src/pages/keep.rs", &KEEP_PAGE.replacen("keep, Store", "keep, Key", 1));
    docs.write("sdk/src/lib.rs", &format!("{SDK_LIB}\npub use keep_core::{{Key}};\n"));
    let read = docs.read().unwrap_or_else(|p| panic!("{p:#?}"));
    assert_eq!(read.pages[0].api[1].doc, "A key.");

    // The SDK itself has to offer it.
    docs.write("src/pages/keep.rs", &KEEP_PAGE.replacen("keep, Store", "keep, Inner", 1));
    assert!(docs.read().unwrap_err()[0].message.contains("Inner"));
}

#[test]
fn an_api_name_that_is_private() {
    breaks("private", KEEP, "keep, Store", "keep, hidden", "Api(", "hidden");
}

#[test]
fn a_first_page_without_its_required_parts() {
    let at = "pub fn KeepPage";
    breaks("no-install", KEEP, "            Install()\n", "", at, "needs Install");
    breaks("no-platforms", KEEP, "Platforms(web = \"localStorage\", ios = \"NSUserDefaults\")", "", at, "needs Platforms");
    breaks("no-api", KEEP, "Api(items = \"keep, Store\")", "", at, "needs Api");
    breaks("no-limits", KEEP, "id = \"limits\"", "id = \"bounds\"", at, "\"limits\"");
    breaks("no-example", KEEP, "Example(file = \"counter\") { Counter() }", "", at, "an Example(…) or a Code(…)");
}

#[test]
fn a_manifest_key_that_means_nothing() {
    breaks("key", "docs.toml", "slug = \"more\"", "slugs = \"more\"", "slugs", "slugs");
}

#[test]
fn a_page_with_no_file() {
    let docs = Crate::new("no-file");
    std::fs::remove_file(docs.0.join(MORE)).unwrap();
    let problems = docs.read().unwrap_err();
    assert!(problems.iter().any(|p| p.file == docs.0.join("docs.toml") && p.message.contains("MorePage")), "{problems:?}");
}

/// An author fixes a page once, not once per mistake.
#[test]
fn every_problem_is_reported_at_once() {
    let docs = Crate::new("many");
    docs.write(KEEP, &KEEP_PAGE.replace("```toml", "```rust").replace("\"counter\"", "\"count\""));
    let problems = docs.read().unwrap_err();
    assert_eq!(problems.len(), 2, "{problems:#?}");
    assert!(problems.iter().all(|p| p.file.starts_with(Path::new(&docs.0))));
}
