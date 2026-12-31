//! Tells `RustPointerEvents.kt` what each view's style says about
//! `pointer_events`. The dispatch decision is made there, per view class; see
//! `crate::pointer_events_policy` for the rule.

use std::cell::RefCell;

use jni::objects::{GlobalRef, JValue};
use runtime_shared::StyleRules;

use crate::hit_slop_policy::{SyncAction, SyncedKeys};
use crate::imp::{with_env, AndroidBackend};
use crate::pointer_events_policy::ExplicitPointerEvents;

const CLASS: &str = "io/idealyst/runtime/RustPointerEvents";

runtime_tls::thread_local! {
    /// Views `RustPointerEvents` holds an explicit value for.
    static KEYS: RefCell<SyncedKeys> = RefCell::new(SyncedKeys::default());
}

/// Record what `style` says on `node`. Called by `apply_style` on every style
/// pass; a style that says nothing drops an earlier value.
pub(crate) fn sync_style(node: &GlobalRef, style: &StyleRules) {
    let code = ExplicitPointerEvents::to_code(style.pointer_events);
    match KEYS.with(|k| k.borrow_mut().note(AndroidBackend::node_key_of(node), code != 0)) {
        SyncAction::Set => set(node, code),
        SyncAction::Clear => set(node, 0),
        SyncAction::Nothing => {}
    }
}

/// `node` is being torn down: remove what was pushed for it.
pub(crate) fn forget(node: &GlobalRef) {
    if KEYS.with(|k| k.borrow_mut().forget(AndroidBackend::node_key_of(node))) {
        set(node, 0);
    }
}

/// A failure (a stale staged runtime without the class) is cleared and
/// ignored: the view then takes touches as if unstyled.
fn set(node: &GlobalRef, code: i32) {
    with_env(|env| {
        let _ = env.call_static_method(
            CLASS,
            "setPointerEvents",
            "(Landroid/view/View;I)V",
            &[JValue::Object(node.as_obj()), JValue::Int(code)],
        );
        let _ = env.exception_clear();
    });
}
