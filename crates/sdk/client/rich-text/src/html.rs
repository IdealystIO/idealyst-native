//! Pasted HTML as Markdown, for Markdown mode: what a browser, a word
//! processor or another app puts on the clipboard as `text/html` (or
//! `public.html`, or Android's HTML clip text) becomes the Markdown that
//! writes the same formatting, so a pasted bold word stays bold.
//!
//! A small tolerant reader, not a browser: it knows the tags that map onto
//! what the editor shows (bold, italic, strikethrough, code, links,
//! headings, lists, task boxes, quotes, code blocks, line breaks) and the
//! inline styles word processors write instead of tags (`font-weight`,
//! `font-style`, `text-decoration`). Anything else contributes its text.
//! Characters Markdown would read as markup are escaped, so pasted prose
//! stays the prose it was.

/// The Markdown for `html`.
pub fn html_to_markdown(html: &str) -> String {
    let mut w = Writer::default();
    for tok in tokenize(html) {
        w.token(tok);
    }
    w.finish()
}

#[derive(Debug, PartialEq)]
enum Tok {
    Start { name: String, attrs: Vec<(String, String)>, self_closing: bool },
    End(String),
    Text(String),
}

fn tokenize(html: &str) -> Vec<Tok> {
    let mut out = Vec::new();
    let mut rest = html;
    let mut skip_until: Option<String> = None;
    while !rest.is_empty() {
        if let Some(lt) = rest.find('<') {
            if lt > 0 {
                if skip_until.is_none() {
                    out.push(Tok::Text(decode_entities(&rest[..lt])));
                }
                rest = &rest[lt..];
                continue;
            }
            if rest.starts_with("<!--") {
                rest = rest.find("-->").map_or("", |e| &rest[e + 3..]);
                continue;
            }
            if rest.starts_with("<!") || rest.starts_with("<?") {
                rest = rest.find('>').map_or("", |e| &rest[e + 1..]);
                continue;
            }
            let Some(gt) = tag_end(rest) else {
                out.push(Tok::Text(decode_entities(rest)));
                break;
            };
            let inner = &rest[1..gt];
            rest = &rest[gt + 1..];
            if let Some(name) = inner.strip_prefix('/') {
                let name = name.trim().to_ascii_lowercase();
                if skip_until.as_deref() == Some(name.as_str()) {
                    skip_until = None;
                    continue;
                }
                if skip_until.is_none() {
                    out.push(Tok::End(name));
                }
                continue;
            }
            if skip_until.is_some() {
                continue;
            }
            let self_closing = inner.trim_end().ends_with('/');
            let inner = inner.trim_end().trim_end_matches('/');
            let name_end = inner.find(|c: char| c.is_whitespace()).unwrap_or(inner.len());
            let name = inner[..name_end].to_ascii_lowercase();
            if matches!(name.as_str(), "style" | "script" | "head" | "title") && !self_closing {
                skip_until = Some(name);
                continue;
            }
            out.push(Tok::Start { attrs: attrs(&inner[name_end..]), name, self_closing });
        } else {
            if skip_until.is_none() {
                out.push(Tok::Text(decode_entities(rest)));
            }
            break;
        }
    }
    out
}

/// The `>` closing the tag `s` opens, outside quoted attribute values.
fn tag_end(s: &str) -> Option<usize> {
    let mut quote: Option<char> = None;
    for (i, c) in s.char_indices().skip(1) {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, '>') => return Some(i),
            _ => {}
        }
    }
    None
}

fn attrs(s: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut rest = s.trim_start();
    while !rest.is_empty() {
        let name_end = rest.find(|c: char| c == '=' || c.is_whitespace()).unwrap_or(rest.len());
        let name = rest[..name_end].to_ascii_lowercase();
        rest = rest[name_end..].trim_start();
        let mut value = String::new();
        if let Some(r) = rest.strip_prefix('=') {
            let r = r.trim_start();
            if let Some(q) = r.chars().next().filter(|c| *c == '"' || *c == '\'') {
                let body = &r[1..];
                let end = body.find(q).unwrap_or(body.len());
                value = decode_entities(&body[..end]);
                rest = body.get(end + 1..).unwrap_or("");
            } else {
                let end = r.find(char::is_whitespace).unwrap_or(r.len());
                value = decode_entities(&r[..end]);
                rest = &r[end..];
            }
        }
        if !name.is_empty() {
            out.push((name, value));
        }
        rest = rest.trim_start();
    }
    out
}

fn decode_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_owned();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        rest = &rest[amp..];
        let Some(semi) = rest[..rest.len().min(12)].find(';') else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let name = &rest[1..semi];
        let ch = match name {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some(' '),
            n if n.starts_with("#x") || n.starts_with("#X") => u32::from_str_radix(&n[2..], 16).ok().and_then(char::from_u32),
            n if n.starts_with('#') => n[1..].parse().ok().and_then(char::from_u32),
            _ => None,
        };
        match ch {
            Some(c) => {
                out.push(if c == '\u{a0}' { ' ' } else { c });
                rest = &rest[semi + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out.replace('\u{a0}', " ")
}

/// An open inline element and what closes it.
struct Inline {
    tag: String,
    close: String,
    /// Its opening delimiter has not been written: nothing visible came yet.
    pending: Option<String>,
}

#[derive(Default)]
struct Writer {
    out: String,
    inline: Vec<Inline>,
    lists: Vec<(bool, u64)>,
    quote: usize,
    pre: usize,
    /// The line has no text yet (its prefix is not written).
    line_start: bool,
    /// A list item was opened and its marker is due on the next text.
    item_marker: Option<String>,
    href: Vec<Option<String>>,
}

impl Writer {
    fn token(&mut self, t: Tok) {
        match t {
            Tok::Text(text) => self.text(&text),
            Tok::Start { name, attrs, self_closing } => {
                self.start(&name, &attrs);
                if self_closing {
                    self.end(&name);
                }
            }
            Tok::End(name) => self.end(&name),
        }
    }

    fn attr<'a>(attrs: &'a [(String, String)], name: &str) -> Option<&'a str> {
        attrs.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str())
    }

    /// The marks a `style` attribute asks for: (bold, italic, strike).
    fn style_marks(style: &str) -> (Option<bool>, bool, bool) {
        let s = style.to_ascii_lowercase().replace(' ', "");
        let bold = if s.contains("font-weight:bold") || s.contains("font-weight:700") || s.contains("font-weight:600") || s.contains("font-weight:800") || s.contains("font-weight:900") {
            Some(true)
        } else if s.contains("font-weight:normal") || s.contains("font-weight:400") {
            Some(false)
        } else {
            None
        };
        (bold, s.contains("font-style:italic"), s.contains("line-through"))
    }

    fn open_inline(&mut self, tag: &str, open: &str, close: &str) {
        self.inline.push(Inline { tag: tag.to_owned(), close: close.to_owned(), pending: Some(open.to_owned()) });
    }

    fn start(&mut self, name: &str, attrs: &[(String, String)]) {
        let style = Self::attr(attrs, "style").unwrap_or("");
        let (style_bold, style_italic, style_strike) = Self::style_marks(style);
        match name {
            "b" | "strong" if style_bold != Some(false) => self.open_inline(name, "**", "**"),
            "i" | "em" => self.open_inline(name, "_", "_"),
            "s" | "del" | "strike" => self.open_inline(name, "~~", "~~"),
            "code" if self.pre == 0 => self.open_inline(name, "`", "`"),
            "a" => {
                let href = Self::attr(attrs, "href").map(str::to_owned);
                if href.is_some() {
                    self.open_inline(name, "[", "]");
                }
                self.href.push(href);
            }
            "span" if style_bold == Some(true) || style_italic || style_strike => {
                let mut open = String::new();
                if style_bold == Some(true) {
                    open.push_str("**");
                }
                if style_italic {
                    open.push('_');
                }
                if style_strike {
                    open.push_str("~~");
                }
                let close: String = open.chars().rev().collect();
                self.open_inline(name, &open, &close);
            }
            "br" => self.newline(),
            "img" => {
                let alt = Self::attr(attrs, "alt").unwrap_or("");
                if let Some(src) = Self::attr(attrs, "src") {
                    self.write_inline(&format!("![{}]({})", escape(alt), src));
                }
            }
            "input" if Self::attr(attrs, "type") == Some("checkbox") => {
                let checked = attrs.iter().any(|(n, _)| n == "checked");
                if let Some(m) = self.item_marker.as_mut() {
                    m.push_str(if checked { "[x] " } else { "[ ] " });
                }
            }
            "p" | "div" | "section" | "article" | "header" | "footer" | "table" | "tr" => self.block(),
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                self.block();
                let level = name[1..].parse::<usize>().unwrap_or(1);
                self.item_marker = Some(format!("{} ", "#".repeat(level)));
            }
            "blockquote" => {
                self.block();
                self.quote += 1;
            }
            "pre" => {
                self.block();
                self.write_prefix();
                self.out.push_str("```\n");
                self.pre += 1;
                self.line_start = true;
            }
            "ul" | "ol" => {
                if self.lists.is_empty() {
                    self.block();
                } else {
                    self.ensure_newline();
                }
                let start = Self::attr(attrs, "start").and_then(|s| s.parse().ok()).unwrap_or(1);
                self.lists.push((name == "ol", start));
            }
            "li" => {
                self.ensure_newline();
                let marker = match self.lists.last_mut() {
                    Some((true, n)) => {
                        let m = format!("{n}. ");
                        *n += 1;
                        m
                    }
                    _ => "- ".to_owned(),
                };
                self.item_marker = Some(marker);
            }
            _ => {}
        }
    }

    fn end(&mut self, name: &str) {
        match name {
            "b" | "strong" | "i" | "em" | "s" | "del" | "strike" | "code" | "span" | "a" => {
                if name == "a" {
                    let href = self.href.pop().flatten();
                    if let Some(href) = href {
                        if self.close_inline("a") {
                            let dest = if href.contains([' ', '(', ')']) { format!("<{href}>") } else { href };
                            self.out.push_str(&format!("({dest})"));
                        }
                    }
                    return;
                }
                self.close_inline(name);
            }
            "p" | "div" | "section" | "article" | "header" | "footer" | "table" | "tr" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                self.item_marker = None;
                self.ensure_newline();
            }
            "blockquote" => {
                self.ensure_newline();
                self.quote = self.quote.saturating_sub(1);
            }
            "pre" => {
                self.pre = self.pre.saturating_sub(1);
                self.ensure_newline();
                self.write_prefix();
                self.out.push_str("```\n");
                self.line_start = true;
            }
            "ul" | "ol" => {
                self.lists.pop();
                self.ensure_newline();
            }
            "li" => {
                self.item_marker = None;
                self.ensure_newline();
            }
            _ => {}
        }
    }

    /// Close the innermost open `tag`. `false` when it wrote nothing (it
    /// held no text: its delimiters are dropped).
    fn close_inline(&mut self, tag: &str) -> bool {
        let Some(at) = self.inline.iter().rposition(|i| i.tag == tag) else { return false };
        let i = self.inline.remove(at);
        if i.pending.is_some() {
            return false;
        }
        // A delimiter closes against the text, not after its trailing
        // spaces (`**word** `, not `**word **`).
        let trimmed = self.out.trim_end_matches(' ').len();
        let spaces = self.out.len() - trimmed;
        self.out.truncate(trimmed);
        self.out.push_str(&i.close);
        self.out.push_str(&" ".repeat(spaces));
        true
    }

    fn block(&mut self) {
        if self.out.trim().is_empty() {
            self.out.clear();
            self.line_start = true;
            return;
        }
        self.ensure_newline();
        if self.lists.is_empty() && !self.out.ends_with("\n\n") {
            self.write_prefix_bare();
            self.out.push('\n');
        }
        self.line_start = true;
    }

    fn ensure_newline(&mut self) {
        let trimmed = self.out.trim_end_matches(' ').len();
        self.out.truncate(trimmed);
        if !self.out.is_empty() && !self.out.ends_with('\n') {
            self.out.push('\n');
        }
        self.line_start = true;
    }

    fn newline(&mut self) {
        let trimmed = self.out.trim_end_matches(' ').len();
        self.out.truncate(trimmed);
        self.out.push('\n');
        self.line_start = true;
    }

    /// The quote markers alone (for a blank line inside a quote).
    fn write_prefix_bare(&mut self) {
        if self.quote > 0 {
            self.out.push_str(&">".repeat(self.quote));
        }
    }

    /// A new line's prefix: quote markers, list indentation, and a due
    /// item or heading marker.
    fn write_prefix(&mut self) {
        if !self.line_start {
            return;
        }
        self.line_start = false;
        if self.quote > 0 {
            self.out.push_str(&"> ".repeat(self.quote));
        }
        if self.lists.len() > 1 {
            self.out.push_str(&"  ".repeat(self.lists.len() - 1));
        }
        if let Some(m) = self.item_marker.take() {
            self.out.push_str(&m);
        } else if !self.lists.is_empty() {
            self.out.push_str("  ");
        }
    }

    fn write_inline(&mut self, s: &str) {
        self.write_prefix();
        for i in self.inline.iter_mut() {
            if let Some(open) = i.pending.take() {
                self.out.push_str(&open);
            }
        }
        self.out.push_str(s);
    }

    fn text(&mut self, text: &str) {
        if self.pre > 0 {
            for (n, line) in text.split('\n').enumerate() {
                if n > 0 {
                    self.out.push('\n');
                    self.line_start = true;
                }
                if !line.is_empty() {
                    self.write_prefix();
                    self.out.push_str(line);
                }
            }
            return;
        }
        let mut collapsed = String::with_capacity(text.len());
        let mut space = false;
        for c in text.chars() {
            if c.is_whitespace() {
                space = true;
            } else {
                if space {
                    collapsed.push(' ');
                }
                space = false;
                collapsed.push(c);
            }
        }
        if space {
            collapsed.push(' ');
        }
        if collapsed.is_empty() {
            return;
        }
        if collapsed.trim().is_empty() {
            // Whitespace between elements: one space, never at a line start.
            if !self.line_start && !self.out.ends_with(' ') && !self.out.ends_with('\n') {
                self.out.push(' ');
            }
            return;
        }
        let in_code = self.inline.iter().any(|i| i.tag == "code");
        let body = if self.line_start { collapsed.trim_start() } else { &collapsed };
        // Leading space goes before any pending opening delimiter.
        let (lead, body) = match body.strip_prefix(' ') {
            Some(b) => (" ", b),
            None => ("", body),
        };
        if !lead.is_empty() && !self.out.ends_with(' ') && !self.line_start {
            self.out.push(' ');
        }
        let body = if in_code { body.to_owned() } else { escape(body) };
        self.write_inline(&body);
    }

    fn finish(mut self) -> String {
        while let Some(i) = self.inline.pop() {
            if i.pending.is_none() {
                self.out.push_str(&i.close);
            }
        }
        let t = self.out.trim_matches('\n').trim_end();
        t.to_owned()
    }
}

/// `s` with the characters Markdown would read as markup escaped.
fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(c, '\\' | '*' | '_' | '`' | '[' | ']') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::html_to_markdown as md;

    #[test]
    fn inline_formatting_becomes_delimiters() {
        assert_eq!(md("<p>a <b>bold</b>, <em>it</em>, <s>gone</s> and <code>x()</code></p>"), "a **bold**, _it_, ~~gone~~ and `x()`");
    }

    #[test]
    fn delimiters_hug_the_text_and_empty_ones_drop() {
        assert_eq!(md("a<b> word </b>b"), "a **word** b");
        assert_eq!(md("a<b> </b>b"), "a b");
    }

    #[test]
    fn links_and_images() {
        assert_eq!(md(r#"see <a href="https://e.com/x">the docs</a>"#), "see [the docs](https://e.com/x)");
        assert_eq!(md(r#"<a href="https://e.com/a b">x</a>"#), "[x](<https://e.com/a b>)");
        assert_eq!(md(r#"<img src="i.png" alt="pic">"#), "![pic](i.png)");
    }

    #[test]
    fn blocks_become_lines() {
        let html = "<h2>Plan</h2><p>First</p><ul><li>one</li><li>two<ul><li>deep</li></ul></li></ul><ol start=3><li>c</li></ol>";
        assert_eq!(md(html), "## Plan\n\nFirst\n\n- one\n- two\n  - deep\n\n3. c");
    }

    #[test]
    fn task_boxes_quotes_and_code_blocks() {
        assert_eq!(md(r#"<ul><li><input type="checkbox" checked> done</li><li><input type="checkbox">todo</li></ul>"#), "- [x] done\n- [ ] todo");
        assert_eq!(md("<blockquote><p>said</p><p>again</p></blockquote>"), "> said\n>\n> again");
        assert_eq!(md("<pre><code>let x = 1;\nx * 2</code></pre>"), "```\nlet x = 1;\nx * 2\n```");
    }

    /// Google Docs wraps the whole copy in a `<b>` with normal weight and
    /// marks formatting with inline styles.
    #[test]
    fn word_processor_styles_count_as_marks() {
        let html = r#"<meta charset="utf-8"><b style="font-weight:normal;" id="docs-internal-guid-1"><span style="font-weight:700">Bold</span><span style="font-weight:400"> and </span><span style="font-style:italic">slanted</span></b>"#;
        assert_eq!(md(html), "**Bold** and _slanted_");
    }

    #[test]
    fn prose_that_looks_like_markup_is_escaped() {
        assert_eq!(md("<p>2*3 = 6_ok [x]</p>"), r"2\*3 = 6\_ok \[x\]");
        assert_eq!(md("<code>a*b</code>"), "`a*b`", "not inside code");
    }

    #[test]
    fn entities_breaks_and_noise() {
        assert_eq!(md("a&amp;b&nbsp;c&#8212;d<br>e"), "a&b c\u{2014}d\ne");
        assert_eq!(md("<style>p{color:red}</style><!-- x --><p>kept</p><script>alert(1)</script>"), "kept");
    }
}
