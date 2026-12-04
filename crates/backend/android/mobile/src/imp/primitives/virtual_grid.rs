//! `virtual_grid` on Android — the Kotlin `RustVirtualGrid` ViewGroup
//! plus the framework-side windowing.
//!
//! See `RustVirtualGrid.kt` for why this is a hand-rolled two-axis
//! `ViewGroup` rather than a `RecyclerView` with a custom
//! `LayoutManager`. The split of responsibility here is the same as
//! every other backend's grid engine: Kotlin owns the gesture, the
//! fling and the child canvas offset; Rust owns which cells exist and
//! where, via the shared
//! `runtime_shared::primitives::virtual_grid::GridMetrics`.
//!
//! ## Units
//!
//! Metrics are dp (what `StyleRules` and Taffy reason in). Android
//! view geometry is device pixels, so every frame and content extent
//! handed across the JNI boundary is converted at the call site —
//! never the inputs, matching the sticky module's discipline.
//!
//! ## Frozen panes
//!
//! A cell's frame stays at its content-space origin (Kotlin's `scrollTo`
//! offsets the whole child canvas); a frozen cell is held at the viewport
//! edge with `translationX/Y` — `GridMetrics::display_origin` minus its
//! origin — set on every sync. A sync runs synchronously inside Kotlin's
//! `onScrollChanged` (the JNI trampoline drains the queue before
//! returning), so the translation lands in the frame the scroll draws.
//! Android hit-tests through translations, so a frozen cell takes the
//! touches where it is drawn.
//!
//! Z-order is CHILD order, which Android both draws and dispatches touches
//! by while no child sets a Z: scrolling cells at index 0, corners at the
//! end, cells frozen on one axis just before the lowest corner
//! ([`insert_index`]).
//!
//! ## Cell reuse
//!
//! With a [`GridRecycling`], a cell leaving the window is parked (views
//! kept) under its (reuse class, bands), and a cell entering takes a parked
//! one: rebound to the new position, re-framed and re-translated, and the
//! batch's rebinds flushed once (`newcore::flush_now`) inside the scroll
//! callback, before the frame draws. Whatever is still parked after the
//! sync is released.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use crate::imp::{with_env, AndroidBackend};
use jni::objects::{GlobalRef, JValue};
use jni::sys::jlong;
use runtime_shared::primitives::virtual_grid::{
    Band, CellKey, FrozenPanes, GridCallbacks, GridMetrics, GridRecycling, MountedWindow,
};

struct MountedCell {
    view: GlobalRef,
    scope_id: u64,
    /// The content key this cell was mounted for. `cell_key` is
    /// content-addressed so a data change that rewrites a cell (a sorted
    /// table: same `(col, row)`, another record) remounts it; a diff by
    /// position alone kept the old content on screen until the cell
    /// scrolled out and back.
    key: CellKey,
    /// `(column band, row band)` it was inserted for — decides its child
    /// order and whether a scroll re-translates it.
    bands: (Band, Band),
}

/// Per-grid state. Boxed and leaked to give Kotlin a stable pointer,
/// exactly like the 1-D adapter's callbacks box; `release` reclaims it.
pub(crate) struct GridState {
    pub(crate) grid_view: GlobalRef,
    pub(crate) callbacks: RefCell<Option<GridCallbacks<GlobalRef>>>,
    /// `Rc` so the intrinsic-size measure_fn
    /// (`runtime_layout::grid_intrinsic_measure`) reads the same live
    /// cell [`data_changed`] rebuilds.
    pub(crate) metrics: Rc<RefCell<GridMetrics>>,
    mounted: RefCell<HashMap<(usize, usize), MountedCell>>,
    last_window: RefCell<Option<MountedWindow>>,
    frozen: std::cell::Cell<FrozenPanes>,
    /// `VirtualGridHandle::keep_row_mounted`'s row.
    kept_row: std::cell::Cell<Option<usize>>,
    /// `VirtualGridHandle::keep_col_mounted`'s column.
    kept_col: std::cell::Cell<Option<usize>>,
    recycling: RefCell<Option<GridRecycling>>,
    /// Viewport in dp, reported by Kotlin's `onLayout`. Zero until the
    /// first layout pass — windowing against zero would mount nothing
    /// and cache that as current, so `sync` bails instead.
    viewport: RefCell<(f32, f32)>,
    overscan: runtime_shared::primitives::virtual_grid::GridOverscan,
    density: RefCell<f32>,
}

/// Registry keyed by the grid view's JObject pointer, mirroring the
/// sticky registry's keying scheme.
pub(crate) type GridRegistry = HashMap<usize, Rc<GridState>>;

pub(crate) fn create(
    b: &AndroidBackend,
    registry: &mut GridRegistry,
    callbacks: GridCallbacks<GlobalRef>,
    overscan: impl Into<runtime_shared::primitives::virtual_grid::GridOverscan>,
) -> GlobalRef {
    let overscan: runtime_shared::primitives::virtual_grid::GridOverscan = overscan.into();
    let metrics = GridMetrics::build(
        (callbacks.col_count)(),
        (callbacks.row_count)(),
        &*callbacks.col_width,
        &*callbacks.row_height,
    );

    let state = Rc::new(GridState {
        // Filled in below once the view exists; a placeholder global
        // ref would need a JObject we don't have yet, so the field is
        // written after construction via `Rc::get_mut`-free interior
        // mutability on the registry entry instead.
        grid_view: with_env(|env| {
            // Construct the Kotlin ViewGroup with a null native
            // pointer first; the real pointer is set below, once the
            // `Rc` has an address. Kotlin never dereferences it before
            // its first layout pass, which cannot happen inside this
            // function.
            let cls = env
                .find_class("io/idealyst/runtime/RustVirtualGrid")
                .expect("RustVirtualGrid class — staged with the Kotlin runtime");
            let obj = env
                .new_object(
                    &cls,
                    "(Landroid/content/Context;J)V",
                    &[JValue::Object(&b.context.as_obj()), JValue::Long(0)],
                )
                .expect("RustVirtualGrid construction");
            env.new_global_ref(obj).expect("global ref for grid view")
        }),
        callbacks: RefCell::new(Some(callbacks)),
        metrics: Rc::new(RefCell::new(metrics)),
        mounted: RefCell::new(HashMap::new()),
        last_window: RefCell::new(None),
        frozen: std::cell::Cell::new(FrozenPanes::NONE),
        kept_row: std::cell::Cell::new(None),
        kept_col: std::cell::Cell::new(None),
        recycling: RefCell::new(None),
        viewport: RefCell::new((0.0, 0.0)),
        overscan,
        density: RefCell::new(1.0),
    });

    let key = state.grid_view.as_obj().as_raw() as usize;
    // Hand Kotlin the registry KEY, not a raw `Rc` pointer. The key is
    // stable, and a stale callback after teardown looks up a missing
    // entry and no-ops — where a raw pointer would be a use-after-free.
    with_env(|env| {
        let _ = env.set_field(
            state.grid_view.as_obj(),
            "nativePtr",
            "J",
            JValue::Long(key as jlong),
        );
        // `nativePtr` is a `val` constructor property on the Kotlin
        // side, so the field write above can fail on a runtime that
        // enforces finality. Clear any pending exception so it can't
        // leak into the next JNI call.
        let _ = env.exception_clear();
        apply_content_size(env, &state);
    });

    let view = state.grid_view.clone();
    registry.insert(key, state);
    view
}

fn apply_content_size(env: &mut jni::JNIEnv, state: &GridState) {
    let density = *state.density.borrow();
    let (w, h) = state.metrics.borrow().content_size();
    let _ = env.call_method(
        state.grid_view.as_obj(),
        "setContentSize",
        "(II)V",
        &[
            JValue::Int((w * density).round() as i32),
            JValue::Int((h * density).round() as i32),
        ],
    );
    let _ = env.exception_clear();
}

/// Kotlin reports a new viewport (first layout, rotation, resize).
pub(crate) fn viewport_changed(
    backend: &mut AndroidBackend,
    key: usize,
    width_px: i32,
    height_px: i32,
) {
    let Some(state) = backend.virtual_grid_registry.get(&key).cloned() else {
        return;
    };
    let density = with_env(|env| {
        crate::imp::density_of(env, &state.grid_view.as_obj()).unwrap_or(1.0)
    });
    let density = if density <= 0.0 { 1.0 } else { density };
    *state.density.borrow_mut() = density;
    *state.viewport.borrow_mut() = (width_px as f32 / density, height_px as f32 / density);
    // The cached window is keyed to a viewport size, so a new viewport
    // must invalidate it — a resize that leaves the window's INDICES
    // unchanged still needs the content extent re-applied.
    *state.last_window.borrow_mut() = None;
    with_env(|env| apply_content_size(env, &state));
    sync(backend, key);
}

/// Counts or sizes changed.
pub(crate) fn data_changed(backend: &mut AndroidBackend, node: &GlobalRef) {
    let key = node.as_obj().as_raw() as usize;
    let Some(state) = backend.virtual_grid_registry.get(&key).cloned() else {
        return;
    };
    let rebuilt = state.callbacks.borrow().as_ref().map(|cb| {
        GridMetrics::build(
            (cb.col_count)(),
            (cb.row_count)(),
            &*cb.col_width,
            &*cb.row_height,
        )
    });
    let Some(m) = rebuilt else { return };
    *state.metrics.borrow_mut() = m;
    *state.last_window.borrow_mut() = None;
    with_env(|env| apply_content_size(env, &state));
    // New counts/sizes are a new intrinsic size: flag the node so the
    // pass armed below re-runs its measure_fn, or a fit-to-content grid
    // keeps its old (often empty → 0) height after an async load.
    let layout = backend.layout_for_view(node);
    backend.layout.mark_dirty(layout);
    sync(backend, key);
    // Nothing drains the queue on the way out of here, as the JNI
    // trampolines of `viewport_changed` and `on_scroll` do: the pass does. Safe where `queue_sync` is not: this fires on a real
    // data change, not once per pass.
    crate::schedule_layout_pass();
}

/// Set the frozen panes and re-window: the bands join the mounted set,
/// and mounted cells are re-inserted at their band's child order.
pub(crate) fn set_frozen(backend: &mut AndroidBackend, node: &GlobalRef, frozen: FrozenPanes) {
    let key = node.as_obj().as_raw() as usize;
    let Some(state) = backend.virtual_grid_registry.get(&key).cloned() else {
        return;
    };
    state.frozen.set(frozen);
    *state.last_window.borrow_mut() = None;
    sync(backend, key);
    crate::schedule_layout_pass();
}

/// Keep row `row` mounted outside the window (`VirtualGridHandle::
/// keep_row_mounted`) and re-window. Needs only the registry lookup, so a
/// shared borrow does — the handle reaches the backend through one.
pub(crate) fn set_kept_row(backend: &AndroidBackend, node: &GlobalRef, row: Option<usize>) {
    let key = node.as_obj().as_raw() as usize;
    let Some(state) = backend.virtual_grid_registry.get(&key).cloned() else {
        return;
    };
    if state.kept_row.replace(row) == row {
        return;
    }
    *state.last_window.borrow_mut() = None;
    queue_sync(key, state);
    crate::schedule_layout_pass();
}

/// Keep column `col` mounted outside the window (`VirtualGridHandle::
/// keep_col_mounted`) and re-window. Needs only the registry lookup, so a
/// shared borrow does — the handle reaches the backend through one.
pub(crate) fn set_kept_col(backend: &AndroidBackend, node: &GlobalRef, col: Option<usize>) {
    let key = node.as_obj().as_raw() as usize;
    let Some(state) = backend.virtual_grid_registry.get(&key).cloned() else {
        return;
    };
    if state.kept_col.replace(col) == col {
        return;
    }
    *state.last_window.borrow_mut() = None;
    queue_sync(key, state);
    crate::schedule_layout_pass();
}

/// Reuse cells from now on (module docs, "Cell reuse").
pub(crate) fn set_recycling(backend: &mut AndroidBackend, node: &GlobalRef, recycling: GridRecycling) {
    let key = node.as_obj().as_raw() as usize;
    if let Some(state) = backend.virtual_grid_registry.get(&key) {
        *state.recycling.borrow_mut() = Some(recycling);
    }
}

/// Re-window: diff the visible cell rect and mount/release the delta.
enum PendingJob {
    Sync(usize, Rc<GridState>),
    Teardown(TeardownJob),
}

/// A grid's cells, taken out of the registry, waiting to be dropped.
struct TeardownJob {
    grid_view: GlobalRef,
    cells: Vec<MountedCell>,
    release_cell: Option<Rc<dyn Fn(u64)>>,
}

runtime_tls::thread_local! {
    /// Work that must run with NO backend borrow held.
    ///
    /// `mount_cell` realizes a subtree and `release_cell` drops one, and
    /// both re-enter the backend through `create_*` / scope cleanups —
    /// `handlers::view::mount_view` opens with `backend.borrow_mut()`.
    /// Every path into a sync already holds that borrow: the layout pass,
    /// the `virtual_grid_data_changed` dispatch, and the scroll callback
    /// from `RustVirtualGrid`'s JNI export. Cloning `GridState` out of
    /// the registry does not end the borrow — it is the CALLER's.
    ///
    /// So the borrow-free half is queued here and drained where the
    /// borrow is provably gone. Cells mount one pass later than the
    /// layout that discovered them and mark the tree dirty on mount, so
    /// the following pass frames them.
    ///
    /// Without the deferral, `virtual_grid::mount_cell` aborts with
    /// `RefCell already borrowed` the moment a grid mounts (seen on iOS,
    /// which shares this structure).
    static PENDING: RefCell<Vec<PendingJob>> = const { RefCell::new(Vec::new()) };

    /// Mounted cells' view keys → the box this engine framed them at,
    /// keyed the way `view_to_layout` is.
    ///
    /// A mounted cell's root view has no Taffy PARENT — the engine
    /// places it in the grid's content space — so the layout pass sees
    /// it as a ROOT, computes it against the VIEWPORT and writes the
    /// result over the engine's frame. On iOS that turned every 40x44
    /// cell into 40x956 stacked at the origin. The pass consults this
    /// map to compute a cell against its own box and to leave its frame
    /// alone; the cell's subtree still lays out, inside the cell.
    static CELL_BOXES: RefCell<HashMap<usize, (f32, f32)>> = RefCell::new(HashMap::new());
}

/// The box a mounted grid cell was framed at, or `None` for any view
/// that is not a grid cell root. Consulted by `run_layout_pass`.
pub(crate) fn cell_box(view_key: usize) -> Option<(f32, f32)> {
    CELL_BOXES.with(|m| m.borrow().get(&view_key).copied())
}

/// Queue a sync, replacing any already queued for the same grid — the
/// diff is computed at drain time, so the later subsumes the earlier.
fn queue_sync(key: usize, state: Rc<GridState>) {
    PENDING.with(|p| {
        let mut p = p.borrow_mut();
        if let Some(slot) = p.iter_mut().find(
            |j| matches!(j, PendingJob::Sync(k, _) if *k == key),
        ) {
            *slot = PendingJob::Sync(key, state);
        } else {
            p.push(PendingJob::Sync(key, state));
        }
    });
    // NO `schedule_layout_pass()` here, and the omission is
    // load-bearing. `sync_all` queues EVERY registered grid on every
    // layout pass, so a schedule from this function makes each pass
    // arm the next one and the app spins the main thread forever —
    // measured at 25,488 passes in 90s, a constant view count, taps
    // and the robot bridge both dead. The queue does not need it: the
    // pass that queued this drains it on the way out, and the mounts
    // that drain performs dirty the tree themselves, which schedules
    // the pass that frames them. That settles, because a re-queued
    // sync whose window has not moved returns without mounting.
}

/// Run the queued mounts, releases and teardowns.
///
/// Under a borrow of the backend it runs nothing and arms a pass. Loops
/// because a teardown's scope cleanups can queue another grid's sync.
pub(crate) fn drain_pending() {
    // A scroll or viewport the view reports from inside our own layout pass
    // arrives under the pass's borrow: leave the jobs to a pass
    // of their own.
    if crate::imp::backend_is_borrowed() {
        if PENDING.with(|p| !p.borrow().is_empty()) {
            crate::schedule_layout_pass();
        }
        return;
    }
    for _ in 0..8 {
        let jobs: Vec<PendingJob> = PENDING.with(|p| std::mem::take(&mut *p.borrow_mut()));
        if jobs.is_empty() {
            return;
        }
        for job in jobs {
            match job {
                PendingJob::Sync(_, state) => sync_now(&state),
                PendingJob::Teardown(job) => teardown_now(job),
            }
        }
    }
}

/// Drop a torn-down grid's cells, with no backend borrow held (cell
/// scope cleanups re-borrow the backend; dropping them under the borrow
/// panics `RefCell already borrowed`).
fn teardown_now(job: TeardownJob) {
    for cell in job.cells {
        CELL_BOXES.with(|m| {
            m.borrow_mut()
                .remove(&crate::imp::AndroidBackend::node_key(&cell.view))
        });
        with_env(|env| {
            let _ = env.call_method(
                job.grid_view.as_obj(),
                "removeView",
                "(Landroid/view/View;)V",
                &[JValue::Object(&cell.view.as_obj())],
            );
        });
        if let Some(release) = job.release_cell.as_ref() {
            release(cell.scope_id);
        }
    }
}

pub(crate) fn sync(backend: &mut AndroidBackend, key: usize) {
    let Some(state) = backend.virtual_grid_registry.get(&key).cloned() else {
        return;
    };
    // The registry lookup is the only part needing the backend, and the
    // caller holds its borrow — hand the rest to the queue. See `PENDING`.
    queue_sync(key, state);
}

/// The grid sync itself, run with no backend borrow held.
fn sync_now(state: &GridState) {
    let viewport = *state.viewport.borrow();
    if viewport.0 <= 0.0 || viewport.1 <= 0.0 {
        // Layout hasn't run yet. Bail WITHOUT caching so the next
        // viewport report retries.
        return;
    }
    let density = *state.density.borrow();
    let scroll = with_env(|env| {
        let x = env
            .call_method(state.grid_view.as_obj(), "getScrollX", "()I", &[])
            .and_then(|v| v.i())
            .unwrap_or(0) as f32;
        let y = env
            .call_method(state.grid_view.as_obj(), "getScrollY", "()I", &[])
            .and_then(|v| v.i())
            .unwrap_or(0) as f32;
        (x / density, y / density)
    });

    let frozen = state.frozen.get();
    let window = state
        .metrics
        .borrow()
        .pane_window(scroll, viewport, state.overscan, frozen)
        .keeping_row(state.kept_row.get())
        .keeping_col(state.kept_col.get());

    // Frozen cells follow every scroll, whether or not the window moved.
    if !frozen.is_none() {
        let m = state.metrics.borrow();
        for ((col, row), cell) in state.mounted.borrow().iter() {
            if cell.bands != (Band::Scrolling, Band::Scrolling) {
                hold(&cell.view, &m, *col, *row, scroll, viewport, frozen, density);
            }
        }
    }

    if *state.last_window.borrow() == Some(window) {
        return;
    }
    // A window that was invalidated (a data change, a new viewport) may
    // have moved every surviving cell: a width or height changed.
    let reframe_all = state.last_window.borrow().is_none();
    *state.last_window.borrow_mut() = Some(window);

    // Release cells that left the window first, so their scopes free
    // before the incoming ones allocate. A cell whose band changed is
    // remounted at its new child order.
    let leaving: Vec<(usize, usize)> = state
        .mounted
        .borrow()
        .iter()
        .filter(|((c, r), cell)| !window.contains(*c, *r) || cell.bands != window.bands(*c, *r))
        .map(|(slot, _)| *slot)
        .collect();
    let recycling = state.recycling.borrow().clone();
    let mut pool: HashMap<(u64, (Band, Band)), Vec<MountedCell>> = HashMap::new();
    for slot in leaving {
        let cell = state.mounted.borrow_mut().remove(&slot);
        let Some(cell) = cell else { continue };
        match &recycling {
            // Parked under the class of the position it LEFT.
            Some(r) => pool.entry(((r.reuse_class)(slot.0, slot.1), cell.bands)).or_default().push(cell),
            None => unmount(state, cell),
        }
    }
    let mut rebound = false;

    // Mount cells that entered — and re-mount any whose CONTENT changed
    // under them, which a positional diff cannot see.
    for (col, row) in window.cells() {
        let key_now = state.callbacks.borrow().as_ref().map(|c| (c.cell_key)(col, row));
        let mounted_key = state.mounted.borrow().get(&(col, row)).map(|m| m.key);
        match (mounted_key, key_now) {
            (Some(old), Some(new)) if old == new => {
                if reframe_all {
                    if let Some(cell) = state.mounted.borrow().get(&(col, row)) {
                        let m = state.metrics.borrow();
                        let (w, h) = m.cell_size(col, row);
                        CELL_BOXES.with(|b| {
                            b.borrow_mut().insert(crate::imp::AndroidBackend::node_key(&cell.view), (w, h))
                        });
                        set_frame(state, &cell.view, &m, col, row, density);
                        hold(&cell.view, &m, col, row, scroll, viewport, frozen, density);
                    }
                }
                continue;
            }
            // A reusable cell follows its data reactively: a new key needs
            // no rebuild (`virtual_grid_recycled`'s contract).
            (Some(_), Some(new)) if recycling.is_some() => {
                if let Some(cell) = state.mounted.borrow_mut().get_mut(&(col, row)) {
                    cell.key = new;
                }
                continue;
            }
            // Releasing FIRST keeps the scope count flat rather than
            // doubling for a frame.
            (Some(_), _) => {
                let stale = state.mounted.borrow_mut().remove(&(col, row));
                if let Some(stale) = stale {
                    unmount(state, stale);
                }
            }
            (None, _) => {}
        }
        // Reuse a parked cell of this position's class and bands: rebind it
        // (staged; flushed once below) and move it here.
        let bands = window.bands(col, row);
        if let Some(r) = &recycling {
            let parked = pool.get_mut(&((r.reuse_class)(col, row), bands)).and_then(Vec::pop);
            if let Some(mut cell) = parked {
                (r.rebind_cell)(cell.scope_id, col, row);
                let m = state.metrics.borrow();
                let (w, h) = m.cell_size(col, row);
                CELL_BOXES.with(|b| b.borrow_mut().insert(crate::imp::AndroidBackend::node_key(&cell.view), (w, h)));
                set_frame(state, &cell.view, &m, col, row, density);
                hold(&cell.view, &m, col, row, scroll, viewport, frozen, density);
                drop(m);
                cell.key = key_now.unwrap_or_default();
                state.mounted.borrow_mut().insert((col, row), cell);
                rebound = true;
                continue;
            }
        }
        let mount = state.callbacks.borrow().as_ref().map(|c| c.mount_cell.clone());
        let Some(mount) = mount else { break };
        let (view, scope_id) = mount(col, row);
        let (w, h) = state.metrics.borrow().cell_size(col, row);
        // Tell the layout pass this root is a cell, not a screen — see
        // `CELL_BOXES`. Kotlin's `setCellFrame` re-applies the FRAME on
        // every pass, so the visible symptom here is milder than iOS's;
        // the cell's SUBTREE would still be computed against the
        // viewport without this.
        CELL_BOXES.with(|m| {
            m.borrow_mut()
                .insert(crate::imp::AndroidBackend::node_key(&view), (w, h))
        });
        let index = insert_index(state, bands);
        with_env(|env| {
            let _ = env.call_method(
                state.grid_view.as_obj(),
                "addView",
                "(Landroid/view/View;I)V",
                &[JValue::Object(&view.as_obj()), JValue::Int(index)],
            );
            let _ = env.exception_clear();
        });
        {
            let m = state.metrics.borrow();
            set_frame(state, &view, &m, col, row, density);
            hold(&view, &m, col, row, scroll, viewport, frozen, density);
        }
        state.mounted.borrow_mut().insert(
            (col, row),
            MountedCell { view, scope_id, key: key_now.unwrap_or_default(), bands },
        );
    }
    // The batch's rebinds land in one flush, inside this scroll callback.
    if rebound {
        crate::newcore::flush_now();
    }
    for cell in pool.into_values().flatten() {
        unmount(state, cell);
    }
}

/// Detach a cell and drop its scope.
fn unmount(state: &GridState, cell: MountedCell) {
    CELL_BOXES.with(|m| {
        m.borrow_mut()
            .remove(&crate::imp::AndroidBackend::node_key(&cell.view))
    });
    with_env(|env| {
        let _ = env.call_method(
            state.grid_view.as_obj(),
            "removeView",
            "(Landroid/view/View;)V",
            &[JValue::Object(&cell.view.as_obj())],
        );
        let _ = env.exception_clear();
    });
    let release = state.callbacks.borrow().as_ref().map(|c| c.release_cell.clone());
    if let Some(release) = release {
        release(cell.scope_id);
    }
}

/// The cell's content-space frame in device pixels. `RustVirtualGrid`
/// stores it and re-applies it on every layout pass, so the frame
/// survives Android re-laying the container out.
fn set_frame(state: &GridState, view: &GlobalRef, m: &GridMetrics, col: usize, row: usize, density: f32) {
    let (x, y) = m.cell_origin(col, row);
    let (w, h) = m.cell_size(col, row);
    with_env(|env| {
        let _ = env.call_method(
            state.grid_view.as_obj(),
            "setCellFrame",
            "(Landroid/view/View;IIII)V",
            &[
                JValue::Object(&view.as_obj()),
                JValue::Int((x * density).round() as i32),
                JValue::Int((y * density).round() as i32),
                JValue::Int((w * density).round() as i32),
                JValue::Int((h * density).round() as i32),
            ],
        );
        let _ = env.exception_clear();
    });
}

/// Translate a cell from its origin to where it draws
/// (`GridMetrics::display_origin`): zero for a scrolling cell, the sticky
/// offset for a frozen one. Device pixels.
#[allow(clippy::too_many_arguments)]
fn hold(
    view: &GlobalRef,
    m: &GridMetrics,
    col: usize,
    row: usize,
    scroll: (f32, f32),
    viewport: (f32, f32),
    frozen: FrozenPanes,
    density: f32,
) {
    let (ox, oy) = m.cell_origin(col, row);
    let (dx, dy) = m.display_origin(col, row, scroll, viewport, frozen);
    with_env(|env| {
        let _ = env.call_method(view.as_obj(), "setTranslationX", "(F)V", &[JValue::Float((dx - ox) * density)]);
        let _ = env.call_method(view.as_obj(), "setTranslationY", "(F)V", &[JValue::Float((dy - oy) * density)]);
        let _ = env.exception_clear();
    });
}

/// Where a new cell goes in the child list (module docs): scrolling cells
/// at 0, corners at the end, cells frozen on one axis just before the
/// lowest corner.
fn insert_index(state: &GridState, bands: (Band, Band)) -> i32 {
    let corner = |b: (Band, Band)| b.0 != Band::Scrolling && b.1 != Band::Scrolling;
    if bands == (Band::Scrolling, Band::Scrolling) {
        return 0;
    }
    if corner(bands) {
        // Append: corners are the top tier.
        return with_env(|env| {
            env.call_method(state.grid_view.as_obj(), "getChildCount", "()I", &[])
                .and_then(|r| r.i())
                .unwrap_or(0)
        });
    }
    // Below the LOWEST corner in child order: below any corner would let an
    // edge cell land between two corners, above one of them.
    let corners: Vec<GlobalRef> =
        state.mounted.borrow().values().filter(|m| corner(m.bands)).map(|m| m.view.clone()).collect();
    with_env(|env| {
        let lowest = corners
            .iter()
            .filter_map(|v| {
                env.call_method(state.grid_view.as_obj(), "indexOfChild", "(Landroid/view/View;)I", &[JValue::Object(&v.as_obj())])
                    .and_then(|r| r.i())
                    .ok()
                    .filter(|i| *i >= 0)
            })
            .min();
        let _ = env.exception_clear();
        match lowest {
            Some(i) => i,
            None => env
                .call_method(state.grid_view.as_obj(), "getChildCount", "()I", &[])
                .and_then(|r| r.i())
                .unwrap_or(0),
        }
    })
}

/// Author scroll observer + re-window, called from the Kotlin
/// `onScrollChanged` trampoline. One path for drags, flings and
/// programmatic scrolls.
pub(crate) fn on_scroll(backend: &mut AndroidBackend, key: usize, x: f32, y: f32) {
    sync(backend, key);
    let Some(state) = backend.virtual_grid_registry.get(&key).cloned() else {
        return;
    };
    let author = state.callbacks.borrow().as_ref().and_then(|c| c.on_scroll.clone());
    if let Some(f) = author {
        f(x, y);
    }
}

pub(crate) fn release(backend: &mut AndroidBackend, node: &GlobalRef) {
    let key = node.as_obj().as_raw() as usize;
    let Some(state) = backend.virtual_grid_registry.remove(&key) else {
        return;
    };
    // Take the callbacks out FIRST so a scroll event still in flight
    // sees `None` and bails rather than mounting into a torn-down grid
    // — the same guard the 1-D data source uses.
    let cbs = state.callbacks.borrow_mut().take();
    let release_cell = cbs.as_ref().map(|c| c.release_cell.clone());
    let drained: Vec<MountedCell> = state
        .mounted
        .borrow_mut()
        .drain()
        .map(|(_, v)| v)
        .collect();
    with_env(|env| {
        let _ = env.call_method(state.grid_view.as_obj(), "removeAllViews", "()V", &[]);
        let _ = env.exception_clear();
    });
    // Queued, not run: this runs under the caller's backend borrow, and
    // dropping a cell scope re-enters it. `removeAllViews` above already
    // detached them, so the teardown job only drops the scopes.
    PENDING.with(|p| {
        p.borrow_mut().push(PendingJob::Teardown(TeardownJob {
            grid_view: state.grid_view.clone(),
            cells: drained,
            release_cell,
        }))
    });
    crate::schedule_layout_pass();
}

/// Scroll so `(col, row)` sits at the scrolling area's leading corner,
/// past the frozen header and columns (`GridMetrics::scroll_target`). From
/// the LIVE metrics — column widths may have changed since mount.
pub(crate) fn scroll_to_cell(backend: &AndroidBackend, node: &GlobalRef, col: usize, row: usize) {
    let key = node.as_obj().as_raw() as usize;
    let Some(state) = backend.virtual_grid_registry.get(&key) else {
        return;
    };
    let current = scroll_offset(node);
    let viewport = *state.viewport.borrow();
    let (x, y) = state.metrics.borrow().scroll_target(col, row, current, viewport, state.frozen.get());
    scroll_to(node, x, y);
}

pub(crate) fn scroll_offset(node: &GlobalRef) -> (f32, f32) {
    with_env(|env| {
        let view = node.as_obj();
        let d = crate::imp::density_of(env, &view).unwrap_or(1.0);
        let d = if d <= 0.0 { 1.0 } else { d };
        let x = env
            .call_method(&view, "getScrollX", "()I", &[])
            .and_then(|v| v.i())
            .unwrap_or(0) as f32;
        let y = env
            .call_method(&view, "getScrollY", "()I", &[])
            .and_then(|v| v.i())
            .unwrap_or(0) as f32;
        (x / d, y / d)
    })
}

/// Absolute scroll in dp. `RustVirtualGrid.scrollToDp` does the
/// conversion and the clamp on the Kotlin side, where the content
/// extent lives.
pub(crate) fn scroll_to(node: &GlobalRef, x: f32, y: f32) {
    with_env(|env| {
        let _ = env.call_method(
            node.as_obj(),
            "scrollToDp",
            "(FF)V",
            &[JValue::Float(x), JValue::Float(y)],
        );
        let _ = env.exception_clear();
    });
}
