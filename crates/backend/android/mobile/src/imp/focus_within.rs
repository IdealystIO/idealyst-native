//! `view` / `pressable` `on_focus` (`InputOps::install_focus_handler`):
//! a `RustFocusWithinListener` (Kotlin — see its docs for the window-wide
//! focus observer and the touch-mode gate) per node, holding the handle of
//! a [`FocusWithinSlot`] it reports into through `nativeFocusWithin`.
//!
//! The node owns the slot (`callback_registry`) and frees it when the node
//! is released. The listener can outlive that (a detach reports after a
//! route change dropped the node); its handle then finds nothing and the
//! report is dropped.
//!
//! A staged Kotlin runtime without the class (CLI not reinstalled) throws
//! `NoClassDefFoundError`; the pending exception is cleared and `on_focus`
//! degrades to never firing.

use jni::objects::{GlobalRef, JValue};
use runtime_shared::FocusWithinHandler;

use crate::imp::{with_env, AndroidBackend};

const LISTENER_CLASS: &str = "io/idealyst/runtime/RustFocusWithinListener";

/// What `nativeFocusWithin` derefs.
pub(crate) struct FocusWithinSlot {
    pub(crate) handler: FocusWithinHandler,
}

/// Attach a `RustFocusWithinListener` for `handler` to `node`.
pub(crate) fn install(node: &GlobalRef, handler: FocusWithinHandler) {
    let ptr = crate::callback_registry::register_for(AndroidBackend::node_key_of(node), FocusWithinSlot { handler });
    with_env(|env| {
        let made = env.find_class(LISTENER_CLASS).and_then(|class| {
            env.new_object(
                &class,
                "(JLandroid/view/View;)V",
                &[JValue::Long(ptr), JValue::Object(node.as_obj())],
            )
        });
        // The view keeps the listener alive (its attach-state listeners).
        if made.is_err() {
            let _ = env.exception_clear();
            crate::callback_registry::release(ptr);
        }
    });
}
