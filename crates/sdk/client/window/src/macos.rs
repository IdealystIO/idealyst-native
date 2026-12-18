//! macOS: the main `NSWindow`, on the AppKit host and the GPU host alike
//! (`runtime_shared::host::main_window`). Everything here is a property or a
//! method of the window, or a notification it posts: the crate never sets
//! its delegate, which the GPU host (winit's close request, the simulator
//! skins' size lock) owns.
//!
//! - **Close:** `performClose:`, the close button's own path, so the
//!   delegate's `windowShouldClose:` answers it (winit turns that into its
//!   close request).
//! - **State:** an observer of the window's notifications (resize, move,
//!   full screen, key and main, miniaturise) and of `NSApp`'s
//!   `effectiveAppearance` re-reads zoomed, full screen and key-or-main and
//!   reports them, and the button corner, to the crate.
//! - **Button placement:** the traffic lights live in the title bar's
//!   container view (`NSTitlebarContainerView`, the close button's
//!   grandparent). A placement makes the container as tall as the app's bar
//!   and centres the buttons in it, as Electron's `trafficLightPosition`
//!   does. AppKit lays the title bar out again on a resize, on leaving full
//!   screen and on an appearance change, which puts the buttons back, so the
//!   observer places them again each time (and once more on the next run
//!   loop turn, after AppKit's own pass). In full screen the buttons move to
//!   the bar the system slides down, which the crate leaves alone.
//! - **Title-bar tint:** a layer-backed view at the bottom of the title bar
//!   view, under the title and the buttons, with the title bar made
//!   transparent and its appearance set to dark or light for the text. Not
//!   the window's background colour: the AppKit host paints the app's
//!   background there (`set_app_background`) on every theme change.
//! - **Double-click on a drag region:** the event's click count, and the
//!   system's setting (`AppleActionOnDoubleClick`) for what it does.

use std::ffi::c_void;
use std::path::Path;

use objc2::encode::{Encode, Encoding, RefEncode};
use objc2::runtime::{AnyClass, AnyObject, Bool, ClassBuilder, Sel};
use objc2::{class, msg_send, sel};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
use runtime_shared::color::Rgba;
use runtime_shared::host::{main_window, NativeWindow};

use crate::policy::{insets_over_content, light_text_on, macos_double_click, DoubleClickAction, Limits, WindowState};
use std::cell::Cell;

use crate::{Backdrop, Capability, Frame, Insets, Size, SystemButtonPlacement};

// `NSWindow` is an AppKit class.
#[link(name = "AppKit", kind = "framework")]
extern "C" {}

/// `NSWindowStyleMaskResizable`.
const STYLE_RESIZABLE: usize = 1 << 3;
/// `NSWindowStyleMaskFullSizeContentView`: the content view spans the
/// title bar.
const STYLE_FULL_SIZE_CONTENT: usize = 1 << 15;
/// `NSWindowStyleMaskClosable`.
const STYLE_CLOSABLE: usize = 1 << 1;
/// `NSWindowStyleMaskFullScreen`.
const STYLE_FULL_SCREEN: usize = 1 << 14;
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

/// The main window from a notification: on the main thread already, and
/// nothing to warn about when it is gone.
fn current_window() -> Option<*mut AnyObject> {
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
        // A new title lays the title bar out again.
        relayout(w);
    }
}

pub(crate) fn set_edited(edited: bool) {
    let Some(w) = window("set_edited") else { return };
    unsafe {
        let _: () = msg_send![w, setDocumentEdited: Bool::new(edited)];
        relayout(w);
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
        // The proxy icon lays the title bar out again.
        relayout(w);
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
        relayout(w);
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
    FRAME.with(|f| f.set(frame));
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
        // The placement holds only for the hidden title bar, and the tint
        // only for the standard one.
        relayout(w);
        insets_now(w)
    }
}

/// The three system buttons, close first, when the window has them all.
unsafe fn buttons(w: *mut AnyObject) -> Option<[*mut AnyObject; 3]> {
    let mut out: [*mut AnyObject; 3] = [std::ptr::null_mut(); 3];
    for (slot, kind) in out.iter_mut().zip(SYSTEM_BUTTONS) {
        *slot = msg_send![w, standardWindowButton: kind];
        if slot.is_null() {
            return None;
        }
    }
    Some(out)
}

/// Whether the window is in full screen.
unsafe fn in_fullscreen(w: *mut AnyObject) -> bool {
    let mask: usize = msg_send![w, styleMask];
    mask & STYLE_FULL_SCREEN != 0
}

/// The space the system buttons take over the content now.
unsafe fn insets_now(w: *mut AnyObject) -> Insets {
    insets_over_content(FRAME.with(Cell::get), in_fullscreen(w), button_insets(w))
}

/// The traffic lights' corner of the content: the title bar's height (or the
/// bar a placement centres them in) at the top, and at the left the buttons'
/// right edge plus the margin before the first, so a header beside them
/// sits as far from them as they sit from the window's edge.
unsafe fn button_insets(w: *mut AnyObject) -> Insets {
    let view: *mut AnyObject = msg_send![w, contentView];
    if view.is_null() {
        return Insets::default();
    }
    let bounds: NSRect = msg_send![view, bounds];
    // The area clear of the title bar, which the content view now spans.
    let clear: NSRect = msg_send![w, contentLayoutRect];
    let mut top = (bounds.size.height - clear.size.height).max(0.0);
    if let Some(p) = placement_in_force() {
        top = top.max(f64::from(p.bar_height));
    }
    let mut span: Option<(f64, f64)> = None;
    for kind in SYSTEM_BUTTONS {
        let button: *mut AnyObject = msg_send![w, standardWindowButton: kind];
        if button.is_null() {
            continue;
        }
        let parent: *mut AnyObject = msg_send![button, superview];
        let frame: NSRect = msg_send![button, frame];
        let r: NSRect = msg_send![view, convertRect: frame, fromView: parent];
        let (lo, hi) = (r.origin.x, r.origin.x + r.size.width);
        span = Some(span.map_or((lo, hi), |(a, b)| (a.min(lo), b.max(hi))));
    }
    let left = span.map_or(0.0, |(lo, hi)| hi + lo.max(0.0));
    Insets { top: top as f32, right: 0.0, bottom: 0.0, left: left as f32 }
}

/// The placement, while the frame is the hidden title bar.
fn placement_in_force() -> Option<SystemButtonPlacement> {
    (FRAME.with(Cell::get) == Frame::HiddenTitleBar).then(|| PLACEMENT.with(Cell::get)).flatten()
}

/// The system's own layout of the buttons, read before the first move, to
/// give them back.
#[derive(Clone, Copy)]
struct SystemLayout {
    container_height: f64,
    origins: [NSPoint; 3],
}

/// Put the buttons where the placement says, or back where the system had
/// them; and attach or detach the title-bar tint. Run after anything that
/// lays the title bar out again.
unsafe fn relayout(w: *mut AnyObject) {
    place_buttons(w);
    apply_tint(w);
}

unsafe fn place_buttons(w: *mut AnyObject) {
    // In full screen the buttons are in the bar the system slides down.
    if in_fullscreen(w) {
        return;
    }
    let Some(buttons) = buttons(w) else { return };
    let titlebar: *mut AnyObject = msg_send![buttons[0], superview];
    let container: *mut AnyObject = if titlebar.is_null() { titlebar } else { msg_send![titlebar, superview] };
    let frame_view: *mut AnyObject = if container.is_null() { container } else { msg_send![container, superview] };
    if frame_view.is_null() {
        return;
    }
    let window_height = {
        let b: NSRect = msg_send![frame_view, bounds];
        b.size.height
    };
    let frame_of = |v: *mut AnyObject| -> NSRect { msg_send![v, frame] };
    match placement_in_force() {
        Some(p) => {
            if SYSTEM_LAYOUT.with(Cell::get).is_none() {
                let layout = SystemLayout {
                    container_height: frame_of(container).size.height,
                    origins: buttons.map(|b| frame_of(b).origin),
                };
                SYSTEM_LAYOUT.with(|l| l.set(Some(layout)));
            }
            let system = SYSTEM_LAYOUT.with(Cell::get).expect("saved above");
            let close = frame_of(buttons[0]);
            let next = frame_of(buttons[1]);
            let gap = next.origin.x - (close.origin.x + close.size.width);
            let mut bar = frame_of(container);
            bar.size.height = f64::from(p.bar_height).max(close.size.height);
            bar.origin.y = window_height - bar.size.height;
            let _: () = msg_send![container, setFrame: bar];
            let y = ((bar.size.height - close.size.height) / 2.0).round();
            let mut x = p.leading.map_or(system.origins[0].x, f64::from);
            for b in buttons {
                let _: () = msg_send![b, setFrameOrigin: NSPoint::new(x, y)];
                x += close.size.width + gap;
            }
        }
        None => {
            let Some(system) = SYSTEM_LAYOUT.with(Cell::take) else { return };
            let mut bar = frame_of(container);
            bar.size.height = system.container_height;
            bar.origin.y = window_height - system.container_height;
            let _: () = msg_send![container, setFrame: bar];
            for (b, origin) in buttons.into_iter().zip(system.origins) {
                let _: () = msg_send![b, setFrameOrigin: origin];
            }
        }
    }
    if HIDDEN_FOR_EXIT.with(|h| h.replace(false)) {
        let _: () = msg_send![container, setHidden: Bool::NO];
    }
}

/// A `CGColorRef`, for the tint view's layer.
#[repr(transparent)]
#[derive(Clone, Copy)]
struct CgColor(*const c_void);

// SAFETY: a `CGColorRef` is a pointer to the opaque `CGColor` struct, which
// is how AppKit and Core Animation declare it.
unsafe impl Encode for CgColor {
    const ENCODING: Encoding = Encoding::Pointer(&Encoding::Struct("CGColor", &[]));
}
unsafe impl RefEncode for CgColor {
    const ENCODING_REF: Encoding = Encoding::Pointer(&Self::ENCODING);
}

/// `NSViewWidthSizable | NSViewHeightSizable`, `NSWindowBelow`.
const FILL_SUPERVIEW: usize = 2 | 16;
const ORDER_BELOW: isize = -1;

unsafe fn apply_tint(w: *mut AnyObject) {
    let tint = if FRAME.with(Cell::get) == Frame::Standard { TINT.with(Cell::get) } else { None };
    let view = TINT_VIEW.with(Cell::get);
    let Some(rgba) = tint else {
        if view.is_null() {
            return;
        }
        let tinted: *mut AnyObject = msg_send![view, superview];
        if tinted.is_null() {
            return;
        }
        let _: () = msg_send![view, removeFromSuperview];
        let _: () = msg_send![tinted, setAppearance: std::ptr::null::<AnyObject>()];
        // The hidden frames keep their own transparent title bar.
        if FRAME.with(Cell::get) == Frame::Standard {
            let _: () = msg_send![w, setTitlebarAppearsTransparent: Bool::NO];
        }
        return;
    };
    let close: *mut AnyObject = msg_send![w, standardWindowButton: SYSTEM_BUTTONS[0]];
    let titlebar: *mut AnyObject = if close.is_null() { close } else { msg_send![close, superview] };
    if titlebar.is_null() {
        return;
    }
    let bounds: NSRect = msg_send![titlebar, bounds];
    let view = if view.is_null() {
        let v: *mut AnyObject = msg_send![class!(NSView), alloc];
        let v: *mut AnyObject = msg_send![v, initWithFrame: bounds];
        let _: () = msg_send![v, setWantsLayer: Bool::YES];
        let _: () = msg_send![v, setAutoresizingMask: FILL_SUPERVIEW];
        TINT_VIEW.with(|t| t.set(v));
        v
    } else {
        view
    };
    let [r, g, b, a] = rgba.to_srgb_f32();
    let color: *mut AnyObject = msg_send![
        class!(NSColor),
        colorWithSRGBRed: f64::from(r),
        green: f64::from(g),
        blue: f64::from(b),
        alpha: f64::from(a)
    ];
    let cg: CgColor = msg_send![color, CGColor];
    let layer: *mut AnyObject = msg_send![view, layer];
    if !layer.is_null() {
        let _: () = msg_send![layer, setBackgroundColor: cg];
    }
    let parent: *mut AnyObject = msg_send![view, superview];
    if parent != titlebar {
        // AppKit rebuilt the title bar (a style change, full screen): move
        // the tint into the new one, under the title and the buttons.
        let _: () = msg_send![view, removeFromSuperview];
        let _: () = msg_send![titlebar, addSubview: view, positioned: ORDER_BELOW, relativeTo: std::ptr::null::<AnyObject>()];
    }
    let _: () = msg_send![view, setFrame: bounds];
    let _: () = msg_send![w, setTitlebarAppearsTransparent: Bool::YES];
    let name = NSString::from_str(if light_text_on(rgba) { APPEARANCE_DARK } else { APPEARANCE_LIGHT });
    let appearance: *mut AnyObject = msg_send![class!(NSAppearance), appearanceNamed: &*name];
    let _: () = msg_send![titlebar, setAppearance: appearance];
}

/// `NSAppearanceNameDarkAqua` / `NSAppearanceNameAqua`: the title and the
/// buttons drawn for a dark or a light bar.
const APPEARANCE_DARK: &str = "NSAppearanceNameDarkAqua";
const APPEARANCE_LIGHT: &str = "NSAppearanceNameAqua";

pub(crate) fn set_system_button_placement(placement: Option<SystemButtonPlacement>) -> Insets {
    PLACEMENT.with(|p| p.set(placement));
    let Some(w) = window("set_system_button_placement") else { return Insets::default() };
    unsafe {
        // AppKit lays the title bar out again on its own: follow it.
        observe(w);
        relayout(w);
        insets_now(w)
    }
}

pub(crate) fn set_title_bar_color(color: Option<Rgba>) {
    TINT.with(|t| t.set(color));
    let Some(w) = window("set_title_bar_color") else { return };
    unsafe {
        observe(w);
        relayout(w);
    }
}

pub(crate) fn close() {
    let Some(w) = window("close") else { return };
    unsafe {
        let _: () = msg_send![w, performClose: std::ptr::null::<AnyObject>()];
    }
}

pub(crate) fn watch() -> Option<WindowState> {
    let w = window("watch")?;
    unsafe {
        observe(w);
        Some(read_state(w))
    }
}

unsafe fn read_state(w: *mut AnyObject) -> WindowState {
    let fullscreen = in_fullscreen(w);
    let zoomed: bool = msg_send![w, isZoomed];
    let key: bool = msg_send![w, isKeyWindow];
    let main: bool = msg_send![w, isMainWindow];
    WindowState { maximized: zoomed && !fullscreen, fullscreen, active: key || main }
}

/// The notifications after which the state may have changed or AppKit may
/// have laid the title bar out again.
const CHANGES: [&str; 13] = [
    "NSWindowDidResizeNotification",
    "NSWindowDidEndLiveResizeNotification",
    "NSWindowDidMoveNotification",
    "NSWindowDidEnterFullScreenNotification",
    "NSWindowDidExitFullScreenNotification",
    "NSWindowDidBecomeKeyNotification",
    "NSWindowDidResignKeyNotification",
    "NSWindowDidBecomeMainNotification",
    "NSWindowDidResignMainNotification",
    "NSWindowDidMiniaturizeNotification",
    "NSWindowDidDeminiaturizeNotification",
    "NSWindowDidChangeBackingPropertiesNotification",
    "NSWindowDidChangeScreenNotification",
];
const WILL_EXIT_FULL_SCREEN: &str = "NSWindowWillExitFullScreenNotification";
const WILL_CLOSE: &str = "NSWindowWillCloseNotification";
/// The observer's class: registered once per process, at run time, so the
/// crate needs no Objective-C build step.
const OBSERVER_CLASS: &str = "IdealystWindowSdkObserver";

extern "C" fn on_window_changed(this: &AnyObject, _cmd: Sel, _note: *mut AnyObject) {
    refresh();
    refresh_again_later(this);
}

extern "C" fn on_will_exit_full_screen(_this: &AnyObject, _cmd: Sel, _note: *mut AnyObject) {
    // The buttons come back from the full-screen bar at the system's place
    // and would jump to the placement: keep them out of sight until they are
    // placed, on the exit notification.
    let Some(w) = current_window() else { return };
    if placement_in_force().is_none() {
        return;
    }
    unsafe {
        let Some(buttons) = buttons(w) else { return };
        let titlebar: *mut AnyObject = msg_send![buttons[0], superview];
        let container: *mut AnyObject = if titlebar.is_null() { titlebar } else { msg_send![titlebar, superview] };
        if !container.is_null() {
            let _: () = msg_send![container, setHidden: Bool::YES];
            HIDDEN_FOR_EXIT.with(|h| h.set(true));
        }
    }
}

extern "C" fn on_will_close(this: &AnyObject, _cmd: Sel, note: *mut AnyObject) {
    unsafe {
        let w: *mut AnyObject = msg_send![note, object];
        let center: *mut AnyObject = msg_send![class!(NSNotificationCenter), defaultCenter];
        let _: () = msg_send![center, removeObserver: this, name: std::ptr::null::<AnyObject>(), object: w];
    }
    WATCHED.with(|c| c.set(std::ptr::null_mut()));
}

extern "C" fn on_appearance_changed(
    this: &AnyObject,
    _cmd: Sel,
    _key: *mut AnyObject,
    _object: *mut AnyObject,
    _change: *mut AnyObject,
    _context: *mut c_void,
) {
    refresh();
    refresh_again_later(this);
}

extern "C" fn on_refresh_later(_this: &AnyObject, _cmd: Sel) {
    refresh();
}

/// Place the buttons and the tint again, and report the state and the
/// button corner: after a notification.
fn refresh() {
    let Some(w) = current_window() else { return };
    unsafe {
        relayout(w);
        crate::report_state(read_state(w));
        crate::report_insets(insets_now(w));
    }
}

/// Once more on the next run loop turn: some of AppKit's own title-bar
/// passes (an appearance change, leaving full screen) run after the
/// notification. One pending at a time.
fn refresh_again_later(observer: &AnyObject) {
    unsafe {
        let _: () = msg_send![
            class!(NSObject),
            cancelPreviousPerformRequestsWithTarget: observer,
            selector: sel!(idealystRefreshLater),
            object: std::ptr::null::<AnyObject>()
        ];
        let _: () = msg_send![
            observer,
            performSelector: sel!(idealystRefreshLater),
            withObject: std::ptr::null::<AnyObject>(),
            afterDelay: 0.0f64
        ];
    }
}

/// The observer, made on first use and kept for the life of the UI thread
/// (the notification centre and `NSApp`'s key-value observing hold it
/// unretained).
fn observer() -> *mut AnyObject {
    let existing = OBSERVER.with(Cell::get);
    if !existing.is_null() {
        return existing;
    }
    let class: &AnyClass = match ClassBuilder::new(OBSERVER_CLASS, class!(NSObject)) {
        Some(mut builder) => unsafe {
            builder.add_method(
                sel!(idealystWindowChanged:),
                on_window_changed as extern "C" fn(_, _, _),
            );
            builder.add_method(
                sel!(idealystWillExitFullScreen:),
                on_will_exit_full_screen as extern "C" fn(_, _, _),
            );
            builder.add_method(sel!(idealystWillClose:), on_will_close as extern "C" fn(_, _, _));
            builder.add_method(sel!(idealystRefreshLater), on_refresh_later as extern "C" fn(_, _));
            builder.add_method(
                sel!(observeValueForKeyPath:ofObject:change:context:),
                on_appearance_changed as extern "C" fn(_, _, _, _, _, _),
            );
            builder.register()
        },
        // Registered already, by another copy of this crate in the process.
        None => AnyClass::get(OBSERVER_CLASS).expect("the observer class is registered"),
    };
    let observer: *mut AnyObject = unsafe { msg_send![class, new] };
    OBSERVER.with(|o| o.set(observer));
    unsafe {
        let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        let key = NSString::from_str("effectiveAppearance");
        let _: () = msg_send![
            app,
            addObserver: observer,
            forKeyPath: &*key,
            options: 0usize,
            context: std::ptr::null_mut::<c_void>()
        ];
    }
    observer
}

/// Follow `w`'s notifications, once per window.
unsafe fn observe(w: *mut AnyObject) {
    if WATCHED.with(Cell::get) == w {
        return;
    }
    let observer = observer();
    let center: *mut AnyObject = msg_send![class!(NSNotificationCenter), defaultCenter];
    let previous = WATCHED.with(|c| c.replace(w));
    if !previous.is_null() {
        let _: () = msg_send![center, removeObserver: observer, name: std::ptr::null::<AnyObject>(), object: previous];
    }
    let add = |name: &str, selector: Sel| {
        let name = NSString::from_str(name);
        let _: () = msg_send![center, addObserver: observer, selector: selector, name: &*name, object: w];
    };
    for name in CHANGES {
        add(name, sel!(idealystWindowChanged:));
    }
    add(WILL_EXIT_FULL_SCREEN, sel!(idealystWillExitFullScreen:));
    add(WILL_CLOSE, sel!(idealystWillClose:));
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
        // The second press of a double-click does what a double-click on
        // the title bar does, by the reader's setting.
        let clicks: isize = msg_send![event, clickCount];
        if clicks >= 2 && clicks % 2 == 0 {
            match double_click_action() {
                DoubleClickAction::ToggleMaximize => {
                    let _: () = msg_send![w, zoom: std::ptr::null::<AnyObject>()];
                }
                DoubleClickAction::Minimize => {
                    let _: () = msg_send![w, miniaturize: std::ptr::null::<AnyObject>()];
                }
                DoubleClickAction::Nothing => {}
            }
            return true;
        }
        let _: () = msg_send![w, performWindowDragWithEvent: event];
    }
    true
}

/// System Settings › Desktop & Dock › "Double-click a window's title bar
/// to", read when it is used, so a change applies at once.
unsafe fn double_click_action() -> DoubleClickAction {
    let defaults: *mut AnyObject = msg_send![class!(NSUserDefaults), standardUserDefaults];
    let key = NSString::from_str("AppleActionOnDoubleClick");
    let action: *mut NSString = msg_send![defaults, stringForKey: &*key];
    let action = action.as_ref().map(|a| a.to_string());
    let legacy_key = NSString::from_str("AppleMiniaturizeOnDoubleClick");
    let legacy_set: *mut AnyObject = msg_send![defaults, objectForKey: &*legacy_key];
    let legacy = if legacy_set.is_null() {
        None
    } else {
        let on: bool = msg_send![defaults, boolForKey: &*legacy_key];
        Some(on)
    };
    macos_double_click(action.as_deref(), legacy)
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
    /// The frame last set, which the placement and the tint depend on.
    static FRAME: Cell<Frame> = const { Cell::new(Frame::Standard) };
    /// The app's placement of the system buttons.
    static PLACEMENT: Cell<Option<SystemButtonPlacement>> = const { Cell::new(None) };
    /// Where the system had the buttons, while they are placed.
    static SYSTEM_LAYOUT: Cell<Option<SystemLayout>> = const { Cell::new(None) };
    /// The buttons' container is hidden while leaving full screen.
    static HIDDEN_FOR_EXIT: Cell<bool> = const { Cell::new(false) };
    /// The title-bar tint, and its view (retained, null until first made).
    static TINT: Cell<Option<Rgba>> = const { Cell::new(None) };
    static TINT_VIEW: Cell<*mut AnyObject> = const { Cell::new(std::ptr::null_mut()) };
    /// The notification observer (retained for the thread's life), and the
    /// window it follows (null: none).
    static OBSERVER: Cell<*mut AnyObject> = const { Cell::new(std::ptr::null_mut()) };
    static WATCHED: Cell<*mut AnyObject> = const { Cell::new(std::ptr::null_mut()) };
}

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
        | Capability::Backdrop(_)
        | Capability::State
        | Capability::SystemButtonPlacement
        | Capability::TitleBarColor => true,
        Capability::Close => unsafe {
            let mask: usize = msg_send![w, styleMask];
            mask & STYLE_CLOSABLE != 0
        },
        // Answered by the crate from the full-screen seam.
        Capability::Fullscreen => false,
    }
}
