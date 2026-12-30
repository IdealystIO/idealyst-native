//! Hit slop on Android: a press that lands just past a control's box goes to
//! the control (`StyleRules::hit_slop_*`, `min_hit_size`).
//!
//! The rules are `runtime_shared::touch::hit_slop::resolve`, run over this
//! backend's facts by `crate::hit_slop_policy`. This module is the JNI half:
//! it feeds `RustHitSlop.kt` what the style says, and answers its one
//! question per press by asking it back about the view tree. Read the Kotlin
//! object's docs for the whole flow; the points that matter here:
//!
//! - **Style in, plain numbers.** [`sync_style`] runs in `apply_style` and
//!   resolves the style's tokens there (a reactive read), then pushes plain
//!   dp numbers to Kotlin. The press path only reads them. Kotlin keeps them
//!   in a weak map keyed by view identity, so this module holds no JNI
//!   reference: a view that dies takes its numbers with it, and an address
//!   the allocator reuses can't inherit them. What Rust remembers is only
//!   which keys have something pushed ([`SyncedKeys`]), so a style pass that
//!   asks for nothing costs a set lookup and a teardown clears exactly that.
//! - **One call per press.** Kotlin asks [`resolve`] on a primary pointer's
//!   down when it holds at least one view, never on a move. While it runs,
//!   `RustHitSlop.walk`, `candidates` and `ancestors` are called back on the
//!   same thread. Views cross as small integers, so no local reference
//!   outlives a call; each returned array is read and released at once, which
//!   keeps a screen with many registered views inside the local-reference
//!   limit.
//! - **Main thread.** Every entry point runs on the UI thread, from the
//!   window callback or the style pass; the registry is a thread-local.
//! - **Failure leaves the press on the box.** A Kotlin exception, a missing
//!   class (a stale staged runtime) or a bad answer clears the pending
//!   exception and reads as "no slop". A Rust panic is handled by the
//!   caller (`jni_exports.rs`), the same crash-loud way as its neighbours.

use std::cell::RefCell;

use jni::objects::{GlobalRef, JClass, JFloatArray, JIntArray, JObject, JValue};
use jni::sys::{jfloat, jfloatArray, jint};
use jni::JNIEnv;
use runtime_shared::touch::hit_slop::HitSlop;
use runtime_shared::{StyleRules, TouchPoint};

use crate::hit_slop_policy::{
    event_allows_slop, resolve_press, Ancestor, Density, ExplicitPointerEvents, RawCandidate, SyncAction,
    SyncedKeys, TreeSource, ViewFacts, WalkEntry,
};
use crate::imp::{with_env, AndroidBackend};

const CLASS: &str = "io/idealyst/runtime/RustHitSlop";

runtime_tls::thread_local! {
    /// Views `RustHitSlop` holds slop numbers for.
    static SLOP_KEYS: RefCell<SyncedKeys> = RefCell::new(SyncedKeys::default());
    /// Views `RustHitSlop` holds an explicit `pointer_events` for.
    static POINTER_EVENTS_KEYS: RefCell<SyncedKeys> = RefCell::new(SyncedKeys::default());
}

/// Record what `style` asks for on `node`. Called by `apply_style` on every
/// style pass; a style that asks for nothing drops an earlier push.
///
/// `pointer_events` goes along because this backend does not act on it
/// anywhere else: the slop walk skips a view whose own or inherited value is
/// `None`, so an always-mounted click-through overlay doesn't count as the
/// layer (`crate::hit_slop_policy`).
pub(crate) fn sync_style(node: &GlobalRef, style: &StyleRules) {
    let key = AndroidBackend::node_key_of(node);
    let slop = HitSlop::of(style);
    let pointer_events = ExplicitPointerEvents::to_code(style.pointer_events);
    let slop_action = SLOP_KEYS.with(|k| k.borrow_mut().note(key, slop.is_some()));
    let events_action = POINTER_EVENTS_KEYS.with(|k| k.borrow_mut().note(key, pointer_events != 0));
    if slop_action == SyncAction::Nothing && events_action == SyncAction::Nothing {
        return;
    }
    with_env(|env| {
        match (slop_action, slop) {
            (SyncAction::Set, Some(s)) => call_void(
                env,
                "setSlop",
                "(Landroid/view/View;FFFFF)V",
                &[
                    JValue::Object(node.as_obj()),
                    JValue::Float(s.top),
                    JValue::Float(s.right),
                    JValue::Float(s.bottom),
                    JValue::Float(s.left),
                    JValue::Float(s.min_size),
                ],
            ),
            (SyncAction::Clear, _) => clear_slop(env, node),
            _ => {}
        }
        match events_action {
            SyncAction::Set => set_pointer_events(env, node, pointer_events),
            SyncAction::Clear => set_pointer_events(env, node, 0),
            SyncAction::Nothing => {}
        }
    });
}

/// `node` is being torn down: remove what was pushed for it.
pub(crate) fn forget(node: &GlobalRef) {
    let key = AndroidBackend::node_key_of(node);
    let had_slop = SLOP_KEYS.with(|k| k.borrow_mut().forget(key));
    let had_events = POINTER_EVENTS_KEYS.with(|k| k.borrow_mut().forget(key));
    if !had_slop && !had_events {
        return;
    }
    with_env(|env| {
        if had_slop {
            clear_slop(env, node);
        }
        if had_events {
            set_pointer_events(env, node, 0);
        }
    });
}

/// `node` was given a `RustTouchListener`: it owns the press. The listener
/// slot can't say so (`RustStateListener` shares it).
pub(crate) fn mark_touch_owner(env: &mut JNIEnv, node: &JObject) {
    call_void(env, "markTouchOwner", "(Landroid/view/View;)V", &[JValue::Object(node)]);
}

/// `node` is a host view that fills the window without being a hit target
/// (a portal container).
pub(crate) fn mark_passive(env: &mut JNIEnv, node: &JObject) {
    call_void(env, "markPassive", "(Landroid/view/View;)V", &[JValue::Object(node)]);
}

/// A tap on `node` or anything in it keeps the keyboard up
/// (`crate::keyboard_dismiss_policy`).
pub(crate) fn mark_keeps_keyboard(env: &mut JNIEnv, node: &JObject) {
    call_void(env, "markKeepsKeyboard", "(Landroid/view/View;)V", &[JValue::Object(node)]);
}

/// `node` is a pressable that only swallows taps (a dialog surface, a
/// backdrop's hit area): a tap on it dismisses the keyboard
/// (`crate::keyboard_dismiss_policy`).
pub(crate) fn mark_surface(env: &mut JNIEnv, node: &JObject) {
    call_void(env, "markSurface", "(Landroid/view/View;)V", &[JValue::Object(node)]);
}

fn clear_slop(env: &mut JNIEnv, node: &GlobalRef) {
    call_void(env, "clearSlop", "(Landroid/view/View;)V", &[JValue::Object(node.as_obj())]);
}

fn set_pointer_events(env: &mut JNIEnv, node: &GlobalRef, code: i32) {
    call_void(env, "setPointerEvents", "(Landroid/view/View;I)V", &[JValue::Object(node.as_obj()), JValue::Int(code)]);
}

/// A static `RustHitSlop` call whose failure (a stale runtime without the
/// class) is cleared and ignored: the press then lands on the box.
fn call_void(env: &mut JNIEnv, name: &str, sig: &str, args: &[JValue]) {
    let _ = env.call_static_method(CLASS, name, sig, args);
    let _ = env.exception_clear();
}

// ---- One resolution --------------------------------------------------------

/// `RustHitSlop.walk`'s array: four ints per view.
fn walk_entries(ints: &[i32]) -> Vec<WalkEntry> {
    ints.chunks_exact(4)
        .map(|c| WalkEntry {
            node: c[0],
            depth: c[1],
            facts: ViewFacts(c[2] as u32),
            pointer_events: ExplicitPointerEvents::from_code(c[3]),
        })
        .collect()
}

/// A walk Kotlin passed in (`RustKeyboardDismiss`).
pub(crate) fn read_walk(env: &JNIEnv, array: &JIntArray) -> Vec<WalkEntry> {
    let len = env.get_array_length(array).unwrap_or(0).max(0) as usize;
    let mut ints = vec![0; len];
    if env.get_int_array_region(array, 0, &mut ints).is_err() {
        let _ = env.exception_clear();
        ints.clear();
    }
    walk_entries(&ints)
}

/// The Kotlin view tree, as `RustHitSlop` answers for it during one
/// [`resolve`]. Kotlin speaks window px; the policy speaks dp.
struct JniSource<'l> {
    env: RefCell<JNIEnv<'l>>,
    class: JClass<'l>,
    density: Density,
}

impl JniSource<'_> {
    fn ints(&self, name: &str, sig: &str, args: &[JValue]) -> Vec<i32> {
        let mut env = self.env.borrow_mut();
        let Ok(obj) = env.call_static_method(&self.class, name, sig, args).and_then(|v| v.l()) else {
            let _ = env.exception_clear();
            return Vec::new();
        };
        if obj.is_null() {
            return Vec::new();
        }
        let array = JIntArray::from(obj);
        let len = env.get_array_length(&array).unwrap_or(0).max(0) as usize;
        let mut out = vec![0; len];
        if env.get_int_array_region(&array, 0, &mut out).is_err() {
            let _ = env.exception_clear();
            out.clear();
        }
        let _ = env.delete_local_ref(array);
        out
    }

    fn floats(&self, name: &str, sig: &str, args: &[JValue]) -> Vec<f32> {
        let mut env = self.env.borrow_mut();
        let Ok(obj) = env.call_static_method(&self.class, name, sig, args).and_then(|v| v.l()) else {
            let _ = env.exception_clear();
            return Vec::new();
        };
        if obj.is_null() {
            return Vec::new();
        }
        let array = JFloatArray::from(obj);
        let len = env.get_array_length(&array).unwrap_or(0).max(0) as usize;
        let mut out = vec![0.0; len];
        if env.get_float_array_region(&array, 0, &mut out).is_err() {
            let _ = env.exception_clear();
            out.clear();
        }
        let _ = env.delete_local_ref(array);
        out
    }

    fn px(&self, p: TouchPoint) -> [JValue<'static, 'static>; 2] {
        [JValue::Float(self.density.dp_to_px(p.x)), JValue::Float(self.density.dp_to_px(p.y))]
    }
}

impl TreeSource for &JniSource<'_> {
    fn walk(&self, p: TouchPoint) -> Vec<WalkEntry> {
        walk_entries(&self.ints("walk", "(FF)[I", &self.px(p)))
    }

    fn candidates(&self, p: TouchPoint, max_reach: f32) -> Vec<RawCandidate> {
        let [x, y] = self.px(p);
        let args = [x, y, JValue::Float(self.density.dp_to_px(max_reach))];
        self.floats("candidates", "(FFF)[F", &args)
            .chunks_exact(11)
            .map(|c| RawCandidate {
                node: c[0] as i32,
                facts: ViewFacts(c[1] as u32),
                own: self.density.rect_to_dp(c[2], c[3], c[4], c[5]),
                slop: HitSlop { top: c[6], right: c[7], bottom: c[8], left: c[9], min_size: c[10] },
            })
            .collect()
    }

    fn ancestors(&self, node: i32) -> Vec<Ancestor> {
        self.floats("ancestors", "(I)[F", &[JValue::Int(node)])
            .chunks_exact(6)
            .map(|c| Ancestor {
                node: c[0] as i32,
                facts: ViewFacts(c[1] as u32),
                rect: self.density.rect_to_dp(c[2], c[3], c[4], c[5]),
            })
            .collect()
    }
}

/// `RustHitSlop.nativeResolve`: where the press that begins at the window
/// point (`x`, `y`) in px goes. The array handed back is what Kotlin
/// remaps the pointer with, in window px: x and y to add, the tap area's
/// left, top, right and bottom, then the view's own. `null` when the
/// ordinary hit test decides.
pub(crate) fn resolve<'l>(
    env: JNIEnv<'l>,
    class: JClass<'l>,
    x: jfloat,
    y: jfloat,
    density: jfloat,
    tool_type: jint,
    button_state: jint,
) -> jfloatArray {
    if !event_allows_slop(tool_type, button_state) {
        return std::ptr::null_mut();
    }
    let density = Density::new(density);
    let source = JniSource { env: RefCell::new(env), class, density };
    let touch = TouchPoint::new(density.px_to_dp(x), density.px_to_dp(y));
    let Some(shift) = resolve_press(&source, touch) else {
        return std::ptr::null_mut();
    };
    let px = |dp: f32| density.dp_to_px(dp);
    let answer = [
        px(shift.dx),
        px(shift.dy),
        px(shift.tap.x),
        px(shift.tap.y),
        px(shift.tap.x + shift.tap.width),
        px(shift.tap.y + shift.tap.height),
        px(shift.own.x),
        px(shift.own.y),
        px(shift.own.x + shift.own.width),
        px(shift.own.y + shift.own.height),
        // Axes an ancestor can scroll: the plain shift holds there.
        f32::from(u8::from(shift.free_x)),
        f32::from(u8::from(shift.free_y)),
    ];
    let env = source.env.borrow();
    let Ok(array) = env.new_float_array(answer.len() as i32) else {
        let _ = env.exception_clear();
        return std::ptr::null_mut();
    };
    if env.set_float_array_region(&array, 0, &answer).is_err() {
        let _ = env.exception_clear();
        return std::ptr::null_mut();
    }
    array.into_raw()
}
