//! System Back → the app's `on_back` handlers (`runtime_shared::system_back`).
//!
//! [`SystemBack::install`] constructs the Kotlin `RustSystemBack` for an
//! Activity. This backend calls it from `AndroidBackend::new`, i.e. at
//! attach and before the app tree mounts — so its `OnBackPressedCallback`
//! is registered before any stack presenter's, and the dispatcher (newest
//! first) lets navigators take Back ahead of it. The GPU shell
//! (`host-android-gpu`) installs it the same way from its `attach`: the one
//! implementation of Android's system Back (CLAUDE.md §7a).
//!
//! Its callback is off until [`SystemBack::set_wanted`] turns it on (a
//! handler was registered); a Back it receives comes back through the
//! `nativeDispatch` export (`jni_exports.rs`) to the dispatcher the
//! installing host passed (`system_back_route`). Dropping the handle
//! removes the callback (this backend at `newcore::stop`): the dispatcher
//! must not keep routing Back into an app that is gone.
//!
//! Additive Kotlin: a runtime staged before `RustSystemBack` existed has no
//! such class, and an older one may lack a method. Both clear the JNI
//! exception, log once, and leave Back to the platform rather than failing
//! the boot.

use crate::imp::with_env;
use crate::system_back_route;
use jni::objects::{GlobalRef, JValue};

/// An installed `RustSystemBack`: the Activity's system Back, routed to
/// one host's dispatcher. Dropping it takes the callback off the
/// Activity's dispatcher and stops the route.
pub struct SystemBack {
    obj: GlobalRef,
    claim: u64,
}

impl SystemBack {
    /// Register the Kotlin side on `context`'s Activity, routing each Back
    /// it receives to `dispatch`. `dispatch` runs on the main thread from
    /// the Activity callback, outside every framework-wrapped handler: it
    /// enters the host's mounted world, calls
    /// `runtime_shared::system_back::dispatch`, schedules the host's flush
    /// and returns whether a handler consumed the Back.
    ///
    /// Call before the app tree mounts, so every stack presenter takes
    /// Back first. `None` when the staged runtime has no `RustSystemBack`
    /// (Back is left to the platform).
    pub fn install(context: &GlobalRef, dispatch: fn() -> bool) -> Option<SystemBack> {
        let obj = with_env(|env| {
            let class = match env.find_class("io/idealyst/runtime/RustSystemBack") {
                Ok(c) => c,
                Err(_) => {
                    let _ = env.exception_clear();
                    log::warn!(
                        "RustSystemBack unavailable; on_back handlers will not run. \
                         Rebuild with the current idealyst CLI to pick up the runtime change."
                    );
                    return None;
                }
            };
            let obj = match env.new_object(&class, "(Landroid/content/Context;)V", &[JValue::Object(context.as_obj())]) {
                Ok(o) => o,
                Err(_) => {
                    let _ = env.exception_clear();
                    return None;
                }
            };
            env.new_global_ref(obj).ok()
        })?;
        Some(SystemBack { obj, claim: system_back_route::claim(dispatch) })
    }

    /// `AppEnvOps::set_system_back_wanted`: enable the Kotlin callback
    /// while a handler is registered. Off, Back never reaches Rust and the
    /// system keeps its predictive back-to-home animation.
    pub fn set_wanted(&self, wanted: bool) {
        call_soft(&self.obj, "setWanted", "(Z)V", &[JValue::Bool(wanted.into())]);
    }
}

impl Drop for SystemBack {
    fn drop(&mut self) {
        call_soft(&self.obj, "dispose", "()V", &[]);
        system_back_route::release(self.claim);
    }
}

fn call_soft(obj: &GlobalRef, method: &str, sig: &str, args: &[JValue]) {
    with_env(|env| {
        if env.call_method(obj.as_obj(), method, sig, args).is_err() {
            if env.exception_check().unwrap_or(false) {
                let _ = env.exception_clear();
            }
            log::warn!("RustSystemBack.{method} failed; system Back is left to the platform");
        }
    });
}

impl crate::imp::AndroidBackend {
    /// `AppEnvOps::set_system_back_wanted`.
    pub(crate) fn set_system_back_wanted_impl(&mut self, wanted: bool) {
        if let Some(back) = &self.system_back {
            back.set_wanted(wanted);
        }
    }

    /// Remove the callback from the Activity's dispatcher (`newcore::stop`).
    /// Idempotent.
    pub(crate) fn dispose_system_back(&mut self) {
        self.system_back = None;
    }
}
