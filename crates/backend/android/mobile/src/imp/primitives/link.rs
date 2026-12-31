//! `LinkPrim` — clickable container that fires `on_activate`
//! when tapped (the framework wraps push/replace/reset dispatch in
//! there, so the backend doesn't have to care about the nav shape).
//!
//! Implementation: a `FrameLayout` (`RustLinkLayout`) with `setClickable(true)` and a
//! `setOnClickListener` wired to a `RustClickListener` whose
//! `nativePtr` is the handle of a `ClickCallback` the link owns
//! (`callback_registry`). `Host::insert` then
//! attaches the link's child views via the normal view-tree path — no
//! special-casing needed since a link is just a container to realize.

use crate::callback_registry::Pending;
use crate::imp::callbacks::ClickCallback;
use crate::imp::{with_env, AndroidBackend};
use backend_android_core::helpers::apply_default_layout_params;
use jni::objects::{GlobalRef, JValue};
use jni::sys::jlong;

/// `fallback_name` is what TalkBack reads when neither the author nor the
/// link's content names it.
pub(crate) fn create(b: &AndroidBackend, on_activate: std::rc::Rc<dyn Fn()>, fallback_name: &str) -> GlobalRef {
    let node = create_as(b, "io/idealyst/runtime/RustLinkLayout", on_activate);
    with_env(|env| {
        let name = env.new_string(fallback_name).unwrap();
        env.call_method(node.as_obj(), "setFallbackName", "(Ljava/lang/String;)V", &[JValue::Object(&name)])
            .unwrap();
        let _ = env.delete_local_ref(name);
    });
    node
}

/// [`create`] with the container built as `class`, a `FrameLayout` subclass
/// taking `(Context)`. A press-down pressable passes
/// `io/idealyst/runtime/RustPressDownLayout`, which runs the same click
/// listener on the primary pointer's down instead of on the release.
pub(crate) fn create_as(b: &AndroidBackend, class: &str, on_activate: std::rc::Rc<dyn Fn()>) -> GlobalRef {
    with_env(|env| {
        let class = env.find_class(class).unwrap();
        let local = env
            .new_object(
                &class,
                "(Landroid/content/Context;)V",
                &[JValue::Object(&b.context.as_obj())],
            )
            .unwrap();

        // Without `setClickable(true)`, FrameLayout swallows the touch
        // event before any OnClickListener fires.
        let _ = env.call_method(&local, "setClickable", "(Z)V", &[JValue::Bool(1)]);
        // A container for author children: they overhang it unless it
        // states `overflow: hidden` (`crate::overflow_clip_policy`).
        let _ = env.call_static_method(
            "io/idealyst/runtime/RustViewStyle",
            "unclipped",
            "(Landroid/view/ViewGroup;)V",
            &[JValue::Object(&local)],
        );

        let mut pending = Pending::new();
        let ptr: jlong = pending.register(ClickCallback(on_activate));
        let listener_class = env
            .find_class("io/idealyst/runtime/RustClickListener")
            .unwrap();
        let listener = env
            .new_object(&listener_class, "(J)V", &[JValue::Long(ptr)])
            .unwrap();
        let _ = env.call_method(
            &local,
            "setOnClickListener",
            "(Landroid/view/View$OnClickListener;)V",
            &[JValue::Object(&listener)],
        );

        apply_default_layout_params(env, &local);
        let node = env.new_global_ref(local).unwrap();
        pending.own(AndroidBackend::node_key_of(&node));
        node
    })
}
