//! `PortalOps::save_focus` / `restore_focus` on Android: which view had
//! focus before a navigator opened a surface over a screen, or moved a live
//! screen, and focusing it again.
//!
//! The view is held through a `java.lang.ref.WeakReference`, so it is kept
//! alive by nothing here. `requestFocus` runs a view's focus listeners
//! inside the call (author code, and a style re-apply that borrows the
//! backend the caller holds), so it is made on a later main-loop turn.

use std::any::Any;

use jni::objects::{GlobalRef, JObject, JValue};
use jni::JNIEnv;

use crate::imp::primitives::overlay::window_decor_view;
use crate::imp::{with_env, AndroidBackend};

struct SavedFocus(GlobalRef);

/// `View.findFocus` from the window's decor view (the app root and every
/// overlay are inside it).
fn focused<'a>(env: &mut JNIEnv<'a>, context: &JObject, root: &JObject) -> Option<JObject<'a>> {
    let top = window_decor_view(env, context).or_else(|| env.new_local_ref(root).ok())?;
    let found = env.call_method(&top, "findFocus", "()Landroid/view/View;", &[]).and_then(|v| v.l());
    let _ = env.exception_clear();
    found.ok().filter(|v| !v.is_null())
}

/// The saved view when focus may go back to it: still attached, with focus
/// on nothing, on it, or on a container that only holds focus (the app
/// root's key sink, an overlay trapping focus).
fn target<'a>(
    env: &mut JNIEnv<'a>,
    saved: &SavedFocus,
    context: &JObject,
    root: &JObject,
    containers: &[GlobalRef],
) -> Option<JObject<'a>> {
    let view = env.call_method(saved.0.as_obj(), "get", "()Ljava/lang/Object;", &[]).and_then(|v| v.l());
    let _ = env.exception_clear();
    let view = view.ok().filter(|v| !v.is_null())?;
    let attached = env.call_method(&view, "isAttachedToWindow", "()Z", &[]).and_then(|v| v.z()).unwrap_or(false);
    let _ = env.exception_clear();
    if !attached {
        return None;
    }
    if let Some(current) = focused(env, context, root) {
        let held_for = |env: &mut JNIEnv, other: &JObject| env.is_same_object(&current, other).unwrap_or(false);
        let allowed = held_for(env, &view)
            || held_for(env, root)
            || containers.iter().any(|c| held_for(env, c.as_obj()));
        if !allowed {
            return None;
        }
    }
    Some(view)
}

impl AndroidBackend {
    pub(crate) fn save_focus_impl(&self) -> Option<Box<dyn Any>> {
        with_env(|env| {
            let view = focused(env, self.context.as_obj(), self.root.as_obj())?;
            // The root holds focus when nothing else does.
            if env.is_same_object(&view, self.root.as_obj()).unwrap_or(false) {
                return None;
            }
            let weak = env
                .new_object("java/lang/ref/WeakReference", "(Ljava/lang/Object;)V", &[JValue::Object(&view)])
                .and_then(|weak| env.new_global_ref(weak));
            let _ = env.exception_clear();
            Some(Box::new(SavedFocus(weak.ok()?)) as Box<dyn Any>)
        })
    }

    pub(crate) fn restore_focus_impl(&self, saved: Box<dyn Any>) -> bool {
        let Ok(saved) = saved.downcast::<SavedFocus>() else { return false };
        let (context, root) = (self.context.clone(), self.root.clone());
        let containers: Vec<GlobalRef> = self.portal_overlays();
        let there = with_env(|env| target(env, &saved, context.as_obj(), root.as_obj(), &containers).is_some());
        if !there {
            return false;
        }
        runtime_shared::scheduling::after_ms_detached(0, move || {
            with_env(|env| {
                // Asked again: the user may have moved on since.
                let Some(view) = target(env, &saved, context.as_obj(), root.as_obj(), &containers) else { return };
                let _ = env.call_method(&view, "requestFocus", "()Z", &[]);
                let _ = env.exception_clear();
            });
        });
        true
    }
}
