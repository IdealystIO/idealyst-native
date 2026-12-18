//! `Table(virtualized = …)`, mounted against `host-mock`.
//!
//! The table lays its rows out on the `virtual_grid` primitive; the mock
//! records the grid's callback bundle, so these tests drive it the way a
//! backend does — ask for a cell, report a scrollport, scroll — and assert
//! what the table hands back. The grid's own windowing and frozen-pane
//! geometry are tested in `runtime_shared::primitives::virtual_grid` and per
//! backend; this suite is the table's half.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;

use idea_theme::theme::{install_idea_theme, light_theme};
use idea_ui::components::table::{
    ColumnId, ColumnPin, RowId, RowTone, Table, TableColumn, TableDensity, TableEmpty, TableProps, TableScroller,
    TableSlotStyles, VirtualRows, SELECT_COLUMN_WIDTH_PX,
};
use runtime_core::primitives::virtual_grid::Scrollport;
use runtime_core::{signal, text, ui, IntoElement, Signal};

type Realized = runtime_scene::Realized<host_mock::Node>;

struct Fixture {
    h: host_mock::Harness,
    _realized: Realized,
    rows: Signal<Vec<String>>,
    selection: Signal<BTreeSet<RowId>>,
    /// Every cell node's last resolved background token.
    backgrounds: Rc<RefCell<HashMap<host_mock::Node, Option<String>>>>,
    /// Every node's last applied `flex_grow`.
    grows: Rc<RefCell<HashMap<host_mock::Node, Option<f32>>>>,
    /// Every node's last applied right border colour, resolved.
    right_edges: Rc<RefCell<HashMap<host_mock::Node, Option<String>>>>,
}

fn columns() -> Vec<TableColumn> {
    vec![
        TableColumn::new("name").label("Name").width(160.0).pinned(ColumnPin::Left),
        TableColumn::new("email").label("Email"),
        TableColumn::new("role").label("Role").min_width(120.0),
        TableColumn::new("menu").width(48.0).pinned(ColumnPin::Right),
    ]
}

fn table(count: usize, extra: impl FnOnce(VirtualRows, &mut TableProps) -> VirtualRows) -> Fixture {
    let h = host_mock::Harness::new();
    let backgrounds: Rc<RefCell<HashMap<host_mock::Node, Option<String>>>> = Rc::new(RefCell::new(HashMap::new()));
    let grows: Rc<RefCell<HashMap<host_mock::Node, Option<f32>>>> = Rc::new(RefCell::new(HashMap::new()));
    let right_edges: Rc<RefCell<HashMap<host_mock::Node, Option<String>>>> = Rc::new(RefCell::new(HashMap::new()));
    {
        let (b, g, e) = (backgrounds.clone(), grows.clone(), right_edges.clone());
        h.set_style_line(move |node, rules| {
            let bg = rules.background.as_ref().and_then(|c| c.name().map(str::to_string));
            b.borrow_mut().insert(node, bg.clone());
            g.borrow_mut().insert(node, rules.flex_grow.as_ref().map(|t| *t.value()));
            e.borrow_mut().insert(node, rules.border_right_color.as_ref().map(|c| c.resolve().0));
            format!("apply_style n{node} bg={bg:?}")
        });
    }
    let cell = std::cell::Cell::new(None);
    let realized = h.world.enter(|| {
        install_idea_theme(light_theme());
        let rows = signal((0..count).map(|i| format!("row {i}")).collect::<Vec<String>>());
        let selection = signal(BTreeSet::new());
        cell.set(Some((rows, selection)));
        let mut props = TableProps { columns: columns(), selection: Some(selection), ..Default::default() };
        let base = VirtualRows::new(
            move || rows.with(|r| r.len()),
            move |i| RowId::from(rows.with(|r| r[i].clone())),
            move |i, col: &ColumnId| {
                let label = rows.with(|r| r.get(i).cloned()).unwrap_or_default();
                let s = format!("{label} / {}", col.as_str());
                ui! { text { s } }
            },
        );
        props.virtualized = Some(extra(base, &mut props));
        Table(props)
    });
    let realized = h.mount(realized);
    h.flush();
    let (rows, selection) = cell.take().unwrap();
    Fixture { h, _realized: realized, rows, selection, backgrounds, grows, right_edges }
}

impl Fixture {
    fn grid(&self) -> runtime_shared::primitives::virtual_grid::GridCallbacks<host_mock::Node> {
        self.h.virtual_grid(0)
    }

    fn grid_node(&self) -> host_mock::Node {
        *self
            .h
            .shared
            .kinds
            .borrow()
            .iter()
            .find(|(_, k)| k.starts_with("virtual_grid"))
            .expect("the table mounted a virtual_grid")
            .0
    }

    /// Mount cell `(col, row)` the way a backend does, and return its node.
    fn mount(&self, col: usize, row: usize) -> host_mock::Node {
        let mount = self.grid().mount_cell;
        let (node, _) = self.h.world.enter(|| mount(col, row));
        self.h.flush();
        node
    }

    fn text_of(&self, node: host_mock::Node) -> String {
        self.h.live_tree(node)
    }

    fn hover(&self, node: host_mock::Node, entering: bool) {
        let f = self
            .h
            .shared
            .hover_handlers
            .borrow()
            .iter()
            .find(|(n, _)| *n == node)
            .map(|(_, f)| f.clone())
            .expect("the cell takes hover");
        self.h.world.enter(|| f(entering));
        self.h.flush();
    }

    fn bg(&self, node: host_mock::Node) -> Option<String> {
        self.backgrounds.borrow().get(&node).cloned().flatten()
    }
}

/// The header row and the edge columns are the grid's frozen panes: the
/// selection column plus the left-pinned name column at the left, the
/// right-pinned menu column at the right. A table that left them scrolling
/// would lose its header after the first screen of rows.
#[test]
fn the_header_and_pinned_columns_are_frozen() {
    let f = table(1000, |r, _| r);
    let log = f.h.take_log().join("\n");
    assert!(
        log.contains(&format!("set_virtual_grid_frozen n{} top=1 bottom=0 left=2 right=1", f.grid_node())),
        "{log}"
    );
    let g = f.grid();
    assert_eq!((g.col_count)(), 5, "selection + four columns");
    assert_eq!((g.row_count)(), 1001, "the header + every row");
}

/// The whole point: a 100,000-row table builds no row until the grid asks
/// for one.
#[test]
fn regression_a_virtualized_table_builds_rows_only_when_the_grid_asks() {
    let built = Rc::new(std::cell::Cell::new(0usize));
    let h = host_mock::Harness::new();
    let b = built.clone();
    let el = h.world.enter(|| {
        install_idea_theme(light_theme());
        Table(TableProps {
            columns: columns(),
            virtualized: Some(VirtualRows::new(
                || 100_000,
                |i| RowId::from(format!("r{i}")),
                move |_, _| {
                    b.set(b.get() + 1);
                    text("x").into_element()
                },
            )),
            ..Default::default()
        })
    });
    let _r = h.mount(el);
    h.flush();
    assert_eq!(built.get(), 0, "no cell built before the grid mounts one");
    let mount = h.virtual_grid(0).mount_cell;
    h.world.enter(|| mount(1, 50_000));
    assert_eq!(built.get(), 1);
}

#[test]
fn header_cells_carry_the_labels_and_body_cells_the_renderers_content() {
    let f = table(10, |r, _| r);
    let head = f.mount(2, 0);
    assert!(f.text_of(head).contains("Email"), "{}", f.text_of(head));
    let body = f.mount(2, 4);
    assert!(f.text_of(body).contains("row 3 / email"), "{}", f.text_of(body));
    // The selection column: a select-all box in the header, a box per row.
    let all = f.mount(0, 0);
    assert!(f.text_of(all).contains("pressable"), "{}", f.text_of(all));
    let one = f.mount(0, 2);
    assert!(f.text_of(one).contains("pressable"), "{}", f.text_of(one));
}

/// The select-all box and a row's box sit in the same wrapper, the
/// column-aligned `cell_inner` row, so they line up. The header put its box
/// straight into the cell's column flex, at the start, 3.5px left of the
/// centred row boxes.
#[test]
fn regression_select_all_box_lines_up_with_the_row_boxes() {
    let f = table(10, |r, _| r);
    fn path_to_pressable(h: &host_mock::Harness, node: host_mock::Node) -> Option<Vec<String>> {
        let kind = h.kind_of(node).unwrap_or_default();
        if kind.starts_with("pressable") {
            return Some(vec![kind]);
        }
        h.children_of(node).into_iter().find_map(|c| {
            let mut p = path_to_pressable(h, c)?;
            // A reactive region's anchor takes no layout; only the views
            // that place the box count.
            if !kind.starts_with("anchor") {
                p.insert(0, kind.clone());
            }
            Some(p)
        })
    }
    let head = path_to_pressable(&f.h, f.mount(0, 0)).expect("the header holds the select-all box");
    let row = path_to_pressable(&f.h, f.mount(0, 3)).expect("a row holds its box");
    assert_eq!(head, row, "the header's box is wrapped like the rows'");
}

/// Select-all covers every row, not just the mounted ones: with 1,000 rows
/// and a handful of cells on screen, pressing it selects all 1,000.
#[test]
fn select_all_selects_every_row_mounted_or_not() {
    let f = table(1000, |r, _| r);
    let presses_before = f.h.shared.press_handlers.borrow().len();
    f.mount(0, 0);
    let press = f.h.shared.press_handlers.borrow()[presses_before].clone();
    f.h.world.enter(|| press());
    f.h.flush();
    assert_eq!(f.selection.with_untracked(|s| s.len()), 1000);
}

/// Flexible columns share the scrollport's width once it is known; fixed
/// ones keep theirs. Until then every flexible column sits at its minimum.
#[test]
fn flexible_columns_share_the_scrollports_width() {
    let f = table(10, |r, _| r);
    let g = f.grid();
    let widths = |g: &runtime_shared::primitives::virtual_grid::GridCallbacks<host_mock::Node>| {
        (0..(g.col_count)()).map(|c| (g.col_width)(c)).collect::<Vec<f32>>()
    };
    // select, name (160), email (min 80 — the resize floor), role (min 120), menu (48)
    let before = widths(&g);
    assert_eq!(before[0], SELECT_COLUMN_WIDTH_PX);
    assert_eq!((before[1], before[3], before[4]), (160.0, 120.0, 48.0));
    f.h.take_log();
    host_mock::set_virtual_grid_scrollport(f.grid_node(), Scrollport::overlay(1000.0, 400.0));
    f.h.flush();
    let after = widths(&g);
    assert!(
        f.h.take_log().iter().any(|l| l.starts_with("virtual_grid_data_changed")),
        "the grid re-lays out when the width moves"
    );
    let total: f32 = after.iter().sum();
    assert!((total - 1000.0).abs() < 0.5, "the columns fill the scrollport: {after:?}");
    assert_eq!(after[2], after[3], "email and role share the rest equally: {after:?}");
}

/// Hovering any cell tints its whole row — every cell of that row, mounted
/// separately — and no other. One shared signal drives it: a signal per
/// cell would leave the row's other cells dark.
#[test]
fn hovering_one_cell_tints_every_cell_of_its_row() {
    let f = table(10, |r, _| r.on_row_click(|_| {}));
    let (a, b, other) = (f.mount(1, 3), f.mount(2, 3), f.mount(2, 4));
    let rest = f.bg(b);
    f.hover(a, true);
    assert_ne!(f.bg(b), rest, "the row's other cell takes the hover tint");
    assert_eq!(f.bg(other), rest, "another row stays as it was");
    f.hover(a, false);
    assert_eq!(f.bg(b), rest);
}

/// Row tones reach every cell of the row.
#[test]
fn row_tone_tints_every_cell_of_the_row() {
    let f = table(10, |r, _| r.tone(|i| if i == 2 { RowTone::Danger } else { RowTone::None }));
    let (toned, plain) = (f.mount(2, 3), f.mount(2, 4));
    assert_eq!(f.bg(toned).as_deref(), Some("color-table-row-danger"));
    assert_ne!(f.bg(plain).as_deref(), Some("color-table-row-danger"));
}

/// A frozen column is opaque: rows scroll beneath it, and a transparent
/// frozen cell would show them through. A framed table's frozen cells
/// take the table's own fill.
#[test]
fn frozen_body_cells_are_opaque() {
    let f = table(10, |r, _| r);
    let pinned = f.mount(1, 3);
    assert_eq!(f.bg(pinned).as_deref(), Some("color-table-surface"));
}

/// #3646: a framed virtualized table's frozen column hides its inner edge
/// until columns scroll beneath it, as a plain one does (it drew the line
/// at rest).
#[test]
fn regression_3646_a_framed_virtual_tables_frozen_edge_hides_at_rest() {
    let f = table(10, |r, _| r);
    let name = f.mount(1, 3);
    let edge = || f.right_edges.borrow().get(&name).cloned().flatten();
    assert_eq!(edge().as_deref(), Some("transparent"), "hidden while nothing is beneath it");
    let scroll = f.grid().on_scroll.expect("the table observes the grid's scroll");
    f.h.world.enter(|| scroll(40.0, 0.0));
    f.h.flush();
    assert_ne!(edge().as_deref(), Some("transparent"), "drawn once columns scroll beneath it");
}

/// A row whose record changed under the same id gets a new cell key, so the
/// grid rebuilds it; a cell that kept its key would show the old record.
#[test]
fn regression_an_edited_row_keeps_its_old_cells() {
    let f = table(10, |r, _| r);
    let key = f.grid().cell_key;
    let before = key(2, 4);
    f.h.world.enter(|| f.rows.update(|r| { let mut r = r.clone(); r[5] = "row 5 renamed".into(); r }));
    f.h.flush();
    assert_ne!(key(2, 4), before);
    assert_eq!(key(2, 0), key(2, 0), "header keys are stable");
}

/// `on_end_reached` fires once as the reader nears the last row, and again
/// only after scrolling away and back.
#[test]
fn end_reached_fires_once_per_approach() {
    let hits = Rc::new(std::cell::Cell::new(0));
    let h2 = hits.clone();
    let f = table(100, move |r, _| r.row_height(40.0).on_end_reached(200.0, move || h2.set(h2.get() + 1)));
    host_mock::set_virtual_grid_scrollport(f.grid_node(), Scrollport::overlay(800.0, 400.0));
    f.h.flush();
    let scroll = f.grid().on_scroll.expect("the table observes the grid's scroll");
    // Content: 101 rows x 40 = 4040. Near the end once y + 400 >= 3840.
    let at = |y: f32| f.h.world.enter(|| scroll(0.0, y));
    at(1000.0);
    assert_eq!(hits.get(), 0);
    at(3500.0);
    assert_eq!(hits.get(), 1);
    at(3600.0);
    assert_eq!(hits.get(), 1, "still near the end: no second fetch");
    at(1000.0);
    at(3500.0);
    assert_eq!(hits.get(), 2, "re-armed after scrolling away");
}

/// A first page shorter than the viewport has nothing to scroll, so a
/// check that ran only on scroll never asked for the second page and the
/// rest of the rows could not be reached. The table checks when the
/// scrollport is measured and when the row count changes; a fetch that adds
/// nothing leaves it quiet.
#[test]
fn regression_end_reached_fires_when_the_first_page_fits() {
    let hits = Rc::new(std::cell::Cell::new(0));
    let h2 = hits.clone();
    let f = table(3, move |r, _| r.row_height(40.0).on_end_reached(100.0, move || h2.set(h2.get() + 1)));
    assert_eq!(hits.get(), 0, "nothing before the scrollport is known");
    host_mock::set_virtual_grid_scrollport(f.grid_node(), Scrollport::overlay(800.0, 400.0));
    f.h.flush();
    assert_eq!(hits.get(), 1, "4 rows x 40 in a 400px viewport: the end is in view");
    // The next page still fits: ask again.
    f.h.world.enter(|| f.rows.update(|r| r.iter().cloned().chain((3..6).map(|i| format!("row {i}"))).collect()));
    f.h.flush();
    assert_eq!(hits.get(), 2, "a page that still leaves the end in view asks for another");
    // A rewrite with the same count (no new rows) does not.
    f.h.world.enter(|| f.rows.update(|r| { let mut r = r.clone(); r[0] = "edited".into(); r }));
    f.h.flush();
    assert_eq!(hits.get(), 2, "no new rows: no new request");
    // Enough rows to fill and pass the threshold: quiet until scrolled.
    f.h.world.enter(|| f.rows.update(|r| r.iter().cloned().chain((6..40).map(|i| format!("row {i}"))).collect()));
    f.h.flush();
    assert_eq!(hits.get(), 2, "the end is out of view");
}

/// `TableScroller::scroll_to_row` lands the row just under the frozen
/// header, keeping the horizontal offset.
#[test]
fn scroller_lands_a_row_under_the_header() {
    let scroller = TableScroller::new();
    let s = scroller.clone();
    let f = table(100, move |r, p| {
        p.scroller = Some(s);
        r.row_height(40.0)
    });
    host_mock::take_handle_log();
    f.h.world.enter(|| scroller.scroll_to_row(&RowId::from("row 30")));
    let log = host_mock::take_handle_log();
    assert!(log.iter().any(|l| l.starts_with("scroll_to 0 1200")), "{log:?}");
}

/// The empty state shows while there are no rows and collapses once some
/// arrive — without being rebuilt, since an element can be mounted once.
#[test]
fn empty_state_follows_the_row_count() {
    let f = table(0, |r, p| {
        p.empty = Some(TableEmpty::Text("Nobody yet".into()));
        r
    });
    assert_eq!((f.grid().row_count)(), 1, "just the header");
    let roots = f.h.live_roots();
    let screen: String = roots.iter().map(|r| f.h.live_tree(*r)).collect();
    assert!(screen.contains("Nobody yet"), "{screen}");
    f.h.world.enter(|| f.rows.set(vec!["a".into()]));
    f.h.flush();
    assert_eq!((f.grid().row_count)(), 2);
}

/// REGRESSION: with no `max_height`, the grid filled the table's bounded
/// box even while it held only the header, so the empty state — mounted
/// after the grid — sank to the foot of the page instead of standing under
/// the header as the plain Table's empty row does. The grid fits its header
/// while there are no rows and fills again once rows arrive.
#[test]
fn regression_empty_state_sinks_to_the_foot_of_a_bounded_table() {
    let f = table(0, |r, p| {
        p.empty = Some(TableEmpty::Text("Nobody yet".into()));
        r
    });
    let grid: host_mock::Node = f
        .h
        .ops()
        .iter()
        .find_map(|l| l.strip_prefix("create n")?.split_once(" virtual_grid").map(|(n, _)| n.parse().unwrap()))
        .expect("the grid was created");
    let grow = || f.grows.borrow().get(&grid).copied().flatten();
    assert_eq!(grow(), Some(0.0), "an empty grid fits its header");
    f.h.world.enter(|| f.rows.set(vec!["a".into()]));
    f.h.flush();
    assert_eq!(grow(), Some(1.0), "a grid with rows fills the box");
    f.h.world.enter(|| f.rows.set(Vec::new()));
    f.h.flush();
    assert_eq!(grow(), Some(0.0));
}

#[test]
#[should_panic(expected = "on_group_reorder")]
fn a_virtualized_table_refuses_group_reorder() {
    table(10, |r, p| {
        p.on_group_reorder = Some(Rc::new(|_, _| {}));
        r
    });
}

#[test]
#[should_panic(expected = "not the children block")]
fn a_virtualized_table_refuses_children() {
    table(10, |r, p| {
        p.children = vec![ui! { view() }];
        r
    });
}

#[test]
#[should_panic(expected = "`columns` is required")]
fn a_virtualized_table_needs_columns() {
    table(10, |r, p| {
        p.columns = Vec::new();
        r
    });
}


/// REGRESSION: hovering one row restyled EVERY mounted cell. Each body
/// cell's style read the table-wide hovered-row signal, so moving the
/// pointer one row re-ran ~300 style effects — and on native each
/// re-applied style dirtied the cell's layout, so the next layout pass
/// re-laid out every cell (4-6 ms per pass while scrolling under the
/// pointer). Only the row the pointer left and the row it entered restyle.
#[test]
fn regression_hovering_one_row_restyles_every_cell() {
    let f = table(30, |r, _| r.on_row_click(|_| {}));
    let mut cells = Vec::new();
    for row in 1..=8 {
        for col in 1..=3 {
            cells.push((row, f.mount(col, row)));
        }
    }
    f.h.take_log();
    let hover_target = cells.iter().find(|(r, _)| *r == 3).unwrap().1;
    f.hover(hover_target, true);
    let restyled: std::collections::BTreeSet<usize> = f
        .h
        .take_log()
        .iter()
        .filter_map(|l| l.strip_prefix("apply_style n"))
        .filter_map(|l| l.split_whitespace().next()?.parse::<host_mock::Node>().ok())
        .filter_map(|n| cells.iter().find(|(_, c)| *c == n).map(|(r, _)| *r))
        .collect();
    assert_eq!(restyled, std::collections::BTreeSet::from([3]), "only the hovered row's cells restyle");
}

// ---------------------------------------------------------------------------
// Cell reuse: the grid points a mounted cell at another row.
// ---------------------------------------------------------------------------

impl Fixture {
    /// Point mounted cell `scope` at grid `(col, row)`, as a backend that
    /// reuses cells does, and flush.
    fn rebind(&self, scope: u64, col: usize, row: usize) {
        let r = self.h.shared.virtual_grid_recycling.borrow()[0].clone();
        self.h.world.enter(|| (r.rebind_cell)(scope, col, row));
        self.h.flush();
    }

    fn mount_scoped(&self, col: usize, row: usize) -> (host_mock::Node, u64) {
        let mount = self.grid().mount_cell;
        let out = self.h.world.enter(|| mount(col, row));
        self.h.flush();
        out
    }
}

/// The table asks the grid to reuse cells, a column's body cells sharing a
/// class and each header cell a class of its own (never pointed at a row).
#[test]
fn the_table_reuses_body_cells_by_column() {
    let f = table(100, |r, _| r);
    let r = f.h.shared.virtual_grid_recycling.borrow()[0].clone();
    assert_eq!((r.reuse_class)(2, 5), (r.reuse_class)(2, 80), "a column's body cells share a class");
    assert_ne!((r.reuse_class)(2, 5), (r.reuse_class)(3, 5), "columns differ");
    assert_ne!((r.reuse_class)(2, 0), (r.reuse_class)(2, 5), "a header cell is its own class");
}

/// `VirtualRows::new` content is built for one row: a reused cell rebuilds
/// it for the new row, on the same cell node.
#[test]
fn a_reused_cell_shows_its_new_rows_content() {
    let f = table(100, |r, _| r);
    let (node, scope) = f.mount_scoped(2, 4);
    assert!(f.text_of(node).contains("row 3 / email"), "{}", f.text_of(node));
    f.rebind(scope, 2, 61);
    assert!(f.text_of(node).contains("row 60 / email"), "{}", f.text_of(node));
}

/// `VirtualRows::reusing` content reads its row: a reused cell keeps its
/// content nodes and only the text changes.
#[test]
fn reusing_content_follows_the_row_without_a_rebuild() {
    let h = host_mock::Harness::new();
    let rows_cell = std::cell::Cell::new(None);
    let el = h.world.enter(|| {
        install_idea_theme(light_theme());
        let rows = signal((0..100).map(|i| format!("row {i}")).collect::<Vec<String>>());
        rows_cell.set(Some(rows));
        Table(TableProps {
            columns: columns(),
            virtualized: Some(VirtualRows::reusing(
                move || rows.with(|r| r.len()),
                move |i| RowId::from(rows.with(|r| r[i].clone())),
                move |row, col: &ColumnId| {
                    let col = col.as_str().to_string();
                    text(move || format!("{} / {col}", rows.with(|r| r.get(row.get()).cloned().unwrap_or_default())))
                        .into_element()
                },
            )),
            ..Default::default()
        })
    });
    let _r = h.mount(el);
    h.flush();
    let mount = h.virtual_grid(0).mount_cell;
    let (node, scope) = h.world.enter(|| mount(1, 4));
    h.flush();
    let before = h.live_tree(node);
    assert!(before.contains("row 3 / email"), "{before}");
    let r = h.shared.virtual_grid_recycling.borrow()[0].clone();
    h.world.enter(|| (r.rebind_cell)(scope, 1, 61));
    h.flush();
    let after = h.live_tree(node);
    assert!(after.contains("row 60 / email"), "{after}");
    let ids = |t: &str| t.lines().map(|l| l.trim().split(' ').next().unwrap_or("").to_string()).collect::<Vec<_>>();
    assert_eq!(ids(&before), ids(&after), "the same nodes, only the text changed");
    // Data edits reach a reused cell reactively.
    let rows = rows_cell.take().unwrap();
    h.world.enter(|| rows.update(|r| { let mut r = r.clone(); r[60] = "renamed".into(); r }));
    h.flush();
    assert!(h.live_tree(node).contains("renamed / email"), "{}", h.live_tree(node));
}

/// A reused cell's selection box, tone and hover follow the NEW row.
#[test]
fn a_reused_cell_selects_tints_and_hovers_its_new_row() {
    let f = table(100, |r, _| r.on_row_click(|_| {}).tone(|i| if i == 60 { RowTone::Danger } else { RowTone::None }));
    let (select, select_scope) = f.mount_scoped(0, 4);
    let (cell, cell_scope) = f.mount_scoped(2, 4);
    f.rebind(select_scope, 0, 61);
    f.rebind(cell_scope, 2, 61);
    assert_eq!(f.bg(cell).as_deref(), Some("color-table-row-danger"), "the new row's tone");

    // The box now toggles row 60's id, not row 3's.
    let presses = f.h.shared.press_handlers.borrow().len();
    assert!(presses > 0);
    let press = f.h.shared.press_handlers.borrow()[presses - 1].clone();
    f.h.world.enter(|| press());
    f.h.flush();
    assert_eq!(
        f.selection.with_untracked(|s| s.iter().cloned().collect::<Vec<_>>()),
        vec![RowId::from("row 60")],
        "the reused box selects its new row"
    );
    let _ = select;
}

// ---------------------------------------------------------------------------
// Drag-to-reorder (`on_reorder`).
// ---------------------------------------------------------------------------

/// A reorderable 100-row table, 40 px rows, recording every `on_reorder`
/// and applying it to the rows the way an app does.
fn reorderable() -> (Fixture, Rc<RefCell<Vec<(usize, usize)>>>) {
    reorderable_with(|_| {})
}

/// [`reorderable`], with `props` adjusting the table's props.
fn reorderable_with(props: impl FnOnce(&mut TableProps)) -> (Fixture, Rc<RefCell<Vec<(usize, usize)>>>) {
    reorderable_rows_with(props, |r| r)
}

/// [`reorderable_with`], with `rows` adjusting the rows too.
fn reorderable_rows_with(
    props: impl FnOnce(&mut TableProps),
    rows: impl FnOnce(VirtualRows) -> VirtualRows,
) -> (Fixture, Rc<RefCell<Vec<(usize, usize)>>>) {
    let moves: Rc<RefCell<Vec<(usize, usize)>>> = Rc::new(RefCell::new(Vec::new()));
    let m = moves.clone();
    let rows_cell: Rc<std::cell::Cell<Option<Signal<Vec<String>>>>> = Rc::new(std::cell::Cell::new(None));
    let rc = rows_cell.clone();
    let f = table(100, move |r, p| {
        p.on_reorder = Some(Rc::new(move |from, to| {
            m.borrow_mut().push((from, to));
            if let Some(rows) = rc.get() {
                rows.update(|v| {
                    let mut v = v.clone();
                    idea_ui::components::table::move_in_place(&mut v, from, to);
                    v
                });
            }
        }));
        props(p);
        rows(r.row_height(40.0))
    });
    rows_cell.set(Some(f.rows));
    host_mock::set_virtual_grid_scrollport(f.grid_node(), Scrollport::overlay(800.0, 400.0));
    f.h.flush();
    (f, moves)
}

fn press(phase: runtime_core::TouchPhase, y: f32, t_ms: u64) -> runtime_core::TouchEvent {
    runtime_core::TouchEvent {
        id: runtime_core::TouchId(1),
        phase,
        position: runtime_core::TouchPoint::new(10.0, 20.0 + y),
        window_position: runtime_core::TouchPoint::new(10.0, 100.0 + y),
        timestamp_ns: t_ms * 1_000_000,
        force: None,
    }
}

impl Fixture {
    /// Deliver `ev` to the touch handler on `node`.
    fn touch(&self, node: host_mock::Node, ev: runtime_core::TouchEvent) {
        let handler = self
            .h
            .shared
            .touch_handlers
            .borrow()
            .iter()
            .find(|(n, _)| *n == node)
            .map(|(_, f)| f.clone())
            .expect("the cell takes touches");
        self.h.world.enter(|| {
            handler(&ev);
        });
        self.h.flush();
    }

    /// Press `grip`, then move to each of `ys` (px from the press).
    fn drag(&self, grip: host_mock::Node, ys: &[f32]) {
        use runtime_core::TouchPhase;
        self.touch(grip, press(TouchPhase::Began, 0.0, 0));
        for (i, y) in ys.iter().enumerate() {
            self.touch(grip, press(TouchPhase::Moved, *y, 16 * (i as u64 + 1)));
        }
    }

    fn release(&self, grip: host_mock::Node, y: f32) {
        self.touch(grip, press(runtime_core::TouchPhase::Ended, y, 1_000));
    }

    /// The last translate written to `node`.
    fn translate_y(&self, log: &[String], node: host_mock::Node) -> Option<f32> {
        let prefix = format!("set_animated_f32 n{node} TranslateY ");
        log.iter().rev().find_map(|l| l.strip_prefix(&prefix)?.parse().ok())
    }

    fn scroll_to(&self, y: f32) {
        let scroll = self.grid().on_scroll.expect("the table observes the grid's scroll");
        self.h.world.enter(|| scroll(0.0, y));
        self.h.flush();
    }
}

fn settle_springs() {
    for _ in 0..240 {
        runtime_shared::animation::clock::tick_for_test(std::time::Duration::from_millis(16));
    }
}

/// `on_reorder` adds a grip column ahead of the selection column, frozen at
/// the left with it; only the grip cells take a drag.
#[test]
fn reorder_adds_a_frozen_grip_column() {
    let (f, _) = reorderable();
    let log = f.h.take_log().join("\n");
    assert!(
        log.contains(&format!("set_virtual_grid_frozen n{} top=1 bottom=0 left=3 right=1", f.grid_node())),
        "grip + selection + the pinned name column: {log}"
    );
    assert_eq!((f.grid().col_count)(), 6, "grip + selection + four columns");
    assert_eq!((f.grid().col_width)(0), idea_ui::components::table::GRIP_COLUMN_WIDTH_PX);
    let grip = f.mount(0, 3);
    let name = f.mount(2, 3);
    let takes_touch = |n| f.h.shared.touch_handlers.borrow().iter().any(|(m, _)| *m == n);
    assert!(takes_touch(grip), "the grip takes the drag");
    assert!(!takes_touch(name), "a plain cell keeps its own presses");
}

/// Dragging a row's grip: the grid keeps that row mounted while it is
/// held, the held row's cells follow the pointer, the rows it passes slide
/// up a row, and the drop reports `(from, to)` — row indices — and lets the
/// row go.
#[test]
fn dragging_a_grip_moves_the_row_and_reports_the_drop() {
    let (f, moves) = reorderable();
    // Body row 3 is grid row 4.
    let grip = f.mount(0, 4);
    let held_name = f.mount(2, 4);
    let passed = f.mount(2, 5); // body row 4: passed on the way down
    let below = f.mount(2, 8); // body row 7: not reached
    host_mock::take_handle_log();
    host_mock::take_animated_log();

    // Down 2.5 rows (a slop step first, to start the drag): row 3's centre
    // is then at 3.5 + 2.5 = 6 rows, so it lands in slot 6.
    f.drag(grip, &[12.0, 100.0]);
    let handles = host_mock::take_handle_log();
    assert!(handles.iter().any(|l| l.starts_with("keep_row_mounted Some(4)")), "{handles:?}");
    settle_springs();
    let anim = host_mock::take_animated_log();
    assert_eq!(f.translate_y(&anim, held_name), Some(100.0), "the held row follows the pointer");
    assert_eq!(f.translate_y(&anim, passed), Some(-40.0), "a row it passed moves up one");
    assert_ne!(f.translate_y(&anim, below).unwrap_or(0.0), -40.0, "a row it never reached stays");

    f.release(grip, 100.0);
    assert_eq!(*moves.borrow(), vec![(3, 6)]);
    let handles = host_mock::take_handle_log();
    assert!(handles.iter().any(|l| l.starts_with("keep_row_mounted None")), "{handles:?}");
    assert_eq!(f.rows.with(|r| r[6].clone()), "row 3", "the app moved the row");
    settle_springs();
    let anim = host_mock::take_animated_log();
    assert_eq!(f.translate_y(&anim, passed), Some(0.0), "every row back in its slot");
    assert_eq!(f.translate_y(&anim, held_name), Some(0.0));
}

/// The grid scrolling under a held row (a wheel, a fling or the
/// autoscroll) carries the row with it: the landing slot counts the scroll
/// as well as the pointer's travel.
#[test]
fn a_held_row_rides_the_scroll() {
    let (f, moves) = reorderable();
    let grip = f.mount(0, 4);
    let held_name = f.mount(2, 4);
    f.drag(grip, &[12.0, 12.0]);
    // 30 rows' worth of scroll under a still pointer.
    f.scroll_to(1200.0);
    let anim = host_mock::take_animated_log();
    assert_eq!(f.translate_y(&anim, held_name), Some(1212.0), "pointer travel plus the scroll");
    f.release(grip, 12.0);
    assert_eq!(*moves.borrow(), vec![(3, 33)], "landed 30 rows on, where it was let go");
}

/// Cells are reused while a row is held: a cell pointed at another row
/// mid-drag takes that row's offset at once, and one pointed at the held
/// row follows the pointer.
#[test]
fn a_cell_reused_mid_drag_takes_its_new_rows_offset() {
    let (f, _) = reorderable();
    let grip = f.mount(0, 4);
    let (cell, scope) = f.mount_scoped(2, 30); // body row 29, far below
    f.drag(grip, &[12.0, 100.0]); // held row 3 over slot 6
    settle_springs();
    host_mock::take_animated_log();
    f.rebind(scope, 2, 6); // now body row 5: between the gap's ends
    let anim = host_mock::take_animated_log();
    assert_eq!(f.translate_y(&anim, cell), Some(-40.0), "at once, no spring from its old row");
    f.rebind(scope, 2, 4); // the held row itself
    let anim = host_mock::take_animated_log();
    assert_eq!(f.translate_y(&anim, cell), Some(100.0));
    f.release(grip, 100.0);
}

/// A cancelled drag (the platform took the touch) reports nothing and puts
/// every row back.
#[test]
fn a_cancelled_drag_reports_nothing() {
    let (f, moves) = reorderable();
    let grip = f.mount(0, 4);
    let passed = f.mount(2, 5);
    f.drag(grip, &[12.0, 100.0]);
    f.touch(grip, press(runtime_core::TouchPhase::Cancelled, 100.0, 500));
    assert!(moves.borrow().is_empty());
    settle_springs();
    let anim = host_mock::take_animated_log();
    assert_eq!(f.translate_y(&anim, passed), Some(0.0));
    let handles = host_mock::take_handle_log();
    assert!(handles.iter().any(|l| l.starts_with("keep_row_mounted None")), "{handles:?}");
}

/// REGRESSION: the drop read the landing slot back from the `over` signal.
/// A signal write stages until the turn's flush, so a move and a release
/// delivered in the same turn (a fast flick ending in one browser task)
/// dropped the row at the PREVIOUS move's slot. Seen in Chrome as the
/// `staged-read` warning on the drop.
#[test]
fn regression_a_release_in_the_same_turn_as_the_last_move_lands_there() {
    use runtime_core::TouchPhase;
    let (f, moves) = reorderable();
    let grip = f.mount(0, 4); // body row 3
    f.drag(grip, &[12.0]);
    let handler = f
        .h
        .shared
        .touch_handlers
        .borrow()
        .iter()
        .find(|(n, _)| *n == grip)
        .map(|(_, h)| h.clone())
        .unwrap();
    // One turn: move four rows down, then let go — no flush between.
    f.h.world.enter(|| {
        handler(&press(TouchPhase::Moved, 160.0, 100));
        handler(&press(TouchPhase::Ended, 160.0, 120));
    });
    f.h.flush();
    assert_eq!(*moves.borrow(), vec![(3, 7)], "landed under the pointer, not at the last flushed slot");
}

/// REGRESSION (reported): on the drop the highlight jumped to the row that
/// took the dragged row's index and faded out there. Cells are positional:
/// the cells at the old index show the next row from the drop on, and their
/// lifted tint left over the cell sheet's 150 ms background fade. The tint
/// must leave those cells with no fade, stay on the moved row while it lands
/// in its new slot, and the fade come back once it has landed.
#[test]
fn regression_the_drop_highlight_stays_on_the_moved_row() {
    // (background token, background transition ms) per node, last applied.
    type Looks = Rc<RefCell<HashMap<host_mock::Node, (Option<String>, Option<u32>)>>>;
    let (f, moves) = reorderable();
    let looks: Looks = Rc::new(RefCell::new(HashMap::new()));
    {
        let l = looks.clone();
        f.h.set_style_line(move |node, rules| {
            let bg = rules.background.as_ref().and_then(|c| c.name().map(str::to_string));
            let fade = rules.background_transition.map(|t| t.duration_ms);
            l.borrow_mut().insert(node, (bg.clone(), fade));
            format!("apply_style n{node} bg={bg:?}")
        });
    }
    let grip = f.mount(0, 4); // body row 3
    let old_index = f.mount(2, 4); // the held row's name cell: body row 3's slot
    let new_slot = f.mount(2, 7); // body row 6
    f.drag(grip, &[12.0, 120.0]); // centre at 3.5 + 3 rows: slot 6
    let tint = looks.borrow()[&old_index].0.clone();
    assert!(tint.is_some(), "the held row is tinted");

    f.release(grip, 120.0);
    assert_eq!(*moves.borrow(), vec![(3, 6)]);
    let look = |n| looks.borrow()[&n].clone();
    assert_ne!(look(old_index).0, tint, "the old index's cells drop the tint…");
    assert_eq!(look(old_index).1, Some(0), "…at once, no fade");
    assert_eq!(look(new_slot).0, tint, "the moved row keeps the highlight while it lands");

    f.h.world.enter(settle_springs);
    f.h.flush();
    assert_ne!(look(new_slot).0, tint, "landed: the highlight goes");
    assert_ne!(look(new_slot).1, Some(0), "with the sheet's fade back");
    assert_ne!(look(old_index).1, Some(0));
}

/// REGRESSION (Timely): with `grip_on_hover`, on the drop the row that took
/// the held row's index faded its grip out — the grip at the old index is
/// positional, it showed while its row was held and belongs to the next row
/// from the drop on. It must hide there at once; the grip's fade comes back
/// once the moved row has landed.
#[test]
fn regression_the_grip_at_the_old_index_hides_without_a_fade() {
    // (opacity, opacity transition ms) per node, last applied.
    type Looks = Rc<RefCell<HashMap<host_mock::Node, (Option<f32>, Option<u32>)>>>;
    let (f, moves) = reorderable_with(|p| p.grip_on_hover = true);
    let looks: Looks = Rc::new(RefCell::new(HashMap::new()));
    {
        let l = looks.clone();
        f.h.set_style_line(move |node, rules| {
            let opacity = rules.opacity.as_ref().map(|o| *o.value());
            let fade = rules.opacity_transition.map(|t| t.duration_ms);
            l.borrow_mut().insert(node, (opacity, fade));
            format!("apply_style n{node} opacity={opacity:?}")
        });
    }
    let grip = f.mount(0, 4); // body row 3
    // The glyph inside the grip cell carries the shown/hidden opacity.
    fn styled(h: &host_mock::Harness, looks: &Looks, node: host_mock::Node) -> Option<host_mock::Node> {
        if looks.borrow().get(&node).is_some_and(|(o, _)| o.is_some()) {
            return Some(node);
        }
        h.children_of(node).into_iter().find_map(|c| styled(h, looks, c))
    }
    let glyph = || styled(&f.h, &looks, grip);
    f.drag(grip, &[12.0, 120.0]);
    let held = glyph().expect("the held row's grip is styled");
    assert_eq!(looks.borrow()[&held].0, Some(1.0), "the held row's grip shows");

    f.release(grip, 120.0);
    assert_eq!(*moves.borrow(), vec![(3, 6)]);
    assert_eq!(looks.borrow()[&held], (Some(0.0), Some(0)), "the old index's grip hides at once, no fade");

    f.h.world.enter(settle_springs);
    f.h.flush();
    assert_ne!(looks.borrow()[&held].1, Some(0), "landed: the grip's fade is back");
}

/// REGRESSION (reported): a `fill` column with a live width — a saved
/// resize — became a fixed column, so with the other columns sized too the
/// row stopped short and the rest of the table was empty. Its live width
/// is now its floor, as on a plain table: in a 1200 px scrollport, a fill
/// column saved at 300 beside a 120 px column takes 1080.
#[test]
fn regression_a_fill_column_with_a_saved_width_still_fills_the_row() {
    let saved: Rc<std::cell::Cell<Option<Signal<idea_ui::components::table::ColumnWidths>>>> = Rc::default();
    let s = saved.clone();
    let f = table(10, move |r, p| {
        p.selection = None;
        p.columns = vec![TableColumn::new("name").fill().min_width(200.0), TableColumn::new("b").width(120.0)];
        let widths = signal(idea_ui::components::table::ColumnWidths::from([(ColumnId::new("name"), 300.0)]));
        s.set(Some(widths));
        p.column_widths = Some(widths);
        r
    });
    host_mock::set_virtual_grid_scrollport(f.grid_node(), Scrollport::overlay(1200.0, 400.0));
    f.h.flush();
    let g = f.grid();
    assert_eq!(((g.col_width)(0), (g.col_width)(1)), (1080.0, 120.0));
    // Resized wider than the room: the floor holds and the grid scrolls.
    let widths = saved.get().unwrap();
    f.h.world.enter(|| widths.update(|w| { let mut w = w.clone(); w.insert(ColumnId::new("name"), 1500.0); w }));
    f.h.flush();
    assert_eq!(((g.col_width)(0), (g.col_width)(1)), (1500.0, 120.0));
}

/// A virtual table had no way to open a row's menu: its cells' press
/// handler was a tap only, and a press belongs to whoever consumes
/// `Began`, so nothing outside could listen for a hold or a right-click.
/// `on_row_menu` shares the cells' handler: a hold opens the menu and not
/// the row, a right-click opens the menu, a tap still opens the row.
#[test]
fn regression_on_row_menu_opens_on_a_hold_or_a_secondary_press() {
    use runtime_core::TouchPhase;
    host_mock::pump::install_scheduler();
    let clicks = Rc::new(RefCell::new(Vec::<usize>::new()));
    let menus = Rc::new(RefCell::new(Vec::<(usize, f32, f32)>::new()));
    let (c, m) = (clicks.clone(), menus.clone());
    let f = table(10, move |r, _| {
        r.on_row_click(move |i| c.borrow_mut().push(i))
            .on_row_menu(move |i, at| m.borrow_mut().push((i, at.x, at.y)))
    });
    let cell = f.mount(2, 3);

    // A tap opens the row.
    f.touch(cell, press(TouchPhase::Began, 0.0, 0));
    f.touch(cell, press(TouchPhase::Ended, 0.0, 100));
    assert_eq!(*clicks.borrow(), vec![2]);
    assert!(menus.borrow().is_empty());

    // A hold opens the menu at the press point, and its release does not
    // also open the row.
    f.touch(cell, press(TouchPhase::Began, 0.0, 1_000));
    host_mock::pump::pump_timers();
    f.h.flush();
    assert_eq!(*menus.borrow(), vec![(2, 10.0, 100.0)]);
    f.touch(cell, press(TouchPhase::Ended, 0.0, 1_600));
    assert_eq!(*clicks.borrow(), vec![2], "the hold is not also a click");

    // A secondary press opens the menu straight away.
    runtime_shared::set_pointer_button(runtime_core::PointerButton::Secondary);
    f.touch(cell, press(TouchPhase::Began, 5.0, 3_000));
    runtime_shared::set_pointer_button(runtime_core::PointerButton::Primary);
    assert_eq!(menus.borrow().last(), Some(&(2, 10.0, 105.0)));
    assert_eq!(*clicks.borrow(), vec![2]);
}

/// CrewForge (Safety Tips): a row's selection box had no accessible name
/// and no test id, so a screen reader announced an unnamed checkbox and a
/// test found one row's box only by its position on the row's line. Each
/// box is named from its row (`select_row_label`) and carries
/// `table-select-row`. A reused cell pointed at another row is renamed:
/// the name is set when the box is made, so the box is rebuilt for it.
#[test]
fn regression_a_row_box_is_named_from_its_row_and_follows_a_reused_cell() {
    use runtime_vocabulary::robot::{ElementKind, Query, Robot};
    Robot::new().reset();
    let t = table(20, |base, props| {
        props.select_row_label = Some(Rc::new(|id: &RowId| format!("Select {id}")));
        base
    });
    let (_, scope) = t.mount_scoped(0, 2); // the selection column, body row 1
    let boxes = || Robot::new().find_all(Query::test_id(idea_ui::SELECT_ROW_TEST_ID));
    let found = boxes();
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].label.as_deref(), Some("Select row 1"));
    assert_eq!(found[0].kind, ElementKind::Pressable, "on the box itself");

    t.rebind(scope, 0, 6);
    let found = boxes();
    assert_eq!(found.len(), 1, "one box, rebuilt in place: {found:?}");
    assert_eq!(found[0].label.as_deref(), Some("Select row 5"), "the reused cell's new row");

    // The header's box.
    t.mount(0, 0);
    let all = Robot::new().find_all(Query::test_id(idea_ui::SELECT_ALL_TEST_ID));
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].label.as_deref(), Some(idea_ui::SELECT_ALL_NAME));
}

// ---------------------------------------------------------------------------
// `drag_from_row`: the row itself starts the reorder.
// ---------------------------------------------------------------------------

/// What a `drag_from_row` fixture records: rows opened, menus opened, drags
/// started.
#[derive(Default)]
struct RowEvents {
    clicks: RefCell<Vec<usize>>,
    menus: RefCell<Vec<usize>>,
    starts: RefCell<Vec<usize>>,
}

fn drag_from_row_table() -> (Fixture, Rc<RefCell<Vec<(usize, usize)>>>, Rc<RowEvents>) {
    let events = Rc::new(RowEvents::default());
    let (e1, e2, e3) = (events.clone(), events.clone(), events.clone());
    let (f, moves) = reorderable_rows_with(
        move |p| {
            p.drag_from_row = true;
            p.on_row_drag_start = Some(Rc::new(move |row| e1.starts.borrow_mut().push(row)));
        },
        move |r| {
            r.on_row_click(move |row| e2.clicks.borrow_mut().push(row))
                .on_row_menu(move |row, _| e3.menus.borrow_mut().push(row))
        },
    );
    (f, moves, events)
}

/// CrewForge: a reorder could only start from the grip. With
/// `drag_from_row` no grip column is added, and with a mouse any cell of
/// the row picks it up once the pointer moves: the drop reorders, the app
/// hears the drag start, and the press it began as opens nothing.
#[test]
fn drag_from_row_picks_the_row_up_from_any_cell() {
    let (f, moves, events) = drag_from_row_table();
    assert_eq!((f.grid().col_count)(), 5, "selection + four columns, no grip");
    // Body row 3 is grid row 4; column 2 is "email", not frozen.
    let email = f.mount(2, 4);
    f.drag(email, &[12.0, 100.0]);
    assert_eq!(*events.starts.borrow(), vec![3], "the app hears the row picked up");
    f.release(email, 100.0);
    assert_eq!(*moves.borrow(), vec![(3, 6)]);
    assert!(events.clicks.borrow().is_empty(), "the drag's press opens nothing");
    assert!(events.menus.borrow().is_empty());
}

/// REGRESSION (CrewForge): `drag_from_row` without `on_reorder` panicked at
/// mount, so a list whose reordering is off while it is sorted another way
/// crashed the app. The rows are plain rows: no grip, a press opens the row,
/// a press that moves drags nothing.
#[test]
fn regression_drag_from_row_without_on_reorder_is_a_plain_table() {
    let events = Rc::new(RowEvents::default());
    let e = events.clone();
    let f = table(8, |rows, p| {
        p.drag_from_row = true;
        rows.on_row_click(move |row| e.clicks.borrow_mut().push(row))
    });
    assert_eq!((f.grid().col_count)(), 5, "selection + four columns, no grip");
    let email = f.mount(2, 4);
    f.touch(email, press(runtime_core::TouchPhase::Began, 0.0, 0));
    f.touch(email, press(runtime_core::TouchPhase::Ended, 0.0, 80));
    assert_eq!(*events.clicks.borrow(), vec![3], "a press opens the row");
    f.touch(email, press(runtime_core::TouchPhase::Began, 0.0, 1_000));
    f.touch(email, press(runtime_core::TouchPhase::Moved, 90.0, 1_016));
    f.touch(email, press(runtime_core::TouchPhase::Ended, 90.0, 1_032));
    assert_eq!(*events.clicks.borrow(), vec![3], "a press that moves opens nothing");
}

/// A press that does not move is still the row's click.
#[test]
fn drag_from_row_keeps_a_still_press_a_click() {
    let (f, moves, events) = drag_from_row_table();
    let email = f.mount(2, 4);
    f.touch(email, press(runtime_core::TouchPhase::Began, 0.0, 0));
    f.touch(email, press(runtime_core::TouchPhase::Ended, 0.0, 80));
    assert_eq!(*events.clicks.borrow(), vec![3]);
    assert!(moves.borrow().is_empty());
    assert!(events.starts.borrow().is_empty());
}

/// On a touch screen a swipe must scroll, so moving without a hold drags
/// nothing; a hold opens the row's menu, and moving on from it picks the
/// row up (the app closes its menu in `on_row_drag_start`).
#[test]
fn drag_from_row_on_touch_holds_for_the_menu_then_moves_to_drag() {
    use runtime_core::TouchPhase;
    host_mock::pump::install_scheduler();
    let (f, moves, events) = drag_from_row_table();
    runtime_shared::host::install_current_platform(runtime_core::Platform::Ios);
    let email = f.mount(2, 4);

    // A swipe: no hold, no drag.
    f.drag(email, &[12.0, 100.0]);
    f.touch(email, press(TouchPhase::Cancelled, 100.0, 200));
    assert!(events.starts.borrow().is_empty(), "a swipe is the scroller's");

    // Hold: the menu opens.
    f.touch(email, press(TouchPhase::Began, 0.0, 1_000));
    f.h.world.enter(host_mock::pump::pump_timers);
    f.h.flush();
    assert_eq!(*events.menus.borrow(), vec![3], "the hold opens the menu");
    assert!(events.starts.borrow().is_empty(), "and picks nothing up yet");

    // Move on from it: the row is picked up and dropped.
    for (i, y) in [12.0, 100.0].iter().enumerate() {
        f.touch(email, press(TouchPhase::Moved, *y, 1_600 + 16 * i as u64));
    }
    assert_eq!(*events.starts.borrow(), vec![3]);
    f.release(email, 100.0);
    assert_eq!(*moves.borrow(), vec![(3, 6)]);
    assert!(events.clicks.borrow().is_empty());
    runtime_shared::host::install_current_platform(runtime_core::Platform::Custom(""));
}

/// CrewForge (LumiTask #69): only `on_row_click` rows got a hover tint, and
/// a row's hover could not be read, so a ⋯ revealed on row hover could not
/// be built. `highlight_on_hover` tints without making rows clickable.
#[test]
fn regression_highlight_on_hover_tints_a_row_without_on_row_click() {
    let f = table(10, |r, _| r.highlight_on_hover());
    let (a, b, other) = (f.mount(1, 3), f.mount(2, 3), f.mount(2, 4));
    let rest = f.bg(b);
    f.hover(a, true);
    assert_ne!(f.bg(b), rest, "the row's other cell takes the hover tint");
    assert_eq!(f.bg(other), rest, "another row stays as it was");
    f.hover(a, false);
    assert_eq!(f.bg(b), rest);
}

/// `hovered_row` keeps the app's signal at the row under the pointer.
#[test]
fn hovered_row_reports_the_row_under_the_pointer() {
    let out: Rc<std::cell::Cell<Option<Signal<Option<usize>>>>> = Rc::default();
    let o = out.clone();
    let f = table(10, move |r, _| {
        let hovered = signal(None);
        o.set(Some(hovered));
        r.hovered_row(hovered)
    });
    let hovered = out.get().unwrap();
    let cell = f.mount(2, 4);
    f.hover(cell, true);
    assert_eq!(f.h.world.enter(|| hovered.get()), Some(3), "grid row 4 is body row 3");
    f.hover(cell, false);
    assert_eq!(f.h.world.enter(|| hovered.get()), None);
}

/// LumiTask #70: rows could be no tighter than `Compact`. `Dense` is, and
/// the default row height follows it.
#[test]
fn regression_dense_rows_are_shorter_than_compact() {
    let height = |density: TableDensity| {
        let f = table(10, move |r, p| {
            p.density = density;
            r
        });
        (f.grid().row_height)(1)
    };
    let (dense, compact) = (height(TableDensity::Dense), height(TableDensity::Compact));
    assert!(dense < compact, "dense {dense} under compact {compact}");
}

/// LumiTask #70: per-column overrides reach a virtualized table's body
/// cells — a `cell_inner` that grows lets a value span its column — and
/// leave the other columns and the header alone.
#[test]
fn regression_column_styles_reach_that_columns_body_cells() {
    let f = table(10, |r, _| {
        r.column_styles(|c| {
            (c.as_str() == "email").then(|| TableSlotStyles {
                cell_inner: Some(runtime_core::SlotOverride::from(runtime_core::StyleRules {
                    flex_grow: Some(runtime_core::Tokenized::Literal(7.0)),
                    ..Default::default()
                })),
                ..Default::default()
            })
        })
    });
    fn subtree(h: &host_mock::Harness, node: host_mock::Node, out: &mut Vec<host_mock::Node>) {
        out.push(node);
        for c in h.children_of(node) {
            subtree(h, c, out);
        }
    }
    let grown = |node: host_mock::Node| {
        let mut nodes = Vec::new();
        subtree(&f.h, node, &mut nodes);
        nodes.into_iter().any(|n| f.grows.borrow().get(&n).copied().flatten() == Some(7.0))
    };
    // Grid columns: select, name, email, role, menu.
    assert!(grown(f.mount(2, 3)), "the email column's body cell takes its override");
    assert!(!grown(f.mount(3, 3)), "another column does not");
    assert!(!grown(f.mount(2, 0)), "nor does the header");
}

/// LumiTask #68: the header was labels only. `header_cell` puts the app's
/// content in a column's header in place of its label.
#[test]
fn regression_header_cell_content_replaces_a_columns_label() {
    let f = table(10, |r, _| {
        r.header_cell(|c| (c.as_str() == "menu").then(|| ui! { text { "add field".to_string() } }))
    });
    // Grid columns: select, name, email, role, menu.
    let menu = f.mount(4, 0);
    assert!(f.text_of(menu).contains("add field"), "{}", f.text_of(menu));
    let name = f.mount(1, 0);
    assert!(f.text_of(name).contains("Name"), "other columns keep their label: {}", f.text_of(name));
}

/// LumiTask #71: folding rows meant rebuilding the row list. `hidden(i)`
/// folds a row in place: its grid row takes no height, and a fold is a
/// signal write that keeps the count and identities.
#[test]
fn regression_hidden_rows_fold_in_place() {
    let out: Rc<std::cell::Cell<Option<Signal<bool>>>> = Rc::default();
    let o = out.clone();
    let f = table(10, move |r, _| {
        let folded = signal(true);
        o.set(Some(folded));
        r.row_height(40.0).hidden(move |i| folded.get() && (3..6).contains(&i))
    });
    let folded = out.get().unwrap();
    let g = f.grid();
    let heights = || (0..=10).map(|r| (g.row_height)(r)).collect::<Vec<f32>>();
    // Grid row 0 is the header; body rows 3..6 are grid rows 4..7.
    assert_eq!(heights(), vec![40.0, 40.0, 40.0, 40.0, 0.0, 0.0, 0.0, 40.0, 40.0, 40.0, 40.0]);
    assert_eq!((g.row_count)(), 11, "folding keeps the rows");
    f.h.world.enter(|| folded.set(false));
    f.h.flush();
    assert!(heights().iter().all(|h| *h == 40.0), "unfolded: every row has its height");
}

/// A folded row's content is shorter by its rows: `on_end_reached` and the
/// scroller measure what is shown.
#[test]
fn hidden_rows_are_left_out_of_end_reached_and_scroll_to_row() {
    let hits = Rc::new(std::cell::Cell::new(0));
    let h2 = hits.clone();
    let scroller = TableScroller::new();
    let s = scroller.clone();
    let f = table(100, move |r, p| {
        p.scroller = Some(s);
        r.row_height(40.0).hidden(|i| i < 50).on_end_reached(100.0, move || h2.set(h2.get() + 1))
    });
    host_mock::set_virtual_grid_scrollport(f.grid_node(), Scrollport::overlay(800.0, 400.0));
    f.h.flush();
    let scroll = f.grid().on_scroll.expect("the table observes the grid's scroll");
    // 50 shown rows + header = 51 x 40 = 2040: near the end once y + 400 >= 1940.
    f.h.world.enter(|| scroll(0.0, 1600.0));
    assert_eq!(hits.get(), 1, "the end is where the shown rows end");
    host_mock::take_handle_log();
    f.h.world.enter(|| scroller.scroll_to_row(&RowId::from("row 60")));
    let log = host_mock::take_handle_log();
    assert!(log.iter().any(|l| l.starts_with("scroll_to 0 400")), "10 shown rows above row 60: {log:?}");
}

/// Folding and dragging don't mix: a drag measures rows by one height.
#[test]
#[should_panic(expected = "VirtualRows::hidden")]
fn hidden_rows_refuse_on_reorder() {
    let _ = table(10, |r, p| {
        p.on_reorder = Some(Rc::new(|_, _| {}));
        r.hidden(|_| false)
    });
}

/// A pointer event at `x` px right of the press, for a header drag.
fn press_x(phase: runtime_core::TouchPhase, x: f32, t_ms: u64) -> runtime_core::TouchEvent {
    runtime_core::TouchEvent {
        id: runtime_core::TouchId(1),
        phase,
        position: runtime_core::TouchPoint::new(10.0 + x, 12.0),
        window_position: runtime_core::TouchPoint::new(300.0 + x, 50.0),
        timestamp_ns: t_ms * 1_000_000,
        force: None,
    }
}

impl Fixture {
    /// The last sideways translate written to `node`.
    fn translate_x(&self, log: &[String], node: host_mock::Node) -> Option<f32> {
        let prefix = format!("set_animated_f32 n{node} TranslateX ");
        log.iter().rev().find_map(|l| l.strip_prefix(&prefix)?.parse().ok())
    }
}

/// A virtualized table with `on_column_reorder`, recording each move. Grid
/// columns: selection (0), name (1, frozen), email (2), role (3), menu (4,
/// frozen).
fn column_reorderable() -> (Fixture, Rc<RefCell<Vec<(String, usize)>>>) {
    let moves: Rc<RefCell<Vec<(String, usize)>>> = Rc::new(RefCell::new(Vec::new()));
    let m = moves.clone();
    let f = table(100, move |r, p| {
        p.on_column_reorder =
            Some(Rc::new(move |id: ColumnId, to| m.borrow_mut().push((id.as_str().to_string(), to))));
        r.row_height(40.0)
    });
    host_mock::set_virtual_grid_scrollport(f.grid_node(), Scrollport::overlay(800.0, 400.0));
    f.h.flush();
    (f, moves)
}

/// LumiTask #78: a virtualized table refused `on_column_reorder` with a
/// panic. Dragging a header now keeps its column mounted while held, moves
/// every mounted cell of the column with the pointer, slides the column it
/// passes aside by the held one's width, and reports the author index on
/// the drop.
#[test]
fn regression_dragging_a_virtual_header_moves_the_column() {
    use runtime_core::TouchPhase;
    let (f, moves) = column_reorderable();
    let email_w = (f.grid().col_width)(2);
    let email_head = f.mount(2, 0);
    let email_body = f.mount(2, 5);
    let role_body = f.mount(3, 5);
    let name_body = f.mount(1, 5);
    host_mock::take_handle_log();
    host_mock::take_animated_log();

    // Press, a slop step, then far right: clamped to the run's last column.
    f.touch(email_head, press_x(TouchPhase::Began, 0.0, 0));
    f.touch(email_head, press_x(TouchPhase::Moved, 12.0, 16));
    f.touch(email_head, press_x(TouchPhase::Moved, 300.0, 32));
    let handles = host_mock::take_handle_log();
    assert!(handles.iter().any(|l| l.starts_with("keep_col_mounted Some(2)")), "{handles:?}");
    settle_springs();
    let anim = host_mock::take_animated_log();
    assert_eq!(f.translate_x(&anim, email_body), Some(300.0), "the held column follows the pointer");
    assert_eq!(f.translate_x(&anim, email_head), Some(300.0), "its header too");
    assert_eq!(f.translate_x(&anim, role_body), Some(-email_w), "the column it passed slides over");
    assert_eq!(f.translate_x(&anim, name_body), None, "a frozen column never moves");

    f.touch(email_head, press_x(TouchPhase::Ended, 300.0, 1_000));
    assert_eq!(*moves.borrow(), vec![("email".to_string(), 2)], "email to author index 2, role's");
    let handles = host_mock::take_handle_log();
    assert!(handles.iter().any(|l| l.starts_with("keep_col_mounted None")), "{handles:?}");
    settle_springs();
    let anim = host_mock::take_animated_log();
    assert_eq!(f.translate_x(&anim, role_body), Some(0.0), "every column back in its slot");
}

/// A cell of the held column mounted mid-drag (scrolled into view) takes
/// the column's offset at once, and only movable headers take a drag.
#[test]
fn a_cell_mounted_mid_drag_joins_its_column_and_frozen_headers_take_no_drag() {
    use runtime_core::TouchPhase;
    // The bound value reaches a freshly mounted cell from a 0-delay timer.
    host_mock::pump::install_scheduler();
    let (f, _moves) = column_reorderable();
    let takes_touch = |n| f.h.shared.touch_handlers.borrow().iter().any(|(m, _)| *m == n);
    let name_head = f.mount(1, 0);
    assert!(!takes_touch(name_head), "a frozen column's header starts no drag");
    let email_head = f.mount(2, 0);
    f.touch(email_head, press_x(TouchPhase::Began, 0.0, 0));
    f.touch(email_head, press_x(TouchPhase::Moved, 12.0, 16));
    f.touch(email_head, press_x(TouchPhase::Moved, 40.0, 32));
    host_mock::take_animated_log();
    let late = f.mount(2, 30);
    // The bound value is applied once the cell's ref fills, a turn later.
    f.h.world.enter(host_mock::pump::pump_timers);
    f.h.flush();
    let anim = host_mock::take_animated_log();
    assert_eq!(f.translate_x(&anim, late), Some(40.0), "placed with its column, no spring from 0");
    f.touch(email_head, press_x(TouchPhase::Cancelled, 40.0, 100));
}

// ---------------------------------------------------------------------------
// Data updates: which mounted cells a change to the rows rebuilds.
// ---------------------------------------------------------------------------

/// A table whose `VirtualRows::new` cells count how often they are built,
/// with `version` (when given) as `VirtualRows::row_version`.
struct Counted {
    h: host_mock::Harness,
    _realized: Realized,
    rows: Signal<Vec<(String, u64)>>,
    builds: Rc<std::cell::Cell<usize>>,
}

fn counted(count: usize, versioned: bool) -> Counted {
    let h = host_mock::Harness::new();
    let builds = Rc::new(std::cell::Cell::new(0usize));
    let cell = std::cell::Cell::new(None);
    let b = builds.clone();
    let el = h.world.enter(|| {
        install_idea_theme(light_theme());
        let rows = signal((0..count).map(|i| (format!("row {i}"), 0u64)).collect::<Vec<(String, u64)>>());
        cell.set(Some(rows));
        let mut source = VirtualRows::new(
            move || rows.with(|r| r.len()),
            move |i| RowId::from(rows.with(|r| r[i].0.clone())),
            move |i, col: &ColumnId| {
                b.set(b.get() + 1);
                let s = rows.with(|r| format!("{} v{} / {}", r[i].0, r[i].1, col.as_str()));
                ui! { text { s } }
            },
        );
        if versioned {
            source = source.row_version(move |i| rows.with(|r| r[i].1));
        }
        // Endless paging, as CrewForge's lists are: the page that follows a
        // request is the one whose rows may be kept.
        source = source.row_height(40.0).on_end_reached(200.0, || {});
        Table(TableProps { columns: columns(), virtualized: Some(source), ..Default::default() })
    });
    let realized = h.mount(el);
    h.flush();
    Counted { h, _realized: realized, rows: cell.take().unwrap(), builds }
}

impl Counted {
    /// Mount body rows `rows` of author columns 0..4, as a backend filling
    /// its window does; returns the builds that took.
    fn mount_rows(&self, rows: std::ops::RangeInclusive<usize>) -> usize {
        let before = self.builds.get();
        let mount = self.h.virtual_grid(0).mount_cell;
        for row in rows {
            for col in 0..4 {
                self.h.world.enter(|| mount(col, row));
            }
        }
        self.h.flush();
        self.builds.get() - before
    }

    /// Scroll to the end, so the table asks for the next page.
    fn reach_end(&self) {
        let node = *self
            .h
            .shared
            .kinds
            .borrow()
            .iter()
            .find(|(_, k)| k.starts_with("virtual_grid"))
            .expect("the table mounted a virtual_grid")
            .0;
        host_mock::set_virtual_grid_scrollport(node, Scrollport::overlay(800.0, 400.0));
        self.h.flush();
        let scroll = self.h.virtual_grid(0).on_scroll.expect("the table observes the grid's scroll");
        let len = self.h.world.enter(|| self.rows.with(|r| r.len()));
        self.h.world.enter(|| scroll(0.0, (len as f32 + 1.0) * 40.0 - 400.0));
        self.h.flush();
    }

    /// Change the rows and count the cell builds that follow.
    fn update(&self, f: impl FnOnce(&mut Vec<(String, u64)>)) -> usize {
        let before = self.builds.get();
        self.h.world.enter(|| {
            self.rows.update(|r| {
                let mut r = r.clone();
                f(&mut r);
                r
            })
        });
        self.h.flush();
        self.builds.get() - before
    }
}

/// REGRESSION (#328): the next page landing rebuilt every mounted cell. One
/// generation counter moved for every row on any change to the rows, and a
/// `VirtualRows::new` cell's content is keyed on its row's generation, so
/// appending a page at the end (endless paging) rebuilt all ~560 mounted
/// cells of CrewForge's Equipment list — a 175–196 ms long task. Rows that
/// were already there keep their cells; an edit in place still rebuilds.
#[test]
fn regression_appending_a_page_rebuilds_no_mounted_cell() {
    let t = counted(50, false);
    assert_eq!(t.mount_rows(1..=20), 80, "20 rows x 4 columns built once");
    let key = t.h.virtual_grid(0).cell_key;
    let before = key(2, 5);
    t.reach_end();
    let rebuilt = t.update(|r| r.extend((50..100).map(|i| (format!("row {i}"), 0))));
    assert_eq!(rebuilt, 0, "the requested page of 50 rows rebuilt {rebuilt} mounted cells");
    assert_eq!(key(2, 5), before, "a kept row keeps its cell key");
    // An edit in place, with no versions to say which row: every mounted
    // cell rebuilds, so none shows stale data.
    let rebuilt = t.update(|r| r[3].0 = "row 3 renamed".into());
    assert_eq!(rebuilt, 80, "an edit with no row versions rebuilds every mounted cell");
}

/// An app that adds a row on its own (not the page `on_end_reached` asked
/// for) may edit rows above it in the same update: with no row versions
/// to say which, every mounted cell rebuilds, so none shows stale data.
/// Keeping the rows' cells there left an edited row showing its old text.
#[test]
fn regression_an_append_the_table_did_not_ask_for_rebuilds_edited_rows() {
    let t = counted(50, false);
    assert_eq!(t.mount_rows(1..=20), 80);
    // Row 3's data changes, its id does not.
    let rebuilt = t.update(|r| {
        r[3].1 += 1;
        r.push(("row new".into(), 0));
    });
    assert_eq!(rebuilt, 80, "the edit shows: every mounted cell rebuilt");
}

/// With `VirtualRows::row_version`, an edit rebuilds only the edited row's
/// cells — and an update that edits a row AND appends rows still rebuilds
/// the edited one.
#[test]
fn row_versions_rebuild_only_the_rows_that_changed() {
    let t = counted(50, true);
    assert_eq!(t.mount_rows(1..=20), 80);
    let rebuilt = t.update(|r| r[3].1 += 1);
    assert_eq!(rebuilt, 4, "row 3's four cells, and no other");
    let rebuilt = t.update(|r| {
        r[7].1 += 1;
        r.extend((50..60).map(|i| (format!("row {i}"), 0)));
    });
    assert_eq!(rebuilt, 4, "the edited row rebuilds though the update also appended");
}

/// The nodes built when mounted cell `scope` (author column 1) is pointed
/// from grid row 4 to grid row 61, and its text after.
fn rebind_builds(rows: impl FnOnce(Signal<Vec<String>>) -> VirtualRows) -> (usize, String) {
    let h = host_mock::Harness::new();
    let el = h.world.enter(|| {
        install_idea_theme(light_theme());
        let data = signal((0..100).map(|i| format!("row {i}")).collect::<Vec<String>>());
        Table(TableProps { columns: columns(), virtualized: Some(rows(data)), ..Default::default() })
    });
    let _r = h.mount(el);
    h.flush();
    let mount = h.virtual_grid(0).mount_cell;
    let (node, scope) = h.world.enter(|| mount(1, 4));
    h.flush();
    assert!(h.live_tree(node).contains("row 3 / email"), "{}", h.live_tree(node));
    h.take_log();
    let r = h.shared.virtual_grid_recycling.borrow()[0].clone();
    h.world.enter(|| (r.rebind_cell)(scope, 1, 61));
    h.flush();
    let created = h.take_log().iter().filter(|l| l.starts_with("create ")).count();
    (created, h.live_tree(node))
}

/// REGRESSION (#329): a reused `VirtualRows::new` cell rebuilds its whole
/// content on every rebind (realize, styles, new nodes), so recycling saved
/// little for a table of text. `VirtualRows::text` cells build once: a
/// rebind changes the text and builds no node.
#[test]
fn regression_a_reused_text_cell_builds_no_nodes() {
    let label = |rows: Signal<Vec<String>>, i: usize, col: &ColumnId| {
        format!("{} / {}", rows.with(|r| r[i].clone()), col.as_str())
    };
    let (fixed, text) = rebind_builds(|rows| {
        VirtualRows::new(
            move || rows.with(|r| r.len()),
            move |i| RowId::from(rows.with(|r| r[i].clone())),
            move |i, col: &ColumnId| {
                let s = label(rows, i, col);
                ui! { text { s } }
            },
        )
    });
    assert!(text.contains("row 60 / email"), "{text}");
    assert!(fixed > 0, "a `new` cell rebuilds its content");
    let (reused, text) = rebind_builds(|rows| {
        VirtualRows::text(
            move || rows.with(|r| r.len()),
            move |i| RowId::from(rows.with(|r| r[i].clone())),
            move |i, col| label(rows, i, col),
        )
    });
    assert!(text.contains("row 60 / email"), "{text}");
    assert_eq!(reused, 0, "a text cell rebinds in place ({fixed} nodes for a `new` cell)");
}

/// A `VirtualRows::text` cell follows an edit to its row's data in place.
#[test]
fn a_text_cell_follows_its_rows_data() {
    let h = host_mock::Harness::new();
    let data = std::cell::Cell::new(None);
    let el = h.world.enter(|| {
        install_idea_theme(light_theme());
        let rows = signal((0..10).map(|i| format!("row {i}")).collect::<Vec<String>>());
        data.set(Some(rows));
        Table(TableProps {
            columns: columns(),
            virtualized: Some(VirtualRows::text(
                move || rows.with(|r| r.len()),
                move |i| RowId::from(format!("r{i}")),
                move |i, _| rows.with(|r| r[i].clone()),
            )),
            ..Default::default()
        })
    });
    let _r = h.mount(el);
    h.flush();
    let mount = h.virtual_grid(0).mount_cell;
    let (node, _) = h.world.enter(|| mount(1, 3));
    h.flush();
    let rows = data.take().unwrap();
    h.take_log();
    h.world.enter(|| rows.update(|r| { let mut r = r.clone(); r[2] = "renamed".into(); r }));
    h.flush();
    assert!(h.live_tree(node).contains("renamed"), "{}", h.live_tree(node));
}

/// REGRESSION (#331): the table's scroll handler asked the grid for its
/// scrollport on every scroll. On web that reads the box's layout and
/// computed borders inside the scroll event, after the grid has mounted
/// and placed cells, forcing a second layout per scroll. The table keeps
/// the scrollport the grid reports and asks for nothing on a scroll.
#[test]
fn regression_a_scroll_asks_the_grid_for_nothing() {
    let hits = Rc::new(std::cell::Cell::new(0));
    let h2 = hits.clone();
    let f = table(100, move |r, _| r.row_height(40.0).on_end_reached(200.0, move || h2.set(h2.get() + 1)));
    host_mock::set_virtual_grid_scrollport(f.grid_node(), Scrollport::overlay(800.0, 400.0));
    f.h.flush();
    let scroll = f.grid().on_scroll.expect("the table observes the grid's scroll");
    host_mock::take_handle_log();
    f.h.world.enter(|| scroll(0.0, 3500.0));
    let asked = host_mock::take_handle_log();
    assert!(!asked.iter().any(|l| l.contains("scrollport")), "a scroll read the scrollport: {asked:?}");
    assert_eq!(hits.get(), 1, "the end check still sees the viewport");
}

/// REGRESSION (#330): the table asked the grid for half a viewport of
/// overscan on BOTH axes, so a vertical scroll built every new row's cells
/// for the columns half a viewport past each side edge too. Rows keep half
/// a viewport; columns take a tenth.
#[test]
fn regression_the_table_overscans_rows_not_columns() {
    let f = table(100, |r, _| r);
    let log = f.h.take_log().join("\n");
    let create = log.lines().find(|l| l.contains("virtual_grid cols=")).expect("the grid was created");
    assert!(create.ends_with("overscan=0.1,0.5"), "{create}");
}

#[test]
fn recycled_faded_row_resets_opacity_on_the_same_body_cell() {
    use runtime_core::{Easing, Transition};
    let arrival = std::cell::Cell::new(None);
    let fade = Transition::new(180, Easing::EaseOut);
    let f = table(100, |rows, _| {
        let alpha = signal(0.25);
        arrival.set(Some(alpha));
        rows.row_opacity(move |i| if i == 3 { alpha.get() } else { 1.25 })
            .row_opacity_transition(fade)
    });
    let styles = Rc::new(RefCell::new(HashMap::new()));
    let seen = styles.clone();
    f.h.set_style_line(move |node, rules| {
        let alpha = rules.opacity.as_ref().map(|v| *v.value());
        seen.borrow_mut().insert(node, (alpha, rules.opacity_transition));
        String::new()
    });
    let (node, scope) = f.mount_scoped(2, 4);
    assert_eq!(styles.borrow()[&node], (Some(0.25), Some(fade)));
    let pinned = f.mount(1, 4);
    assert_eq!(styles.borrow()[&pinned], (Some(0.25), Some(fade)));
    let header = f.mount(2, 0);
    assert_ne!(styles.borrow()[&header].1, Some(fade));
    f.rebind(scope, 2, 61);
    assert_eq!(styles.borrow()[&node], (Some(1.0), Some(fade)));
    f.h.world.enter(|| arrival.get().unwrap().set(-0.5));
    f.h.flush();
    assert_eq!(styles.borrow()[&pinned].0, Some(0.0));
    assert_eq!(styles.borrow()[&node].0, Some(1.0));
}
