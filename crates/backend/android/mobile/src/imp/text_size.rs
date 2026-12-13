//! Android's font scale as a `runtime_shared::text_scale::TextScaler`,
//! reported at boot (`newcore::start`) and from `notify_config_changed`
//! (the manifest lists `fontScale` under `configChanges`, so a change of
//! the setting arrives there instead of recreating the Activity).
//!
//! The curve is the platform's: [`crate::text_scale_policy::curve_for`]
//! picks linear or `FontScaleConverterFactory.forScale(f)`, and the
//! converter's `convertSpToDp` is asked once per distinct size (memoized:
//! an app uses a dozen sizes, each answer a JNI call).

use std::cell::RefCell;
use std::collections::HashMap;

use jni::objects::{GlobalRef, JValue};
use runtime_shared::text_scale::TextScaler;

use crate::imp::with_env;
use crate::text_scale_policy::{curve_for, ScaleCurve};

/// `Build.VERSION.SDK_INT`; 0 if it can't be read.
fn sdk_int() -> i32 {
    with_env(|env| {
        let v = env.get_static_field("android/os/Build$VERSION", "SDK_INT", "I").and_then(|v| v.i());
        if v.is_err() {
            let _ = env.exception_clear();
        }
        v.unwrap_or(0)
    })
}

/// `context.getResources().getConfiguration().fontScale`; 1 if it can't be
/// read.
pub(crate) fn read_font_scale(context: &GlobalRef) -> f32 {
    with_env(|env| {
        let scale = env
            .call_method(context, "getResources", "()Landroid/content/res/Resources;", &[])
            .and_then(|r| r.l())
            .and_then(|res| env.call_method(&res, "getConfiguration", "()Landroid/content/res/Configuration;", &[]))
            .and_then(|c| c.l())
            .and_then(|cfg| env.get_field(&cfg, "fontScale", "F"))
            .and_then(|v| v.f());
        if scale.is_err() {
            let _ = env.exception_clear();
        }
        scale.unwrap_or(1.0)
    })
}

/// `FontScaleConverterFactory.forScale(factor)`, or `None` where the
/// platform scales linearly (it answers null) or the call fails.
fn converter_for(factor: f32) -> Option<GlobalRef> {
    with_env(|env| {
        let conv = env
            .call_static_method(
                "android/util/FontScaleConverterFactory",
                "forScale",
                "(F)Landroid/util/FontScaleConverter;",
                &[JValue::Float(factor)],
            )
            .and_then(|v| v.l());
        match conv {
            Ok(obj) if !obj.as_raw().is_null() => env.new_global_ref(obj).ok(),
            Ok(_) => None,
            Err(_) => {
                let _ = env.exception_clear();
                None
            }
        }
    })
}

/// The scaler Android applies at `factor`.
pub(crate) fn scaler_for(factor: f32) -> TextScaler {
    match curve_for(sdk_int(), factor) {
        ScaleCurve::Identity => TextScaler::NONE,
        ScaleCurve::Linear(f) => TextScaler::linear(f),
        ScaleCurve::Converter(f) => {
            let Some(converter) = converter_for(f) else {
                return TextScaler::linear(f);
            };
            let memo: RefCell<HashMap<u32, f32>> = RefCell::new(HashMap::new());
            TextScaler::with_curve(f, move |size| {
                if let Some(v) = memo.borrow().get(&size.to_bits()) {
                    return *v;
                }
                let dp = with_env(|env| {
                    let v = env
                        .call_method(&converter, "convertSpToDp", "(F)F", &[JValue::Float(size)])
                        .and_then(|v| v.f());
                    if v.is_err() {
                        let _ = env.exception_clear();
                    }
                    v.unwrap_or(size * f)
                });
                memo.borrow_mut().insert(size.to_bits(), dp);
                dp
            })
        }
    }
}

/// Report the setting `context` holds now.
pub(crate) fn report_current(context: &GlobalRef) {
    runtime_shared::backend::report_text_scale(scaler_for(read_font_scale(context)));
}

/// Boot: report the setting and teach the Robot's held factor the
/// platform's curve.
pub(crate) fn install(context: &GlobalRef) {
    runtime_shared::backend::install_text_scaler_for_factor(scaler_for);
    report_current(context);
}
