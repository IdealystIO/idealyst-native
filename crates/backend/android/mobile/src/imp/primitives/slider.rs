//! `SliderPrim` — `android.widget.SeekBar` with the user's
//! f32 range mapped to an integer progress.

use crate::callback_registry::Pending;
use crate::imp::callbacks::SliderChangeCallback;
use backend_android_core::helpers::apply_default_layout_params;
use crate::imp::{with_env, AndroidBackend};
use jni::objects::{GlobalRef, JValue};
use jni::sys::jlong;
use crate::slider_policy::SliderRange;
use std::cell::Cell;
use std::rc::Rc;

pub(crate) fn create(
    b: &AndroidBackend,
    initial_value: f32,
    range: Rc<Cell<SliderRange>>,
    on_change: Rc<dyn Fn(f32)>,
) -> GlobalRef {
    // SeekBar is the simplest native slider widget. Its progress is an
    // integer in [0, max], so the f32 range is scaled onto it
    // (`SliderRange`) and mapped back in the listener. The framework snaps
    // to `step` in its `on_change` wrapper.
    with_env(|env| {
        let class = env.find_class("io/idealyst/runtime/RustSeekBar").unwrap();
        let local = env
            .new_object(
                &class,
                "(Landroid/content/Context;)V",
                &[JValue::Object(&b.context.as_obj())],
            )
            .unwrap();
        let at = range.get();
        let _ = env.call_method(&local, "setMax", "(I)V", &[JValue::Int(at.resolution)]);
        let _ = env.call_method(&local, "setProgress", "(I)V", &[JValue::Int(at.progress(initial_value))]);
        // Wire the listener via Kotlin trampoline.
        let mut pending = Pending::new();
        let ptr: jlong = pending.register(SliderChangeCallback { on_change, range });
        let listener_class = env
            .find_class("io/idealyst/runtime/RustSliderListener")
            .unwrap();
        let listener = env
            .new_object(&listener_class, "(J)V", &[JValue::Long(ptr)])
            .unwrap();
        let _ = env.call_method(
            &local,
            "setOnSeekBarChangeListener",
            "(Landroid/widget/SeekBar$OnSeekBarChangeListener;)V",
            &[JValue::Object(&listener)],
        );
        apply_default_layout_params(env, &local);
        let node = env.new_global_ref(local).unwrap();
        pending.own(AndroidBackend::node_key_of(&node));
        node
    })
}

fn set_int(node: &GlobalRef, method: &str, value: i32) {
    with_env(|env| {
        let _ = env.call_method(node.as_obj(), method, "(I)V", &[JValue::Int(value)]);
        let _ = env.exception_clear();
    });
}

/// Show `progress`. The listener ignores it (`fromUser = false`).
pub(crate) fn update_value(node: &GlobalRef, progress: i32) {
    set_int(node, "setProgress", progress);
}

/// A live range: the number of integer steps it maps onto.
pub(crate) fn set_resolution(node: &GlobalRef, resolution: i32) {
    set_int(node, "setMax", resolution);
}
