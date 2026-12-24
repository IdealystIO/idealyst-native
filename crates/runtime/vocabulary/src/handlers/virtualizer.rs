//! Virtualizer handler — the closure path (`render_item(idx)` per row).
//!
//! There is no structured / generator-backend path (slot capture +
//! `row_template` + `note_virtualizer_binding`): every author shape
//! lowers to the closure form (crate docs).

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use runtime_shared::accessibility::{default_role, PrimitiveKind};
use runtime_shared::primitives::virtualizer::{ContentInset, ItemKey};
use runtime_shared::VirtualizerCallbacks;
use runtime_scene::{realize, single_root, Element, MountCx, Realized, Registry};

use crate::glue::IntoElement as _;
use runtime_world::{collect_owned, effect, untrack, Owned, Value};

use crate::caps::{A11yOps, IntrospectionOps, ScrollOps, VirtualizerOps};
use crate::prims::{PrimCell, VirtualizerPrim};
use crate::style_attach::{attach_style, on_teardown, StyleServices};
use super::initial_of;

/// Register the `virtualizer` handler (called from `register_builtins`).
pub fn register_virtualizer<H>(registry: &mut Registry<H>)
where
    H: VirtualizerOps + ScrollOps + StyleServices + IntrospectionOps + A11yOps + 'static,
{
    registry.register::<PrimCell<VirtualizerPrim>, _>(|cx, p, children| {
        mount_virtualizer(cx, p.take(), children)
    });
}

/// One mounted row's ownership: the realized subtree PLUS the scope
/// that collected creations made while *constructing* the row element.
/// `realize()` only collects what the mount walk creates, not what
/// element construction creates. Without `extra`, a signal/effect created inside a
/// row's builder chain (component props, probe effects) would be
/// world-root-owned and leak until world drop instead of dying on
/// `release_item` — the "row state pinned forever" leak class.
struct RowScope<N> {
    _realized: Realized<N>,
    _extra: Owned,
    /// The item this row was rendered from (`ItemDiff::capture`), for
    /// `item_changed`. Lives in the row scope so it dies on release.
    snapshot: Option<Box<dyn std::any::Any>>,
}

/// Mount a `virtualizer`.
///
/// Sequence: build the callback bundle → `create_virtualizer` →
/// data-changed effect (first fire at mount) → attach_style → teardown
/// probe (`release_virtualizer`) → ref-fill. Effects are freed in
/// creation order, so teardown runs: data effect (no cleanup), style
/// probe (`on_node_unstyled`), release probe (`release_virtualizer`).
///
/// # The backend-callback contract
///
/// - **Lazy row realization inverts control**: the platform asks for
///   rows via `mount_item`/`release_item`; the handler must therefore
///   capture the backend + registry `Rc`s — `MountCx` is dead by the
///   time a scroll event mounts a row. The backend MUST invoke
///   `mount_item`/`release_item` with the owning world ambient (inside
///   `World::enter`): `mount_item` REALIZES — creation-side work
///   (`theme_ctx` → `inject`) that panics outside `enter`. Note the
///   settled dispatch-site flush drivers do NOT provide this for free —
///   ordinary author callbacks run outside `enter` (they only stage
///   writes through captured handles), so each backend's newcore
///   `VirtualizerOps` wrapper enters the boot-stored world around
///   mount/release explicitly (`enter_mounted_world`; the
///   flat_list-renders-zero-rows bug was every backend missing this).
///   The backend must also NOT invoke `mount_item` synchronously inside
///   `create_virtualizer` (the backend is mutably borrowed there —
///   web/iOS/Android all defer the initial window fill). The same holds for
///   `virtualizer_data_changed`, which the data effect below calls under
///   `borrow_mut()`: a backend must defer the reload (its row releases
///   AND remounts) to a later turn — the GTK backend once reloaded
///   in-call and panicked "already borrowed" on the first data change
///   with mounted rows.
/// - **`release_item` inside `release_virtualizer` is allowed, and is a
///   no-op.** The backend IS mutably borrowed there, so the mirror of
///   the `mount_item` rule would forbid it — but dropping the callbacks
///   bundle releases the rows whether the backend asks or not, so the
///   rule was unenforceable. The teardown probe therefore drains the
///   scope map before it takes the borrow: by the time any backend
///   releases its cells there is nothing left to free, and no row
///   teardown can re-enter `backend.borrow_mut()`. See the probe.
/// - **Rows realize DETACHED.** Nothing here attaches a row to the
///   scene tree or assumes in-tree layout — macOS mounts rows as
///   Taffy-orphan cells laid out via `layout_detached_root`; the
///   handler hands the backend
///   a bare node and the backend owns placement.
/// - **Rows build in the list's context frame.** A row is built long
///   after the walk that mounted the list has returned, from a backend
///   callback where no tree frame is ambient, so `mount_item` re-enters
///   the frame captured at mount (`runtime_world::ContextFrame`). A row's
///   `inject` then sees what the components above the list provided,
///   exactly as a plain child does; without it the row was the root of a
///   new tree and saw only world-wide provisions.
/// - **Per-row ownership scope**: each row's signals/effects die on
///   `release_item` (drop of its [`RowScope`]) — without this, queued
///   platform events fire into freed row state ("signal used after its
///   scope was dropped").
/// - **A row renders once per mount; a changed survivor is remounted by
///   the backend.** `mount_item` builds the row from `render_item(idx)`
///   untracked and, when the prim carries an `ItemDiff` (`flat_list`
///   does, from `T: PartialEq`), stores a snapshot of the item in the
///   row scope. `item_changed(idx)` compares that snapshot with the item
///   now at `idx`; a keyed-diff backend (web, Android, macOS, iOS)
///   releases + remounts a surviving key whose item changed and keeps an
///   unchanged survivor's node. `live_by_key` maps a key to its live row so the
///   backend can ask by the key's NEW index after a reorder.
/// - **The measured-size cache is keyed by item KEY, not scope id, and
///   deliberately survives release**: a re-entering row reuses its
///   previously measured size instead of restarting from the estimate.
///   `set_measured_size` arrives keyed by scope id (that's what the
///   backend stored), so a scope-id → key reverse map bridges; the
///   reverse-map entry IS removed on release.
/// - **Rows register under the list.** Under the `robot` feature the list
///   is an element (`ElementKind::Virtualizer`) and every row realizes at
///   the registry position captured at mount, below it ([`RowParent`]).
///   Rows realize detached — on every backend each one sits in its own
///   native cell — so without this each row was a registry ROOT:
///   `get_parent` stopped at the row, `within(list)` never matched one,
///   the robot's visibility never saw the list clip it, and a refused
///   native tap named the list as the element on top of its own row.
pub fn mount_virtualizer<H>(
    cx: &mut MountCx<'_, H>,
    mut prim: VirtualizerPrim,
    _children: Vec<Element>,
) -> H::Node
where
    H: VirtualizerOps + ScrollOps + StyleServices + IntrospectionOps + A11yOps,
{
    let backend = cx.backend().clone();
    let registry: Rc<Registry<H>> = cx.registry().clone();

    // Per-item scope registry, shared (Rc) between the mount/release
    // closures the backend holds. Monotonic u64 ids identify mounted
    // rows; the backend stores the id alongside its cell/pool entry.
    let scopes: Rc<RefCell<HashMap<u64, RowScope<H::Node>>>> =
        Rc::new(RefCell::new(HashMap::new()));
    // Measured sizes, keyed by item KEY (survives release — see above).
    let measured_sizes: Rc<RefCell<HashMap<ItemKey, f32>>> =
        Rc::new(RefCell::new(HashMap::new()));
    // scope id → key reverse map for `set_measured_size`.
    let scope_id_to_key: Rc<RefCell<HashMap<u64, ItemKey>>> =
        Rc::new(RefCell::new(HashMap::new()));
    let next_scope_id: Rc<RefCell<u64>> = Rc::new(RefCell::new(0));
    // Where rows register in the robot registry: under the list, filled
    // once the list's own node exists and is registered (below).
    let row_parent: Rc<RowParent> = Rc::new(RowParent::default());
    // key → scope id of the LIVE row showing it, for `item_changed`
    // (the backend asks by the key's NEW index). Entries die on release.
    let live_by_key: Rc<RefCell<HashMap<ItemKey, u64>>> = Rc::new(RefCell::new(HashMap::new()));
    let item_diff = prim.item_diff;

    let item_count: Rc<dyn Fn() -> usize> = Rc::from(prim.item_count);
    let item_key: Rc<dyn Fn(usize) -> ItemKey> = Rc::from(prim.item_key);

    let measure_sizes = prim.item_size.is_measured();
    let user_size: Rc<dyn Fn(usize) -> f32> = match prim.item_size {
        runtime_shared::primitives::virtualizer::ItemSize::Known(f)
        | runtime_shared::primitives::virtualizer::ItemSize::Measured(f) => f,
    };

    // `item_size` with the measured-override store layered on top: a
    // measured value (by key, so it survives reorder AND release) wins
    // over the author's known/estimate.
    let item_size: Rc<dyn Fn(usize) -> f32> = {
        let measured = measured_sizes.clone();
        let key_fn = item_key.clone();
        Rc::new(move |idx| {
            let key = key_fn(idx);
            if let Some(v) = measured.borrow().get(&key) {
                return *v;
            }
            user_size(idx)
        })
    };

    // The context frame the list mounts in. The backend asks for rows
    // later, from its own scroll and layout callbacks, where no tree frame
    // is ambient; each row is built inside this one so its `inject` sees
    // what the components above the list provided, as a plain child would.
    let context = runtime_world::context_frame();

    // mount_item: realize the row for `idx` detached, inside a fresh
    // ownership scope in the list's context frame, and record
    // scope-id → key.
    let mount_item: Rc<dyn Fn(usize) -> (H::Node, u64)> = {
        let backend = backend.clone();
        let registry = registry.clone();
        let render = prim.render_item.clone();
        let scopes = scopes.clone();
        let key_map = scope_id_to_key.clone();
        let key_fn = item_key.clone();
        let next_id = next_scope_id.clone();
        let live = live_by_key.clone();
        let capture = item_diff.as_ref().map(|d| d.capture.clone());
        let row_parent = row_parent.clone();
        let context = context.clone();
        Rc::new(move |idx| {
            // Element construction runs INSIDE the row's collector (and
            // untracked, like keyed row renders — only the backend's
            // window math decides row lifetime, never a stray signal
            // read during construction). `realize` then collects the
            // mount walk's creations into the row's own `Realized`.
            // Snapshot BEFORE rendering, from the same data the render
            // reads (untracked, like the render itself).
            let snapshot = capture.as_ref().and_then(|c| untrack(|| c(idx)));
            let ((node, realized), extra) = context.enter(|| row_parent.enter(|| {
                collect_owned(|| {
                    let element = untrack(|| render(idx));
                    // The engine measures and positions this one node, so a
                    // several-node row needs a real box: an anchor has no size.
                    let element = single_root(element, |nodes| crate::glue::view(nodes).into_element());
                    let realized = realize(&backend, &registry, element);
                    let mut nodes = realized.collect_nodes();
                    let node = match nodes.len() {
                        1 => nodes.pop().expect("len checked"),
                        n => panic!(
                            "virtualizer render_item({idx}) must produce a single-root element \
                             (got {n} top-level nodes)"
                        ),
                    };
                    (node, realized)
                })
            }));
            let id = {
                let mut n = next_id.borrow_mut();
                let v = *n;
                // Wrapping is fine: ids identify LIVE rows only.
                *n = n.checked_add(1).unwrap_or(0);
                v
            };
            scopes.borrow_mut().insert(
                id,
                RowScope {
                    _realized: realized,
                    _extra: extra,
                    snapshot,
                },
            );
            let key = key_fn(idx);
            key_map.borrow_mut().insert(id, key);
            live.borrow_mut().insert(key, id);
            (node, id)
        })
    };

    // release_item: forget the reverse-map entry, then drop the row
    // scope (frees every signal/effect/cleanup inside the row). The
    // measured cache is NOT touched — it's keyed by item key and
    // intentionally survives unmount (see the fn docs).
    let release_item: Rc<dyn Fn(u64)> = {
        let scopes = scopes.clone();
        let key_map = scope_id_to_key.clone();
        let live = live_by_key.clone();
        Rc::new(move |id| {
            if let Some(key) = key_map.borrow_mut().remove(&id) {
                // Only forget the key if it still points at THIS row: a
                // remount of the same key may have registered a newer id
                // before the old row's release arrives.
                let mut live = live.borrow_mut();
                if live.get(&key) == Some(&id) {
                    live.remove(&key);
                }
            }
            // Take the scope OUT of the map before dropping so row
            // cleanups can never observe a held map borrow.
            let row = scopes.borrow_mut().remove(&id);
            drop(row);
        })
    };

    // set_measured_size: backend reports a rendered size by scope id;
    // store it by item key via the reverse map.
    let set_measured_size: Rc<dyn Fn(u64, f32)> = {
        let measured = measured_sizes.clone();
        let key_map = scope_id_to_key.clone();
        Rc::new(move |scope_id, size| {
            if let Some(key) = key_map.borrow().get(&scope_id) {
                measured.borrow_mut().insert(*key, size);
            }
        })
    };

    // item_changed: is the live row for the key now at `idx` stale? Pure
    // read — the backend calls it per surviving key on data-changed.
    let item_changed: Option<Rc<dyn Fn(usize) -> bool>> = item_diff.map(|diff| {
        let scopes = scopes.clone();
        let live = live_by_key.clone();
        let key_fn = item_key.clone();
        Rc::new(move |idx: usize| -> bool {
            untrack(|| {
                let key = key_fn(idx);
                let Some(id) = live.borrow().get(&key).copied() else {
                    return false;
                };
                let scopes = scopes.borrow();
                match scopes.get(&id).and_then(|row| row.snapshot.as_deref()) {
                    Some(snap) => (diff.differs)(snap, idx),
                    // Mounted past the end of the data (no snapshot) and
                    // now back in range → its content is stale.
                    None => true,
                }
            })
        }) as Rc<dyn Fn(usize) -> bool>
    });

    let callbacks = VirtualizerCallbacks {
        item_count: item_count.clone(),
        item_key: item_key.clone(),
        item_size,
        measure_sizes,
        mount_item,
        release_item,
        set_measured_size,
        // Passed through untouched: unlike mount/release this is an
        // ordinary author callback (no `World::enter` requirement, no
        // per-row scope to bridge), so the handler has nothing to add.
        // Staying `None` when unset is load-bearing — backends skip
        // installing scroll observation entirely rather than paying a
        // no-op call per scroll frame.
        on_scroll: prim.on_scroll,
        item_changed,
    };

    // `prim.layout` carries the fixed axis; the lane and spacing props
    // override the rest, at their current values.
    let base = prim.layout;
    let (lanes, main_spacing, cross_spacing) = (prim.lanes, prim.main_spacing, prim.cross_spacing);
    let overscan = prim.overscan;
    let live_layout = matches!(overscan, Value::Dyn(_))
        || matches!(lanes, Some(Value::Dyn(_)))
        || matches!(main_spacing, Some(Value::Dyn(_)))
        || matches!(cross_spacing, Some(Value::Dyn(_)));
    let read_layout = move || {
        let mut layout = base;
        if let Some(v) = &lanes {
            layout.lanes = v.get();
        }
        if let Some(v) = &main_spacing {
            layout.main_spacing = v.get();
        }
        if let Some(v) = &cross_spacing {
            layout.cross_spacing = v.get();
        }
        (overscan.get(), layout)
    };
    let (initial_overscan, initial_layout) = untrack(&read_layout);
    let live_a11y = prim.a11y.resolve();
    #[cfg(feature = "robot")]
    let robot_label_fn = live_a11y.as_ref().map(crate::a11y_prop::LiveA11y::label_reader);
    let node = backend
        .borrow_mut()
        .create_virtualizer(callbacks, initial_overscan, initial_layout, &prim.a11y);
    super::bind_a11y(&backend, &node, live_a11y, default_role(PrimitiveKind::Virtualizer), |_| {});
    if live_layout {
        let (backend, node) = (backend.clone(), node.clone());
        super::bind_changes(read_layout, move |&(overscan, layout)| {
            backend.borrow_mut().update_virtualizer_layout(&node, overscan, layout)
        });
    }
    // Register the list, then capture the position under it for its rows.
    // The guard pops right away: nothing realizes inside this handler —
    // rows mount later, when the backend asks.
    #[cfg(feature = "robot")]
    {
        let _robot = crate::robot::register_mount(
            &backend,
            &node,
            crate::robot::ElementKind::Virtualizer,
            prim.test_id,
            prim.a11y.label.clone(),
            robot_label_fn,
            crate::robot::MountActions {
                // Through the handle, for the reason `scroll_view`'s goes
                // through its own: a native scroll write can run author
                // callbacks that re-borrow the backend.
                set_scroll: Some({
                    let handle = backend.borrow().make_virtualizer_handle(&node);
                    Rc::new(move |x, y| handle.scroll_to(x, y))
                }),
                scroll_axis: Some(if prim.layout.axis.is_horizontal() {
                    runtime_shared::ScrollAxis::Horizontal
                } else {
                    runtime_shared::ScrollAxis::Vertical
                }),
                state: Some({
                    let handle = backend.borrow().make_virtualizer_handle(&node);
                    Rc::new(move || {
                        let (x, y) = handle.scroll_offset();
                        crate::robot::ElementState { scroll: Some((x as f64, y as f64)), ..Default::default() }
                    })
                }),
                ..Default::default()
            },
        );
        row_parent.capture();
    }

    // Same three-state contract `scroll_view`'s safe_area has: only a
    // stated preference reaches the backend, so a backend's own default
    // is never overwritten by silence.
    if let Some(sides) = prim.safe_area {
        let (backend, node) = (backend.clone(), node.clone());
        super::follow_safe_area_prop(sides, move |sides| {
            backend.borrow_mut().apply_virtualizer_safe_area_inset(&node, sides)
        });
    }

    // End-of-scroll observation, on the virtualizer's OWN scroller —
    // the same capability `scroll_view` uses, because a virtualizer's
    // node IS a scroller on every backend that has one (a
    // `UICollectionView` is a `UIScrollView`; on web the node is the
    // overflow box). Guarded for post-teardown delivery for the reason
    // `scroll_view`'s copy is: the observer outlives nothing in
    // particular, so a route change can land it on a dead scope.
    if let Some(on_end) =
        crate::callback_guard::ScopeAlive::current().wrap0_opt(prim.on_end_reached)
    {
        let threshold = initial_of(&prim.end_reached_threshold);
        backend.borrow_mut().observe_scroll_end(
            &node,
            prim.layout.axis.is_horizontal(),
            threshold,
            on_end,
        );
        if let Value::Dyn(f) = prim.end_reached_threshold {
            let (backend, node) = (backend.clone(), node.clone());
            super::bind_changes(f, move |&px| backend.borrow_mut().update_scroll_end_threshold(&node, px));
        }
    }

    // Content inset: before the data effect's first fire, so the first
    // fill already counts it (an end-anchored list opens with its last
    // row clear of the inset). Reactive edges re-send both on change;
    // silence never reaches the backend.
    if prim.content_inset_start.is_some() || prim.content_inset_end.is_some() {
        let (backend, node) = (backend.clone(), node.clone());
        let (start, end) = (prim.content_inset_start, prim.content_inset_end);
        let read = |v: &Option<Value<f32>>| match v {
            None => 0.0,
            Some(Value::Const(px)) => *px,
            Some(Value::Dyn(f)) => f(),
        };
        let _inset = effect(move || {
            let inset = ContentInset::new(read(&start), read(&end));
            backend.borrow_mut().set_virtualizer_content_inset(&node, inset);
        });
    }

    // Anchor settings: before the data effect's first fire, so the first
    // fill already knows to open at the end. Only when something is set,
    // so a plain list costs the backend nothing. The observers are
    // guarded like `on_end_reached`: a queued scroll event can deliver
    // after the list's scope is gone.
    let mut live_start_threshold = None;
    if let Some(threshold) = prim.start_reached_threshold {
        prim.anchor.start_reached_threshold = initial_of(&threshold);
        if let Value::Dyn(f) = threshold {
            live_start_threshold = Some(f);
        }
    }
    if !prim.anchor.is_default() {
        let guard = crate::callback_guard::ScopeAlive::current();
        let mut anchor = prim.anchor;
        anchor.on_start_reached = guard.wrap0_opt(anchor.on_start_reached);
        anchor.on_at_end = anchor.on_at_end.map(|f| guard.wrap1(f));
        backend.borrow_mut().configure_virtualizer_anchor(&node, anchor);
        // Only a configured list watches the start edge at all.
        if let Some(f) = live_start_threshold {
            let (backend, node) = (backend.clone(), node.clone());
            super::bind_changes(f, move |&px| {
                backend.borrow_mut().update_virtualizer_start_threshold(&node, px)
            });
        }
    }

    // Data effect: touching item_count subscribes to whatever signals
    // the count closure reads; each change tells the backend to
    // re-query count/key/size and diff its mounted set. First fire at
    // mount (the effect's immediate run).
    {
        let backend = backend.clone();
        let node = node.clone();
        let count = item_count;
        let _data = effect(move || {
            let _ = count();
            backend.borrow_mut().virtualizer_data_changed(&node);
        });
    }

    if let Some(style) = prim.style {
        attach_style(&backend, &node, style);
    }

    // Teardown: drop the live rows, then release the backend's side.
    // Registered AFTER attach_style so teardown runs unstyle first, then
    // release (effects free in creation order).
    {
        let b = backend.clone();
        let n = node.clone();
        let scopes = scopes.clone();
        on_teardown(move || {
            // Kill every LIVE row FIRST, with no backend borrow held.
            //
            // A row's nodes are styled, and a styled node's own teardown
            // takes `backend.borrow_mut()` (`style_attach`'s
            // `on_node_unstyled`). The callbacks bundle OWNS this map,
            // and every backend drops that bundle inside
            // `release_virtualizer` — iOS also calls `release_item` for
            // each mounted cell on the way — so before this drain the
            // live rows died *under* the borrow taken on the next line.
            // On iOS the panic then crossed an ObjC frame, which cannot
            // unwind, so it escalated to `abort`: rebuilding any subtree
            // containing a `flat_list` (typing in a search box above the
            // list is enough) took the whole app down.
            //
            // Draining here also makes the backends' own `release_item`
            // calls no-ops — the map is empty by the time they run — so
            // no backend has to change and none can reintroduce the
            // abort by releasing its cells eagerly.
            let rows = std::mem::take(&mut *scopes.borrow_mut());
            drop(rows);

            // Now the backend drops its listeners + callback handles so
            // queued scroll/resize events can't call into freed per-item
            // scopes ("signal used after its scope was dropped").
            b.borrow_mut().release_virtualizer(&n);
        });
    }

    if let Some(fill) = prim.ref_fill {
        let handle = backend.borrow().make_virtualizer_handle(&node);
        fill(handle);
    }

    node
}

/// The robot-registry position a list's rows register at — under the
/// list's own element (see [`mount_virtualizer`]'s "Rows register under
/// the list"). Inert without the `robot` feature. Shared with
/// `virtual_grid`, whose cells realize detached the same way.
#[derive(Default)]
pub(crate) struct RowParent {
    #[cfg(feature = "robot")]
    at: std::cell::OnceCell<crate::robot::CapturedParent>,
}

impl RowParent {
    /// Capture the current registry position (call with the list's
    /// registration guard on top of the parent stack).
    #[cfg(feature = "robot")]
    pub(crate) fn capture(&self) {
        let _ = self.at.set(crate::robot::capture_parent());
    }

    /// Run `f` — a row's realize — registering at the captured position.
    pub(crate) fn enter<R>(&self, f: impl FnOnce() -> R) -> R {
        #[cfg(feature = "robot")]
        if let Some(at) = self.at.get() {
            return crate::robot::with_captured_parent(at, f);
        }
        f()
    }
}
