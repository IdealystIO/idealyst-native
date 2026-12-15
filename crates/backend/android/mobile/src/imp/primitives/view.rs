//! `view` — `android.widget.FrameLayout`. FrameLayout
//! is chosen (over LinearLayout) because the backend drives
//! layout entirely through Taffy: every child gets its position
//! and size written directly onto its `FrameLayout.LayoutParams`
//! (`leftMargin`/`topMargin`/`width`/`height`) by
//! `AndroidBackend::run_layout_pass`. FrameLayout's own
//! `onMeasure`/`onLayout` honor those margins-as-offsets and let
//! children overlap, which is what `Position::Absolute` needs
//! (e.g. the welcome example's dark wash + sun-glare + content
//! layers all stacked over the page).

use crate::imp::{with_env, AndroidBackend};
use jni::objects::{GlobalRef, JValue};

pub(crate) fn create(b: &AndroidBackend) -> GlobalRef {
    with_env(|env| {
        let local = VIEW_FACTORY
            .with(|slot| {
                let method = crate::imp::StaticMethod::cached(
                    env,
                    slot,
                    "io/idealyst/runtime/RustViewFactory",
                    "view",
                    "(Landroid/content/Context;)Landroid/widget/FrameLayout;",
                )?;
                // SAFETY: the argument matches the signature above.
                unsafe { method.call_object(env, &[JValue::Object(b.context.as_obj()).as_jni()]) }
            })
            .expect("RustViewFactory.view failed — bundle the kotlin runtime");
        env.new_global_ref(local).unwrap()
    })
}

runtime_tls::thread_local! {
    /// `RustViewFactory.view`, resolved once: a mounted list creates views
    /// by the hundred.
    static VIEW_FACTORY: std::cell::RefCell<Option<crate::imp::StaticMethod>> =
        std::cell::RefCell::new(None);
}

/// Remove a SPECIFIC child from `parent` (`Host::remove_child`).
///
/// Companion to anchorless reactive regions (`Host::supports_splice`): a
/// `when`/`switch`/`for` region unmounts exactly the nodes it previously
/// inserted before rebuilding, leaving sibling content in place. Detaches
/// the native view (`removeView`) AND the parallel Taffy child link, then
/// `mark_dirty`s the parent so its cached measurement is recomputed.
pub(crate) fn remove_child(b: &mut AndroidBackend, parent: &GlobalRef, child: &GlobalRef) {
    // Symmetric with `insert` / `insert_at`'s portal + detached-root skips.
    // A portal content holder is parented elsewhere (a viewport overlay was
    // added to the decor view; a popup owns its own content view) and a
    // detached window root lives in its own `WindowManager` window — neither
    // is a child of `parent`. `removeView` on a non-child is a silent no-op,
    // but `layout.remove_child(parent, portal)` asks Taffy to remove a node
    // that isn't in `parent`'s child list. Their real teardown runs via the
    // scope-tied `release` / `release_private_layer_window`. Skip here.
    //
    // Bug this prevents: dismissing a `Modal` by tapping its backdrop
    // aborted the app — `if open { Modal }`'s spliced-`when` unmount calls
    // `remove_child(parent, portal)` on the non-child portal, and a panic
    // there crosses the JNI callback boundary → process abort.
    // `LayoutTree::remove_child` is tolerant too, but skipping keeps
    // Android symmetric with `insert`/`insert_at` and avoids the bogus
    // `removeView`.
    if super::overlay::is_portal_node(b, child)
        || b.detached_window_roots
            .contains_key(&AndroidBackend::node_key_of(child))
    {
        return;
    }
    let target = super::scroll_view::inner_for(b, parent).unwrap_or_else(|| parent.clone());
    with_env(|env| {
        jcall!(env, target.as_obj(), "android/view/ViewGroup", "removeView", "(Landroid/view/View;)V", [JValue::Object(&child.as_obj())])
        .ok();
    });
    let parent_layout = b.layout_for_view(&target);
    let child_layout = b.layout_for_view(child);
    b.layout.remove_child(parent_layout, child_layout);
    b.layout.mark_dirty(parent_layout);
}

/// Insert `child` into `parent` at `index` among its current children
/// (`Host::insert_at`). Clamped to the end if `index` exceeds the count.
///
/// Anchorless regions splice their rows at a stable `base_index` so a
/// region with trailing static siblings rebuilds in place. Mirrors
/// `insert`'s portal / detached-root skips + Taffy wiring, but uses the
/// indexed insertion for new children and a temporary detach for moves.
pub(crate) fn insert_at(
    b: &mut AndroidBackend,
    parent: &mut GlobalRef,
    child: GlobalRef,
    index: usize,
) {
    if super::overlay::is_portal_node(b, &child)
        || b.detached_window_roots
            .contains_key(&AndroidBackend::node_key_of(&child))
    {
        return;
    }
    let target = super::scroll_view::inner_for(b, parent).unwrap_or_else(|| parent.clone());
    use crate::splice_policy::{placement, Placement};
    with_env(|env| {
        let group = target.as_obj();
        let view = JValue::Object(child.as_obj());
        let count = env
            .call_method(group, "getChildCount", "()I", &[])
            .unwrap()
            .i()
            .unwrap();
        let old = env
            .call_method(group, "indexOfChild", "(Landroid/view/View;)I", &[view])
            .unwrap()
            .i()
            .unwrap();
        match placement(index, count, old) {
            Placement::Stay => {}
            Placement::Add(idx) => {
                env.call_method(
                    group,
                    "addView",
                    "(Landroid/view/View;I)V",
                    &[view, JValue::Int(idx)],
                )
                .unwrap();
            }
            Placement::Move(idx) => {
                // removeView clears descendant focus. The temporary detach pair
                // keeps the row in the window and must finish in this UI turn.
                let params = env
                    .call_method(
                        child.as_obj(),
                        "getLayoutParams",
                        "()Landroid/view/ViewGroup$LayoutParams;",
                        &[],
                    )
                    .unwrap()
                    .l()
                    .unwrap();
                let params = env.auto_local(params);
                env.call_method(group, "detachViewFromParent", "(I)V", &[JValue::Int(old)])
                    .unwrap();
                env.call_method(
                    group,
                    "attachViewToParent",
                    "(Landroid/view/View;ILandroid/view/ViewGroup$LayoutParams;)V",
                    &[view, JValue::Int(idx), JValue::Object(&params)],
                )
                .unwrap();
                env.call_method(group, "requestLayout", "()V", &[]).unwrap();
                env.call_method(group, "invalidate", "()V", &[]).unwrap();
            }
        }
    });
    // LayoutTree resolves the reference before unlinking independently.
    let parent_layout = b.layout_for_view(&target);
    let child_layout = b.layout_for_view(&child);
    b.layout
        .add_child_at_index(parent_layout, child_layout, index);
    b.layout.mark_dirty(parent_layout);
}

/// Insert `child` into `parent`. Two special cases:
///
/// - If `parent` is a registered ScrollView outer, the addView call
///   is redirected to its inner LinearLayout (the actual multi-child
///   container) — see [`super::scroll_view`] for the rationale.
/// - If `child` is a registered portal content holder, the insert
///   is **skipped**. The portal's content holder is already parented
///   (a viewport overlay was added to the decor view; a popup
///   owns its own content view); attempting
///   `parent.addView(portal_child)` would throw
///   `IllegalStateException("The specified child already has a parent")`.
///   Realize calls `insert(presence_placeholder, portal_node)`
///   for every portal; we filter here.
pub(crate) fn insert(b: &mut AndroidBackend, parent: &mut GlobalRef, child: GlobalRef) {
    if super::overlay::is_portal_node(b, &child) {
        return;
    }
    // Detached window root (screen_recorder private layer): the content
    // view already lives in its own `WindowManager` window. Skip the
    // `addView` reparent — Android would throw "child already has a
    // parent", and reparenting into the captured window would defeat
    // capture exclusion (the whole point of the private layer). The
    // root stays a Taffy root, so its children still lay out inside it.
    if b.detached_window_roots
        .contains_key(&AndroidBackend::node_key_of(&child))
    {
        return;
    }
    let target = super::scroll_view::inner_for(b, parent).unwrap_or_else(|| parent.clone());
    with_env(|env| {
        jcall!(env, target.as_obj(), "android/view/ViewGroup", "addView", "(Landroid/view/View;)V", [JValue::Object(&child.as_obj())])
        .unwrap();
    });
    // Mirror the parent-child link into the Taffy tree so the
    // layout pass on `finish` produces a frame for `child` in the
    // parent's coordinate space. Use the Taffy-tracked parent
    // (which may be the ScrollView's inner LinearLayout when the
    // user-visible parent is a ScrollView outer), and `mark_dirty`
    // the parent so cached measurements are invalidated after the
    // child-set changes.
    let parent_layout = b.layout_for_view(&target);
    let child_layout = b.layout_for_view(&child);
    b.layout.add_child(parent_layout, child_layout);
    b.layout.mark_dirty(parent_layout);
}

/// Remove every child of `node`. If `node` is a registered
/// ScrollView outer, only its inner LinearLayout is cleared (the
/// outer's single child — the inner itself — must remain attached).
pub(crate) fn clear_children(b: &mut AndroidBackend, node: &GlobalRef) {
    let target = super::scroll_view::inner_for(b, node).unwrap_or_else(|| node.clone());
    with_env(|env| {
        env.call_method(target.as_obj(), "removeAllViews", "()V", &[])
            .unwrap();
    });
    let parent_layout = b.layout_for_view(&target);
    let children = b.layout.children_of(parent_layout);
    for c in children {
        b.layout.remove_child(parent_layout, c);
    }
    b.layout.mark_dirty(parent_layout);
}
