//! macOS: the dock really shows what the crate sets, read back from AppKit.
//!
//! A plain `main` (no test harness) because AppKit is main-thread only and the
//! harness runs tests on worker threads. It opens no window; the process gets
//! a dock tile, which is what it changes.

#[cfg(target_os = "macos")]
fn main() {
    use app_icon::{is_supported, set_badge, set_icon, Badge, Capability, Icon};
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};
    use objc2_foundation::{NSSize, NSString};

    unsafe fn tile() -> *mut AnyObject {
        let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        msg_send![app, dockTile]
    }
    fn label() -> Option<String> {
        unsafe {
            let label: *const NSString = msg_send![tile(), badgeLabel];
            label.as_ref().map(|l| l.to_string())
        }
    }
    fn icon_size() -> NSSize {
        unsafe {
            let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
            let image: *mut AnyObject = msg_send![app, applicationIconImage];
            msg_send![image, size]
        }
    }

    assert!(is_supported(Capability::Badge) && is_supported(Capability::BadgeDot));
    assert!(is_supported(Capability::Icon));
    assert!(!is_supported(Capability::BadgeImage), "the dock draws its own badge");

    set_badge(Some(Badge::Count(7)));
    assert_eq!(label().as_deref(), Some("7"));
    set_badge(Some(Badge::Dot));
    assert_eq!(label().as_deref(), Some(" "), "a dot is an empty badge");
    set_badge(Some(Badge::Count(0)));
    assert_eq!(label(), None, "zero clears the badge");

    set_icon(Some(Icon::from_rgba(48, 32, vec![200; 48 * 32 * 4])));
    let size = icon_size();
    assert_eq!((size.width, size.height), (48.0, 32.0), "the dock shows the new image");
    set_icon(None);
    let size = icon_size();
    assert!((size.width, size.height) != (48.0, 32.0), "None puts the process's own icon back");

    // Progress: the tile shows the app's icon with a bar at the fraction,
    // and goes back to the dock's own drawing when hidden.
    use app_icon::set_progress;
    fn content_view() -> *mut AnyObject {
        unsafe { msg_send![tile(), contentView] }
    }
    assert!(is_supported(Capability::Progress) && is_supported(Capability::Attention));
    assert!(content_view().is_null(), "the dock draws the tile");
    set_progress(Some(0.4));
    let view = content_view();
    assert!(!view.is_null(), "the app draws the tile while progress shows");
    let bar: *mut AnyObject = unsafe {
        let subviews: *mut AnyObject = msg_send![view, subviews];
        msg_send![subviews, lastObject]
    };
    let value = || -> f64 { unsafe { msg_send![bar, doubleValue] } };
    assert!((value() - 0.4).abs() < 1e-6, "the bar at 0.4");
    set_progress(Some(2.0));
    assert_eq!(value(), 1.0, "clamped");
    set_progress(None);
    assert!(content_view().is_null(), "hidden: the dock draws the tile again");

    println!("macos_dock: ok");
}

#[cfg(not(target_os = "macos"))]
fn main() {}
