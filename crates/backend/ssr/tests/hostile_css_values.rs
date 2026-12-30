//! #4251: a colour, a token name or a font family from data reached the
//! document's `<style>` as written, so `red}</style><script>…</script>` in
//! a stored accent colour ended the style element and ran in every visitor's
//! page (stored XSS on SSR and SSG pages). Each value now reaches CSS text
//! through the `css` crate's value helpers, and the `<style>` text is
//! escaped once more on the way out.

use backend_ssr::render_document;
use runtime_shared::{Color, FontFamily, StyleRules, Tokenized};
use runtime_vocabulary::builders::{text, view};

const BREAKOUT: &str = "red}</style><script>alert(1)</script><style>";

#[test]
fn regression_a_hostile_style_value_cannot_end_the_style_element() {
    let page = backend_ssr::newcore::render_path("/", || {
        view()
            .style(StyleRules {
                background: Some(Tokenized::Literal(Color(BREAKOUT.into()))),
                color: Some(Tokenized::Token {
                    name: "accent);}</style><script>alert(2)</script>",
                    fallback: Color("red;position:fixed;inset:0".into()),
                }),
                ..Default::default()
            })
            .child(
                text()
                    .style(StyleRules {
                        font_family: Some(FontFamily::System(
                            "Inter, x;}</style><script>alert(3)</script>".into(),
                        )),
                        ..Default::default()
                    })
                    .content("hi"),
            )
            .build()
    });
    let doc = render_document(&page, None, None, None);
    assert!(!doc.contains("<script"), "{doc}");
    assert!(!doc.contains("position:fixed"), "the fallback added no declaration: {doc}");
    // The document's own two: the base reset, then the page's styles.
    assert_eq!(doc.matches("</style").count(), 2, "a value ended a style element: {doc}");
    // What each value became: `unset` for the colours, an escaped token
    // name, and the family as one quoted name.
    assert!(page.head_css.contains("background: unset"), "{}", page.head_css);
    assert!(page.head_css.contains(r"var(--accent\)\;\}\3c \/style\>\3c script\>"), "{}", page.head_css);
    assert!(page.head_css.contains(r#"font-family: Inter, "x;}\3c /style>\3c script>alert(3)\3c /script>""#), "{}", page.head_css);
}
