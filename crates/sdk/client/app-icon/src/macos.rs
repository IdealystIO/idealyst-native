//! macOS: the dock tile, through `NSApp`. Every macOS host has an `NSApp`
//! (the AppKit host and the GPU host alike), so nothing here needs the
//! window or the backend.

use objc2::runtime::{AnyObject, Bool};
use objc2::{class, msg_send};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};

use std::cell::Cell;

use crate::{Attention, Badge, Capability, Icon};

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
        // A progress bar draws the tile itself: show it the new icon.
        if let Some((image_view, _)) = TILE_VIEWS.with(Cell::get) {
            let icon: *mut AnyObject = msg_send![app(), applicationIconImage];
            let _: () = msg_send![image_view, setImage: icon];
            let tile: *mut AnyObject = msg_send![app(), dockTile];
            let _: () = msg_send![tile, display];
        }
    }
}

runtime_tls::thread_local! {
    /// While a progress bar shows: the tile's own content view (the icon)
    /// and the bar in it, both retained.
    static TILE_VIEWS: Cell<Option<(*mut AnyObject, *mut AnyObject)>> = const { Cell::new(None) };
}

/// The bar's height and its inset from the tile's sides and foot, as parts
/// of the tile's side: the proportions of the bar the Finder draws on a
/// copying app's icon.
const BAR_HEIGHT: f64 = 0.12;
const BAR_INSET: f64 = 0.1;

/// The dock tile with a bar across its foot. Setting a content view makes
/// the app draw the tile, so it holds an image view of the current icon with
/// the bar over it; `display` redraws it after each change. `None` gives the
/// tile back to the dock.
pub(crate) fn set_progress(fraction: Option<f32>) {
    if !on_main_thread("set_progress") {
        return;
    }
    unsafe {
        let tile: *mut AnyObject = msg_send![app(), dockTile];
        match fraction {
            None => {
                if let Some((image_view, bar)) = TILE_VIEWS.with(Cell::take) {
                    let _: () = msg_send![tile, setContentView: std::ptr::null::<AnyObject>()];
                    let _: () = msg_send![image_view, release];
                    let _: () = msg_send![bar, release];
                }
            }
            Some(f) => {
                let (_, bar) = TILE_VIEWS.with(Cell::get).unwrap_or_else(|| {
                    let views = tile_views(tile);
                    TILE_VIEWS.with(|v| v.set(Some(views)));
                    views
                });
                let _: () = msg_send![bar, setDoubleValue: f64::from(f)];
            }
        }
        let _: () = msg_send![tile, display];
    }
}

/// A +1 image view of the app's icon filling the tile, with a +1
/// determinate bar along its foot, set as the tile's content view.
unsafe fn tile_views(tile: *mut AnyObject) -> (*mut AnyObject, *mut AnyObject) {
    let size: NSSize = msg_send![tile, size];
    let full = NSRect::new(NSPoint::new(0.0, 0.0), size);
    let image_view: *mut AnyObject = msg_send![class!(NSImageView), alloc];
    let image_view: *mut AnyObject = msg_send![image_view, initWithFrame: full];
    let icon: *mut AnyObject = msg_send![app(), applicationIconImage];
    let _: () = msg_send![image_view, setImage: icon];
    let bar_frame = NSRect::new(
        NSPoint::new(size.width * BAR_INSET, size.height * BAR_INSET),
        NSSize::new(size.width * (1.0 - 2.0 * BAR_INSET), size.height * BAR_HEIGHT),
    );
    let bar: *mut AnyObject = msg_send![class!(NSProgressIndicator), alloc];
    let bar: *mut AnyObject = msg_send![bar, initWithFrame: bar_frame];
    let _: () = msg_send![bar, setIndeterminate: Bool::NO];
    let _: () = msg_send![bar, setMinValue: 0.0f64];
    let _: () = msg_send![bar, setMaxValue: 1.0f64];
    let _: () = msg_send![image_view, addSubview: bar];
    let _: () = msg_send![tile, setContentView: image_view];
    (image_view, bar)
}

/// `NSCriticalRequest` bounces until the app is active;
/// `NSInformationalRequest` bounces once.
const CRITICAL_REQUEST: usize = 0;
const INFORMATIONAL_REQUEST: usize = 10;

pub(crate) fn request_attention(kind: Attention) {
    if !on_main_thread("request_attention") {
        return;
    }
    let kind = match kind {
        Attention::Once => INFORMATIONAL_REQUEST,
        Attention::UntilFocused => CRITICAL_REQUEST,
    };
    unsafe {
        let _: isize = msg_send![app(), requestUserAttention: kind];
    }
}

pub(crate) fn is_focused() -> bool {
    unsafe { msg_send![app(), isActive] }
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
        Capability::Badge
        | Capability::BadgeDot
        | Capability::Icon
        | Capability::Progress
        | Capability::Attention => true,
        Capability::BadgeImage => false,
    }
}
