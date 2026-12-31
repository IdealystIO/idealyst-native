//! `ActivityIndicatorPrim` — indeterminate `android.widget.ProgressBar`.
//!
//! A `ProgressBar` draws its spinner scaled to whatever box it is laid out
//! in, so the size is the Taffy leaf's: the measurer reports
//! [`crate::layout_policy::activity_indicator_measure`] and the drawable follows
//! the frame. Without the measurer the leaf is 0x0 and nothing draws.

use backend_android_core::helpers::{apply_default_layout_params, parse_color};
use crate::imp::{with_env, AndroidBackend};
use runtime_shared::primitives::activity_indicator::ActivityIndicatorSize;
use jni::objects::{GlobalRef, JObject, JValue};

pub(crate) fn create(
    b: &mut AndroidBackend,
    size: ActivityIndicatorSize,
    color: Option<&runtime_shared::Color>,
) -> GlobalRef {
    let node = with_env(|env| {
        let class = env.find_class("io/idealyst/runtime/RustProgressBar").unwrap();
        let local = env
            .new_object(
                &class,
                "(Landroid/content/Context;)V",
                &[JValue::Object(&b.context.as_obj())],
            )
            .unwrap();
        let _ = env.call_method(
            &local,
            "setIndeterminate",
            "(Z)V",
            &[JValue::Bool(1)],
        );
        if color.is_some() {
            set_tint(env, &local, color);
        }
        apply_default_layout_params(env, &local);
        env.new_global_ref(local).unwrap()
    });
    install_measure(b, &node, size);
    node
}

/// Whether `node` is a spinner (a `ProgressBar`).
pub(crate) fn is_spinner(node: &GlobalRef) -> bool {
    with_env(|env| {
        let is = env.is_instance_of(node.as_obj(), "android/widget/ProgressBar").unwrap_or(false);
        let _ = env.exception_clear();
        is
    })
}

/// Paint the spinner in a style's tint, or with `None` clear the tint list
/// so the theme's own accent shows again. `runtime_shared::glyph_tint`
/// decides when.
pub(crate) fn paint_tint(node: &GlobalRef, color: Option<&runtime_shared::Color>) {
    with_env(|env| set_tint(env, node.as_obj(), color));
}

fn set_tint(env: &mut jni::JNIEnv, bar: &JObject, color: Option<&runtime_shared::Color>) {
    let tint = match color.and_then(|c| parse_color(&c.0)) {
        Some(argb) => env
            .call_static_method(
                "android/content/res/ColorStateList",
                "valueOf",
                "(I)Landroid/content/res/ColorStateList;",
                &[JValue::Int(argb)],
            )
            .and_then(|v| v.l())
            .unwrap_or_else(|_| JObject::null()),
        None => JObject::null(),
    };
    let _ = env.call_method(
        bar,
        "setIndeterminateTintList",
        "(Landroid/content/res/ColorStateList;)V",
        &[JValue::Object(&tint)],
    );
    let _ = env.exception_clear();
}

/// A live `size`: the new measurer dirties the leaf, and the drawable scales to
/// the frame the next pass gives it.
pub(crate) fn update_size(b: &mut AndroidBackend, node: &GlobalRef, size: ActivityIndicatorSize) {
    install_measure(b, node, size);
    crate::imp::scheduler::schedule_layout_pass_retry(0);
}

fn install_measure(b: &mut AndroidBackend, node: &GlobalRef, size: ActivityIndicatorSize) {
    let layout = b.layout_for_view(node);
    b.layout.set_measure_fn(
        layout,
        std::rc::Rc::new(move |known, _available| {
            let (width, height) =
                crate::layout_policy::activity_indicator_measure((known.width, known.height), size);
            runtime_layout::Size { width, height }
        }),
    );
}
