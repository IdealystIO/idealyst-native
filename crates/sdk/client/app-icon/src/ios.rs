//! iOS: the home-screen badge count, `UNUserNotificationCenter.setBadgeCount`
//! (iOS 16+), else `UIApplication.applicationIconBadgeNumber`. It shows once
//! the app has badge permission, which the `notifications` SDK asks for. No
//! dot, and no runtime icon (`setAlternateIconName` only picks a bundled one).

use objc2::runtime::{AnyObject, Bool};
use objc2::{class, msg_send, sel};

use crate::{Attention, Badge, Capability, Icon};

#[link(name = "UserNotifications", kind = "framework")]
extern "C" {}

/// `currentNotificationCenter` raises (an abort) in a process with no
/// bundle identifier.
fn has_bundle() -> bool {
    unsafe {
        let bundle: *mut AnyObject = msg_send![class!(NSBundle), mainBundle];
        if bundle.is_null() {
            return false;
        }
        let ident: *mut AnyObject = msg_send![bundle, bundleIdentifier];
        !ident.is_null()
    }
}

pub(crate) fn set_badge(badge: Option<Badge>) {
    let count: isize = match badge {
        None => 0,
        Some(Badge::Count(n)) => n as isize,
        // `supports(BadgeDot)` is false.
        Some(Badge::Dot) => return,
    };
    if !has_bundle() {
        return;
    }
    unsafe {
        let center: *mut AnyObject = msg_send![class!(UNUserNotificationCenter), currentNotificationCenter];
        let modern: Bool = msg_send![center, respondsToSelector: sel!(setBadgeCount:withCompletionHandler:)];
        if modern.as_bool() {
            // The completion handler is nullable.
            let none: *const AnyObject = std::ptr::null();
            let _: () = msg_send![center, setBadgeCount: count, withCompletionHandler: none];
        } else {
            let app: *mut AnyObject = msg_send![class!(UIApplication), sharedApplication];
            let _: () = msg_send![app, setApplicationIconBadgeNumber: count];
        }
    }
}

pub(crate) fn set_icon(_icon: Option<&Icon>) {}

/// The system draws the badge itself here.
pub(crate) fn set_badge_image(_image: Option<Icon>) {}

pub(crate) fn supports(capability: Capability) -> bool {
    matches!(capability, Capability::Badge)
}

/// No progress bar on the icon here.
pub(crate) fn set_progress(_fraction: Option<f32>) {}

/// Nothing to ask the reader's attention with here.
pub(crate) fn request_attention(_kind: Attention) {}

pub(crate) fn is_focused() -> bool {
    false
}
