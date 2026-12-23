//! #3898: an SSG export carries the app's `index.html` `<head>` into
//! every page, de-duplicated against what the document writer owns.
//!
//! Its own test binary because the app head is process-global
//! (`install_app_head`, first install wins), as it is in the build-ssr
//! wrapper that installs it. The wrapper's half (baking the project's
//! `index.html` and installing it before any render) is tested in
//! build-ssr; this covers the export the wrapper then runs, without
//! compiling a wrapper.

use backend_ssr::newcore::export_site;
use backend_ssr::{head_inner, install_app_head, render_document_with, DocumentOptions, ExportOptions, RenderedPage};
use runtime_shared::primitives::navigator::Route;
use runtime_vocabulary::builders::{swap_navigator, text, view};

static HOME: Route<()> = Route::new("home", "/");
static ABOUT: Route<()> = Route::new("about", "/about");

fn app() -> runtime_scene::Element {
    swap_navigator(&HOME)
        .screen(HOME.clone(), |()| view().child(text().content("home page")).build())
        .screen(ABOUT.clone(), |()| view().child(text().content("about page")).build())
        .build()
}

const INDEX_HTML: &str = r##"<!DOCTYPE html>
<html lang="en">
  <head>
    <meta charset="utf-8" />
    <meta name="viewport" content="width=device-width, initial-scale=1, maximum-scale=1" />
    <title>Site</title>
    <meta name="theme-color" content="#101010">
    <style>:root { color-scheme: dark } body { -webkit-font-smoothing: antialiased; }</style>
    <!-- a comment -->
  </head>
  <body>
    <div id="app"></div>
    <script type="module">import init from "/pkg/site.js"; init();</script>
  </body>
</html>"##;

#[test]
fn ssg_export_drops_index_html_head_3898() {
    install_app_head(head_inner(INDEX_HTML).to_string());
    let out = tempfile::tempdir().unwrap();
    let report = export_site(out.path(), &ExportOptions::default(), |_r| {}, app).unwrap();
    assert_eq!(report.written.len(), 2);
    for file in &report.written {
        let page = std::fs::read_to_string(file).unwrap();
        let name = file.display();
        assert!(page.contains(":root { color-scheme: dark }"), "{name} lost the index.html <style>: {page}");
        assert!(page.contains(r##"<meta name="theme-color" content="#101010">"##), "{name} lost the <meta>: {page}");
        // The app's viewport replaces the writer's default; one charset.
        assert_eq!(page.matches("name=\"viewport\"").count(), 1, "{name}: {page}");
        assert!(page.contains("maximum-scale=1"), "{name}: {page}");
        assert_eq!(page.matches("charset").count(), 1, "{name}: {page}");
        // No metadata title on these pages: the app's fills in.
        assert!(page.contains("<title>Site</title>"), "{name}: {page}");
        assert!(!page.contains("a comment"), "{name}: {page}");
        // Before the framework's styles, as in the dev document.
        let app_style = page.find("color-scheme").unwrap();
        assert!(app_style < page.find("html,body{margin:0}").unwrap(), "{name}: {page}");
    }
}

/// The page's own metadata wins over the app head's copy of the same key.
#[test]
fn app_head_yields_to_page_metadata() {
    let page = RenderedPage {
        html: String::new(),
        head_css: String::new(),
        metadata: runtime_shared::PageMetadata {
            title: Some("About us".into()),
            description: Some("page description".into()),
            ..Default::default()
        },
    };
    let head = r#"<title>Site</title><meta name="description" content="site description"><meta property="og:title" content="Site"><script src="/pkg/site.js"></script><script src="/analytics.js"></script>"#;
    let doc = render_document_with(&page, &DocumentOptions { app_head: Some(head), ..Default::default() });
    assert!(doc.contains("<title>About us</title>") && !doc.contains("<title>Site</title>"), "{doc}");
    assert!(doc.contains("page description") && !doc.contains("site description"), "{doc}");
    assert!(!doc.contains(r#"content="Site""#), "og:title is the page's: {doc}");
    assert!(!doc.contains("/pkg/site.js"), "the bundle script is the writer's: {doc}");
    assert!(doc.contains("/analytics.js"), "other scripts stay: {doc}");
}
