//! On-device regression app for `on_paste` on Android (#2890); `run.sh`
//! drives it.
//!
//! - "Copy image" puts a PNG on the clipboard the way another app copies
//!   one: a content URI (the app's own MediaStore image) in a `ClipData`.
//!   `run.sh` focuses the field and presses Ctrl+V, and expects `on_paste`
//!   to report the image (`pasted: probe… image/png 70 text=false`) with
//!   nothing typed into the field.
//! - "Copy image + caption" adds a text item beside the image. The handler
//!   reports `text=true` and the field holds only "caption" — not the
//!   image's `content://` URI, which a stock paste types in.
//!
//! Bug it guards: a pasted screenshot never reached the app on Android.

use runtime_core::{signal, ui, Element, PasteEvent};

/// A valid 1×1 RGBA PNG.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
const PNG: [u8; 70] = [
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52, 0x00, 0x00, 0x00,
    0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0d, 0x49,
    0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0xf8, 0xcf, 0xc0, 0xf0, 0x1f, 0x00, 0x05, 0x00, 0x01, 0xff, 0x89, 0x99, 0x3d,
    0x1d, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
];

pub fn app() -> Element {
    let value = signal(String::new());
    let pasted = signal("pasted: none".to_string());
    ui! {
        view {
            text { "value: [{value}]" }
            text { "{pasted}" }
            button(label = "Copy image".to_string(), on_click = move || copy_image(false))
            button(label = "Copy image + caption".to_string(), on_click = move || copy_image(true))
            text_input(
                value = value,
                on_change = move |s| value.set(s),
                on_paste = move |e: &PasteEvent| {
                    let files: Vec<String> = e.files.iter().map(|f| format!("{} {} {}", f.name, f.mime, f.size.unwrap_or(0))).collect();
                    pasted.set(format!("pasted: {} text={}", files.join(", "), e.has_text()));
                },
            )
        }
    }
}

/// Put the PNG on the clipboard as a content URI, with "caption" beside it
/// when `with_text`.
#[cfg(target_os = "android")]
fn copy_image(with_text: bool) {
    use jni::objects::{JObject, JValue};
    let ctx = ndk_context::android_context();
    let vm = unsafe { jni::JavaVM::from_raw(ctx.vm().cast()) }.expect("the JVM");
    let mut env = vm.attach_current_thread().expect("attached");
    let context = unsafe { JObject::from_raw(ctx.context().cast()) };
    let r = (|| -> jni::errors::Result<()> {
        let resolver = env
            .call_method(&context, "getContentResolver", "()Landroid/content/ContentResolver;", &[])?
            .l()?;
        let values = env.new_object("android/content/ContentValues", "()V", &[])?;
        for (k, v) in [("_display_name", "probe.png"), ("mime_type", "image/png")] {
            let (k, v) = (env.new_string(k)?, env.new_string(v)?);
            env.call_method(&values, "put", "(Ljava/lang/String;Ljava/lang/String;)V", &[JValue::Object(&k), JValue::Object(&v)])?;
        }
        let images = env
            .get_static_field("android/provider/MediaStore$Images$Media", "EXTERNAL_CONTENT_URI", "Landroid/net/Uri;")?
            .l()?;
        let uri = env
            .call_method(
                &resolver,
                "insert",
                "(Landroid/net/Uri;Landroid/content/ContentValues;)Landroid/net/Uri;",
                &[JValue::Object(&images), JValue::Object(&values)],
            )?
            .l()?;
        let out = env
            .call_method(&resolver, "openOutputStream", "(Landroid/net/Uri;)Ljava/io/OutputStream;", &[JValue::Object(&uri)])?
            .l()?;
        let bytes = env.byte_array_from_slice(&PNG)?;
        env.call_method(&out, "write", "([B)V", &[JValue::Object(&bytes)])?;
        env.call_method(&out, "close", "()V", &[])?;
        let label = env.new_string("image")?;
        let clip = env
            .call_static_method(
                "android/content/ClipData",
                "newUri",
                "(Landroid/content/ContentResolver;Ljava/lang/CharSequence;Landroid/net/Uri;)Landroid/content/ClipData;",
                &[JValue::Object(&resolver), JValue::Object(&label), JValue::Object(&uri)],
            )?
            .l()?;
        if with_text {
            let caption = env.new_string("caption")?;
            let item = env.new_object("android/content/ClipData$Item", "(Ljava/lang/CharSequence;)V", &[JValue::Object(&caption)])?;
            env.call_method(&clip, "addItem", "(Landroid/content/ClipData$Item;)V", &[JValue::Object(&item)])?;
        }
        let name = env.new_string("clipboard")?;
        let manager = env
            .call_method(&context, "getSystemService", "(Ljava/lang/String;)Ljava/lang/Object;", &[JValue::Object(&name)])?
            .l()?;
        env.call_method(&manager, "setPrimaryClip", "(Landroid/content/ClipData;)V", &[JValue::Object(&clip)])?;
        Ok(())
    })();
    if let Err(e) = r {
        let _ = env.exception_describe();
        let _ = env.exception_clear();
        panic!("copy_image failed: {e}");
    }
}

#[cfg(not(target_os = "android"))]
fn copy_image(_with_text: bool) {}

pub fn register_scene_extensions<H: runtime_scene::Host>(_registry: &mut runtime_scene::Registry<H>) {}

pub fn scene_app() -> Element {
    app()
}
