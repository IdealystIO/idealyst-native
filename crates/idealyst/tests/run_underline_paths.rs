//! An app underlines a link run through `idealyst::` paths alone.
//!
//! `TextRunStyle::underline` is an `Option<RunUnderline>`. Apps depend on
//! `idealyst`, not `runtime-shared`, so when `RunUnderline` and
//! `UnderlineStyle` were not re-exported next to `TextRunStyle` an app
//! could not build the field's value and had no way to underline a run.
//! This test fails to COMPILE if either name drops out of the facade
//! (root or `styled_text::`).

use idealyst::{styled_text, Color, RunUnderline, TextRun, TextRunStyle, Tokenized, UnderlineStyle};

#[test]
fn regression_3865_run_underline_reachable_from_idealyst() {
    let link = TextRun::styled(
        "terms",
        TextRunStyle {
            underline: Some(RunUnderline { style: UnderlineStyle::Dotted, color: None }),
            ..TextRunStyle::default()
        },
    )
    .with_link("/terms");
    let style = link.style.as_ref().expect("styled run keeps its style");
    assert_eq!(style.underline.as_ref().map(|u| u.style), Some(UnderlineStyle::Dotted));
    assert!(!style.is_empty());

    // The constructor helpers, and the `styled_text::` module spelling.
    let red = Tokenized::Literal(Color::from("#ff0000"));
    let marked: styled_text::RunUnderline = RunUnderline::solid().colored(red.clone());
    assert_eq!(marked.style, styled_text::UnderlineStyle::Solid);
    assert_eq!(marked.color, Some(red));

    // The run builds a styled-text element like any other.
    let _ = styled_text(vec![TextRun::plain("Read the "), link]);
}
