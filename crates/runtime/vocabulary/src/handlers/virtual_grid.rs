//! `virtual_grid` handler — the two-axis sibling of
//! `handlers/virtualizer.rs`.
//!
//! The contract is the virtualizer's, widened to a cell coordinate;
//! read that module's header for the full rationale on lazy
//! realization, detached rows, and per-item ownership scopes. What
//! differs here:
//!
//! - **Cells are keyed by `(col, row)`**, not a flat index. The
//!   backend's window is a rectangle, so a flat index would have every
//!   engine doing divmod against a column count that can change under
//!   it mid-frame.
//! - **No measured-size cache.** The virtualizer keeps one because a
//!   1-D list reconciles a single axis; a grid cell's measured height
//!   would have to agree with its whole row, so sizes are
//!   author-supplied only (see the primitive's module docs). That
//!   removes the scope-id → key reverse map entirely.
//!
//! Like a list's rows, each cell is built in the context frame the grid
//! mounted in, so a cell `inject`s what the components above the grid
//! provided — on first build, on a rebuild, and for a reused cell, whose
//! position-driven effects keep the frame they were created in.
//!
//! Cells register in the robot registry under the grid's own element
//! (`ElementKind::Virtualizer`), as a virtualizer's rows do under the list.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use runtime_shared::primitives::virtual_grid::{CellKey, GridCallbacks, GridRecycling};
use runtime_scene::{realize, single_root, Element, MountCx, Realized, Registry};

use crate::glue::IntoElement as _;
use runtime_world::{collect_owned, effect, untrack, Owned};

use crate::caps::{GridOps, IntrospectionOps};
use crate::prims::{PrimCell, VirtualGridPrim};
use crate::style_attach::{attach_style, on_teardown, StyleServices};

use super::virtualizer::RowParent;

/// Register the `virtual_grid` handler (called from `register_builtins`).
pub fn register_virtual_grid<H>(registry: &mut Registry<H>)
where
    H: GridOps + StyleServices + IntrospectionOps + 'static,
{
    registry.register::<PrimCell<VirtualGridPrim>, _>(|cx, p, children| {
        mount_virtual_grid(cx, p.take(), children)
    });
}

/// One mounted cell's ownership: the realized subtree PLUS the scope
/// that collected creations made while *constructing* the cell
/// element. Same two-part shape (and the same leak it prevents) as the
/// virtualizer's `RowScope`.
struct CellScope<N> {
    /// The cell's root node, handed to `Host::release_subtree` when the
    /// cell is discarded.
    node: N,
    /// The cell's position, for a reusable cell (`virtual_grid_recycled`):
    /// a rebind writes it.
    slot: Option<runtime_world::Signal<(usize, usize)>>,
    _realized: Realized<N>,
    _extra: Owned,
}

/// Mount a `virtual_grid`.
///
/// Sequence mirrors the virtualizer exactly — build the callback
/// bundle → `create_virtual_grid` → data effect (first fire at mount)
/// → attach_style → teardown probe → ref-fill — so teardown order is
/// the same on both primitives.
pub fn mount_virtual_grid<H>(
    cx: &mut MountCx<'_, H>,
    prim: VirtualGridPrim,
    _children: Vec<Element>,
) -> H::Node
where
    H: GridOps + StyleServices + IntrospectionOps,
{
    let backend = cx.backend().clone();
    let registry: Rc<Registry<H>> = cx.registry().clone();

    let scopes: Rc<RefCell<HashMap<u64, CellScope<H::Node>>>> =
        Rc::new(RefCell::new(HashMap::new()));
    let next_scope_id: Rc<RefCell<u64>> = Rc::new(RefCell::new(0));
    // Where cells register in the robot registry (filled below, once the
    // grid itself is registered).
    let cell_parent: Rc<RowParent> = Rc::new(RowParent::default());

    let col_count: Rc<dyn Fn() -> usize> = Rc::from(prim.col_count);
    let row_count: Rc<dyn Fn() -> usize> = Rc::from(prim.row_count);

    // The context frame the grid mounts in. The backend asks for cells
    // later, from its own scroll and layout callbacks, where no tree frame
    // is ambient; each cell is built inside this one so its `inject` sees
    // what the components above the grid provided, as a plain child would.
    let context = runtime_world::context_frame();

    // mount_cell: realize the cell for `(col, row)` detached, inside a
    // fresh ownership scope, in the grid's context frame.
    let mount_cell: Rc<dyn Fn(usize, usize) -> (H::Node, u64)> = {
        let backend = backend.clone();
        let registry = registry.clone();
        let render = prim.render_cell.clone();
        let recycle = prim.recycle.clone();
        let scopes = scopes.clone();
        let next_id = next_scope_id.clone();
        let cell_parent = cell_parent.clone();
        let context = context.clone();
        Rc::new(move |col, row| {
            // Element construction runs INSIDE the cell's collector and
            // untracked — only the backend's window math decides cell
            // lifetime, never a stray signal read during construction.
            let ((node, realized, slot), extra) = context.enter(|| cell_parent.enter(|| {
                collect_owned(|| {
                    // A reusable cell reads its position from a signal it
                    // owns, so a rebind can move it; a fixed one is built
                    // for this position.
                    let (element, slot) = match &recycle {
                        Some(r) => {
                            let slot = runtime_world::signal((col, row));
                            (untrack(|| (r.render)(slot.read_only())), Some(slot))
                        }
                        None => (untrack(|| render(col, row)), None),
                    };
                    // The engine measures and positions this one node, so a
                    // several-node cell needs a real box: an anchor has no size.
                    let element = single_root(element, |nodes| crate::glue::view(nodes).into_element());
                    let realized = realize(&backend, &registry, element);
                    let mut nodes = realized.collect_nodes();
                    let node = match nodes.len() {
                        1 => nodes.pop().expect("len checked"),
                        n => panic!(
                            "virtual_grid render_cell({col}, {row}) must produce a single-root \
                             element (got {n} top-level nodes)"
                        ),
                    };
                    (node, realized, slot)
                })
            }));
            let id = {
                let mut n = next_id.borrow_mut();
                let v = *n;
                *n = n.checked_add(1).unwrap_or(0);
                v
            };
            scopes.borrow_mut().insert(
                id,
                CellScope {
                    node: node.clone(),
                    slot,
                    _realized: realized,
                    _extra: extra,
                },
            );
            (node, id)
        })
    };

    // release_cell: drop the cell scope (frees every signal/effect
    // inside it). Taken OUT of the map before dropping so cell
    // cleanups can never observe a held map borrow.
    //
    // A discarded cell is RELEASED, not just detached: `release_subtree`
    // lets a host with per-node side tables (the native backends' layout
    // registrations) free them — the contract every owner that drops a
    // `Realized` for good follows. Without it each cell that scrolled away
    // stayed registered for the life of the app. Called while the cell is
    // still assembled, as the contract requires; the backends call
    // `release_cell` with no backend borrow held.
    let release_cell: Rc<dyn Fn(u64)> = {
        let scopes = scopes.clone();
        let backend = backend.clone();
        Rc::new(move |id| {
            let cell = scopes.borrow_mut().remove(&id);
            if let Some(cell) = &cell {
                backend.borrow_mut().release_subtree(&cell.node);
            }
            drop(cell);
        })
    };

    let cell_key: Rc<dyn Fn(usize, usize) -> CellKey> = prim.cell_key.clone();

    let callbacks = GridCallbacks {
        col_count: col_count.clone(),
        row_count: row_count.clone(),
        col_width: prim.col_width.clone(),
        row_height: prim.row_height.clone(),
        cell_key,
        mount_cell,
        release_cell,
        on_scroll: prim.on_scroll,
    };

    let node = backend
        .borrow_mut()
        .create_virtual_grid(callbacks, prim.overscan, &prim.a11y);
    if !prim.frozen.is_none() {
        backend.borrow_mut().set_virtual_grid_frozen(&node, prim.frozen);
    }
    if let Some(recycle) = prim.recycle.clone() {
        // Point a mounted reusable cell at another position: write its slot.
        // The write stages; the backend's glue flushes it before drawing.
        let rebind_cell: Rc<dyn Fn(u64, usize, usize)> = {
            let scopes = scopes.clone();
            Rc::new(move |id, col, row| {
                let slot = scopes.borrow().get(&id).and_then(|c| c.slot);
                if let Some(slot) = slot {
                    slot.set((col, row));
                }
            })
        };
        backend.borrow_mut().set_virtual_grid_recycling(
            &node,
            GridRecycling { reuse_class: recycle.reuse_class, rebind_cell },
        );
    }
    #[cfg(feature = "robot")]
    {
        let _robot = crate::robot::register_mount(
            &backend,
            &node,
            crate::robot::ElementKind::Virtualizer,
            None,
            prim.a11y.label.clone(),
            None,
            crate::robot::MountActions {
                // Through the handle, as a virtualizer's: a native scroll
                // write can run author callbacks that re-borrow the
                // backend. A grid scrolls both ways, so a test can bring a
                // far column into view, which then mounts.
                set_scroll: Some({
                    let handle = backend.borrow().make_virtual_grid_handle(&node);
                    Rc::new(move |x, y| handle.scroll_to(x, y))
                }),
                scroll_axis: Some(runtime_shared::ScrollAxis::Both),
                state: Some({
                    let handle = backend.borrow().make_virtual_grid_handle(&node);
                    Rc::new(move || {
                        let (x, y) = handle.scroll_offset();
                        crate::robot::ElementState { scroll: Some((x as f64, y as f64)), ..Default::default() }
                    })
                }),
                ..Default::default()
            },
        );
        cell_parent.capture();
    }

    // Data effect: touching BOTH counts and every size subscribes to
    // whatever signals they read, so a change to rows, columns or a size
    // (a column sharing the visible width) re-queries metrics and
    // re-diffs the mounted set. Reading everything unconditionally
    // matters — short-circuiting on one would silently drop the other
    // axis's dependency. The size reads cost what the backend's metrics
    // rebuild costs anyway (one call per column and per row).
    {
        let backend = backend.clone();
        let node = node.clone();
        let cols = col_count;
        let rows = row_count;
        let (col_width, row_height) = (prim.col_width.clone(), prim.row_height.clone());
        let _data = effect(move || {
            let (c, r) = (cols(), rows());
            for i in 0..c {
                let _ = col_width(i);
            }
            for i in 0..r {
                let _ = row_height(i);
            }
            backend.borrow_mut().virtual_grid_data_changed(&node);
        });
    }

    if let Some(style) = prim.style {
        attach_style(&backend, &node, style);
    }

    // Teardown: drop the live cells, then release the backend's side.
    // Registered AFTER attach_style so teardown order matches the
    // virtualizer's (unstyle first, then release).
    {
        let b = backend.clone();
        let n = node.clone();
        let scopes = scopes.clone();
        on_teardown(move || {
            // Cells die FIRST, with no backend borrow held — the same
            // hard-abort the virtualizer's probe carries in full. A
            // cell's nodes are styled, a styled node's teardown takes
            // `backend.borrow_mut()`, and the callbacks bundle every
            // backend drops inside `release_virtual_grid` OWNS this
            // map. Draining here also makes a backend's own
            // `release_cell` calls no-ops.
            let cells = std::mem::take(&mut *scopes.borrow_mut());
            for cell in cells.values() {
                b.borrow_mut().release_subtree(&cell.node);
            }
            drop(cells);

            // Now the backend drops its listeners + callback handles so
            // queued scroll/resize events can't call into freed
            // per-cell scopes.
            b.borrow_mut().release_virtual_grid(&n);
        });
    }

    if let Some(fill) = prim.ref_fill {
        let handle = backend.borrow().make_virtual_grid_handle(&node);
        fill(handle);
    }

    node
}
