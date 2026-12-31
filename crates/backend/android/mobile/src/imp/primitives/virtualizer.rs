//! `VirtualizerPrim` — an `androidx.recyclerview.widget.RecyclerView`
//! (the runtime's `RustRecyclerView`)
//! + a Kotlin `RustListAdapter` that trampolines every lifecycle event
//! back to a leaked `VirtualizerCallbacks` box.
//!
//! The framework still owns mount/release ordering — it hands us
//! callbacks, we hand them to Kotlin, Kotlin calls back through JNI
//! on every `onBindViewHolder` / `onViewRecycled`.

use backend_android_core::helpers::apply_default_layout_params;
use crate::imp::{with_env, AndroidBackend};
use crate::list_anchor_policy::ListAnchorState;
use crate::list_offset_policy::{RowStarts, Rows};
use runtime_shared::{Lanes, VirtualizerCallbacks, VirtualLayout};
use jni::objects::{GlobalRef, JValue};
use jni::sys::jlong;
use std::cell::RefCell;
use std::collections::HashMap;

// A mounted row is a Taffy root: it is built detached and hosted in a
// `RustRowContainer`, outside the framework tree. The layout pass computes
// every root against a box, and a row's box is its slot in the list, never
// the viewport: computed against the viewport, the first pass after a row
// mounted wrote the row a screen tall, so the list's first row filled it and
// no later row was bound at all.

/// What the layout pass needs about a mounted row.
#[derive(Clone)]
pub(crate) struct Row {
    view: GlobalRef,
    list: jlong,
    scope_id: u64,
    pub(crate) horizontal: bool,
    /// The author's main-axis size, in dp. `None` in a measured list, whose
    /// rows take their content's size.
    pub(crate) known_main: Option<f32>,
}

/// What a list was last laid out with, by its view key: what a live layout
/// change is compared against.
struct Shape {
    layout: VirtualLayout,
    decoration: Option<GlobalRef>,
}

thread_local! {
    static SHAPES: RefCell<HashMap<usize, Shape>> = RefCell::new(HashMap::new());
    /// Mounted rows by their root view's key. An entry lives exactly as long
    /// as the row is bound.
    static ROWS: RefCell<HashMap<usize, Row>> = RefCell::new(HashMap::new());
    /// The callbacks pointer each live list's rows are recorded under, by the
    /// list's view key.
    static LIST_CALLBACKS: RefCell<HashMap<usize, jlong>> = RefCell::new(HashMap::new());
    /// End anchoring and edge observers, by the list's view key; see
    /// `list_anchor_policy`. `RustEndAnchor` (Kotlin) looks its list up
    /// here, so a report for a list already released finds nothing.
    static ANCHORS: RefCell<HashMap<usize, std::rc::Rc<ListAnchorState>>> = RefCell::new(HashMap::new());
    /// Each live list's row gap and summed row starts, by its callbacks
    /// pointer; see `list_offset_policy`.
    static OFFSETS: RefCell<HashMap<jlong, ListOffsets>> = RefCell::new(HashMap::new());
}

/// What `exact_offset` needs about a list beyond its callbacks.
struct ListOffsets {
    gap: f32,
    /// The start inset (`ContentInset::start`), in dp.
    start_inset: f32,
    starts: RowStarts,
}

/// Forget list `ptr`'s summed row starts: its data or a row's size changed.
pub(crate) fn invalidate_offsets(ptr: jlong) {
    OFFSETS.with(|o| {
        if let Some(l) = o.borrow_mut().get_mut(&ptr) {
            l.starts.invalidate();
        }
    });
}

/// The first laid-out item of `rv`, from `RustListPosition.first`: its
/// index, its decorated leading edge relative to the viewport's in dp, and
/// the live span count. `None` before the first layout.
fn first_laid_out(env: &mut jni::JNIEnv, rv: &jni::objects::JObject) -> Option<(usize, f32, usize)> {
    let class = env.find_class("io/idealyst/runtime/RustListPosition").expect("RustListPosition class");
    let array = env
        .call_static_method(
            class,
            "first",
            "(Landroidx/recyclerview/widget/RecyclerView;)[D",
            &[JValue::Object(rv)],
        )
        .and_then(|v| v.l())
        .expect("RustListPosition.first");
    if array.is_null() {
        return None;
    }
    let array = jni::objects::JDoubleArray::from(array);
    let mut out = [0.0f64; 3];
    env.get_double_array_region(&array, 0, &mut out).expect("RustListPosition.first's array");
    Some((out[0] as usize, out[1] as f32, out[2] as usize))
}

/// List `ptr`'s callbacks, while the list is live. `ptr` is the list's
/// handle in `callback_registry`, which the list owns; it also keys the
/// list in [`OFFSETS`] and [`ROWS`].
fn callbacks_of(ptr: jlong) -> Option<std::rc::Rc<crate::imp::jni_exports::AndroidVirtCallbacks>> {
    crate::callback_registry::get::<crate::imp::jni_exports::AndroidVirtCallbacks>(ptr)
}

/// The list's scroll offset along its axis, in dp, summed from its rows'
/// sizes; see `list_offset_policy`. `None` before the first layout, or for
/// a view that is not a live list.
fn exact_offset(env: &mut jni::JNIEnv, rv: &jni::objects::JObject, ptr: jlong) -> Option<f32> {
    let (first, leading, lanes) = first_laid_out(env, rv)?;
    let cbs = callbacks_of(ptr)?;
    OFFSETS.with(|o| {
        let mut o = o.borrow_mut();
        let list = o.get_mut(&ptr)?;
        // A pure read for whoever asked: an effect reading the handle must
        // not subscribe to the list's data.
        Some(runtime_world::untrack(|| {
            let size = |i: usize| (cbs.item_size)(i);
            let rows = Rows { count: (cbs.item_count)(), lanes, gap: list.gap, start_inset: list.start_inset, size: &size };
            list.starts.offset(&rows, first, leading)
        }))
    })
}

/// `exact_offset` for a scroll listener, which has the list's pointer.
pub(crate) fn exact_offset_of(rv: &jni::objects::JObject, ptr: jlong) -> Option<f32> {
    with_env(|env| exact_offset(env, rv, ptr))
}

/// Where offset `y` falls in list `ptr`: the first item of its row and that
/// row's leading edge relative to the viewport's, in dp.
fn locate(ptr: jlong, lanes: usize, y: f32) -> Option<(usize, f32)> {
    let cbs = callbacks_of(ptr)?;
    OFFSETS.with(|o| {
        let mut o = o.borrow_mut();
        let list = o.get_mut(&ptr)?;
        Some(runtime_world::untrack(|| {
            let size = |i: usize| (cbs.item_size)(i);
            let rows = Rows { count: (cbs.item_count)(), lanes, gap: list.gap, start_inset: list.start_inset, size: &size };
            list.starts.locate(&rows, y)
        }))
    })
}

/// The anchor state of the list with view key `key`, cloned out so no
/// borrow of the registry is held while it runs.
pub(crate) fn anchor(key: usize) -> Option<std::rc::Rc<ListAnchorState>> {
    ANCHORS.with(|a| a.borrow().get(&key).cloned())
}

/// `configure_virtualizer_anchor`: register the list's anchor state, point
/// its layout manager at it, and listen for its scrolls. The observers are
/// delivered on a later turn: they are sampled inside the toolkit's layout
/// pass.
pub(crate) fn configure_anchor(node: &GlobalRef, mut config: runtime_shared::VirtualizerAnchor) {
    use std::rc::Rc;
    config.on_start_reached = config.on_start_reached.map(|f| -> Rc<dyn Fn()> {
        Rc::new(move || {
            let f = f.clone();
            runtime_shared::schedule_microtask(move || f());
        })
    });
    config.on_at_end = config.on_at_end.map(|f| -> Rc<dyn Fn(bool)> {
        Rc::new(move |v| {
            let f = f.clone();
            runtime_shared::schedule_microtask(move || f(v));
        })
    });
    let key = AndroidBackend::node_key_of(node);
    ANCHORS.with(|a| a.borrow_mut().insert(key, Rc::new(ListAnchorState::new(config))));
    with_env(|env| {
        let lm = env
            .call_method(
                node.as_obj(),
                "getLayoutManager",
                "()Landroidx/recyclerview/widget/RecyclerView$LayoutManager;",
                &[],
            )
            .and_then(|v| v.l());
        match lm {
            Ok(lm) if !lm.is_null() => {
                if env.call_method(&lm, "setAnchorKey", "(J)V", &[JValue::Long(key as jlong)]).is_err() {
                    let _ = env.exception_clear();
                }
            }
            _ => {
                let _ = env.exception_clear();
            }
        }
        let class = env
            .find_class("io/idealyst/runtime/RustEndAnchorListener")
            .expect("RustEndAnchorListener class — staged with the Kotlin runtime");
        let listener = env.new_object(&class, "(J)V", &[JValue::Long(key as jlong)]).unwrap();
        env.call_method(
            node.as_obj(),
            "addOnScrollListener",
            "(Landroidx/recyclerview/widget/RecyclerView$OnScrollListener;)V",
            &[JValue::Object(&listener)],
        )
        .unwrap();
        // Lay out again under the anchor: the list may have had its first
        // pass already.
        let _ = env.call_method(node.as_obj(), "requestLayout", "()V", &[]);
    });
}

/// `set_virtualizer_content_inset`: decorate the first row's items with the
/// start inset and the last row's with the end inset
/// (`RustContentInsetDecoration`). `RecyclerView` lays out and scrolls
/// decorated boxes, and the anchor snapshot (`RustEndAnchor`) and the
/// offset sums (`list_offset_policy`) read them, so the inset is scroll
/// range at both ends and the anchor rules count it with no change of
/// their own. The decoration change requests a layout, and that pass's
/// anchor correction keeps a pinned list pinned and a scrolled-up
/// reader's rows where they were.
pub(crate) fn set_content_inset(node: &GlobalRef, inset: runtime_shared::primitives::virtualizer::ContentInset) {
    let key = AndroidBackend::node_key_of(node);
    if let Some(ptr) = LIST_CALLBACKS.with(|l| l.borrow().get(&key).copied()) {
        OFFSETS.with(|o| {
            if let Some(list) = o.borrow_mut().get_mut(&ptr) {
                list.start_inset = inset.start;
                list.starts.invalidate();
            }
        });
    }
    with_env(|env| {
        let class = env
            .find_class("io/idealyst/runtime/RustContentInsetDecoration")
            .expect("RustContentInsetDecoration class — staged with the Kotlin runtime");
        env.call_static_method(
            class,
            "set",
            "(Landroidx/recyclerview/widget/RecyclerView;FF)V",
            &[JValue::Object(node.as_obj()), JValue::Float(inset.start), JValue::Float(inset.end)],
        )
        .expect("RustContentInsetDecoration.set");
    });
}

/// `VirtualizerHandle::scroll_to_end`: re-pin, then bring the last row in;
/// the layout pass that follows aligns it exactly.
pub(crate) fn scroll_to_end(node: &GlobalRef) {
    let key = AndroidBackend::node_key_of(node);
    if let Some(state) = anchor(key) {
        state.pin();
    }
    with_env(|env| {
        let count = env
            .call_method(node.as_obj(), "getAdapter", "()Landroidx/recyclerview/widget/RecyclerView$Adapter;", &[])
            .and_then(|v| v.l())
            .and_then(|adapter| {
                if adapter.is_null() {
                    Ok(0)
                } else {
                    env.call_method(&adapter, "getItemCount", "()I", &[]).and_then(|v| v.i())
                }
            })
            .unwrap_or_else(|_| {
                let _ = env.exception_clear();
                0
            });
        if count > 0 {
            let _ = env.call_method(node.as_obj(), "scrollToPosition", "(I)V", &[JValue::Int(count - 1)]);
        }
    });
}

/// `VirtualizerHandle::is_at_end`: the anchor's last sample when the list
/// has one (its pad is not scroll range), else the toolkit's answer.
pub(crate) fn is_at_end(node: &GlobalRef) -> bool {
    if let Some(state) = anchor(AndroidBackend::node_key_of(node)) {
        return state.at_end();
    }
    // A list scrolls on one axis; the other always reads "can't".
    with_env(|env| {
        ["canScrollVertically", "canScrollHorizontally"].iter().all(|method| {
            !env.call_method(node.as_obj(), *method, "(I)Z", &[JValue::Int(1)])
                .and_then(|v| v.z())
                .unwrap_or_else(|_| {
                    let _ = env.exception_clear();
                    false
                })
        })
    })
}

/// Record a row just mounted, and ask for the layout pass that gives it its
/// box: nothing else requests one when a row binds during a scroll.
pub(crate) fn note_row(
    view: &GlobalRef,
    list: jlong,
    scope_id: u64,
    horizontal: bool,
    known_main: Option<f32>,
) {
    let row = Row { view: view.clone(), list, scope_id, horizontal, known_main };
    ROWS.with(|r| r.borrow_mut().insert(AndroidBackend::node_key_of(view), row));
    crate::schedule_layout_pass();
}

/// Tear down the list `node`: its adapter goes, recycling every bound row
/// (each release is a no-op by now, the handler drained them first), so
/// nothing the toolkit still has queued can ask freed state for a count;
/// no row stays behind in [`ROWS`]; and the list's callbacks are freed.
pub(crate) fn release(node: &GlobalRef) {
    let key = AndroidBackend::node_key_of(node);
    with_env(|env| {
        let none = jni::objects::JObject::null();
        let detached = env.call_method(
            node.as_obj(),
            "setAdapter",
            "(Landroidx/recyclerview/widget/RecyclerView$Adapter;)V",
            &[JValue::Object(&none)],
        );
        if detached.is_err() {
            let _ = env.exception_clear();
        }
    });
    ANCHORS.with(|a| a.borrow_mut().remove(&key));
    SHAPES.with(|s| s.borrow_mut().remove(&key));
    if let Some(list) = LIST_CALLBACKS.with(|l| l.borrow_mut().remove(&key)) {
        ROWS.with(|r| r.borrow_mut().retain(|_, row| row.list != list));
        OFFSETS.with(|o| o.borrow_mut().remove(&list));
        // After the adapter is gone: a count or bind still queued finds
        // nothing.
        crate::callback_registry::release(list);
    }
}

/// Forget the row `scope_id` of `list`, which is being released.
pub(crate) fn forget_row(list: jlong, scope_id: u64) {
    ROWS.with(|r| r.borrow_mut().retain(|_, row| row.list != list || row.scope_id != scope_id));
}

/// The row whose root view has key `key`, if it is one.
pub(crate) fn row(key: usize) -> Option<Row> {
    ROWS.with(|r| r.borrow().get(&key).cloned())
}

/// The bound row `scope_id` of `list`, with its root view's key. A row's
/// container only knows these two: a JNI local reference to the root view
/// does not carry the key, which is the global reference's address.
pub(crate) fn row_by_scope(list: jlong, scope_id: u64) -> Option<(usize, Row)> {
    ROWS.with(|r| {
        r.borrow()
            .iter()
            .find(|(_, row)| row.list == list && row.scope_id == scope_id)
            .map(|(key, row)| (*key, row.clone()))
    })
}

/// The cross extent of `row`'s slot in dp: what the list gave its container.
/// `None` until the list has laid that container out.
pub(crate) fn row_cross(row: &Row) -> Option<f32> {
    with_env(|env| {
        let parent = env
            .call_method(row.view.as_obj(), "getParent", "()Landroid/view/ViewParent;", &[])
            .and_then(|v| v.l());
        let Ok(parent) = parent else {
            let _ = env.exception_clear();
            return None;
        };
        if parent.is_null() {
            return None;
        }
        let getter = if row.horizontal { "getHeight" } else { "getWidth" };
        let px = env.call_method(&parent, getter, "()I", &[]).and_then(|v| v.i());
        let Ok(px) = px else {
            let _ = env.exception_clear();
            return None;
        };
        let density = crate::imp::density_of(env, &parent).unwrap_or(1.0);
        (px > 0).then(|| px as f32 / density)
    })
}

/// The `LinearLayoutManager` orientation of `layout`'s scroll axis
/// (`HORIZONTAL` = 0, `VERTICAL` = 1).
fn orientation(layout: VirtualLayout) -> i32 {
    if layout.axis.is_horizontal() { 0 } else { 1 }
}

/// The layout manager for a lane config:
///   - one lane  → RustLinearLayoutManager (a plain list)
///   - Fixed(N)  → RustGridLayoutManager(spanCount = N)
///   - AutoFit   → RustAutofitGridLayoutManager(minCross)
/// All three honor the overscan factor via the shared
/// `calculateExtraLayoutSpace` override.
fn new_layout_manager<'a>(
    env: &mut jni::JNIEnv<'a>,
    context: &jni::objects::JObject,
    layout: VirtualLayout,
    overscan: f32,
) -> jni::objects::JObject<'a> {
    match layout.lanes {
        Lanes::Fixed(1) => {
            let lm_class = env
                .find_class("io/idealyst/runtime/RustLinearLayoutManager")
                .unwrap();
            env.new_object(
                &lm_class,
                "(Landroid/content/Context;IF)V",
                &[
                    JValue::Object(context),
                    JValue::Int(orientation(layout)),
                    JValue::Float(overscan),
                ],
            )
            .unwrap()
        }
        Lanes::Fixed(n) => {
            let lm_class = env
                .find_class("io/idealyst/runtime/RustGridLayoutManager")
                .unwrap();
            env.new_object(
                &lm_class,
                "(Landroid/content/Context;IIF)V",
                &[
                    JValue::Object(context),
                    JValue::Int(n.max(1) as i32),
                    JValue::Int(orientation(layout)),
                    JValue::Float(overscan),
                ],
            )
            .unwrap()
        }
        Lanes::AutoFit { min_cross } => {
            let lm_class = env
                .find_class("io/idealyst/runtime/RustAutofitGridLayoutManager")
                .unwrap();
            env.new_object(
                &lm_class,
                "(Landroid/content/Context;FFIF)V",
                &[
                    JValue::Object(context),
                    JValue::Float(min_cross),
                    JValue::Float(layout.cross_spacing),
                    JValue::Int(orientation(layout)),
                    JValue::Float(overscan),
                ],
            )
            .unwrap()
        }
    }
}

/// A single `ItemDecoration` distributes the main-axis (inter-row) and
/// cross-axis (inter-lane) spacing; it reads the live span count from the
/// layout manager so the AutoFit case works too. Negative gaps go through it
/// too (rows overlap); see `needs_spacing_decoration`.
fn add_spacing_decoration(env: &mut jni::JNIEnv, rv: &jni::objects::JObject, layout: VirtualLayout) -> GlobalRef {
    let class = env.find_class("io/idealyst/runtime/RustGridSpacingDecoration").unwrap();
    let dec = env
        .new_object(
            &class,
            "(FFI)V",
            &[
                JValue::Float(layout.main_spacing),
                JValue::Float(layout.cross_spacing),
                JValue::Int(orientation(layout)),
            ],
        )
        .unwrap();
    env.call_method(
        rv,
        "addItemDecoration",
        "(Landroidx/recyclerview/widget/RecyclerView$ItemDecoration;)V",
        &[JValue::Object(&dec)],
    )
    .unwrap();
    env.new_global_ref(dec).unwrap()
}

/// Put a new layout manager on `rv`, carrying over the anchor key and the
/// scroll position (the linear and grid managers share a saved state).
fn replace_layout_manager(
    env: &mut jni::JNIEnv,
    context: &jni::objects::JObject,
    rv: &jni::objects::JObject,
    layout: VirtualLayout,
    overscan: f32,
) {
    const GET: &str = "()Landroidx/recyclerview/widget/RecyclerView$LayoutManager;";
    let Ok(old) = env.call_method(rv, "getLayoutManager", GET, &[]).and_then(|v| v.l()) else {
        let _ = env.exception_clear();
        return;
    };
    let key = env.call_method(&old, "getAnchorKey", "()J", &[]).and_then(|v| v.j()).unwrap_or(0);
    let saved = env
        .call_method(&old, "onSaveInstanceState", "()Landroid/os/Parcelable;", &[])
        .and_then(|v| v.l())
        .ok()
        .filter(|s| !s.is_null());
    let _ = env.exception_clear();
    let lm = new_layout_manager(env, context, layout, overscan);
    let _ = env.call_method(&lm, "setAnchorKey", "(J)V", &[JValue::Long(key)]);
    let _ = env.call_method(
        rv,
        "setLayoutManager",
        "(Landroidx/recyclerview/widget/RecyclerView$LayoutManager;)V",
        &[JValue::Object(&lm)],
    );
    if let Some(saved) = saved {
        let _ = env.call_method(&lm, "onRestoreInstanceState", "(Landroid/os/Parcelable;)V", &[JValue::Object(&saved)]);
    }
    let _ = env.exception_clear();
}

/// `VirtualizerOps::update_virtualizer_layout`: `overscan`, `lanes`, `gap`
/// and `spacing` on the existing `RecyclerView`.
///
/// Deferred: this is called under the backend's borrow, and
/// `setLayoutManager` recycles every mounted row before it returns, whose
/// teardown borrows the backend. All of it waits, so two changes in one turn
/// apply in order; a list released meanwhile has no entry in [`SHAPES`].
pub(crate) fn update_layout(b: &AndroidBackend, node: &GlobalRef, overscan: f32, layout: VirtualLayout) {
    let (context, node) = (b.context.clone(), node.clone());
    runtime_shared::schedule_microtask(move || apply_layout(&context, &node, overscan, layout));
}

fn apply_layout(context: &GlobalRef, node: &GlobalRef, overscan: f32, layout: VirtualLayout) {
    let key = AndroidBackend::node_key_of(node);
    let Some((old, decoration)) =
        SHAPES.with(|s| s.borrow().get(&key).map(|s| (s.layout, s.decoration.clone())))
    else {
        return;
    };
    let decoration = with_env(|env| {
        let rv = node.as_obj();
        if crate::layout_policy::needs_new_layout_manager(old, layout) {
            replace_layout_manager(env, context.as_obj(), &rv, layout, overscan);
        } else {
            const GET: &str = "()Landroidx/recyclerview/widget/RecyclerView$LayoutManager;";
            if let Ok(lm) = env.call_method(&rv, "getLayoutManager", GET, &[]).and_then(|v| v.l()) {
                let _ = env.call_method(&lm, "setOverscanFactor", "(F)V", &[JValue::Float(overscan)]);
            }
            let _ = env.exception_clear();
        }
        let decoration = match decoration {
            Some(dec) => {
                let _ = env.call_method(
                    &dec,
                    "set",
                    "(FF)V",
                    &[JValue::Float(layout.main_spacing), JValue::Float(layout.cross_spacing)],
                );
                Some(dec)
            }
            None => crate::layout_policy::needs_spacing_decoration(layout)
                .then(|| add_spacing_decoration(env, &rv, layout)),
        };
        let _ = env.call_method(&rv, "invalidateItemDecorations", "()V", &[]);
        let _ = env.call_method(&rv, "requestLayout", "()V", &[]);
        let _ = env.exception_clear();
        decoration
    });
    SHAPES.with(|s| s.borrow_mut().insert(key, Shape { layout, decoration }));
    if let Some(ptr) = LIST_CALLBACKS.with(|l| l.borrow().get(&key).copied()) {
        OFFSETS.with(|o| {
            if let Some(offsets) = o.borrow_mut().get_mut(&ptr) {
                offsets.gap = layout.main_spacing;
            }
        });
        invalidate_offsets(ptr);
    }
}

/// `VirtualizerOps::update_virtualizer_start_threshold`: move the zone. The
/// next scroll or layout is judged against it, as on web.
pub(crate) fn set_start_threshold(node: &GlobalRef, px: f32) {
    let Some(state) = anchor(AndroidBackend::node_key_of(node)) else { return };
    state.set_start_threshold(px);
}

pub(crate) fn create(
    b: &AndroidBackend,
    callbacks: VirtualizerCallbacks<GlobalRef>,
    overscan: f32,
    layout: VirtualLayout,
) -> GlobalRef {
    // Read before the box moves — the scroll listener is installed
    // conditionally and the callbacks are unreachable afterwards.
    let has_on_scroll = callbacks.on_scroll.is_some();

    // The adapter and the scroll listener keep this handle; the list owns
    // the callbacks (`callback_registry`) and `release` frees them.
    let ptr = crate::callback_registry::register(callbacks);


    with_env(|env| {
        // RustRecyclerView(Context), a `RecyclerView` that knows about the
        // scrollers in its rows.
        let rv_class = env
            .find_class("io/idealyst/runtime/RustRecyclerView")
            .expect("RustRecyclerView class — staged with the Kotlin runtime; needs androidx.recyclerview in the consuming app's Gradle deps");
        let rv = env
            .new_object(
                &rv_class,
                "(Landroid/content/Context;)V",
                &[JValue::Object(&b.context.as_obj())],
            )
            .unwrap();

        let lm = new_layout_manager(env, b.context.as_obj(), layout, overscan);
        env.call_method(
            &rv,
            "setLayoutManager",
            "(Landroidx/recyclerview/widget/RecyclerView$LayoutManager;)V",
            &[JValue::Object(&lm)],
        )
        .unwrap();

        // Inter-item gaps; see `add_spacing_decoration`.
        let decoration = crate::layout_policy::needs_spacing_decoration(layout)
            .then(|| add_spacing_decoration(env, &rv, layout));

        // The list cuts its rows at its own viewport (its parent doesn't
        // clip it) and leaves each row container unclipped, so a row moved
        // past its slot by a transform overhangs its neighbours as web's
        // absolutely-positioned rows do (`crate::overflow_clip_policy`).
        let _ = env.call_static_method(
            "io/idealyst/runtime/RustViewStyle",
            "unclipped",
            "(Landroid/view/ViewGroup;)V",
            &[JValue::Object(&rv)],
        );
        let _ = env.call_static_method(
            "io/idealyst/runtime/RustViewStyle",
            "contentClip",
            "(Landroid/view/View;I)V",
            &[JValue::Object(&rv), JValue::Int(crate::overflow_clip_policy::ContentClip::Default as i32)],
        );

        // RustListAdapter(nativePtr).
        let adapter_class = env
            .find_class("io/idealyst/runtime/RustListAdapter")
            .unwrap();
        let adapter = env
            .new_object(&adapter_class, "(J)V", &[JValue::Long(ptr)])
            .unwrap();
        env.call_method(
            &rv,
            "setAdapter",
            "(Landroidx/recyclerview/widget/RecyclerView$Adapter;)V",
            &[JValue::Object(&adapter)],
        )
        .unwrap();

        // Author scroll observer. Installed ONLY when the author
        // supplied one — a RecyclerView scroll listener fires on every
        // frame of a fling, so an unconditional listener would pay a
        // JNI crossing per frame for every list in the app.
        //
        // `has_on_scroll` is read off the leaked box (the callbacks
        // themselves already moved into it); the listener shares that
        // same pointer, so it must not outlive `nativeDrop`.
        if has_on_scroll {
            let listener_class = env
                .find_class("io/idealyst/runtime/RustScrollListener")
                .expect("RustScrollListener class — staged with the Kotlin runtime");
            let listener = env
                .new_object(&listener_class, "(J)V", &[JValue::Long(ptr)])
                .unwrap();
            env.call_method(
                &rv,
                "addOnScrollListener",
                "(Landroidx/recyclerview/widget/RecyclerView$OnScrollListener;)V",
                &[JValue::Object(&listener)],
            )
            .unwrap();
        }

        apply_default_layout_params(env, &rv);
        let node = env.new_global_ref(rv).unwrap();
        crate::callback_registry::own(AndroidBackend::node_key_of(&node), ptr);
        LIST_CALLBACKS.with(|l| l.borrow_mut().insert(AndroidBackend::node_key_of(&node), ptr));
        SHAPES.with(|s| {
            s.borrow_mut().insert(AndroidBackend::node_key_of(&node), Shape { layout, decoration })
        });
        OFFSETS.with(|o| {
            o.borrow_mut().insert(
                ptr,
                ListOffsets { gap: layout.main_spacing, start_inset: 0.0, starts: RowStarts::default() },
            )
        });
        node
    })
}

/// Scroll the list so item `index`'s row sits at its leading edge, just past
/// the start inset, as on every backend (`RowStarts::index_offset`).
/// `scrollToPosition` only brings a row into view, which leaves a row below
/// the viewport at the trailing edge.
///
/// The target comes from the rows' sizes, and a measured list's rows can turn
/// out another size than their estimate as `scroll_to` brings them in, which
/// moves the row. So the target is worked out again after each scroll, until
/// it holds still. An end-anchored list then holds the row there while later
/// sizes land (`ListAnchorState::hold`), where it would keep its last row in
/// view still; a start-anchored one keeps its first laid-out row in place on
/// its own (`LinearLayoutManager` anchors to it).
pub(crate) fn scroll_to_index(node: &GlobalRef, index: usize) {
    let Some(ptr) = list_ptr(node) else { return };
    let horizontal = is_horizontal(node);
    let target = || with_env(|env| index_offset(ptr, first_lanes(env, node.as_obj()), index));
    let Some(mut t) = target() else { return };
    for _ in 0..MAX_SCROLL_STEPS {
        if horizontal {
            scroll_to(node, t, 0.0);
        } else {
            scroll_to(node, 0.0, t);
        }
        let Some(next) = target() else { return };
        if (next - t).abs() < 0.5 {
            break;
        }
        t = next;
    }
    let Some(state) = anchor(AndroidBackend::node_key_of(node)) else { return };
    // Held where it landed, when it leads the viewport: a row the list could
    // not bring to the top (it stopped at its end) is left to the anchor.
    let Some((first, leading, _)) = with_env(|env| first_laid_out(env, node.as_obj())) else { return };
    if first != index {
        return;
    }
    let Some(cbs) = callbacks_of(ptr) else { return };
    let key = runtime_world::untrack(|| (cbs.item_key)(index));
    state.hold(key, leading);
}

/// `VirtualizerHandle::hold_leading`: hold the row showing `key` where it
/// is (`ListAnchorState::hold_in_place`). A start-anchored list has no
/// anchor state and needs none: `LinearLayoutManager` keeps its first
/// laid-out row in place, so a row growing in view already pushes the rows
/// below it down.
pub(crate) fn hold_leading(node: &GlobalRef, key: runtime_shared::primitives::virtualizer::ItemKey) {
    if let Some(state) = anchor(AndroidBackend::node_key_of(node)) {
        state.hold_in_place(key);
    }
}

/// The offset, in dp, that puts item `index`'s row of list `ptr` at its
/// leading edge.
fn index_offset(ptr: jlong, lanes: usize, index: usize) -> Option<f32> {
    let cbs = callbacks_of(ptr)?;
    OFFSETS.with(|o| {
        let mut o = o.borrow_mut();
        let list = o.get_mut(&ptr)?;
        Some(runtime_world::untrack(|| {
            let size = |i: usize| (cbs.item_size)(i);
            let rows = Rows { count: (cbs.item_count)(), lanes, gap: list.gap, start_inset: list.start_inset, size: &size };
            list.starts.index_offset(&rows, index)
        }))
    })
}

/// Current scroll offset in density-independent units: the same space
/// `RustScrollListener` reports and web/iOS/macOS use. Summed from the rows'
/// sizes (`exact_offset`), not `computeVerticalScrollOffset`, whose
/// average-row estimate is wrong once rows differ in size. The cross axis
/// does not scroll and reads 0.
pub(crate) fn scroll_offset(node: &GlobalRef) -> (f32, f32) {
    let Some(ptr) = list_ptr(node) else { return (0.0, 0.0) };
    let horizontal = is_horizontal(node);
    let main = with_env(|env| exact_offset(env, node.as_obj(), ptr)).unwrap_or(0.0);
    if horizontal { (main, 0.0) } else { (0.0, main) }
}

/// Scroll to an absolute offset along the list's axis (the other coordinate
/// is ignored: a list does not scroll across).
///
/// Laid out, the list scrolls by the exact distance with `scrollBy`, which
/// lays out the rows it brings in at once, so a read right after sees the new
/// offset. A measured list's rows can turn out another size than their
/// estimate as they arrive, which moves the target in the content; the loop
/// scrolls again by what is left, until it is there or the list stops (its
/// end). Before the first layout there is nothing to scroll by, and
/// `scrollToPositionWithOffset` places the row holding `y` for that layout.
/// (`View.scrollTo` is not supported by `RecyclerView`.)
pub(crate) fn scroll_to(node: &GlobalRef, x: f32, y: f32) {
    let Some(ptr) = list_ptr(node) else { return };
    let horizontal = is_horizontal(node);
    let target = if horizontal { x } else { y };
    with_env(|env| {
        let view = node.as_obj();
        let d = crate::imp::density_of(env, &view).unwrap_or(1.0);
        let Some(mut current) = exact_offset(env, view, ptr) else {
            let lanes = first_lanes(env, view);
            if let Some((index, leading)) = locate(ptr, lanes, target) {
                let lm = env
                    .call_method(view, "getLayoutManager", "()Landroidx/recyclerview/widget/RecyclerView$LayoutManager;", &[])
                    .and_then(|v| v.l())
                    .expect("a list's layout manager");
                env.call_method(
                    &lm,
                    "scrollToPositionWithOffset",
                    "(II)V",
                    &[JValue::Int(index as i32), JValue::Int((leading * d).round() as i32)],
                )
                .expect("scrollToPositionWithOffset");
            }
            return;
        };
        // Within half a device pixel is there.
        for _ in 0..MAX_SCROLL_STEPS {
            let px = ((target - current) * d).round() as i32;
            if px == 0 {
                break;
            }
            let (dx, dy) = if horizontal { (px, 0) } else { (0, px) };
            env.call_method(view, "scrollBy", "(II)V", &[JValue::Int(dx), JValue::Int(dy)]).expect("scrollBy");
            let Some(now) = exact_offset(env, view, ptr) else { break };
            if (now - current).abs() * d < 0.5 {
                // It did not move: the list's end (or start).
                break;
            }
            current = now;
        }
    });
}

/// `scroll_to`'s corrections for rows that measured differently than their
/// estimate. Each step brings the remaining rows' sizes in, so the second
/// one usually lands; the bound keeps a list whose rows keep changing from
/// spinning.
const MAX_SCROLL_STEPS: usize = 4;

/// The callbacks pointer of the list `node`, if it is a live list.
fn list_ptr(node: &GlobalRef) -> Option<jlong> {
    LIST_CALLBACKS.with(|l| l.borrow().get(&AndroidBackend::node_key_of(node)).copied())
}

/// Whether the list scrolls horizontally, from its layout manager.
fn is_horizontal(node: &GlobalRef) -> bool {
    with_env(|env| {
        let lm = env
            .call_method(node.as_obj(), "getLayoutManager", "()Landroidx/recyclerview/widget/RecyclerView$LayoutManager;", &[])
            .and_then(|v| v.l())
            .expect("a list's layout manager");
        env.call_method(&lm, "canScrollHorizontally", "()Z", &[]).and_then(|v| v.z()).unwrap_or(false)
    })
}

/// The live span count of the list's layout manager (1 for a list).
fn first_lanes(env: &mut jni::JNIEnv, rv: &jni::objects::JObject) -> usize {
    let class = env.find_class("io/idealyst/runtime/RustListPosition").expect("RustListPosition class");
    env.call_static_method(class, "lanes", "(Landroidx/recyclerview/widget/RecyclerView;)I", &[JValue::Object(rv)])
        .and_then(|v| v.i())
        .expect("RustListPosition.lanes")
        .max(1) as usize
}

pub(crate) fn data_changed(node: &GlobalRef) {
    if let Some(ptr) = list_ptr(node) {
        invalidate_offsets(ptr);
    }
    // Fetch the RecyclerView's adapter and tell it the data changed.
    // The adapter computes a key diff against its last snapshot and
    // dispatches granular updates so surviving items don't rebind.
    with_env(|env| {
        let adapter = match env.call_method(
            node.as_obj(),
            "getAdapter",
            "()Landroidx/recyclerview/widget/RecyclerView$Adapter;",
            &[],
        ) {
            Ok(v) => v.l().unwrap(),
            Err(_) => return,
        };
        if adapter.is_null() {
            return;
        }
        // `dataChanged()` lives on RustListAdapter, not the base
        // Adapter type — Java dispatch finds it by the runtime class.
        let _ = env.call_method(&adapter, "dataChanged", "()V", &[]);
    });
}
