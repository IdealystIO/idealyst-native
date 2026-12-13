//! Dynamic Type: the content size category as a
//! `runtime_shared::text_scale::TextScaler`. A UIKit host calls [`install`]
//! at boot and [`report_current`] on
//! `UIContentSizeCategoryDidChangeNotification` (the iOS backend does both
//! from its app-state observer), then flushes.
//!
//! A size scales along the `UIFontMetrics` curve of its nearest Apple text
//! style ([`crate::text_scale_policy::nearest_text_style`]), asked against
//! a trait collection for the category, so a held Robot setting and the
//! user's own setting go through the same call. Answers are memoized per
//! size: an app uses a dozen sizes, and each answer is a UIKit call.

use std::cell::RefCell;
use std::collections::HashMap;

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{msg_send, msg_send_id};
use objc2_foundation::{NSObject, NSString};
use runtime_shared::text_scale::TextScaler;

use crate::text_scale_policy::{nearest_category, nearest_text_style, AppleTextStyle, ContentSizeCategory};

extern "C" {
    static UIFontTextStyleCaption2: &'static NSString;
    static UIFontTextStyleCaption1: &'static NSString;
    static UIFontTextStyleFootnote: &'static NSString;
    static UIFontTextStyleSubheadline: &'static NSString;
    static UIFontTextStyleCallout: &'static NSString;
    static UIFontTextStyleBody: &'static NSString;
    static UIFontTextStyleTitle3: &'static NSString;
    static UIFontTextStyleTitle2: &'static NSString;
    static UIFontTextStyleTitle1: &'static NSString;
    static UIFontTextStyleLargeTitle: &'static NSString;

    static UIContentSizeCategoryExtraSmall: &'static NSString;
    static UIContentSizeCategorySmall: &'static NSString;
    static UIContentSizeCategoryMedium: &'static NSString;
    static UIContentSizeCategoryLarge: &'static NSString;
    static UIContentSizeCategoryExtraLarge: &'static NSString;
    static UIContentSizeCategoryExtraExtraLarge: &'static NSString;
    static UIContentSizeCategoryExtraExtraExtraLarge: &'static NSString;
    static UIContentSizeCategoryAccessibilityMedium: &'static NSString;
    static UIContentSizeCategoryAccessibilityLarge: &'static NSString;
    static UIContentSizeCategoryAccessibilityExtraLarge: &'static NSString;
    static UIContentSizeCategoryAccessibilityExtraExtraLarge: &'static NSString;
    static UIContentSizeCategoryAccessibilityExtraExtraExtraLarge: &'static NSString;

    /// Posted when the user changes their text size.
    pub static UIContentSizeCategoryDidChangeNotification: &'static NSString;
}

fn style_name(style: AppleTextStyle) -> &'static NSString {
    unsafe {
        match style {
            AppleTextStyle::Caption2 => UIFontTextStyleCaption2,
            AppleTextStyle::Caption1 => UIFontTextStyleCaption1,
            AppleTextStyle::Footnote => UIFontTextStyleFootnote,
            AppleTextStyle::Subheadline => UIFontTextStyleSubheadline,
            AppleTextStyle::Callout => UIFontTextStyleCallout,
            AppleTextStyle::Body => UIFontTextStyleBody,
            AppleTextStyle::Title3 => UIFontTextStyleTitle3,
            AppleTextStyle::Title2 => UIFontTextStyleTitle2,
            AppleTextStyle::Title1 => UIFontTextStyleTitle1,
            AppleTextStyle::LargeTitle => UIFontTextStyleLargeTitle,
        }
    }
}

fn category_name(category: ContentSizeCategory) -> &'static NSString {
    unsafe {
        match category {
            ContentSizeCategory::ExtraSmall => UIContentSizeCategoryExtraSmall,
            ContentSizeCategory::Small => UIContentSizeCategorySmall,
            ContentSizeCategory::Medium => UIContentSizeCategoryMedium,
            ContentSizeCategory::Large => UIContentSizeCategoryLarge,
            ContentSizeCategory::ExtraLarge => UIContentSizeCategoryExtraLarge,
            ContentSizeCategory::ExtraExtraLarge => UIContentSizeCategoryExtraExtraLarge,
            ContentSizeCategory::ExtraExtraExtraLarge => UIContentSizeCategoryExtraExtraExtraLarge,
            ContentSizeCategory::AccessibilityMedium => UIContentSizeCategoryAccessibilityMedium,
            ContentSizeCategory::AccessibilityLarge => UIContentSizeCategoryAccessibilityLarge,
            ContentSizeCategory::AccessibilityExtraLarge => UIContentSizeCategoryAccessibilityExtraLarge,
            ContentSizeCategory::AccessibilityExtraExtraLarge => UIContentSizeCategoryAccessibilityExtraExtraLarge,
            ContentSizeCategory::AccessibilityExtraExtraExtraLarge => {
                UIContentSizeCategoryAccessibilityExtraExtraExtraLarge
            }
        }
    }
}

/// The app's current content size category
/// (`UIApplication.preferredContentSizeCategory`). Large when there is no
/// application yet, or for a category this table doesn't know.
fn current_category() -> ContentSizeCategory {
    let name: *mut NSString = unsafe {
        let app: *mut AnyObject = msg_send![objc2::class!(UIApplication), sharedApplication];
        if app.is_null() {
            return ContentSizeCategory::Large;
        }
        msg_send![app, preferredContentSizeCategory]
    };
    if name.is_null() {
        return ContentSizeCategory::Large;
    }
    let name = unsafe { &*name };
    ContentSizeCategory::ALL
        .into_iter()
        .find(|c| {
            let equal: bool = unsafe { msg_send![category_name(*c), isEqualToString: name] };
            equal
        })
        .unwrap_or(ContentSizeCategory::Large)
}

/// The scaler for `category`: identity at Large (the default, where every
/// style is at its own size), else each size through its nearest style's
/// `UIFontMetrics`, against a trait collection for `category`.
pub fn scaler_for(category: ContentSizeCategory) -> TextScaler {
    if category == ContentSizeCategory::Large {
        return TextScaler::NONE;
    }
    let traits: Retained<NSObject> = unsafe {
        msg_send_id![
            objc2::class!(UITraitCollection),
            traitCollectionWithPreferredContentSizeCategory: category_name(category)
        ]
    };
    let memo: RefCell<HashMap<u32, f32>> = RefCell::new(HashMap::new());
    TextScaler::with_curve(category.factor(), move |size| {
        if let Some(v) = memo.borrow().get(&size.to_bits()) {
            return *v;
        }
        let style = nearest_text_style(size);
        let metrics: Retained<NSObject> =
            unsafe { msg_send_id![objc2::class!(UIFontMetrics), metricsForTextStyle: style_name(style)] };
        let scaled: f64 = unsafe {
            msg_send![&metrics, scaledValueForValue: size as f64, compatibleWithTraitCollection: &*traits]
        };
        let scaled = scaled as f32;
        memo.borrow_mut().insert(size.to_bits(), scaled);
        scaled
    })
}

/// Report the current setting (`runtime_shared::backend::report_text_scale`).
pub fn report_current() {
    runtime_shared::backend::report_text_scale(scaler_for(current_category()));
}

/// Boot: report the setting and teach the Robot's held factor the
/// category curve.
pub fn install() {
    runtime_shared::backend::install_text_scaler_for_factor(|factor| scaler_for(nearest_category(factor)));
    report_current();
}
