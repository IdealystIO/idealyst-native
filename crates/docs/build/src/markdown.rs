//! What a page's markdown holds: its links, its code fences and its words.

use crate::dedent::dedent;
use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};

/// A link in a page's prose.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    pub href: String,
    /// The line of the prose it is on, from 0.
    pub line: usize,
}

/// What [`scan`] finds.
#[derive(Default)]
pub(crate) struct Scan {
    pub links: Vec<Link>,
    /// The line of each code fence, from 0, and its language.
    pub fences: Vec<(usize, String)>,
}

fn parser(md: &str) -> Parser<'_> {
    Parser::new_ext(md, Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS)
}

pub(crate) fn scan(md: &str) -> Scan {
    let md = &*dedent(md);
    let mut out = Scan::default();
    let line = |at: usize| md[..at].matches('\n').count();
    for (event, range) in parser(md).into_offset_iter() {
        match event {
            Event::Start(Tag::Link { dest_url, .. }) => {
                out.links.push(Link { href: dest_url.to_string(), line: line(range.start) })
            }
            Event::Start(Tag::CodeBlock(kind)) => {
                let lang = match kind {
                    CodeBlockKind::Fenced(info) => info.split([',', ' ']).next().unwrap_or("").to_string(),
                    CodeBlockKind::Indented => String::new(),
                };
                out.fences.push((line(range.start), lang));
            }
            _ => {}
        }
    }
    out
}

/// `md`, unindented, with each link `change(href, label)` answers for replaced
/// by its answer. `label` is markdown.
pub(crate) fn map_links(md: &str, change: impl Fn(&str, &str) -> Option<String>) -> String {
    let md = &*dedent(md);
    let mut out = String::new();
    let mut done = 0;
    let mut link: Option<(String, Option<(usize, usize)>)> = None;
    for (event, range) in parser(md).into_offset_iter() {
        match (event, &mut link) {
            (Event::Start(Tag::Link { dest_url, .. }), _) => link = Some((dest_url.to_string(), None)),
            (Event::End(TagEnd::Link), Some((href, label))) => {
                let label = label.map_or("", |(start, end)| &md[start..end]);
                if let Some(new) = change(href, label) {
                    out.push_str(&md[done..range.start]);
                    out.push_str(&new);
                    done = range.end;
                }
                link = None;
            }
            (_, Some((_, label))) => {
                let start = label.map_or(range.start, |(start, _)| start);
                *label = Some((start, range.end));
            }
            _ => {}
        }
    }
    out.push_str(&md[done..]);
    out
}

/// The words of `md` without its marks, for search.
pub fn plain_text(md: &str) -> String {
    let md = &*dedent(md);
    let mut out = String::new();
    for event in parser(md) {
        match event {
            Event::Text(t) | Event::Code(t) => out.push_str(&t),
            Event::SoftBreak
            | Event::HardBreak
            | Event::End(TagEnd::Paragraph | TagEnd::Item | TagEnd::TableCell | TagEnd::Heading(_) | TagEnd::CodeBlock) => {
                out.push(' ')
            }
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A doc comment's opening paragraph as markdown a page can show: links to
/// Rust items become their text, since they name no page. A paragraph that ends
/// in a colon brings the list it introduces.
pub(crate) fn doc_summary(doc: &str) -> String {
    let mut blocks = doc.trim().split("\n\n");
    let mut text = blocks.next().unwrap_or("").to_string();
    let list = blocks.next().filter(|b| text.trim_end().ends_with(':') && b.trim_start().starts_with(['-', '*']));
    if let Some(list) = list {
        text = format!("{text}\n\n{list}");
    }
    let mut out = String::new();
    let mut rest = text.as_str();
    while let Some(open) = rest.find('[') {
        out.push_str(&rest[..open]);
        let inner = &rest[open + 1..];
        let Some(close) = inner.find(']') else {
            out.push_str(&rest[open..]);
            return out;
        };
        let (label, after) = (&inner[..close], &inner[close + 1..]);
        let target = after.strip_prefix('(').and_then(|a| a.find(')').map(|end| (&a[..end], &a[end + 1..])));
        match target {
            Some((href, tail)) if href.starts_with("http") => {
                out.push_str(&format!("[{label}]({href})"));
                rest = tail;
            }
            Some((_, tail)) => {
                out.push_str(label);
                rest = tail;
            }
            None => {
                out.push_str(label);
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_doc_summary_keeps_web_links_and_unwraps_item_links() {
        assert_eq!(
            doc_summary("[`get`](Self::get), or [`set`], see [the site](https://x.y).\n\nMore."),
            "`get`, or `set`, see [the site](https://x.y)."
        );
    }

    #[test]
    fn a_doc_summary_brings_the_list_its_paragraph_introduces() {
        assert_eq!(doc_summary("Picks one:\n\n- [`A`]\n- B\n\nMore."), "Picks one:\n\n- `A`\n- B");
        assert_eq!(doc_summary("Picks one.\n\n- A"), "Picks one.");
    }

    /// A page is indented code, and four spaces would start a code block.
    #[test]
    fn indented_prose_is_prose() {
        let scan = scan("\n            See [this](/a).\n\n            - [that](/b)\n        ");
        assert!(scan.fences.is_empty());
        assert_eq!(scan.links.iter().map(|l| l.line).collect::<Vec<_>>(), [1, 3]);
    }

    #[test]
    fn a_changed_link_leaves_the_text_around_it() {
        let changed = map_links("\n    See [`a` **b**](/a), [c](/c) and\n    [d](/a#x).", |href, label| {
            href.starts_with("/a").then(|| format!("<{label}>"))
        });
        assert_eq!(changed, "\nSee <`a` **b**>, [c](/c) and\n<d>.");
    }

    #[test]
    fn search_text_has_the_words_and_no_marks() {
        assert_eq!(plain_text("Read `get_now` **once**.\n\n| A | B |\n|---|---|\n| c | d |"), "Read get_now once. A B c d");
    }
}
