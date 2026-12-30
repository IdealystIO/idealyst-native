//! macOS: `NSWorkspace.sharedWorkspace openURL:`, the user's default
//! handler for the URL's scheme.

use objc2::msg_send;
use objc2::runtime::AnyObject;
use objc2_foundation::NSString;

pub(crate) const SUPPORTED: bool = true;

/// A URL without a scheme has no page to resolve against here, and would
/// reach the system as a file path ([`crate::open`]).
pub(crate) const RESOLVES_RELATIVE: bool = false;

pub(crate) fn open(url: &str) {
    let ns_url_str = NSString::from_str(url);
    // The autoreleased NSURL is consumed by `openURL:` within this scope.
    let url_obj: *mut AnyObject =
        unsafe { msg_send![objc2::class!(NSURL), URLWithString: &*ns_url_str] };
    if url_obj.is_null() {
        crate::warn(&format!("[url-opener] open: not a URL: {url}"));
        return;
    }
    let workspace: *mut AnyObject = unsafe { msg_send![objc2::class!(NSWorkspace), sharedWorkspace] };
    if workspace.is_null() {
        return;
    }
    let opened: bool = unsafe { msg_send![workspace, openURL: url_obj] };
    if !opened {
        crate::warn(&format!("[url-opener] open: no handler for {url}"));
    }
}
