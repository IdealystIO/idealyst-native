//! The declarative migration's look check for idea-ui
//! (docs/specs/3868-design-primitives.md §10.2, rule 3): each migrated
//! component, in each state that changes what it draws, against text
//! committed BEFORE its rewrite. idea-ui-layout's test of the same name
//! says what the files hold and when they may be written again.
//!
//!   cargo test -p idea-ui --features previews --test declarative_snapshots

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use idea_ui::components::center::CenterSlotStyles;
use idea_ui::components::divider::DividerSlotStyles;
use idea_ui::components::link::LinkSlotStyles;
use idea_ui::components::spacer::SpacerSlotStyles;
use idea_ui::components::spinner::SpinnerSlotStyles;
use idea_ui::{
    install_idea_theme, light_theme, Center, Divider, DividerAxis, Link, Spacer, Spinner, SpinnerSize, Stack, StackAxis,
};
use parity_goldens::Goldens;
use runtime_core::{rx, signal, ui, Element, Length, LinkTarget, StyleRules, Tokenized};

fn check(file: &str, text: &str) {
    let goldens = Goldens::at(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/declarative_snapshots"));
    goldens.freeze_text(file, text);
    goldens.check_text(file, text);
}

type State = (&'static str, Box<dyn Fn() -> Element>);

fn state(name: &'static str, build: impl Fn() -> Element + 'static) -> State {
    (name, Box::new(build))
}

/// Every state rendered on the server, one after the other in one file.
fn check_states(file: &str, states: Vec<State>) {
    let mut out = String::new();
    for (name, build) in states {
        let page = backend_ssr::newcore::render_path("/", || {
            install_idea_theme(light_theme());
            let content = build();
            ui! { view { content } }
        });
        out.push_str(&format!("== {name}\n{}\n", ssr_snapshot::snapshot(&page)));
    }
    check(file, &out);
}

/// An app's per-instance override, which the rewrite has to keep applying.
fn wide() -> StyleRules {
    StyleRules { width: Some(Tokenized::Literal(Length::Px(123.0))), ..Default::default() }
}

#[test]
fn center() {
    check_states(
        "center.txt",
        vec![
            state("one child", || ui! { Center { text { "Only" } } }),
            state("two children", || ui! { Center { text { "One" } text { "Two" } } }),
            state("no children", || ui! { Center() }),
            state("a list and a condition as children", || {
                let names = vec!["A", "B"];
                let more = true;
                ui! {
                    Center {
                        for name in names, key = name { text { name } }
                        if more { text { "More" } }
                    }
                }
            }),
            state("restyled", || ui! { Center(styles = CenterSlotStyles::default().root(wide())) { text { "Only" } } }),
        ],
    );
}

#[test]
fn spacer() {
    check_states(
        "spacer.txt",
        vec![
            state("alone", || ui! { Spacer() }),
            state("between two in a row", || {
                ui! { Stack(axis = StackAxis::Row) { text { "Title" } Spacer() text { "Save" } } }
            }),
            state("restyled", || ui! { Spacer(styles = SpacerSlotStyles::default().root(wide())) }),
        ],
    );
}

#[test]
fn divider() {
    check_states(
        "divider.txt",
        vec![
            state("default", || ui! { Divider() }),
            state("horizontal", || ui! { Divider(axis = DividerAxis::Horizontal) }),
            state("vertical", || ui! { Divider(axis = DividerAxis::Vertical) }),
            state("with a test id", || ui! { Divider(test_id = Some("rule")) }),
            state("a live axis", || {
                let axis = signal(DividerAxis::Vertical);
                ui! { Divider(axis = axis) }
            }),
            state("restyled", || ui! { Divider(styles = DividerSlotStyles::default().root(wide())) }),
        ],
    );
}

#[test]
fn spinner() {
    check_states(
        "spinner.txt",
        vec![
            state("default", || ui! { Spinner() }),
            state("small", || ui! { Spinner(size = SpinnerSize::Small) }),
            state("large", || ui! { Spinner(size = SpinnerSize::Large) }),
            state("with a test id", || ui! { Spinner(test_id = Some("busy")) }),
            state("a live size", || {
                let size = signal(SpinnerSize::Large);
                ui! { Spinner(size = size) }
            }),
            state("restyled", || ui! { Spinner(styles = SpinnerSlotStyles::default().root(wide())) }),
        ],
    );
}

/// One look change since the text was first written: an action with a live
/// label is now named (`aria-label`, following the label), as one with a
/// static label always was. The Rust component left it unnamed because the
/// name could not follow. `link_live.txt` shows the name being updated.
#[test]
fn link() {
    fn noop() -> Option<Rc<dyn Fn()>> {
        Some(Rc::new(|| {}))
    }
    check_states(
        "link.txt",
        vec![
            state("a url", || ui! { Link(label = "Docs", url = "https://example.com/docs") }),
            state("mail", || ui! { Link(label = "Write", url = "mailto:info@example.com") }),
            state("this tab", || ui! { Link(label = "PDF", url = "https://example.com/a.pdf", target = LinkTarget::SameWindow) }),
            state("a new tab", || ui! { Link(label = "Write", url = "mailto:info@example.com", target = LinkTarget::NewTab) }),
            state("no props", || ui! { Link() }),
            state("with a test id", || ui! { Link(label = "Docs", url = "https://example.com", test_id = Some("docs")) }),
            state("a live label and url", || {
                let label = signal("Docs".to_string());
                let url = signal("https://example.com/docs".to_string());
                ui! { Link(label = label, url = url) }
            }),
            state("an action", move || ui! { Link(label = "Show 1 archived", on_press = noop()) }),
            state("an action over a url", move || ui! { Link(label = "Undo", url = "https://example.com", on_press = noop()) }),
            state("an action with a test id", move || ui! { Link(label = "Undo", on_press = noop(), test_id = Some("undo")) }),
            state("an action with a live label", move || {
                let label = signal("Show 1 archived".to_string());
                ui! { Link(label = label, on_press = noop()) }
            }),
            state("restyled", || {
                ui! { Link(label = "Docs", url = "https://example.com", styles = LinkSlotStyles::default().text(wide())) }
            }),
            state("a restyled action", move || {
                ui! { Link(label = "Undo", on_press = noop(), styles = LinkSlotStyles::default().text(wide()).action(wide())) }
            }),
        ],
    );
}

/// The live half: an axis or a size that changes is written into the same
/// node, and the server renders one moment only.
#[test]
fn live() {
    let h = host_mock::Harness::new();
    let styles: Rc<RefCell<HashMap<u32, String>>> = Rc::default();
    {
        let styles = styles.clone();
        h.set_style_line(move |node, rules| {
            styles.borrow_mut().insert(node, set_rules(&format!("{rules:?}")));
            String::new()
        });
    }
    let (axis, size, tree) = h.world.enter(|| {
        install_idea_theme(light_theme());
        let axis = signal(DividerAxis::Horizontal);
        let size = signal(SpinnerSize::Small);
        let live_axis = rx!(axis.get());
        let live_size = rx!(size.get());
        (axis, size, ui! { view { Divider(axis = live_axis) Spinner(size = live_size) } })
    });
    let _mounted = h.mount(tree);
    h.flush();

    let mut out = String::new();
    for (name, next_axis, next_size) in [
        ("first", DividerAxis::Horizontal, SpinnerSize::Small),
        ("changed", DividerAxis::Vertical, SpinnerSize::Large),
        ("back", DividerAxis::Horizontal, SpinnerSize::Small),
    ] {
        h.clear_ops();
        h.world.enter(|| {
            axis.set(next_axis);
            size.set(next_size);
        });
        h.flush();
        out.push_str(&format!("== {name}\n"));
        for op in h.ops() {
            if op.starts_with("update_activity_indicator_size") {
                out.push_str(&format!("op {op}\n"));
            }
        }
        for root in h.live_roots() {
            write_live(&h, root, 0, &styles.borrow(), &mut out);
        }
    }
    check("live.txt", &out);
}

/// A live label and url are written into the same link, and a live label on
/// an action into the same text.
#[test]
fn link_live() {
    let h = host_mock::Harness::new();
    // The url update is a verbose-tier op.
    h.record_all();
    let (label, url, tree) = h.world.enter(|| {
        install_idea_theme(light_theme());
        let label = signal("One".to_string());
        let url = signal("https://example.com/one".to_string());
        let (link_label, action_label) = (rx!(label.get()), rx!(label.get()));
        let link_url = rx!(url.get());
        let press: Option<Rc<dyn Fn()>> = Some(Rc::new(|| {}));
        let tree = ui! { view { Link(label = link_label, url = link_url) Link(label = action_label, on_press = press) } };
        (label, url, tree)
    });
    let _mounted = h.mount(tree);
    h.flush();

    let mut out = String::new();
    for (name, next) in [("first", "one"), ("changed", "two")] {
        h.clear_ops();
        h.world.enter(|| {
            label.set(next.to_string());
            url.set(format!("https://example.com/{next}"));
        });
        h.flush();
        out.push_str(&format!("== {name}\n"));
        for op in h.ops() {
            if !op.starts_with("update_style") && !op.starts_with("apply_style") {
                out.push_str(&format!("op {op}\n"));
            }
        }
        for root in h.live_roots() {
            write_live(&h, root, 0, &HashMap::new(), &mut out);
        }
    }
    check("link_live.txt", &out);
}

/// One line a node: its id, kind and the rules it was last given. A node
/// that is rebuilt gets a new id.
fn write_live(h: &host_mock::Harness, node: u32, depth: usize, styles: &HashMap<u32, String>, out: &mut String) {
    let line = h.live_tree(node);
    let head = line.lines().next().unwrap_or_default().to_string();
    let indent = "  ".repeat(depth);
    out.push_str(&format!("{indent}{head}\n"));
    if let Some(rules) = styles.get(&node) {
        out.push_str(&format!("{indent}  | {rules}\n"));
    }
    for child in h.children_of(node) {
        write_live(h, child, depth + 1, styles, out);
    }
}

/// A `StyleRules` debug line without its unset fields.
fn set_rules(debug: &str) -> String {
    let inner = debug.trim_start_matches("StyleRules {").trim_end_matches('}');
    let (mut fields, mut depth, mut from) = (Vec::new(), 0i32, 0);
    for (at, c) in inner.char_indices() {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            ',' if depth == 0 => {
                fields.push(inner[from..at].trim());
                from = at + 1;
            }
            _ => {}
        }
    }
    fields.push(inner[from..].trim());
    fields.retain(|f| !f.is_empty() && !f.ends_with(": None"));
    fields.join(", ")
}

/// Rule 1: every prop keeps its name, type, default and doc.
#[cfg(feature = "previews")]
#[test]
fn props() {
    use idea_ui::{CenterProps, DividerProps, LinkProps, SpacerProps, SpinnerProps};
    use runtime_core::previews::{Preview, PreviewProps};

    fn of<P: PreviewProps>(name: &str, out: &mut String) {
        let catalog = runtime_core::__mcp::ResolvedCatalog::build();
        let entry = catalog
            .entries()
            .iter()
            .find(|e| e.name == name && e.module_path.starts_with("idea_ui::"))
            .unwrap_or_else(|| panic!("{name} is in the catalog"));
        out.push_str(&format!("== {name}\n{}\n\n", entry.docs.trim()));
        let schema = runtime_core::__mcp::schemas()
            .find(|s| s.short_name == format!("{name}Props") && s.module_path.starts_with("idea_ui::"))
            .unwrap_or_else(|| panic!("{name}Props has a schema"));
        let preview = Preview::of::<P>();
        for field in schema.fields {
            let default = preview.fields.iter().find(|f| f.name == field.name).map(|f| format!("{:?}", f.default));
            out.push_str(&format!(
                "{}: {} = {}\n  {}\n",
                field.name,
                field.type_str,
                default.as_deref().unwrap_or("(no control)"),
                field.doc.trim().replace('\n', "\n  ")
            ));
        }
        out.push('\n');
    }
    // A wrapped prop's default is a `Reactive`, which needs a world.
    let out = host_mock::Harness::new().world.enter(|| {
        let mut out = String::new();
        of::<CenterProps>("Center", &mut out);
        of::<DividerProps>("Divider", &mut out);
        of::<SpacerProps>("Spacer", &mut out);
        of::<SpinnerProps>("Spinner", &mut out);
        of::<LinkProps>("Link", &mut out);
        out
    });
    check("props.txt", &out);
}
