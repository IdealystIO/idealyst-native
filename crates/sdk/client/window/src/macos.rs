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
use std::cell::Cell;

use crate::{Backdrop, Capability, Frame, Insets, Size};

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

/// `NSVisualEffectMaterialWindowBackground` / `NSVisualEffectMaterialHUDWindow`.
const MATERIAL_WINDOW_BACKGROUND: isize = 12;
const MATERIAL_HUD_WINDOW: isize = 13;
/// `NSVisualEffectBlendingModeBehindWindow`, `NSVisualEffectStateActive`.
const BLEND_BEHIND_WINDOW: isize = 0;
const STATE_ACTIVE: isize = 1;
/// `NSViewWidthSizable | NSViewHeightSizable`.
const RESIZE_WITH_SUPERVIEW: usize = 2 | 16;
/// `NSWindowBelow`.
const BELOW: isize = -1;

runtime_tls::thread_local! {
    /// While a backdrop shows: the effect view (retained) and the window's
    /// own background colour (retained), to put back.
    static BACKDROP: Cell<Option<(*mut AnyObject, *mut AnyObject)>> = const { Cell::new(None) };
}

/// An `NSVisualEffectView` blending what is behind the window, placed under
/// the content view (in the window's frame view), so it shows wherever the
/// content is transparent. The window turns non-opaque with a clear
/// background, and the GPU host draws its surface see-through
/// (`runtime_shared::host::set_window_transparent`); the AppKit host's
/// views are already transparent where the app draws nothing.
pub(crate) fn set_backdrop(backdrop: Backdrop) {
    let Some(w) = window("set_backdrop") else { return };
    unsafe {
        let material = match backdrop {
            Backdrop::None => {
                if let Some((effect, background)) = BACKDROP.with(Cell::take) {
                    let _: () = msg_send![effect, removeFromSuperview];
                    let _: () = msg_send![effect, release];
                    let _: () = msg_send![w, setBackgroundColor: background];
                    let _: () = msg_send![background, release];
                    let _: () = msg_send![w, setOpaque: Bool::YES];
                }
                runtime_shared::host::set_window_transparent(false);
                return;
            }
            Backdrop::Material => MATERIAL_WINDOW_BACKGROUND,
            Backdrop::Blur => MATERIAL_HUD_WINDOW,
        };
        let effect = match BACKDROP.with(Cell::get) {
            Some((effect, _)) => effect,
            None => {
                let content: *mut AnyObject = msg_send![w, contentView];
                let frame_view: *mut AnyObject = if content.is_null() { content } else { msg_send![content, superview] };
                if frame_view.is_null() {
                    return;
                }
                let frame: objc2_foundation::NSRect = msg_send![content, frame];
                let effect: *mut AnyObject = msg_send![class!(NSVisualEffectView), alloc];
                let effect: *mut AnyObject = msg_send![effect, initWithFrame: frame];
                let _: () = msg_send![effect, setAutoresizingMask: RESIZE_WITH_SUPERVIEW];
                let _: () = msg_send![effect, setBlendingMode: BLEND_BEHIND_WINDOW];
                let _: () = msg_send![effect, setState: STATE_ACTIVE];
                let _: () = msg_send![frame_view, addSubview: effect, positioned: BELOW, relativeTo: content];
                let background: *mut AnyObject = msg_send![w, backgroundColor];
                let _: *mut AnyObject = msg_send![background, retain];
                let clear: *mut AnyObject = msg_send![class!(NSColor), clearColor];
                let _: () = msg_send![w, setBackgroundColor: clear];
                let _: () = msg_send![w, setOpaque: Bool::NO];
                BACKDROP.with(|b| b.set(Some((effect, background))));
                effect
            }
        };
        let _: () = msg_send![effect, setMaterial: material];
    }
    runtime_shared::host::set_window_transparent(true);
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
        | Capability::DragRegion
        | Capability::Backdrop(_) => true,
        // Answered by the crate from the full-screen seam.
        Capability::Fullscreen => false,
    }
}
