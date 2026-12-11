//! `TextInputPrim` and `TextAreaPrim` — both backed by
//! `android.widget.EditText`. TextArea calls [`create_multiline`]
//! which sets `inputType` to `TYPE_CLASS_TEXT |
//! TYPE_TEXT_FLAG_MULTI_LINE`; otherwise the wiring is identical
//! (same `RustTextWatcher` for change, same `RustKeyListener` for
//! keydown). Keeping both primitives in one module mirrors that
//! shared substrate.

use crate::imp::callbacks::{leak, KeyDownCallback, SelectionCallback, TextChangeCallback};
use backend_android_core::helpers::{apply_default_layout_params, set_text};
use crate::imp::{with_env, AndroidBackend};
use runtime_shared::primitives::portal::ViewportRect;
use runtime_shared::primitives::text_area::{TextAreaHandle, TextAreaOps};
use runtime_shared::primitives::text_input::{TextInputHandle, TextInputOps};
use jni::objects::{GlobalRef, JObject, JValue};
use jni::sys::jlong;
use std::any::Any;
use std::rc::Rc;

pub(crate) fn create(
    b: &AndroidBackend,
    initial_value: &str,
    placeholder: Option<&str>,
    on_change: Rc<dyn Fn(String)>,
    on_key_down: Option<runtime_shared::primitives::key::KeyDownHandler>,
) -> GlobalRef {
    create_inner(b, initial_value, placeholder, on_change, on_key_down, false, true)
}

/// Multi-line variant — same widget, multiline input-type flag set.
/// `TextAreaPrim` on Android materialises through here. `wrap`
/// soft-wraps long lines (the default); `wrap == false` is the
/// code-editor shape — lines stay unwrapped and scroll horizontally.
pub(crate) fn create_multiline(
    b: &AndroidBackend,
    initial_value: &str,
    placeholder: Option<&str>,
    wrap: bool,
    on_change: Rc<dyn Fn(String)>,
    on_key_down: Option<runtime_shared::primitives::key::KeyDownHandler>,
) -> GlobalRef {
    create_inner(b, initial_value, placeholder, on_change, on_key_down, true, wrap)
}

fn create_inner(
    b: &AndroidBackend,
    initial_value: &str,
    placeholder: Option<&str>,
    on_change: Rc<dyn Fn(String)>,
    on_key_down: Option<runtime_shared::primitives::key::KeyDownHandler>,
    multiline: bool,
    wrap: bool,
) -> GlobalRef {
    // EditText with a TextWatcher dispatched through Kotlin
    // `RustTextWatcher`. Same lifecycle/leak pattern as
    // RustClickListener: box + leak the on_change closure. The native
    // widget calls back into `Java_io_idealyst_runtime_RustTextWatcher_nativeChanged`
    // on every keystroke.
    with_env(|env| {
        // `RustEditText`: an `EditText` that passes an unmodified Escape on
        // to the enclosing modal and the app's key listeners (from API 37
        // `TextView` takes it to blur the field — see the Kotlin class).
        let class = env
            .find_class("io/idealyst/runtime/RustEditText")
            .expect("RustEditText class missing — bundle the kotlin runtime");
        let local = env
            .new_object(
                &class,
                "(Landroid/content/Context;)V",
                &[JValue::Object(&b.context.as_obj())],
            )
            .unwrap();
        set_text(env, &local, initial_value);
        if !multiline {
            // `text_input` is single-line on every backend (a UITextField on
            // iOS, an <input> on web); `text_area` is the multi-line one. A
            // bare `EditText` is NOT: it accepted Enter as a newline, and
            // since the field keeps its one-line height the text scrolled up
            // inside the box, showing only the new empty line. A plain
            // TYPE_CLASS_TEXT (1) — no TYPE_TEXT_FLAG_MULTI_LINE — makes
            // `TextView.setInputType` apply single-line mode itself
            // (`maxLines = 1`, newlines stripped), and the soft keyboard's
            // Enter becomes the IME action, routed to `on_key_down` as
            // "Enter" below (iOS reports Return the same way).
            let _ = env.call_method(&local, "setInputType", "(I)V", &[JValue::Int(1)]);
        }
        if multiline {
            // InputType bits: TYPE_CLASS_TEXT (1) |
            // TYPE_TEXT_FLAG_MULTI_LINE (0x00020000) = 0x00020001.
            // The framework's `TextAreaPrim` contract is
            // "newlines are content, Enter inserts \n"; that's
            // exactly what the multiline flag delivers.
            let _ = env.call_method(
                &local,
                "setInputType",
                "(I)V",
                &[JValue::Int(0x00020001)],
            );
            // Default gravity for an EditText with multi-line text
            // is bottom-aligned (carryover from single-line layout);
            // flip to top so text grows downward like a textarea.
            // Gravity.TOP|START = 0x30|0x800003 = 0x00800033.
            let _ = env.call_method(
                &local,
                "setGravity",
                "(I)V",
                &[JValue::Int(0x00800033)],
            );
            if !wrap {
                // Code-editor shape: don't soft-wrap; let long lines run
                // off and scroll horizontally. `setHorizontallyScrolling`
                // is the TextView switch for unwrapped, horizontally-
                // scrollable content (pairs with the multi-line flag, so
                // newlines still split lines).
                let _ = env.call_method(
                    &local,
                    "setHorizontallyScrolling",
                    "(Z)V",
                    &[JValue::Bool(1)],
                );
            }
        }
        if let Some(p) = placeholder {
            let java_str = env.new_string(p).unwrap();
            let _ = env.call_method(
                &local,
                "setHint",
                "(Ljava/lang/CharSequence;)V",
                &[JValue::Object(&JObject::from(java_str))],
            );
        }
        // Wire the watcher.
        let ptr: jlong = leak(TextChangeCallback(on_change));
        let watcher_class = env
            .find_class("io/idealyst/runtime/RustTextWatcher")
            .unwrap();
        let watcher = env
            .new_object(&watcher_class, "(J)V", &[JValue::Long(ptr)])
            .unwrap();
        let _ = env.call_method(
            &local,
            "addTextChangedListener",
            "(Landroid/text/TextWatcher;)V",
            &[JValue::Object(&watcher)],
        );
        // Stash the watcher on the EditText's tag so update_value
        // can retrieve it and flip `suppress` for programmatic
        // setText calls. See `update_value` below.
        let _ = env.call_method(
            &local,
            "setTag",
            "(Ljava/lang/Object;)V",
            &[JValue::Object(&watcher)],
        );
        // Wire the key listener. Same leak-pointer pattern as the
        // text watcher: box + leak the handler, instantiate
        // `RustKeyListener(ptr)`, and call `setOnKeyListener`. The
        // Kotlin listener dispatches into Rust via `nativeKey` (see
        // `jni_exports::Java_io_idealyst_runtime_RustKeyListener_nativeKey`).
        if let Some(handler) = on_key_down {
            let key_ptr: jlong = leak(KeyDownCallback(handler));
            let listener_class = env
                .find_class("io/idealyst/runtime/RustKeyListener")
                .unwrap();
            let listener = env
                .new_object(&listener_class, "(J)V", &[JValue::Long(key_ptr)])
                .unwrap();
            let _ = env.call_method(
                &local,
                "setOnKeyListener",
                "(Landroid/view/View$OnKeyListener;)V",
                &[JValue::Object(&listener)],
            );
            // The soft keyboard's action key is an editor action, not a
            // key event: a single-line field's Enter, and a text area's
            // labelled return key (`apply_return_key`). The same listener
            // reports it as "Enter" so `on_key_down` sees Return on Android
            // as on iOS. A text area with the default newline key never
            // gets one.
            let _ = env.call_method(
                &local,
                "setOnEditorActionListener",
                "(Landroid/widget/TextView$OnEditorActionListener;)V",
                &[JValue::Object(&listener)],
            );
        }
        // Last, after every setting: `setInputType` re-applies single-line
        // mode, which sets the text again and puts the caret back at 0.
        caret_to_end(env, &local, initial_value);
        apply_default_layout_params(env, &local);
        env.new_global_ref(local).unwrap()
    })
}

// `android.text.InputType` bits. A `text_input`'s soft-keyboard hint
// (`KeyboardKind`) and its `secure` mask are ONE native setting on Android
// — both are `setInputType` — so they are computed together from the pair
// the backend keeps per field (`AndroidBackend::text_input_modes`).
const TYPE_CLASS_TEXT: i32 = 0x0000_0001;
const TYPE_CLASS_NUMBER: i32 = 0x0000_0002;
const TYPE_CLASS_PHONE: i32 = 0x0000_0003;
const TYPE_TEXT_VARIATION_URI: i32 = 0x0000_0010;
const TYPE_TEXT_VARIATION_EMAIL_ADDRESS: i32 = 0x0000_0020;
const TYPE_TEXT_VARIATION_PASSWORD: i32 = 0x0000_0080;
const TYPE_NUMBER_VARIATION_PASSWORD: i32 = 0x0000_0010;
const TYPE_NUMBER_FLAG_DECIMAL: i32 = 0x0000_2000;
const TYPE_NUMBER_FLAG_SIGNED: i32 = 0x0000_1000;

/// The single-line `EditText` input type for a keyboard kind + mask.
///
/// The variation is a 4-bit field, so a masked field can't also say
/// "email": `secure` wins the variation, and the CLASS keeps the keyboard
/// where Android has a masked form of it — the numeric kinds become
/// `NUMBER | VARIATION_PASSWORD` (a masked digit pad: a PIN), the text kinds
/// `TEXT | VARIATION_PASSWORD`. `TYPE_CLASS_PHONE` has no password
/// variation, so a masked phone field takes the masked digit pad too.
/// Never `TYPE_TEXT_FLAG_MULTI_LINE`: `text_input` is single-line on every
/// backend (see `create_inner`).
pub(crate) fn input_type(kind: runtime_shared::primitives::text_input::KeyboardKind, secure: bool) -> i32 {
    use runtime_shared::primitives::text_input::KeyboardKind as K;
    match (kind, secure) {
        (K::Default, false) => TYPE_CLASS_TEXT,
        (K::Email, false) => TYPE_CLASS_TEXT | TYPE_TEXT_VARIATION_EMAIL_ADDRESS,
        (K::Url, false) => TYPE_CLASS_TEXT | TYPE_TEXT_VARIATION_URI,
        (K::Phone, false) => TYPE_CLASS_PHONE,
        (K::Number, false) => TYPE_CLASS_NUMBER,
        (K::Decimal, false) => TYPE_CLASS_NUMBER | TYPE_NUMBER_FLAG_DECIMAL,
        (K::SignedDecimal, false) => TYPE_CLASS_NUMBER | TYPE_NUMBER_FLAG_DECIMAL | TYPE_NUMBER_FLAG_SIGNED,
        (K::Default | K::Email | K::Url, true) => TYPE_CLASS_TEXT | TYPE_TEXT_VARIATION_PASSWORD,
        (K::Phone | K::Number, true) => TYPE_CLASS_NUMBER | TYPE_NUMBER_VARIATION_PASSWORD,
        (K::Decimal, true) => {
            TYPE_CLASS_NUMBER | TYPE_NUMBER_FLAG_DECIMAL | TYPE_NUMBER_VARIATION_PASSWORD
        }
        (K::SignedDecimal, true) => {
            TYPE_CLASS_NUMBER
                | TYPE_NUMBER_FLAG_DECIMAL
                | TYPE_NUMBER_FLAG_SIGNED
                | TYPE_NUMBER_VARIATION_PASSWORD
        }
    }
}

/// The keyboard kind an `inputType` shows — the robot's `native_keyboard`
/// (`IntrospectionOps::keyboard_kind`): the kind whose [`input_type`]
/// writes it. A masked type is shared by several kinds (`Default`, `Email`
/// and `Url` all mask to text-password); it reads as the first of them, the
/// keyboard the user actually gets. `None`: a type no kind writes.
pub(crate) fn kind_of_input_type(t: i32) -> Option<runtime_shared::primitives::text_input::KeyboardKind> {
    use runtime_shared::primitives::text_input::KeyboardKind as K;
    K::ALL
        .into_iter()
        .find(|k| input_type(*k, false) == t)
        .or_else(|| K::ALL.into_iter().find(|k| input_type(*k, true) == t))
}

/// `getInputType` of an `EditText`, as a keyboard kind.
pub(crate) fn read_keyboard_kind(node: &GlobalRef) -> Option<runtime_shared::primitives::text_input::KeyboardKind> {
    let t = with_env(|env| env.call_method(node.as_obj(), "getInputType", "()I", &[]).ok().and_then(|v| v.i().ok()))?;
    kind_of_input_type(t)
}

/// `setInputType` on a single-line field, keeping its typeface.
///
/// INVARIANT: `TextView.setInputType` swaps the typeface to MONOSPACE when
/// the new type is a password variation (and back to the XML default when
/// it stops being one), which would silently drop the font the style
/// system applied. The current typeface is read before and restored after,
/// so a mask toggle changes the glyphs to dots and nothing else — the same
/// observable result as `secureTextEntry` on iOS and `type=password` on web.
/// The password transformation itself (dots) is applied by `setInputType`.
/// Label `node`'s soft-keyboard action key ([`crate::return_key_policy`]).
/// The IME reads `imeOptions` when it starts on the field, so a field it is
/// already up for is restarted to pick the change up.
///
/// On a text area (a multi-line field) a key other than `Default` also sets
/// `RustEditText.enterAction`, so the keyboard shows the labelled action key
/// in place of its newline key ([`crate::return_key_policy::text_area_action`]).
pub(crate) fn apply_return_key(node: &GlobalRef, key: runtime_shared::primitives::text_input::ReturnKey) {
    with_env(|env| {
        let current = env.call_method(node.as_obj(), "getImeOptions", "()I", &[]).ok().and_then(|v| v.i().ok());
        let Some(current) = current else { return };
        let input_type = env.call_method(node.as_obj(), "getInputType", "()I", &[]).ok().and_then(|v| v.i().ok());
        if let Some(enter_action) = input_type.and_then(|t| crate::return_key_policy::text_area_action(t, key)) {
            let _ = env.set_field(node.as_obj(), "enterAction", "Z", JValue::Bool(enter_action as u8));
        }
        let next = crate::return_key_policy::with_action(current, key);
        if next == current {
            return;
        }
        let _ = env.call_method(node.as_obj(), "setImeOptions", "(I)V", &[JValue::Int(next)]);
        let focused = env.call_method(node.as_obj(), "hasFocus", "()Z", &[]).ok().and_then(|v| v.z().ok());
        if focused != Some(true) {
            return;
        }
        let Ok(ctx) = env.call_method(node.as_obj(), "getContext", "()Landroid/content/Context;", &[]).and_then(|v| v.l()) else {
            return;
        };
        let Ok(name) = env.new_string("input_method") else { return };
        let imm = env
            .call_method(&ctx, "getSystemService", "(Ljava/lang/String;)Ljava/lang/Object;", &[JValue::Object(&name)])
            .and_then(|v| v.l());
        if let Ok(imm) = imm {
            if !imm.is_null() {
                let _ = env.call_method(&imm, "restartInput", "(Landroid/view/View;)V", &[JValue::Object(node.as_obj())]);
            }
        }
    });
}

pub(crate) fn apply_input_type(
    node: &GlobalRef,
    kind: runtime_shared::primitives::text_input::KeyboardKind,
    secure: bool,
) {
    let t = input_type(kind, secure);
    with_env(|env| {
        let current = env
            .call_method(node.as_obj(), "getInputType", "()I", &[])
            .ok()
            .and_then(|v| v.i().ok());
        if current == Some(t) {
            return;
        }
        let typeface = env
            .call_method(node.as_obj(), "getTypeface", "()Landroid/graphics/Typeface;", &[])
            .ok()
            .and_then(|v| v.l().ok());
        let _ = env.call_method(node.as_obj(), "setInputType", "(I)V", &[JValue::Int(t)]);
        if let Some(tf) = typeface {
            if !tf.is_null() {
                let _ = env.call_method(
                    node.as_obj(),
                    "setTypeface",
                    "(Landroid/graphics/Typeface;)V",
                    &[JValue::Object(&tf)],
                );
            }
        }
    });
}

/// Put the caret after the last character of `value`, the text the
/// backend just wrote. A value the app writes (the field's first value, or
/// a later programmatic one) leaves the caret at the END on every backend:
/// the web's `value` setter does this, and so does a `UITextField`'s
/// `text`. `EditText.setText` leaves it at 0 instead, so an autofocused
/// inline editor opened on existing text typed in front of it (#467).
/// Only programmatic writes move it: the person's own edits never pass
/// through here.
fn caret_to_end(env: &mut jni::JNIEnv, field: &JObject, value: &str) {
    let _ = env.call_method(
        field,
        "setSelection",
        "(I)V",
        &[JValue::Int(crate::text_caret_policy::caret_after_write(value))],
    );
}

/// Apply a programmatic text value to the EditText. Suppresses
/// `RustTextWatcher` during the `setText` call so runtime-server-driven wire
/// replays don't echo back to the server as an `EventOccurred` and
/// create a feedback loop (see `RustTextWatcher.suppress` for the
/// loop shape).
///
/// Same-string short-circuit is retained to avoid cursor jumps when
/// the framework re-fires an effect that wrote the same value back.
pub(crate) fn update_value(node: &GlobalRef, value: &str) {
    with_env(|env| {
        // Only update if the text differs, to avoid cursor jumps when
        // our own listener wrote back to the signal.
        let current = env
            .call_method(node.as_obj(), "getText", "()Landroid/text/Editable;", &[])
            .ok()
            .and_then(|v| v.l().ok());
        let same = current
            .as_ref()
            .map(|cur| {
                env.call_method(cur, "toString", "()Ljava/lang/String;", &[])
                    .ok()
                    .and_then(|v| v.l().ok())
                    .and_then(|s| {
                        let jstr: jni::objects::JString = s.into();
                        env.get_string(&jstr)
                            .ok()
                            .map(|js| js.to_str().unwrap_or("").to_string())
                    })
                    .map(|s| s == value)
                    .unwrap_or(false)
            })
            .unwrap_or(false);
        if same {
            return;
        }
        let tag = env
            .call_method(node.as_obj(), "getTag", "()Ljava/lang/Object;", &[])
            .ok()
            .and_then(|v| v.l().ok());
        if let Some(ref watcher) = tag {
            if !watcher.is_null() {
                let _ = env.set_field(watcher, "suppress", "Z", JValue::Bool(1));
            }
        }
        set_text(env, &node.as_obj(), value);
        caret_to_end(env, &node.as_obj(), value);
        if let Some(ref watcher) = tag {
            if !watcher.is_null() {
                let _ = env.set_field(watcher, "suppress", "Z", JValue::Bool(0));
            }
        }
    });
}

// =============================================================================
// Handles + Ops — imperative surface exposed via `Ref<TextInputHandle>` /
// `Ref<TextAreaHandle>`. Same widget (EditText) drives both, so the impls
// share the underlying JNI helpers.
// =============================================================================

pub(crate) fn make_text_input_handle(node: &GlobalRef) -> TextInputHandle {
    TextInputHandle::new(Rc::new(node.clone()), &ANDROID_TEXT_INPUT_OPS)
}

pub(crate) fn make_text_area_handle(node: &GlobalRef) -> TextAreaHandle {
    TextAreaHandle::new(Rc::new(node.clone()), &ANDROID_TEXT_AREA_OPS)
}

/// `requestFocus` + force-show the soft keyboard via
/// `InputMethodManager.SHOW_FORCED` (legacy but the most reliable
/// signal — system honors it from arbitrary contexts; the modern
/// SHOW_IMPLICIT is a hint that can be vetoed by recent focus state).
/// requestFocus + show the IME, on an ATTACHED field. `focus()` goes
/// through [`crate::imp::pending_focus`], which calls this now or once the
/// field attaches.
pub(crate) fn focus_edit_text(node: &GlobalRef) {
    with_env(|env| {
        let _ = env.call_method(node.as_obj(), "requestFocus", "()Z", &[]);
        let context = env
            .call_method(
                node.as_obj(),
                "getContext",
                "()Landroid/content/Context;",
                &[],
            )
            .ok()
            .and_then(|v| v.l().ok());
        let Some(context) = context else { return; };
        let imm_class_name = env.new_string("input_method").unwrap();
        let imm = env
            .call_method(
                &context,
                "getSystemService",
                "(Ljava/lang/String;)Ljava/lang/Object;",
                &[JValue::Object(&JObject::from(imm_class_name))],
            )
            .ok()
            .and_then(|v| v.l().ok());
        if let Some(imm) = imm {
            // SHOW_IMPLICIT = 1
            let _ = env.call_method(
                &imm,
                "showSoftInput",
                "(Landroid/view/View;I)Z",
                &[JValue::Object(node.as_obj()), JValue::Int(1)],
            );
        }
    });
}

pub(crate) fn blur_edit_text(node: &GlobalRef) {
    with_env(|env| {
        let _ = env.call_method(node.as_obj(), "clearFocus", "()V", &[]);
        let context = env
            .call_method(
                node.as_obj(),
                "getContext",
                "()Landroid/content/Context;",
                &[],
            )
            .ok()
            .and_then(|v| v.l().ok());
        let Some(context) = context else { return; };
        let imm_class_name = env.new_string("input_method").unwrap();
        let imm = env
            .call_method(
                &context,
                "getSystemService",
                "(Ljava/lang/String;)Ljava/lang/Object;",
                &[JValue::Object(&JObject::from(imm_class_name))],
            )
            .ok()
            .and_then(|v| v.l().ok());
        if let Some(imm) = imm {
            let token = env
                .call_method(
                    node.as_obj(),
                    "getWindowToken",
                    "()Landroid/os/IBinder;",
                    &[],
                )
                .ok()
                .and_then(|v| v.l().ok());
            if let Some(token) = token {
                let _ = env.call_method(
                    &imm,
                    "hideSoftInputFromWindow",
                    "(Landroid/os/IBinder;I)Z",
                    &[JValue::Object(&token), JValue::Int(0)],
                );
            }
        }
    });
}

/// Blur the view inside `container` that holds focus (`findFocus`), the
/// way [`blur_edit_text`] blurs a field: clear its focus and hide the soft
/// keyboard. Does nothing when focus is outside `container`. Used when a
/// portal hides because its screen went behind
/// (`PortalOps::portal_focus_release`).
pub(crate) fn blur_focus_within(container: &GlobalRef) {
    let focused = with_env(|env| {
        let focused = env
            .call_method(container.as_obj(), "findFocus", "()Landroid/view/View;", &[])
            .ok()
            .and_then(|v| v.l().ok())
            .filter(|v| !v.as_raw().is_null())?;
        env.new_global_ref(&focused).ok()
    });
    if let Some(focused) = focused {
        blur_edit_text(&focused);
    }
}

fn select_all_edit_text(node: &GlobalRef) {
    with_env(|env| {
        let _ = env.call_method(node.as_obj(), "selectAll", "()V", &[]);
    });
}

/// Splice `text` into the EditText's current selection. Mirrors the
/// web `setRangeText` path: replace [selStart, selEnd) with `text`,
/// then place caret at selStart + text.len(). The framework's
/// `RustTextWatcher` fires its `afterTextChanged` callback as a
/// side-effect of `getText().replace(...)`, so the controlling
/// `Signal` updates without us touching `setText` directly.
fn insert_text_edit_text(node: &GlobalRef, text: &str) {
    with_env(|env| {
        let start = env
            .call_method(node.as_obj(), "getSelectionStart", "()I", &[])
            .ok()
            .and_then(|v| v.i().ok())
            .unwrap_or(0);
        let end = env
            .call_method(node.as_obj(), "getSelectionEnd", "()I", &[])
            .ok()
            .and_then(|v| v.i().ok())
            .unwrap_or(start);
        // Editable.replace(int start, int end, CharSequence text).
        let editable = env
            .call_method(node.as_obj(), "getText", "()Landroid/text/Editable;", &[])
            .ok()
            .and_then(|v| v.l().ok());
        let Some(editable) = editable else { return; };
        let java_str = env.new_string(text).unwrap();
        // App-initiated edit: `on_change` must still fire (unlike
        // `update_value`'s `suppress`), but it is not the person typing, so
        // flag it on the watcher to keep it out of `user_activity()`.
        let watcher = env
            .call_method(node.as_obj(), "getTag", "()Ljava/lang/Object;", &[])
            .ok()
            .and_then(|v| v.l().ok())
            .filter(|w| !w.is_null());
        if let Some(ref w) = watcher {
            let _ = env.set_field(w, "appEdit", "Z", JValue::Bool(1));
        }
        let _ = env.call_method(
            &editable,
            "replace",
            "(IILjava/lang/CharSequence;)Landroid/text/Editable;",
            &[
                JValue::Int(start),
                JValue::Int(end),
                JValue::Object(&JObject::from(java_str)),
            ],
        );
        if let Some(ref w) = watcher {
            let _ = env.set_field(w, "appEdit", "Z", JValue::Bool(0));
        }
        // Caret to end of inserted text. `setSelection(int)` is the
        // single-index variant — places the caret with no range. Java
        // offsets count UTF-16 units, so a character outside the BMP (an
        // emoji) moves the caret two.
        let new_caret = start + text.encode_utf16().count() as i32;
        let _ = env.call_method(
            node.as_obj(),
            "setSelection",
            "(I)V",
            &[JValue::Int(new_caret)],
        );
    });
}

pub(crate) struct AndroidTextInputOps;
impl TextInputOps for AndroidTextInputOps {
    fn focus(&self, node: &dyn Any) {
        if let Some(g) = node.downcast_ref::<GlobalRef>() {
            // Attach-safe: a detached field focuses once it attaches.
            crate::imp::pending_focus::request_focus(g, focus_edit_text);
        }
    }
    fn blur(&self, node: &dyn Any) {
        if let Some(g) = node.downcast_ref::<GlobalRef>() {
            crate::imp::pending_focus::cancel(g);
            blur_edit_text(g);
        }
    }
    fn select_all(&self, node: &dyn Any) {
        if let Some(g) = node.downcast_ref::<GlobalRef>() {
            select_all_edit_text(g);
        }
    }
    fn insert_text(&self, node: &dyn Any, text: &str) {
        if let Some(g) = node.downcast_ref::<GlobalRef>() {
            insert_text_edit_text(g, text);
        }
    }
}
pub(crate) static ANDROID_TEXT_INPUT_OPS: AndroidTextInputOps = AndroidTextInputOps;

pub(crate) struct AndroidTextAreaOps;
impl TextAreaOps for AndroidTextAreaOps {
    fn focus(&self, node: &dyn Any) {
        if let Some(g) = node.downcast_ref::<GlobalRef>() {
            // Attach-safe: a detached field focuses once it attaches.
            crate::imp::pending_focus::request_focus(g, focus_edit_text);
        }
    }
    fn blur(&self, node: &dyn Any) {
        if let Some(g) = node.downcast_ref::<GlobalRef>() {
            crate::imp::pending_focus::cancel(g);
            blur_edit_text(g);
        }
    }
    fn select_all(&self, node: &dyn Any) {
        if let Some(g) = node.downcast_ref::<GlobalRef>() {
            select_all_edit_text(g);
        }
    }
    fn insert_text(&self, node: &dyn Any, text: &str) {
        if let Some(g) = node.downcast_ref::<GlobalRef>() {
            insert_text_edit_text(g, text);
        }
    }
    fn value(&self, node: &dyn Any) -> String {
        let Some(g) = node.downcast_ref::<GlobalRef>() else { return String::new() };
        with_env(|env| {
            let text = env.call_method(g.as_obj(), "getText", "()Landroid/text/Editable;", &[]).ok()?.l().ok()?;
            let s = env.call_method(&text, "toString", "()Ljava/lang/String;", &[]).ok()?.l().ok()?;
            let s: String = env.get_string(&jni::objects::JString::from(s)).ok()?.into();
            Some(s)
        })
        .unwrap_or_default()
    }
    fn selection_utf16(&self, node: &dyn Any) -> Option<(usize, usize)> {
        let g = node.downcast_ref::<GlobalRef>()?;
        with_env(|env| {
            let a = env.call_method(g.as_obj(), "getSelectionStart", "()I", &[]).ok()?.i().ok()?;
            let b = env.call_method(g.as_obj(), "getSelectionEnd", "()I", &[]).ok()?.i().ok()?;
            (a >= 0 && b >= 0).then(|| (a.min(b) as usize, a.max(b) as usize))
        })
    }
    fn set_selection_utf16(&self, node: &dyn Any, start: usize, end: usize) {
        if let Some(g) = node.downcast_ref::<GlobalRef>() {
            with_env(|env| {
                let _ = env.call_method(
                    g.as_obj(),
                    "setSelection",
                    "(II)V",
                    &[JValue::Int(start as i32), JValue::Int(end as i32)],
                );
            });
        }
    }
    /// The caret from the field's text `Layout`: `getPrimaryHorizontal`
    /// for x and the line's top and bottom for y, offset by the field's
    /// total padding and scroll, then from the field's screen position into
    /// viewport dp like every anchor rect (`view_rect`).
    fn caret_rect(&self, node: &dyn Any) -> Option<ViewportRect> {
        let g = node.downcast_ref::<GlobalRef>()?;
        let local = with_env(|env| -> Option<(f32, f32, f32)> {
            let obj = g.as_obj();
            let off = env.call_method(obj, "getSelectionEnd", "()I", &[]).ok()?.i().ok()?.max(0);
            let layout = env.call_method(obj, "getLayout", "()Landroid/text/Layout;", &[]).ok()?.l().ok()?;
            if layout.is_null() {
                return None;
            }
            let line = env.call_method(&layout, "getLineForOffset", "(I)I", &[JValue::Int(off)]).ok()?.i().ok()?;
            let x = env.call_method(&layout, "getPrimaryHorizontal", "(I)F", &[JValue::Int(off)]).ok()?.f().ok()?;
            let top = env.call_method(&layout, "getLineTop", "(I)I", &[JValue::Int(line)]).ok()?.i().ok()?;
            let bottom = env.call_method(&layout, "getLineBottom", "(I)I", &[JValue::Int(line)]).ok()?.i().ok()?;
            let int = |env: &mut jni::JNIEnv, m: &str| env.call_method(obj, m, "()I", &[]).ok().and_then(|v| v.i().ok()).unwrap_or(0);
            let (pad_l, pad_t) = (int(env, "getTotalPaddingLeft"), int(env, "getTotalPaddingTop"));
            let (sx, sy) = (int(env, "getScrollX"), int(env, "getScrollY"));
            Some((x + (pad_l - sx) as f32, (top + pad_t - sy) as f32, (bottom - top) as f32))
        })?;
        let field = crate::imp::view_rect::view_screen_rect(g);
        if field.width <= 0.0 && field.height <= 0.0 {
            return None;
        }
        let caret_px = ViewportRect { x: field.x + local.0, y: field.y + local.1, width: 0.0, height: local.2 };
        crate::imp::view_rect::screen_rect_to_viewport(caret_px)
    }
}
pub(crate) static ANDROID_TEXT_AREA_OPS: AndroidTextAreaOps = AndroidTextAreaOps;

#[cfg(test)]
mod input_type_tests {
    use super::input_type;
    use runtime_shared::primitives::text_input::KeyboardKind as K;

    /// Pins the `android.text.InputType` values per kind and their
    /// composition with `secure` (the two share `setInputType`).
    #[test]
    fn input_type_per_kind_and_secure() {
        assert_eq!(input_type(K::Default, false), 0x01);
        assert_eq!(input_type(K::Email, false), 0x21);
        assert_eq!(input_type(K::Url, false), 0x11);
        assert_eq!(input_type(K::Phone, false), 0x03);
        assert_eq!(input_type(K::Number, false), 0x02);
        assert_eq!(input_type(K::Decimal, false), 0x2002);
        assert_eq!(input_type(K::Default, true), 0x81);
        assert_eq!(input_type(K::Email, true), 0x81);
        assert_eq!(input_type(K::Url, true), 0x81);
        assert_eq!(input_type(K::Number, true), 0x12);
        assert_eq!(input_type(K::Phone, true), 0x12);
        assert_eq!(input_type(K::Decimal, true), 0x2012);
        assert_eq!(input_type(K::SignedDecimal, false), 0x3002);
        assert_eq!(input_type(K::SignedDecimal, true), 0x3012);
        for k in K::ALL {
            for secure in [false, true] {
                assert_eq!(
                    input_type(k, secure) & 0x0002_0000,
                    0,
                    "{k:?}/{secure}: text_input is never multi-line"
                );
            }
        }
        for k in K::ALL {
            assert_eq!(super::kind_of_input_type(input_type(k, false)), Some(k), "{k:?} reads back");
        }
        assert_eq!(super::kind_of_input_type(0x81), Some(K::Default), "masked text reads as text");
    }
}

/// Hand `on_paste` to the field's `RustEditText.pastePtr` — see
/// `TextInputOps::set_text_input_paste_handler`. Leaked like the
/// selection listener.
pub(crate) fn set_paste_handler(node: &GlobalRef, handler: runtime_shared::PasteHandler) {
    let ptr: jlong = leak(crate::imp::callbacks::PasteCallback(handler));
    with_env(|env| {
        let _ = env.set_field(node.as_obj(), "pastePtr", "J", JValue::Long(ptr));
    });
}

/// Hand `listener` to the field's `RustEditText.selectionPtr` — see
/// `TextInputOps::set_text_area_selection_listener`. The box is leaked
/// like every other callback this backend gives a Java listener.
pub(crate) fn set_selection_listener(node: &GlobalRef, listener: Rc<dyn Fn(usize, usize)>) {
    let ptr: jlong = leak(SelectionCallback(listener));
    with_env(|env| {
        let _ = env.set_field(node.as_obj(), "selectionPtr", "J", JValue::Long(ptr));
    });
}
