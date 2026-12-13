//! `newcore::export_site`: the SSG export a hand-written `src/bin/ssr.rs`
//! runs without the CLI, and the one `idealyst build --ssg` runs.
//!
//! Each route's file is the CLI's layout (`<out>/<path>/index.html`) and
//! holds exactly what `render_document` makes of that route's render.

use backend_ssr::newcore::{export_site, render_path_with};
use backend_ssr::{render_document, ExportOptions};
use runtime_shared::primitives::navigator::Route;
use runtime_vocabulary::builders::{swap_navigator, text, view};

static HOME: Route<()> = Route::new("home", "/");
static ABOUT: Route<()> = Route::new("about", "/about");
static DOCS: Route<()> = Route::new("docs", "/docs/intro");
static POST: Route<()> = Route::new("post", "/posts/:id");

fn app() -> runtime_scene::Element {
    swap_navigator(&HOME)
        .screen(HOME.clone(), |()| view().child(text().content("home page")).build())
        .screen(ABOUT.clone(), |()| view().child(text().content("about page")).build())
        .screen(DOCS.clone(), |()| view().child(text().content("docs page")).build())
        .screen(POST.clone(), |()| view().child(text().content("a post")).build())
        .build()
}

#[test]
fn export_site_writes_each_literal_route_in_the_cli_layout() {
    let out = tempfile::tempdir().unwrap();
    let options = ExportOptions {
        bundle_module: Some("/pkg/app.0123456789abcdef.js".into()),
        extra_head: Some("<link rel=\"icon\" href=\"/favicon.ico\">".into()),
        premint_css: None,
    };
    let report = export_site(out.path(), &options, |_r| {}, app).unwrap();

    let expected: Vec<_> = ["about/index.html", "docs/intro/index.html", "index.html"]
        .iter()
        .map(|rel| out.path().join(rel))
        .collect();
    assert_eq!(report.written, expected, "one index.html per literal route, sorted");
    assert_eq!(report.skipped_parameterized, vec!["/posts/:id"]);

    for (path, rel, content) in [
        ("/", "index.html", "home page"),
        ("/about", "about/index.html", "about page"),
        ("/docs/intro", "docs/intro/index.html", "docs page"),
    ] {
        let written = std::fs::read_to_string(out.path().join(rel)).unwrap();
        let page = render_path_with(path, |_r| {}, app);
        let want = render_document(
            &page,
            options.bundle_module.as_deref(),
            options.extra_head.as_deref(),
            None,
        );
        assert_eq!(written, want, "{rel} is the route's document");
        assert!(written.contains(content), "{rel} shows its own screen");
        assert!(written.contains("/pkg/app.0123456789abcdef.js"), "{rel} boots the bundle");
        assert!(written.contains("rel=\"icon\""), "{rel} carries the extra head");
    }
}

/// With no bundle the pages are static: no boot script.
#[test]
fn export_site_without_a_bundle_writes_static_pages() {
    let out = tempfile::tempdir().unwrap();
    export_site(out.path(), &ExportOptions::default(), |_r| {}, app).unwrap();
    let home = std::fs::read_to_string(out.path().join("index.html")).unwrap();
    assert!(home.contains("home page"));
    assert!(!home.contains("<script type=\"module\""), "no boot script: {home}");
}

#[test]
fn export_path_puts_each_route_in_its_own_directory() {
    let out = std::path::Path::new("/out");
    assert_eq!(backend_ssr::export_path(out, "/"), out.join("index.html"));
    assert_eq!(backend_ssr::export_path(out, "/about"), out.join("about/index.html"));
    assert_eq!(backend_ssr::export_path(out, "/about/"), out.join("about/index.html"));
    assert_eq!(backend_ssr::export_path(out, "/a/b"), out.join("a/b/index.html"));
}
