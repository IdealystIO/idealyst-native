//! The declarative migration's look check
//! (docs/specs/3868-design-primitives.md §10.2, rule 3): each migrated
//! component, in each state that changes what it draws, against text
//! committed BEFORE its rewrite.
//!
//! - `<component>.txt` is what the server renders: nodes, attributes, text
//!   and the rules on every node, with no class names (`ssr-snapshot`).
//! - `badges_live.txt` is what a mounted tree shows as a count changes, with
//!   the style each node is given: the server renders one moment only.
//! - `props.txt` (with `--features previews`) is each public component's
//!   props as the catalog has them: name, type, default and doc (rule 1).
//!
//! A failure means the component changed. Fix the component, or roll the
//! rewrite back and add the reason to docs/declarative-gaps.md. Write the
//! files again (`IDEALYST_FREEZE_GOLDENS=1`) only to add a component or a
//! state that has not been rewritten yet, or for a look change made on
//! purpose, never to turn this green after a rewrite.
//!
//!   cargo test -p idea-ui-layout --features previews --test declarative_snapshots

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use icons_lucide::LIST_FILTER;
use idea_ui::{install_idea_theme, light_theme};
use idea_ui_layout::{BottomInset, DialogFooter, FieldGrid, FieldGridRow, SheetHeading, Toolbar, ToolbarButton, ToolbarSearch};
use parity_goldens::Goldens;
use runtime_core::{rx, signal, ui, viewport_size, Element, ViewportSize};

const PHONE: ViewportSize = ViewportSize::new(390.0, 800.0);
const DESKTOP: ViewportSize = ViewportSize::new(1280.0, 800.0);

fn goldens() -> Goldens {
    Goldens::at(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/declarative_snapshots"))
}

fn check(file: &str, text: &str) {
    goldens().freeze_text(file, text);
    goldens().check_text(file, text);
}

type Build = Box<dyn Fn() -> Element>;

/// One state of a component, drawn in a window of `size`.
struct State {
    name: &'static str,
    size: ViewportSize,
    build: Build,
}

fn state(name: &'static str, build: impl Fn() -> Element + 'static) -> State {
    State { name, size: DESKTOP, build: Box::new(build) }
}

fn on_phone(name: &'static str, build: impl Fn() -> Element + 'static) -> State {
    State { name, size: PHONE, build: Box::new(build) }
}

/// Every state rendered on the server, one after the other in one file.
fn check_states(file: &str, states: Vec<State>) {
    let mut out = String::new();
    for State { name, size, build } in states {
        let page = backend_ssr::newcore::render_path("/", || {
            install_idea_theme(light_theme());
            viewport_size().set(size);
            let content = build();
            ui! { view { content } }
        });
        out.push_str(&format!("== {name} ({}px)\n{}\n", size.width, ssr_snapshot::snapshot(&page)));
    }
    check(file, &out);
}

fn label(text: &'static str) -> Element {
    ui! { text { text } }
}

#[test]
fn field_grid() {
    let grid = |columns: usize| {
        move || {
            ui! {
                FieldGrid(columns = columns) {
                    text { "First" }
                    text { "Second" }
                    FieldGridRow { text { "Notes" } }
                }
            }
        }
    };
    check_states(
        "field_grid.txt",
        vec![
            state("no columns prop", || ui! { FieldGrid { text { "Only" } } }),
            state("columns = 0", grid(0)),
            state("columns = 1", grid(1)),
            state("columns = 2", grid(2)),
            state("columns = 3", grid(3)),
            // More than three draws three.
            state("columns = 7", grid(7)),
            state("no children", || ui! { FieldGrid(columns = 2_usize) }),
            state("a list and a condition as children", || {
                let names = vec!["A", "B"];
                let more = true;
                ui! {
                    FieldGrid(columns = 2_usize) {
                        for name in names, key = name { text { name } }
                        if more { text { "More" } }
                    }
                }
            }),
        ],
    );
}

#[test]
fn field_grid_row() {
    check_states(
        "field_grid_row.txt",
        vec![
            state("one child", || ui! { FieldGridRow { text { "Notes" } } }),
            state("two children", || ui! { FieldGridRow { text { "One" } text { "Two" } } }),
            state("no children", || ui! { FieldGridRow() }),
        ],
    );
}

#[test]
fn toolbar() {
    check_states(
        "toolbar.txt",
        vec![
            state("empty", || ui! { Toolbar() }),
            state("start", || ui! { Toolbar(start = Some(label("Start"))) }),
            state("end", || ui! { Toolbar(end = Some(label("End"))) }),
            state("below", || ui! { Toolbar(below = Some(label("Below"))) }),
            state("all three", || ui! { Toolbar(start = Some(label("Start")), end = Some(label("End")), below = Some(label("Below"))) }),
        ],
    );
}

#[test]
fn dialog_footer() {
    check_states(
        "dialog_footer.txt",
        vec![
            state("two children", || ui! { DialogFooter { text { "Cancel" } text { "Save" } } }),
            state("three children", || ui! { DialogFooter { text { "Cancel" } text { "Archive" } text { "Delete" } } }),
            state("no children", || ui! { DialogFooter() }),
            state("a condition as a child", || {
                let can_delete = true;
                ui! { DialogFooter { if can_delete { text { "Delete" } } text { "Save" } } }
            }),
        ],
    );
}

#[test]
fn sheet_heading() {
    check_states(
        "sheet_heading.txt",
        vec![
            state("text", || ui! { SheetHeading(text = "Group by".to_string()) }),
            state("no text", || ui! { SheetHeading() }),
        ],
    );
}

#[test]
fn bottom_inset() {
    check_states(
        "bottom_inset.txt",
        vec![
            state("alone", || ui! { BottomInset() }),
            on_phone("last in a scroller", || ui! { scroll_view { text { "Row" } BottomInset() } }),
        ],
    );
}

/// Neither the server nor the web draws a safe area from this, so what the
/// block asks a native host for is checked on a mounted tree: one node,
/// padded on its bottom side.
#[test]
fn bottom_inset_live() {
    let h = host_mock::Harness::new();
    let tree = h.world.enter(|| {
        install_idea_theme(light_theme());
        ui! { view { text { "Row" } BottomInset() } }
    });
    let _mounted = h.mount(tree);
    h.flush();
    let sides: Vec<_> = h.shared.safe_areas.borrow().values().copied().collect();
    assert_eq!(sides, [runtime_core::SafeAreaSides::BOTTOM]);
}

/// The badges are private: a phone's toolbar button draws the dot, a
/// compact one the count, and a phone's search the dot.
#[test]
fn badges() {
    fn button(count: usize, compact: bool) -> Element {
        ui! { ToolbarButton(label = "Filter".to_string(), icon = Some(LIST_FILTER), count = count, compact = compact) }
    }
    fn search(term: &'static str) -> Element {
        let term = signal(term.to_string());
        ui! { ToolbarSearch(value = term, placeholder = "Search".to_string()) }
    }
    check_states(
        "badges.txt",
        vec![
            on_phone("dot, nothing on", || button(0, false)),
            on_phone("dot, one on", || button(1, false)),
            on_phone("search dot, no term", || search("")),
            on_phone("search dot, a term", || search("north")),
            state("count, zero", || button(0, true)),
            state("count, one digit", || button(3, true)),
            state("count, two digits", || button(12, true)),
        ],
    );
}

/// The live half: a badge comes and goes with its count, and a changed
/// number is written into the same text rather than building a new badge.
#[test]
fn badges_live() {
    let mut out = String::new();
    for (name, size, compact) in [("dot", PHONE, false), ("count", DESKTOP, true)] {
        let h = host_mock::Harness::new();
        let styles: Rc<RefCell<HashMap<u32, String>>> = Rc::default();
        {
            let styles = styles.clone();
            h.set_style_line(move |node, rules| {
                styles.borrow_mut().insert(node, set_rules(&format!("{rules:?}")));
                String::new()
            });
        }
        let (count, tree) = h.world.enter(|| {
            install_idea_theme(light_theme());
            viewport_size().set(size);
            let count = signal(0_usize);
            let live = rx!(count.get());
            (count, ui! { ToolbarButton(label = "Filter".to_string(), icon = Some(LIST_FILTER), count = live, compact = compact) })
        });
        let _mounted = h.mount(tree);
        h.flush();
        let mut before: Vec<u32> = Vec::new();
        for n in [0, 3, 12, 0, 1] {
            h.world.enter(|| count.set(n));
            h.flush();
            out.push_str(&format!("== {name}, count = {n}\n"));
            let mut now = Vec::new();
            for root in h.live_roots() {
                write_live(&h, root, 0, &styles.borrow(), &before, &mut now, &mut out);
            }
            before = now;
            out.push('\n');
        }
    }
    check("badges_live.txt", &out);
}

/// One line a node: its kind, `new` when the last step did not have it, and
/// the rules it was given. Reactive holes draw nothing and lay nothing out,
/// so a hole's children are written in its place.
fn write_live(h: &host_mock::Harness, node: u32, depth: usize, styles: &HashMap<u32, String>, before: &[u32], now: &mut Vec<u32>, out: &mut String) {
    let line = h.live_tree(node);
    let kind = line.lines().next().and_then(|l| l.split_once(' ')).map_or("", |(_, kind)| kind).to_string();
    let depth = if kind == "anchor" {
        depth
    } else {
        now.push(node);
        let new = if before.contains(&node) { "" } else { " (new)" };
        out.push_str(&format!("{}{kind}{new}\n", "  ".repeat(depth)));
        if let Some(rules) = styles.get(&node) {
            out.push_str(&format!("{}  | {rules}\n", "  ".repeat(depth)));
        }
        depth + 1
    };
    for child in h.children_of(node) {
        write_live(h, child, depth, styles, before, now, out);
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
    use idea_ui_layout::{DialogFooterProps, FieldGridProps, FieldGridRowProps, SheetHeadingProps, ToolbarProps};
    use runtime_core::previews::{Preview, PreviewProps};

    fn of<P: PreviewProps>(name: &str, out: &mut String) {
        let catalog = runtime_core::__mcp::ResolvedCatalog::build();
        let entry = catalog
            .entries()
            .iter()
            .find(|e| e.name == name && e.module_path.starts_with("idea_ui_layout::"))
            .unwrap_or_else(|| panic!("{name} is in the catalog"));
        out.push_str(&format!("== {name}\n{}\n\n", entry.docs.trim()));
        let schema = runtime_core::__mcp::schemas()
            .find(|s| s.short_name == format!("{name}Props") && s.module_path.starts_with("idea_ui_layout::"))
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
    let mut out = String::new();
    of::<FieldGridProps>("FieldGrid", &mut out);
    of::<FieldGridRowProps>("FieldGridRow", &mut out);
    of::<ToolbarProps>("Toolbar", &mut out);
    of::<DialogFooterProps>("DialogFooter", &mut out);
    of::<SheetHeadingProps>("SheetHeading", &mut out);
    check("props.txt", &out);
}
