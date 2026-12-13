//! A styled text that the theme cohort re-applies during the render (a
//! theme install in the app's build, the website's shape) renders its runs
//! once.
//!
//! REGRESSION (#3036): styled runs re-realize from the theme cohort
//! (`update_styled_text`), and the SSR backend fell back to the trait
//! default, which writes the runs' plain text into the outer `<span>` while
//! keeping the run children. Every styled paragraph on the website then
//! rendered twice: once as plain text, once as runs.

use runtime_shared::{Color, TextRun, TokenEntry, TokenValue};
use runtime_vocabulary::builders::{text, view};

#[test]
fn regression_reapplied_styled_text_renders_its_runs_once() {
    let html = backend_ssr::newcore::render_to_string(|| {
        runtime_vocabulary::glue::install_tokens(&[TokenEntry {
            name: "color-text",
            value: TokenValue::Color(Color("#111111".into())),
        }]);
        view()
            .child(text().runs(vec![TextRun::plain("one "), TextRun::plain("two")]).build())
            .build()
    });
    assert_eq!(html.matches("one ").count(), 1, "the first run renders once: {html}");
    assert!(html.contains("<span>one </span>"), "as a run, not plain text: {html}");
    assert!(!html.contains("one two"), "no plain-text copy of the runs: {html}");
}
