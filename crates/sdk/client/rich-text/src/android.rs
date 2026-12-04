//! Android: the `text_area`'s `RustEditText`, with each U+FFFC covered by
//! a `RustChipSpan` (a `ReplacementSpan` that draws the chip). The
//! `EditText` treats the spanned character as one character, so the
//! atomic behavior is the platform's. `RustEditText.richPtr` points at the
//! engine for chip taps and for copy and cut, which put the source on the
//! clipboard.
//!
//! Markdown mode's runs are `RustStyleSpan`s (one span class for every
//! style, so a redraw removes exactly the spans it drew and leaves the
//! keyboard's composing spans alone).

use std::rc::Weak;

use backend_android::AndroidBackend;
use jni::objects::{GlobalRef, JObject, JValue};
use jni::sys::{jint, jlong, jstring};
use jni::JNIEnv;

use crate::doc::Doc;
use crate::engine::Engine;
use crate::markdown::{TextStyle, CODE_BLOCK_TINT_ALPHA, CODE_SCALE, CODE_TINT_ALPHA, HEADING_SCALE, MUTED_ALPHA, QUOTE_ALPHA};
use crate::Chips;

pub(crate) struct AndroidChips;

/// `SPAN_EXCLUSIVE_EXCLUSIVE`: text typed next to a chip is not part of it.
const SPAN_EXCLUSIVE_EXCLUSIVE: i32 = 0x21;

fn argb(c: &Option<runtime_shared::Color>) -> i32 {
    match c {
        Some(c) => {
            let rgba = runtime_shared::color::parse_or(&c.0, runtime_shared::color::Rgba::BLACK);
            ((rgba.a as u32) << 24 | (rgba.r as u32) << 16 | (rgba.g as u32) << 8 | rgba.b as u32) as i32
        }
        None => 0,
    }
}

fn density(env: &mut JNIEnv, context: &GlobalRef) -> f32 {
    (|| -> Option<f32> {
        let res = env.call_method(context.as_obj(), "getResources", "()Landroid/content/res/Resources;", &[]).ok()?.l().ok()?;
        let dm = env.call_method(&res, "getDisplayMetrics", "()Landroid/util/DisplayMetrics;", &[]).ok()?.l().ok()?;
        env.get_field(&dm, "density", "F").ok()?.f().ok()
    })()
    .unwrap_or(1.0)
}

impl Chips<AndroidBackend> for AndroidChips {
    fn draw(backend: &AndroidBackend, node: &GlobalRef, doc: &Doc) {
        backend.with_jni(|env, context| {
            let d = density(env, context);
            let Ok(editable) = env.call_method(node.as_obj(), "getText", "()Landroid/text/Editable;", &[]).and_then(|v| v.l()) else {
                return;
            };
            if doc.is_markdown() {
                apply_styles(env, &editable, doc);
            }
            for (unit, object) in doc.chips() {
                let Ok(label) = env.new_string(&object.label) else { continue };
                let Ok(span) = env.new_object(
                    "io/idealyst/runtime/RustChipSpan",
                    "(Ljava/lang/String;IIFF)V",
                    &[
                        JValue::Object(&JObject::from(label)),
                        JValue::Int(argb(&object.style.background)),
                        JValue::Int(argb(&object.style.color)),
                        JValue::Float(object.style.padding_x * d),
                        JValue::Float(object.style.radius * d),
                    ],
                ) else {
                    continue;
                };
                let _ = env.call_method(
                    &editable,
                    "setSpan",
                    "(Ljava/lang/Object;III)V",
                    &[JValue::Object(&span), JValue::Int(unit as i32), JValue::Int(unit as i32 + 1), JValue::Int(SPAN_EXCLUSIVE_EXCLUSIVE)],
                );
            }
        });
    }

    fn clipboard_html(backend: &AndroidBackend) -> Option<String> {
        backend.with_jni(|env, context| {
            let html = (|| -> Option<String> {
                let name = env.new_string("clipboard").ok()?;
                let cm = env
                    .call_method(context.as_obj(), "getSystemService", "(Ljava/lang/String;)Ljava/lang/Object;", &[JValue::Object(&name)])
                    .ok()?
                    .l()
                    .ok()?;
                let clip = env.call_method(&cm, "getPrimaryClip", "()Landroid/content/ClipData;", &[]).ok()?.l().ok()?;
                if clip.is_null() {
                    return None;
                }
                let item = env.call_method(&clip, "getItemAt", "(I)Landroid/content/ClipData$Item;", &[JValue::Int(0)]).ok()?.l().ok()?;
                let html = env.call_method(&item, "getHtmlText", "()Ljava/lang/String;", &[]).ok()?.l().ok()?;
                if html.is_null() {
                    return None;
                }
                env.get_string(&html.into()).ok().map(String::from)
            })();
            if html.is_none() {
                let _ = env.exception_clear();
            }
            html
        })
    }

    fn install(backend: &AndroidBackend, node: &GlobalRef, engine: Weak<Engine>) {
        // Leaked like every callback this backend hands a Java object.
        let ptr = Box::into_raw(Box::new(engine)) as jlong;
        backend.with_jni(|env, _| {
            let _ = env.set_field(node.as_obj(), "richPtr", "J", JValue::Long(ptr));
        });
    }
}

/// `RustStyleSpan`'s flags.
const BOLD: i32 = 1;
const ITALIC: i32 = 2;
const STRIKE: i32 = 4;
const LINK: i32 = 8;
const MONO: i32 = 16;

/// Mid gray at `alpha`, as ARGB.
fn gray(alpha: f32) -> i32 {
    (((alpha * 255.0).round() as u32) << 24 | 0x80_80_80) as i32
}

/// Markdown mode's runs as `RustStyleSpan`s, replacing the ones the last
/// draw put there.
fn apply_styles(env: &mut JNIEnv, editable: &JObject, doc: &Doc) {
    let Ok(len) = env.call_method(editable, "length", "()I", &[]).and_then(|v| v.i()) else {
        let _ = env.exception_clear();
        return;
    };
    if let Ok(class) = env.find_class("io/idealyst/runtime/RustStyleSpan") {
        let old = env
            .call_method(editable, "getSpans", "(IILjava/lang/Class;)[Ljava/lang/Object;", &[JValue::Int(0), JValue::Int(len), JValue::Object(&class)])
            .and_then(|v| v.l());
        if let Ok(old) = old {
            let old = jni::objects::JObjectArray::from(old);
            let n = env.get_array_length(&old).unwrap_or(0);
            for i in 0..n {
                if let Ok(span) = env.get_object_array_element(&old, i) {
                    let _ = env.call_method(editable, "removeSpan", "(Ljava/lang/Object;)V", &[JValue::Object(&span)]);
                }
            }
        }
    }
    let _ = env.exception_clear();
    for (r, st) in doc.runs() {
        let end = (r.end as i32).min(len);
        if r.start as i32 >= end {
            continue;
        }
        let (flags, scale, alpha, tint) = span_args(st);
        let Ok(span) = env.new_object(
            "io/idealyst/runtime/RustStyleSpan",
            "(IFFI)V",
            &[JValue::Int(flags), JValue::Float(scale), JValue::Float(alpha), JValue::Int(tint)],
        ) else {
            let _ = env.exception_clear();
            continue;
        };
        let _ = env.call_method(
            editable,
            "setSpan",
            "(Ljava/lang/Object;III)V",
            &[JValue::Object(&span), JValue::Int(r.start as i32), JValue::Int(end), JValue::Int(SPAN_EXCLUSIVE_EXCLUSIVE)],
        );
    }
}

/// `RustStyleSpan(flags, scale, alpha, background)` for a run.
fn span_args(st: &TextStyle) -> (i32, f32, f32, i32) {
    let mut flags = 0;
    if st.bold || st.heading > 0 {
        flags |= BOLD;
    }
    if st.italic {
        flags |= ITALIC;
    }
    if st.strike {
        flags |= STRIKE;
    }
    if st.link {
        flags |= LINK;
    }
    let code = st.code || st.code_block;
    if code {
        flags |= MONO;
    }
    let scale = if st.heading > 0 {
        HEADING_SCALE.get(st.heading as usize - 1).copied().unwrap_or(1.0)
    } else if code {
        CODE_SCALE
    } else {
        1.0
    };
    let alpha = if st.muted {
        MUTED_ALPHA
    } else if st.quote {
        QUOTE_ALPHA
    } else {
        1.0
    };
    let tint = if st.code {
        gray(CODE_TINT_ALPHA)
    } else if st.code_block {
        gray(CODE_BLOCK_TINT_ALPHA)
    } else {
        0
    };
    (flags, scale, alpha, tint)
}

/// `RustEditText.nativeChipPressed`: the chip at character `index` was tapped.
#[no_mangle]
pub unsafe extern "system" fn Java_io_idealyst_runtime_RustEditText_nativeChipPressed(
    _env: JNIEnv,
    _this: JObject,
    ptr: jlong,
    index: jint,
) {
    if ptr == 0 || index < 0 {
        return;
    }
    let engine = &*(ptr as *const Weak<Engine>);
    if let Some(e) = engine.upgrade() {
        e.object_pressed(index as usize);
        // A native event: what the press wrote reaches the screen with the
        // backend's next flush.
        backend_android::newcore::schedule_flush();
    }
}

/// `RustEditText.nativeCopyText`: the source that characters
/// `start..end` stand for.
#[no_mangle]
pub unsafe extern "system" fn Java_io_idealyst_runtime_RustEditText_nativeCopyText(
    mut env: JNIEnv,
    _this: JObject,
    ptr: jlong,
    start: jint,
    end: jint,
) -> jstring {
    let text = if ptr == 0 || start < 0 || end < start {
        String::new()
    } else {
        let engine = &*(ptr as *const Weak<Engine>);
        engine.upgrade().map(|e| e.copy_text(start as usize..end as usize)).unwrap_or_default()
    };
    env.new_string(text).map(|s| s.into_raw()).unwrap_or(std::ptr::null_mut())
}
