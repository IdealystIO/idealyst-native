//! `virtual_grid` handler tests — the two-axis sibling of the
//! virtualizer suite in `virtualizer_graphics.rs`.
//!
//! What's asserted here is the FRAMEWORK contract: the mount sequence,
//! that both count closures feed the data effect, per-cell ownership
//! scopes, and the scroll surface. The windowing arithmetic is tested
//! where it lives — `runtime_shared::primitives::virtual_grid` — and
//! the DOM recycling in the web shim's own browser test.
//!
//! Per CLAUDE.md §8, each `#[test]` is named after the bug it prevents.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use host_mock::harness;
use runtime_shared::{StyleRules, Tokenized};
use runtime_scene::realize;
use runtime_vocabulary::builders::{text, view, virtual_grid};
use runtime_world::signal;

fn px(w: f32) -> StyleRules {
    StyleRules {
        width: Some(Tokenized::Literal(runtime_shared::Length::Px(w))),
        ..Default::default()
    }
}

/// A 4×3 grid of 100×40 cells, rendering `"c{col}r{row}"`.
fn grid_4x3() -> runtime_scene::Element {
    virtual_grid(
        || 4,
        || 3,
        |_| 100.0,
        |_| 40.0,
        |c, r| (c * 1000 + r) as u64,
        |c, r| text().content(format!("c{c}r{r}")).build(),
    )
    .build()
}

#[test]
fn mount_sequence_is_create_then_data_effect_then_style() {
    let h = harness();
    let _realized = h.world.enter(|| {
        realize(
            &h.backend,
            &h.registry,
            virtual_grid(
                || 4,
                || 3,
                |_| 100.0,
                |_| 40.0,
                |c, r| (c * 1000 + r) as u64,
                |c, r| text().content(format!("c{c}r{r}")).build(),
            )
            .style(px(320.0))
            .build(),
        )
    });
    assert_eq!(
        h.take_log(),
        vec![
            "create n0 virtual_grid cols=4 rows=3 overscan=1".to_string(),
            "virtual_grid_data_changed n0".to_string(),
            "apply_style n0 width=Literal(Px(320.0))".to_string(),
        ],
        "same create → data-effect → style order as the virtualizer"
    );
}

/// Both axes must feed the data effect. Reading only one count would
/// leave the other axis's signal out of the effect's dependency set —
/// so adding a COLUMN would silently not re-window, which is exactly
/// the failure a schedule grid hits when its day range grows.
#[test]
fn regression_changing_only_one_axis_fails_to_rewindow() {
    let h = harness();
    let (_realized, cols, rows) = h.world.enter(|| {
        let cols = signal(4usize);
        let rows = signal(3usize);
        let realized = realize(
            &h.backend,
            &h.registry,
            virtual_grid(
                move || cols.get(),
                move || rows.get(),
                |_| 100.0,
                |_| 40.0,
                |c, r| (c * 1000 + r) as u64,
                |c, r| text().content(format!("c{c}r{r}")).build(),
            )
            .build(),
        );
        (realized, cols, rows)
    });
    h.take_log();

    // Column-only change must re-window.
    h.world.enter(|| cols.set(9));
    h.flush();
    assert_eq!(
        h.take_log(),
        vec!["virtual_grid_data_changed n0".to_string()],
        "a column-count change must re-window"
    );

    // Row-only change must too.
    h.world.enter(|| rows.set(7));
    h.flush();
    assert_eq!(
        h.take_log(),
        vec!["virtual_grid_data_changed n0".to_string()],
        "a row-count change must re-window"
    );
}

/// Cells are supplied lazily, by `(col, row)` — the backend asks, the
/// handler realizes. A grid that eagerly built its cells at mount
/// would defeat the entire primitive.
#[test]
fn cells_are_realized_lazily_on_backend_request() {
    let h = harness();
    let _realized = h
        .world
        .enter(|| realize(&h.backend, &h.registry, grid_4x3()));
    h.take_log();

    let cbs = h.virtual_grid(0);
    // Nothing mounted until the backend asks.
    assert!(h.take_log().is_empty(), "no cells before the backend asks");

    let (_node, scope) = h.world.enter(|| (cbs.mount_cell)(2, 1));
    assert_eq!(h.take_log(), vec!["create n1 text \"c2r1\"".to_string()]);

    h.world.enter(|| (cbs.release_cell)(scope));
}

/// Each cell owns its reactive state: releasing a cell must drop the
/// signals and effects created inside it, or a queued platform event
/// fires into freed state ("signal used after its scope was dropped").
#[test]
fn regression_released_cell_effects_keep_firing() {
    let h = harness();
    let fires = Rc::new(Cell::new(0usize));
    let probe = fires.clone();
    let tick = h.world.enter(|| signal(0usize));

    let _realized = h.world.enter(|| {
        let probe = probe.clone();
        realize(
            &h.backend,
            &h.registry,
            virtual_grid(
                || 2,
                || 2,
                |_| 50.0,
                |_| 50.0,
                |c, r| (c * 10 + r) as u64,
                move |_c, _r| {
                    let probe = probe.clone();
                    // An effect created during cell construction — the
                    // class of state that must die with the cell.
                    runtime_world::effect(move || {
                        let _ = tick.get();
                        probe.set(probe.get() + 1);
                    });
                    text().content("cell").build()
                },
            )
            .build(),
        )
    });

    let cbs = h.virtual_grid(0);
    let (_n, scope) = h.world.enter(|| (cbs.mount_cell)(0, 0));
    let after_mount = fires.get();
    assert!(after_mount >= 1, "effect runs once at creation");

    h.world.enter(|| tick.set(1));
    h.flush();
    let while_mounted = fires.get();
    assert!(while_mounted > after_mount, "effect fires while mounted");

    h.world.enter(|| (cbs.release_cell)(scope));
    h.world.enter(|| tick.set(2));
    h.flush();
    assert_eq!(
        fires.get(),
        while_mounted,
        "a released cell's effects must not fire again"
    );
}

/// The author's `on_scroll` must reach the backend bundle, with both
/// components meaningful — a grid scrolls on both axes, unlike the 1-D
/// primitives where the off-axis value is always 0.
#[test]
fn on_scroll_reports_both_axes() {
    let h = harness();
    let seen: Rc<RefCell<Vec<(f32, f32)>>> = Rc::new(RefCell::new(Vec::new()));
    let sink = seen.clone();
    let _realized = h.world.enter(|| {
        realize(
            &h.backend,
            &h.registry,
            virtual_grid(
                || 4,
                || 3,
                |_| 100.0,
                |_| 40.0,
                |c, r| (c * 1000 + r) as u64,
                |c, r| text().content(format!("c{c}r{r}")).build(),
            )
            .on_scroll(move |x, y| sink.borrow_mut().push((x, y)))
            .build(),
        )
    });
    let cbs = h.virtual_grid(0);
    let on_scroll = cbs.on_scroll.as_ref().expect("on_scroll must reach the bundle");
    on_scroll(120.0, 45.0);
    assert_eq!(*seen.borrow(), vec![(120.0, 45.0)]);
}

#[test]
fn without_on_scroll_the_bundle_carries_none() {
    let h = harness();
    let _realized = h
        .world
        .enter(|| realize(&h.backend, &h.registry, grid_4x3()));
    assert!(
        h.virtual_grid(0).on_scroll.is_none(),
        "no handler must mean no observer installed"
    );
}

/// Teardown order matches the virtualizer's: unstyle, then release.
/// Both are independent probes, so the release fires even though a
/// style effect exists.
#[test]
fn teardown_unstyles_then_releases() {
    let h = harness();
    let realized = h.world.enter(|| {
        realize(
            &h.backend,
            &h.registry,
            virtual_grid(
                || 1,
                || 1,
                |_| 10.0,
                |_| 10.0,
                |_, _| 0,
                |_, _| text().content("x").build(),
            )
            .style(px(10.0))
            .build(),
        )
    });
    h.take_log();
    drop(realized);
    assert_eq!(
        h.take_log(),
        vec![
            "on_node_unstyled n0".to_string(),
            "release_virtual_grid n0".to_string(),
        ]
    );
}

/// A multi-root cell is a programming error with a diagnostic, not a
/// silent mis-render — same contract as the virtualizer's rows.
#[test]
fn regression_a_multi_root_cell_gets_a_box_the_engine_can_measure() {
    let h = harness();
    let _realized = h.world.enter(|| {
        realize(
            &h.backend,
            &h.registry,
            virtual_grid(
                || 1,
                || 1,
                |_| 10.0,
                |_| 10.0,
                |_, _| 0,
                |_, _| runtime_scene::Element::Fragment(vec![
                    text().content("a").build(),
                    text().content("b").build(),
                ]),
            )
            .build(),
        )
    });
    let cbs = h.virtual_grid(0);
    h.take_log();
    h.world.enter(|| (cbs.mount_cell)(0, 0));
    let log = h.take_log();
    assert!(log.iter().any(|l| l.ends_with(" view")), "the cell's two nodes share a view: {log:?}");
    assert!(!log.iter().any(|l| l.ends_with(" anchor")), "an anchor has no size to measure: {log:?}");
}

/// `on_handle` fires at mount and every handle method reaches the
/// backend's grid ops on the mounted node.
#[test]
fn handle_methods_reach_the_backends_grid_ops() {
    let h = harness();
    let handle: Rc<
        RefCell<Option<runtime_shared::primitives::virtual_grid::VirtualGridHandle>>,
    > = Rc::new(RefCell::new(None));
    let sink = handle.clone();
    let _realized = h.world.enter(|| {
        realize(
            &h.backend,
            &h.registry,
            virtual_grid(
                || 1,
                || 1,
                |_| 10.0,
                |_| 10.0,
                |_, _| 0,
                |_, _| text().content("x").build(),
            )
            .on_handle(move |hd| *sink.borrow_mut() = Some(hd))
            .build(),
        )
    });
    host_mock::take_handle_log();
    let handle = handle.borrow();
    let handle = handle.as_ref().expect("on_handle must fire at mount");
    assert_eq!(handle.scroll_offset(), (0.0, 0.0));
    handle.scroll_to(10.0, 20.0);
    handle.scroll_to_cell(3, 4);
    assert_eq!(handle.scrollport(), None, "not measured yet");
    let log = host_mock::take_handle_log();
    let grid = log[0].rsplit(' ').next().unwrap().to_string();
    assert_eq!(
        log,
        [
            format!("scroll_offset {grid}"),
            format!("scroll_to 10 20 {grid}"),
            format!("scroll_to_cell 3 4 {grid}"),
            format!("scrollport {grid}"),
        ]
    );
}

/// The handle-less backend default stays harmless: a backend that never
/// adopted grid ops (wgpu, GTK, Windows, terminal) answers `None` and
/// never fires.
#[test]
fn handle_is_inert_but_safe_without_backend_ops() {
    use runtime_shared::primitives::virtual_grid::{VirtualGridHandle, VirtualGridOps};
    struct Bare;
    impl VirtualGridOps for Bare {}
    static BARE: Bare = Bare;
    let handle = VirtualGridHandle::new(Rc::new(()), &BARE);
    assert_eq!(handle.scroll_offset(), (0.0, 0.0));
    handle.scroll_to(10.0, 20.0);
    handle.scroll_to_cell(3, 4);
    assert_eq!(handle.scrollport(), None);
    let fired = Rc::new(Cell::new(false));
    let f = fired.clone();
    let _sub = handle.on_scrollport(move |_| f.set(true));
    assert!(!fired.get());
}

/// Regression (CrewForge 10-05: "`VirtualGridHandle` exposes no
/// scrollport client size or scrollbar thickness, so a grid sized to fit
/// its content is wrong under classic scrollbars"). The app measured a
/// WRAPPER view for the grid's visible width, which counts a classic
/// vertical scrollbar as visible content. Through the handle, a signal
/// follows the backend's scrollport — bar thickness included — and stops
/// following once the subscription is dropped.
#[test]
fn regression_grid_handle_exposes_scrollport_and_scrollbar_thickness() {
    use runtime_shared::primitives::virtual_grid::{Scrollport, VirtualGridHandle};
    let h = harness();
    let handle: Rc<RefCell<Option<VirtualGridHandle>>> = Rc::new(RefCell::new(None));
    let sink = handle.clone();
    let _realized = h.world.enter(|| {
        realize(
            &h.backend,
            &h.registry,
            virtual_grid(
                || 30,
                || 3,
                |_| 120.0,
                |_| 40.0,
                |c, r| (c * 1000 + r) as u64,
                |_, _| text().content("x").build(),
            )
            .on_handle(move |hd| *sink.borrow_mut() = Some(hd))
            .build(),
        )
    });
    let handle = handle.borrow().clone().expect("on_handle fired");
    host_mock::take_handle_log();
    let grid: host_mock::Node = {
        handle.scrollport();
        let log = host_mock::take_handle_log();
        log[0].rsplit(" n").next().unwrap().parse().unwrap()
    };

    // The backend has measured the grid before the app subscribes.
    let overlay = Scrollport::overlay(400.0, 135.0);
    host_mock::set_virtual_grid_scrollport(grid, overlay);

    let visible = h.world.enter(|| signal(Scrollport::default()));
    let sub = handle.on_scrollport(move |p| visible.set(p));
    h.flush();
    assert_eq!(visible.get(), overlay, "the current scrollport arrives at subscribe");

    // A classic horizontal scrollbar appears (same frame, shorter box).
    let classic = Scrollport { width: 385.0, height: 120.0, scrollbar_width: 15.0, scrollbar_height: 15.0 };
    host_mock::set_virtual_grid_scrollport(grid, classic);
    h.flush();
    assert_eq!(visible.get(), classic);
    assert_eq!(handle.scrollport(), Some(classic));

    drop(sub);
    host_mock::set_virtual_grid_scrollport(grid, overlay);
    h.flush();
    assert_eq!(visible.get(), classic, "a dropped subscription delivers nothing");
}

/// **Hard-abort regression** — the virtualizer's, on the two-axis
/// sibling. A live cell must not survive into the release probe's
/// `backend.borrow_mut()`: a cell's nodes are styled, a styled node's
/// teardown takes that same borrow, and the callbacks bundle every
/// backend drops inside `release_virtual_grid` OWNS the cell scopes.
/// The second borrow panics, and on a backend whose frame cannot unwind
/// the panic escalates to `abort`.
#[test]
fn regression_live_cells_die_before_the_release_probe_takes_the_backend() {
    let h = harness();
    let world = h.world.clone();
    let realized = world.enter(|| {
        realize(
            &h.backend,
            &h.registry,
            virtual_grid(
                || 4,
                || 3,
                |_| 100.0,
                |_| 40.0,
                |c, r| (c * 1000 + r) as u64,
                |c, r| {
                    view()
                        .style(px(100.0))
                        .children(vec![text().content(format!("c{c}r{r}")).build()])
                        .build()
                },
            )
            .build(),
        )
    });
    h.take_log();

    let cbs = h.virtual_grid(0);
    let ((n0, s0), (n1, s1)) =
        world.enter(|| ((cbs.mount_cell)(0, 0), (cbs.mount_cell)(1, 0)));
    h.take_log();

    drop(realized);
    let log = h.take_log();
    let at = |needle: String| {
        log.iter()
            .position(|l| *l == needle)
            .unwrap_or_else(|| panic!("{needle} missing from teardown log: {log:?}"))
    };
    let release = log
        .iter()
        .position(|l| l.starts_with("release_virtual_grid"))
        .unwrap_or_else(|| panic!("release probe never ran: {log:?}"));
    assert!(
        at(format!("on_node_unstyled n{n0}")) < release
            && at(format!("on_node_unstyled n{n1}")) < release,
        "live cells must unstyle before the probe takes the backend: {log:?}"
    );

    (cbs.release_cell)(s0);
    (cbs.release_cell)(s1);
    assert_eq!(
        h.take_log(),
        Vec::<String>::new(),
        "a drained scope map makes the backend's release_cell a no-op"
    );
}

/// Frozen panes must reach the backend BEFORE its first fill: a backend
/// that learned them after the data effect had already windowed the grid
/// would mount and place the first screen with the header scrolling.
#[test]
fn regression_frozen_panes_reach_the_backend_after_the_first_fill() {
    use runtime_shared::primitives::virtual_grid::FrozenPanes;
    let h = harness();
    let _realized = h.world.enter(|| {
        realize(
            &h.backend,
            &h.registry,
            virtual_grid(|| 4, || 3, |_| 100.0, |_| 40.0, |c, r| (c * 1000 + r) as u64, |c, r| {
                text().content(format!("c{c}r{r}")).build()
            })
            .frozen(FrozenPanes { top: 1, left: 1, right: 1, ..FrozenPanes::NONE })
            .build(),
        )
    });
    assert_eq!(
        h.take_log(),
        vec![
            "create n0 virtual_grid cols=4 rows=3 overscan=1".to_string(),
            "set_virtual_grid_frozen n0 top=1 bottom=0 left=1 right=1".to_string(),
            "virtual_grid_data_changed n0".to_string(),
        ],
    );
}

/// A grid without frozen panes never calls the hook, so a backend that
/// has no frozen-pane support sees exactly the calls it always did.
#[test]
fn unfrozen_grid_does_not_call_the_frozen_hook() {
    let h = harness();
    let _realized = h.world.enter(|| realize(&h.backend, &h.registry, grid_4x3()));
    assert!(h.take_log().iter().all(|l| !l.starts_with("set_virtual_grid_frozen")));
}

/// A column width read from a signal (columns sharing the visible width)
/// must re-lay the grid out when the signal changes. With only the counts
/// in the data effect, the backend kept the old widths: the columns stayed
/// where they were after the viewport resized.
#[test]
fn regression_a_column_width_signal_does_not_relayout_the_grid() {
    let h = harness();
    let (_realized, width) = h.world.enter(|| {
        let width = signal(100.0f32);
        let realized = realize(
            &h.backend,
            &h.registry,
            virtual_grid(|| 4, || 3, move |_| width.get(), |_| 40.0, |c, r| (c * 1000 + r) as u64, |c, r| {
                text().content(format!("c{c}r{r}")).build()
            })
            .build(),
        );
        (realized, width)
    });
    h.take_log();
    h.world.enter(|| width.set(150.0));
    h.flush();
    assert_eq!(h.take_log(), vec!["virtual_grid_data_changed n0".to_string()]);
}

/// A cell the grid discards must be RELEASED to the host, not just dropped:
/// a host keeping per-node side tables (the native backends' layout
/// registrations) only frees them on `release_subtree`. Without it every
/// cell that scrolled away stayed registered on macOS for the life of the
/// app — never deallocated, and the backend's per-cell layout slowed with
/// every screen scrolled.
#[test]
fn regression_a_released_cell_stays_registered_with_the_host() {
    let h = harness();
    let _realized = h.world.enter(|| realize(&h.backend, &h.registry, grid_4x3()));
    let cbs = h.virtual_grid(0);
    let (node, scope) = h.world.enter(|| (cbs.mount_cell)(1, 2));
    h.take_log();
    h.world.enter(|| (cbs.release_cell)(scope));
    assert!(
        h.take_log().contains(&format!("release_subtree n{node}")),
        "the discarded cell's subtree is released to the host"
    );
}

/// Teardown releases every live cell the same way.
#[test]
fn grid_teardown_releases_its_live_cells_to_the_host() {
    let h = harness();
    let realized = h.world.enter(|| realize(&h.backend, &h.registry, grid_4x3()));
    let cbs = h.virtual_grid(0);
    let (a, _) = h.world.enter(|| (cbs.mount_cell)(0, 0));
    let (b, _) = h.world.enter(|| (cbs.mount_cell)(3, 2));
    h.take_log();
    h.world.enter(|| drop(realized));
    let log = h.take_log();
    for n in [a, b] {
        assert!(log.contains(&format!("release_subtree n{n}")), "cell n{n} released: {log:?}");
    }
}

// ---------------------------------------------------------------------------
// Cell reuse (`virtual_grid_recycled`)
// ---------------------------------------------------------------------------

fn recycled_grid() -> runtime_scene::Element {
    runtime_vocabulary::builders::virtual_grid_recycled(
        || 4,
        || 100,
        |_| 100.0,
        |_| 40.0,
        |c, r| (c * 1000 + r) as u64,
        |c, _| c as u64,
        |at| text().content(move || { let (c, r) = at.get(); format!("c{c}r{r}") }).build(),
    )
    .build()
}

/// A reused cell is the same native node pointed at a new position: the
/// rebind writes its position signal, and its content follows — no
/// unmount, no rebuild.
#[test]
fn a_rebound_cell_shows_its_new_position_on_the_same_node() {
    let h = harness();
    let _realized = h.world.enter(|| realize(&h.backend, &h.registry, recycled_grid()));
    assert!(h.take_log().iter().any(|l| l.starts_with("set_virtual_grid_recycling")));
    let cbs = h.virtual_grid(0);
    let recycling = h.shared.virtual_grid_recycling.borrow()[0].clone();
    assert_eq!(((recycling.reuse_class)(2, 7), (recycling.reuse_class)(2, 90)), (2, 2), "a column's cells share a class");

    let (node, scope) = h.world.enter(|| (cbs.mount_cell)(2, 7));
    assert!(h.live_tree(node).contains("c2r7"), "{}", h.live_tree(node));
    h.world.enter(|| (recycling.rebind_cell)(scope, 2, 90));
    h.flush();
    assert!(h.live_tree(node).contains("c2r90"), "the same node shows the new row: {}", h.live_tree(node));
}

/// A host that doesn't reuse cells mounts each with the same renderer at a
/// fixed position: the grid shows the same thing either way.
#[test]
fn a_recycled_grid_still_mounts_fresh_cells_where_the_host_does_not_reuse() {
    let h = harness();
    let _realized = h.world.enter(|| realize(&h.backend, &h.registry, recycled_grid()));
    let cbs = h.virtual_grid(0);
    let (a, _) = h.world.enter(|| (cbs.mount_cell)(1, 3));
    let (b, _) = h.world.enter(|| (cbs.mount_cell)(3, 50));
    assert!(h.live_tree(a).contains("c1r3") && h.live_tree(b).contains("c3r50"));
}

/// A grid without a reusable renderer never asks the host to reuse.
#[test]
fn a_plain_grid_does_not_ask_for_reuse() {
    let h = harness();
    let _realized = h.world.enter(|| realize(&h.backend, &h.registry, grid_4x3()));
    assert!(h.take_log().iter().all(|l| !l.starts_with("set_virtual_grid_recycling")));
}

// ---------------------------------------------------------------------------
// Context: a cell sees what was provided above the grid
// ---------------------------------------------------------------------------

/// What a component above the grid provides (LumiTask's shell provides its
/// drag context the same way, then a screen renders a virtualized table).
#[derive(Clone, Debug, PartialEq)]
struct AboveTheGrid(&'static str);

/// A component that provides [`AboveTheGrid`] and renders `grid` below it.
fn provided_above(grid: impl FnOnce() -> runtime_scene::Element + 'static) -> runtime_scene::Element {
    runtime_scene::component_scope(move || {
        runtime_world::provide(AboveTheGrid("shell"));
        grid()
    })
}

/// A cell component that records what it injects.
fn injecting_cell(seen: &Rc<RefCell<Vec<Option<AboveTheGrid>>>>, label: String) -> runtime_scene::Element {
    let seen = seen.clone();
    runtime_scene::component_scope(move || {
        seen.borrow_mut().push(runtime_world::inject::<AboveTheGrid>());
        text().content(label).build()
    })
}

/// The backend asks for cells from its own callbacks, long after the walk
/// that mounted the grid returned. Each cell was built as the root of a new
/// context tree, so a cell component's `inject` missed what a component
/// above the grid provided: LumiTask's virtualized table panicked on its
/// drag context and rendered empty. Cells now build in the grid's frame.
#[test]
fn regression_virtual_grid_cell_injects_ancestor_context() {
    let h = harness();
    let seen: Rc<RefCell<Vec<Option<AboveTheGrid>>>> = Rc::default();
    let seen_cells = seen.clone();
    let _realized = h.world.enter(|| {
        realize(
            &h.backend,
            &h.registry,
            provided_above(move || {
                virtual_grid(
                    || 4,
                    || 3,
                    |_| 100.0,
                    |_| 40.0,
                    |c, r| (c * 1000 + r) as u64,
                    move |c, r| injecting_cell(&seen_cells, format!("c{c}r{r}")),
                )
                .build()
            }),
        )
    });
    let cbs = h.virtual_grid(0);
    // First build, then a cell released and built again (a rebuild).
    let (_a, first) = h.world.enter(|| (cbs.mount_cell)(1, 2));
    h.world.enter(|| (cbs.release_cell)(first));
    let _again = h.world.enter(|| (cbs.mount_cell)(1, 2));
    assert_eq!(
        *seen.borrow(),
        vec![Some(AboveTheGrid("shell")); 2],
        "every cell build sees the context of the component that built the grid"
    );
}

/// The same hole on the reusable form (idea-ui's virtualized `Table`): a
/// cell's first build, and the position-driven content of a cell the host
/// points at another position, both see the provision above the grid.
#[test]
fn regression_recycled_grid_cell_injects_ancestor_context() {
    let h = harness();
    let seen: Rc<RefCell<Vec<Option<AboveTheGrid>>>> = Rc::default();
    let seen_cells = seen.clone();
    let _realized = h.world.enter(|| {
        realize(
            &h.backend,
            &h.registry,
            provided_above(move || {
                runtime_vocabulary::builders::virtual_grid_recycled(
                    || 4,
                    || 100,
                    |_| 100.0,
                    |_| 40.0,
                    |c, r| (c * 1000 + r) as u64,
                    |c, _| c as u64,
                    move |at| {
                        let seen = seen_cells.clone();
                        runtime_scene::component_scope(move || {
                            seen.borrow_mut().push(runtime_world::inject::<AboveTheGrid>());
                            text()
                                .content(move || {
                                    let (c, r) = at.get();
                                    let ctx = runtime_world::inject::<AboveTheGrid>();
                                    format!("c{c}r{r} {}", ctx.map_or("none", |a| a.0))
                                })
                                .build()
                        })
                    },
                )
                .build()
            }),
        )
    });
    let cbs = h.virtual_grid(0);
    let recycling = h.shared.virtual_grid_recycling.borrow()[0].clone();
    let (node, scope) = h.world.enter(|| (cbs.mount_cell)(2, 7));
    assert_eq!(*seen.borrow(), vec![Some(AboveTheGrid("shell"))], "the cell's body");
    assert!(h.live_tree(node).contains("c2r7 shell"), "{}", h.live_tree(node));
    h.world.enter(|| (recycling.rebind_cell)(scope, 2, 90));
    h.flush();
    assert!(
        h.live_tree(node).contains("c2r90 shell"),
        "a reused cell's content still sees the context: {}",
        h.live_tree(node)
    );
}
