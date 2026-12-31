//! T-1 and T-3: a page is written as its guide, and a guide that no longer
//! matches its pages is found.

use std::path::{Path, PathBuf};

use docs_build::export::{guides, stale, GUIDES};

const DOCS_TOML: &str = r#"title = "Keep"
group = "Data"
kind = "sdk"
sdk = ".."
path = "/sdk/keep"

[[page]]
component = "pages::keep::KeepPage"
guide = "keep"
guide_title = "Keep a value"
guide_order = 40
tags = ["save", "sdk"]

[[page]]
component = "pages::more::MorePage"
slug = "more"
guide = "keep"

[[page]]
component = "pages::apart::ApartPage"
slug = "apart"
guide = "keep-apart"

[[page]]
component = "pages::site_only::SiteOnlyPage"
slug = "site-only"
"#;

/// Every kit component a page can hold.
const KEEP_PAGE: &str = r##"/// The first page.
#[component(declarative)]
pub fn KeepPage() -> Element {
    ui! {
        DocPage(title = "Keep", summary = "Keep a value.") {
            Prose(md = r#"
                Links to [the same guide](/sdk/keep/more#deep), [another guide](/sdk/keep/apart),
                [a page of the site](/sdk/keep/site-only) and [the web](https://example.com).
            "#)
            Install(register = "keep::register(registry);")
            Section(id = "use", title = "Use it") {
                Example(file = "counter") { Counter() }
                Prose(md = r#"
                    - One.
                      Still one.

                    ```toml
                    keep = "2"
                    ```
                "#)
                Code(file = "plain")
            }
            Banner()
            Figure(alt = "A value moving from one box to the next.") { Moving() }
            Platforms(web = "localStorage", ios = "NSUserDefaults | a file")
            Section(id = "limits", title = "Limits") {
                Note(kind = "warning") {
                    Prose(md = "Text only.")
                    Prose(md = "Plain text.")
                }
                Note() { Prose(md = "It is small.") }
            }
            Section(id = "api", title = "API") { Api(items = "keep, Store") }
        }
    }
}
"##;

const COUNTER: &str = "#[component]\npub fn Counter() -> Element {\n    ui! { text { \"0\" } }\n}\n";

const SDK_LIB: &str = r#"
/// Keeps `value`.
pub fn keep(value: &str) -> Result<(), String> { Ok(()) }

/// Where values go.
pub trait Store {
    /// The value at `key`,
    /// if there is one.
    fn get(&self, key: &str) -> Option<String>;
    fn clear(&self);
}
"#;

fn page(name: &str, title: &str, id: &str) -> String {
    format!(
        "#[component(declarative)]\npub fn {name}() -> Element {{\n    ui! {{\n        DocPage(title = \"{title}\", summary = \"A page.\") {{\n            Section(id = \"{id}\", title = \"Deep\") {{ Prose(md = \"Text.\") }}\n        }}\n    }}\n}}\n"
    )
}

/// A repository with one docs crate, gone when it is dropped.
struct Repo(PathBuf);

impl Repo {
    fn new(case: &str) -> Self {
        let repo = Self(std::env::temp_dir().join(format!("docs-export-{}-{case}", std::process::id())));
        repo.write("crates/keep/Cargo.toml", "[package]\nname = \"keep\"\nversion = \"2.3.1\"\n");
        repo.write("crates/keep/src/lib.rs", SDK_LIB);
        repo.write("crates/keep/docs/docs.toml", DOCS_TOML);
        repo.write("crates/keep/docs/src/pages/keep.rs", KEEP_PAGE);
        repo.write("crates/keep/docs/src/pages/more.rs", &page("MorePage", "More", "deep"));
        repo.write("crates/keep/docs/src/pages/apart.rs", &page("ApartPage", "Apart", "deep"));
        repo.write("crates/keep/docs/src/pages/site_only.rs", &page("SiteOnlyPage", "Site only", "deep"));
        repo.write("crates/keep/docs/src/examples/counter.rs", COUNTER);
        repo.write("crates/keep/docs/src/examples/plain.rs", "/// A fence in it: ```rust\nfn plain() {}\n");
        repo
    }

    fn write(&self, file: &str, text: &str) {
        let path = self.0.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    /// What `export` does.
    fn export(&self) {
        for guide in guides(&self.0).unwrap_or_else(|p| panic!("{p:#?}")) {
            self.write(&format!("{GUIDES}/{}.md", guide.name), &guide.text);
        }
    }

    /// The guides `export --check` names.
    fn stale(&self) -> Vec<String> {
        let guides = guides(&self.0).unwrap_or_else(|p| panic!("{p:#?}"));
        stale(&self.0, &guides).iter().map(|g| g.name.clone()).collect()
    }
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_page_with_every_component_is_written_as_markdown() {
    let repo = Repo::new("every");
    let guides = guides(&repo.0).unwrap_or_else(|p| panic!("{p:#?}"));
    assert_eq!(guides.iter().map(|g| g.name.as_str()).collect::<Vec<_>>(), ["keep", "keep-apart"]);
    let expected = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/every_component.md");
    if std::env::var_os("BLESS").is_some() {
        std::fs::write(&expected, &guides[0].text).unwrap();
    }
    assert_eq!(guides[0].text, std::fs::read_to_string(expected).unwrap());
}

#[test]
fn the_check_finds_the_guide_whose_page_changed() {
    let repo = Repo::new("check");
    assert_eq!(repo.stale(), ["keep", "keep-apart"], "a guide that was never written is stale");
    repo.export();
    assert!(repo.stale().is_empty());

    repo.write("crates/keep/docs/src/pages/apart.rs", &page("ApartPage", "Apart, again", "deep"));
    assert_eq!(repo.stale(), ["keep-apart"]);
    repo.export();
    repo.write("crates/keep/docs/src/examples/counter.rs", &COUNTER.replace('0', "1"));
    assert_eq!(repo.stale(), ["keep"], "an example is part of its page");
}

/// The guides in this repository. When this fails, a docs page changed:
/// run `cargo run -p docs-build -- export` and commit the guides with it.
#[test]
fn this_repositorys_guides_match_their_pages() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(3).unwrap();
    let guides = guides(root).unwrap_or_else(|p| panic!("{p:#?}"));
    let stale: Vec<&str> = stale(root, &guides).iter().map(|g| g.name.as_str()).collect();
    assert!(stale.is_empty(), "{stale:?} no longer match: run cargo run -p docs-build -- export");
}
