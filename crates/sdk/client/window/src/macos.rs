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
use crate::{Capability, Size};

// `NSWindow` is an AppKit class.
#[link(name = "AppKit", kind = "framework")]
extern "C" {}

/// `NSWindowStyleMaskResizable`.
const STYLE_RESIZABLE: usize = 1 << 3;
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

pub(crate) fn supports(capability: Capability) -> bool {
    let Some(w) = window("is_supported") else { return false };
    match capability {
        Capability::SizeLimits | Capability::MaxSize | Capability::Resizable => !skinned(w),
        Capability::Title
        | Capability::RepresentedFile
        | Capability::Edited
        | Capability::AlwaysOnTop
        | Capability::MinimizeMaximize => true,
        // Answered by the crate from the full-screen seam.
        Capability::Fullscreen => false,
    }
}
