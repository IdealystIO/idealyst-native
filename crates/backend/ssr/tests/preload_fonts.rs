//! `install_preload_fonts` is process-global, so this check runs in its own
//! test binary: the unit tests in `src/lib.rs` rely on the default of
//! preloading every linked font.

use backend_ssr::newcore::export_site;
use backend_ssr::{install_preload_fonts, render_document, ExportOptions, RenderedPage};
use runtime_shared::primitives::navigator::Route;
use runtime_vocabulary::builders::{swap_navigator, text, view};

static HOME: Route<()> = Route::new("home", "/");

fn app() -> runtime_scene::Element {
    swap_navigator(&HOME)
        .screen(HOME.clone(), |()| view().child(text().content("home page")).build())
        .build()
}

fn page_linking_five_faces() -> RenderedPage {
    let faces = ["Regular", "Italic", "Bold", "ExtraBold", "Light"]
        .iter()
        .map(|w| format!("@font-face{{font-family:\"Prompt\";src:url(\"/fonts/Prompt-{w}.woff2\")}}"))
        .collect::<String>();
    RenderedPage { html: String::new(), metadata: Default::default(), head_css: faces }
}

/// Regression (#3858): with `preload_fonts` set to two faces, every
/// exported page still preloaded all five the page linked, because
/// `render_document` preloaded every `@font-face` URL and the setting was
/// read only by the web bundle and the dev server. The build-ssr wrapper
/// now installs the list, and `render_document`, which `export_site` and
/// both servers call for every page, preloads exactly it.
#[test]
fn regression_ssr_preloads_every_font_face_and_ignores_preload_fonts() {
    install_preload_fonts(vec![
        "fonts/Prompt-ExtraBold.woff2".to_string(),
        "fonts/Prompt-Regular.woff2".to_string(),
    ]);
    let doc = render_document(&page_linking_five_faces(), None, None, None);
    let preloads: Vec<&str> = doc
        .split("<link rel=\"preload\" as=\"font\"")
        .skip(1)
        .map(|tag| tag.split("href=\"").nth(1).unwrap().split('"').next().unwrap())
        .collect();
    assert_eq!(preloads, ["/fonts/Prompt-ExtraBold.woff2", "/fonts/Prompt-Regular.woff2"], "{doc}");

    // The export path writes the same preloads into every page.
    let out = tempfile::tempdir().unwrap();
    export_site(out.path(), &ExportOptions::default(), |_| {}, app).expect("export");
    let home = std::fs::read_to_string(out.path().join("index.html")).unwrap();
    assert!(home.contains(r#"href="/fonts/Prompt-ExtraBold.woff2""#), "{home}");
    assert!(home.contains(r#"href="/fonts/Prompt-Regular.woff2""#), "{home}");
}
