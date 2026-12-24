//! `button`'s `leading_icon` / `trailing_icon` on `UIButton`.
//!
//! A `UIButton` has one image slot, so each icon is an image view of its own,
//! laid out as web's row: 1em of the title's font, a 0.4em gap
//! (`css::BUTTON_CONTENT_STYLE`), leading · title · trailing, centred, in the
//! colour the title is drawn in. `contentEdgeInsets` reserves their room, so
//! `sizeThatFits:` includes it and the button centres the title between them.
//!
//! The views are placed from `-layoutSubviews`, which UIKit runs after every
//! change that can move or recolour the title (title, font, state, colour).
//! The button is a `UIButtonTypeSystem` made by `+buttonWithType:`, which
//! does not return subclass instances, so the override is added to a
//! subclass of the instance's own class and the instance moved to it, as
//! key-value observing does. The subclass declares no ivars.

use objc2::declare::ClassBuilder;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Sel};
use objc2::{class, msg_send, msg_send_id, sel};
use objc2_foundation::{CGPoint, CGRect, CGSize, NSObject};

use super::callbacks::UIEdgeInsets;

/// The space between an icon and the title, in ems of the title's font.
const ICON_GAP_EM: f64 = 0.4;

/// The icons' `tag`s, far from the tags the rest of the backend uses.
pub(crate) const LEADING_TAG: isize = 0x1DEA_1001;
pub(crate) const TRAILING_TAG: isize = 0x1DEA_1002;

const CLASS_PREFIX: &str = "IdealystIconButton_";

/// Set or swap the button's icons. `leading` / `trailing` are template
/// `UIImage`s; an icon already there takes the new image in place.
pub(crate) fn set_icons(
    button: &AnyObject,
    leading: Option<&NSObject>,
    trailing: Option<&NSObject>,
) {
    let any = leading.is_some() || trailing.is_some();
    for (tag, image) in [(LEADING_TAG, leading), (TRAILING_TAG, trailing)] {
        let existing: Option<Retained<AnyObject>> =
            unsafe { msg_send_id![button, viewWithTag: tag] };
        match (existing, image) {
            (Some(view), Some(image)) => {
                let _: () = unsafe { msg_send![&view, setImage: image] };
            }
            (Some(view), None) => {
                let _: () = unsafe { msg_send![&view, removeFromSuperview] };
            }
            (None, Some(image)) => unsafe {
                let view: Retained<AnyObject> = msg_send_id![
                    msg_send_id![class!(UIImageView), alloc],
                    initWithImage: image
                ];
                // UIViewContentModeScaleAspectFit.
                let _: () = msg_send![&view, setContentMode: 1isize];
                let _: () = msg_send![&view, setTag: tag];
                let _: () = msg_send![button, addSubview: &*view];
            },
            (None, None) => {}
        }
    }
    if any {
        adopt_layout(button);
    }
    sync(button);
}

/// Reserve the icons' room at the title's current font and place them again.
/// Called when the icons or the title's font change.
pub(crate) fn sync(button: &AnyObject) {
    let has = |tag: isize| {
        let view: Option<Retained<AnyObject>> = unsafe { msg_send_id![button, viewWithTag: tag] };
        view.is_some()
    };
    let room = em_of(button) * (1.0 + ICON_GAP_EM);
    let insets = UIEdgeInsets {
        top: 0.0,
        left: if has(LEADING_TAG) { room } else { 0.0 },
        bottom: 0.0,
        right: if has(TRAILING_TAG) { room } else { 0.0 },
    };
    let _: () = unsafe { msg_send![button, setContentEdgeInsets: insets] };
    let _: () = unsafe { msg_send![button, setNeedsLayout] };
}

fn em_of(button: &AnyObject) -> f64 {
    let label: Option<Retained<AnyObject>> = unsafe { msg_send_id![button, titleLabel] };
    let font: Option<Retained<AnyObject>> =
        label.and_then(|l| unsafe { msg_send_id![&l, font] });
    font.map_or(
        f64::from(backend_apple_core::text_scale_policy::UNSTYLED_BUTTON_TITLE_SIZE),
        |f| unsafe { msg_send![&f, pointSize] },
    )
}

/// Move `button` to the subclass of its class whose `-layoutSubviews` places
/// the icons.
fn adopt_layout(button: &AnyObject) {
    let current = button.class();
    if current.name().starts_with(CLASS_PREFIX) {
        return;
    }
    let name = format!("{CLASS_PREFIX}{}", current.name());
    let class = AnyClass::get(&name).unwrap_or_else(|| {
        let mut builder = ClassBuilder::new(&name, current).expect("a new class name");
        // SAFETY: the signature matches `-[UIView layoutSubviews]`.
        unsafe {
            builder.add_method(
                sel!(layoutSubviews),
                layout_subviews as unsafe extern "C" fn(*mut AnyObject, Sel),
            );
        }
        builder.register()
    });
    // SAFETY: `class` is a subclass of the object's class adding no ivars.
    unsafe { AnyObject::set_class(button, class) };
}

unsafe extern "C" fn layout_subviews(this: *mut AnyObject, _cmd: Sel) {
    // SAFETY: the runtime calls this with the receiver.
    let button: &AnyObject = unsafe { &*this };
    // Super of the class that added this method, which is not the object's
    // class if something (KVO) subclassed it again.
    let mut ours = button.class();
    while !ours.name().starts_with(CLASS_PREFIX) {
        match ours.superclass() {
            Some(parent) => ours = parent,
            None => return,
        }
    }
    let Some(parent) = ours.superclass() else { return };
    let _: () = unsafe { msg_send![super(button, parent), layoutSubviews] };
    place(button);
}

fn place(button: &AnyObject) {
    let label: Option<Retained<AnyObject>> = unsafe { msg_send_id![button, titleLabel] };
    let Some(label) = label else { return };
    let bounds: CGRect = unsafe { msg_send![button, bounds] };
    let content: CGRect = unsafe { msg_send![button, contentRectForBounds: bounds] };
    let title: CGSize = unsafe { msg_send![&label, intrinsicContentSize] };
    let title_w = title.width.max(0.0).min(content.size.width.max(0.0));
    let em = em_of(button);
    let gap = em * ICON_GAP_EM;
    let start = content.origin.x + (content.size.width - title_w) * 0.5;
    let y = bounds.origin.y + (bounds.size.height - em) * 0.5;
    // The title's colour in the button's current state, disabled and
    // highlighted included, and its dimming.
    let color: Option<Retained<AnyObject>> = unsafe { msg_send_id![&label, textColor] };
    let alpha: f64 = unsafe { msg_send![&label, alpha] };
    for (tag, x) in [(LEADING_TAG, start - gap - em), (TRAILING_TAG, start + title_w + gap)] {
        let view: Option<Retained<AnyObject>> = unsafe { msg_send_id![button, viewWithTag: tag] };
        let Some(view) = view else { continue };
        let frame = CGRect {
            origin: CGPoint { x, y },
            size: CGSize { width: em, height: em },
        };
        unsafe {
            let _: () = msg_send![&view, setFrame: frame];
            let _: () = msg_send![&view, setTintColor: color.as_deref()];
            let _: () = msg_send![&view, setAlpha: alpha];
        }
    }
}
