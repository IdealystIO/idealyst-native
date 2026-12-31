//! `Prose`: a page's text, written in markdown.

use idealyst::{component, ui, Element, Length, SlotOverride, StyleRules, Tokenized};
use markdown::{Markdown, MarkdownSlotStyles};

use crate::context;
use crate::dedent::dedent;
use crate::theme::mono;

/// Text for people: paragraphs, lists, tables, links and inline code. Indent
/// it like the code around it.
///
/// A link to another page is its address, `[credentials](/sdk/credentials)`,
/// with a `#section` if it needs one. Rust goes in an example file: a `rust`
/// fence here fails the build.
#[component]
pub fn Prose(#[prop(static)] md: String) -> Element {
    let site = context::site();
    let md = link_text_only(&dedent(&md), |href| !href.starts_with('/') || site.index.has_page(href));
    ui! { Markup(md = md, size = ProseSize::Page) }
}

/// The two sizes text is set in.
#[derive(Clone, Copy, Default, PartialEq)]
pub(crate) enum ProseSize {
    /// A page's own text.
    #[default]
    Page,
    /// A doc comment in the reference.
    Small,
}

/// Line height, as a multiple of the size.
const LEADING: f32 = 1.65;

/// Markdown in the docs' own sizes.
#[component]
pub(crate) fn Markup(#[prop(static)] md: String, #[prop(static)] size: ProseSize) -> Element {
    let t = idea_ui::tokens();
    let (font, code) = match size {
        ProseSize::Page => (t.typography.body_lg_size(), t.typography.body_size()),
        ProseSize::Small => (t.typography.body_size(), t.typography.body_sm_size()),
    };
    let set = |rules: StyleRules| SlotOverride::from(rules);
    let styles = MarkdownSlotStyles::default()
        .root(set(StyleRules {
            gap: Some(t.spacing.md()),
            font_size: Some(font),
            max_width: Some(Tokenized::Literal(Length::Px(640.0))),
            ..Default::default()
        }))
        .list(set(StyleRules { gap: Some(t.spacing.xs()), ..Default::default() }))
        .code_inline(set(StyleRules { font_size: Some(code), font_family: Some(mono()), ..Default::default() }))
        // Links keep the text's colour. The underline is what marks them.
        .link(set(StyleRules { color: Some(t.color.text()), underline: Some(true), ..Default::default() }));
    ui! { Markdown(source = md, styles = styles, line_height = Some(LEADING)) }
}

/// `md` with every link `known` refuses left as its text. One docs crate
/// running alone doesn't have the pages its text links to.
fn link_text_only(md: &str, known: impl Fn(&str) -> bool) -> String {
    let mut out = String::new();
    let mut rest = md;
    while let Some(mid) = rest.find("](") {
        let Some(len) = rest[mid + 2..].find(')') else { break };
        let href = &rest[mid + 2..mid + 2 + len];
        let end = mid + 2 + len + 1;
        match rest[..mid].rfind('[') {
            Some(open) if !known(href) => {
                out.push_str(&rest[..open]);
                out.push_str(&rest[open + 1..mid]);
            }
            _ => out.push_str(&rest[..end]),
        }
        rest = &rest[end..];
    }
    out + rest
}

#[cfg(test)]
mod tests {
    use super::link_text_only;

    #[test]
    fn a_link_to_a_page_this_build_lacks_is_its_text() {
        let known = |href: &str| href != "/gone";
        assert_eq!(link_text_only("See [a](/here), [b](/gone) and [c](https://x.y).", known), "See [a](/here), b and [c](https://x.y).");
        assert_eq!(link_text_only("no links [here", known), "no links [here");
    }
}
