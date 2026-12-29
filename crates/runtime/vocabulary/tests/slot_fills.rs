//! T-21 (docs/specs/3868-design-primitives.md §5.14): `Slot<T>`, `Children`
//! and `slot name(arg) { … }` fills, from the author's side. What must not
//! compile is in `slot_compile_fail.rs`.

use std::cell::RefCell;
use std::rc::Rc;

use host_mock::Harness;
use runtime_macros::{component, ui};
use runtime_vocabulary::glue::{signal, Children, Element, IntoElement};
use runtime_vocabulary::slot::Slot;

fn render(build: impl FnOnce() -> Element) -> String {
    let harness = Harness::new();
    let tree = harness.world.enter(build);
    let realized = harness.mount(tree);
    harness.flush();
    let nodes = realized.collect_nodes();
    assert_eq!(nodes.len(), 1, "test trees have a single root");
    harness.live_tree(nodes[0])
}

/// The text of every `text "…"` line, in tree order.
fn texts(tree: &str) -> Vec<String> {
    tree.lines()
        .filter_map(|l| l.split_once(" text \"").map(|(_, t)| t.trim_end_matches('"').to_string()))
        .collect()
}

#[derive(Clone)]
struct Contact {
    id: u32,
    name: String,
}

fn contacts() -> Vec<Contact> {
    vec![Contact { id: 1, name: "Ada".into() }, Contact { id: 2, name: "Bo".into() }]
}

#[component]
fn ContactList(
    #[prop(static)] contacts: Vec<Contact>,
    header: Slot,
    #[prop(required, args(contact))] row: Slot<Contact>,
    children: Children,
) -> Element {
    ui! {
        view() {
            if header.is_set() { header }
            for contact in contacts.iter().cloned() { row.build(contact) }
            children
        }
    }
}

#[test]
fn fills_with_and_without_data_sit_beside_plain_children() {
    let tree = render(|| {
        ui! {
            ContactList(contacts = contacts()) {
                slot header { text { "Team" } }
                text { "before" }
                slot row(contact) { text { contact.name.clone() } }
                text { "after" }
            }
        }
        .into_element()
    });
    assert_eq!(texts(&tree), ["Team", "Ada", "Bo", "before", "after"], "{tree}");
}

#[test]
fn an_unset_slot_draws_nothing_and_a_block_of_fills_sets_no_children() {
    let tree = render(|| {
        ui! {
            ContactList(contacts = contacts()) {
                slot row(c) { text { c.name.clone() } }
            }
        }
        .into_element()
    });
    assert_eq!(texts(&tree), ["Ada", "Bo"], "{tree}");
}

thread_local! {
    static KEPT: RefCell<Option<Slot<u32>>> = const { RefCell::new(None) };
}

#[component]
fn Twice(row: Slot<u32>, header: Slot) -> Element {
    KEPT.with(|k| *k.borrow_mut() = Some(row));
    ui! {
        view() {
            row.build(1)
            row.build(2)
            header
            header
        }
    }
}

#[test]
fn one_slot_is_built_more_than_once() {
    let builds = Rc::new(std::cell::Cell::new(0));
    let counted = builds.clone();
    let tree = render(move || {
        ui! {
            Twice() {
                slot row(n) { text { format!("row {n}") } }
                slot header {
                    {
                        counted.set(counted.get() + 1);
                        ui! { text { "head" } }
                    }
                }
            }
        }
        .into_element()
    });
    assert_eq!(texts(&tree), ["row 1", "row 2", "head", "head"], "{tree}");
    assert_eq!(builds.get(), 2, "a slot builds each time it is placed");
    assert!(KEPT.with(|k| k.borrow().unwrap().is_set()));
}

/// A slot's builder can create state each time it is built.
#[test]
fn a_fill_may_create_state_when_it_is_built() {
    let tree = render(|| {
        ui! {
            Twice() {
                slot row(n) {
                    {
                        let count = signal(n);
                        ui! { text { move || count.get() } }
                    }
                }
            }
        }
        .into_element()
    });
    assert_eq!(texts(&tree), ["1", "2"], "{tree}");
}

#[component]
fn Cells(#[prop(args(row, column))] cell: Slot<(u32, u32)>) -> Element {
    ui! { view() { cell.build((3, 4)) } }
}

#[test]
fn a_tuple_is_bound_field_by_field_or_whole() {
    let tree = render(|| {
        ui! {
            view() {
                Cells() { slot cell(r, c) { text { format!("{r},{c}") } } }
                Cells() { slot cell(pair) { text { format!("{pair:?}") } } }
                Cells() { slot cell { text { "ignored" } } }
            }
        }
        .into_element()
    });
    assert_eq!(texts(&tree), ["3,4", "(3, 4)", "ignored"], "{tree}");
}

/// Builder newtypes, as idea-ui-layout's `Slot` and idea-ui's `ModalContent`.
#[derive(Clone)]
struct Builder(Rc<dyn Fn() -> Element>);

impl<F: Fn() -> Element + 'static> From<F> for Builder {
    fn from(f: F) -> Self {
        Builder(Rc::new(f))
    }
}

impl Default for Builder {
    fn default() -> Self {
        Builder(Rc::new(|| ui! { view() }))
    }
}

#[component]
fn Older(
    #[prop(static)] leading: Option<Element>,
    #[prop(required)] body: Element,
    #[prop(static)] footer: Option<Rc<dyn Fn() -> Element>>,
    #[prop(static)] extra: Builder,
    #[prop(static)] row: Option<Rc<dyn Fn(u32) -> Element>>,
    #[prop(required)] tail: Slot,
) -> Element {
    ui! {
        view() {
            leading
            body
            if let Some(f) = footer { f() }
            (extra.0)()
            if let Some(row) = row { row(7) }
            tail
        }
    }
}

#[test]
fn the_same_syntax_fills_the_older_slot_types() {
    let tree = render(|| {
        let name = String::from("moved");
        ui! {
            Older() {
                slot leading { text { "leading" } }
                slot body { text { name } text { "two nodes" } }
                slot footer { text { "footer" } }
                slot extra { text { "extra" } }
                slot row(n) { text { format!("row {n}") } }
                slot tail {}
            }
        }
        .into_element()
    });
    assert_eq!(texts(&tree), ["leading", "moved", "two nodes", "footer", "extra", "row 7"], "{tree}");
}

/// The other spellings keep working: a closure prop fills a `Slot<T>` too.
#[test]
fn a_closure_prop_fills_a_slot() {
    let tree = render(|| {
        ui! {
            view() {
                Twice(row = move |n| ui! { text { format!("p{n}") } }, header = move || ui! { text { "h" } })
                Older(body = ui! { text { "eager" } }, tail = move || ui! { text { "t" } })
            }
        }
        .into_element()
    });
    assert_eq!(texts(&tree), ["p1", "p2", "h", "h", "eager", "t"], "{tree}");
}

#[component]
fn Wrapper(header: Slot, children: Children) -> Element {
    ui! {
        ContactList(contacts = contacts(), header = header) {
            slot row(c) { text { c.name.clone() } }
            children
        }
    }
}

/// A component hands its own slot on by passing the handle.
#[test]
fn a_slot_forwards_to_another_component() {
    let tree = render(|| {
        ui! { Wrapper() { slot header { text { "passed on" } } } }.into_element()
    });
    assert_eq!(texts(&tree), ["passed on", "Ada", "Bo"], "{tree}");
}
