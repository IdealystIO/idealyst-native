//! The `virtualizer` primitive — a scrolling `<div>` whose visible-range
//! diff is handled by `runtime/js/virtualizer.js`.
//!
//! The shim defines `window.__idealystVirtualizer` (a JS class).
//! `create` constructs an instance with a callbacks bundle. Each
//! Rust callback is wrapped in a glue `Closure`; the
//! `Closure` handles are *owned* by the backend (not forgotten)
//! so `release` can destroy them when the surrounding scope drops.
//!
//! ## Why owning the closures matters
//!
//! If a user-supplied callback (e.g. the data-source closure inside
//! `item_count`) captures a `Signal<T>`, dropping the surrounding
//! scope frees the signal's arena slot. A queued JS `scroll` /
//! `ResizeObserver` event firing after that point would invoke the
//! closure, which would `Signal::get()` an empty slot and panic
//! "signal used after its scope was dropped". The release path
//! below first asks the JS instance to disconnect every listener
//! (`instance.release()`), THEN drops the closures so any callback
//! the browser has already queued but not yet dispatched fails
//! cleanly (the glue reports a callback "called after its Rust owner
//! dropped it" — a less confusing failure than a freed Signal).

use crate::WebBackend;
use web_glue::JsValue;
use runtime_shared::{Lanes, VirtualizerCallbacks, VirtualLayout};
use web_glue::JsCast;
use web_glue::dom::Node;

/// Per-instance state held in `WebBackend::virtualizer_instances`.
/// The `JsValue` is the JS-side `Virtualizer` instance (which the
/// framework calls back into via `dataChanged()` / `release()`).
/// The `_closures` Vec is the type-erased holder for the six
/// glue `Closure`s passed to the JS shim — they must live
/// at least as long as the JS instance, and dropping them is what
/// revokes them.
pub(crate) struct VirtualizerInstance {
    pub(crate) js: JsValue,
    // Type-erased Vec<Box<dyn Any>> so we can hold heterogeneously-
    // typed `Closure`s in one collection. We never
    // need to call into them from Rust — they're invoked exclusively
    // through the JS instance's bound function references.
    _closures: Vec<Box<dyn std::any::Any>>,
}

pub(crate) fn create(
    b: &mut WebBackend,
    callbacks: VirtualizerCallbacks<Node>,
    overscan: f32,
    layout: VirtualLayout,
) -> Node {
    // 1) Make sure the JS-side recycler shim is in the page.
    b.ensure_virtualizer_shim();

    // 2) Create the outer scrolling container.
    let container = b
        .doc
        .create_element("div")
        .expect("create_element div failed");
    // Stamp a stable virtualizer id as an attribute on the container.
    // Don't rely on `node_id(&container_node)` here because that map
    // gets cleared by `on_node_unstyled` when the FlatList's style
    // effect drops — and the style effect can drop BEFORE our
    // cleanup effect inside the same `Scope::drop` batch (effect
    // drop order = insertion order = style first, cleanup second).
    // If `release_virtualizer` looked up via `node_ids` it would
    // find nothing and silently return, never running the JS-side
    // teardown that flips `_released` and detaches scroll listeners.
    let virt_id = b.next_virtualizer_id;
    b.next_virtualizer_id += 1;
    let _ = container.set_attribute("data-virtualizer-id", &virt_id.to_string());
    crate::scroll_keep::mark(&container);
    // The scroll axis, for the handle's `is_at_end`, which reads plain
    // element properties so it keeps working after `release`.
    let _ = container.set_attribute(
        "data-virtualizer-axis",
        if layout.axis.is_horizontal() { "x" } else { "y" },
    );
    let container_node: Node = container.clone().unchecked_into();
    let id = virt_id;

    // 3) Build the JS callbacks object. Each Rust callback is wrapped
    //    in a glue Closure so JS can invoke it; step 5 hands them to the
    //    JS instance and keeps Rust ownership (never `.forget()`).
    //
    //    NOTE: the `glue_dom::fn*` helpers take `FnMut` even when the
    //    underlying Rust closure is `Fn` — that's fine, we just invoke
    //    through the immutable signature.

    let item_count_cb = {
        let f = callbacks.item_count.clone();
        crate::glue_dom::fn0r(move || JsValue::from_f64(f() as f64))
    };
    let item_count_js = item_count_cb.as_js().clone();

    let item_key_cb = {
        let f = callbacks.item_key.clone();
        crate::glue_dom::fn1r(move |idx: JsValue| {
            let i = idx.as_f64().unwrap_or(0.0) as usize;
            // Item key is a u64; JS numbers handle up to 2^53.
            JsValue::from_f64(f(i) as f64)
        })
    };
    let item_key_js = item_key_cb.as_js().clone();

    let item_size_cb = {
        let f = callbacks.item_size.clone();
        crate::glue_dom::fn1r(move |idx: JsValue| {
            let i = idx.as_f64().unwrap_or(0.0) as usize;
            JsValue::from_f64(f(i) as f64)
        })
    };
    let item_size_js = item_size_cb.as_js().clone();

    let mount_item_cb = {
        let f = callbacks.mount_item.clone();
        crate::glue_dom::fn1r(move |idx: JsValue| {
            let i = idx.as_f64().unwrap_or(0.0) as usize;
            let (node, scope_id) = f(i);
            // Return a 2-element array: [node, scopeId].
            let arr = web_glue::js::Array::new_with_length(2);
            arr.set(0, node.into());
            arr.set(1, JsValue::from_f64(scope_id as f64));
            arr.into()
        })
    };
    let mount_item_js = mount_item_cb.as_js().clone();

    let release_item_cb = {
        let f = callbacks.release_item.clone();
        crate::glue_dom::fn1(move |scope_id: JsValue| {
            let id = scope_id.as_f64().unwrap_or(0.0) as u64;
            f(id);
        })
    };
    let release_item_js = release_item_cb.as_js().clone();

    let set_measured_size_cb = {
        let f = callbacks.set_measured_size.clone();
        crate::glue_dom::fn2(
            move |scope_id: JsValue, size: JsValue| {
                let id = scope_id.as_f64().unwrap_or(0.0) as u64;
                let sz = size.as_f64().unwrap_or(0.0) as f32;
                f(id, sz);
            },
        )
    };
    let set_measured_size_js = set_measured_size_cb.as_js().clone();

    // Author scroll observer. Built ONLY when the author asked for one
    // — the JS `_scrollHandler` checks `cb.onScroll` before calling, so
    // a virtualizer without `.on_scroll(..)` never crosses the wasm
    // boundary on scroll. That's the property this class exists to
    // preserve (see the module header), so an unconditional no-op
    // closure here would quietly undo it.
    // Item-change probe (FRAMEWORK-NOTES #50): `refresh()` asks it for
    // every surviving key and remounts the stale ones. Built only when
    // the author's data has change detection (`flat_list`); absent, the
    // JS keeps every survivor exactly as before.
    let item_changed_cb = callbacks.item_changed.clone().map(|f| {
        crate::glue_dom::fn1r(move |idx: JsValue| {
            let i = idx.as_f64().unwrap_or(0.0) as usize;
            JsValue::from_bool(f(i))
        })
    });

    let on_scroll_cb = callbacks.on_scroll.clone().map(|f| {
        crate::glue_dom::fn2(move |x: JsValue, y: JsValue| {
            f(
                x.as_f64().unwrap_or(0.0) as f32,
                y.as_f64().unwrap_or(0.0) as f32,
            );
        })
    });

    // Build the callbacks object.
    let cb_obj = web_glue::js::Object::new();
    let _ = web_glue::js::Reflect::set(&cb_obj, &JsValue::from_str("itemCount"), &item_count_js);
    let _ = web_glue::js::Reflect::set(&cb_obj, &JsValue::from_str("itemKey"), &item_key_js);
    let _ = web_glue::js::Reflect::set(&cb_obj, &JsValue::from_str("itemSize"), &item_size_js);
    let _ = web_glue::js::Reflect::set(&cb_obj, &JsValue::from_str("mountItem"), &mount_item_js);
    let _ = web_glue::js::Reflect::set(&cb_obj, &JsValue::from_str("releaseItem"), &release_item_js);
    let _ = web_glue::js::Reflect::set(
        &cb_obj,
        &JsValue::from_str("setMeasuredSize"),
        &set_measured_size_js,
    );
    let _ = web_glue::js::Reflect::set(
        &cb_obj,
        &JsValue::from_str("measureSizes"),
        &JsValue::from_bool(callbacks.measure_sizes),
    );
    if let Some(cb) = item_changed_cb.as_ref() {
        let _ = web_glue::js::Reflect::set(&cb_obj, &JsValue::from_str("itemChanged"), cb.as_js());
    }
    if let Some(cb) = on_scroll_cb.as_ref() {
        let _ = web_glue::js::Reflect::set(&cb_obj, &JsValue::from_str("onScroll"), cb.as_js());
    }
    let _ = web_glue::js::Reflect::set(
        &cb_obj,
        &JsValue::from_str("overscan"),
        &JsValue::from_f64(overscan as f64),
    );
    let _ = web_glue::js::Reflect::set(
        &cb_obj,
        &JsValue::from_str("horizontal"),
        &JsValue::from_bool(layout.axis.is_horizontal()),
    );
    // Lane layout. `lanesFixed` is the column count for a fixed grid
    // (1 = list); when `AutoFit`, `lanesFixed` is null and
    // `lanesMinCross` carries the responsive minimum so the JS side
    // resolves the count from the container's cross extent at layout
    // time. Spacing is split into main (between grid-rows) and cross
    // (between lanes).
    match layout.lanes {
        Lanes::Fixed(n) => {
            let _ = web_glue::js::Reflect::set(
                &cb_obj,
                &JsValue::from_str("lanesFixed"),
                &JsValue::from_f64(n.max(1) as f64),
            );
        }
        Lanes::AutoFit { min_cross } => {
            let _ = web_glue::js::Reflect::set(
                &cb_obj,
                &JsValue::from_str("lanesMinCross"),
                &JsValue::from_f64(min_cross as f64),
            );
        }
    }
    let _ = web_glue::js::Reflect::set(
        &cb_obj,
        &JsValue::from_str("mainSpacing"),
        &JsValue::from_f64(layout.main_spacing as f64),
    );
    let _ = web_glue::js::Reflect::set(
        &cb_obj,
        &JsValue::from_str("crossSpacing"),
        &JsValue::from_f64(layout.cross_spacing as f64),
    );

    // 4) Construct the Virtualizer JS class.
    let window = web_glue::dom::window().expect("no window");
    let ctor_raw = match web_glue::js::Reflect::get(&window, &JsValue::from_str("__idealystVirtualizer")) {
        Ok(v) => v,
        Err(e) => {
            web_glue::dom::console::error_2(
                &JsValue::from_str(
                    "[virtualizer] Reflect::get(window, __idealystVirtualizer) failed:",
                ),
                &e,
            );
            panic!("Reflect::get failed");
        }
    };
    if ctor_raw.is_undefined() || ctor_raw.is_null() {
        web_glue::dom::console::error_1(&JsValue::from_str(
            "[virtualizer] window.__idealystVirtualizer is undefined/null — shim never installed",
        ));
        panic!("shim missing");
    }
    if !ctor_raw.is_function() {
        web_glue::dom::console::error_2(
            &JsValue::from_str(
                "[virtualizer] window.__idealystVirtualizer is not a function. Value:",
            ),
            &ctor_raw,
        );
        panic!("shim not a function");
    }
    let ctor: web_glue::js::Function = ctor_raw.unchecked_into();
    let args = web_glue::js::Array::new_with_length(2);
    args.set(0, container.clone().into());
    args.set(1, cb_obj.into());
    let instance = match web_glue::js::Reflect::construct(&ctor, &args) {
        Ok(v) => v,
        Err(e) => {
            web_glue::dom::console::error_2(
                &JsValue::from_str("[virtualizer] Reflect::construct(Virtualizer) failed:"),
                &e,
            );
            panic!("construct failed");
        }
    };

    // 5) Hand each closure to the JS instance as a property so JS
    //    keeps a reference. Crucially, we DO NOT `.forget()` them
    //    — Rust retains ownership in `VirtualizerInstance._closures`
    //    (item_changed's closure is added with on_scroll's below)
    //    so `release()` can drop them deterministically when the
    //    surrounding scope tears down.
    let _ = web_glue::js::Reflect::set(&instance, &JsValue::from_str("_rust_cb_item_count"), item_count_cb.as_js());
    let _ = web_glue::js::Reflect::set(&instance, &JsValue::from_str("_rust_cb_item_key"), item_key_cb.as_js());
    let _ = web_glue::js::Reflect::set(&instance, &JsValue::from_str("_rust_cb_item_size"), item_size_cb.as_js());
    let _ = web_glue::js::Reflect::set(&instance, &JsValue::from_str("_rust_cb_mount"), mount_item_cb.as_js());
    let _ = web_glue::js::Reflect::set(&instance, &JsValue::from_str("_rust_cb_release"), release_item_cb.as_js());
    let _ = web_glue::js::Reflect::set(&instance, &JsValue::from_str("_rust_cb_set_size"), set_measured_size_cb.as_js());

    // Store the JS instance + the closure handles. Drop order on
    // `release` (Vec drops in reverse insertion order, but order
    // among them doesn't matter — none of them touch each other).
    let mut closures: Vec<Box<dyn std::any::Any>> = vec![
        Box::new(item_count_cb),
        Box::new(item_key_cb),
        Box::new(item_size_cb),
        Box::new(mount_item_cb),
        Box::new(release_item_cb),
        Box::new(set_measured_size_cb),
    ];
    // The scroll closure captures author state (the `Signal` a handler
    // writes to), so it MUST be owned here alongside the others rather
    // than `.forget()`-ed — otherwise a scroll event queued after the
    // surrounding scope drops would fire into a freed signal arena,
    // which is exactly the panic the module header describes.
    if let Some(cb) = item_changed_cb {
        closures.push(Box::new(cb));
    }
    if let Some(cb) = on_scroll_cb {
        let _ = web_glue::js::Reflect::set(&instance, &JsValue::from_str("_rust_cb_on_scroll"), cb.as_js());
        closures.push(Box::new(cb));
    }
    // Park the instance on its own container so `VirtualizerHandle`
    // can reach it without borrowing the backend (see
    // `JS_INSTANCE_PROP`). The resulting container↔instance cycle is
    // collectable — JS GC is a tracing collector — and `release`
    // deletes the property anyway.
    let _ = web_glue::js::Reflect::set(&container, &JsValue::from_str(JS_INSTANCE_PROP), &instance);

    b.virtualizer_instances.insert(
        id,
        VirtualizerInstance { js: instance, _closures: closures },
    );

    container_node
}

/// Called from `VirtualizerOps::release_virtualizer` when the virtualizer's
/// surrounding scope drops (a `when` branch flip, a `switch` arm
/// rebuild, `Owner` teardown). Two-phase:
///
/// 1. **Synchronously**, set `_released = true` on the JS instance.
///    No more queued browser events can call back into our Rust
///    closures from this moment.
/// 2. **Microtask-deferred**, do the full `instance.release()` and
///    drop the `VirtualizerInstance` (and its `_closures`). The
///    full release loops through `_unmountEntry` for every mounted
///    item, each of which calls back into Rust via `releaseItem`
///    to drop a per-item scope. Those per-item drops can
///    transitively call `backend.borrow_mut()` (e.g. StyleHandle
///    drops invoking `on_node_unstyled`) — but the caller of this
///    function is `cleanup.drop()` running INSIDE
///    `backend.borrow_mut()`, so a synchronous call would be a
///    re-entrant borrow_mut and panic.
///
/// Deferring to a microtask lets the outer borrow drop first; the
/// microtask runs with the backend unborrowed.
pub(crate) fn release(b: &mut WebBackend, node: &Node) {
    let Some(id) = virtualizer_id_of(node) else { return };
    let Some(instance) = b.virtualizer_instances.remove(&id) else { return };

    // Drop the handle's back-reference first. A `VirtualizerHandle`
    // outliving its virtualizer keeps the container alive; without
    // this the instance (and every `_rust_cb_*` Closure hanging off
    // it) would stay reachable through that container forever. The
    // handle's `scroll_offset` / `scroll_to` keep working — they only
    // touch element properties.
    if let Ok(el) = node.clone().dyn_into::<web_glue::dom::Element>() {
        let _ = web_glue::js::Reflect::delete_property(&el, &JsValue::from_str(JS_INSTANCE_PROP));
    }

    // Step 1: flip `_released` on the JS instance synchronously, so
    // any queued scroll/resize events that fire BEFORE the
    // microtask in step 2 drain become no-ops via the JS-side guard
    // (see `runtime/js/virtualizer.js`'s `update()` / `refresh()`).
    set_released_now(&instance.js);

    // Step 2: defer the heavy release work to a microtask. The
    // outer `backend.borrow_mut()` (held by the cleanup Effect's
    // Drop) is released before the microtask runs. Per-item scope
    // drops can't re-enter here — the handler's teardown probe
    // (`handlers::virtualizer`) drops every live row BEFORE it takes
    // the borrow — but the JS-side `release()` loop is heavy and has
    // no business running inside a teardown.
    runtime_shared::schedule_microtask(move || {
        // Best-effort `release()` call on the JS side. If the
        // method is missing (older shim version), we silently
        // proceed — dropping the closures below is the actual
        // safety contract.
        if let Ok(release_fn) =
            web_glue::js::Reflect::get(&instance.js, &JsValue::from_str("release"))
        {
            if let Ok(release_fn) = release_fn.dyn_into::<web_glue::js::Function>() {
                let _ = release_fn.call0(&instance.js);
            }
        }
        // `instance` drops here — `_closures` drops with it,
        // revoking the glue Closures and dropping their
        // captured user state (the `data` Signal handle, etc.).
        drop(instance);
    });
}

/// Flip the JS instance's `_released` flag without invoking the full
/// `release()` method. Used as step 1 of teardown — we need the
/// guard up before per-item drops fire, but the full release loops
/// through per-item unmount which can't run under our outer
/// `borrow_mut()`.
fn set_released_now(js_instance: &JsValue) {
    let _ = web_glue::js::Reflect::set(
        js_instance,
        &JsValue::from_str("_released"),
        &JsValue::from_bool(true),
    );
}

/// `configure_virtualizer_anchor`: hand the anchor mode and the edge
/// observers to the JS instance (`configureAnchor`), which runs the rules
/// of `runtime_shared::primitives::virtualizer_anchor` (see the shim's
/// "End anchoring" header). Called before the instance's first refresh,
/// which is a microtask after `create`. The closures join the instance's
/// `_closures`, so `release` drops them with the rest.
pub(crate) fn configure_anchor(
    b: &mut WebBackend,
    node: &Node,
    anchor: runtime_shared::primitives::virtualizer_anchor::VirtualizerAnchor,
) {
    let Some(id) = virtualizer_id_of(node) else { return };
    let Some(instance) = b.virtualizer_instances.get_mut(&id) else { return };
    let on_start = anchor.on_start_reached.map(|f| {
        crate::glue_dom::fn0r(move || {
            f();
            JsValue::UNDEFINED
        })
    });
    let on_at_end = anchor.on_at_end.map(|f| {
        crate::glue_dom::fn1(move |v: JsValue| f(v.as_bool().unwrap_or(false)))
    });
    let args = web_glue::js::Array::new_with_length(4);
    args.set(0, JsValue::from_bool(anchor.anchor.is_end()));
    args.set(1, JsValue::from_f64(anchor.start_reached_threshold as f64));
    args.set(2, on_start.as_ref().map_or(JsValue::NULL, |c| c.as_js().clone()));
    args.set(3, on_at_end.as_ref().map_or(JsValue::NULL, |c| c.as_js().clone()));
    if let Some(f) = web_glue::js::Reflect::get(&instance.js, &JsValue::from_str("configureAnchor"))
        .ok()
        .and_then(|f| f.dyn_into::<web_glue::js::Function>().ok())
    {
        let _ = f.apply(&instance.js, &args);
    }
    if let Some(c) = on_start {
        instance._closures.push(Box::new(c));
    }
    if let Some(c) = on_at_end {
        instance._closures.push(Box::new(c));
    }
}

/// `VirtualizerOps::update_virtualizer_layout`: live overscan, lanes and
/// spacing (`setLayout`). The axis is fixed at mount.
pub(crate) fn set_layout(b: &mut WebBackend, node: &Node, overscan: f32, layout: VirtualLayout) {
    let (fixed, min_cross) = match layout.lanes {
        Lanes::Fixed(n) => (JsValue::from_f64(n.max(1) as f64), JsValue::NULL),
        Lanes::AutoFit { min_cross } => (JsValue::NULL, JsValue::from_f64(min_cross as f64)),
    };
    let args = web_glue::js::Array::new_with_length(5);
    args.set(0, JsValue::from_f64(overscan as f64));
    args.set(1, fixed);
    args.set(2, min_cross);
    args.set(3, JsValue::from_f64(layout.main_spacing as f64));
    args.set(4, JsValue::from_f64(layout.cross_spacing as f64));
    apply_instance(b, node, "setLayout", &args);
}

/// `VirtualizerOps::update_virtualizer_start_threshold`.
pub(crate) fn set_start_threshold(b: &mut WebBackend, node: &Node, px: f32) {
    let args = web_glue::js::Array::new_with_length(1);
    args.set(0, JsValue::from_f64(px as f64));
    apply_instance(b, node, "setStartThreshold", &args);
}

/// Call method `name` of the list's JS instance.
fn apply_instance(b: &WebBackend, node: &Node, name: &str, args: &web_glue::js::Array) {
    let Some(id) = virtualizer_id_of(node) else { return };
    let Some(instance) = b.virtualizer_instances.get(&id) else { return };
    if let Some(f) = web_glue::js::Reflect::get(&instance.js, &JsValue::from_str(name))
        .ok()
        .and_then(|f| f.dyn_into::<web_glue::js::Function>().ok())
    {
        let _ = f.apply(&instance.js, args);
    }
}

/// `set_virtualizer_content_inset`: hand the inset to the JS instance
/// (`setContentInset`), which counts it in the spacer and the anchor
/// geometry and re-settles on a microtask.
pub(crate) fn set_content_inset(
    b: &mut WebBackend,
    node: &Node,
    inset: runtime_shared::primitives::virtualizer::ContentInset,
) {
    let Some(id) = virtualizer_id_of(node) else { return };
    let Some(instance) = b.virtualizer_instances.get(&id) else { return };
    if let Some(f) = web_glue::js::Reflect::get(&instance.js, &JsValue::from_str("setContentInset"))
        .ok()
        .and_then(|f| f.dyn_into::<web_glue::js::Function>().ok())
    {
        let _ = f.call2(&instance.js, &JsValue::from_f64(inset.start as f64), &JsValue::from_f64(inset.end as f64));
    }
}

pub(crate) fn data_changed(b: &mut WebBackend, node: &Node) {
    let Some(id) = virtualizer_id_of(node) else { return };
    let Some(instance) = b.virtualizer_instances.get(&id) else { return };
    let _ = web_glue::js::Reflect::get(&instance.js, &JsValue::from_str("dataChanged"))
        .ok()
        .and_then(|f| f.dyn_into::<web_glue::js::Function>().ok())
        .map(|f| f.call0(&instance.js));
}

// =========================================================================
// Imperative handle (`VirtualizerHandle`)
// =========================================================================

/// Property under which `create` parks the JS instance on its own
/// container element.
///
/// `scroll_to_index` needs the shim (the target offset is a prefix-sum
/// over grid-rows that only the shim knows — item sizes may have been
/// refined by measurement since mount), but reaching it through
/// `WebBackend::virtualizer_instances` would mean borrowing the
/// backend from inside an author callback, which is exactly the
/// re-entrant `borrow_mut` the release path goes to such lengths to
/// avoid. Hanging it off the element keeps the handle self-contained:
/// no backend access, no id lookup, nothing to keep in sync.
const JS_INSTANCE_PROP: &str = "_idealystVirtualizerInstance";

pub(crate) struct WebVirtualizerOps;

impl runtime_shared::primitives::virtualizer::VirtualizerOps for WebVirtualizerOps {
    fn scroll_to_index(&self, node: &dyn std::any::Any, index: usize) {
        let Some(el) = node.downcast_ref::<web_glue::dom::HtmlElement>() else {
            return;
        };
        let Ok(instance) = web_glue::js::Reflect::get(el, &JsValue::from_str(JS_INSTANCE_PROP)) else {
            return;
        };
        if instance.is_undefined() || instance.is_null() {
            return;
        }
        let _ = web_glue::js::Reflect::get(&instance, &JsValue::from_str("scrollToIndex"))
            .ok()
            .and_then(|f| f.dyn_into::<web_glue::js::Function>().ok())
            .map(|f| f.call1(&instance, &JsValue::from_f64(index as f64)));
    }

    /// Through the shim (`holdLeading`). Keys cross as f64, as the shim's
    /// `itemKey` callback hands them over, so they compare equal there.
    fn hold_leading(&self, node: &dyn std::any::Any, key: runtime_shared::primitives::virtualizer::ItemKey) {
        if let Some(el) = node.downcast_ref::<web_glue::dom::HtmlElement>() {
            call_instance(el, "holdLeading", &[JsValue::from_f64(key as f64)]);
        }
    }

    /// Through the shim, which leaves out the slack a fling's corrections
    /// hold in the spacer's margin (the shim's "Corrections while the
    /// reader is scrolling"). A released list has no slack: plain element
    /// properties.
    fn scroll_offset(&self, node: &dyn std::any::Any) -> (f32, f32) {
        let Some(el) = node.downcast_ref::<web_glue::dom::HtmlElement>() else {
            return (0.0, 0.0);
        };
        if let Some(pair) = call_instance(el, "scrollOffset", &[])
            .and_then(|v| v.dyn_into::<web_glue::js::Array>().ok())
        {
            let at = |i| pair.get(i).as_f64().unwrap_or(0.0) as f32;
            return (at(0), at(1));
        }
        (el.scroll_left() as f32, el.scroll_top() as f32)
    }

    /// Through the shim, which settles the slack first.
    fn scroll_to(&self, node: &dyn std::any::Any, x: f32, y: f32) {
        let Some(el) = node.downcast_ref::<web_glue::dom::HtmlElement>() else {
            return;
        };
        let args = [JsValue::from_f64(x as f64), JsValue::from_f64(y as f64)];
        if call_instance(el, "scrollTo", &args).is_none() {
            el.set_scroll_left(x as i32);
            el.set_scroll_top(y as i32);
        }
    }

    /// Through the shim, which also re-pins an end-anchored list at once
    /// (before the `scroll` event arrives) and re-windows.
    fn scroll_to_end(&self, node: &dyn std::any::Any) {
        let Some(el) = node.downcast_ref::<web_glue::dom::HtmlElement>() else {
            return;
        };
        let instance = web_glue::js::Reflect::get(el, &JsValue::from_str(JS_INSTANCE_PROP))
            .unwrap_or(JsValue::UNDEFINED);
        let called = !instance.is_undefined()
            && !instance.is_null()
            && web_glue::js::Reflect::get(&instance, &JsValue::from_str("scrollToEnd"))
                .ok()
                .and_then(|f| f.dyn_into::<web_glue::js::Function>().ok())
                .map(|f| f.call0(&instance))
                .is_some();
        if !called {
            // Released: plain element properties still work.
            el.set_scroll_left(el.scroll_width());
            el.set_scroll_top(el.scroll_height());
        }
    }

    /// Plain element properties, like `scroll_offset`.
    fn is_at_end(&self, node: &dyn std::any::Any) -> bool {
        let Some(el) = node.downcast_ref::<web_glue::dom::HtmlElement>() else {
            return true;
        };
        let horizontal = el.get_attribute("data-virtualizer-axis").as_deref() == Some("x");
        let (offset, viewport, content) = if horizontal {
            (el.scroll_left(), el.client_width(), el.scroll_width())
        } else {
            (el.scroll_top(), el.client_height(), el.scroll_height())
        };
        runtime_shared::primitives::virtualizer_anchor::is_at_end(
            offset as f32,
            viewport as f32,
            content as f32,
        )
    }
}

/// Call `method` on the list's live shim instance; `None` when there is none
/// (released) or the call threw.
fn call_instance(el: &web_glue::dom::HtmlElement, method: &str, args: &[JsValue]) -> Option<JsValue> {
    let instance = web_glue::js::Reflect::get(el, &JsValue::from_str(JS_INSTANCE_PROP)).ok()?;
    if instance.is_undefined() || instance.is_null() {
        return None;
    }
    let released = web_glue::js::Reflect::get(&instance, &JsValue::from_str("_released")).ok()?;
    if released.as_bool() == Some(true) {
        return None;
    }
    let f = web_glue::js::Reflect::get(&instance, &JsValue::from_str(method))
        .ok()?
        .dyn_into::<web_glue::js::Function>()
        .ok()?;
    let list = web_glue::js::Array::new();
    for a in args {
        list.push(a);
    }
    f.apply(&instance, &list).ok()
}

pub(crate) static WEB_VIRTUALIZER_OPS: WebVirtualizerOps = WebVirtualizerOps;

/// Build a [`VirtualizerHandle`] for `node` backed by
/// [`WebVirtualizerOps`]. Mirrors `scroll_view::make_handle` — the
/// handle owns the `HtmlElement`, not a backend id.
pub(crate) fn make_handle(
    node: &Node,
) -> runtime_shared::primitives::virtualizer::VirtualizerHandle {
    let el: web_glue::dom::HtmlElement = node
        .clone()
        .dyn_into()
        .expect("virtualizer node is not an HtmlElement");
    runtime_shared::primitives::virtualizer::VirtualizerHandle::new(
        std::rc::Rc::new(el),
        &WEB_VIRTUALIZER_OPS,
    )
}

/// Read the `data-virtualizer-id` attribute that `create` stamps on
/// the container. Returns `None` if the attribute is missing or
/// unparseable — both indicate either a non-virtualizer node or a
/// container that hasn't been mounted yet.
fn virtualizer_id_of(node: &Node) -> Option<u32> {
    node.clone()
        .dyn_into::<web_glue::dom::Element>()
        .ok()
        .and_then(|el| el.get_attribute("data-virtualizer-id"))
        .and_then(|s| s.parse::<u32>().ok())
}
