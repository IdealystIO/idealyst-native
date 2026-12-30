//! A styled text's link run renders as the same `<a>` the web backend
//! builds (`css::text_run_markup`), so the first paint is a real link and
//! hydration adopts it as-is.

use runtime_shared::TextRun;
use runtime_vocabulary::builders::{link, text, view};

#[test]
fn a_link_run_renders_as_a_real_anchor() {
    let html = backend_ssr::newcore::render_to_string(|| {
        text()
            .runs(vec![TextRun::plain("see "), TextRun::new("docs").with_link("https://example.com/?a=1&b=2")])
            .build()
    });
    assert!(
        html.contains(
            r#"<a style="color: inherit; text-decoration: inherit" href="https://example.com/?a=1&amp;b=2" target="_blank" rel="noopener">docs</a>"#
        ),
        "{html}"
    );
    assert!(html.contains("<span>see </span>"), "a plain run stays a span: {html}");
}

/// #4250: a link's target went into `href` as written, and an SSR page is
/// live before hydration: a click on `<a href="javascript:…">` ran it in
/// the page. A target a link must not open renders with no href, from a
/// text run and from an external link alike, keeping it in `data-ilink`
/// for the framework's own activation, still a focusable link; a web link
/// is untouched.
#[test]
fn regression_a_script_link_renders_with_no_href() {
    let html = backend_ssr::newcore::render_to_string(|| {
        view()
            .children(vec![
                text().runs(vec![TextRun::new("run").with_link("javascript:alert(1)")]).build(),
                link()
                    .url("javascript:alert(2)")
                    .external(true)
                    .children(vec![text().runs(vec![TextRun::plain("ext")]).build()])
                    .build(),
                link()
                    .url("https://example.com/")
                    .external(true)
                    .children(vec![text().runs(vec![TextRun::plain("web")]).build()])
                    .build(),
            ])
            .build()
    });
    assert!(!html.contains("href=\"javascript"), "{html}");
    assert!(html.contains(r#"data-ilink="javascript:alert(1)" role="link" tabindex="0""#), "{html}");
    assert!(html.contains(r#"data-ilink="javascript:alert(2)" role="link" tabindex="0""#), "{html}");
    assert!(html.contains(r#"href="https://example.com/""#), "{html}");
}
