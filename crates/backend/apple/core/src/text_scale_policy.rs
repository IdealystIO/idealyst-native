//! Dynamic Type as a `runtime_shared::text_scale::TextScaler`: the
//! host-testable half of [`crate::text_size`].
//!
//! iOS grows each Apple text style along its own curve (body 17 → 53pt at
//! the largest accessibility size, about 3.1×; large title 34 → 60pt,
//! about 1.8×). An idealyst size has no text style, so it scales along the
//! curve of the style whose default size is nearest ([`nearest_text_style`]):
//! idea-ui's type ladder lands near Apple's, so a heading grows the way a
//! UIKit heading does. [`crate::text_size`] asks that style's `UIFontMetrics`.
//!
//! The Robot holds a setting as a factor; [`nearest_category`] turns it
//! into the content size category whose body size is closest, so a held
//! 2.0 draws exactly what the user's own setting of that size draws.

/// UIKit's default label point size, body's size: what a label whose
/// style sets no size draws at (each UIKit host's
/// `StyleOps::unstyled_font_size`).
pub const UNSTYLED_LABEL_SIZE: f32 = 17.0;

/// A `UIButtonTypeSystem` title's default point size: what a `button`
/// whose style sets no size draws at.
pub const UNSTYLED_BUTTON_TITLE_SIZE: f32 = 15.0;

/// An Apple text style, by its default size at the Large content size
/// category (Apple's Human Interface Guidelines, "Typography").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppleTextStyle {
    Caption2,
    Caption1,
    Footnote,
    Subheadline,
    Callout,
    Body,
    Title3,
    Title2,
    Title1,
    LargeTitle,
}

impl AppleTextStyle {
    const ALL: [AppleTextStyle; 10] = [
        AppleTextStyle::Caption2,
        AppleTextStyle::Caption1,
        AppleTextStyle::Footnote,
        AppleTextStyle::Subheadline,
        AppleTextStyle::Callout,
        AppleTextStyle::Body,
        AppleTextStyle::Title3,
        AppleTextStyle::Title2,
        AppleTextStyle::Title1,
        AppleTextStyle::LargeTitle,
    ];

    /// The style's size at the default (Large) category.
    pub fn default_size(self) -> f32 {
        match self {
            AppleTextStyle::Caption2 => 11.0,
            AppleTextStyle::Caption1 => 12.0,
            AppleTextStyle::Footnote => 13.0,
            AppleTextStyle::Subheadline => 15.0,
            AppleTextStyle::Callout => 16.0,
            AppleTextStyle::Body => 17.0,
            AppleTextStyle::Title3 => 20.0,
            AppleTextStyle::Title2 => 22.0,
            AppleTextStyle::Title1 => 28.0,
            AppleTextStyle::LargeTitle => 34.0,
        }
    }
}

/// The text style whose curve a size designed at `size` follows: the one
/// with the nearest default size, the smaller on a tie (14 follows
/// footnote's curve, which grows more than subheadline's, as small text
/// should). Past either end, the end style.
pub fn nearest_text_style(size: f32) -> AppleTextStyle {
    let mut best = AppleTextStyle::Caption2;
    let mut best_d = f32::INFINITY;
    for style in AppleTextStyle::ALL {
        let d = (style.default_size() - size).abs();
        if d < best_d {
            best = style;
            best_d = d;
        }
    }
    best
}

/// A content size category (`UIContentSizeCategory`), by the body size it
/// sets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContentSizeCategory {
    ExtraSmall,
    Small,
    Medium,
    Large,
    ExtraLarge,
    ExtraExtraLarge,
    ExtraExtraExtraLarge,
    AccessibilityMedium,
    AccessibilityLarge,
    AccessibilityExtraLarge,
    AccessibilityExtraExtraLarge,
    AccessibilityExtraExtraExtraLarge,
}

impl ContentSizeCategory {
    pub const ALL: [ContentSizeCategory; 12] = [
        ContentSizeCategory::ExtraSmall,
        ContentSizeCategory::Small,
        ContentSizeCategory::Medium,
        ContentSizeCategory::Large,
        ContentSizeCategory::ExtraLarge,
        ContentSizeCategory::ExtraExtraLarge,
        ContentSizeCategory::ExtraExtraExtraLarge,
        ContentSizeCategory::AccessibilityMedium,
        ContentSizeCategory::AccessibilityLarge,
        ContentSizeCategory::AccessibilityExtraLarge,
        ContentSizeCategory::AccessibilityExtraExtraLarge,
        ContentSizeCategory::AccessibilityExtraExtraExtraLarge,
    ];

    /// Body text's size at this category.
    pub fn body_size(self) -> f32 {
        match self {
            ContentSizeCategory::ExtraSmall => 14.0,
            ContentSizeCategory::Small => 15.0,
            ContentSizeCategory::Medium => 16.0,
            ContentSizeCategory::Large => 17.0,
            ContentSizeCategory::ExtraLarge => 19.0,
            ContentSizeCategory::ExtraExtraLarge => 21.0,
            ContentSizeCategory::ExtraExtraExtraLarge => 23.0,
            ContentSizeCategory::AccessibilityMedium => 28.0,
            ContentSizeCategory::AccessibilityLarge => 33.0,
            ContentSizeCategory::AccessibilityExtraLarge => 40.0,
            ContentSizeCategory::AccessibilityExtraExtraLarge => 47.0,
            ContentSizeCategory::AccessibilityExtraExtraExtraLarge => 53.0,
        }
    }

    /// The setting as one number: body size over the default 17.
    pub fn factor(self) -> f32 {
        self.body_size() / AppleTextStyle::Body.default_size()
    }
}

/// The category whose body size is nearest `factor` × 17: what a Robot-held
/// factor stands for on iOS.
pub fn nearest_category(factor: f32) -> ContentSizeCategory {
    let want = factor * AppleTextStyle::Body.default_size();
    let mut best = ContentSizeCategory::Large;
    let mut best_d = f32::INFINITY;
    for c in ContentSizeCategory::ALL {
        let d = (c.body_size() - want).abs();
        if d < best_d {
            best = c;
            best_d = d;
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_style_size_maps_to_its_own_style() {
        for style in AppleTextStyle::ALL {
            assert_eq!(nearest_text_style(style.default_size()), style);
        }
    }

    #[test]
    fn in_between_sizes_take_the_nearest_style_and_the_smaller_on_a_tie() {
        assert_eq!(nearest_text_style(14.0), AppleTextStyle::Footnote, "tie between 13 and 15");
        assert_eq!(nearest_text_style(18.0), AppleTextStyle::Body);
        assert_eq!(nearest_text_style(24.0), AppleTextStyle::Title2);
        assert_eq!(nearest_text_style(32.0), AppleTextStyle::LargeTitle);
        assert_eq!(nearest_text_style(64.0), AppleTextStyle::LargeTitle);
        assert_eq!(nearest_text_style(8.0), AppleTextStyle::Caption2);
    }

    #[test]
    fn a_factor_holds_the_nearest_category() {
        assert_eq!(nearest_category(1.0), ContentSizeCategory::Large);
        assert_eq!(nearest_category(2.0), ContentSizeCategory::AccessibilityLarge, "34 is nearest 33");
        assert_eq!(nearest_category(3.1), ContentSizeCategory::AccessibilityExtraExtraExtraLarge);
        assert_eq!(nearest_category(0.5), ContentSizeCategory::ExtraSmall);
        for c in ContentSizeCategory::ALL {
            assert_eq!(nearest_category(c.factor()), c, "a category's own factor holds it");
        }
    }
}
