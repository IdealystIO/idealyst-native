//! `virtual_grid` — a two-axis scrolling `<div>` whose visible-rect
//! diff is handled by `runtime/js/virtual_grid.js`.
//!
//! Sibling of [`virtualizer`](super::virtualizer); read that module's
//! header for the closure-ownership contract (why the glue
//! `Closure` handles are *owned* here rather than `.forget()`-ed, and
//! why release is two-phase). Both apply verbatim.
//!
//! ## Where the window math lives
//!
//! In **Rust**, not in the shim.
//! `runtime_shared::primitives::virtual_grid::GridMetrics` owns the
//! prefix sums and the binary search; JS calls back through the
//! `window` closure to ask "what's visible at this offset?" and gets a
//! resolved rectangle plus the content size.
//!
//! That's the opposite split from the 1-D shim, which computes its own
//! ranges in JS — and it's deliberate. The 1-D range math is now
//! re-derived in the web shim, a UICollectionViewFlowLayout, an
//! NSCollectionViewFlowLayout and a RecyclerView LayoutManager; four
//! copies of one formula is how implementations drift (the sticky pin
//! math was the same story before `runtime_shared::sticky`). Keeping
//! the arithmetic on the Rust side means every backend's grid engine
//! windows identically by construction, and the per-scroll cost is one
//! wasm call returning a dozen numbers — cheaper than the per-cell
//! crossings the mount path already pays.
//!
//! ## Rows and frozen panes
//!
//! Rust says which rows and columns are frozen (`window` returns the
//! clipped bands with the scrolling window). The shim puts each mounted
//! row's cells in one row element, so a row is a real DOM container (what
//! table semantics and locators need), and holds frozen panes with CSS
//! sticky: frozen rows sit in a sticky band at the top or bottom edge,
//! and a frozen column's cell sticks within its row. The BROWSER holds
//! them at the edge during scrolling, on the compositor, with no frame of
//! lag; moving frozen cells from the scroll listener instead would trail
//! the scroll by a frame on every browser with async scrolling. The
//! placement follows `GridMetrics::display_origin`'s rule, which is CSS
//! sticky's.
//!
//! ## Sideways scrolling only while the content is wider
//!
//! The shim holds the container at `overflow-x: hidden` while the content
//! fits the scrollport and `auto` otherwise (`_fitSideways`). A grid whose
//! columns share a measured scrollport width trails every resize by one
//! observer delivery; with `auto` throughout, the layout in between
//! carries a horizontal bar, which shows on each step of an animated
//! resize.

use std::cell::RefCell;
use web_glue::JsValue;
use std::rc::Rc;

use crate::WebBackend;
use runtime_shared::primitives::virtual_grid::{FrozenPanes, GridCallbacks, GridMetrics, Scrollport};
use web_glue::JsCast;
use web_glue::dom::Node;

/// The size/count closures needed to rebuild metrics on a data change.
/// Held separately from the `GridCallbacks` bundle (whose mount/release
/// halves move into JS closures) so `data_changed` can re-query without
/// keeping the whole bundle alive twice.
struct Sizing {
    col_count: Rc<dyn Fn() -> usize>,
    row_count: Rc<dyn Fn() -> usize>,
    col_width: Rc<dyn Fn(usize) -> f32>,
    row_height: Rc<dyn Fn(usize) -> f32>,
}

impl Sizing {
    fn build_metrics(&self) -> GridMetrics {
        GridMetrics::build(
            (self.col_count)(),
            (self.row_count)(),
            &*self.col_width,
            &*self.row_height,
        )
    }
}

pub(crate) struct VirtualGridInstance {
    pub(crate) js: JsValue,
    /// Shared with the `window` closure JS calls per scroll, so
    /// `data_changed` can swap in fresh metrics and have the next
    /// window query see them.
    metrics: Rc<RefCell<GridMetrics>>,
    /// Shared with the `window` and `scrollTarget` closures.
    frozen: Rc<std::cell::Cell<FrozenPanes>>,
    sizing: Rc<Sizing>,
    _closures: Vec<Box<dyn std::any::Any>>,
}

/// Property under which `create` parks the JS instance on its own
/// container, so `VirtualGridHandle` can reach it without borrowing
/// the backend. Same rationale as the virtualizer's.
const JS_INSTANCE_PROP: &str = "_idealystVirtualGridInstance";

pub(crate) fn create(
    b: &mut WebBackend,
    callbacks: GridCallbacks<Node>,
    overscan: impl Into<runtime_shared::primitives::virtual_grid::GridOverscan>,
) -> Node {
    let overscan: runtime_shared::primitives::virtual_grid::GridOverscan = overscan.into();
    b.ensure_virtual_grid_shim();

    let container = b
        .doc
        .create_element("div")
        .expect("create_element div failed");
    let grid_id = b.next_virtual_grid_id;
    b.next_virtual_grid_id += 1;
    let _ = container.set_attribute("data-virtual-grid-id", &grid_id.to_string());
    crate::scroll_keep::mark(&container);
    let container_node: Node = container.clone().unchecked_into();

    let sizing = Rc::new(Sizing {
        col_count: callbacks.col_count.clone(),
        row_count: callbacks.row_count.clone(),
        col_width: callbacks.col_width.clone(),
        row_height: callbacks.row_height.clone(),
    });
    let metrics = Rc::new(RefCell::new(sizing.build_metrics()));
    let frozen = Rc::new(std::cell::Cell::new(FrozenPanes::NONE));

    // `window(scrollX, scrollY, vpW, vpH)` → the scrolling rectangle,
    // the frozen bands and the content size. This is the one call JS
    // makes per scroll event.
    let window_cb = {
        let metrics = metrics.clone();
        let frozen = frozen.clone();
        crate::glue_dom::fn4r(
            move |sx: JsValue, sy: JsValue, vw: JsValue, vh: JsValue| {
                let f = |v: JsValue| v.as_f64().unwrap_or(0.0) as f32;
                let m = metrics.borrow();
                let p = m.pane_window((f(sx), f(sy)), (f(vw), f(vh)), overscan, frozen.get());
                let w = p.scrolling;
                let (cw, ch) = m.content_size();
                let obj = web_glue::js::Object::new();
                let set = |k: &str, v: f64| {
                    let _ = web_glue::js::Reflect::set(&obj, &JsValue::from_str(k), &JsValue::from_f64(v));
                };
                // An empty window arrives as `colStart > colEnd`
                // (`GridWindow::EMPTY` is `1..=0`), which the shim's
                // `for` loops correctly treat as "mount nothing" —
                // where `0..=0` would mount a phantom cell.
                set("colStart", w.col_start as f64);
                set("colEnd", w.col_end as f64);
                set("rowStart", w.row_start as f64);
                set("rowEnd", w.row_end as f64);
                set("top", p.rows_frozen.0 as f64);
                set("bottom", p.rows_frozen.1 as f64);
                set("left", p.cols_frozen.0 as f64);
                set("right", p.cols_frozen.1 as f64);
                set("colCount", p.counts.0 as f64);
                set("rowCount", p.counts.1 as f64);
                set("contentW", cw as f64);
                set("contentH", ch as f64);
                obj.into()
            },
        )
    };

    let cell_key_cb = {
        let f = callbacks.cell_key.clone();
        crate::glue_dom::fn2r(
            move |c: JsValue, r: JsValue| {
                let c = c.as_f64().unwrap_or(0.0) as usize;
                let r = r.as_f64().unwrap_or(0.0) as usize;
                JsValue::from_f64(f(c, r) as f64)
            },
        )
    };

    // `mountCell(col, row)` → `[node, scopeId, x, y, w, h]`. Geometry
    // rides along with the node so the shim never has to ask for it
    // separately — one crossing per mounted cell, not two.
    let mount_cell_cb = {
        let f = callbacks.mount_cell.clone();
        let metrics = metrics.clone();
        crate::glue_dom::fn2r(
            move |c: JsValue, r: JsValue| {
                let col = c.as_f64().unwrap_or(0.0) as usize;
                let row = r.as_f64().unwrap_or(0.0) as usize;
                let (node, scope_id) = f(col, row);
                let (x, y, w, h) = {
                    let m = metrics.borrow();
                    let (x, y) = m.cell_origin(col, row);
                    let (w, h) = m.cell_size(col, row);
                    (x, y, w, h)
                };
                let arr = web_glue::js::Array::new_with_length(6);
                arr.set(0, node.into());
                arr.set(1, JsValue::from_f64(scope_id as f64));
                arr.set(2, JsValue::from_f64(x as f64));
                arr.set(3, JsValue::from_f64(y as f64));
                arr.set(4, JsValue::from_f64(w as f64));
                arr.set(5, JsValue::from_f64(h as f64));
                arr.into()
            },
        )
    };

    // `cellRect(col, row)` → `[x, y, w, h]`: a surviving cell's geometry
    // after a data change, when a width or height may have moved it.
    let cell_rect_cb = {
        let metrics = metrics.clone();
        crate::glue_dom::fn2r(
            move |c: JsValue, r: JsValue| {
                let col = c.as_f64().unwrap_or(0.0) as usize;
                let row = r.as_f64().unwrap_or(0.0) as usize;
                let m = metrics.borrow();
                let ((x, y), (w, h)) = (m.cell_origin(col, row), m.cell_size(col, row));
                let arr = web_glue::js::Array::new_with_length(4);
                for (i, v) in [x, y, w, h].into_iter().enumerate() {
                    arr.set(i as u32, JsValue::from_f64(v as f64));
                }
                arr.into()
            },
        )
    };

    // `scrollTarget(col, row)` → `[x, y]`: where `scroll_to_cell` scrolls,
    // from the LIVE metrics (a column width may have changed since mount)
    // and the frozen panes — the cell lands just past the frozen header
    // and columns, not beneath them.
    let scroll_target_cb = {
        let metrics = metrics.clone();
        let frozen = frozen.clone();
        let el: web_glue::dom::HtmlElement = container.clone().unchecked_into();
        crate::glue_dom::fn2r(
            move |c: JsValue, r: JsValue| {
                let col = c.as_f64().unwrap_or(0.0) as usize;
                let row = r.as_f64().unwrap_or(0.0) as usize;
                let current = (el.scroll_left() as f32, el.scroll_top() as f32);
                let viewport = (el.client_width() as f32, el.client_height() as f32);
                let (x, y) = metrics.borrow().scroll_target(col, row, current, viewport, frozen.get());
                let arr = web_glue::js::Array::new_with_length(2);
                arr.set(0, JsValue::from_f64(x as f64));
                arr.set(1, JsValue::from_f64(y as f64));
                arr.into()
            },
        )
    };

    let release_cell_cb = {
        let f = callbacks.release_cell.clone();
        crate::glue_dom::fn1(move |scope_id: JsValue| {
            f(scope_id.as_f64().unwrap_or(0.0) as u64);
        })
    };

    // Built only when the author asked for one — the shim guards on
    // `cb.onScroll` before calling, so a grid without `.on_scroll(..)`
    // never crosses the wasm boundary on scroll.
    let on_scroll_cb = callbacks.on_scroll.clone().map(|f| {
        crate::glue_dom::fn2(move |x: JsValue, y: JsValue| {
            f(
                x.as_f64().unwrap_or(0.0) as f32,
                y.as_f64().unwrap_or(0.0) as f32,
            );
        })
    });

    let cb_obj = web_glue::js::Object::new();
    let set_fn = |name: &str, v: &JsValue| {
        let _ = web_glue::js::Reflect::set(&cb_obj, &JsValue::from_str(name), v);
    };
    set_fn("window", window_cb.as_js());
    set_fn("cellKey", cell_key_cb.as_js());
    set_fn("mountCell", mount_cell_cb.as_js());
    set_fn("cellRect", cell_rect_cb.as_js());
    set_fn("scrollTarget", scroll_target_cb.as_js());
    set_fn("releaseCell", release_cell_cb.as_js());
    if let Some(cb) = on_scroll_cb.as_ref() {
        set_fn("onScroll", cb.as_js());
    }

    let win = web_glue::dom::window().expect("no window");
    let ctor_raw = web_glue::js::Reflect::get(&win, &JsValue::from_str("__idealystVirtualGrid"))
        .expect("Reflect::get(window, __idealystVirtualGrid)");
    if !ctor_raw.is_function() {
        web_glue::dom::console::error_1(&JsValue::from_str(
            "[virtual_grid] window.__idealystVirtualGrid is not a function — shim never installed",
        ));
        panic!("virtual_grid shim missing");
    }
    let ctor: web_glue::js::Function = ctor_raw.unchecked_into();
    let args = web_glue::js::Array::new_with_length(2);
    args.set(0, container.clone().into());
    args.set(1, cb_obj.into());
    let instance = web_glue::js::Reflect::construct(&ctor, &args).expect("construct VirtualGrid");

    let mut closures: Vec<Box<dyn std::any::Any>> = vec![
        Box::new(window_cb),
        Box::new(cell_key_cb),
        Box::new(mount_cell_cb),
        Box::new(cell_rect_cb),
        Box::new(scroll_target_cb),
        Box::new(release_cell_cb),
    ];
    if let Some(cb) = on_scroll_cb {
        closures.push(Box::new(cb));
    }

    let _ = web_glue::js::Reflect::set(&container, &JsValue::from_str(JS_INSTANCE_PROP), &instance);

    b.virtual_grid_instances.insert(
        grid_id,
        VirtualGridInstance {
            js: instance,
            metrics,
            frozen,
            sizing,
            _closures: closures,
        },
    );

    container_node
}

/// Counts or sizes changed: rebuild the prefix sums, THEN tell JS to
/// re-diff. Order matters — the shim's `refresh` immediately queries
/// `window`, which reads these metrics, so rebuilding after the call
/// would diff one frame against stale geometry.
pub(crate) fn data_changed(b: &mut WebBackend, node: &Node) {
    let Some(id) = grid_id_of(node) else { return };
    let Some(instance) = b.virtual_grid_instances.get(&id) else { return };
    *instance.metrics.borrow_mut() = instance.sizing.build_metrics();
    call0(&instance.js, "dataChanged");
}

/// Set the frozen panes, then have the shim re-diff: frozen rows move into
/// their sticky bands, frozen columns' cells stick in their rows, and the
/// bands join the window.
pub(crate) fn set_frozen(b: &mut WebBackend, node: &Node, frozen: FrozenPanes) {
    let Some(id) = grid_id_of(node) else { return };
    let Some(instance) = b.virtual_grid_instances.get(&id) else { return };
    instance.frozen.set(frozen);
    call0(&instance.js, "dataChanged");
}

/// Table semantics: the shim gives each mounted row `role=row` and its
/// cells `role=cell` / `columnheader` (the frozen top rows), with their
/// indices, and the grid the row and column counts. The grid itself gets
/// `role=table` from its accessibility props.
pub(crate) fn set_table(b: &mut WebBackend, node: &Node) {
    let Some(id) = grid_id_of(node) else { return };
    let Some(instance) = b.virtual_grid_instances.get(&id) else { return };
    let _ = web_glue::js::Reflect::get(&instance.js, &JsValue::from_str("setTable"))
        .ok()
        .and_then(|f| f.dyn_into::<web_glue::js::Function>().ok())
        .map(|f| f.call1(&instance.js, &JsValue::from_bool(true)));
}

/// Reuse cells (`GridRecycling`): hand the shim the reuse class and the
/// rebind, which it calls as cells leave and enter the window.
pub(crate) fn set_recycling(
    b: &mut WebBackend,
    node: &Node,
    recycling: runtime_shared::primitives::virtual_grid::GridRecycling,
) {
    let Some(id) = grid_id_of(node) else { return };
    let Some(instance) = b.virtual_grid_instances.get_mut(&id) else { return };
    let class_cb = {
        let f = recycling.reuse_class.clone();
        crate::glue_dom::fn2r(move |c: JsValue, r: JsValue| {
            let c = c.as_f64().unwrap_or(0.0) as usize;
            let r = r.as_f64().unwrap_or(0.0) as usize;
            // The class crosses as its decimal string, not a number: a JS
            // number is an f64, which cannot tell classes apart above 2^53,
            // and the pool is keyed by the class. Classes there are not
            // rare: idea-ui's `Table` gives each header cell `u64::MAX - c`,
            // and as one f64 they put every header cell in one pool and
            // reused it for whichever column came next.
            JsValue::from_str(&f(c, r).to_string())
        })
    };
    let rebind_cb = {
        let f = recycling.rebind_cell.clone();
        crate::glue_dom::fn3(move |s: JsValue, c: JsValue, r: JsValue| {
            f(
                s.as_f64().unwrap_or(0.0) as u64,
                c.as_f64().unwrap_or(0.0) as usize,
                r.as_f64().unwrap_or(0.0) as usize,
            );
        })
    };
    let _ = web_glue::js::Reflect::get(&instance.js, &JsValue::from_str("setRecycling"))
        .ok()
        .and_then(|f| f.dyn_into::<web_glue::js::Function>().ok())
        .map(|f| f.call2(&instance.js, class_cb.as_js(), rebind_cb.as_js()));
    instance._closures.push(Box::new(class_cb));
    instance._closures.push(Box::new(rebind_cb));
}

/// Two-phase teardown, identical in shape to the virtualizer's: flip
/// the JS guard synchronously so queued scroll events stop calling
/// into Rust, then microtask-defer the heavy release (which unmounts
/// cells, and those per-cell scope drops can re-enter
/// `backend.borrow_mut()` through `on_node_unstyled`).
pub(crate) fn release(b: &mut WebBackend, node: &Node) {
    let Some(id) = grid_id_of(node) else { return };
    let Some(instance) = b.virtual_grid_instances.remove(&id) else { return };

    // Drop the handle's back-reference so a `VirtualGridHandle`
    // outliving its grid can't keep the instance (and its `_closures`)
    // reachable through the container forever.
    if let Ok(el) = node.clone().dyn_into::<web_glue::dom::Element>() {
        let _ = web_glue::js::Reflect::delete_property(&el, &JsValue::from_str(JS_INSTANCE_PROP));
    }

    let _ = web_glue::js::Reflect::set(
        &instance.js,
        &JsValue::from_str("_released"),
        &JsValue::from_bool(true),
    );

    runtime_shared::schedule_microtask(move || {
        call0(&instance.js, "release");
        drop(instance);
    });
}

fn call0(js: &JsValue, method: &str) {
    let _ = web_glue::js::Reflect::get(js, &JsValue::from_str(method))
        .ok()
        .and_then(|f| f.dyn_into::<web_glue::js::Function>().ok())
        .map(|f| f.call0(js));
}

fn grid_id_of(node: &Node) -> Option<u32> {
    node.clone()
        .dyn_into::<web_glue::dom::Element>()
        .ok()
        .and_then(|el| el.get_attribute("data-virtual-grid-id"))
        .and_then(|s| s.parse::<u32>().ok())
}

// =========================================================================
// Imperative handle
// =========================================================================

pub(crate) struct WebVirtualGridOps;

impl runtime_shared::primitives::virtual_grid::VirtualGridOps for WebVirtualGridOps {
    /// Delegates to the shim's `scrollToCell`, which resolves the
    /// offset through the `scrollTarget` callback — i.e. from the LIVE
    /// metrics, since the author may have changed column widths since
    /// mount, and past any frozen header or columns.
    ///
    /// Routing through the instance rather than reading the metrics
    /// here keeps the handle backend-free: a handle can outlive the
    /// mount, and reaching into `WebBackend` from one risks a
    /// re-entrant `borrow_mut` if it's called from inside an event
    /// callback.
    fn scroll_to_cell(&self, node: &dyn std::any::Any, col: usize, row: usize) {
        let Some(el) = node.downcast_ref::<web_glue::dom::HtmlElement>() else {
            return;
        };
        let Ok(instance) = web_glue::js::Reflect::get(el, &JsValue::from_str(JS_INSTANCE_PROP)) else {
            return;
        };
        if instance.is_undefined() || instance.is_null() {
            return;
        }
        let _ = web_glue::js::Reflect::get(&instance, &JsValue::from_str("scrollToCell"))
            .ok()
            .and_then(|f| f.dyn_into::<web_glue::js::Function>().ok())
            .map(|f| {
                f.call2(
                    &instance,
                    &JsValue::from_f64(col as f64),
                    &JsValue::from_f64(row as f64),
                )
            });
    }

    /// Delegates to the shim's `setKeptRow`, which holds the row in its
    /// own window diff — the shim builds the mounted row list itself.
    fn keep_row_mounted(&self, node: &dyn std::any::Any, row: Option<usize>) {
        let Some(el) = node.downcast_ref::<web_glue::dom::HtmlElement>() else {
            return;
        };
        let Ok(instance) = web_glue::js::Reflect::get(el, &JsValue::from_str(JS_INSTANCE_PROP)) else {
            return;
        };
        if instance.is_undefined() || instance.is_null() {
            return;
        }
        let row = row.map_or(-1.0, |r| r as f64);
        let _ = web_glue::js::Reflect::get(&instance, &JsValue::from_str("setKeptRow"))
            .ok()
            .and_then(|f| f.dyn_into::<web_glue::js::Function>().ok())
            .map(|f| f.call1(&instance, &JsValue::from_f64(row)));
    }

    /// Delegates to the shim's `setKeptCol`, the column twin of
    /// `setKeptRow`.
    fn keep_col_mounted(&self, node: &dyn std::any::Any, col: Option<usize>) {
        let Some(el) = node.downcast_ref::<web_glue::dom::HtmlElement>() else {
            return;
        };
        let Ok(instance) = web_glue::js::Reflect::get(el, &JsValue::from_str(JS_INSTANCE_PROP)) else {
            return;
        };
        if instance.is_undefined() || instance.is_null() {
            return;
        }
        let col = col.map_or(-1.0, |c| c as f64);
        let _ = web_glue::js::Reflect::get(&instance, &JsValue::from_str("setKeptCol"))
            .ok()
            .and_then(|f| f.dyn_into::<web_glue::js::Function>().ok())
            .map(|f| f.call1(&instance, &JsValue::from_f64(col)));
    }

    fn scroll_offset(&self, node: &dyn std::any::Any) -> (f32, f32) {
        match node.downcast_ref::<web_glue::dom::HtmlElement>() {
            Some(el) => (el.scroll_left() as f32, el.scroll_top() as f32),
            None => (0.0, 0.0),
        }
    }

    fn scroll_to(&self, node: &dyn std::any::Any, x: f32, y: f32) {
        if let Some(el) = node.downcast_ref::<web_glue::dom::HtmlElement>() {
            el.set_scroll_left(x as i32);
            el.set_scroll_top(y as i32);
        }
    }

    fn scrollport(&self, node: &dyn std::any::Any) -> Option<Scrollport> {
        scrollport_of(node.downcast_ref::<web_glue::dom::HtmlElement>()?)
    }

    /// A `ResizeObserver` on the grid's own box. Its default `content-box`
    /// observation fires when the box resizes AND when a classic scrollbar
    /// appears or goes (the bar is carved out of the content box, so the
    /// observed size changes with the frame unchanged) — the two events
    /// that move the scrollport. It also fires once on `observe`, which
    /// `VirtualGridHandle::on_scrollport` filters as a repeat.
    fn subscribe_scrollport(
        &self,
        node: &dyn std::any::Any,
        callback: Box<dyn Fn(Scrollport)>,
    ) -> runtime_shared::LayoutSubscription {
        let Some(el) = node.downcast_ref::<web_glue::dom::HtmlElement>().cloned() else {
            return runtime_shared::LayoutSubscription::noop();
        };
        let target = el.clone();
        let cb = web_glue::Closure::new(move |_entries: JsValue| {
            if let Some(port) = scrollport_of(&target) {
                callback(port);
                // An observer delivery is an author-code entry point; commit
                // what the callback staged (FRAMEWORK-NOTES #103), as
                // `subscribe_layout` does.
                crate::dispatch_hook::fire_dispatch_hook();
            }
        });
        let Ok(observer) = web_glue::dom::ResizeObserver::new(cb.as_js().unchecked_ref()) else {
            return runtime_shared::LayoutSubscription::noop();
        };
        observer.observe(&el);
        runtime_shared::LayoutSubscription::new(move || {
            observer.disconnect();
            drop(cb);
        })
    }
}

/// The grid's scrollport, read from the box the browser laid out.
///
/// `clientWidth` / `clientHeight` are the box minus borders and minus any
/// classic scrollbar — what the cells show through. A bar's thickness is
/// what's left of `offsetWidth` once the client box and the borders are
/// taken out (`0` for an overlay scrollbar, which takes no room). `None`
/// while the grid is out of the document, where every size reads `0`.
fn scrollport_of(el: &web_glue::dom::HtmlElement) -> Option<Scrollport> {
    if !el.is_connected() {
        return None;
    }
    let border = |side: &str| -> f32 {
        web_glue::dom::window()
            .and_then(|w| w.get_computed_style(el).ok().flatten())
            .and_then(|cs| cs.get_property_value(&format!("border-{side}-width")).ok())
            .and_then(|v| v.trim_end_matches("px").parse::<f32>().ok())
            .unwrap_or(0.0)
    };
    let (cw, ch) = (el.client_width() as f32, el.client_height() as f32);
    let bar = |outer: i32, client: f32, a: &str, b: &str| {
        // `offsetWidth` is rounded to whole px while computed borders may
        // be fractional; round the difference so a 0.5px border doesn't
        // read as a half-pixel scrollbar.
        (outer as f32 - client - border(a) - border(b)).round().max(0.0)
    };
    Some(Scrollport {
        width: cw,
        height: ch,
        scrollbar_width: bar(el.offset_width(), cw, "left", "right"),
        scrollbar_height: bar(el.offset_height(), ch, "top", "bottom"),
    })
}

pub(crate) static WEB_VIRTUAL_GRID_OPS: WebVirtualGridOps = WebVirtualGridOps;

pub(crate) fn make_handle(
    node: &Node,
) -> runtime_shared::primitives::virtual_grid::VirtualGridHandle {
    let el: web_glue::dom::HtmlElement = node
        .clone()
        .dyn_into()
        .expect("virtual_grid node is not an HtmlElement");
    runtime_shared::primitives::virtual_grid::VirtualGridHandle::new(
        Rc::new(el),
        &WEB_VIRTUAL_GRID_OPS,
    )
}

#[cfg(all(test, target_arch = "wasm32"))]
mod tests {
    use std::rc::Rc;

    use runtime_shared::primitives::virtual_grid::GridCallbacks;
    use wasm_bindgen_test::*;
    use web_glue::JsCast;
    use web_glue::JsValue;

    use crate::tests::{install_mount, sleep_ms};
    use crate::WebBackend;

    /// REGRESSION (#331): the shim's scroll handler re-windowed (mounting,
    /// placing and parking cells) and THEN read `scrollLeft` / `scrollTop`
    /// for `onScroll`, so the browser laid the page out a second time
    /// inside every scroll event. The handler reads the offsets and the
    /// viewport once, before any write, and hands the same numbers to both.
    ///
    /// The container's layout getters and the shim's `mountCell` are
    /// wrapped to log each read and each cell write, in order.
    #[wasm_bindgen_test]
    async fn regression_web_virtual_grid_scroll_reads_layout_before_writing() {
        install_mount();
        let mut backend = WebBackend::new("#app");
        let doc = web_glue::dom::window().unwrap().document().unwrap();
        let mount_doc = doc.clone();
        let callbacks = GridCallbacks::<web_glue::dom::Node> {
            col_count: Rc::new(|| 3usize),
            row_count: Rc::new(|| 200usize),
            col_width: Rc::new(|_| 50.0_f32),
            row_height: Rc::new(|_| 40.0_f32),
            cell_key: Rc::new(|c, r| (r * 3 + c) as u64),
            mount_cell: Rc::new(move |c, r| {
                let el = mount_doc.create_element("div").unwrap();
                (el.unchecked_into(), (r * 3 + c) as u64)
            }),
            release_cell: Rc::new(|_| {}),
            on_scroll: Some(Rc::new(|_, _| {})),
        };
        let grid = super::create(&mut backend, callbacks, 0.01);
        let grid_el: web_glue::dom::HtmlElement = grid.clone().unchecked_into();
        let _ = grid_el.set_attribute("style", "height: 200px; width: 150px; overflow: auto;");
        doc.body().unwrap().append_child(&grid_el).unwrap();
        sleep_ms(20).await;

        let instrument = web_glue::js::Function::new_with_args(
            "el, prop",
            r#"
            const inst = el[prop];
            const log = [];
            for (const p of ['scrollLeft', 'scrollTop', 'clientWidth', 'clientHeight', 'offsetWidth', 'offsetHeight']) {
                let proto = Object.getPrototypeOf(el), d;
                while (proto && !(d = Object.getOwnPropertyDescriptor(proto, p))) proto = Object.getPrototypeOf(proto);
                Object.defineProperty(el, p, {
                    configurable: true,
                    get() { log.push('read ' + p); return d.get.call(el); },
                    set(v) { if (d.set) d.set.call(el, v); },
                });
            }
            const mount = inst.cb.mountCell;
            inst.cb.mountCell = (c, r) => { log.push('write'); return mount(c, r); };
            const onScroll = inst.cb.onScroll;
            inst.cb.onScroll = (x, y) => { log.push('onScroll ' + x + ' ' + y); onScroll(x, y); };
            return log;
            "#,
        );
        let log = instrument
            .call2(&JsValue::NULL, &grid_el.clone().into(), &JsValue::from_str(super::JS_INSTANCE_PROP))
            .unwrap();
        grid_el.set_scroll_top(2000);
        let _ = web_glue::js::Reflect::set(&log, &JsValue::from_str("length"), &JsValue::from_f64(0.0));
        grid_el.dispatch_event(&web_glue::dom::Event::new("scroll").unwrap()).unwrap();
        let log: Vec<String> = web_glue::js::Array::from(&log).iter().filter_map(|v| v.as_string()).collect();

        let first_write = log.iter().position(|l| l == "write").expect("scrolling 2000px mounts cells");
        let late: Vec<&String> = log[first_write..].iter().filter(|l| l.starts_with("read")).collect();
        assert!(late.is_empty(), "layout read after the grid wrote cells: {log:?}");
        assert!(log.iter().any(|l| l == "onScroll 0 2000"), "onScroll takes the offsets read first: {log:?}");
        grid_el.remove();
    }
}
