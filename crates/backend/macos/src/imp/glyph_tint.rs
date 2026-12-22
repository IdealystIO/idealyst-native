//! Painting a glyph primitive's tint (`icon`, `activity_indicator`) on
//! AppKit. Which colour wins is `runtime_shared::glyph_tint`'s rule; this
//! module only puts a colour on the view.
//!
//! ## Icon
//!
//! The icon's `CAShapeLayer` stroke or fill (`icon::update_icon_color`).
//! The default is the theme text colour, as at creation.
//!
//! ## Spinner
//!
//! `NSProgressIndicator` has no tint API: AppKit draws the spinning style
//! itself in the appearance's grey. The tint is a Core Image
//! `CIFalseColor` content filter on the indicator's layer with both ramp
//! colours set to the tint, so every drawn pixel takes the tint's RGB and
//! keeps its own alpha: the spokes keep their shape, fade and animation,
//! only the hue changes. Content filters need a layer-backed view with
//! `layerUsesCoreImageFilters`; with no tint the filter list is emptied,
//! which brings back AppKit's own grey. A drawn arc would tint more
//! directly but change the control's look, so the native control stays.
//!
//! What `tests/glyph_tint.rs` proves: the filter is installed with the
//! tint and removed when the colour goes, and AppKit's own drawing of the
//! spinner run through that filter by Core Image comes out in the tint
//! with each spoke's alpha kept. What it can't: the window server applying
//! a view's `contentFilters` when it composites the window. That is
//! documented AppKit behaviour, but no headless path renders it
//! (`cacheDisplayInRect:` and `renderInContext:` skip layer filters, and
//! `CARenderer` can't take a window's layer tree). Still owed: one visual
//! check with a window ordered front, a spinner whose sheet sets `color`.

use objc2::rc::Retained;
use objc2::{class, msg_send, msg_send_id};
use objc2_app_kit::NSView;
use objc2_foundation::{CGFloat, NSArray, NSObject, NSString};
use runtime_shared::Color;

use super::{icon, style_color_rgba, theme_text_color, MacosNode};

// `CIFilter` / `CIColor` live in Core Image. AppKit loads it too, but the
// classes are looked up by name, so say where they come from.
#[link(name = "CoreImage", kind = "framework")]
extern "C" {}

/// Whether `view` is an activity indicator (an `NSProgressIndicator`).
pub(crate) fn is_spinner(view: &NSView) -> bool {
    unsafe { msg_send![view, isKindOfClass: class!(NSProgressIndicator)] }
}

/// Paint `node`'s glyph in `color`, or its default with `None`.
pub(crate) fn paint(node: &MacosNode, color: Option<&Color>) {
    let view = node.as_view();
    if is_spinner(view) {
        set_spinner_tint(view, color);
    } else {
        let default;
        let color = match color {
            Some(c) => c,
            None => {
                default = theme_text_color();
                &default
            }
        };
        icon::update_icon_color(node, color);
    }
}

/// Tint an `NSProgressIndicator` through a `CIFalseColor` content filter,
/// or remove the filter with `None`. See the module docs.
pub(crate) fn set_spinner_tint(view: &NSView, color: Option<&Color>) {
    let filters: Retained<NSArray<NSObject>> = match color {
        Some(c) => {
            let [r, g, b, a] = style_color_rgba(c);
            let ci: Retained<NSObject> = unsafe {
                msg_send_id![
                    class!(CIColor),
                    colorWithRed: r as CGFloat,
                    green: g as CGFloat,
                    blue: b as CGFloat,
                    alpha: a as CGFloat
                ]
            };
            let name = NSString::from_str("CIFalseColor");
            let filter: Option<Retained<NSObject>> =
                unsafe { msg_send_id![class!(CIFilter), filterWithName: &*name] };
            let Some(filter) = filter else {
                runtime_shared::log_warn!("CIFalseColor is unavailable; the spinner keeps its own colour");
                return;
            };
            let _: () = unsafe { msg_send![&filter, setDefaults] };
            for key in ["inputColor0", "inputColor1"] {
                let key = NSString::from_str(key);
                let _: () = unsafe { msg_send![&filter, setValue: &*ci, forKey: &*key] };
            }
            NSArray::from_vec(vec![filter])
        }
        None => NSArray::new(),
    };
    let _: () = unsafe { msg_send![view, setWantsLayer: true] };
    let _: () = unsafe { msg_send![view, setLayerUsesCoreImageFilters: true] };
    let _: () = unsafe { msg_send![view, setContentFilters: &*filters] };
}
