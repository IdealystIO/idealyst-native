//! The declarations each element of an SSR render ends up with: its
//! classes' rules and inline style, with `var(--name)` replaced by
//! `:root`'s value. What [`crate::render::rendered_text`] reads to tell a
//! pane that is mounted but hidden.

use std::collections::BTreeMap;

/// Every element of `html` in document order, each as `(tag.classes,
/// resolved declarations)`: the declarations of its classes' rules in
/// `css`, with `var(--x)` replaced by `:root`'s value.
pub fn resolve(html: &str, css: &str) -> Vec<(String, BTreeMap<String, String>)> {
    let (root, rules) = parse_css(css);
    let mut out = Vec::new();
    for (tag, classes, inline) in elements(html) {
        let mut decls = BTreeMap::new();
        for class in &classes {
            if let Some(body) = rules.get(class.as_str()) {
                for (k, v) in body {
                    decls.insert(k.clone(), substitute(v, &root));
                }
            }
        }
        for (k, v) in declarations(&inline) {
            decls.insert(k, substitute(&v, &root));
        }
        out.push((format!("{tag}.{}", classes.join(".")), decls));
    }
    out
}

/// `:root` custom properties, and each plain `.class { … }` rule's
/// declarations by class name. Rules under `@media` and compound or
/// pseudo selectors are left out: the comparison is of the base look.
fn parse_css(css: &str) -> (BTreeMap<String, String>, BTreeMap<String, Vec<(String, String)>>) {
    let mut root = BTreeMap::new();
    let mut rules: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
    let mut rest = css;
    let mut depth_skip = 0usize;
    while let Some(open) = rest.find('{') {
        let selector = rest[..open].trim().rsplit(['}', ';']).next().unwrap_or("").trim().to_string();
        let after = &rest[open + 1..];
        if selector.starts_with('@') {
            // Step into the at-rule's block and skip every rule inside it.
            depth_skip += 1;
            rest = after;
            continue;
        }
        let Some(close) = after.find('}') else { break };
        let body = &after[..close];
        rest = &after[close + 1..];
        if depth_skip > 0 {
            // The at-rule closes when its own `}` follows this rule's.
            let trimmed = rest.trim_start();
            if let Some(stripped) = trimmed.strip_prefix('}') {
                depth_skip -= 1;
                rest = stripped;
            }
            continue;
        }
        for sel in selector.split(',').map(str::trim) {
            if sel == ":root" || sel == ":where(:root)" || sel == "html" {
                for (k, v) in declarations(body) {
                    if k.starts_with("--") {
                        root.insert(k, v);
                    }
                }
            } else if let Some(class) = sel.strip_prefix('.') {
                if class.chars().all(|c| c.is_alphanumeric() || c == '-' || c == '_') {
                    rules.entry(class.to_string()).or_default().extend(declarations(body));
                }
            }
        }
    }
    (root, rules)
}

fn declarations(body: &str) -> Vec<(String, String)> {
    body.split(';')
        .filter_map(|d| {
            let (k, v) = d.split_once(':')?;
            Some((k.trim().to_string(), v.trim().to_string()))
        })
        .filter(|(k, _)| !k.is_empty())
        .collect()
}

/// `v` with every `var(--x[, fallback])` replaced by `root`'s value (or
/// the fallback), resolving variables that name variables.
fn substitute(v: &str, root: &BTreeMap<String, String>) -> String {
    let mut out = v.to_string();
    for _ in 0..8 {
        let Some(start) = out.find("var(") else { break };
        let mut depth = 0;
        let mut end = None;
        for (i, c) in out[start..].char_indices() {
            match c {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        end = Some(start + i);
                        break;
                    }
                }
                _ => {}
            }
        }
        let Some(end) = end else { break };
        let inner = &out[start + 4..end];
        let (name, fallback) = match inner.split_once(',') {
            Some((n, f)) => (n.trim(), Some(f.trim())),
            None => (inner.trim(), None),
        };
        let value = root.get(name).map(String::as_str).or(fallback).unwrap_or("").to_string();
        out.replace_range(start..=end, &value);
    }
    out
}

/// `(tag, classes, inline style)` of every element start tag in `html`.
fn elements(html: &str) -> Vec<(String, Vec<String>, String)> {
    let mut out = Vec::new();
    let mut rest = html;
    while let Some(lt) = rest.find('<') {
        rest = &rest[lt + 1..];
        if rest.starts_with('/') || rest.starts_with('!') {
            continue;
        }
        let Some(gt) = rest.find('>') else { break };
        let tag_text = &rest[..gt];
        let tag = tag_text.split(|c: char| c.is_whitespace() || c == '/').next().unwrap_or("").to_string();
        let attr = |name: &str| -> String {
            let key = format!("{name}=\"");
            tag_text.find(&key).map_or_else(String::new, |i| {
                let v = &tag_text[i + key.len()..];
                v[..v.find('"').unwrap_or(v.len())].to_string()
            })
        };
        let classes = attr("class").split_whitespace().map(str::to_string).collect();
        out.push((tag, classes, attr("style").replace("&quot;", "\"")));
        rest = &rest[gt..];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn declarations_resolve_through_root_variables() {
        let css = ":root{--color-primary:#336;--a:var(--color-primary)}\n.ui-1{color:var(--a);padding-top:12px}\n@media (min-width: 600px){.ui-1{color:red}}\n.ui-2:hover{color:blue}";
        let html = r#"<div class="ui-1"><span style="color: #f00"></span></div>"#;
        let got = resolve(html, css);
        assert_eq!(got[0].1["color"], "#336");
        assert_eq!(got[0].1["padding-top"], "12px");
        assert_eq!(got[1].1["color"], "#f00");
        assert_eq!(got.len(), 2);
    }
}
