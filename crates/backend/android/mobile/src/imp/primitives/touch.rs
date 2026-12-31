//! Raw touch event delivery for the Android backend.
//!
//! Installs a `RustTouchListener` (a Kotlin
//! `View.OnTouchListener`) on the given View, holding the handle of a
//! `TouchCallback` that carries the framework's [`TouchHandler`]. The view
//! owns the holder (`callback_registry`); a new handler frees the one the
//! replaced listener held.
//! Each `MotionEvent` dispatch trampolines into Rust via
//! `nativeInvokeTouch`; see `jni_exports::Java_..._nativeInvokeTouch`.
//!
//! Claim protocol (`caps::InputOps::claim_touch`) calls
//! `requestDisallowInterceptTouchEvent(true)` on the View's parent
//! — Android's canonical "ancestors keep your hands off this
//! gesture" flag. See `docs/native-touch-backends-plan.md` for the
//! design.

use super::super::callbacks::TouchCallback;
use crate::imp::{with_env, AndroidBackend};
use jni::objects::{GlobalRef, JValue};
use jni::sys::jlong;

pub(crate) fn install(_b: &AndroidBackend, node: &GlobalRef, handler: runtime_shared::TouchHandler) {
    with_env(|env| {
        let ptr: jlong = crate::callback_registry::register_named(
            AndroidBackend::node_key_of(node),
            "touch",
            TouchCallback { handler, node: node.clone() },
        );
        let listener_class = env
            .find_class("io/idealyst/runtime/RustTouchListener")
            .expect("RustTouchListener class missing — bundle the kotlin runtime");
        let listener = env
            .new_object(&listener_class, "(J)V", &[JValue::Long(ptr)])
            .expect("failed to construct RustTouchListener");
        env.call_method(
            node.as_obj(),
            "setOnTouchListener",
            "(Landroid/view/View$OnTouchListener;)V",
            &[JValue::Object(&listener)],
        )
        .expect("setOnTouchListener call failed");
        // `RustStateListener` takes the same listener slot, so the slot
        // can't tell hit slop the view owns its press.
        crate::imp::hit_slop::mark_touch_owner(env, node.as_obj());
    });
}

/// Implementation of `caps::InputOps::claim_touch` for Android.
///
/// `requestDisallowInterceptTouchEvent(true)` on the parent
/// propagates up the entire ancestor chain — every
/// `ViewGroup.onInterceptTouchEvent` honors the flag for the
/// remainder of this gesture and lets touches pass through.
/// `ScrollView`, `NestedScrollView`, `RecyclerView`, and custom
/// containers all respect it. The flag resets on the next
/// `ACTION_DOWN`.
///
/// Note: the Kotlin listener already calls this inline whenever a
/// touch returns `claim: true`, so the Rust trait method is a
/// belt-and-suspenders entry point for any future code path that
/// wants to claim from outside a `MotionEvent` dispatch — e.g. the
/// off-stream long-press drag commit (see [`claim_node`]).
pub(crate) fn claim(_b: &AndroidBackend, node: &GlobalRef) {
    claim_node(node);
}

/// The backend-independent body of [`claim`]: cancel ancestor scroll
/// interception for `node`. Split out so a `'static` claim closure (published
/// for the off-stream commit path via `runtime_shared::set_active_touch_claim`)
/// can run it without holding the backend.
pub(crate) fn claim_node(node: &GlobalRef) {
    with_env(|env| {
        let parent = env.call_method(node.as_obj(), "getParent", "()Landroid/view/ViewParent;", &[]);
        let Ok(parent) = parent.and_then(|p| p.l()) else {
            return;
        };
        if parent.is_null() {
            return;
        }
        let _ = env.call_method(
            &parent,
            "requestDisallowInterceptTouchEvent",
            "(Z)V",
            &[JValue::Bool(1)],
        );
    });
}
