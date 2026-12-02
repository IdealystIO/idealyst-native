//! `Table(on_column_reorder = …)` on `host-mock`: a header drag moves a
//! column, the columns it passes slide aside, and the drop reports the
//! column and its new index. LumiTask #16 (CrewForge: reorder custom-field
//! columns in the table directly).

use std::cell::RefCell;
use std::rc::Rc;

use idea_theme::theme::{install_idea_theme, light_theme};
use idea_ui::components::table::{ColumnId, ColumnPin, Table, TableCell, TableColumn, TableProps, TableRow, TableRowProps};
use runtime_core::{TouchEvent, TouchId, TouchPhase, TouchPoint, ViewportRect};

type Moves = Rc<RefCell<Vec<(String, usize)>>>;

fn cell(text: &str, header: bool) -> runtime_core::Element {
    TableCell(idea_ui::components::table::TableCellProps {
        header,
        text: runtime_core::Reactive::Static(Some(text.to_string())),
        ..Default::default()
    })
}

fn row(cells: &[&str], header: bool) -> runtime_core::Element {
    TableRow(TableRowProps { children: cells.iter().map(|c| cell(c, header)).collect(), ..Default::default() })
}

fn mount() -> (host_mock::Harness, runtime_scene::Realized<host_mock::Node>, Moves) {
    host_mock::pump::install_scheduler();
    let h = host_mock::Harness::new();
    let moves: Moves = Rc::default();
    let m = moves.clone();
    let tree = h.world.enter(|| {
        install_idea_theme(light_theme());
        Table(TableProps {
            columns: vec![
                TableColumn::new("name").width(100.0).pinned(ColumnPin::Left),
                TableColumn::new("a").width(100.0),
                TableColumn::new("b").width(100.0),
                TableColumn::new("c").width(100.0),
                TableColumn::actions("menu"),
            ],
            on_column_reorder: Some(Rc::new(move |id: ColumnId, to| m.borrow_mut().push((id.as_str().to_string(), to)))),
            children: vec![
                row(&["Name", "A", "B", "C", ""], true),
                row(&["n1", "a1", "b1", "c1", "⋮"], false),
            ],
            ..Default::default()
        })
    });
    h.flush();
    let realized = h.mount(tree);
    h.flush();
    (h, realized, moves)
}

/// The nodes whose touch handlers the header cells installed, in order.
fn touch_nodes(h: &host_mock::Harness) -> Vec<host_mock::Node> {
    h.shared.touch_handlers.borrow().iter().map(|(n, _)| *n).collect()
}

fn touch(h: &host_mock::Harness, node: host_mock::Node, phase: TouchPhase, x: f32, t_ms: u64) {
    let handler = h
        .shared
        .touch_handlers
        .borrow()
        .iter()
        .find(|(n, _)| *n == node)
        .map(|(_, f)| f.clone())
        .expect("the header cell takes touches");
    let ev = TouchEvent {
        id: TouchId(1),
        phase,
        position: TouchPoint::new(x - 100.0, 20.0),
        window_position: TouchPoint::new(x, 20.0),
        timestamp_ns: t_ms * 1_000_000,
        force: None,
    };
    h.world.enter(|| {
        handler(&ev);
    });
    h.flush();
}

fn settle() {
    for _ in 0..240 {
        runtime_shared::animation::clock::tick_for_test(std::time::Duration::from_millis(16));
    }
}

fn translate_x(log: &[String], node: host_mock::Node) -> Option<f32> {
    let prefix = format!("set_animated_f32 n{node} TranslateX ");
    log.iter().rev().find_map(|l| l.strip_prefix(&prefix)?.parse().ok())
}

/// Only the movable columns' headers take the drag: not the frozen name
/// column, not the actions column.
#[test]
fn only_movable_columns_headers_take_the_drag() {
    let (h, _r, _) = mount();
    assert_eq!(touch_nodes(&h).len(), 3, "a, b and c");
}

/// LumiTask #16: dragging column `a`'s header over `c` slides `b` and `c`
/// aside by its width and, on the drop, reports `a` at index 3.
#[test]
fn regression_dragging_a_header_moves_the_column() {
    let (h, _r, moves) = mount();
    let heads = touch_nodes(&h);
    for (i, node) in heads.iter().enumerate() {
        let x = 100.0 + 100.0 * i as f32;
        h.place(*node, ViewportRect { x, y: 0.0, width: 100.0, height: 40.0 });
    }
    settle();
    host_mock::take_animated_log();
    // Press `a` at x 150, pass the slop, then over `c` (x 300..400).
    touch(&h, heads[0], TouchPhase::Began, 150.0, 0);
    touch(&h, heads[0], TouchPhase::Moved, 170.0, 16);
    touch(&h, heads[0], TouchPhase::Moved, 350.0, 32);
    settle();
    let anim = host_mock::take_animated_log();
    let held: Vec<&String> = anim.iter().filter(|l| l.starts_with(&format!("set_animated_f32 n{} ", heads[0]))).collect();
    assert_eq!(translate_x(&anim, heads[0]), Some(200.0), "the held column follows the pointer: {held:#?}");
    assert_eq!(translate_x(&anim, heads[1]), Some(-100.0), "b slides left by a's width:\n{anim:#?}");
    assert_eq!(translate_x(&anim, heads[2]), Some(-100.0), "c too");
    touch(&h, heads[0], TouchPhase::Ended, 350.0, 48);
    assert_eq!(*moves.borrow(), vec![("a".to_string(), 3)], "a lands at c's index among the columns");
    settle();
    let anim = host_mock::take_animated_log();
    assert_eq!(translate_x(&anim, heads[1]), Some(0.0), "back in place once dropped");
}

/// A click on a header that never moves past the slop starts no drag and
/// reports nothing.
#[test]
fn a_click_on_a_header_moves_nothing() {
    let (h, _r, moves) = mount();
    let heads = touch_nodes(&h);
    touch(&h, heads[1], TouchPhase::Began, 250.0, 0);
    touch(&h, heads[1], TouchPhase::Ended, 251.0, 80);
    assert!(moves.borrow().is_empty());
}

/// Without a column model there is nothing to move.
#[test]
#[should_panic(expected = "on_column_reorder")]
fn column_reorder_needs_columns() {
    let h = host_mock::Harness::new();
    h.world.enter(|| {
        install_idea_theme(light_theme());
        Table(TableProps {
            on_column_reorder: Some(Rc::new(|_, _| {})),
            children: vec![row(&["A"], true)],
            ..Default::default()
        })
    });
}

