//! macOS: the dock tile, through `NSApp`. Every macOS host has an `NSApp`
//! (the AppKit host and the GPU host alike), so nothing here needs the
//! window or the backend.

use objc2::runtime::{AnyObject, Bool};
use objc2::{class, msg_send};
use objc2_foundation::{NSSize, NSString};

use crate::{Badge, Capability, Icon};

// `NSApplication`, `NSImage` and `NSBitmapImageRep` are AppKit classes.
#[link(name = "AppKit", kind = "framework")]
extern "C" {}

/// `NSBitmapFormatAlphaNonpremultiplied`.
const ALPHA_NONPREMULTIPLIED: usize = 1 << 1;

/// AppKit is main-thread only; a call from another thread is dropped, with a
/// warning, rather than crashing the app.
fn on_main_thread(what: &str) -> bool {
    let main: bool = unsafe { msg_send![class!(NSThread), isMainThread] };
    if !main {
        runtime_shared::logging::log(
            runtime_shared::logging::LogLevel::Warn,
            &format!("app_icon::{what}: called off the main thread; ignored"),
        );
    }
    main
}

unsafe fn app() -> *mut AnyObject {
    msg_send![class!(NSApplication), sharedApplication]
}

pub(crate) fn set_badge(badge: Option<Badge>) {
    if !on_main_thread("set_badge") {
        return;
    }
    // The dock has no dot: a one-space label draws an empty badge.
    let label = match badge {
        None => None,
        Some(Badge::Count(n)) => Some(NSString::from_str(&n.to_string())),
        Some(Badge::Dot) => Some(NSString::from_str(" ")),
    };
    let label: *const NSString = label.as_deref().map_or(std::ptr::null(), |s| s as *const NSString);
    unsafe {
        let tile: *mut AnyObject = msg_send![app(), dockTile];
        let _: () = msg_send![tile, setBadgeLabel: label];
    }
}

pub(crate) fn set_icon(icon: Option<&Icon>) {
    if !on_main_thread("set_icon") {
        return;
    }
    unsafe {
        // `nil` puts the bundle's icon back.
        let image = icon.map_or(std::ptr::null_mut(), |icon| image(icon));
        let _: () = msg_send![app(), setApplicationIconImage: image];
        if !image.is_null() {
            let _: () = msg_send![image, release];
        }
    }
}

/// A +1 `NSImage` holding a copy of `icon`'s pixels.
unsafe fn image(icon: &Icon) -> *mut AnyObject {
    let (w, h) = (icon.width() as isize, icon.height() as isize);
    let rep: *mut AnyObject = msg_send![class!(NSBitmapImageRep), alloc];
    // Null planes: the rep allocates its own buffer, filled below.
    let colour_space = NSString::from_str("NSDeviceRGBColorSpace");
    let rep: *mut AnyObject = msg_send![
        rep,
        initWithBitmapDataPlanes: std::ptr::null_mut::<*mut u8>(),
        pixelsWide: w,
        pixelsHigh: h,
        bitsPerSample: 8isize,
        samplesPerPixel: 4isize,
        hasAlpha: Bool::YES,
        isPlanar: Bool::NO,
        colorSpaceName: &*colour_space,
        bitmapFormat: ALPHA_NONPREMULTIPLIED,
        bytesPerRow: w * 4,
        bitsPerPixel: 32isize
    ];
    let data: *mut u8 = msg_send![rep, bitmapData];
    std::ptr::copy_nonoverlapping(icon.rgba().as_ptr(), data, icon.rgba().len());
    let image: *mut AnyObject = msg_send![class!(NSImage), alloc];
    let image: *mut AnyObject =
        msg_send![image, initWithSize: NSSize::new(icon.width() as f64, icon.height() as f64)];
    let _: () = msg_send![image, addRepresentation: rep];
    let _: () = msg_send![rep, release];
    image
}

/// The system draws the badge itself here.
pub(crate) fn set_badge_image(_image: Option<Icon>) {}

pub(crate) fn supports(capability: Capability) -> bool {
    match capability {
        Capability::Badge | Capability::BadgeDot | Capability::Icon => true,
        Capability::BadgeImage => false,
    }
}
