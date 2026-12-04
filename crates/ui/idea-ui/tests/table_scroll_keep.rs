//! A built `Table` keeps its scroll offset across a rebuild through its
//! `TableScroller` (LumiTask #322).
//!
//! A built table takes its rows at mount, so an app showing changed data
//! rebuilds it, and the new scroller started at 0: every save lost the
//! horizontal (and vertical) position. The recording host has no real
//! scrolling, so these tests play the backend: a user scroll is the
//! scroller's `on_scroll` handler called by hand, and a layout pass is
//! `host_mock::fire_layouts`. What the table does about it shows in the
//! handle log as `scroll_to x y`.

use host_mock::Harness;
use idea_ui::{install_idea_theme, light_theme, Table, TableCell, TableRow, TableScroller};
use runtime_core::{signal, ui, Element, Signal};

fn mount(h: &Harness, build: impl FnOnce() -> Element) -> runtime_scene::Realized<u32> {
    let tree = h.world.enter(|| {
        install_idea_theme(light_theme());
        build()
    });
    let realized = h.mount(tree);
    h.flush();
    realized
}

/// The repro: a `scroll_x` table of columns wider than its 600px box, rebuilt by a `match` on its
/// rows, holding a scroller made outside the rebuilt region.
fn wide_table(rows: Signal<Vec<i32>>, scroller: TableScroller) -> Element {
    ui! {
        match rows.get() {
            rows => { { table_of(rows.clone(), scroller.clone()) } }
        }
    }
}

fn table_of(rows: Vec<i32>, scroller: TableScroller) -> Element {
    ui! {
        Table(scroll_x = true, scroller = Some(scroller)) {
            for r in rows {
                TableRow {
                    TableCell(width = Some(450.0), text = Some(format!("{r}-a")))
                    TableCell(width = Some(450.0), text = Some(format!("{r}-b")))
                    TableCell(width = Some(450.0), text = Some(format!("{r}-c")))
                    TableCell(width = Some(450.0), text = Some(format!("{r}-d")))
                }
            }
        }
    }
}

fn scroll_tos(log: &[String]) -> Vec<&String> {
    log.iter().filter(|l| l.starts_with("scroll_to ")).collect()
}

#[test]
fn regression_a_rebuilt_table_keeps_its_scroll_offset() {
    let h = Harness::new();
    let rows = h.world.enter(|| signal(vec![1, 2, 3]));
    let scroller = TableScroller::new();
    let held = scroller.clone();
    let _r = mount(&h, move || wide_table(rows, held));
    host_mock::fire_layouts(600.0, 40.0);
    host_mock::take_handle_log();
    assert!(scroll_tos(&[]).is_empty());

    // The user scrolls the columns right.
    let scrolled = h.scroll_handler(h.scroll_view_count() - 1).expect("the table's scroller reports its offset");
    h.world.enter(|| scrolled(420.0, 0.0));
    assert_eq!(scroller.offset(), (420.0, 0.0));

    // A save changes a row: the table rebuilds with a new scroller.
    h.world.enter(|| rows.set(vec![2, 2, 3]));
    h.flush();
    let fresh = h.scroll_handler(h.scroll_view_count() - 1).expect("the rebuilt table's scroller");
    // A new scroller reports its starting 0 before it has any content: that
    // must not overwrite the offset it is about to take.
    h.world.enter(|| fresh(0.0, 0.0));
    host_mock::take_handle_log();
    host_mock::fire_layouts(600.0, 40.0);
    let log = host_mock::take_handle_log();
    assert_eq!(
        scroll_tos(&log).iter().map(|l| l.split(" n").next().unwrap()).collect::<Vec<_>>(),
        ["scroll_to 420 0"],
        "the rebuilt table starts where the old one was, once its rows lay out: {log:?}"
    );

    // Only once: a later layout (a resize) leaves the user's scroll alone.
    host_mock::fire_layouts(800.0, 40.0);
    assert!(scroll_tos(&host_mock::take_handle_log()).is_empty());
}

#[test]
fn set_offset_moves_the_table_and_where_the_next_one_starts() {
    let h = Harness::new();
    let rows = h.world.enter(|| signal(vec![1, 2, 3]));
    let scroller = TableScroller::new();
    let held = scroller.clone();
    let _r = mount(&h, move || wide_table(rows, held));
    host_mock::fire_layouts(600.0, 40.0);
    host_mock::take_handle_log();

    scroller.set_offset(300.0, 0.0);
    let log = host_mock::take_handle_log();
    assert_eq!(scroll_tos(&log).len(), 1, "the mounted table moves: {log:?}");
    assert!(scroll_tos(&log)[0].starts_with("scroll_to 300 0"));

    // Back to the top before showing unrelated rows: the next table starts at 0.
    scroller.set_offset(0.0, 0.0);
    h.world.enter(|| rows.set(vec![7, 8]));
    h.flush();
    host_mock::take_handle_log();
    host_mock::fire_layouts(600.0, 40.0);
    assert!(scroll_tos(&host_mock::take_handle_log()).is_empty(), "nothing to restore at 0");
    assert_eq!(scroller.offset(), (0.0, 0.0));
}
