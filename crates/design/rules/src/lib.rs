//! Validation layers 4 and 5: opinions, reported as warnings that never
//! block generation (`docs/proposals/design-mcp.md` §3).
//!
//! - Kit rules, each under the name `crates/ui/idea-ui-layout/RULES.md`
//!   gives it: `header-per-screen`, `one-scroller`, `header-actions`, and
//!   the page's overlays mounted as its children (`overlays`).
//! - House rules from the design skills: one filled primary per view
//!   (`one-primary`) and labelled inputs (`labelled-inputs`).
//!
//! The opinions live here and in the kit's own rules file, never in the
//! catalog: the catalog stays a mirror of the code.

use design_model::{Diagnostic, Model, ModelKind, Node, NodeKind, Value, Vocabulary};

/// The kit's page, header and the overlays a page mounts as children.
const PAGE: &str = "idea_ui_layout::Page";
const PAGE_HEADER: &str = "idea_ui_layout::PageHeader";
const OVERLAYS: &[&str] =
    &["idea_ui_layout::Dialog", "idea_ui_layout::ActionMenu", "idea_ui_layout::AdaptivePopover", "idea_ui_layout::DrillSheet", "idea_ui::Modal"];
/// Most verbs a header holds (`idea_ui_layout::HEADER_MAX_ACTIONS`).
const HEADER_MAX_ACTIONS: usize = 3;
/// Inputs a person must be told the purpose of.
const INPUTS: &[&str] = &["idea_ui::Field", "idea_ui::Switch", "idea_ui::Checkbox", "idea_ui::Select", "idea_ui::Slider", "idea_ui::TextArea"];

/// Every kit and house rule finding for `model`.
pub fn rules(model: &Model, vocab: &Vocabulary) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    header_per_screen(model, &mut out);
    one_scroller(model, vocab, &mut out);
    header_actions(model, &mut out);
    overlays(model, &mut out);
    one_primary(model, &mut out);
    labelled_inputs(model, &mut out);
    out
}

fn is(node: &Node, path: &str) -> bool {
    matches!(node.kind(), Some(NodeKind::Component(p)) if p == path)
}

fn warn(out: &mut Vec<Diagnostic>, rule: &str, node: Option<&str>, message: String) {
    out.push(Diagnostic::warning(rule, node, None, format!("rule `{rule}`: {message}")));
}

/// A screen is one `Page` with its own `PageHeader`.
fn header_per_screen(model: &Model, out: &mut Vec<Diagnostic>) {
    let pages: Vec<&Node> = model.tree.walk().into_iter().filter(|n| is(n, PAGE)).collect();
    if model.kind == ModelKind::Screen {
        if !is(&model.tree, PAGE) {
            warn(out, "header-per-screen", Some(&model.tree.id), "a screen's root is a `Page`".into());
        } else if !model.tree.regions.get("header").is_some_and(|h| is(h, PAGE_HEADER)) {
            warn(out, "header-per-screen", Some(&model.tree.id), "the page's `header` region is a `PageHeader`".into());
        }
    }
    for extra in pages.iter().skip(1) {
        warn(out, "header-per-screen", Some(&extra.id), "one `Page` per screen; a nested page is a second screen".into());
    }
    for n in model.tree.walk() {
        if is(n, PAGE_HEADER) {
            let placed = model.tree.walk().into_iter().any(|p| is(p, PAGE) && p.regions.get("header").is_some_and(|h| h.id == n.id));
            if !placed {
                warn(out, "header-per-screen", Some(&n.id), "a `PageHeader` goes in its page's `header` region".into());
            }
        }
    }
}

/// Nothing scrolls inside a `Content` page's body.
fn one_scroller(model: &Model, vocab: &Vocabulary, out: &mut Vec<Diagnostic>) {
    for page in model.tree.walk().into_iter().filter(|n| is(n, PAGE)) {
        let variant = match page.props.get("variant") {
            Some(Value::Choice(v)) => v.as_str(),
            _ => "Content",
        };
        if variant != "Content" {
            continue;
        }
        let Some(body) = page.regions.get("body") else { continue };
        for n in body.walk() {
            let Some(NodeKind::Component(path)) = n.kind() else { continue };
            let name = vocab.component(path).map_or(path, |c| c.name.as_str());
            if scrolls(name) {
                warn(
                    out,
                    "one-scroller",
                    Some(&n.id),
                    format!("`{name}` scrolls inside a Content page, which already scrolls; use Blank for a split or flow and Table for a scrolling table"),
                );
            }
        }
    }
}

/// Components that bring their own vertical scroller.
fn scrolls(name: &str) -> bool {
    name.contains("Scroll") || matches!(name, "Flow" | "SplitView" | "Table" | "VirtualTable" | "DataTable" | "VirtualList" | "FlatList")
}

/// At most three header verbs, at most one primary.
fn header_actions(model: &Model, out: &mut Vec<Diagnostic>) {
    for h in model.tree.walk().into_iter().filter(|n| is(n, PAGE_HEADER)) {
        let Some(Value::List(actions)) = h.props.get("actions") else { continue };
        if actions.len() > HEADER_MAX_ACTIONS {
            warn(
                out,
                "header-actions",
                Some(&h.id),
                format!("{} header verbs; at most {HEADER_MAX_ACTIONS}: decide the screen's primary act", actions.len()),
            );
        }
        let primaries = actions.iter().filter(|a| record_flag(a, "primary")).count();
        if primaries > 1 {
            warn(out, "header-actions", Some(&h.id), format!("{primaries} primary verbs; at most one is filled"));
        }
    }
}

fn record_flag(v: &Value, part: &str) -> bool {
    matches!(v, Value::Record { fields, .. } if fields.get(part) == Some(&Value::Bool(true)))
}

/// A page's overlays are its children, not part of its body: a body
/// rebuild would tear an open dialog down.
fn overlays(model: &Model, out: &mut Vec<Diagnostic>) {
    for page in model.tree.walk().into_iter().filter(|n| is(n, PAGE)) {
        for region in page.regions.values() {
            for n in region.walk() {
                if let Some(NodeKind::Component(path)) = n.kind() {
                    if OVERLAYS.contains(&path) {
                        warn(
                            out,
                            "overlays",
                            Some(&n.id),
                            format!("`{}` belongs among its page's children, not in a region", path.rsplit("::").next().unwrap_or(path)),
                        );
                    }
                }
            }
        }
    }
}

/// One filled primary per view. A view is the page, and each overlay.
fn one_primary(model: &Model, out: &mut Vec<Diagnostic>) {
    let mut views: Vec<(&Node, Vec<&Node>)> = Vec::new();
    collect_views(&model.tree, &mut views);
    for (view, nodes) in views {
        let mut primaries: Vec<String> = Vec::new();
        for n in nodes {
            if is(n, "idea_ui::Button") && filled_primary(n) {
                primaries.push(n.id.clone());
            }
            if is(n, PAGE_HEADER) {
                if let Some(Value::List(actions)) = n.props.get("actions") {
                    if actions.iter().any(|a| record_flag(a, "primary")) {
                        primaries.push(format!("{} (header)", n.id));
                    }
                }
            }
        }
        if primaries.len() > 1 {
            out.push(Diagnostic::warning(
                "one-primary",
                Some(&view.id),
                None,
                format!("house rule `one-primary`: one filled primary per view; this one has {}", primaries.join(", ")),
            ));
        }
    }
}

/// A view's own nodes: an overlay's subtree is its own view.
fn collect_views<'a>(root: &'a Node, views: &mut Vec<(&'a Node, Vec<&'a Node>)>) {
    let mut own = Vec::new();
    let mut nested = Vec::new();
    let mut stack = vec![root];
    while let Some(n) = stack.pop() {
        own.push(n);
        for child in n.regions.values().chain(&n.children).chain(&n.otherwise) {
            if matches!(child.kind(), Some(NodeKind::Component(p)) if OVERLAYS.contains(&p)) {
                nested.push(child);
            } else {
                stack.push(child);
            }
        }
    }
    views.push((root, own));
    for n in nested {
        collect_views(n, views);
    }
}

/// A `Button` at the filled variant and primary tone (both its defaults).
fn filled_primary(n: &Node) -> bool {
    let at = |prop: &str, want: &str| match n.props.get(prop) {
        None => true,
        Some(Value::Choice(c)) => c == want,
        Some(_) => false,
    };
    at("variant", "filled") && at("tone", "primary")
}

/// Every input says what it is for.
fn labelled_inputs(model: &Model, out: &mut Vec<Diagnostic>) {
    for n in model.tree.walk() {
        let Some(NodeKind::Component(path)) = n.kind() else { continue };
        if !INPUTS.contains(&path) {
            continue;
        }
        let labelled = ["label", "accessibility_label"].iter().any(|p| match n.props.get(*p) {
            None | Some(Value::None) => false,
            Some(Value::Text(t)) => !t.is_empty(),
            Some(_) => true,
        });
        if !labelled {
            out.push(Diagnostic::warning(
                "labelled-inputs",
                Some(&n.id),
                None,
                format!("house rule `labelled-inputs`: `{}` needs a `label` (or an `accessibility_label`)", path.rsplit("::").next().unwrap_or(path)),
            ));
        }
    }
}
