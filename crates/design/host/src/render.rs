//! A render over SSR: the request, what came of it, and the text on the
//! page.

use serde::{Deserialize, Serialize};

/// The size to render at.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RenderRequest {
    pub width: f32,
    #[serde(default = "default_height")]
    pub height: f32,
}

fn default_height() -> f32 {
    900.0
}

/// A finished render.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Rendered {
    /// The rendered body markup.
    pub html: String,
    /// The CSS the render registered, theme variables included.
    pub head_css: String,
    /// A whole HTML document (what a screenshot loads).
    pub document: String,
    /// The visible text, in order.
    pub text: String,
    /// One entry per node, in tree order.
    pub outline: Vec<OutlineEntry>,
    /// What the preview couldn't show as the app will (a slot's value, a
    /// handler nothing runs).
    pub notes: Vec<String>,
    /// The theme and mode the render drew in ([`crate::v3`]); `None` when
    /// the design has no theme.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub showing: Option<crate::v3::Showing>,
}

/// One node in a render's outline.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OutlineEntry {
    pub depth: usize,
    pub id: String,
    /// The primitive or component's name, or `if`, `for`, `match`,
    /// `slot <name>`, `native <Name>`.
    pub what: String,
    /// The node's literal text props.
    pub texts: Vec<String>,
    /// Whether all of `texts` are on the page; `None` with no texts.
    pub shown: Option<bool>,
}

/// A render that failed, mapped to the node that failed when one can be
/// singled out.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RenderError {
    pub node: Option<String>,
    pub message: String,
}

/// Exclude collapsed panes from outlines. SplitView keeps both regions
/// mounted, with a transparent, clipped frame on the hidden one.
pub fn rendered_text(html: &str, css: &str) -> String {
    let styles = crate::css::resolve(html, css);
    let mut styles = styles.iter();
    let mut hidden = 0usize;
    let mut out = String::new();
    for chunk in html.split('<') {
        let Some((tag, tail)) = chunk.split_once('>') else {
            out.push_str(chunk);
            continue;
        };
        if tag.starts_with('/') {
            hidden = hidden.saturating_sub(1);
        } else if !tag.starts_with('!') {
            let name = tag.split([' ', '/']).next().unwrap_or_default();
            let style = styles.next().map(|(_, s)| s);
            if !tag.ends_with('/')
                && !matches!(
                    name,
                    "input"
                        | "img"
                        | "br"
                        | "hr"
                        | "source"
                        | "track"
                        | "wbr"
                        | "meta"
                        | "link"
                        | "area"
                        | "base"
                        | "col"
                        | "embed"
                        | "param"
                )
            {
                if hidden > 0
                    || style.is_some_and(|s| {
                        s.get("opacity").and_then(|v| v.parse::<f32>().ok()) == Some(0.)
                            && s.get("overflow").is_some_and(|v| v == "hidden")
                    })
                {
                    hidden += 1;
                }
            }
        }
        if hidden == 0 {
            if !out.ends_with(' ') {
                out.push(' ');
            }
            out.push_str(tail);
        }
    }
    decode_entities(out)
}

/// HTML text with tags stripped and the common entities decoded.
pub fn visible_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len() / 4);
    let mut in_tag = false;
    for c in html.chars() {
        match c {
            '<' => in_tag = true,
            '>' => {
                in_tag = false;
                if !out.ends_with(' ') {
                    out.push(' ');
                }
            }
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    decode_entities(out)
}

fn decode_entities(out: String) -> String {
    out.replace("&amp;", "&").replace("&#39;", "'").replace("&quot;", "\"").replace("&lt;", "<").replace("&gt;", ">")
}
