//! Android: `context.startActivity(Intent(ACTION_VIEW, Uri.parse(url)))`
//! on the `ndk-context` Context, opening the URL in the system handler
//! (browser, mail app, dialer).

use jni::objects::{JObject, JValue};
use jni::sys::jint;
use jni::{JNIEnv, JavaVM};

pub(crate) const SUPPORTED: bool = true;

/// A URL without a scheme has no page to resolve against here, and would
/// reach the system as a file path ([`crate::open`]).
pub(crate) const RESOLVES_RELATIVE: bool = false;

/// `FLAG_ACTIVITY_NEW_TASK`: required when the Context isn't an Activity
/// (the Application context), or `startActivity` throws.
const FLAG_ACTIVITY_NEW_TASK: jint = 0x1000_0000;

pub(crate) fn open(url: &str) {
    let ctx = ndk_context::android_context();
    let Ok(vm) = (unsafe { JavaVM::from_raw(ctx.vm().cast()) }) else {
        crate::warn("[url-opener] open: no JavaVM");
        return;
    };
    let Ok(mut env) = vm.attach_current_thread() else {
        crate::warn("[url-opener] open: could not attach to the JavaVM");
        return;
    };
    let context = unsafe { JObject::from_raw(ctx.context().cast()) };
    if let Err(e) = start_view_intent(&mut env, &context, url) {
        // A thrown Java exception (ActivityNotFound: nothing handles the
        // scheme) stays pending and would poison the next JNI call.
        let _ = env.exception_clear();
        crate::warn(&format!("[url-opener] open: ACTION_VIEW intent for {url} failed: {e:?}"));
    }
}

fn start_view_intent(env: &mut JNIEnv, context: &JObject, url: &str) -> jni::errors::Result<()> {
    let j_url = env.new_string(url)?;
    let uri = env
        .call_static_method(
            "android/net/Uri",
            "parse",
            "(Ljava/lang/String;)Landroid/net/Uri;",
            &[JValue::Object(&j_url)],
        )?
        .l()?;
    let action = env.new_string("android.intent.action.VIEW")?;
    let intent = env.new_object(
        "android/content/Intent",
        "(Ljava/lang/String;Landroid/net/Uri;)V",
        &[JValue::Object(&action), JValue::Object(&uri)],
    )?;
    env.call_method(&intent, "addFlags", "(I)Landroid/content/Intent;", &[JValue::Int(FLAG_ACTIVITY_NEW_TASK)])?;
    env.call_method(context, "startActivity", "(Landroid/content/Intent;)V", &[JValue::Object(&intent)])?;
    Ok(())
}
