//! `IconData::fill_rule` as Android's `Path.FillType`. Un-gated so the
//! mapping is pinned on the host; the JNI half is `build_path_shape` in
//! `imp/primitives/icon.rs`.

use runtime_shared::primitives::icon::FillRule;

/// The `android.graphics.Path$FillType` constant for `rule`.
pub(crate) fn path_fill_type(rule: FillRule) -> &'static str {
    match rule {
        FillRule::NonZero => "WINDING",
        FillRule::EvenOdd => "EVEN_ODD",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Regression for #4032: Android never set the path's fill type, so an
    /// even-odd glyph filled as non-zero and lost its holes. `imp` only
    /// compiles for Android, so the call is checked in the source.
    #[test]
    fn regression_4032_android_icon_path_takes_the_data_fill_rule() {
        assert_eq!(path_fill_type(FillRule::NonZero), "WINDING");
        assert_eq!(path_fill_type(FillRule::EvenOdd), "EVEN_ODD");

        const SRC: &str = include_str!("imp/primitives/icon.rs");
        let start = SRC.find("fn build_path_shape").expect("build_path_shape");
        let body = &SRC[start..start + SRC[start..].find("\n}\n").expect("its end")];
        assert!(body.contains("path_fill_type(data.fill_rule)"));
        assert!(body.contains("\"setFillType\""));
        // Creation and the live swap both build their shape there.
        assert_eq!(SRC.matches("= build_path_shape(env, data)").count(), 2);
    }
}
