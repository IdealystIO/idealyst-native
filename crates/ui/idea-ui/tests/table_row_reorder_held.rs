//! A plain table's row drag (`Table(on_reorder = …)`) on `host-mock`: the
//! held row stays under the pointer while it crosses other rows.

use std::rc::Rc;

use idea_theme::theme::{install_idea_theme, light_theme};
use idea_ui::components::table::{Table, TableCell, TableCellProps, TableProps, TableRow, TableRowProps};
use runtime_core::{TouchEvent, TouchId, TouchPhase, TouchPoint, ViewportRect};

fn row(text: &str, header: bool) -> runtime_core::Element {
    let cell = TableCell(TableCellProps {
        header,
        text: runtime_core::Reactive::Static(Some(text.to_string())),
        ..Default::default()
    });
    TableRow(TableRowProps { children: vec![cell], ..Default::default() })
}

fn touch(h: &host_mock::Harness, node: host_mock::Node, phase: TouchPhase, y: f32, t_ms: u64) {
    let handler = h
        .shared
        .touch_handlers
        .borrow()
        .iter()
        .find(|(n, _)| *n == node)
        .map(|(_, f)| f.clone())
        .expect("the grip takes touches");
    let ev = TouchEvent {
        id: TouchId(1),
        phase,
        position: TouchPoint::new(10.0, y),
        window_position: TouchPoint::new(10.0, y),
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

/// REGRESSION: each time the held row crossed another row, the row's slide
/// spring — on the same `TranslateY` as the pointer-follow offset — was
/// re-aimed at the 0 it already rested at, and a spring re-aimed at rest
/// still writes a frame: the held row snapped back to its slot until the
/// pointer next moved, flickering at every row it crossed.
#[test]
fn regression_the_held_row_stays_under_the_pointer_as_it_crosses_rows() {
    host_mock::pump::install_scheduler();
    let h = host_mock::Harness::new();
    let tree = h.world.enter(|| {
        install_idea_theme(light_theme());
        Table(TableProps {
            on_reorder: Some(Rc::new(|_, _| {})),
            children: vec![row("A", true), row("a1", false), row("a2", false), row("a3", false)],
            ..Default::default()
        })
    });
    h.flush();
    let _realized = h.mount(tree);
    h.flush();
    let grips: Vec<host_mock::Node> = h.shared.touch_handlers.borrow().iter().map(|(n, _)| *n).collect();
    assert_eq!(grips.len(), 3, "a grip per body row");
    // Each body row's proxy surface is the node just before its grip.
    for (i, grip) in grips.iter().enumerate() {
        h.place(grip - 1, ViewportRect { x: 0.0, y: 40.0 * (i as f32 + 1.0), width: 300.0, height: 40.0 });
    }
    settle();
    host_mock::take_animated_log();
    // Hold row a1 (y 40..80) at 60, pass the slop, then over a3 (y 120..160).
    touch(&h, grips[0], TouchPhase::Began, 60.0, 0);
    touch(&h, grips[0], TouchPhase::Moved, 75.0, 16);
    touch(&h, grips[0], TouchPhase::Moved, 140.0, 32);
    settle();
    let anim = host_mock::take_animated_log();
    let last = |node: host_mock::Node| {
        let prefix = format!("set_animated_f32 n{node} TranslateY ");
        anim.iter().rev().find_map(|l| l.strip_prefix(&prefix)?.parse::<f32>().ok())
    };
    assert_eq!(last(grips[0]), Some(80.0), "the held row is still under the pointer: {anim:#?}");
    assert_eq!(last(grips[1]), Some(-40.0), "a2 slid up into the gap: {anim:#?}");
}
