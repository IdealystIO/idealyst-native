//! Which curve Android's font scale takes, the host-testable half of
//! `imp::text_size`.
//!
//! Android scales sp text by `Configuration.fontScale`. Before API 34 the
//! scale is linear. From API 34 it is nonlinear above about 1.0: small sizes
//! grow by more than large ones, along the table
//! `FontScaleConverterFactory.forScale(f)` returns (null where the scale
//! is still linear). `imp::text_size` asks that converter, so the framework
//! follows the platform's own curve on every API level, including a later
//! table change, and a Robot-held factor follows the same one.

/// The first API level with nonlinear font scaling
/// (`Build.VERSION_CODES.UPSIDE_DOWN_CAKE`).
pub(crate) const NONLINEAR_FONT_SCALE_API: i32 = 34;

/// The size, in dp, of text whose style sets none
/// (`StyleOps::unstyled_font_size`; `RustViewFactory.UNSTYLED_TEXT_DP` on
/// the Kotlin side): a `TextView`'s default 14sp, held in dp so only the
/// framework scales it.
pub(crate) const UNSTYLED_TEXT_DP: f32 = 14.0;

/// [`UNSTYLED_TEXT_DP`] for a `text_input` / `text_area`
/// (`StyleOps::unstyled_input_font_size`; `RustViewFactory.UNSTYLED_INPUT_DP`):
/// an `EditText`'s default 18sp, held in dp.
pub(crate) const UNSTYLED_INPUT_DP: f32 = 18.0;

/// [`UNSTYLED_TEXT_DP`] for a `button`'s label
/// (`StyleOps::unstyled_button_font_size`): a Material `Button`'s 14sp,
/// set in dp at creation (`primitives::button::create`).
pub(crate) const UNSTYLED_BUTTON_DP: f32 = 14.0;

/// How a font scale turns sp into dp.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum ScaleCurve {
    /// 1.0: every size as designed.
    Identity,
    /// `size × factor`.
    Linear(f32),
    /// Ask `FontScaleConverterFactory.forScale(factor)`; linear where it
    /// answers null.
    Converter(f32),
}

/// The curve for `factor` on API level `sdk`.
pub(crate) fn curve_for(sdk: i32, factor: f32) -> ScaleCurve {
    if !(factor.is_finite() && factor > 0.0) || factor == 1.0 {
        ScaleCurve::Identity
    } else if sdk >= NONLINEAR_FONT_SCALE_API {
        ScaleCurve::Converter(factor)
    } else {
        ScaleCurve::Linear(factor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Regression (#2835): an unstyled Android label took a `TextView`'s
    /// 14sp default (and a field an `EditText`'s 18sp), which Android scaled by `fontScale` on its own while
    /// styled text (dp) did not, so one screen scaled half its text, and a
    /// framework scaling on top would scale the unstyled half twice. The
    /// default is now dp on both Kotlin paths (the self-drawing label and
    /// the selectable `TextView`) and equals `StyleOps::unstyled_font_size`,
    /// so the framework is the only thing scaling text. The JVM side has no
    /// unit-test harness here, so this reads the Kotlin sources.
    #[test]
    fn regression_android_unstyled_text_is_dp_so_only_the_framework_scales_it() {
        let factory = include_str!("../runtime/kotlin/io/idealyst/runtime/RustViewFactory.kt");
        let label = include_str!("../runtime/kotlin/io/idealyst/runtime/RustLabel.kt");
        let constant = format!("const val UNSTYLED_TEXT_DP = {}f", UNSTYLED_TEXT_DP);
        assert!(factory.contains(&constant), "Kotlin's unstyled size must equal Rust's `{constant}`");
        assert!(
            factory.contains("setTextSize(android.util.TypedValue.COMPLEX_UNIT_DIP, UNSTYLED_TEXT_DP)"),
            "the selectable text's default size is dp"
        );
        assert!(label.contains("RustViewFactory.UNSTYLED_TEXT_DP"), "the label's default paint takes the dp size");
        let field = include_str!("../runtime/kotlin/io/idealyst/runtime/RustEditText.kt");
        let input = format!("const val UNSTYLED_INPUT_DP = {}f", UNSTYLED_INPUT_DP);
        assert!(factory.contains(&input), "Kotlin's field size must equal Rust's `{input}`");
        assert!(
            field.contains("setTextSize(android.util.TypedValue.COMPLEX_UNIT_DIP, RustViewFactory.UNSTYLED_INPUT_DP)"),
            "a field's default size is dp"
        );
        for (name, src) in [("RustViewFactory.kt", factory), ("RustLabel.kt", label), ("RustEditText.kt", field)] {
            assert!(!src.contains("COMPLEX_UNIT_SP"), "{name} sizes text in sp, which Android scales a second time");
        }
    }

    #[test]
    fn one_is_identity_everywhere() {
        assert_eq!(curve_for(28, 1.0), ScaleCurve::Identity);
        assert_eq!(curve_for(34, 1.0), ScaleCurve::Identity);
        assert_eq!(curve_for(34, f32::NAN), ScaleCurve::Identity);
        assert_eq!(curve_for(34, 0.0), ScaleCurve::Identity);
    }

    #[test]
    fn api_34_asks_the_converter_and_older_is_linear() {
        assert_eq!(curve_for(33, 1.3), ScaleCurve::Linear(1.3));
        assert_eq!(curve_for(34, 1.3), ScaleCurve::Converter(1.3));
        assert_eq!(curve_for(35, 2.0), ScaleCurve::Converter(2.0));
        assert_eq!(curve_for(34, 0.85), ScaleCurve::Converter(0.85));
    }
}
