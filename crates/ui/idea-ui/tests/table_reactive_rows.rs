//! Rows and cells a `Table` doesn't hold when it is built.
//!
//! `Table` classifies its rows and stamps their cells once, at build: the
//! row's kind, the column model, density, insets, the variant. A reactive
//! `for` (over a signal) or `if` (reading one) among the rows is a region
//! whose rows are built later, when it renders, so the table never saw
//! them: on native their row markers reached realize and panicked ("no
//! handler registered for … TableRowPrim"), and on web they mounted as
//! unstamped `<tr>`s that fell out of the header's columns (#591). A
//! static `for c in 0..n` of cells is one repeat item until it mounts, so
//! a row holding one handed the table an opaque item instead of its cells
//! (#364).
//!
//! These tests mount the table on the mock host (the native lowering: one
//! grid whose children are every row's cells) and compare each cell's
//! resolved style with the same row written out by hand.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;

use idea_theme::theme::{install_idea_theme, light_theme};
use idea_ui::{
    CellAlign, ColSpan, RowId, Table, TableCell, TableColumn, TableDensity, TableInset, TableRow, TableVariant,
};
use runtime_core::{signal, ui, Element, GridPlacement, Ref, StyleRules, ViewHandle};

type Styles = Rc<RefCell<HashMap<u32, StyleRules>>>;

/// A harness that keeps each node's last applied style.
fn harness() -> (host_mock::Harness, Styles) {
    let h = host_mock::Harness::new();
    let styles: Styles = Rc::default();
    let s = styles.clone();
    h.set_style_line(move |node, rules| {
        s.borrow_mut().insert(node, rules.clone());
        format!("apply_style n{node}")
    });
    (h, styles)
}

/// One mounted cell: its text, its resolved style without the grid
/// placement (and its text node's), and its column placement (`None`
/// when it flows).
#[derive(Debug, PartialEq)]
struct Cell {
    text: String,
    style: String,
    text_style: String,
    column: Option<GridPlacement>,
}

/// Every cell on screen, in tree order: the parent of each text node.
fn cells(h: &host_mock::Harness, styles: &Styles) -> Vec<Cell> {
    fn walk(h: &host_mock::Harness, styles: &Styles, node: u32, out: &mut Vec<Cell>) {
        for child in h.children_of(node) {
            match h.kind_of(child) {
                Some(kind) if kind.starts_with("text ") => {
                    let rules = styles.borrow();
                    let mut placed = rules.get(&node).cloned().unwrap_or_default();
                    let column = placed.grid_column.take();
                    placed.grid_row = None;
                    out.push(Cell {
                        text: kind["text ".len()..].trim_matches('"').to_string(),
                        style: format!("{placed:?}"),
                        text_style: format!("{:?}", rules.get(&child)),
                        column,
                    });
                }
                _ => walk(h, styles, child, out),
            }
        }
    }
    let mut out = Vec::new();
    for root in h.live_roots() {
        walk(h, styles, root, &mut out);
    }
    out
}

fn install() {
    install_idea_theme(light_theme());
}

/// The cells of a table built by `build`, mounted and flushed.
fn mounted(build: impl FnOnce() -> Element) -> Vec<Cell> {
    let (h, styles) = harness();
    let tree = h.world.enter(|| {
        install();
        build()
    });
    let _realized = h.mount(tree);
    h.flush();
    cells(&h, &styles)
}

/// The text and styles of each cell, which a reactive row must share with
/// the written one (placement aside: see `columns_of`).
fn looks(cells: &[Cell]) -> Vec<(String, String, String)> {
    cells.iter().map(|c| (c.text.clone(), c.style.clone(), c.text_style.clone())).collect()
}

/// `reactive`'s cells look like `written`'s, but for one thing: the row a
/// table renders last drops its divider, which would double the frame's
/// bottom border, and the table can't know which row a region renders
/// last. So the last `last_row` cells keep their divider where the
/// written ones drop it, and nothing else differs.
fn assert_looks_like(reactive: &[Cell], written: &[Cell], last_row: usize) {
    assert_eq!(reactive.len(), written.len());
    let split = written.len() - last_row;
    assert_eq!(looks(&reactive[..split]), looks(&written[..split]), "a reactive row's cells resolve the written row's style");
    let divider = |c: &Cell, width: f32| {
        let off = "border_bottom_width: Some(Literal(0.0))";
        assert!(c.style.contains(off), "the written last row drops its divider: {}", c.style);
        c.style.replace(off, &format!("border_bottom_width: Some(Literal({width:?}))"))
    };
    for (r, w) in reactive[split..].iter().zip(&written[split..]) {
        assert_eq!(r.text, w.text);
        assert_eq!(r.text_style, w.text_style);
        assert_eq!(r.style, divider(w, 1.0), "only the divider differs on the last row");
    }
}

fn columns_of(cells: &[Cell]) -> Vec<Option<GridPlacement>> {
    cells.iter().map(|c| c.column.clone()).collect()
}

const ONE: Option<GridPlacement> = Some(GridPlacement::Line(1));
const TWO: Option<GridPlacement> = Some(GridPlacement::Line(2));

/// ade's table: a header, then a row per session, cells sized by `flex` /
/// `width`, compact, every row clickable.
fn session_row(id: String) -> Element {
    ui! {
        TableRow(on_row_click = Some(Rc::new(|| {}) as Rc<dyn Fn()>)) {
            TableCell(text = Some(id), flex = Some(2.0), truncate = true)
            TableCell(text = Some("working".to_string()), width = Some(130.0))
        }
    }
}

fn session_head() -> Element {
    ui! {
        TableRow {
            TableCell(header = true, text = Some("Session".to_string()), flex = Some(2.0), truncate = true)
            TableCell(header = true, text = Some("State".to_string()), width = Some(130.0))
        }
    }
}

#[test]
fn regression_591_reactive_for_rows_line_up_under_the_header() {
    let written = mounted(|| {
        ui! {
            Table(density = TableDensity::Compact) {
                { session_head() }
                { session_row("a".to_string()) }
                { session_row("b".to_string()) }
            }
        }
    });

    let (h, styles) = harness();
    let (tree, ids) = h.world.enter(|| {
        install();
        let ids = signal(vec!["a".to_string(), "b".to_string()]);
        let tree = ui! {
            Table(density = TableDensity::Compact) {
                { session_head() }
                for id in ids, key = id.clone() {
                    { session_row(id.clone()) }
                }
            }
        };
        (tree, ids)
    });
    let _realized = h.mount(tree);
    h.flush();
    let reactive = cells(&h, &styles);
    assert_looks_like(&reactive, &written, 2);
    assert_eq!(columns_of(&reactive), vec![ONE, TWO, ONE, TWO, ONE, TWO], "every cell sits in its header's column");

    // A row the list gains later is stamped the same way.
    h.world.enter(|| ids.set(vec!["a".into(), "b".into(), "c".into()]));
    h.flush();
    let grown = cells(&h, &styles);
    assert_eq!(grown.len(), 8);
    // Row `c` styles as row `b` (both keep their divider now).
    let styles_of = |cells: &[Cell]| -> Vec<(String, String)> {
        cells.iter().map(|c| (c.style.clone(), c.text_style.clone())).collect()
    };
    assert_eq!(styles_of(&grown[6..]), styles_of(&grown[4..6]));
    assert_eq!(grown[6].text, "c");
    assert_eq!(columns_of(&grown[6..]), vec![ONE, TWO]);
}

#[test]
fn regression_591_reactive_if_row_takes_the_written_rows_style() {
    let written = mounted(|| {
        ui! {
            Table(density = TableDensity::Compact) {
                { session_head() }
                { session_row("a".to_string()) }
            }
        }
    });

    let (h, styles) = harness();
    let (tree, shown) = h.world.enter(|| {
        install();
        let shown = signal(false);
        let tree = ui! {
            Table(density = TableDensity::Compact) {
                { session_head() }
                if shown.get() {
                    { session_row("a".to_string()) }
                }
            }
        };
        (tree, shown)
    });
    let _realized = h.mount(tree);
    h.flush();
    assert_eq!(cells(&h, &styles).len(), 2, "hidden: the header only");
    h.world.enter(|| shown.set(true));
    h.flush();
    let reactive = cells(&h, &styles);
    assert_looks_like(&reactive, &written, 2);
    assert_eq!(columns_of(&reactive[2..]), vec![ONE, TWO]);
    h.world.enter(|| shown.set(false));
    h.flush();
    assert_eq!(cells(&h, &styles).len(), 2);
}

/// The table's own per-row passes reach a region's rows: the column model
/// (alignment, widths), a plain variant, an edge inset; and a region row's
/// spanning cell is placed across its columns.
#[test]
fn regression_591_reactive_rows_take_the_column_model_and_spans() {
    let columns = || vec![TableColumn::new("name").width(140.0), TableColumn::new("role").align(CellAlign::Right)];
    let row = |id: String| {
        ui! {
            TableRow {
                TableCell(text = Some(id))
                TableCell(text = Some("crew".to_string()))
            }
        }
    };
    let total = || {
        ui! {
            TableRow { TableCell(span = ColSpan::Rest, text = Some("2 people".to_string())) }
        }
    };
    let written = mounted(|| {
        ui! {
            Table(columns = columns(), variant = TableVariant::Plain, inset_x = TableInset::Px(20.0)) {
                TableRow {
                    TableCell(header = true, text = Some("Name".to_string()))
                    TableCell(header = true, text = Some("Role".to_string()))
                }
                { row("a".to_string()) }
                { total() }
            }
        }
    });
    let reactive = mounted(|| {
        let ids = signal(vec!["a".to_string()]);
        let shown = signal(true);
        ui! {
            Table(columns = columns(), variant = TableVariant::Plain, inset_x = TableInset::Px(20.0)) {
                TableRow {
                    TableCell(header = true, text = Some("Name".to_string()))
                    TableCell(header = true, text = Some("Role".to_string()))
                }
                for id in ids, key = id.clone() {
                    { row(id.clone()) }
                }
                if shown.get() {
                    { total() }
                }
            }
        }
    });
    assert_looks_like(&reactive, &written, 1);
    assert_eq!(columns_of(&reactive), vec![ONE, TWO, ONE, TWO, Some(GridPlacement::Lines(1, 3))]);
}

/// #364: `for c in 0..n` of cells inside a row lowers to one repeat item;
/// the row and the table now read the cells it builds.
#[test]
fn regression_364_for_of_cells_inside_a_row() {
    let written = mounted(|| {
        ui! {
            Table {
                TableRow {
                    TableCell(header = true, text = Some("c0".to_string()), width = Some(60.0))
                    TableCell(header = true, text = Some("c1".to_string()), width = Some(60.0))
                    TableCell(header = true, text = Some("c2".to_string()), width = Some(60.0))
                }
                TableRow {
                    TableCell(text = Some("c0".to_string()))
                    TableCell(text = Some("c1".to_string()))
                    TableCell(text = Some("c2".to_string()))
                }
            }
        }
    });
    let looped = mounted(|| {
        ui! {
            Table {
                TableRow {
                    for c in 0..3 {
                        TableCell(header = true, text = Some(format!("c{c}")), width = Some(60.0))
                    }
                }
                TableRow {
                    for c in 0..3 {
                        TableCell(text = Some(format!("c{c}")))
                    }
                }
            }
        }
    });
    assert_eq!(looks(&looped), looks(&written));
}

/// The rows of a static `for i in 0..n` at the table level are one repeat
/// item too; the table reads them as the written rows.
#[test]
fn regression_364_for_of_rows_in_a_range() {
    let written = mounted(|| {
        ui! {
            Table(density = TableDensity::Compact) {
                { session_head() }
                { session_row("row 0".to_string()) }
                { session_row("row 1".to_string()) }
            }
        }
    });
    let looped = mounted(|| {
        ui! {
            Table(density = TableDensity::Compact) {
                { session_head() }
                for i in 0..2 {
                    { session_row(format!("row {i}")) }
                }
            }
        }
    });
    assert_eq!(looks(&looped), looks(&written));
}

/// Selection numbers the rows the table is built with; a reactive list
/// among them is refused at build, naming the supported pattern.
#[test]
#[should_panic(expected = "`selection` works from the rows the table is built with")]
fn reactive_rows_refuse_selection() {
    let h = host_mock::Harness::new();
    h.world.enter(|| {
        install();
        let ids = signal(vec!["a".to_string()]);
        let selection = signal(BTreeSet::<RowId>::new());
        let _ = ui! {
            Table(selection = Some(selection)) {
                for id in ids, key = id.clone() {
                    TableRow(id = Some(RowId::new(id.clone()))) { TableCell(text = Some(id.clone())) }
                }
            }
        };
    });
}

/// A bound row is placed on an explicit grid row, which a reactive row
/// has none of; the table says so at build.
#[test]
#[should_panic(expected = "can't share a table with a row that has a bound handle")]
fn reactive_rows_refuse_a_bound_row() {
    let h = host_mock::Harness::new();
    h.world.enter(|| {
        install();
        let ids = signal(vec!["a".to_string()]);
        let bound: Ref<ViewHandle> = Ref::new();
        let _ = ui! {
            Table {
                TableRow(bind_to = Some(bound)) { TableCell(text = Some("head".to_string())) }
                for id in ids, key = id.clone() {
                    TableRow { TableCell(text = Some(id.clone())) }
                }
            }
        };
    });
}
