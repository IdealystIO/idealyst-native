//! The app's own `<head>` content (from its `index.html`) carried into
//! every server-rendered document.
//!
//! The dev server and the client-only web build serve the project's
//! `index.html`, so whatever its `<head>` holds (a `<style>` block with
//! page-level CSS such as `color-scheme` or font smoothing, extra
//! `<meta>`/`<link>` tags, analytics) applies there. A server-rendered or
//! statically exported page is written by [`render_document_with`]
//! instead, so without this the same app looks different once exported.
//!
//! **The de-duplication rule.** The document writer owns some head
//! elements; for those, the page's own value wins and the app head only
//! fills in what the page does not set:
//!
//! - `<meta charset>` is always the writer's (documents are UTF-8).
//! - `<meta name="viewport">` is the app's when it has one (the writer then
//!   omits its default), so a page scales as the dev document does.
//! - `<title>`, and every `<meta name=…>`/`<meta property=…>` and
//!   `<link rel="canonical">` the writer emits for this page from its
//!   [`PageMetadata`](runtime_shared::PageMetadata) (description, `og:*`,
//!   `twitter:*`, robots), drop the app's element with the same key. An
//!   app `<title>` stays on pages whose metadata sets none.
//! - A `<script>` that loads the web bundle (its `src` or body names
//!   `pkg/`) is dropped: the writer boots the bundle itself, or
//!   deliberately doesn't for a static page.
//! - Comments are dropped. Everything else is kept verbatim, in order.
//!
//! The kept elements go right after charset/viewport, before the
//! framework's preloads and stylesheets: the position they have in the
//! dev document, where the runtime appends its styles after the
//! `index.html` head. Equal-specificity rules therefore resolve the same
//! way in both.
//!
//! [`render_document_with`]: crate::render_document_with

/// The inner HTML of `index_html`'s `<head>` element, or `""` when it
/// has none. Hand the result to [`install_app_head`](crate::install_app_head)
/// or [`DocumentOptions::app_head`](crate::DocumentOptions::app_head).
pub fn head_inner(index_html: &str) -> &str {
    let lower = index_html.to_ascii_lowercase();
    let mut from = 0;
    let open_end = loop {
        let Some(at) = lower[from..].find("<head").map(|i| i + from) else {
            return "";
        };
        let after = at + "<head".len();
        // `<head>` or `<head attr…>`, never `<header>`.
        match lower.as_bytes().get(after) {
            Some(b'>') => break after + 1,
            Some(c) if c.is_ascii_whitespace() => match tag_end(index_html, after) {
                Some(end) => break end,
                None => return "",
            },
            _ => from = after,
        }
    };
    let close = lower[open_end..].find("</head").map(|i| i + open_end).unwrap_or(index_html.len());
    &index_html[open_end..close]
}

/// One top-level element of a head, as written in the source.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct HeadElement<'a> {
    /// The element's source text, start tag through end tag.
    pub html: &'a str,
    /// Lowercased tag name.
    pub name: String,
    /// The start tag's text (attributes included).
    start_tag: &'a str,
    /// Text between the start and end tags (`""` for void elements).
    body: &'a str,
}

impl HeadElement<'_> {
    /// The value of attribute `attr` (ASCII case-insensitive name), if set.
    pub fn attr(&self, attr: &str) -> Option<String> {
        attribute(self.start_tag, attr)
    }

    /// The key the de-duplication rule matches this element on, when it
    /// is one the document writer may also emit (see the module docs).
    pub fn writer_key(&self) -> Option<WriterKey> {
        match self.name.as_str() {
            "title" => Some(WriterKey::Title),
            "meta" => {
                if self.attr("charset").is_some() {
                    return Some(WriterKey::Charset);
                }
                if let Some(name) = self.attr("name") {
                    let name = name.to_ascii_lowercase();
                    return Some(if name == "viewport" { WriterKey::Viewport } else { WriterKey::MetaName(name) });
                }
                self.attr("property").map(|p| WriterKey::MetaProperty(p.to_ascii_lowercase()))
            }
            "link" => self
                .attr("rel")
                .filter(|rel| rel.split_ascii_whitespace().any(|r| r.eq_ignore_ascii_case("canonical")))
                .map(|_| WriterKey::Canonical),
            _ => None,
        }
    }

    /// Whether this is a `<script>` that loads the web bundle.
    pub fn is_bundle_script(&self) -> bool {
        self.name == "script" && (self.attr("src").is_some_and(|s| s.contains("pkg/")) || self.body.contains("pkg/"))
    }
}

/// What the document writer may write that an app head element can
/// duplicate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum WriterKey {
    Charset,
    Viewport,
    Title,
    MetaName(String),
    MetaProperty(String),
    Canonical,
}

/// Split `head` (a head's inner HTML) into its top-level elements,
/// skipping whitespace, comments and stray text.
pub(crate) fn elements(head: &str) -> Vec<HeadElement<'_>> {
    let lower = head.to_ascii_lowercase();
    let bytes = head.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'<' {
            i += 1;
            continue;
        }
        if lower[i..].starts_with("<!--") {
            i = lower[i..].find("-->").map(|e| i + e + 3).unwrap_or(bytes.len());
            continue;
        }
        let name_start = i + 1;
        let name_end = bytes[name_start..]
            .iter()
            .position(|c| !(c.is_ascii_alphanumeric() || *c == b'-'))
            .map(|p| name_start + p)
            .unwrap_or(bytes.len());
        if name_end == name_start {
            // `</…>`, `<!doctype>` or a stray `<`: not an element start.
            i = lower[i..].find('>').map(|e| i + e + 1).unwrap_or(bytes.len());
            continue;
        }
        let name = lower[name_start..name_end].to_string();
        let Some(start_end) = tag_end(head, name_end) else { break };
        let start_tag = &head[i..start_end];
        let self_closed = start_tag.ends_with("/>");
        let (body, end) = if self_closed || !has_end_tag(&name) {
            ("", start_end)
        } else {
            let close = format!("</{name}");
            match lower[start_end..].find(&close).map(|c| start_end + c) {
                Some(c) => (&head[start_end..c], tag_end(head, c + close.len()).unwrap_or(head.len())),
                None => (&head[start_end..], head.len()),
            }
        };
        out.push(HeadElement { html: &head[i..end], name, start_tag, body });
        i = end;
    }
    out
}

/// Whether an element named `name` has an end tag: the head's void
/// elements don't. Anything else is read to its first `</name`: the
/// elements a head holds (`style`, `script`, `title`, `noscript`,
/// `template`) don't nest an element of their own name.
fn has_end_tag(name: &str) -> bool {
    !matches!(name, "meta" | "link" | "base")
}

/// The index just past the `>` that closes the tag whose attributes
/// start at `from`, skipping `>` inside quoted values.
fn tag_end(html: &str, from: usize) -> Option<usize> {
    let mut quote: Option<u8> = None;
    for (offset, c) in html.as_bytes()[from..].iter().enumerate() {
        match (quote, *c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, b'"' | b'\'') => quote = Some(*c),
            (None, b'>') => return Some(from + offset + 1),
            _ => {}
        }
    }
    None
}

/// Attribute `attr`'s value in `start_tag` (`<meta name="x" …>`):
/// quoted or bare; `Some("")` for a bare boolean attribute.
fn attribute(start_tag: &str, attr: &str) -> Option<String> {
    let bytes = start_tag.as_bytes();
    // Skip `<name`.
    let mut i = bytes.iter().position(|c| c.is_ascii_whitespace() || *c == b'>' || *c == b'/')?;
    loop {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b'/') {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] == b'>' {
            return None;
        }
        let key_start = i;
        while i < bytes.len() && !(bytes[i].is_ascii_whitespace() || matches!(bytes[i], b'=' | b'>' | b'/')) {
            i += 1;
        }
        let key = &start_tag[key_start..i];
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let value = if i < bytes.len() && bytes[i] == b'=' {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            match bytes.get(i) {
                Some(q @ (b'"' | b'\'')) => {
                    let end = bytes[i + 1..].iter().position(|c| c == q).map(|p| i + 1 + p).unwrap_or(bytes.len());
                    let v = &start_tag[i + 1..end];
                    i = (end + 1).min(bytes.len());
                    v
                }
                _ => {
                    let start = i;
                    while i < bytes.len() && !(bytes[i].is_ascii_whitespace() || bytes[i] == b'>') {
                        i += 1;
                    }
                    &start_tag[start..i]
                }
            }
        } else {
            ""
        };
        if key.eq_ignore_ascii_case(attr) {
            return Some(value.to_string());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn head_inner_finds_head_not_header() {
        let html = "<html><HEAD lang=x><style>a{}</style></HEAD><body><header>x</header></body></html>";
        assert_eq!(head_inner(html), "<style>a{}</style>");
        assert_eq!(head_inner("<body><header></header></body>"), "");
    }

    #[test]
    fn elements_split_void_raw_and_comments() {
        let head = r#"
            <!-- note -->
            <meta charset="utf-8" />
            <meta name=description content='a > b'>
            <style>body > p { color: red }</style>
            <script type="module">import init from "/pkg/app.js"; init();</script>
            <link rel="canonical stylesheet" href="/x">
        "#;
        let els = elements(head);
        let names: Vec<_> = els.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["meta", "meta", "style", "script", "link"]);
        assert_eq!(els[0].writer_key(), Some(WriterKey::Charset));
        assert_eq!(els[1].writer_key(), Some(WriterKey::MetaName("description".into())));
        assert_eq!(els[1].attr("content").as_deref(), Some("a > b"));
        assert_eq!(els[2].html, "<style>body > p { color: red }</style>");
        assert!(els[3].is_bundle_script());
        assert_eq!(els[4].writer_key(), Some(WriterKey::Canonical));
    }
}
