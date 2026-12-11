//! A styled text's link run renders as the same `<a>` the web backend
//! builds (`css::text_run_markup`), so the first paint is a real link and
//! hydration adopts it as-is.

use runtime_shared::TextRun;
use runtime_vocabulary::builders::text;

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
