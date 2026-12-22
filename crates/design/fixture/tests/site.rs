//! `export_site` against the fixture app: one static page per route, the
//! route's text in the HTML with no script, the document's `lang` and
//! title, escaping, and all-or-nothing output (BR-7).
//!
//! Site-block parts of the website spec's T-2, T-3 and T-4 (sitemap,
//! robots, redirects, 404, nav links, share tags, drafts) wait for the
//! app format's site block.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use design_host::render::{RenderRequest, ThemeChoice};
use design_host::site::{export_site, ExportReport, PageSource, StillScreens};
use design_model::app::{App, Route};
use design_model::{Model, Vocabulary};
use serde_json::{json, Value as Json};

fn vocab() -> Vocabulary {
    let mut v = design_host::vocabulary::build("design_fixture");
    design_host::exports::fill(&mut v, Path::new(env!("CARGO_MANIFEST_DIR")));
    v
}

fn portfolio() -> App {
    serde_json::from_str(&std::fs::read_to_string("design/portfolio.app.json").unwrap()).unwrap()
}

/// Each route's screen, by project path, as a request carries them.
fn models(app: &App) -> BTreeMap<String, Json> {
    app.routes
        .iter()
        .map(|r| (r.screen.clone(), serde_json::from_str(&std::fs::read_to_string(&r.screen).unwrap()).unwrap()))
        .collect()
}

/// A fresh scratch folder, and the output folder inside it.
fn scratch(name: &str) -> (PathBuf, PathBuf) {
    let root = std::env::temp_dir().join(format!("design-site-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let out = root.join("site");
    (root, out)
}

fn export(app: &App, out: &Path) -> ExportReport {
    let screens = StillScreens::new(app, &models(app), vocab(), design_fixture::brand::install).unwrap();
    export_site(app, Arc::new(screens), design_fixture::brand::install, out).unwrap_or_else(|e| panic!("{e:?}"))
}

fn files_in(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            out.extend(files_in(&path));
        } else {
            out.push(path);
        }
    }
    out.sort();
    out
}

fn names_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<_> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    names
}

#[test]
fn export_site_writes_one_page_per_route() {
    let (root, out) = scratch("pages");
    let report = export(&portfolio(), &out);
    assert_eq!(
        report.pages.iter().map(|p| (p.path.as_str(), p.file.as_str())).collect::<Vec<_>>(),
        [("/", "index.html"), ("/project", "project/index.html")]
    );
    assert_eq!(files_in(&out), [out.join("index.html"), out.join("project/index.html")]);
    for page in &report.pages {
        assert_eq!(std::fs::metadata(out.join(&page.file)).unwrap().len(), page.bytes);
    }
    assert_eq!(report.total_bytes, report.pages.iter().map(|p| p.bytes).sum::<u64>());
    let project_dir = env!("CARGO_MANIFEST_DIR");
    for file in files_in(&out) {
        let body = std::fs::read_to_string(&file).unwrap();
        assert!(!body.contains(project_dir), "{} names the project folder", file.display());
        assert!(!body.contains("127.0.0.1"), "{} names a local server", file.display());
    }
    assert_eq!(names_in(&root), ["site"], "no staging folder is left beside the output");
    std::fs::remove_dir_all(root).unwrap();
}

/// Every text the preview shows for a route is in its page's HTML, and no
/// page carries a script: the text is there before any script runs.
#[test]
fn exported_pages_carry_their_text_and_no_script() {
    let (root, out) = scratch("text");
    let app = portfolio();
    let report = export(&app, &out);
    let v = vocab();
    let request = RenderRequest { width: 1280.0, height: 800.0, theme: ThemeChoice::App, state: BTreeMap::new() };
    for (route, page) in app.routes.iter().zip(&report.pages) {
        let document = std::fs::read_to_string(out.join(&page.file)).unwrap();
        assert!(!document.contains("<script"), "{} has a script", page.file);
        let text = design_host::render::visible_text(&document);
        let model = Model::load(&std::fs::read_to_string(&route.screen).unwrap()).unwrap();
        let preview = design_host::render(&model, &v, design_fixture::brand::install, &request).unwrap();
        let shown: Vec<&String> = preview.outline.iter().filter(|e| e.shown == Some(true)).flat_map(|e| &e.texts).collect();
        assert!(!shown.is_empty(), "{} shows some text", route.path);
        for t in shown {
            assert!(text.contains(t.as_str()), "{} lacks {t:?}: {text:?}", page.file);
        }
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn exported_pages_have_lang_and_the_route_title() {
    let (root, out) = scratch("head");
    export(&portfolio(), &out);
    let project = std::fs::read_to_string(out.join("project/index.html")).unwrap();
    assert!(project.contains("<html lang=\"en\">"), "{project}");
    assert!(project.contains("<title>Project</title>"), "{project}");
    let index = std::fs::read_to_string(out.join("index.html")).unwrap();
    assert!(index.contains("<title>Index</title>"), "{index}");
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn exported_route_title_is_escaped() {
    let (root, out) = scratch("escape");
    let mut app = portfolio();
    app.routes[1].label = "</title><script>alert(1)</script>".into();
    export(&app, &out);
    let page = std::fs::read_to_string(out.join("project/index.html")).unwrap();
    assert!(!page.contains("<script"), "{page}");
    assert!(page.contains("<title>&lt;/title&gt;&lt;script&gt;alert(1)&lt;/script&gt;</title>"), "{page}");
    std::fs::remove_dir_all(root).unwrap();
}

/// The fixture's screens, except that one route's render panics.
struct Breaks {
    screens: StillScreens,
    route: &'static str,
}

impl PageSource for Breaks {
    fn page(&self, route: &Route, notes: Rc<RefCell<Vec<String>>>) -> runtime_core::Element {
        if route.id == self.route {
            panic!("the {} page broke", route.id);
        }
        self.screens.page(route, notes)
    }
}

/// BR-7: an export that fails after writing some pages leaves the old
/// output exactly as it was, and no staging folder behind.
#[test]
fn an_interrupted_export_leaves_the_old_output_intact() {
    let (root, out) = scratch("interrupted");
    std::fs::create_dir_all(&out).unwrap();
    std::fs::write(out.join("index.html"), "old").unwrap();
    let app = portfolio();
    let screens = StillScreens::new(&app, &models(&app), vocab(), design_fixture::brand::install).unwrap();
    let err = export_site(&app, Arc::new(Breaks { screens, route: "project" }), design_fixture::brand::install, &out).unwrap_err();
    assert_eq!(err.route.as_deref(), Some("/project"));
    assert!(err.message.contains("the project page broke"), "{err:?}");
    assert_eq!(files_in(&out), [out.join("index.html")]);
    assert_eq!(std::fs::read_to_string(out.join("index.html")).unwrap(), "old");
    assert_eq!(names_in(&root), ["site"], "the staging folder is removed");
    std::fs::remove_dir_all(root).unwrap();
}

/// BR-7: a finished export replaces the whole old output, through the
/// rename, so files the new site doesn't write are gone.
#[test]
fn a_finished_export_replaces_the_old_output() {
    let (root, out) = scratch("replace");
    std::fs::create_dir_all(out.join("retired")).unwrap();
    std::fs::write(out.join("retired/index.html"), "old").unwrap();
    std::fs::write(out.join("index.html"), "old").unwrap();
    export(&portfolio(), &out);
    assert_eq!(files_in(&out), [out.join("index.html"), out.join("project/index.html")]);
    assert_ne!(std::fs::read_to_string(out.join("index.html")).unwrap(), "old");
    assert_eq!(names_in(&root), ["site"], "neither the staging folder nor the old copy is left");
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_missing_screen_model_is_refused_by_path() {
    let app = portfolio();
    let mut models = models(&app);
    models.remove("design/project.screen.json");
    let err = StillScreens::new(&app, &models, vocab(), design_fixture::brand::install).err().expect("refused");
    assert!(err.contains("design/project.screen.json"), "{err}");
}

#[test]
fn a_relative_output_folder_is_refused() {
    let app = portfolio();
    let screens = StillScreens::new(&app, &models(&app), vocab(), design_fixture::brand::install).unwrap();
    let err = export_site(&app, Arc::new(screens), design_fixture::brand::install, Path::new("dist/site")).unwrap_err();
    assert!(err.message.contains("absolute"), "{err:?}");
    assert!(!Path::new("dist").exists());
}

/// The stdio op: the request shape API-3 gives, answered with the report.
#[test]
fn the_export_site_op_answers_with_the_report() {
    let (root, out) = scratch("op");
    let config = design_host::HostConfig {
        project: "design_fixture",
        install_theme: design_fixture::brand::install,
        root: env!("CARGO_MANIFEST_DIR"),
    };
    let app = portfolio();
    let line = json!({"id": 7, "op": "export_site", "app": app, "models": models(&app), "out": out}).to_string();
    let response = design_host::protocol::handle(&config, &vocab(), &line);
    assert_eq!(response["id"], 7, "{response}");
    let pages = response["ok"]["pages"].as_array().unwrap_or_else(|| panic!("{response}"));
    assert_eq!(pages.len(), 2);
    assert!(out.join("project/index.html").exists());

    let bad = json!({"id": 8, "op": "export_site", "app": app, "models": {}, "out": out}).to_string();
    let response = design_host::protocol::handle(&config, &vocab(), &bad);
    assert!(response["error"].as_str().is_some_and(|e| e.contains("design/index.screen.json")), "{response}");
    std::fs::remove_dir_all(root).unwrap();
}

/// T-13: the 20-page fixture publishes in under 5 s. Measured, so ignored
/// by default: `cargo test -p design-fixture --test site -- --ignored --nocapture`.
#[test]
#[ignore]
fn twenty_pages_export_in_under_five_seconds() {
    let base = portfolio();
    let screens: Vec<Json> = base
        .routes
        .iter()
        .map(|r| serde_json::from_str(&std::fs::read_to_string(&r.screen).unwrap()).unwrap())
        .collect();
    let mut app = base.clone();
    app.routes.clear();
    let mut models = BTreeMap::new();
    for i in 0..20 {
        // The first two keep their ids: the screens navigate to `project`.
        let (id, path) = match i {
            0 => ("index".to_string(), "/".to_string()),
            1 => ("project".to_string(), "/project".to_string()),
            _ => (format!("page{i}"), format!("/page{i}")),
        };
        let mut screen = screens[i % 2].clone();
        screen["name"] = json!(format!("Page{i}Screen"));
        let file = format!("design/page{i}.screen.json");
        models.insert(file.clone(), screen);
        app.routes.push(Route { id, path, label: format!("Page {i}"), screen: file });
    }
    let (root, out) = scratch("speed");
    let source = StillScreens::new(&app, &models, vocab(), design_fixture::brand::install).unwrap();
    let start = std::time::Instant::now();
    let report = export_site(&app, Arc::new(source), design_fixture::brand::install, &out).unwrap();
    let elapsed = start.elapsed();
    println!("T-13: {} pages, {} bytes, {:?} ({} ms in the report)", report.pages.len(), report.total_bytes, elapsed, report.ms);
    assert_eq!(report.pages.len(), 20);
    assert!(elapsed.as_secs_f64() < 5.0, "{elapsed:?}");
    std::fs::remove_dir_all(root).unwrap();
}
