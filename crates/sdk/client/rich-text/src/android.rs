//! Android: the `text_area`'s `RustEditText`, with each U+FFFC covered by
//! a `RustChipSpan` (a `ReplacementSpan` that draws the chip). The
//! `EditText` treats the spanned character as one character, so the
//! atomic behavior is the platform's. `RustEditText.richPtr` points at the
//! engine for chip taps and for copy and cut, which put the source on the
//! clipboard.

use std::rc::Weak;

use backend_android::AndroidBackend;
use jni::objects::{GlobalRef, JObject, JValue};
use jni::sys::{jint, jlong, jstring};
use jni::JNIEnv;

use crate::doc::Doc;
use crate::engine::Engine;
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
            for (unit, object) in doc.placed_objects() {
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

    fn install(backend: &AndroidBackend, node: &GlobalRef, engine: Weak<Engine>) {
        // Leaked like every callback this backend hands a Java object.
        let ptr = Box::into_raw(Box::new(engine)) as jlong;
        backend.with_jni(|env, _| {
            let _ = env.set_field(node.as_obj(), "richPtr", "J", JValue::Long(ptr));
        });
    }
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
