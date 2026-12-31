//! `TogglePrim` — `android.widget.Switch` with a Kotlin-side
//! `RustToggleListener` bridge.

use crate::callback_registry::Pending;
use crate::imp::callbacks::ToggleChangeCallback;
use backend_android_core::helpers::apply_default_layout_params;
use crate::imp::{with_env, AndroidBackend};
use jni::objects::{GlobalRef, JValue};
use jni::sys::jlong;
use std::rc::Rc;

pub(crate) fn create(
    b: &mut AndroidBackend,
    initial_value: bool,
    on_change: Rc<dyn Fn(bool)>,
) -> GlobalRef {
    let node = with_env(|env| {
        let class = env.find_class("io/idealyst/runtime/RustSwitch").unwrap();
        let local = env
            .new_object(
                &class,
                "(Landroid/content/Context;)V",
                &[JValue::Object(&b.context.as_obj())],
            )
            .unwrap();
        // Initial value.
        let _ = env.call_method(
            &local,
            "setChecked",
            "(Z)V",
            &[JValue::Bool(if initial_value { 1 } else { 0 })],
        );
        // Wire the listener.
        let mut pending = Pending::new();
        let ptr: jlong = pending.register(ToggleChangeCallback(on_change));
        let listener_class = env
            .find_class("io/idealyst/runtime/RustToggleListener")
            .unwrap();
        let listener = env
            .new_object(&listener_class, "(J)V", &[JValue::Long(ptr)])
            .unwrap();
        let _ = env.call_method(
            &local,
            "setOnCheckedChangeListener",
            "(Landroid/widget/CompoundButton$OnCheckedChangeListener;)V",
            &[JValue::Object(&listener)],
        );
        // Stash the listener on the Switch's tag so update_value can
        // retrieve it later and flip its `suppress` flag without
        // having to detach + reattach.
        let _ = env.call_method(
            &local,
            "setTag",
            "(Ljava/lang/Object;)V",
            &[JValue::Object(&listener)],
        );
        apply_default_layout_params(env, &local);
        let node = env.new_global_ref(local).unwrap();
        pending.own(AndroidBackend::node_key_of(&node));
        node
    });
    // Install a Taffy `measure_fn` so the flex parent reads the
    // Switch's real Material dimensions (~52dp × 32dp) instead of
    // collapsing it to a 0×0 leaf. Without this the toggle vanishes
    // from layout — the Theme caption above it still renders because
    // the Text has its own measure_fn, but the Switch contributes
    // zero height to the surrounding column and gets clipped /
    // hidden. Same hazard the iOS backend documents for
    // UISwitch/UISlider. The
    // generic widget measurer is shared with Button/Slider (see
    // `primitives::measure`).
    super::measure::install_intrinsic_measure(b, &node);
    node
}

/// Apply a programmatic value to the toggle. Suppresses the
/// `OnCheckedChangeListener` for the duration of the `setChecked`
/// call — without this guard, an runtime-server-driven value update (server
/// emits the authoritative `value` over the wire) would race a
/// recent user tap: `setChecked` fires the listener → listener
/// sends the new value back to the server as an event → server
/// rewrites `is_dark`/etc. and re-emits → loop. The visible
/// symptom is the toggle flipping on its own a few times after a
/// spam-click. We retrieve the listener via the tag set in `create`
/// rather than detach-and-reattach, which would race with other
/// callbacks scheduled on the same JNI thread.
pub(crate) fn update_value(node: &GlobalRef, value: bool) {
    with_env(|env| {
        let tag = env
            .call_method(node.as_obj(), "getTag", "()Ljava/lang/Object;", &[])
            .ok()
            .and_then(|v| v.l().ok());
        if let Some(ref listener) = tag {
            if !listener.is_null() {
                let _ = env.set_field(listener, "suppress", "Z", JValue::Bool(1));
            }
        }
        let _ = env.call_method(
            node.as_obj(),
            "setChecked",
            "(Z)V",
            &[JValue::Bool(if value { 1 } else { 0 })],
        );
        if let Some(ref listener) = tag {
            if !listener.is_null() {
                let _ = env.set_field(listener, "suppress", "Z", JValue::Bool(0));
            }
        }
    });
}
