//! GFM "extended autolinks" for web addresses: bare `www.`, `http://` and
//! `https://` text becomes a link
//! (<https://github.github.com/gfm/#autolinks-extension->). The email form
//! and `ftp://` in the same section are not recognised.
//!
//! Where GitHub's implementation (`cmark-gfm`) differs from that text, this
//! follows GitHub: a domain after `http(s)://` needs no period
//! (`http://localhost:3000`), and a trailing quote or lone `;` is left out.
//!
//! `pulldown-cmark` has no autolink literals, and they can't be found in its
//! finished text: inline parsing has already read `…/__init__.py` as bold
//! and cut the address apart. So [`protect`] finds each address in the
//! source and puts ONE placeholder character in its place, the parser reads
//! a word it can't take apart, and the builder swaps the link back in.

use std::ops::Range;

use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};

/// The first placeholder: supplementary private use area A, one code point
/// per address. Not punctuation or whitespace, so emphasis flanks it as it
/// would the letter the address starts with.
const FIRST_PLACEHOLDER: u32 = 0xF_0000;
/// How many code points that area holds.
const MAX_AUTOLINKS: usize = 0xFFFE;

/// One address found in the source.
pub(crate) struct Autolink {
    /// The address as written: the link's words.
    pub text: String,
    /// Where it goes: `text`, with `http://` in front of a `www.` address.
    pub href: String,
}

/// `source` with each address replaced by its placeholder, and the
/// addresses, in placeholder order. `None` when there is nothing to
/// replace, or when the source already uses a placeholder code point (it
/// could not be told from ours).
pub(crate) fn protect(source: &str, opts: Options) -> Option<(String, Vec<Autolink>)> {
    if !source.contains("www.") && !source.contains("://") {
        return None;
    }
    if source.chars().any(|c| u32::from(c) >= FIRST_PLACEHOLDER) {
        return None;
    }
    let found = find(source, opts);
    if found.is_empty() {
        return None;
    }
    let mut out = String::with_capacity(source.len());
    let mut links = Vec::with_capacity(found.len());
    let mut copied = 0;
    for (i, (range, link)) in found.into_iter().enumerate() {
        out.push_str(&source[copied..range.start]);
        out.extend(char::from_u32(FIRST_PLACEHOLDER + i as u32));
        copied = range.end;
        links.push(link);
    }
    out.push_str(&source[copied..]);
    Some((out, links))
}

/// The address a character stands for, if it is a placeholder.
pub(crate) fn placeholder(c: char, links: &[Autolink]) -> Option<&Autolink> {
    let index = u32::from(c).checked_sub(FIRST_PLACEHOLDER)?;
    links.get(index as usize)
}

/// Every address that starts in ordinary text: not in a code block or code
/// span, a link, an image, raw HTML or a reference definition (the last two
/// produce no text events at all).
fn find(source: &str, opts: Options) -> Vec<(Range<usize>, Autolink)> {
    let mut found: Vec<(Range<usize>, Autolink)> = Vec::new();
    let mut in_link = 0u32;
    let mut in_code = false;
    let mut in_table = false;
    // Where the last address ends: the parser's text events may split one.
    let mut taken = 0;
    for (event, range) in Parser::new_ext(source, opts).into_offset_iter() {
        match event {
            Event::Start(Tag::Link { .. } | Tag::Image { .. }) => in_link += 1,
            Event::End(TagEnd::Link | TagEnd::Image) => in_link = in_link.saturating_sub(1),
            Event::Start(Tag::CodeBlock(_)) => in_code = true,
            Event::End(TagEnd::CodeBlock) => in_code = false,
            Event::Start(Tag::Table(_)) => in_table = true,
            Event::End(TagEnd::Table) => in_table = false,
            Event::Text(_) if in_link == 0 && !in_code => {
                for at in range.start.max(taken)..range.end {
                    if at < taken || found.len() == MAX_AUTOLINKS {
                        continue;
                    }
                    if let Some((end, link)) = match_at(source, at, in_table) {
                        taken = end;
                        found.push((at..end, link));
                    }
                }
            }
            _ => {}
        }
    }
    found
}

/// The autolink starting at byte `at`, and where it ends.
fn match_at(source: &str, at: usize, in_table: bool) -> Option<(usize, Autolink)> {
    let bytes = source.as_bytes();
    let starts = |prefix: &str| {
        bytes[at..].get(..prefix.len()).is_some_and(|head| head.eq_ignore_ascii_case(prefix.as_bytes()))
    };
    let www = bytes[at..].starts_with(b"www.");
    let domain_start = if www {
        at
    } else if starts("http://") {
        at + "http://".len()
    } else if starts("https://") {
        at + "https://".len()
    } else {
        return None;
    };
    if !may_start_at(source, at, in_table) {
        return None;
    }

    // The address runs to whitespace or `<`, then loses what trails it.
    let mut end = source.len();
    for (i, c) in source[domain_start..].char_indices() {
        let cell_ends = in_table && c == '|' && !source[..domain_start + i].ends_with('\\');
        if c.is_whitespace() || c == '<' || cell_ends {
            end = domain_start + i;
            break;
        }
    }
    let end = at + validated_len(&source[at..end]);
    // Checked on what is left, so the `_` closing `_www.a.dev_` is not an
    // underscore in the domain.
    // `www.` needs a name after it; a scheme already says it is an address.
    if !has_valid_domain(source.get(domain_start..end)?, if www { 2 } else { 1 }) {
        return None;
    }

    let mut text = source[at..end].to_string();
    if in_table {
        // The cell's own escape for a pipe.
        text = text.replace("\\|", "|");
    }
    let href = if www { format!("http://{text}") } else { text.clone() };
    Some((end, Autolink { text, href }))
}

/// An autolink starts a line, or follows whitespace, `*`, `_`, `~` or `(`.
/// A block quote's `>` and a table's `|` also start the line's content.
fn may_start_at(source: &str, at: usize, in_table: bool) -> bool {
    let before = &source[..at];
    match before.chars().next_back() {
        None => true,
        Some('*' | '_' | '~' | '(') => true,
        Some('|') => in_table,
        Some('>') => before
            .rsplit('\n')
            .next()
            .is_some_and(|line| line.chars().all(|c| c == '>' || c.is_whitespace())),
        Some(c) => c.is_whitespace(),
    }
}

/// Whether `text` starts with a valid domain: segments of alphanumerics,
/// `_` and `-` separated by periods, at least `min_segments` of them, and no
/// `_` in the last two.
fn has_valid_domain(text: &str, min_segments: usize) -> bool {
    let is_segment_char = |c: char| c.is_alphanumeric() || c == '_' || c == '-';
    let mut rest = text;
    let mut segments = 0;
    // Whether each of the last two segments holds an underscore.
    let mut underscores = [false; 2];
    loop {
        let len = rest.find(|c: char| !is_segment_char(c)).unwrap_or(rest.len());
        if len == 0 {
            break;
        }
        segments += 1;
        underscores = [underscores[1], rest[..len].contains('_')];
        // A period joins two segments; any other character ends the domain.
        match rest[len..].strip_prefix('.') {
            Some(next) => rest = next,
            None => break,
        }
    }
    segments >= min_segments && underscores == [false; 2]
}

/// GFM's "extended autolink path validation": how much of `link` is the
/// address once what trails it is taken off.
fn validated_len(link: &str) -> usize {
    let bytes = link.as_bytes();
    let open = bytes.iter().filter(|&&b| b == b'(').count();
    let mut close = bytes.iter().filter(|&&b| b == b')').count();
    let mut len = bytes.len();
    while len > 0 {
        match bytes[len - 1] {
            b'?' | b'!' | b'.' | b',' | b':' | b'*' | b'_' | b'~' | b'\'' | b'"' => len -= 1,
            // Only a `)` with no `(` of its own is outside the address.
            b')' if close > open => {
                close -= 1;
                len -= 1;
            }
            // A trailing entity reference `&name;` goes whole, any other
            // `;` alone.
            b';' => {
                let name = bytes[..len - 1].iter().rev().take_while(|b| b.is_ascii_alphanumeric()).count();
                let amp = (len - 1 - name).checked_sub(1);
                match amp {
                    Some(amp) if name > 0 && bytes[amp] == b'&' => len = amp,
                    _ => len -= 1,
                }
            }
            _ => break,
        }
    }
    len
}

#[cfg(test)]
mod tests {
    use crate::ir::{MarkdownDoc, MdBlock, MdRun};
    use crate::parse::parse_with_langs;

    fn parse(source: &str) -> MarkdownDoc {
        parse_with_langs(source, true).0
    }

    /// Every run of a document, in reading order.
    fn runs(doc: &MarkdownDoc) -> Vec<&MdRun> {
        let mut out = Vec::new();
        for block in &doc.blocks {
            match block {
                MdBlock::Heading { runs, .. } | MdBlock::Paragraph { runs } | MdBlock::Quote { runs } => {
                    out.extend(runs)
                }
                MdBlock::List { items, .. } => out.extend(items.iter().flat_map(|i| &i.runs)),
                MdBlock::Table { head, rows, .. } => {
                    out.extend(head.iter().chain(rows.iter().flatten()).flatten())
                }
                _ => {}
            }
        }
        out
    }

    /// The document's links as (words, target).
    fn links(source: &str) -> Vec<(String, String)> {
        runs(&parse(source))
            .iter()
            .filter_map(|r| r.link.clone().map(|href| (r.text.clone(), href)))
            .collect()
    }

    fn hrefs(source: &str) -> Vec<String> {
        links(source).into_iter().map(|(_, href)| href).collect()
    }

    /// The words of the whole document, links included.
    fn words(source: &str) -> String {
        runs(&parse(source)).iter().map(|r| r.text.as_str()).collect()
    }

    fn pair(text: &str, href: &str) -> (String, String) {
        (text.to_string(), href.to_string())
    }

    /// REGRESSION (#4362): only `[text](url)` and `<url>` linked, so the
    /// bare addresses in a chat message could not be pressed.
    #[test]
    fn regression_4362_bare_addresses_are_links() {
        let source = "see https://a.dev/x and http://b.dev or www.c.dev/y now";
        assert_eq!(
            links(source),
            [
                pair("https://a.dev/x", "https://a.dev/x"),
                pair("http://b.dev", "http://b.dev"),
                pair("www.c.dev/y", "http://www.c.dev/y"),
            ]
        );
        assert_eq!(words(source), source, "the words are unchanged");
        assert_eq!(hrefs("HTTPS://A.DEV"), ["HTTPS://A.DEV"]);
    }

    /// The GFM spec's examples for trailing punctuation, parentheses,
    /// entity references and `<`.
    #[test]
    fn the_gfm_spec_examples_end_where_the_spec_says() {
        let google = "http://www.google.com/search?q=";
        for (source, expected) in [
            ("Visit www.commonmark.org.", "http://www.commonmark.org".to_string()),
            ("Visit www.commonmark.org/a.b.", "http://www.commonmark.org/a.b".to_string()),
            ("www.google.com/search?q=Markup+(business)", format!("{google}Markup+(business)")),
            ("www.google.com/search?q=Markup+(business)))", format!("{google}Markup+(business)")),
            ("(www.google.com/search?q=Markup+(business))", format!("{google}Markup+(business)")),
            ("(www.google.com/search?q=Markup+(business)", format!("{google}Markup+(business)")),
            ("www.google.com/search?q=(business))+ok", format!("{google}(business))+ok")),
            ("www.google.com/search?q=commonmark&hl=en", format!("{google}commonmark&hl=en")),
            ("www.google.com/search?q=commonmark&hl;", format!("{google}commonmark")),
            ("www.commonmark.org/he<lp", "http://www.commonmark.org/he".to_string()),
            (
                "(Visit https://encrypted.google.com/search?q=Markup+(business))",
                "https://encrypted.google.com/search?q=Markup+(business)".to_string(),
            ),
        ] {
            assert_eq!(hrefs(source), [expected], "{source}");
        }
        for punct in ["?", "!", ".", ",", ":", "*", "_", "~", ").", "...)"] {
            assert_eq!(hrefs(&format!("at https://a.dev/p{punct} then")), ["https://a.dev/p"], "{punct}");
        }
        assert_eq!(words("www.google.com/search?q=commonmark&hl;"), "www.google.com/search?q=commonmark&hl;");
    }

    #[test]
    fn a_www_domain_needs_a_name_and_no_domain_ends_in_underscored_segments() {
        for source in ["www.", "www. next", "http://", "http://.", "http://[::1]", "www.a_b.com", "www.a.b_c", "http://a_b.dev"] {
            assert!(hrefs(source).is_empty(), "{source}");
        }
        assert_eq!(hrefs("www._x.yy.zz"), ["http://www._x.yy.zz"]);
        assert_eq!(hrefs("http://127.0.0.1:8080/x"), ["http://127.0.0.1:8080/x"]);
        assert_eq!(hrefs("www.bücher.example"), ["http://www.bücher.example"]);
    }

    /// Where GitHub and the spec's text differ, GitHub wins.
    #[test]
    fn regression_4362_localhost_links_and_quotes_stay_out_as_on_github() {
        assert_eq!(hrefs("run http://localhost:3000/x."), ["http://localhost:3000/x"]);
        assert_eq!(hrefs("https://devbox"), ["https://devbox"]);
        for tail in ["\"", "'", ";", "\".", ";)", "&amp;;"] {
            assert_eq!(hrefs(&format!("say (go to https://a.dev/p{tail} then")), ["https://a.dev/p"], "{tail}");
        }
    }

    #[test]
    fn an_address_starts_only_after_a_boundary() {
        for source in ["xhttps://a.dev", "a.www.b.dev", "\"https://a.dev\"", "[https://a.dev", "=www.a.dev"] {
            assert!(hrefs(source).is_empty(), "{source}");
        }
        for source in [
            "*www.a.dev*",
            "_www.a.dev_",
            "~~www.a.dev~~",
            "**www.a.dev**",
            "(www.a.dev)",
            ">www.a.dev",
            "> text\n>www.a.dev",
            "text\nwww.a.dev",
            "# www.a.dev",
            "- www.a.dev",
        ] {
            assert_eq!(hrefs(source), ["http://www.a.dev"], "{source}");
        }
    }

    #[test]
    fn emphasis_around_an_address_still_applies() {
        let doc = parse("**see https://a.dev/x** and _www.b.dev_");
        let linked: Vec<_> = runs(&doc).into_iter().filter(|r| r.link.is_some()).collect();
        assert!(linked[0].bold && !linked[0].italic);
        assert!(linked[1].italic && !linked[1].bold);
    }

    /// Underscores and asterisks inside an address are part of it, though
    /// CommonMark alone reads these as emphasis.
    #[test]
    fn emphasis_characters_inside_an_address_stay_in_it() {
        for url in [
            "https://github.com/o/r/blob/main/__init__.py",
            "https://a.dev/_next_/static",
            "https://a.dev/*glob*/x",
            "https://a.dev/~~old~~/x",
        ] {
            assert_eq!(links(&format!("open {url} now")), [pair(url, url)]);
        }
    }

    #[test]
    fn addresses_in_code_are_left_alone() {
        for source in [
            "`https://a.dev`",
            "run `curl www.a.dev` first",
            "```\nhttps://a.dev\n```",
            "    www.a.dev",
            "- item\n\n  ```\n  http://a.dev\n  ```",
        ] {
            assert!(hrefs(source).is_empty(), "{source}");
        }
        let (doc, _) = parse_with_langs("```\n(www.a.dev)\n```", true);
        assert!(matches!(&doc.blocks[0], MdBlock::CodeBlock { text } if text == "(www.a.dev)"));
        // A backtick inside an address belongs to it: the text after it
        // keeps every character.
        assert_eq!(words("www.a.dev/` x https://b.dev `"), "www.a.dev/` x https://b.dev `");
    }

    #[test]
    fn written_links_are_unchanged() {
        assert_eq!(links("[the docs](https://a.dev/x)"), [pair("the docs", "https://a.dev/x")]);
        assert_eq!(links("[www.a.dev](https://b.dev)"), [pair("www.a.dev", "https://b.dev")]);
        assert_eq!(links("[see http://a.dev now](https://b.dev)"), [pair("see http://a.dev now", "https://b.dev")]);
        assert_eq!(links("<https://a.dev/x.>"), [pair("https://a.dev/x.", "https://a.dev/x.")]);
        assert_eq!(links("[d][r]\n\n[r]: https://a.dev"), [pair("d", "https://a.dev")]);
        assert!(hrefs("![https://a.dev](https://b.dev/i.png)").is_empty());
    }

    #[test]
    fn addresses_in_table_cells_end_at_the_cell() {
        let source = "|a|b|\n|-|-|\n|www.a.dev|https://b.dev/x\\|y|";
        assert_eq!(
            links(source),
            [pair("www.a.dev", "http://www.a.dev"), pair("https://b.dev/x|y", "https://b.dev/x|y")]
        );
    }

    #[test]
    fn turned_off_addresses_stay_plain() {
        let (doc, _) = parse_with_langs("see https://a.dev and www.b.dev, [c](https://c.dev)", false);
        let linked: Vec<_> = runs(&doc).into_iter().filter_map(|r| r.link.as_deref()).collect();
        assert_eq!(linked, ["https://c.dev"]);
    }

    /// The placeholder code points are private use: a source that has one
    /// is left as written.
    #[test]
    fn a_source_using_a_placeholder_code_point_is_left_as_written() {
        let source = "\u{F0000} https://a.dev";
        assert_eq!(words(source), source);
        assert!(hrefs(source).is_empty());
    }
}
