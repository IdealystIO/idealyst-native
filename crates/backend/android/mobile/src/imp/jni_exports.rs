//! `#[no_mangle]` JNI trampolines — one per Kotlin runtime class.
//! Each export downcasts its `jlong` pointer back to a leaked
//! callback box and invokes the inner closure, wrapped in
//! `catch_unwind` because Rust panics across the FFI boundary are UB.
//!
//! Project policy is crash-loud: when the inner closure panics, the
//! trampoline logs the panic message via `log::error!` (which hits
//! logcat under tag `idealyst`) and then `std::process::abort()`s.
//! Surviving past a user-handler panic leaves the reactive tree in
//! a half-mutated state \u{2014} better to die loudly so the bug is
//! actually noticed instead of producing weird downstream behavior.
//! Use [`run_void_callback`] for the common void-callback shape;
//! value-returning trampolines that need a fallback on panic (e.g.
//! key event handlers that pass-through on failure) keep their own
//! `catch_unwind` and DO NOT abort \u{2014} they document the trade-off
//! locally.

use super::callbacks::{
    ClickCallback, HeaderButtonCallback, KeyDownCallback, KeyboardSinkCallback, OverlayDismissCallback,
    PointerSinkCallback,
    SelectionCallback, SliderChangeCallback, StateCallback, TextChangeCallback, ToggleChangeCallback, TouchCallback,
};
use jni::objects::{JClass, JObject, JValue};
use jni::sys::{jboolean, jfloat, jfloatArray, jint, jlong};
use jni::JNIEnv;

/// Crash-loud wrapper for void JNI callbacks: run `f` inside
/// `catch_unwind` so a panic doesn't unwind into the JVM (UB on the
/// `extern "system"` boundary), log the panic message under
/// `idealyst` so it lands in `logcat`, then abort the process.
///
/// `label` shows up in the error line and the crash report so a
/// triage can identify which JNI export tripped \u{2014} keep it short
/// and stable (e.g. `"click"`, `"text-change"`).
fn run_void_callback(label: &'static str, f: impl FnOnce() + std::panic::UnwindSafe) {
    let result = std::panic::catch_unwind(f);
    if let Err(payload) = result {
        log_then_abort(label, &payload);
    }
}

/// Returning-value variant of [`run_void_callback`]: the user-supplied
/// closure produces an `R`. Crash-loud policy still applies \u{2014} a
/// panic logs the location and aborts the process, never substitutes
/// a "graceful" default value. Substituting on panic hides real bugs:
/// a touch handler that silently returns IGNORED, or a virtualizer
/// row that silently disappears, produces weird downstream behavior
/// that's harder to diagnose than a crash.
fn run_returning_callback<R>(
    label: &'static str,
    f: impl FnOnce() -> R + std::panic::UnwindSafe,
) -> R {
    match std::panic::catch_unwind(f) {
        Ok(r) => r,
        Err(payload) => {
            log_then_abort(label, &payload);
        }
    }
}

/// Shared payload-to-string + abort path. Returns `!` so callers can
/// use it directly in match arms that yield an `R`.
fn log_then_abort(label: &'static str, payload: &Box<dyn std::any::Any + Send>) -> ! {
    let msg = if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else if let Some(s) = payload.downcast_ref::<&'static str>() {
        (*s).to_string()
    } else {
        "<non-string panic payload>".to_string()
    };
    log::error!("[jni::{}] callback panicked: {}", label, msg);
    std::process::abort();
}

// ---------------------------------------------------------------------------
// Click listener
// ---------------------------------------------------------------------------

/// `RustClickListener.onClick` calls `nativeInvoke(nativePtr)`, which
/// dispatches here.
///
/// # Safety
///
/// `ptr` must have been produced by `Box::into_raw` on a
/// `Box<ClickCallback>` in `create_button` and must still be live.
/// The pointer is *not* freed here — it stays valid for as long as
/// the listener object is alive.
#[no_mangle]
pub unsafe extern "system" fn Java_io_idealyst_runtime_RustClickListener_nativeInvoke(
    _env: JNIEnv,
    // Instance method on RustClickListener; second JNI arg is `this`.
    // We don't need it — `ptr` carries everything.
    _this: JObject,
    ptr: jlong,
) {
    if ptr == 0 {
        return;
    }
    let cb = &*(ptr as *const ClickCallback);
    run_void_callback("click", std::panic::AssertUnwindSafe(|| (cb.0)()));
}

/// `RustActionBarHelper.nativeInvoke` dispatches the home-button
/// (`header_left`) press into Rust. Same shape as the click listener
/// trampoline, distinct type so signatures don't blur at the Rust
/// callsite. The JVM signature is a *static* method (no `this`).
///
/// # Safety
///
/// `ptr` must have been produced by `Box::into_raw` on a
/// `Box<HeaderButtonCallback>` by the SDK that built the toolbar, and
/// must still be live.
#[no_mangle]
pub unsafe extern "system" fn Java_io_idealyst_runtime_RustActionBarHelper_nativeInvoke(
    _env: JNIEnv,
    // Static method on `RustActionBarHelper`'s companion object — the
    // second JNI arg is the `Class` ref, not an instance.
    _class: JObject,
    ptr: jlong,
) {
    if ptr == 0 {
        return;
    }
    let cb = &*(ptr as *const HeaderButtonCallback);
    run_void_callback("header-button", std::panic::AssertUnwindSafe(|| (cb.0)()));
}

/// Free a leaked `ClickCallback`. Currently unused (see lifetime
/// note on `ClickCallback`); exposed so the Kotlin side can call it
/// from `RustClickListener.finalize()` once we wire that.
#[no_mangle]
pub unsafe extern "system" fn Java_io_idealyst_runtime_RustClickListener_nativeDrop(
    _env: JNIEnv,
    _this: JObject,
    ptr: jlong,
) {
    if ptr != 0 {
        drop(Box::from_raw(ptr as *mut ClickCallback));
    }
}

// ---------------------------------------------------------------------------
// State listener (touch / focus)
// ---------------------------------------------------------------------------

/// `RustStateListener` forwards touch and focus events here. `bit` is
/// the integer value of the `StateBits` flag to flip (matches
/// `StateBits::PRESSED.0` etc.); `on` is the new value of that bit
/// (1 for entering the state, 0 for leaving).
///
/// # Safety
///
/// `ptr` must have been produced by `Box::into_raw` on a
/// `Box<StateCallback>` in `attach_states` and must still be live.
/// The pointer is *never* freed; `on_node_unstyled` blanks the inner
/// closure instead (see `StateCallback` doc).
#[no_mangle]
pub unsafe extern "system" fn Java_io_idealyst_runtime_RustStateListener_nativeStateEvent(
    _env: JNIEnv,
    _this: JObject,
    ptr: jlong,
    bit: jint,
    on: jint,
) {
    if ptr == 0 {
        return;
    }
    let cb = &*(ptr as *const StateCallback);
    let bit = runtime_shared::StateBits(bit as u8);
    let on = on != 0;
    // Clone the inner Rc out of the RefCell so we can release the
    // borrow before invoking — the callback flips a Signal which
    // might (transitively) re-enter Rust code that also reads
    // backend state. Holding the borrow across the call would risk a
    // re-entrant borrow_mut.
    let maybe_cb = cb.inner.borrow().clone();
    if let Some(setter) = maybe_cb {
        run_void_callback("state", std::panic::AssertUnwindSafe(|| setter(bit, on)));
    }
}

// ---------------------------------------------------------------------------
// Held press (press-down pressable)
// ---------------------------------------------------------------------------

/// `RustPressDownLayout.reportHeld`: one step of the press a press-down
/// pressable fired for and still holds — a move, the lift, or a cancel —
/// as a SCREEN point in physical px. Converted here to viewport dp (the
/// space handle rects are in) and forwarded to
/// `runtime_shared::held_press`, which is how a menu the press opened
/// follows the finger. The flush commits what the listeners wrote: this
/// trampoline is not an author callback that newcore wrapped.
///
/// # Safety
///
/// Called by the JVM on the UI thread with plain values; nothing to uphold.
#[no_mangle]
pub unsafe extern "system" fn Java_io_idealyst_runtime_RustPressDownLayout_nativeHeldPress(
    _env: JNIEnv,
    _this: JObject,
    phase: jint,
    screen_x_px: jfloat,
    screen_y_px: jfloat,
) {
    use runtime_shared::held_press::{report, HeldPressPhase};
    let phase = match phase {
        0 => HeldPressPhase::Moved,
        1 => HeldPressPhase::Released,
        2 => HeldPressPhase::Cancelled,
        // An unknown phase is a Kotlin-side contract violation; drop it.
        _ => return,
    };
    run_void_callback(
        "held-press",
        std::panic::AssertUnwindSafe(|| {
            let Some((x, y)) = crate::imp::view_rect::screen_point_to_viewport(screen_x_px, screen_y_px) else {
                return;
            };
            report(phase, x, y);
            crate::newcore::schedule_flush();
        }),
    );
}

// ---------------------------------------------------------------------------
// Touch listener (raw-touch pipeline)
// ---------------------------------------------------------------------------

/// `RustTouchListener.onTouch` per-pointer dispatch. Receives every
/// field of the framework `TouchEvent` flattened across the JNI
/// boundary and returns a packed response:
///
/// ```text
///   bit 0 = consumed
///   bit 1 = claim
///   bit 2 = observe (only when not consumed)
/// ```
///
/// See [`pack_response`](crate::touch_response_policy::pack_response).
///
/// # Safety
///
/// `ptr` must have been produced by `Box::into_raw` on a
/// `Box<TouchCallback>` from `primitives::touch::install` and must
/// still be live. The pointer is *not* freed here; late touch events
/// can arrive after the View detaches.
#[no_mangle]
pub unsafe extern "system" fn Java_io_idealyst_runtime_RustTouchListener_nativeInvokeTouch(
    _env: JNIEnv,
    _this: JObject,
    ptr: jlong,
    id: jlong,
    phase: jint,
    x: jfloat,
    y: jfloat,
    win_x: jfloat,
    win_y: jfloat,
    timestamp_ns: jlong,
    force: jfloat,
) -> jint {
    if ptr == 0 {
        return 0;
    }
    use runtime_shared::{TouchEvent, TouchId, TouchPhase, TouchPoint};
    let phase = match phase {
        0 => TouchPhase::Began,
        1 => TouchPhase::Moved,
        2 => TouchPhase::Ended,
        3 => TouchPhase::Cancelled,
        // Defensive: an unknown phase from the Kotlin side would be
        // a contract violation. Drop the event silently rather than
        // crash — easier to debug a missing handler call than a
        // SIGABRT from a JNI panic.
        _ => return 0,
    };
    // MotionEvent.getPressure returns 1.0 for non-pressure-sensitive
    // devices when a button is down. Treat that as "no information"
    // to match the iOS / web sentinel-filter behavior. Devices that
    // do report pressure (Surface Pen, 3D-touch-on-some-Android)
    // produce values in (0, 1).
    let force_opt = if force > 0.0 && force < 1.0 {
        Some(force)
    } else {
        None
    };
    let event = TouchEvent {
        id: TouchId(id as u64),
        phase,
        position: TouchPoint::new(x, y),
        window_position: TouchPoint::new(win_x, win_y),
        timestamp_ns: timestamp_ns as u64,
        force: force_opt,
    };
    let cb = &*(ptr as *const TouchCallback);
    let handler_opt = cb.inner.borrow().clone();
    let Some(handler) = handler_opt else {
        return 0;
    };
    // On Began, publish a node-bound claim closure so a recognizer that commits
    // OFF the touch stream (a long-press drag, whose timer fires while the finger
    // is held still) can disable ancestor scroll interception at the moment it
    // commits — before any container's `onInterceptTouchEvent` sees a scroll and
    // steals the gesture. Scoped to this synchronous dispatch (cleared after),
    // mirroring the iOS backend; idempotent with the Kotlin inline claim.
    if matches!(phase, TouchPhase::Began) {
        let node = cb.node.clone();
        runtime_shared::set_active_touch_claim(Some(std::rc::Rc::new(move || {
            crate::imp::primitives::touch::claim_node(&node);
        })));
    }
    // Crash-loud on panic \u{2014} substituting IGNORED would hide a
    // bug in the user's touch handler behind random "lost touches."
    let response = run_returning_callback(
        "touch",
        std::panic::AssertUnwindSafe(|| handler(&event)),
    );
    if matches!(phase, TouchPhase::Began) {
        runtime_shared::set_active_touch_claim(None);
    }
    crate::touch_response_policy::pack_response(response)
}

/// Free a leaked `TouchCallback`. Currently unused (the Kotlin
/// `RustTouchListener.finalize` isn't wired) — exposed for symmetry
/// and future cleanup.
#[no_mangle]
pub unsafe extern "system" fn Java_io_idealyst_runtime_RustTouchListener_nativeDrop(
    _env: JNIEnv,
    _this: JObject,
    ptr: jlong,
) {
    if ptr != 0 {
        drop(Box::from_raw(ptr as *mut TouchCallback));
    }
}

// ---------------------------------------------------------------------------
// TextInput / Toggle / Slider change listeners
// ---------------------------------------------------------------------------

/// `RustLinkListener.activate` dispatch: a link run of a styled text was
/// activated; hands its target to the text's link handler.
#[no_mangle]
pub unsafe extern "system" fn Java_io_idealyst_runtime_RustLinkListener_nativeActivate<'l>(
    mut env: JNIEnv<'l>,
    _this: JObject<'l>,
    ptr: jlong,
    target: jni::objects::JString<'l>,
) {
    if ptr == 0 {
        return;
    }
    let target = env
        .get_string(&target)
        .ok()
        .map(|js| js.to_str().unwrap_or("").to_string())
        .unwrap_or_default();
    let cb = &*(ptr as *const crate::imp::callbacks::LinkCallback);
    run_void_callback("text-link", std::panic::AssertUnwindSafe(|| (cb.0)(&target)));
}

/// `RustTextWatcher.afterTextChanged` dispatch. Hands the new string
/// content to the Rust `on_change` closure.
#[no_mangle]
pub unsafe extern "system" fn Java_io_idealyst_runtime_RustTextWatcher_nativeChanged<'l>(
    mut env: JNIEnv<'l>,
    _this: JObject<'l>,
    ptr: jlong,
    text: jni::objects::JString<'l>,
) {
    if ptr == 0 {
        return;
    }
    let s = env
        .get_string(&text)
        .ok()
        .map(|js| js.to_str().unwrap_or("").to_string())
        .unwrap_or_default();
    let cb = &*(ptr as *const TextChangeCallback);
    run_void_callback("text-change", std::panic::AssertUnwindSafe(|| (cb.0)(s)));
}

/// `RustEditText.onSelectionChanged` dispatch: the field's new selection,
/// UTF-16 offsets as Java counts them. Android reports `-1` for a field
/// with no selection yet; that is no selection to report.
#[no_mangle]
pub unsafe extern "system" fn Java_io_idealyst_runtime_RustEditText_nativeSelectionChanged(
    _env: JNIEnv,
    _this: JObject,
    ptr: jlong,
    start: jint,
    end: jint,
) {
    if ptr == 0 || start < 0 || end < 0 {
        return;
    }
    let cb = &*(ptr as *const SelectionCallback);
    let (a, b) = (start.min(end) as usize, start.max(end) as usize);
    run_void_callback("selection-change", std::panic::AssertUnwindSafe(|| (cb.0)(a, b)));
}

/// `RustEditText.pasteFiles` dispatch: the clip's non-text items (display
/// name or null, MIME type, bytes) and whether it also held text. Runs the
/// field's `on_paste` (`runtime_shared::paste::deliver`) and returns
/// whether the text should still go in.
#[no_mangle]
pub unsafe extern "system" fn Java_io_idealyst_runtime_RustEditText_nativePaste<'l>(
    mut env: JNIEnv<'l>,
    _this: JObject<'l>,
    ptr: jlong,
    names: jni::objects::JObjectArray<'l>,
    mimes: jni::objects::JObjectArray<'l>,
    datas: jni::objects::JObjectArray<'l>,
    has_text: jboolean,
) -> jboolean {
    if ptr == 0 {
        return 1;
    }
    let count = env.get_array_length(&datas).unwrap_or(0);
    let mut items = Vec::with_capacity(count.max(0) as usize);
    for i in 0..count {
        let string_at = |env: &mut JNIEnv<'l>, arr: &jni::objects::JObjectArray<'l>| -> Option<String> {
            let obj = env.get_object_array_element(arr, i).ok()?;
            if obj.is_null() {
                return None;
            }
            let s = jni::objects::JString::from(obj);
            env.get_string(&s).ok().map(|js| js.to_str().unwrap_or("").to_string())
        };
        let name = string_at(&mut env, &names);
        let mime = string_at(&mut env, &mimes).unwrap_or_else(|| "application/octet-stream".into());
        let Ok(data) = env.get_object_array_element(&datas, i) else { continue };
        let bytes = env.convert_byte_array(&jni::objects::JByteArray::from(data)).unwrap_or_default();
        items.push(crate::paste_policy::ClipItem { name, mime, bytes });
    }
    let files = crate::paste_policy::pasted_files(items);
    let cb = &*(ptr as *const crate::imp::callbacks::PasteCallback);
    let insert = run_returning_callback(
        "paste",
        std::panic::AssertUnwindSafe(|| runtime_shared::paste::deliver(&*cb.0, files, has_text != 0)),
    );
    insert as jboolean
}

/// `RustKeyListener.onKey` / `onEditorAction` dispatch. Maps the Android
/// keycode + metaState + unicodeChar, the composing span and the soft
/// keyboard flag into the canonical `KeyEvent` shape
/// documented on `runtime_shared::primitives::key`, invokes the
/// user's handler, and returns `true` for `KeyOutcome::PreventDefault`
/// so the EditText's default action is suppressed.
///
/// The keycode → string mapping uses the [Web `KeyboardEvent.key`
/// spec](https://developer.mozilla.org/en-US/docs/Web/API/UI_Events/Keyboard_event_key_values)
/// as its target vocabulary — same as the iOS and web backends do —
/// so a handler `if ev.key == "Tab"` works identically across all
/// three platforms. The mapping lives in the host-tested
/// [`crate::app_key_policy::key_name`] (shared with the app-level
/// `nativeGlobalKey`).
#[no_mangle]
pub unsafe extern "system" fn Java_io_idealyst_runtime_RustKeyListener_nativeKey(
    _env: JNIEnv,
    _this: JObject,
    ptr: jlong,
    key_code: jint,
    meta_state: jint,
    unicode_char: jint,
    sel_start: jint,
    sel_end: jint,
    composing: jboolean,
    soft: jboolean,
) -> jboolean {
    if ptr == 0 {
        return 0;
    }
    let cb = &*(ptr as *const KeyDownCallback);
    let key = crate::app_key_policy::key_name(key_code, unicode_char, meta_state);
    let m = crate::app_key_policy::Modifiers::from_meta_state(meta_state);
    let event = runtime_shared::primitives::key::KeyEvent {
        key,
        shift: m.shift,
        ctrl: m.ctrl,
        alt: m.alt,
        meta: m.meta,
        selection_start: sel_start.max(0) as usize,
        selection_end: sel_end.max(0) as usize,
        composing: composing != 0,
        source: if soft != 0 {
            runtime_shared::primitives::key::KeySource::SoftKeyboard
        } else {
            runtime_shared::primitives::key::KeySource::Keyboard
        },
    };
    let outcome = run_returning_callback(
        "key-down",
        std::panic::AssertUnwindSafe(|| (cb.0)(&event)),
    );
    match outcome {
        runtime_shared::primitives::key::KeyOutcome::PreventDefault => 1,
        runtime_shared::primitives::key::KeyOutcome::Default => 0,
    }
}

/// App-level key trampoline — the `RustGlobalKeyListener` attached to the root
/// view (see `keyboard::set_keyboard_sink`) calls this for every hardware key
/// press AND release (`up`) the root receives, with Android's auto-repeat flag
/// (`repeatCount > 0`) and the raw scan code for the physical `code`. The
/// integers → `AppKeyEvent` translation is the host-tested
/// [`crate::app_key_policy::app_key_event`]. Returns `true` (consume) for
/// `KeyOutcome::PreventDefault`.
///
/// The JVM-side descriptor is `(JZZIIII)Z`; keep it in step with
/// `RustGlobalKeyListener.kt` — JNI resolves this symbol by NAME only, so a
/// drifted parameter list would not fail to link, it would read garbage.
///
/// # Safety
/// `ptr` must be a live `*const KeyboardSinkCallback` leaked by
/// `keyboard::set_keyboard_sink`; the listener's `detach()` zeroes its copy of
/// the pointer before the box is freed, so no call races a free.
#[no_mangle]
pub unsafe extern "system" fn Java_io_idealyst_runtime_RustGlobalKeyListener_nativeGlobalKey(
    _env: JNIEnv,
    _this: JObject,
    ptr: jlong,
    up: jboolean,
    repeat: jboolean,
    key_code: jint,
    scan_code: jint,
    meta_state: jint,
    unicode_char: jint,
) -> jboolean {
    if ptr == 0 {
        return 0;
    }
    // Clone the sink OUT of the leaked box before calling it: a listener may
    // remove the last app-level listener, which uninstalls the sink
    // (`set_keyboard_sink(None)`) and frees this very box while the call is
    // still on the stack. The clone keeps the closures alive for the call.
    let sink = (*(ptr as *const KeyboardSinkCallback)).0.clone();
    let event = crate::app_key_policy::app_key_event(
        up != 0,
        repeat != 0,
        key_code,
        scan_code,
        meta_state,
        unicode_char,
    );
    let outcome = run_returning_callback(
        "app-key",
        std::panic::AssertUnwindSafe(|| sink.key(&event)),
    );
    match outcome {
        runtime_shared::primitives::key::KeyOutcome::PreventDefault => 1,
        runtime_shared::primitives::key::KeyOutcome::Default => 0,
    }
}

/// App-level key focus loss — `RustGlobalKeyListener` calls this when the
/// window loses focus (another window / the notification shade / app
/// switch) or when focus moves off the root view (a text input or a modal
/// overlay took it). Either way the root stops receiving key events, so
/// the releases of keys still held will never arrive; the sink's
/// dispatcher synthesizes them.
///
/// # Safety
/// Same pointer contract as [`Java_io_idealyst_runtime_RustGlobalKeyListener_nativeGlobalKey`].
#[no_mangle]
pub unsafe extern "system" fn Java_io_idealyst_runtime_RustGlobalKeyListener_nativeKeyFocusLost(
    _env: JNIEnv,
    _this: JObject,
    ptr: jlong,
) {
    if ptr == 0 {
        return;
    }
    let sink = (*(ptr as *const KeyboardSinkCallback)).0.clone();
    run_void_callback("app-key-focus-lost", std::panic::AssertUnwindSafe(|| sink.focus_lost()));
}

/// App-level pointer trampoline — the `RustGlobalPointerListener`'s
/// window-callback wrapper (touch stream + generic motion) and its
/// captured-pointer listener call this for every `MotionEvent` while a
/// pointer sink is installed. The raw fields → `AppPointerEvent`s
/// translation, the finger filter and the consume decision are the
/// host-tested [`crate::app_pointer_policy`]; this only marshals. Returns
/// `true` to consume the event (`PreventDefault` on a `Down`/`Wheel`, or a
/// swallowed press stream).
///
/// JVM descriptor `(JIIIIFFFFIFZZ)Z` — keep in step with
/// `RustGlobalPointerListener.kt` (JNI binds by NAME only).
///
/// # Safety
/// `ptr` must be a live `*const PointerSinkCallback` leaked by
/// `pointer::set_pointer_sink`; the listener's `detach()` zeroes its copy
/// before the box is freed.
#[no_mangle]
pub unsafe extern "system" fn Java_io_idealyst_runtime_RustGlobalPointerListener_nativePointerMotion(
    _env: JNIEnv,
    _this: JObject,
    ptr: jlong,
    action: jint,
    button_state: jint,
    source: jint,
    tool_type: jint,
    x: jfloat,
    y: jfloat,
    vscroll: jfloat,
    hscroll: jfloat,
    meta_state: jint,
    density: jfloat,
    captured: jboolean,
    touch_stream: jboolean,
) -> jboolean {
    if ptr == 0 {
        return 0;
    }
    // Clone the source OUT of the box: a listener may drop the last
    // pointer listener, which uninstalls the sink and frees this box
    // while the call is on the stack.
    let src = (*(ptr as *const PointerSinkCallback)).0.clone();
    let raw = crate::app_pointer_policy::RawMotion {
        action,
        button_state,
        source,
        tool_type,
        x,
        y,
        vscroll,
        hscroll,
        meta_state,
        density,
        captured: captured != 0,
        touch_stream: touch_stream != 0,
    };
    // The tracker borrow is released before any sink call (a sink call can
    // re-enter through a nested platform callback).
    let Some(translation) = src.tracker.borrow_mut().translate(&raw) else {
        return 0;
    };
    let prevented = run_returning_callback(
        "app-pointer",
        std::panic::AssertUnwindSafe(|| {
            let mut prevented = false;
            for event in &translation.events {
                if src.sink.event(event) == runtime_shared::pointer_input::PointerOutcome::PreventDefault {
                    prevented = true;
                }
            }
            prevented
        }),
    );
    let consume = src.tracker.borrow_mut().settle(&raw, &translation, prevented);
    consume as jboolean
}

/// Pointer capture granted / lost (`Window.Callback.onPointerCaptureChanged`,
/// including losses the app didn't ask for) → `PointerSink::lock_changed`.
///
/// # Safety
/// Same pointer contract as [`Java_io_idealyst_runtime_RustGlobalPointerListener_nativePointerMotion`].
#[no_mangle]
pub unsafe extern "system" fn Java_io_idealyst_runtime_RustGlobalPointerListener_nativePointerLockChanged(
    _env: JNIEnv,
    _this: JObject,
    ptr: jlong,
    locked: jboolean,
) {
    if ptr == 0 {
        return;
    }
    let src = (*(ptr as *const PointerSinkCallback)).0.clone();
    run_void_callback(
        "app-pointer-lock",
        std::panic::AssertUnwindSafe(|| src.sink.lock_changed(locked != 0)),
    );
}

/// Window lost input focus → forget held buttons and let the dispatcher
/// synthesize their `Up`s (`PointerSink::focus_lost`).
///
/// # Safety
/// Same pointer contract as [`Java_io_idealyst_runtime_RustGlobalPointerListener_nativePointerMotion`].
#[no_mangle]
pub unsafe extern "system" fn Java_io_idealyst_runtime_RustGlobalPointerListener_nativePointerFocusLost(
    _env: JNIEnv,
    _this: JObject,
    ptr: jlong,
) {
    if ptr == 0 {
        return;
    }
    let src = (*(ptr as *const PointerSinkCallback)).0.clone();
    src.tracker.borrow_mut().reset_buttons();
    run_void_callback("app-pointer-focus-lost", std::panic::AssertUnwindSafe(|| src.sink.focus_lost()));
}

/// `RustAppStateObserver` → `AppStateChange::Focused` (window focus).
#[no_mangle]
pub extern "system" fn Java_io_idealyst_runtime_RustAppStateObserver_nativeAppFocused(
    _env: JNIEnv,
    _this: JObject,
    focused: jboolean,
) {
    run_void_callback("app-state-focused", || {
        crate::newcore::report_app_state(runtime_shared::app_state::AppStateChange::Focused(focused != 0))
    });
}

/// `RustSystemBack` → the app's `on_back` handlers, through the host that
/// installed it (this backend or the GPU shell; `system_back_route`).
/// `true` = consumed; `false` = the Kotlin side performs the platform
/// default.
#[no_mangle]
pub extern "system" fn Java_io_idealyst_runtime_RustSystemBack_nativeDispatch(
    _env: JNIEnv,
    _this: JObject,
) -> jboolean {
    run_returning_callback("system-back", || crate::system_back_route::dispatch() as jboolean)
}

/// `RustAppStateObserver` → `AppStateChange::Visible` (Activity
/// started / stopped).
#[no_mangle]
pub extern "system" fn Java_io_idealyst_runtime_RustAppStateObserver_nativeAppVisible(
    _env: JNIEnv,
    _this: JObject,
    visible: jboolean,
) {
    run_void_callback("app-state-visible", || {
        crate::newcore::report_app_state(runtime_shared::app_state::AppStateChange::Visible(visible != 0))
    });
}

/// `RustAppStateObserver` → `AppStateChange::ReduceMotion` from the raw
/// `ANIMATOR_DURATION_SCALE` (decision in `app_pointer_policy`).
#[no_mangle]
pub extern "system" fn Java_io_idealyst_runtime_RustAppStateObserver_nativeAppAnimatorScale(
    _env: JNIEnv,
    _this: JObject,
    scale: jfloat,
) {
    run_void_callback("app-state-reduce-motion", || {
        crate::newcore::report_app_state(runtime_shared::app_state::AppStateChange::ReduceMotion(
            crate::app_pointer_policy::reduce_motion_from_animator_scale(scale),
        ))
    });
}

/// `RustAppStateObserver` → `AppStateChange::PrimaryPointer` (decision in
/// `app_pointer_policy::primary_pointer`).
#[no_mangle]
pub extern "system" fn Java_io_idealyst_runtime_RustAppStateObserver_nativeAppPointerDevices(
    _env: JNIEnv,
    _this: JObject,
    has_mouse: jboolean,
    has_touchscreen: jboolean,
) {
    run_void_callback("app-state-pointer", || {
        crate::newcore::report_app_state(runtime_shared::app_state::AppStateChange::PrimaryPointer(
            crate::app_pointer_policy::primary_pointer(has_mouse != 0, has_touchscreen != 0),
        ))
    });
}

/// `RustAppStateObserver` → `report_splash_dismissed`: `false` from
/// `attach` (boot, before the root build), `true` right after the root's
/// first draw.
#[no_mangle]
pub extern "system" fn Java_io_idealyst_runtime_RustAppStateObserver_nativeAppSplashDismissed(
    _env: JNIEnv,
    _this: JObject,
    dismissed: jboolean,
) {
    run_void_callback("app-state-splash", || crate::newcore::report_splash_dismissed(dismissed != 0));
}

/// `RustUserActivity.nativeReport` (static — the second JNI arg is the
/// `Class`): the person touched, typed, scrolled or wheeled anywhere in the
/// app. Raw platform callback → report + flush.
#[no_mangle]
pub extern "system" fn Java_io_idealyst_runtime_RustUserActivity_nativeReport(
    _env: JNIEnv,
    _class: JObject,
) {
    run_void_callback("user-activity", crate::newcore::report_user_activity);
}

/// `RustHitSlop.nativeResolve` (static): where the press that begins at a
/// window point goes through hit slop. UI thread, once per primary pointer
/// down while any view asks for slop. A panic aborts like the other
/// trampolines: nothing here runs author code, so one is a bug to see.
#[no_mangle]
pub extern "system" fn Java_io_idealyst_runtime_RustHitSlop_nativeResolve<'l>(
    env: JNIEnv<'l>,
    class: JClass<'l>,
    x: jfloat,
    y: jfloat,
    density: jfloat,
    tool_type: jint,
    button_state: jint,
) -> jfloatArray {
    run_returning_callback(
        "hit-slop",
        std::panic::AssertUnwindSafe(|| {
            crate::imp::hit_slop::resolve(env, class, x, y, density, tool_type, button_state)
        }),
    )
}

/// `RustKeyboardDismiss.nativeTapPressesControl`: whether the press at the
/// walked point goes to a control. `walk` is `RustHitSlop.walk`'s array, four
/// ints per view. An unreadable array reads as blank space.
#[no_mangle]
pub extern "system" fn Java_io_idealyst_runtime_RustKeyboardDismiss_nativeTapPressesControl<'l>(
    env: JNIEnv<'l>,
    _this: JObject<'l>,
    walk: jni::objects::JIntArray<'l>,
) -> jboolean {
    run_returning_callback(
        "keyboard-dismiss",
        std::panic::AssertUnwindSafe(|| {
            let walk = crate::imp::hit_slop::read_walk(&env, &walk);
            crate::keyboard_dismiss_policy::tap_presses_control(&walk) as jboolean
        }),
    )
}

/// Root-view size-change trampoline — the `RustViewportResizeListener`
/// attached to the host root (see
/// `AndroidBackend::install_viewport_resize_listener`) calls this whenever
/// the root's size changes, including the soft keyboard opening AND closing.
/// Schedules a layout pass so the reactive viewport re-mirrors the new size.
/// This is what makes keyboard open/close symmetric: the close otherwise
/// leaves the layout stuck at the shrunk size because nothing else drives a
/// layout pass at that quiet moment (see `viewport_size`'s mirror, which only
/// runs inside `run_layout_pass`).
///
/// No leaked pointer: the listener carries no per-instance state — the layout
/// pass is dispatched through the global `ANDROID_BACKEND_SELF` weak ref, and
/// `schedule_layout_pass_retry` bails gracefully if the backend is gone.
#[no_mangle]
pub unsafe extern "system" fn Java_io_idealyst_runtime_RustViewportResizeListener_nativeViewportResized(
    _env: JNIEnv,
    _this: JObject,
) {
    run_void_callback("viewport-resize", || {
        crate::imp::scheduler::schedule_layout_pass_retry(0);
    });
}

/// `RustKeyboardAvoider.nativeBeginPadding` — a `Padding` avoider starts
/// moving with the IME animation; lays out once and hands Kotlin the views
/// to translate. See `imp::soft_keyboard::begin_padding`.
///
/// Commits the `keyboard_inset()` push first, which otherwise waits for a later
/// looper turn: what author code does about the keyboard (a footer leaving the
/// flow, a counter-offset) must be in the layout this measures, or the views are
/// translated to tops their real layout never reaches. The backend must be free
/// for the flush, whose effects restyle through it.
#[no_mangle]
pub unsafe extern "system" fn Java_io_idealyst_runtime_RustKeyboardAvoider_nativeBeginPadding(
    _env: JNIEnv,
    _this: JObject,
    key: jlong,
    from_dp: jfloat,
    to_dp: jfloat,
) -> jboolean {
    run_returning_callback("keyboard-begin-padding", || {
        let key = key as usize;
        let Some(before) =
            crate::imp::soft_keyboard::with_free_backend(|b| crate::imp::soft_keyboard::padding_snapshot(b, key))
        else {
            return false as jboolean;
        };
        crate::newcore::flush_sync();
        crate::imp::soft_keyboard::with_free_backend(|b| {
            crate::imp::soft_keyboard::begin_padding(b, key, from_dp, to_dp, &before)
        })
        .unwrap_or(false) as jboolean
    })
}

/// `RustKeyboardAvoider.nativeCommitPadding` — apply a `Padding` avoider's
/// keyboard padding and lay out now (unanimated change, or the end of a
/// deferred shrink). Returns false if the backend was busy (Kotlin retries
/// on the next frame).
#[no_mangle]
pub unsafe extern "system" fn Java_io_idealyst_runtime_RustKeyboardAvoider_nativeCommitPadding(
    _env: JNIEnv,
    _this: JObject,
    key: jlong,
    dp: jfloat,
) -> jboolean {
    run_returning_callback("keyboard-commit-padding", || {
        crate::imp::soft_keyboard::with_free_backend(|b| {
            crate::imp::soft_keyboard::commit_padding(b, key as usize, dp)
        })
        .is_some() as jboolean
    })
}

/// `RustKeyboardInsets.nativeKeyboardTarget` — where the IME is heading and
/// how long it takes; feeds author code's `keyboard_inset()`.
#[no_mangle]
pub unsafe extern "system" fn Java_io_idealyst_runtime_RustKeyboardInsets_nativeKeyboardTarget(
    _env: JNIEnv,
    _this: JObject,
    height_dp: jfloat,
    duration_ms: jlong,
) {
    run_void_callback("keyboard-target", || {
        crate::imp::soft_keyboard::on_target(height_dp, duration_ms);
    });
}

/// `RustToggleListener.onCheckedChanged` dispatch.
#[no_mangle]
pub unsafe extern "system" fn Java_io_idealyst_runtime_RustToggleListener_nativeChanged(
    _env: JNIEnv,
    _this: JObject,
    ptr: jlong,
    checked: jint,
) {
    if ptr == 0 {
        return;
    }
    let cb = &*(ptr as *const ToggleChangeCallback);
    let v = checked != 0;
    run_void_callback("toggle-change", std::panic::AssertUnwindSafe(|| (cb.0)(v)));
}

/// `RustSliderListener.onProgressChanged` dispatch. Converts the
/// SeekBar's integer progress back to the user's [min, max] f32 range
/// using the stashed callback metadata.
#[no_mangle]
pub unsafe extern "system" fn Java_io_idealyst_runtime_RustSliderListener_nativeChanged(
    _env: JNIEnv,
    _this: JObject,
    ptr: jlong,
    progress: jint,
) {
    if ptr == 0 {
        return;
    }
    let cb = &*(ptr as *const SliderChangeCallback);
    // Map int progress in [0, resolution] back to f32 [min, max].
    let value = cb.range.get().value(progress);
    let on_change = cb.on_change.clone();
    run_void_callback("slider-change", std::panic::AssertUnwindSafe(|| on_change(value)));
}

// ---------------------------------------------------------------------------
// Overlay dismiss
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Sticky scroll listener
// ---------------------------------------------------------------------------

/// `RustStickyScrollListener.onScrollChange` dispatch. Looks up the
/// matching `StickyScrollEntry` in the backend's sticky registry by
/// the scroll-view key (the JObject raw pointer of the ScrollView's
/// GlobalRef — same key the registry uses) and runs the per-event
/// translate recompute over its sticky children.
///
/// Reaches the backend through the same global-self handle the
/// animation system uses; no-ops cleanly if no backend is installed
/// or it's currently borrowed (the in-flight call will see the new
/// scroll position on the next event).
///
/// Wrapped in `catch_unwind` because Rust panics across the JNI
/// boundary are UB.
#[no_mangle]
pub unsafe extern "system" fn Java_io_idealyst_runtime_RustStickyScrollListener_nativeOnScrollChange(
    _env: JNIEnv,
    _this: JObject,
    scroll_key: jlong,
    scroll_x: jfloat,
    scroll_y: jfloat,
) {
    run_void_callback("scroll", std::panic::AssertUnwindSafe(|| {
        let weak = crate::imp::ANDROID_BACKEND_SELF.with(|s| s.borrow().clone());
        let Some(weak) = weak else { return };
        let Some(rc) = weak.upgrade() else { return };
        // Holding the `RefMut` across the `with_env` block needs an
        // explicit local so the borrow drops on scope exit (not at
        // the end of the outer closure). Without the named binding
        // the `Result` temporary lives past `rc`'s drop and trips
        // E0597.
        let borrow = rc.try_borrow_mut();
        if let Ok(mut b) = borrow {
            crate::imp::with_env(|env| {
                let registry = &mut b.sticky_registry;
                crate::imp::sticky::on_scroll_event(
                    env,
                    registry,
                    scroll_key as usize,
                    scroll_x as f32,
                    scroll_y as f32,
                );
            });
            // Fan out to any user-supplied `on_scroll` callback
            // registered for this scroll view. Cloning the `Rc` lets
            // us drop the backend borrow before calling the closure
            // \u{2014} the closure may write a `Signal` whose
            // subscribers reach into the backend.
            if let Some(cb) = b.scroll_observers.get(&(scroll_key as usize)).cloned() {
                drop(b);
                cb(scroll_x as f32, scroll_y as f32);
            }
        }
    }));
}

/// `RustOverlayDismissListener.onCancel` dispatch. Fires the user's
/// `on_dismiss` closure (if still set). `release_portal` clears the
/// `inner` slot before tearing down the dialog, so framework-driven
/// dismissal doesn't re-fire and feedback-loop the open-state signal.
///
/// # Safety
///
/// `ptr` must point to a live `Box<OverlayDismissCallback>` produced
/// by `create_portal`. Stays valid until `release_portal` (which
/// blanks the inner closure but does NOT free the box — see the doc
/// on `OverlayDismissCallback` for why we leak rather than drop).
#[no_mangle]
pub unsafe extern "system" fn Java_io_idealyst_runtime_RustOverlayDismissListener_nativeDismiss(
    _env: JNIEnv,
    _this: JObject,
    ptr: jlong,
) {
    if ptr == 0 {
        return;
    }
    let cb = &*(ptr as *const OverlayDismissCallback);
    // Clone out of the RefCell so we release the borrow before
    // invoking the user closure — it flips a Signal which may
    // re-enter framework code that also reads backend state.
    let maybe_cb = cb.inner.borrow().clone();
    if let Some(dismiss) = maybe_cb {
        run_void_callback("overlay-dismiss", std::panic::AssertUnwindSafe(|| dismiss()));
    }
}

/// Free a leaked `OverlayDismissCallback`. Currently unwired in the
/// demo (Activity outlives all overlays); exposed so a long-lived
/// app can call this from the Kotlin listener's `finalize()` to
/// release the box.
#[no_mangle]
pub unsafe extern "system" fn Java_io_idealyst_runtime_RustOverlayDismissListener_nativeDrop(
    _env: JNIEnv,
    _this: JObject,
    ptr: jlong,
) {
    if ptr != 0 {
        drop(Box::from_raw(ptr as *mut OverlayDismissCallback));
    }
}

/// `RustModalOverlay.dispatchKeyEvent` dismiss — a modal overlay's
/// Escape (a key nothing inside it consumed) closes it: invoke the
/// user's `on_dismiss` if `inner` is still set, no-op once
/// `release_portal` blanks it.
///
/// # Safety
///
/// `ptr` must point to a live `Box<OverlayDismissCallback>` produced by
/// `create_portal`. Stays valid until `release_portal` (which blanks
/// the inner closure but does NOT free the box).
#[no_mangle]
pub unsafe extern "system" fn Java_io_idealyst_runtime_RustModalOverlay_nativeDismiss(
    _env: JNIEnv,
    _this: JObject,
    ptr: jlong,
) {
    if ptr == 0 {
        return;
    }
    let cb = &*(ptr as *const OverlayDismissCallback);
    // Clone out of the RefCell so we release the borrow before invoking
    // the user closure — it flips a Signal which may re-enter framework
    // code that also reads backend state.
    let maybe_cb = cb.inner.borrow().clone();
    if let Some(dismiss) = maybe_cb {
        run_void_callback("overlay-back-dismiss", std::panic::AssertUnwindSafe(|| dismiss()));
    }
}

/// `RustModalOverlay.dispatchKeyEvent`'s system Back (`KEYCODE_BACK`): the
/// portal's `on_back` if it has one, else its `on_dismiss`. No-op once
/// `release_portal` blanks both.
///
/// # Safety
///
/// As [`Java_io_idealyst_runtime_RustModalOverlay_nativeDismiss`].
#[no_mangle]
pub unsafe extern "system" fn Java_io_idealyst_runtime_RustModalOverlay_nativeBack(
    _env: JNIEnv,
    _this: JObject,
    ptr: jlong,
) {
    if ptr == 0 {
        return;
    }
    let cb = &*(ptr as *const OverlayDismissCallback);
    // Cloned out before the call, as in `nativeDismiss`.
    let back = cb.back.borrow().clone().or_else(|| cb.inner.borrow().clone());
    if let Some(back) = back {
        run_void_callback("overlay-back", std::panic::AssertUnwindSafe(|| back()));
    }
}

// ---------------------------------------------------------------------------
// RustListAdapter (RecyclerView virtualizer)
// ---------------------------------------------------------------------------
//
// The Kotlin adapter calls into Rust for every lifecycle event (item
// count, key, item-changed, mount, release, measured size, drop). All the exports
// share a leaked `VirtualizerCallbacks` pointer; `nativeDrop` is the
// only one that frees the box.

pub(crate) type AndroidVirtCallbacks = runtime_shared::VirtualizerCallbacks<jni::objects::GlobalRef>;

/// Catch panics + downcast the pointer in one place.
unsafe fn with_callbacks<R>(
    ptr: jlong,
    f: impl FnOnce(&AndroidVirtCallbacks) -> R,
) -> Option<R> {
    if ptr == 0 {
        return None;
    }
    let cbs = &*(ptr as *const AndroidVirtCallbacks);
    // Crash-loud on panic. Returning `None` instead would let the
    // adapter silently report 0 items / a missing row / a stale
    // measurement \u{2014} all visually indistinguishable from a real
    // virtualizer edge case, which is exactly the kind of bug we
    // want to fail fast on.
    Some(run_returning_callback(
        "virtualizer",
        std::panic::AssertUnwindSafe(|| f(cbs)),
    ))
}

#[no_mangle]
pub unsafe extern "system" fn Java_io_idealyst_runtime_RustListAdapter_nativeItemCount(
    _env: JNIEnv,
    _this: JObject,
    ptr: jlong,
) -> jint {
    with_callbacks(ptr, |cbs| (cbs.item_count)() as jint).unwrap_or(0)
}

#[no_mangle]
pub unsafe extern "system" fn Java_io_idealyst_runtime_RustListAdapter_nativeItemKey(
    _env: JNIEnv,
    _this: JObject,
    ptr: jlong,
    position: jint,
) -> jlong {
    with_callbacks(ptr, |cbs| (cbs.item_key)(position as usize) as jlong).unwrap_or(0)
}

/// `DiffUtil.areContentsTheSame` for a surviving key: has the item the
/// live row was rendered from changed? `false` when the data has no
/// change detection (`item_changed` is `None`) — the adapter then keeps
/// every survivor bound.
#[no_mangle]
pub unsafe extern "system" fn Java_io_idealyst_runtime_RustListAdapter_nativeItemChanged(
    _env: JNIEnv,
    _this: JObject,
    ptr: jlong,
    position: jint,
) -> jni::sys::jboolean {
    let changed = with_callbacks(ptr, |cbs| {
        cbs.item_changed
            .as_ref()
            .is_some_and(|f| f(position as usize))
    })
    .unwrap_or(false);
    changed as jni::sys::jboolean
}

/// The main-axis size of the item at `position` in dp, or `-1` when its list
/// sizes rows to their content.
#[no_mangle]
pub unsafe extern "system" fn Java_io_idealyst_runtime_RustListAdapter_nativeKnownItemSize(
    _env: JNIEnv,
    _this: JObject,
    ptr: jlong,
    position: jint,
) -> jfloat {
    with_callbacks(ptr, |cbs| {
        if cbs.measure_sizes { -1.0 } else { (cbs.item_size)(position as usize) }
    })
    .unwrap_or(-1.0)
}

/// Build the item subtree and return a `MountResult(view, scopeId)`.
/// Returning a custom Kotlin class from JNI is just a `new_object`
/// against the cached class with the right constructor signature.
#[no_mangle]
pub unsafe extern "system" fn Java_io_idealyst_runtime_RustListAdapter_nativeMountItem<'l>(
    mut env: JNIEnv<'l>,
    _this: JObject<'l>,
    ptr: jlong,
    position: jint,
    horizontal: jni::sys::jboolean,
) -> jni::sys::jobject {
    let Some((view, scope_id, known_main)) = with_callbacks(ptr, |cbs| {
        let (view, scope_id) = (cbs.mount_item)(position as usize);
        let known_main = (!cbs.measure_sizes).then(|| (cbs.item_size)(position as usize));
        (view, scope_id, known_main)
    }) else {
        return std::ptr::null_mut();
    };
    crate::imp::primitives::virtualizer::note_row(&view, ptr, scope_id, horizontal != 0, known_main);
    // Build the MountResult fail-closed: `find_class`/`new_object` can
    // fail (missing class on a stale staged runtime, or a pending JVM
    // exception). Don't `.unwrap()` here — that panics across the JNI
    // boundary (UB). Clear any pending exception and return null so the
    // Kotlin side falls back gracefully, matching the keyboard/a11y
    // exception handling elsewhere in this crate.
    let Ok(class) = env.find_class("io/idealyst/runtime/RustListAdapter$MountResult") else {
        let _ = env.exception_clear();
        return std::ptr::null_mut();
    };
    let result = env.new_object(
        &class,
        "(Landroid/view/View;J)V",
        &[
            JValue::Object(&view.as_obj()),
            JValue::Long(scope_id as jlong),
        ],
    );
    match result {
        Ok(obj) => obj.into_raw(),
        Err(_) => {
            let _ = env.exception_clear();
            std::ptr::null_mut()
        }
    }
}

#[no_mangle]
pub unsafe extern "system" fn Java_io_idealyst_runtime_RustListAdapter_nativeReleaseItem(
    _env: JNIEnv,
    _this: JObject,
    ptr: jlong,
    scope_id: jlong,
) {
    crate::imp::primitives::virtualizer::forget_row(ptr, scope_id as u64);
    let _ = with_callbacks(ptr, |cbs| (cbs.release_item)(scope_id as u64));
}

#[no_mangle]
pub unsafe extern "system" fn Java_io_idealyst_runtime_RustListAdapter_nativeSetMeasuredSize(
    _env: JNIEnv,
    _this: JObject,
    ptr: jlong,
    scope_id: jlong,
    size: f32,
) {
    let _ = with_callbacks(ptr, |cbs| {
        // A known size is the author's; a report must not override it.
        if cbs.measure_sizes {
            (cbs.set_measured_size)(scope_id as u64, size);
            crate::imp::primitives::virtualizer::invalidate_offsets(ptr);
        }
    });
}

/// `RustRowContainer.onMeasure`: the size, in px, of the row `scope_id` of
/// list `ptr` as the layout pass will frame it, packed `width << 32 |
/// height`. `width_px` / `height_px` are the container's exact measure specs,
/// `-1` where the spec is not exact; the row's cross axis must be exact.
/// `-1` when Rust cannot answer (row not realized, the cross extent not
/// exact, the backend busy): the container then measures natively and the
/// next layout pass corrects it.
#[no_mangle]
pub unsafe extern "system" fn Java_io_idealyst_runtime_RustRowContainer_nativeMeasureRow(
    mut env: JNIEnv,
    this: JObject,
    ptr: jlong,
    scope_id: jlong,
    width_px: jint,
    height_px: jint,
) -> jlong {
    let Some((key, row)) = crate::imp::primitives::virtualizer::row_by_scope(ptr, scope_id as u64) else {
        return -1;
    };
    let cross_px = if row.horizontal { height_px } else { width_px };
    if cross_px < 0 {
        return -1;
    }
    let density = crate::imp::density_of(&mut env, &this).unwrap_or(1.0);
    let mut frame = None;
    crate::imp::with_backend_mut(|b| frame = b.measure_list_row(key, &row, cross_px as f32 / density));
    let Some(frame) = frame else { return -1 };
    let (w, h) = crate::layout_policy::list_row_measure(row.horizontal, cross_px, (frame.width, frame.height), density);
    // Record the size now, in the px the container takes (the layout
    // listener reports the same value once the row is laid out). A
    // `scroll_to` that `scrollBy`s through rows reads the offset straight
    // after: rows it bound must already count at their size, not their
    // estimate, or it overshoots and swings between the list's ends.
    let main_px = if row.horizontal { w } else { h };
    let _ = with_callbacks(ptr, |cbs| {
        if cbs.measure_sizes {
            (cbs.set_measured_size)(scope_id as u64, main_px as f32 / density);
            crate::imp::primitives::virtualizer::invalidate_offsets(ptr);
        }
    });
    ((w as i64) << 32) | (h as i64 & 0xffff_ffff)
}

// ---------------------------------------------------------------------------
// RustVirtualGrid (two-axis virtual_grid)
// ---------------------------------------------------------------------------
//
// Both exports take the grid's REGISTRY KEY, not a raw pointer: a
// stale callback after teardown then looks up a missing entry and
// no-ops, where a raw pointer would be a use-after-free.

/// Kotlin reports a scroll (drag, fling, or programmatic). Rust
/// re-windows and forwards the author's `on_scroll`.
#[no_mangle]
pub unsafe extern "system" fn Java_io_idealyst_runtime_RustVirtualGrid_nativeOnScroll(
    _env: JNIEnv,
    _this: JObject,
    ptr: jlong,
    x: f32,
    y: f32,
) {
    crate::imp::with_backend_mut(|b| {
        crate::imp::primitives::virtual_grid::on_scroll(b, ptr as usize, x, y)
    });
    // `with_backend_mut` has returned, so its borrow is gone — one of
    // the seams where queued mounts may run.
    crate::imp::primitives::virtual_grid::drain_pending();
}

/// Kotlin reports a new viewport (first layout, rotation, resize).
/// This is where a grid learns its viewport for the FIRST time —
/// `create_virtual_grid` runs before layout, so without it a freshly
/// mounted grid would sit empty until the user scrolled.
#[no_mangle]
pub unsafe extern "system" fn Java_io_idealyst_runtime_RustVirtualGrid_nativeViewportChanged(
    _env: JNIEnv,
    _this: JObject,
    ptr: jlong,
    width_px: jint,
    height_px: jint,
) {
    crate::imp::with_backend_mut(|b| {
        crate::imp::primitives::virtual_grid::viewport_changed(
            b,
            ptr as usize,
            width_px,
            height_px,
        )
    });
    // The first fill happens here, and it must run outside the borrow
    // above — see `virtual_grid::PENDING`.
    crate::imp::primitives::virtual_grid::drain_pending();
}

// ---------------------------------------------------------------------------
// `RustEndAnchor` (Kotlin): end anchoring and the edge observers of a
// `RecyclerView`, looked up by the list's view key; see
// `list_anchor_policy`. A list released in the meantime finds no state and
// the call does nothing.
// ---------------------------------------------------------------------------

/// The snapshot `RustEndAnchor` sends, in dp. `first` / `last` are NaN when
/// row 0 / the last row is not laid out.
#[allow(clippy::too_many_arguments)]
fn anchor_snapshot(
    env: &mut JNIEnv,
    viewport: jfloat,
    estimated_offset: jfloat,
    keys: &jni::objects::JLongArray,
    starts: &jni::objects::JFloatArray,
    ends: &jni::objects::JFloatArray,
    first: jfloat,
    last: jfloat,
) -> crate::list_anchor_policy::Snapshot {
    let n = env.get_array_length(keys).unwrap_or(0).max(0) as usize;
    let mut k = vec![0i64; n];
    let mut s = vec![0f32; n];
    let mut e = vec![0f32; n];
    let ok = env.get_long_array_region(keys, 0, &mut k).is_ok()
        && env.get_float_array_region(starts, 0, &mut s).is_ok()
        && env.get_float_array_region(ends, 0, &mut e).is_ok();
    if !ok {
        let _ = env.exception_clear();
    }
    crate::list_anchor_policy::Snapshot {
        viewport,
        estimated_offset,
        rows: if ok { (0..n).map(|i| (k[i] as u64, s[i], e[i])).collect() } else { Vec::new() },
        first_start: (!first.is_nan()).then_some(first),
        last_end: (!last.is_nan()).then_some(last),
    }
}

/// Before a layout pass: whether the list is pinned (bring its last row in).
#[no_mangle]
pub unsafe extern "system" fn Java_io_idealyst_runtime_RustEndAnchor_nativePinned(
    _env: JNIEnv,
    _class: jni::objects::JClass,
    key: jlong,
) -> jboolean {
    let pinned = run_returning_callback("anchor", || {
        crate::imp::primitives::virtualizer::anchor(key as usize).is_some_and(|a| a.pinned())
    });
    pinned as jboolean
}

/// After the toolkit's layout pass: `[delta, shift]` in dp (see
/// `list_anchor_policy::Correction`).
#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "system" fn Java_io_idealyst_runtime_RustEndAnchor_nativeLayout(
    mut env: JNIEnv,
    _class: jni::objects::JClass,
    key: jlong,
    viewport: jfloat,
    estimated_offset: jfloat,
    keys: jni::objects::JLongArray,
    starts: jni::objects::JFloatArray,
    ends: jni::objects::JFloatArray,
    first: jfloat,
    last: jfloat,
) -> jfloatArray {
    let snapshot = anchor_snapshot(&mut env, viewport, estimated_offset, &keys, &starts, &ends, first, last);
    let correction = run_returning_callback("anchor", std::panic::AssertUnwindSafe(|| {
        crate::imp::primitives::virtualizer::anchor(key as usize)
            .map(|a| a.layout(&snapshot))
            .unwrap_or_default()
    }));
    match env.new_float_array(2) {
        Ok(arr) => {
            let _ = env.set_float_array_region(&arr, 0, &[correction.delta, correction.shift]);
            arr.into_raw()
        }
        Err(_) => {
            let _ = env.exception_clear();
            std::ptr::null_mut()
        }
    }
}

/// After the correction: recapture and report the edges.
#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "system" fn Java_io_idealyst_runtime_RustEndAnchor_nativeSettled(
    mut env: JNIEnv,
    _class: jni::objects::JClass,
    key: jlong,
    viewport: jfloat,
    estimated_offset: jfloat,
    keys: jni::objects::JLongArray,
    starts: jni::objects::JFloatArray,
    ends: jni::objects::JFloatArray,
    first: jfloat,
    last: jfloat,
) {
    let snapshot = anchor_snapshot(&mut env, viewport, estimated_offset, &keys, &starts, &ends, first, last);
    run_void_callback("anchor", std::panic::AssertUnwindSafe(|| {
        if let Some(a) = crate::imp::primitives::virtualizer::anchor(key as usize) {
            let events = a.settled(&snapshot);
            a.callbacks().deliver(events);
        }
    }));
}

/// A scroll (not the zero-delta report after a layout pass): recapture and
/// report the edges.
#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "system" fn Java_io_idealyst_runtime_RustEndAnchor_nativeScrolled(
    mut env: JNIEnv,
    _class: jni::objects::JClass,
    key: jlong,
    viewport: jfloat,
    estimated_offset: jfloat,
    keys: jni::objects::JLongArray,
    starts: jni::objects::JFloatArray,
    ends: jni::objects::JFloatArray,
    first: jfloat,
    last: jfloat,
) {
    let snapshot = anchor_snapshot(&mut env, viewport, estimated_offset, &keys, &starts, &ends, first, last);
    run_void_callback("anchor", std::panic::AssertUnwindSafe(|| {
        if let Some(a) = crate::imp::primitives::virtualizer::anchor(key as usize) {
            let events = a.scrolled(&snapshot);
            a.callbacks().deliver(events);
        }
    }));
}

/// `RustEndReachListener`: a `RecyclerView` moved, or laid out. Looked up by
/// node key, so a report for a list already torn down finds no watcher. The
/// `Rc` is cloned out before the call: the watcher runs author code that may
/// reach the backend.
#[no_mangle]
pub unsafe extern "system" fn Java_io_idealyst_runtime_RustEndReachListener_nativeOnScrolled(
    _env: JNIEnv,
    _this: JObject,
    key: jlong,
    offset: jint,
    viewport: jint,
    content: jint,
) {
    run_void_callback("scroll", std::panic::AssertUnwindSafe(|| {
        let weak = crate::imp::ANDROID_BACKEND_SELF.with(|s| s.borrow().clone());
        let Some(rc) = weak.and_then(|w| w.upgrade()) else { return };
        let watcher = match rc.try_borrow() {
            Ok(b) => b.list_end_watchers.get(&(key as usize)).cloned(),
            Err(_) => None,
        };
        if let Some(watcher) = watcher {
            watcher(offset, viewport, content);
        }
    }));
}

/// Forward a `RecyclerView` scroll to the author's `on_scroll`.
///
/// Note the class name: this export belongs to `RustScrollListener`,
/// not `RustListAdapter`, even though both share the same leaked
/// `VirtualizerCallbacks` pointer. JNI resolves natives by the
/// declaring class, so the symbol must match the Kotlin class that
/// declares `external fun nativeOnScroll`.
///
/// The offset is summed from the rows' sizes in dp
/// (`virtualizer::exact_offset_of`), the same space as web CSS pixels and
/// UIKit points and the same value the handle's `scroll_offset` reads; the
/// cross axis reads 0.
#[no_mangle]
pub unsafe extern "system" fn Java_io_idealyst_runtime_RustScrollListener_nativeOnScroll(
    _env: JNIEnv,
    _this: JObject,
    ptr: jlong,
    list: JObject,
    horizontal: jni::sys::jboolean,
) {
    let Some(main) = crate::imp::primitives::virtualizer::exact_offset_of(&list, ptr) else { return };
    let (x, y) = if horizontal != 0 { (main, 0.0) } else { (0.0, main) };
    let _ = with_callbacks(ptr, |cbs| {
        if let Some(on_scroll) = cbs.on_scroll.as_ref() {
            on_scroll(x, y);
        }
    });
}

/// Free the leaked `VirtualizerCallbacks` box. Called from Kotlin
/// when the adapter is detached or the activity tears down. Unused in
/// the current demo (the activity outlives the list); wired so
/// long-lived apps don't accumulate leaked callback boxes.
#[no_mangle]
pub unsafe extern "system" fn Java_io_idealyst_runtime_RustListAdapter_nativeDrop(
    _env: JNIEnv,
    _this: JObject,
    ptr: jlong,
) {
    if ptr != 0 {
        drop(Box::from_raw(ptr as *mut AndroidVirtCallbacks));
    }
}

// ---------------------------------------------------------------------------
// RustBorderDrawable — dashed / dotted border geometry
// ---------------------------------------------------------------------------

/// Hand a fitted geometry array back as a Java `float[]`, or `null`
/// when the style draws solid (the drawable then keeps its solid path).
fn border_geometry_to_java(env: &mut JNIEnv, values: Option<&[f32]>) -> jfloatArray {
    let Some(values) = values else {
        return std::ptr::null_mut();
    };
    let arr = match env.new_float_array(values.len() as jint) {
        Ok(a) => a,
        Err(e) => {
            log::error!("RustBorderDrawable: new float[] failed: {e:?}");
            return std::ptr::null_mut();
        }
    };
    if let Err(e) = env.set_float_array_region(&arr, 0, values) {
        log::error!("RustBorderDrawable: float[] fill failed: {e:?}");
        return std::ptr::null_mut();
    }
    arr.into_raw()
}

/// `RustBorderDrawable.nativeLoopDash` — uniform patterned border: the
/// centreline loop + the `DashPathEffect` fitted to its length, for the
/// drawable's CURRENT bounds. Layout documented on
/// `border_dash_policy::loop_geometry`. Called from `draw` only when the
/// drawable's geometry is dirty, never per frame for a static border.
///
/// Crash-loud like every other export: the maths cannot panic on finite
/// input, and a panic here would otherwise unwind into the JVM (UB).
#[no_mangle]
pub unsafe extern "system" fn Java_io_idealyst_runtime_RustBorderDrawable_nativeLoopDash(
    mut env: JNIEnv,
    _this: JObject,
    style: jint,
    width: jfloat,
    box_w: jfloat,
    box_h: jfloat,
    r_tl: jfloat,
    r_tr: jfloat,
    r_br: jfloat,
    r_bl: jfloat,
) -> jfloatArray {
    use crate::border_dash_policy::{loop_geometry, style_from_code};
    let g = run_returning_callback("border-loop-dash", || {
        loop_geometry(style_from_code(style), width, box_w, box_h, [r_tl, r_tr, r_br, r_bl])
    });
    border_geometry_to_java(&mut env, g.as_ref().map(|a| &a[..]))
}

/// `RustBorderDrawable.nativeSideDash` — one side (`0..4` = top, right,
/// bottom, left) of an asymmetric patterned border. Layout documented on
/// `border_dash_policy::side_geometry`.
#[no_mangle]
pub unsafe extern "system" fn Java_io_idealyst_runtime_RustBorderDrawable_nativeSideDash(
    mut env: JNIEnv,
    _this: JObject,
    style: jint,
    side: jint,
    width: jfloat,
    box_w: jfloat,
    box_h: jfloat,
) -> jfloatArray {
    use crate::border_dash_policy::{side_geometry, style_from_code};
    let g = run_returning_callback("border-side-dash", || {
        side_geometry(style_from_code(style), side.clamp(0, 3) as usize, width, box_w, box_h)
    });
    border_geometry_to_java(&mut env, g.as_ref().map(|a| &a[..]))
}

/// `RustAttachFocus.onViewAttachedToWindow` → (posted one main-loop turn
/// later) `nativeAttached(view)`: apply a `focus()` that arrived before the
/// field was attached (`imp::pending_focus`).
#[no_mangle]
pub unsafe extern "system" fn Java_io_idealyst_runtime_RustAttachFocus_nativeAttached(
    mut env: JNIEnv,
    _this: JObject,
    view: JObject,
) {
    run_void_callback(
        "attach_focus",
        std::panic::AssertUnwindSafe(|| {
            crate::imp::pending_focus::attached(
                &mut env,
                &view,
                crate::imp::primitives::text_input::focus_edit_text,
            )
        }),
    );
}

/// `RustFocusListener.onFocusChange` → a text field's `on_focus` /
/// `on_blur` (`text_focus_policy::TextFocusSlots::focus_changed`). Returns
/// `true` when `on_blur` answered `Keep`; the listener then takes focus back.
///
/// # Safety
///
/// `ptr` is the `Box<TextFocusSlots>` `imp::text_focus::install` leaked;
/// never freed.
#[no_mangle]
pub unsafe extern "system" fn Java_io_idealyst_runtime_RustFocusListener_nativeFocusChanged(
    _env: JNIEnv,
    _this: JObject,
    ptr: jlong,
    has_focus: jboolean,
) -> jboolean {
    if ptr == 0 {
        return 0;
    }
    let slots = &*(ptr as *const crate::text_focus_policy::TextFocusSlots);
    let keep = run_returning_callback(
        "text-focus",
        std::panic::AssertUnwindSafe(|| slots.focus_changed(has_focus != 0)),
    );
    keep as jboolean
}

/// `RustFocusWithinListener.nativeFocusWithin` — a `view` / `pressable`
/// `on_focus` report (`imp/focus_within.rs`).
///
/// # Safety
///
/// `ptr` must come from `focus_within::install`'s leak (never freed).
#[no_mangle]
pub unsafe extern "system" fn Java_io_idealyst_runtime_RustFocusWithinListener_nativeFocusWithin(
    _env: JNIEnv,
    _this: JObject,
    ptr: jlong,
    focused: jboolean,
) {
    if ptr == 0 {
        return;
    }
    let slot = &*(ptr as *const crate::imp::focus_within::FocusWithinSlot);
    let handler = slot.handler.clone();
    run_void_callback("focus-within", std::panic::AssertUnwindSafe(|| handler(focused != 0)));
}

// ---------------------------------------------------------------------------
// A focusable `view` (`RustView`, `imp/focus_view.rs`).
//
// JVM descriptors are `RustView.kt`'s `external fun`s; JNI binds by NAME
// only, so keep the parameter lists in step.
// ---------------------------------------------------------------------------

/// `RustView.nativeFocusKey`: a key down or up while the view holds focus.
/// Returns whether to swallow it.
///
/// # Safety
/// `ptr` must be a `*const FocusSlot` leaked by `focus_view::slot_of`
/// (never freed).
#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "system" fn Java_io_idealyst_runtime_RustView_nativeFocusKey(
    mut env: JNIEnv,
    _this: JObject,
    ptr: jlong,
    up: jboolean,
    repeat: jboolean,
    key_code: jint,
    scan_code: jint,
    meta_state: jint,
    unicode_char: jint,
    soft: jboolean,
) -> jboolean {
    if ptr == 0 {
        return 0;
    }
    let slot = &*(ptr as *const crate::imp::focus_view::FocusSlot);
    let event = crate::app_key_policy::app_key_event(up != 0, repeat != 0, key_code, scan_code, meta_state, unicode_char);
    let swallowed = run_returning_callback(
        "focus-view-key",
        std::panic::AssertUnwindSafe(|| {
            crate::imp::focus_view::key(&mut env, slot, event, key_code, unicode_char, soft != 0)
        }),
    );
    swallowed as jboolean
}

/// `RustView.nativeFocusText`: text from the input method (`source` is
/// `RustView.SOURCE_*`), or characters with no key behind them.
///
/// # Safety
/// As [`Java_io_idealyst_runtime_RustView_nativeFocusKey`].
#[no_mangle]
pub unsafe extern "system" fn Java_io_idealyst_runtime_RustView_nativeFocusText<'l>(
    mut env: JNIEnv<'l>,
    _this: JObject<'l>,
    ptr: jlong,
    text: jni::objects::JString<'l>,
    source: jint,
) {
    if ptr == 0 {
        return;
    }
    let slot = &*(ptr as *const crate::imp::focus_view::FocusSlot);
    let s: String = match env.get_string(&text) {
        Ok(js) => js.into(),
        Err(_) => {
            let _ = env.exception_clear();
            return;
        }
    };
    let source = crate::focus_view_policy::text_source(source);
    run_void_callback(
        "focus-view-text",
        std::panic::AssertUnwindSafe(|| crate::imp::focus_view::text(slot, s, source)),
    );
}

/// `RustView.nativeFocusPaste`: the input method's Paste.
///
/// # Safety
/// As [`Java_io_idealyst_runtime_RustView_nativeFocusKey`].
#[no_mangle]
pub unsafe extern "system" fn Java_io_idealyst_runtime_RustView_nativeFocusPaste(
    _env: JNIEnv,
    _this: JObject,
    ptr: jlong,
) {
    if ptr == 0 {
        return;
    }
    let slot = &*(ptr as *const crate::imp::focus_view::FocusSlot);
    run_void_callback("focus-view-paste", std::panic::AssertUnwindSafe(|| crate::imp::focus_view::paste(slot)));
}

/// `RustView.nativeFocusChanged`: the view's own focus.
///
/// # Safety
/// As [`Java_io_idealyst_runtime_RustView_nativeFocusKey`].
#[no_mangle]
pub unsafe extern "system" fn Java_io_idealyst_runtime_RustView_nativeFocusChanged(
    _env: JNIEnv,
    _this: JObject,
    ptr: jlong,
    focused: jboolean,
) {
    if ptr == 0 {
        return;
    }
    let slot = &*(ptr as *const crate::imp::focus_view::FocusSlot);
    run_void_callback(
        "focus-view-focus",
        std::panic::AssertUnwindSafe(|| crate::imp::focus_view::focus_changed(slot, focused != 0)),
    );
}
