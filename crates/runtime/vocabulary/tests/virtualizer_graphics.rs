//! Virtualizer + graphics handler tests: the lazy row contract
//! (mount/release via backend-held callbacks, per-row ownership scopes,
//! the measured-size cache), the data-changed effect, and both
//! primitives' teardown-release probes — driven through the `host-mock`
//! recording host (the caps surface implemented natively; the full op
//! streams live in `scene-parity`'s golden suite).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use host_mock::harness;
use runtime_shared::primitives::graphics::OnResizeEvent;
use runtime_shared::primitives::virtualizer::{Axis, ItemSize, Lanes, VirtualLayout};
use runtime_shared::{StyleRules, Tokenized};
use runtime_scene::realize;
use runtime_vocabulary::builders::{graphics, text, view, virtualizer};
use runtime_world::signal;

fn px(w: f32) -> StyleRules {
    StyleRules {
        width: Some(Tokenized::Literal(runtime_shared::Length::Px(w))),
        ..Default::default()
    }
}

// ===========================================================================
// Virtualizer: mount sequence + data effect
// ===========================================================================

#[test]
fn virtualizer_mount_sequence_create_then_data_effect_then_style() {
    let h = harness();
    let world = h.world.clone();
    let (realized, rows) = world.enter(|| {
        let rows = signal(3usize);
        let realized = realize(
            &h.backend,
            &h.registry,
            virtualizer(
                move || rows.get(),
                |i| i as u64,
                ItemSize::Known(Rc::new(|_| 40.0)),
                |idx| text().content(format!("row {idx}")).build(),
            )
            .style(px(120.0))
            .build(),
        );
        (realized, rows)
    });
    // Walker order: create → data effect's first fire → apply_style.
    assert_eq!(
        h.take_log(),
        vec![
            format!(
                "create n0 virtualizer overscan=1 layout={:?}",
                VirtualLayout::default()
            ),
            "virtualizer_data_changed n0".to_string(),
            "apply_style n0 width=Literal(Px(120.0))".to_string(),
        ]
    );

    // A count change notifies the backend exactly once per flush.
    rows.set(5);
    world.flush();
    assert_eq!(h.take_log(), vec!["virtualizer_data_changed n0".to_string()]);

    // Teardown: unstyle BEFORE release (effect-creation order, preserved
    // by `Owned`'s creation-order free).
    drop(realized);
    assert_eq!(
        h.take_log(),
        vec![
            "on_node_unstyled n0".to_string(),
            "release_virtualizer n0".to_string(),
        ]
    );
}

#[test]
fn virtualizer_builder_layout_setters_reach_create() {
    let h = harness();
    let _realized = h.world.enter(|| {
        realize(
            &h.backend,
            &h.registry,
            virtualizer(
                || 0,
                |i| i as u64,
                ItemSize::Known(Rc::new(|_| 40.0)),
                |_| text().content("x").build(),
            )
            .overscan(2.5)
            .axis(Axis::Horizontal)
            .lanes(Lanes::Fixed(4))
            .spacing(6.0, 10.0)
            .build(),
        )
    });
    let expected_layout = VirtualLayout {
        axis: Axis::Horizontal,
        lanes: Lanes::Fixed(4),
        main_spacing: 6.0,
        cross_spacing: 10.0,
    };
    assert_eq!(
        h.take_log(),
        vec![
            format!("create n0 virtualizer overscan=2.5 layout={expected_layout:?}"),
            "virtualizer_data_changed n0".to_string(),
        ]
    );
}

// ===========================================================================
// Virtualizer: lazy row mount/release via the backend-held callbacks
// ===========================================================================

/// Rows realize DETACHED when the platform asks, their reactivity lives
/// while mounted, and `release_item` frees it — the "queued platform
/// events fire into freed per-item scopes" regression class.
#[test]
fn regression_released_row_effects_stop_firing() {
    let h = harness();
    let world = h.world.clone();
    let (_realized, version) = world.enter(|| {
        let version = signal(0i32);
        let realized = realize(
            &h.backend,
            &h.registry,
            virtualizer(
                || 10,
                |i| i as u64,
                ItemSize::Known(Rc::new(|_| 40.0)),
                move |idx| {
                    text()
                        .content(move || format!("item {idx} v{}", version.get()))
                        .build()
                },
            )
            .build(),
        );
        (realized, version)
    });
    h.take_log();

    // The platform mounts rows 0 and 1 (with the world ambient — the
    // documented host-driver contract for callback invocation).
    let cbs = h.virtualizer(0);
    let ((n0, s0), (n1, s1)) = world.enter(|| ((cbs.mount_item)(0), (cbs.mount_item)(1)));
    assert_ne!(n0, n1, "each row realizes its own detached node");
    assert_ne!(s0, s1, "scope ids are unique");
    let log = h.take_log();
    assert_eq!(
        log,
        vec![
            format!("create n{n0} text \"\""),
            format!("update_text n{n0} \"item 0 v0\""),
            format!("create n{n1} text \"\""),
            format!("update_text n{n1} \"item 1 v0\""),
        ],
        "rows realize detached: create + binding first-fire, NO insert into any parent"
    );

    // Both rows' bindings fire on a data change.
    version.set(1);
    world.flush();
    assert_eq!(
        h.take_log(),
        vec![
            format!("update_text n{n0} \"item 0 v1\""),
            format!("update_text n{n1} \"item 1 v1\""),
        ]
    );

    // Release row 0: its binding must never fire again.
    (cbs.release_item)(s0);
    version.set(2);
    world.flush();
    assert_eq!(
        h.take_log(),
        vec![format!("update_text n{n1} \"item 1 v2\"")],
        "released row's effects are freed; only the live row updates"
    );
}

/// Signals created while CONSTRUCTING the row element (not just during
/// the mount walk) must die with the row. A leak here pins row state
/// until world drop.
#[test]
fn row_construction_creations_die_with_the_row() {
    let h = harness();
    let world = h.world.clone();
    let row_signal = Rc::new(RefCell::new(None));
    let sink = row_signal.clone();
    let _realized = world.enter(|| {
        realize(
            &h.backend,
            &h.registry,
            virtualizer(
                || 1,
                |i| i as u64,
                ItemSize::Known(Rc::new(|_| 40.0)),
                move |_idx| {
                    // Created during element construction, before any
                    // mount walk runs.
                    let local = signal(0i32);
                    *sink.borrow_mut() = Some(local);
                    text().content(move || format!("local {}", local.get())).build()
                },
            )
            .build(),
        )
    });
    let cbs = h.virtualizer(0);
    let (_, scope) = world.enter(|| (cbs.mount_item)(0));
    let local = row_signal.borrow().expect("render ran");
    h.take_log();

    // Live row: the construction-time signal drives the binding.
    local.set(1);
    world.flush();
    assert_eq!(h.take_log().len(), 1, "binding fires while mounted");

    // Released row: the slot is freed — a stale write panics with the
    // generational-slot diagnostic instead of silently leaking.
    (cbs.release_item)(scope);
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| local.set(2)));
    assert!(
        result.is_err(),
        "construction-time signal must be freed with the row scope"
    );
}

/// The measured-size cache: keyed by item KEY, survives release (a
/// re-entering row reuses its measured size), bridged from scope ids
/// via the reverse map that IS cleaned on release.
#[test]
fn measured_size_cache_survives_release_and_keys_by_item() {
    let h = harness();
    let world = h.world.clone();
    let _realized = world.enter(|| {
        realize(
            &h.backend,
            &h.registry,
            virtualizer(
                || 3,
                |i| 100 + i as u64, // non-trivial keys
                ItemSize::Measured(Rc::new(|_| 40.0)),
                |_| text().content("row").build(),
            )
            .build(),
        )
    });
    let cbs = h.virtualizer(0);
    assert!(cbs.measure_sizes, "Measured mode asks the backend to observe");
    assert_eq!((cbs.item_size)(0), 40.0, "estimate before any measurement");

    let (_, s0) = world.enter(|| (cbs.mount_item)(0));
    (cbs.set_measured_size)(s0, 55.0);
    assert_eq!((cbs.item_size)(0), 55.0, "measured value overrides the estimate");
    assert_eq!((cbs.item_size)(1), 40.0, "other keys keep the estimate");

    // Release, then remount: the cache survives (keyed by key, not
    // scope), so the re-entering row starts from the measured size.
    (cbs.release_item)(s0);
    assert_eq!((cbs.item_size)(0), 55.0, "cache survives unmount");

    // The reverse-map entry died with the release: a stale scope id
    // can no longer write the cache.
    (cbs.set_measured_size)(s0, 99.0);
    assert_eq!((cbs.item_size)(0), 55.0, "stale scope id writes nowhere");

    // A fresh mount re-establishes the bridge.
    let (_, s0b) = world.enter(|| (cbs.mount_item)(0));
    assert_ne!(s0, s0b, "fresh scope id per mount");
    (cbs.set_measured_size)(s0b, 61.0);
    assert_eq!((cbs.item_size)(0), 61.0);
}

/// A multi-root row is a usage error, reported loudly (same contract as
/// `MountCx::realize_detached`).
#[test]
fn regression_a_multi_root_row_gets_a_box_the_engine_can_measure() {
    let h = harness();
    let world = h.world.clone();
    let _realized = world.enter(|| {
        realize(
            &h.backend,
            &h.registry,
            virtualizer(
                || 1,
                |i| i as u64,
                ItemSize::Known(Rc::new(|_| 40.0)),
                |_| {
                    runtime_scene::fragment(vec![
                        text().content("a").build(),
                        text().content("b").build(),
                    ])
                },
            )
            .build(),
        )
    });
    let cbs = h.virtualizer(0);
    h.take_log();
    world.enter(|| (cbs.mount_item)(0));
    let log = h.take_log();
    assert!(log.iter().any(|l| l.ends_with(" view")), "the row's two nodes share a view: {log:?}");
    assert!(!log.iter().any(|l| l.ends_with(" anchor")), "an anchor has no size to measure: {log:?}");
}

/// **Hard-abort regression.** A live row must not survive into the
/// release probe's `backend.borrow_mut()`.
///
/// A row's nodes are styled, and a styled node's teardown takes that
/// same borrow (`style_attach`'s `on_node_unstyled`). The callbacks
/// bundle owns the handler's scope map, and every backend drops the
/// bundle inside `release_virtualizer` — iOS additionally calls
/// `release_item` for each mounted cell first — so the rows can die
/// UNDER the borrow. "RefCell already borrowed", raised across an ObjC
/// frame that cannot unwind, is an `abort`: rebuilding any subtree
/// holding a `flat_list` killed the app, and a search box above the list
/// is enough to rebuild it.
///
/// Two observables, both of them the fix:
/// - every live row is unstyled BEFORE `release_virtualizer` reaches the
///   backend (otherwise the rows outlive the probe entirely — the mock
///   keeps its bundle, so they would never be freed at all), and
/// - a backend's own late `release_item` finds nothing left to free, so
///   an eager shutdown loop can't reintroduce the abort.
#[test]
fn regression_live_rows_die_before_the_release_probe_takes_the_backend() {
    let h = harness();
    let world = h.world.clone();
    let realized = world.enter(|| {
        realize(
            &h.backend,
            &h.registry,
            virtualizer(
                || 10,
                |i| i as u64,
                ItemSize::Known(Rc::new(|_| 40.0)),
                |idx| {
                    view()
                        .style(px(100.0))
                        .children(vec![text().content(format!("row {idx}")).build()])
                        .build()
                },
            )
            .build(),
        )
    });
    h.take_log();

    // The platform mounts two rows, as UIKit would before a rebuild.
    let cbs = h.virtualizer(0);
    let ((n0, s0), (n1, s1)) = world.enter(|| ((cbs.mount_item)(0), (cbs.mount_item)(1)));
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
        .position(|l| l.starts_with("release_virtualizer"))
        .unwrap_or_else(|| panic!("release probe never ran: {log:?}"));
    assert!(
        at(format!("on_node_unstyled n{n0}")) < release
            && at(format!("on_node_unstyled n{n1}")) < release,
        "live rows must unstyle before the probe takes the backend: {log:?}"
    );

    // The backend's own shutdown loop, arriving late: nothing to free.
    (cbs.release_item)(s0);
    (cbs.release_item)(s1);
    assert_eq!(
        h.take_log(),
        Vec::<String>::new(),
        "a drained scope map makes the backend's release_item a no-op"
    );
}

#[test]
fn virtualizer_ref_fill_receives_handle() {
    let h = harness();
    let filled = Rc::new(Cell::new(0u32));
    let sink = filled.clone();
    let _realized = h.world.enter(|| {
        realize(
            &h.backend,
            &h.registry,
            virtualizer(
                || 0,
                |i| i as u64,
                ItemSize::Known(Rc::new(|_| 40.0)),
                |_| text().content("x").build(),
            )
            .on_handle(move |_h| sink.set(sink.get() + 1))
            .build(),
        )
    });
    assert_eq!(filled.get(), 1, "ref fill runs exactly once at mount");
}

// ===========================================================================
// Graphics
// ===========================================================================

#[test]
fn graphics_mount_wires_callbacks_and_releases_on_teardown() {
    let h = harness();
    let world = h.world.clone();
    let resized: Rc<RefCell<Vec<(u32, u32)>>> = Rc::new(RefCell::new(Vec::new()));
    let lost = Rc::new(Cell::new(0u32));
    let resized_sink = resized.clone();
    let lost_sink = lost.clone();
    let realized = world.enter(|| {
        realize(
            &h.backend,
            &h.registry,
            graphics(|_ready| {})
                .on_resize(move |e| resized_sink.borrow_mut().push(e.size))
                .on_lost(move || lost_sink.set(lost_sink.get() + 1))
                .style(px(100.0))
                .build(),
        )
    });
    assert_eq!(
        h.take_log(),
        vec![
            "create n0 graphics".to_string(),
            "apply_style n0 width=Literal(Px(100.0))".to_string(),
        ]
    );

    // The platform fires the captured lifecycle closures; the author's
    // handlers observe them unwrapped (no cycle() shim — staged commits
    // make event batching structural).
    {
        let mut g = h.shared.graphics.borrow_mut();
        (g[0].on_resize)(OnResizeEvent {
            size: (800, 600),
            scale: 2.0,
        });
        (g[0].on_lost)();
    }
    assert_eq!(*resized.borrow(), vec![(800, 600)]);
    assert_eq!(lost.get(), 1);

    // Teardown: unstyle THEN release (creation-order effect free) —
    // and release fires even though the style effect exists (it's an
    // independent probe).
    drop(realized);
    assert_eq!(
        h.take_log(),
        vec![
            "on_node_unstyled n0".to_string(),
            "release_graphics n0".to_string(),
        ]
    );
}

#[test]
fn unstyled_graphics_still_releases() {
    let h = harness();
    let realized = h.world.enter(|| {
        realize(&h.backend, &h.registry, graphics(|_| {}).build())
    });
    h.take_log();
    drop(realized);
    assert_eq!(
        h.take_log(),
        vec!["release_graphics n0".to_string()],
        "release probe is unconditional (independent of the style effect)"
    );
}

#[test]
fn graphics_ref_fill_receives_handle() {
    let h = harness();
    let filled = Rc::new(Cell::new(0u32));
    let sink = filled.clone();
    let _realized = h.world.enter(|| {
        realize(
            &h.backend,
            &h.registry,
            graphics(|_| {})
                .on_handle(move |_h| sink.set(sink.get() + 1))
                .build(),
        )
    });
    assert_eq!(filled.get(), 1);
}

// ===========================================================================
// Virtualizer: the scroll surface (`.on_scroll(..)` + `VirtualizerHandle`)
// ===========================================================================
//
// A virtualizer OWNS its scroller, so without a scroll surface no
// sibling can align to it — a sticky header, an edge-triggered fetch,
// or a second pane synced to the same offset all become impossible and
// force the app to hand-roll virtualization over a `scroll_view` purely
// to get the offset back. These tests pin the plumbing that closes
// that gap (CLAUDE.md §8: named after the bug, not the function).

/// The author's `on_scroll` must actually reach the backend's callback
/// bundle. Before the surface existed there was nowhere to put it: the
/// builder had no `on_scroll` and `VirtualizerCallbacks` had no field,
/// so a virtualizer's scroll position was unobservable by construction.
#[test]
fn regression_virtualizer_scroll_position_is_unobservable() {
    let h = harness();
    let seen: Rc<RefCell<Vec<(f32, f32)>>> = Rc::new(RefCell::new(Vec::new()));
    let sink = seen.clone();

    let _realized = h.world.enter(|| {
        realize(
            &h.backend,
            &h.registry,
            virtualizer(
                || 3,
                |i| i as u64,
                ItemSize::Known(Rc::new(|_| 40.0)),
                |idx| text().content(format!("row {idx}")).build(),
            )
            .on_scroll(move |x, y| sink.borrow_mut().push((x, y)))
            .build(),
        )
    });

    // The backend drives it, exactly as a real scroll event would.
    let cbs = h.virtualizer(0);
    let on_scroll = cbs
        .on_scroll
        .as_ref()
        .expect("`.on_scroll(..)` must reach VirtualizerCallbacks");
    on_scroll(0.0, 120.0);
    on_scroll(0.0, 240.0);

    assert_eq!(*seen.borrow(), vec![(0.0, 120.0), (0.0, 240.0)]);
}

/// Absent `.on_scroll(..)`, the field stays `None` rather than becoming
/// a no-op closure. Backends branch on this to skip installing scroll
/// observation entirely (a JS listener that crosses the wasm boundary,
/// an AppKit notification observer, a RecyclerView listener firing every
/// fling frame) — a no-op closure would silently reinstate that cost on
/// every list in the app.
#[test]
fn virtualizer_without_on_scroll_installs_no_observer() {
    let h = harness();
    let _realized = h.world.enter(|| {
        realize(
            &h.backend,
            &h.registry,
            virtualizer(
                || 1,
                |i| i as u64,
                ItemSize::Known(Rc::new(|_| 40.0)),
                |_| text().content("row").build(),
            )
            .build(),
        )
    });
    assert!(
        h.virtualizer(0).on_scroll.is_none(),
        "no handler must mean no observer, not an observer calling a no-op"
    );
}

/// `on_scroll` must not disturb the mount sequence or the row-supply
/// callbacks it travels beside — it is passed through the handler
/// untouched, unlike `mount_item`/`release_item` which the handler
/// wraps in per-row ownership scopes.
#[test]
fn virtualizer_on_scroll_leaves_row_supply_intact() {
    let h = harness();
    let _realized = h.world.enter(|| {
        realize(
            &h.backend,
            &h.registry,
            virtualizer(
                || 2,
                |i| (i as u64) + 100,
                ItemSize::Known(Rc::new(|_| 40.0)),
                |idx| text().content(format!("row {idx}")).build(),
            )
            .on_scroll(|_, _| {})
            .build(),
        )
    });
    let cbs = h.virtualizer(0);
    assert_eq!((cbs.item_count)(), 2);
    assert_eq!((cbs.item_key)(1), 101);
    assert_eq!((cbs.item_size)(0), 40.0);
}

/// `on_handle` must hand back a handle whose reads are safe on a
/// backend that hasn't implemented the ops. The mock is exactly that
/// backend, so this pins the defaulted contract every non-adopting
/// backend relies on: `(0.0, 0.0)` and silent no-ops, never a panic.
#[test]
fn virtualizer_handle_is_inert_but_safe_on_a_backend_without_ops() {
    let h = harness();
    let handle: Rc<RefCell<Option<runtime_shared::primitives::virtualizer::VirtualizerHandle>>> =
        Rc::new(RefCell::new(None));
    let sink = handle.clone();
    let _realized = h.world.enter(|| {
        realize(
            &h.backend,
            &h.registry,
            virtualizer(
                || 1,
                |i| i as u64,
                ItemSize::Known(Rc::new(|_| 40.0)),
                |_| text().content("row").build(),
            )
            .on_handle(move |hd| *sink.borrow_mut() = Some(hd))
            .build(),
        )
    });
    let handle = handle.borrow();
    let handle = handle.as_ref().expect("on_handle must fire at mount");
    assert_eq!(handle.scroll_offset(), (0.0, 0.0));
    handle.scroll_to(10.0, 20.0);
    handle.scroll_to_index(3);
}

// ===========================================================================
// Item-change detection
// ===========================================================================

/// Regression: the handler must be able to tell a
/// backend that a surviving key's row was rendered from an item that has
/// since changed — and that an unchanged survivor is still fresh. Pre-fix
/// there was no `item_changed` at all, so a keyed-diff backend (web,
/// Android) had nothing to go on and kept every survivor, stale content
/// included. Asserts the change-detection logic end to end through
/// `flat_list` → handler → `VirtualizerCallbacks::item_changed`:
/// asked by the key's NEW index (so it holds across a reorder), false for
/// unchanged items and for keys with no live row, true only for the edited
/// item, and forgotten when the row is released.
#[test]
fn regression_flat_list_item_changed_detects_edited_survivor() {
    use runtime_vocabulary::glue::primitives::flat_list::{flat_list, FlatListItemSize};
    use runtime_vocabulary::glue::IntoElement;

    let h = harness();
    let world = h.world.clone();
    let (_realized, data) = world.enter(|| {
        let data = signal(vec![(1u64, "a".to_string()), (2, "b".to_string()), (3, "c".to_string())]);
        let realized = realize(
            &h.backend,
            &h.registry,
            flat_list::<_, _, (), _>(
                data,
                |_, it: &(u64, String)| it.0,
                FlatListItemSize::Known(Rc::new(|_, _| 20.0)),
                |_, it: &(u64, String)| text().content(it.1.clone()).build(),
            )
            .into_element(),
        );
        (realized, data)
    });
    let cbs = h.virtualizer(0);
    let item_changed = cbs.item_changed.clone().expect("flat_list supplies change detection");
    // Rows for keys 1 and 2 are live; key 3 is not mounted.
    let (_, s0) = world.enter(|| (cbs.mount_item)(0));
    let (_, _s1) = world.enter(|| (cbs.mount_item)(1));
    assert!(!item_changed(0) && !item_changed(1), "freshly mounted rows are not stale");
    assert!(!item_changed(2), "a key with no live row is never reported");

    // Edit key 2's item AND reorder: [3, 2', 1].
    data.set(vec![(3, "c".to_string()), (2, "B".to_string()), (1, "a".to_string())]);
    world.flush();
    assert!(item_changed(1), "key 2 (now at index 1) survived with a changed item");
    assert!(!item_changed(2), "key 1 (now at index 2) moved but is unchanged");
    assert!(!item_changed(0), "key 3 has no live row");

    // Released row: its key is forgotten, so it is never reported again.
    (cbs.release_item)(s0);
    data.set(vec![(3, "c".to_string()), (2, "B".to_string()), (1, "A".to_string())]);
    world.flush();
    assert!(!item_changed(2), "released key 1 is not reported even though its item changed");
}

/// The raw `virtualizer()` builder has no `T` to compare, so it offers no
/// change detection unless `.item_diff(..)` is given: backends then keep
/// every survivor exactly as before.
#[test]
fn raw_virtualizer_without_item_diff_has_no_item_changed() {
    let h = harness();
    let world = h.world.clone();
    let _realized = world.enter(|| {
        realize(
            &h.backend,
            &h.registry,
            virtualizer(|| 1, |i| i as u64, ItemSize::Known(Rc::new(|_| 40.0)), |_| {
                text().content("x").build()
            })
            .build(),
        )
    });
    assert!(h.virtualizer(0).item_changed.is_none());
}

// ===========================================================================
// View handle receivers
// ===========================================================================

/// A view's `bind(ref)` and an `on_handle` / `on_mount` receiver both get
/// the handle. The second receiver used to replace the first: the dnd
/// drag ghost needs its `Ref` filled for the bound translate AND its
/// position written at mount, and chaining `on_mount` after `bind` left
/// the `Ref` empty, so the ghost stopped following the pointer.
#[test]
fn regression_view_handle_receivers_compose() {
    let h = harness();
    let order: Rc<RefCell<Vec<&'static str>>> = Rc::new(RefCell::new(Vec::new()));
    let (a, b) = (order.clone(), order.clone());
    let _realized = h.world.enter(|| {
        realize(
            &h.backend,
            &h.registry,
            view()
                .on_handle(move |_h| a.borrow_mut().push("first"))
                .on_handle(move |_h| b.borrow_mut().push("second"))
                .build(),
        )
    });
    assert_eq!(*order.borrow(), vec!["first", "second"], "both receivers run, in chain order");

    // The glue surface: `bind` then `on_mount` on one view.
    use runtime_vocabulary::glue::IntoElement;
    let seen = Rc::new(Cell::new(false));
    let s = seen.clone();
    let filled = h.world.enter(|| {
        let r: runtime_shared::Ref<runtime_shared::ViewHandle> = runtime_shared::Ref::new();
        let el = runtime_vocabulary::glue::view(Vec::new())
            .bind(r)
            .on_mount(move |_h| s.set(true))
            .into_element();
        let realized = realize(&h.backend, &h.registry, el);
        (r.get().is_some(), realized)
    });
    assert!(filled.0, "bind's Ref is filled");
    assert!(seen.get(), "and on_mount ran");
}

// ===========================================================================
// Virtualizer: rows see what was provided above the list
// ===========================================================================

#[derive(Clone, Debug, PartialEq)]
struct AboveTheList(&'static str);

/// A list's rows are built from backend callbacks after the mount walk has
/// returned. Each row was the root of a new context tree, so a row
/// component's `inject` missed what a component above the list provided.
/// Rows now build in the list's frame.
#[test]
fn regression_virtualizer_row_injects_ancestor_context() {
    let h = harness();
    let seen: Rc<RefCell<Vec<Option<AboveTheList>>>> = Rc::default();
    let seen_rows = seen.clone();
    let _realized = h.world.enter(|| {
        realize(
            &h.backend,
            &h.registry,
            runtime_scene::component_scope(move || {
                runtime_world::provide(AboveTheList("shell"));
                virtualizer(
                    || 5,
                    |i| i as u64,
                    ItemSize::Known(Rc::new(|_| 40.0)),
                    move |idx| {
                        let seen = seen_rows.clone();
                        runtime_scene::component_scope(move || {
                            seen.borrow_mut().push(runtime_world::inject::<AboveTheList>());
                            text().content(format!("row {idx}")).build()
                        })
                    },
                )
                .build()
            }),
        )
    });
    let cbs = h.virtualizer(0);
    let (_a, first) = h.world.enter(|| (cbs.mount_item)(3));
    h.world.enter(|| (cbs.release_item)(first));
    let _again = h.world.enter(|| (cbs.mount_item)(3));
    assert_eq!(
        *seen.borrow(),
        vec![Some(AboveTheList("shell")); 2],
        "every row build sees the context of the component that built the list"
    );
}
