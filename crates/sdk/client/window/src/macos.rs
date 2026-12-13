//! macOS: the main `NSWindow`, on the AppKit host and the GPU host alike
//! (`runtime_shared::host::main_window`). Everything here is a property or a
//! method of the window: the crate never sets its delegate, which the GPU
//! host's simulator skins own.

use std::path::Path;

use objc2::runtime::{AnyObject, Bool};
use objc2::{class, msg_send};
use objc2_foundation::{NSSize, NSString};
use runtime_shared::host::{main_window, NativeWindow};

use crate::policy::Limits;
use crate::{Capability, Frame, Insets, Size};

// `NSWindow` is an AppKit class.
#[link(name = "AppKit", kind = "framework")]
extern "C" {}

/// `NSWindowStyleMaskResizable`.
const STYLE_RESIZABLE: usize = 1 << 3;
/// `NSWindowStyleMaskFullSizeContentView`: the content view spans the
/// title bar.
const STYLE_FULL_SIZE_CONTENT: usize = 1 << 15;
/// `NSWindowTitleVisible` / `NSWindowTitleHidden`.
const TITLE_VISIBLE: isize = 0;
const TITLE_HIDDEN: isize = 1;
/// `NSWindowCloseButton`, `NSWindowMiniaturizeButton`, `NSWindowZoomButton`.
const SYSTEM_BUTTONS: [usize; 3] = [0, 1, 2];
/// `NSEventTypeLeftMouseDown`.
const LEFT_MOUSE_DOWN: usize = 1;
/// `NSNormalWindowLevel` / `NSFloatingWindowLevel`.
const LEVEL_NORMAL: isize = 0;
const LEVEL_FLOATING: isize = 3;
/// The class of the GPU host's simulator-skin delegate (host-winit's
/// `AspectLock`), which owns the window's size while a skin is up.
const SKIN_DELEGATE: &str = "IdealystAspectLock";

/// The main window, on the main thread. AppKit is main-thread only; a call
/// from another thread is dropped, with a warning, rather than crashing.
fn window(what: &str) -> Option<*mut AnyObject> {
    let main: bool = unsafe { msg_send![class!(NSThread), isMainThread] };
    if !main {
        runtime_shared::logging::log(
            runtime_shared::logging::LogLevel::Warn,
            &format!("window::{what}: called off the main thread; ignored"),
        );
        return None;
    }
    match main_window() {
        Some(NativeWindow::AppKit(w)) => Some(w.as_ptr().cast()),
        _ => None,
    }
}

/// Whether a simulator skin holds the window's size.
fn skinned(w: *mut AnyObject) -> bool {
    unsafe {
        let delegate: *mut AnyObject = msg_send![w, delegate];
        delegate.as_ref().is_some_and(|d| d.class().name() == SKIN_DELEGATE)
    }
}

pub(crate) fn set_title(title: &str) {
    let Some(w) = window("set_title") else { return };
    let title = NSString::from_str(title);
    unsafe {
        let _: () = msg_send![w, setTitle: &*title];
    }
}

pub(crate) fn set_edited(edited: bool) {
    let Some(w) = window("set_edited") else { return };
    unsafe {
        let _: () = msg_send![w, setDocumentEdited: Bool::new(edited)];
    }
}

pub(crate) fn set_represented_file(path: Option<&Path>) {
    let Some(w) = window("set_represented_file") else { return };
    unsafe {
        let url: *mut AnyObject = match path {
            Some(p) => {
                let p = NSString::from_str(&p.to_string_lossy());
                msg_send![class!(NSURL), fileURLWithPath: &*p]
            }
            None => std::ptr::null_mut(),
        };
        let _: () = msg_send![w, setRepresentedURL: url];
    }
}

pub(crate) fn set_size_limits(limits: Limits) {
    let Some(w) = window("set_size_limits") else { return };
    if skinned(w) {
        return;
    }
    let min = limits.min.map_or(NSSize::new(0.0, 0.0), |s| NSSize::new(s.width as f64, s.height as f64));
    // AppKit's own "no maximum".
    let max = limits
        .max
        .map_or(NSSize::new(f32::MAX as f64, f32::MAX as f64), |s| NSSize::new(s.width as f64, s.height as f64));
    unsafe {
        let _: () = msg_send![w, setContentMinSize: min];
        let _: () = msg_send![w, setContentMaxSize: max];
        // The limits bind the next resize; a window already outside them
        // is brought inside now.
        let view: *mut AnyObject = msg_send![w, contentView];
        if view.is_null() {
            return;
        }
        let frame: objc2_foundation::NSRect = msg_send![view, frame];
        let now = Size::new(frame.size.width as f32, frame.size.height as f32);
        let fit = limits.clamp(now);
        if fit != now {
            let _: () = msg_send![w, setContentSize: NSSize::new(fit.width as f64, fit.height as f64)];
        }
    }
}

pub(crate) fn set_resizable(on: bool) {
    let Some(w) = window("set_resizable") else { return };
    if skinned(w) {
        return;
    }
    unsafe {
        let mask: usize = msg_send![w, styleMask];
        let mask = if on { mask | STYLE_RESIZABLE } else { mask & !STYLE_RESIZABLE };
        let _: () = msg_send![w, setStyleMask: mask];
    }
}

pub(crate) fn set_always_on_top(on: bool) {
    let Some(w) = window("set_always_on_top") else { return };
    unsafe {
        let _: () = msg_send![w, setLevel: if on { LEVEL_FLOATING } else { LEVEL_NORMAL }];
    }
}

pub(crate) fn minimize() {
    let Some(w) = window("minimize") else { return };
    unsafe {
        let _: () = msg_send![w, miniaturize: std::ptr::null::<AnyObject>()];
    }
}

pub(crate) fn maximize() {
    let Some(w) = window("maximize") else { return };
    unsafe {
        // `zoom:` toggles: only zoom a window that is not zoomed.
        let zoomed: bool = msg_send![w, isZoomed];
        if !zoomed {
            let _: () = msg_send![w, zoom: std::ptr::null::<AnyObject>()];
        }
    }
}

pub(crate) fn restore() {
    let Some(w) = window("restore") else { return };
    unsafe {
        let minimized: bool = msg_send![w, isMiniaturized];
        if minimized {
            let _: () = msg_send![w, deminiaturize: std::ptr::null::<AnyObject>()];
            return;
        }
        let zoomed: bool = msg_send![w, isZoomed];
        if zoomed {
            let _: () = msg_send![w, zoom: std::ptr::null::<AnyObject>()];
        }
    }
}

/// Every frame keeps a titled window: a borderless one cannot become key
/// (fields would stop taking keys) and loses its rounded corners and shadow.
/// The hidden frames span the content view over a transparent, untitled
/// title bar; frameless hides the three system buttons too.
pub(crate) fn set_frame(frame: Frame) -> Insets {
    let Some(w) = window("set_frame") else { return Insets::default() };
    let hidden = frame != Frame::Standard;
    unsafe {
        let mask: usize = msg_send![w, styleMask];
        let mask = if hidden { mask | STYLE_FULL_SIZE_CONTENT } else { mask & !STYLE_FULL_SIZE_CONTENT };
        let _: () = msg_send![w, setStyleMask: mask];
        let _: () = msg_send![w, setTitlebarAppearsTransparent: Bool::new(hidden)];
        let _: () = msg_send![w, setTitleVisibility: if hidden { TITLE_HIDDEN } else { TITLE_VISIBLE }];
        for kind in SYSTEM_BUTTONS {
            let button: *mut AnyObject = msg_send![w, standardWindowButton: kind];
            if !button.is_null() {
                let _: () = msg_send![button, setHidden: Bool::new(frame == Frame::Frameless)];
            }
        }
        if frame == Frame::HiddenTitleBar {
            button_insets(w)
        } else {
            Insets::default()
        }
    }
}

/// The traffic lights' corner of the content: the title bar's height at the
/// top, and at the left the buttons' right edge plus the margin before the
/// first, so a header beside them sits as far from them as they sit from
/// the window's edge.
unsafe fn button_insets(w: *mut AnyObject) -> Insets {
    let view: *mut AnyObject = msg_send![w, contentView];
    if view.is_null() {
        return Insets::default();
    }
    let bounds: objc2_foundation::NSRect = msg_send![view, bounds];
    // The area clear of the title bar, which the content view now spans.
    let clear: objc2_foundation::NSRect = msg_send![w, contentLayoutRect];
    let top = (bounds.size.height - clear.size.height).max(0.0);
    let mut span: Option<(f64, f64)> = None;
    for kind in SYSTEM_BUTTONS {
        let button: *mut AnyObject = msg_send![w, standardWindowButton: kind];
        if button.is_null() {
            continue;
        }
        let parent: *mut AnyObject = msg_send![button, superview];
        let frame: objc2_foundation::NSRect = msg_send![button, frame];
        let r: objc2_foundation::NSRect = msg_send![view, convertRect: frame, fromView: parent];
        let (lo, hi) = (r.origin.x, r.origin.x + r.size.width);
        span = Some(span.map_or((lo, hi), |(a, b)| (a.min(lo), b.max(hi))));
    }
    let left = span.map_or(0.0, |(lo, hi)| hi + lo.max(0.0));
    Insets { top: top as f32, right: 0.0, bottom: 0.0, left: left as f32 }
}

/// Hand the press that is being dispatched to AppKit's window drag, which
/// runs until the button goes up. Only for a real left mouse-down: a
/// synthesised press (the Robot) has no event to drag with.
pub(crate) fn begin_drag(_x: f32, _y: f32) -> bool {
    let Some(w) = window("DragRegion") else { return false };
    unsafe {
        let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        let event: *mut AnyObject = msg_send![app, currentEvent];
        if event.is_null() {
            return false;
        }
        let kind: usize = msg_send![event, type];
        if kind != LEFT_MOUSE_DOWN {
            return false;
        }
        let _: () = msg_send![w, performWindowDragWithEvent: event];
    }
    true
}

pub(crate) fn supports(capability: Capability) -> bool {
    let Some(w) = window("is_supported") else { return false };
    match capability {
        Capability::SizeLimits | Capability::MaxSize | Capability::Resizable => !skinned(w),
        Capability::Title
        | Capability::RepresentedFile
        | Capability::Edited
        | Capability::AlwaysOnTop
        | Capability::MinimizeMaximize
        | Capability::Frame(_)
        | Capability::DragRegion => true,
        // Answered by the crate from the full-screen seam.
        Capability::Fullscreen => false,
    }
}
