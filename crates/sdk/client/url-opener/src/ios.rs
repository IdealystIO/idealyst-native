//! iOS / tvOS: `[UIApplication sharedApplication]
//! openURL:options:completionHandler:`, handing the URL to the system
//! (Safari, Mail, the app registered for the scheme, including this app's
//! own deep-link scheme).
//!
//! Not the single-argument `openURL:`: it is deprecated, and since iOS 18
//! UIKit refuses it outright ("BUG IN CLIENT OF UIKIT … Force returning
//! false"), so every open silently did nothing. Empty options, nil
//! completion. Must run on the main thread.

use objc2::msg_send;
use objc2::runtime::AnyObject;
use objc2_foundation::NSString;

pub(crate) const SUPPORTED: bool = true;

/// A URL without a scheme has no page to resolve against here, and would
/// reach the system as a file path ([`crate::open`]).
pub(crate) const RESOLVES_RELATIVE: bool = false;

pub(crate) fn open(url: &str) {
    let ns_url_str = NSString::from_str(url);
    let url_obj: *mut AnyObject =
        unsafe { msg_send![objc2::class!(NSURL), URLWithString: &*ns_url_str] };
    if url_obj.is_null() {
        crate::warn(&format!("[url-opener] open: not a URL: {url}"));
        return;
    }
    let app: *mut AnyObject = unsafe { msg_send![objc2::class!(UIApplication), sharedApplication] };
    if app.is_null() {
        return;
    }
    let options: *mut AnyObject = unsafe { msg_send![objc2::class!(NSDictionary), dictionary] };
    let completion = Option::<&block2::Block<dyn Fn(objc2::runtime::Bool)>>::None;
    let _: () = unsafe { msg_send![app, openURL: url_obj, options: options, completionHandler: completion] };
}
