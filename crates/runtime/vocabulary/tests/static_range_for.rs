//! `ui!`'s static range loop, `for i in A..B { one node }`, which lowers to
//! one batched repeat (`glue::__static_repeat_range`): how many rows it
//! builds, what `i` is in each, and how often the bounds run.

use std::cell::Cell;
use std::rc::Rc;

use host_mock::Harness;
use runtime_macros::{component, ui};
use runtime_vocabulary::glue::Element;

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

/// Bounds that are expressions count as written: the fast path spliced
/// them bare into `end - start`, so `b + 1..b + 5` built
/// `b + 5 - b + 1` = 6 rows.
#[test]
fn regression_range_bounds_that_are_expressions_build_their_rows() {
    let b = 10usize;
    let tree = render(move || ui! { view { for i in b + 1..b + 5 { text { format!("{i}") } } } });
    assert_eq!(texts(&tree), ["11", "12", "13", "14"], "{tree}");
}

/// A reversed range is empty, as in a plain `for`: the row count was
/// `end - start`, which panicked on overflow in debug and asked for about
/// 2^64 rows in release.
#[test]
fn regression_a_reversed_range_builds_no_rows() {
    let (start, end) = (5usize, 3usize);
    let tree = render(move || ui! { view { for i in start..end { text { format!("{i}") } } } });
    assert!(texts(&tree).is_empty(), "{tree}");
}

#[component]
fn Row(index: u32) -> Element {
    ui! { text { format!("row {}", index.get()) } }
}

/// `i` has the bounds' type, so a `u32` range feeds a `u32` prop. The fast
/// path rebound it as `usize`, which failed to compile here.
#[test]
fn a_range_index_keeps_the_bounds_type() {
    let n: u32 = 3;
    let tree = render(move || ui! { view { for i in 0..n { Row(index = i) } } });
    assert_eq!(texts(&tree), ["row 0", "row 1", "row 2"], "{tree}");
}

#[component]
fn Planet(idx: usize) -> Element {
    ui! { text { format!("planet {}", idx.get()) } }
}

/// Two bare literals give a `usize` index, as the loop always did: a
/// `usize` prop converts through a generic `Into`, which would leave the
/// literals their `i32` default.
#[test]
fn two_bare_literal_bounds_give_a_usize_index() {
    let tree = render(|| ui! { view { for i in 0..2 { Planet(idx = i) } } });
    assert_eq!(texts(&tree), ["planet 0", "planet 1"], "{tree}");
}

/// Each bound runs once, however many rows there are. The start bound
/// used to run again in every row.
#[test]
fn range_bounds_are_evaluated_once() {
    let starts = Rc::new(Cell::new(0));
    let counted = Rc::clone(&starts);
    let start = move || {
        counted.set(counted.get() + 1);
        2usize
    };
    let tree = render(move || ui! { view { for i in start()..5 { text { format!("{i}") } } } });
    assert_eq!(texts(&tree), ["2", "3", "4"], "{tree}");
    assert_eq!(starts.get(), 1, "the start bound ran once per row");
}
