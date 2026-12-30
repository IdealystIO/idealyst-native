//! A server-rendered page as text without class names.
//!
//! The SSR backend writes a style as a class whose name is a hash, and the
//! class's rules into the page's `<head>`. A component moved to another
//! sheet can keep its look and still get other class names, so comparing
//! HTML says nothing. [`snapshot`] writes the node tree one node per line
//! and puts under each node the text of every rule that applies to it: the
//! base rule, the states (`:hover`) and the breakpoints (`@media`).
//!
//! Two pages with equal snapshots have the same nodes, attributes, text and
//! rules. Rules are printed in the order of the page's CSS, because that
//! order decides which of two equal selectors wins.
//!
//! Two things that change nothing on screen are left out, because a rewrite
//! may add or drop them: a rule with no declarations, and a `<div>` whose
//! only attribute is `style="display: contents"` (the anchor a live branch
//! hangs from; it has no box). The anchor's children are printed in its
//! place.
//!
//! A class no rule names is printed as it is: it may be a hook something
//! else reads. Token values stay `var(--name)`, so one theme is enough.

use backend_ssr::RenderedPage;

/// The page's nodes, each followed by the rules that apply to it.
///
/// ```ignore
/// let page = backend_ssr::newcore::render_path("/", || ui! { Card { text { "Hi" } } });
/// goldens.check_text("card.txt", &ssr_snapshot::snapshot(&page));
/// ```
pub fn snapshot(page: &RenderedPage) -> String {
    snapshot_parts(&page.html, &page.head_css)
}

/// [`snapshot`] over a page's body HTML and its CSS.
pub fn snapshot_parts(html: &str, css: &str) -> String {
    let rules = parse_css(css);
    let mut out = String::new();
    // Whether each open tag was printed: an anchor's is not, and doesn't
    // indent its children.
    let mut open_tags: Vec<bool> = Vec::new();
    let mut rest = html;
    while !rest.is_empty() {
        let indent = "  ".repeat(open_tags.iter().filter(|printed| **printed).count());
        if let Some(close) = rest.strip_prefix("</") {
            open_tags.pop().expect("a closing tag has an opening one");
            rest = &close[close.find('>').expect("a closing tag ends") + 1..];
        } else if let Some(open) = rest.strip_prefix('<') {
            let end = tag_end(open);
            let tag = &open[..end];
            rest = &open[end + 1..];
            let name = tag.split(' ').next().unwrap_or(tag);
            let printed = tag != ANCHOR;
            if printed {
                write_node(&mut out, &indent, name, tag, &rules);
            }
            if !VOID.contains(&name) {
                open_tags.push(printed);
            }
        } else {
            let end = rest.find('<').unwrap_or(rest.len());
            out.push_str(&format!("{indent}{:?}\n", &rest[..end]));
            rest = &rest[end..];
        }
    }
    assert!(open_tags.is_empty(), "every node is closed");
    out
}

/// The tag of an element with no box and nothing else on it.
const ANCHOR: &str = "div style=\"display: contents\"";

/// The elements the SSR serializer writes without a closing tag.
const VOID: [&str; 6] = ["img", "input", "br", "hr", "meta", "link"];

/// Where the tag that starts `open` ends: the first `>` outside a quoted
/// attribute value.
fn tag_end(open: &str) -> usize {
    let mut quoted = false;
    open.find(|c| {
        if c == '"' {
            quoted = !quoted;
        }
        c == '>' && !quoted
    })
    .expect("an opening tag ends")
}

fn write_node(out: &mut String, indent: &str, name: &str, tag: &str, rules: &[Rule]) {
    let (class, others) = attributes(&tag[name.len()..]);
    let classes: Vec<&str> = class.split_whitespace().collect();
    out.push_str(&format!("{indent}<{name}{others}"));
    let unruled: Vec<&str> = classes.iter().copied().filter(|c| !rules.iter().any(|r| r.names(c))).collect();
    if !unruled.is_empty() {
        out.push_str(&format!(" class=\"{}\"", unruled.join(" ")));
    }
    out.push_str(">\n");
    for rule in rules.iter().filter(|r| !r.body.is_empty() && classes.iter().any(|c| r.names(c))) {
        let selector = classes.iter().fold(rule.selector.clone(), |s, c| replace_class(&s, c));
        let at = rule.at.as_ref().map(|at| format!("{at} ")).unwrap_or_default();
        out.push_str(&format!("{indent}  | {at}{selector} {{ {} }}\n", rule.body));
    }
}

/// A tag's `class` value, and its other attributes as written.
fn attributes(tail: &str) -> (&str, String) {
    let (mut class, mut others) = ("", String::new());
    let mut rest = tail.trim_start();
    while let Some(eq) = rest.find("=\"") {
        let value = &rest[eq + 2..];
        let end = value.find('"').expect("an attribute value ends");
        if &rest[..eq] == "class" {
            class = &value[..end];
        } else {
            others.push_str(&format!(" {}=\"{}\"", &rest[..eq], &value[..end]));
        }
        rest = value[end + 1..].trim_start();
    }
    others.push_str(if rest.is_empty() { "" } else { " " });
    others.push_str(rest);
    (class, others)
}

struct Rule {
    /// The `@media (…)` the rule sits in.
    at: Option<String>,
    selector: String,
    body: String,
}

impl Rule {
    fn names(&self, class: &str) -> bool {
        class_at(&self.selector, class).is_some()
    }
}

/// Where `.class` stands in `selector` as a whole class name.
fn class_at(selector: &str, class: &str) -> Option<usize> {
    let needle = format!(".{class}");
    selector.match_indices(&needle).map(|(at, _)| at).find(|at| {
        !selector[at + needle.len()..].starts_with(|c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    })
}

fn replace_class(selector: &str, class: &str) -> String {
    let mut out = selector.to_string();
    while let Some(at) = class_at(&out, class) {
        out.replace_range(at..at + class.len() + 1, "&");
    }
    out
}

fn parse_css(css: &str) -> Vec<Rule> {
    let mut out = Vec::new();
    collect_rules(css, None, &mut out);
    out
}

fn collect_rules(css: &str, at: Option<&str>, out: &mut Vec<Rule>) {
    let mut rest = css;
    while let Some(open) = rest.find('{') {
        let prelude = squeeze(&rest[..open]);
        let inner = &rest[open + 1..];
        let end = block_end(inner);
        let body = &inner[..end];
        if prelude.starts_with("@media") || prelude.starts_with("@supports") {
            let nested = at.map_or(prelude.clone(), |outer| format!("{outer} {prelude}"));
            collect_rules(body, Some(&nested), out);
        } else if !prelude.starts_with('@') {
            let body = body.split(';').map(squeeze).filter(|d| !d.is_empty()).collect::<Vec<_>>().join("; ");
            out.push(Rule { at: at.map(str::to_string), selector: prelude, body });
        }
        rest = &inner[end + 1..];
    }
}

/// Where the block that starts `inner` closes.
fn block_end(inner: &str) -> usize {
    let mut depth = 0usize;
    for (at, c) in inner.char_indices() {
        match c {
            '{' => depth += 1,
            '}' if depth == 0 => return at,
            '}' => depth -= 1,
            _ => {}
        }
    }
    panic!("a CSS block closes: {inner}");
}

fn squeeze(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    const CSS: &str = "body { margin: 0 } .a1{gap: 4px; color: red}.a1:hover{color: blue}\
        @media (min-width: 640px) { .a1 { gap: 8px } } .a12{width: 1px}";

    /// The point of the whole crate: other class names, same rules, same
    /// snapshot.
    #[test]
    fn class_names_do_not_show_and_rules_do() {
        let one = snapshot_parts("<div class=\"a1\" id=\"x\">Hi</div>", CSS);
        assert_eq!(
            one,
            "<div id=\"x\">\n  | & { gap: 4px; color: red }\n  | &:hover { color: blue }\n  \
             | @media (min-width: 640px) & { gap: 8px }\n  \"Hi\"\n"
        );
        let renamed = snapshot_parts("<div class=\"zz\" id=\"x\">Hi</div>", &CSS.replace(".a1{", ".zz{").replace(".a1:", ".zz:").replace(".a1 ", ".zz "));
        assert_eq!(one, renamed);
    }

    #[test]
    fn a_changed_rule_state_or_breakpoint_shows() {
        let html = "<div class=\"a1\"></div>";
        let before = snapshot_parts(html, CSS);
        for (from, to) in [("gap: 4px", "gap: 5px"), ("blue", "green"), ("gap: 8px", "gap: 9px"), ("640px", "768px"), (":hover", ":active")] {
            assert_ne!(before, snapshot_parts(html, &CSS.replace(from, to)), "{from} -> {to}");
        }
    }

    #[test]
    fn a_class_without_rules_and_a_longer_class_are_told_apart() {
        let out = snapshot_parts("<div class=\"a12 hook\"><img src=\"a>b\"></div>", CSS);
        assert_eq!(out, "<div class=\"hook\">\n  | & { width: 1px }\n  <img src=\"a>b\">\n");
    }

    /// A rewrite to a style axis leaves empty arms, and one that decides a
    /// branch at build drops its anchor. Neither shows on screen.
    #[test]
    fn an_empty_rule_and_a_boxless_anchor_do_not_show() {
        let plain = snapshot_parts("<p class=\"a1\">Hi</p>", CSS);
        let css = format!("{CSS} @media (min-width: 9px) {{ .a1 {{ }} }}");
        assert_eq!(plain, snapshot_parts("<div style=\"display: contents\"><p class=\"a1\">Hi</p></div>", &css));
        // Anything more on the wrapper is something to see.
        for wrapper in ["style=\"display: contents\" id=\"x\"", "style=\"display: block\"", "style=\"display: contents\" class=\"a1\""] {
            assert_ne!(plain, snapshot_parts(&format!("<div {wrapper}><p class=\"a1\">Hi</p></div>"), &css), "{wrapper}");
        }
    }

    /// A class whose only rule is empty is not a hook: a rule names it.
    #[test]
    fn a_class_with_only_an_empty_rule_prints_nothing() {
        assert_eq!(snapshot_parts("<p class=\"e\"></p>", ".e{}"), "<p>\n");
    }
}
