//! Windows: the main `HWND` (`runtime_shared::host::main_window`), on the
//! Win32 host and the GPU host.
//!
//! - **Title:** `SetWindowTextW`.
//! - **Size limits:** the window procedure is chained to answer
//!   `WM_GETMINMAXINFO` after the host's own procedure: the content limits,
//!   at the window's DPI, plus the frame `AdjustWindowRectExForDpi` gives.
//! - **Resizable:** `WS_THICKFRAME` and `WS_MAXIMIZEBOX`, then
//!   `SWP_FRAMECHANGED`.
//! - **Always on top:** `HWND_TOPMOST` / `HWND_NOTOPMOST`.
//! - **Minimise / maximise / restore:** `ShowWindow`.
//!
//! - **Frameless:** `WS_CAPTION` off (the thick frame stays, so the edges
//!   still resize), back on for the standard frame.
//! - **Drag region:** a press hands itself to the system's caption drag
//!   (`ReleaseCapture`, then `WM_NCLBUTTONDOWN` with `HTCAPTION`). The
//!   second press of a double-click (within `GetDoubleClickTime` and
//!   `SM_CXDOUBLECLK`) maximises the window, or restores a maximised one, as
//!   a double-click on a caption does.
//! - **Close:** `WM_CLOSE`, what the close button ends in, so the host's
//!   window procedure answers it as it answers the button.
//! - **State:** the chained window procedure re-reads it after `WM_SIZE`,
//!   `WM_WINDOWPOSCHANGED`, `WM_STYLECHANGED` and `WM_ACTIVATE`: maximised
//!   is `IsZoomed`; full screen is a window without caption or thick frame
//!   covering its monitor (Win32 has no full-screen state; that is what the
//!   hosts' full-screen setters make); active follows `WM_ACTIVATE`.
//! - **Title-bar colour:** `DWMWA_CAPTION_COLOR` and `DWMWA_TEXT_COLOR`,
//!   Windows 11 only; Windows 10 refuses them, and `is_supported` asks DWM.
//!
//! No represented file or edited dot: Windows has neither. No hidden title
//! bar yet: it needs DWM's custom frame (`WM_NCCALCSIZE`,
//! `DwmExtendFrameIntoClientArea`, `DwmDefWindowProc` hit tests), which has
//! not been run on Windows; `is_supported` answers `false` for it. No
//! backdrop yet either: Mica and Acrylic (`DWMWA_SYSTEMBACKDROP_TYPE`) show
//! only where the client area lets DWM's backdrop through, and the Win32
//! host blits its scene opaque over the whole client area; the host change
//! that composites it has not been run on Windows.

use std::cell::Cell;
use std::ffi::c_void;
use std::path::Path;

use std::cell::RefCell;

use runtime_shared::color::Rgba;
use runtime_shared::host::{main_window, NativeWindow};
use windows::core::HSTRING;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_CAPTION_COLOR, DWMWA_COLOR_DEFAULT, DWMWA_TEXT_COLOR};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, GetDoubleClickTime, ReleaseCapture, VK_LBUTTON};
use windows::Win32::UI::WindowsAndMessaging::{
    CallWindowProcW, GetClientRect, GetCursorPos, GetForegroundWindow, GetMenu, GetMessageTime, GetSystemMetrics,
    GetWindowLongPtrW, GetWindowRect, IsZoomed, PostMessageW, SendMessageW, SetWindowLongPtrW, SetWindowPos,
    SetWindowTextW, ShowWindow, GWLP_WNDPROC, GWL_EXSTYLE, GWL_STYLE, HTCAPTION, HWND_NOTOPMOST, HWND_TOPMOST,
    MINMAXINFO, SM_CXDOUBLECLK, SM_CYDOUBLECLK, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_NOZORDER, SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE, WA_INACTIVE, WINDOW_EX_STYLE, WINDOW_STYLE, WM_ACTIVATE,
    WM_CLOSE, WM_GETMINMAXINFO, WM_NCLBUTTONDOWN, WM_SIZE, WM_STYLECHANGED, WM_WINDOWPOSCHANGED, WS_CAPTION,
    WS_MAXIMIZEBOX, WS_THICKFRAME,
};

use crate::policy::{light_text_on, DoubleClick, Limits, Press, WindowState};
use crate::{Backdrop, Capability, Frame, Insets, Size, SystemButtonPlacement};

type WndProc = unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT;

/// The DPI at which a logical pixel is one device pixel.
const BASE_DPI: f32 = 96.0;

runtime_tls::thread_local! {
    static LIMITS: Cell<Limits> = const { Cell::new(Limits { min: None, max: None }) };
    /// The window whose procedure is chained, and the procedure it had.
    static HOOKED: Cell<Option<(isize, isize)>> = const { Cell::new(None) };
    /// Whether the window is the active one, from `WM_ACTIVATE`.
    static ACTIVE: Cell<bool> = const { Cell::new(true) };
    /// The last press on a drag region, to tell a double-click.
    static PRESSES: RefCell<DoubleClick> = RefCell::new(DoubleClick::default());
    /// Whether DWM takes a caption colour here (Windows 11); asked once.
    static CAPTION_COLOR: Cell<Option<bool>> = const { Cell::new(None) };
}

fn window() -> Option<HWND> {
    match main_window() {
        Some(NativeWindow::Win32(h)) => Some(HWND(h as *mut c_void)),
        _ => None,
    }
}

pub(crate) fn set_title(title: &str) {
    let Some(hwnd) = window() else { return };
    unsafe {
        let _ = SetWindowTextW(hwnd, &HSTRING::from(title));
    }
}

/// Windows has no edited dot.
pub(crate) fn set_edited(_edited: bool) {}

/// Windows has no represented file.
pub(crate) fn set_represented_file(_path: Option<&Path>) {}

/// The window size (frame included, device px) that holds `content`
/// logical px at the window's DPI.
unsafe fn outer(hwnd: HWND, content: Size) -> (i32, i32) {
    let dpi = GetDpiForWindow(hwnd);
    let scale = if dpi == 0 { 1.0 } else { dpi as f32 / BASE_DPI };
    let mut rect = RECT {
        left: 0,
        top: 0,
        right: (content.width * scale).round() as i32,
        bottom: (content.height * scale).round() as i32,
    };
    let style = WINDOW_STYLE(GetWindowLongPtrW(hwnd, GWL_STYLE) as u32);
    let ex = WINDOW_EX_STYLE(GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32);
    let has_menu = !GetMenu(hwnd).is_invalid();
    let _ = AdjustWindowRectExForDpi(&mut rect, style, has_menu, ex, dpi.max(1));
    (rect.right - rect.left, rect.bottom - rect.top)
}

/// The procedure chained behind the host's: size limits, and the state the
/// crate reports.
unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let previous = HOOKED.with(Cell::get).map_or(0, |(_, p)| p);
    // SAFETY: `previous` is the procedure `hook` replaced, still valid.
    let previous: Option<WndProc> = std::mem::transmute::<isize, Option<WndProc>>(previous);
    let result = CallWindowProcW(previous, hwnd, msg, wparam, lparam);
    if msg == WM_ACTIVATE {
        ACTIVE.with(|a| a.set((wparam.0 & 0xFFFF) as u32 != WA_INACTIVE));
    }
    if matches!(msg, WM_SIZE | WM_WINDOWPOSCHANGED | WM_STYLECHANGED | WM_ACTIVATE) {
        crate::report_state(read_state(hwnd));
    }
    if msg == WM_GETMINMAXINFO && lparam.0 != 0 {
        let limits = LIMITS.with(Cell::get);
        let info = &mut *(lparam.0 as *mut MINMAXINFO);
        if let Some(min) = limits.min {
            let (w, h) = outer(hwnd, min);
            info.ptMinTrackSize.x = info.ptMinTrackSize.x.max(w);
            info.ptMinTrackSize.y = info.ptMinTrackSize.y.max(h);
        }
        if let Some(max) = limits.max {
            let (w, h) = outer(hwnd, max);
            info.ptMaxTrackSize.x = w.max(info.ptMinTrackSize.x);
            info.ptMaxTrackSize.y = h.max(info.ptMinTrackSize.y);
        }
        return LRESULT(0);
    }
    result
}

/// Chain `hwnd`'s procedure, once per window.
unsafe fn hook(hwnd: HWND) {
    if HOOKED.with(Cell::get).is_some_and(|(h, _)| h == hwnd.0 as isize) {
        return;
    }
    let previous = SetWindowLongPtrW(hwnd, GWLP_WNDPROC, window_proc as *const () as isize);
    HOOKED.with(|c| c.set(Some((hwnd.0 as isize, previous))));
    ACTIVE.with(|a| a.set(GetForegroundWindow() == hwnd));
}

unsafe fn read_state(hwnd: HWND) -> WindowState {
    let maximized = IsZoomed(hwnd).as_bool();
    WindowState { maximized, fullscreen: !maximized && covers_its_monitor(hwnd), active: ACTIVE.with(Cell::get) }
}

/// A window without caption or thick frame over its whole monitor: what the
/// hosts' full-screen setters make, Win32 having no full-screen state.
unsafe fn covers_its_monitor(hwnd: HWND) -> bool {
    let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
    if style & (WS_CAPTION.0 | WS_THICKFRAME.0) != 0 {
        return false;
    }
    let mut rect = RECT::default();
    if GetWindowRect(hwnd, &mut rect).is_err() {
        return false;
    }
    let mut monitor = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    if !GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut monitor).as_bool() {
        return false;
    }
    rect == monitor.rcMonitor
}

pub(crate) fn set_size_limits(limits: Limits) {
    LIMITS.with(|c| c.set(limits));
    let Some(hwnd) = window() else { return };
    unsafe {
        hook(hwnd);
        // The limits bind the next resize; a window already outside them is
        // brought inside now.
        let mut client = RECT::default();
        if GetClientRect(hwnd, &mut client).is_err() {
            return;
        }
        let dpi = GetDpiForWindow(hwnd);
        let scale = if dpi == 0 { 1.0 } else { dpi as f32 / BASE_DPI };
        let now = Size::new((client.right - client.left) as f32 / scale, (client.bottom - client.top) as f32 / scale);
        let fit = limits.clamp(now);
        if fit != now {
            let (w, h) = outer(hwnd, fit);
            let _ = SetWindowPos(hwnd, None, 0, 0, w, h, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
        }
    }
}

pub(crate) fn set_resizable(on: bool) {
    let Some(hwnd) = window() else { return };
    unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
        let bits = WS_THICKFRAME.0 | WS_MAXIMIZEBOX.0;
        let style = if on { style | bits } else { style & !bits };
        SetWindowLongPtrW(hwnd, GWL_STYLE, style as isize);
        let _ = SetWindowPos(
            hwnd,
            None,
            0,
            0,
            0,
            0,
            SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

pub(crate) fn set_always_on_top(on: bool) {
    let Some(hwnd) = window() else { return };
    unsafe {
        let after = if on { HWND_TOPMOST } else { HWND_NOTOPMOST };
        let _ = SetWindowPos(hwnd, Some(after), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
    }
}

pub(crate) fn minimize() {
    if let Some(hwnd) = window() {
        unsafe {
            let _ = ShowWindow(hwnd, SW_MINIMIZE);
        }
    }
}

pub(crate) fn maximize() {
    if let Some(hwnd) = window() {
        unsafe {
            let _ = ShowWindow(hwnd, SW_MAXIMIZE);
        }
    }
}

/// `SW_RESTORE` brings back a minimised window, and returns a maximised one
/// to its size before.
pub(crate) fn restore() {
    if let Some(hwnd) = window() {
        unsafe {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
    }
}

pub(crate) fn set_frame(frame: Frame) -> Insets {
    let Some(hwnd) = window() else { return Insets::default() };
    let caption = match frame {
        Frame::Standard => true,
        Frame::Frameless => false,
        // Not supported yet (see the module docs): left as it is.
        Frame::HiddenTitleBar => return Insets::default(),
    };
    unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
        let style = if caption { style | WS_CAPTION.0 } else { style & !WS_CAPTION.0 };
        SetWindowLongPtrW(hwnd, GWL_STYLE, style as isize);
        let _ = SetWindowPos(
            hwnd,
            None,
            0,
            0,
            0,
            0,
            SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
    // No system button sits over the content in either frame.
    Insets::default()
}

/// Hand the press being dispatched to the system's caption drag, which runs
/// its own loop until the button goes up. Only while the left button is
/// really down: a synthesised press (the Robot) has nothing to drag with.
pub(crate) fn begin_drag(_x: f32, _y: f32) -> bool {
    let Some(hwnd) = window() else { return false };
    unsafe {
        if GetAsyncKeyState(i32::from(VK_LBUTTON.0)) as u16 & 0x8000 == 0 {
            return false;
        }
        let mut at = POINT::default();
        if GetCursorPos(&mut at).is_err() {
            return false;
        }
        // The second press of a double-click maximises, or restores, as a
        // double-click on a caption does; a window that doesn't resize
        // stays as it is.
        let press = Press { at_ms: u64::from(GetMessageTime() as u32), x: at.x as f32, y: at.y as f32 };
        let distance = (GetSystemMetrics(SM_CXDOUBLECLK).max(GetSystemMetrics(SM_CYDOUBLECLK)) / 2) as f32;
        if PRESSES.with(|p| p.borrow_mut().press(press, u64::from(GetDoubleClickTime()), distance)) {
            let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
            if style & WS_THICKFRAME.0 != 0 {
                let _ = ShowWindow(hwnd, if IsZoomed(hwnd).as_bool() { SW_RESTORE } else { SW_MAXIMIZE });
            }
            return true;
        }
        let _ = ReleaseCapture();
        let packed = ((at.y as u32 & 0xffff) << 16) | (at.x as u32 & 0xffff);
        SendMessageW(hwnd, WM_NCLBUTTONDOWN, Some(WPARAM(HTCAPTION as usize)), Some(LPARAM(packed as isize)));
    }
    true
}

/// Not yet (see the module docs).
pub(crate) fn set_backdrop(_backdrop: Backdrop) {}

pub(crate) fn close() {
    if let Some(hwnd) = window() {
        unsafe {
            let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
}

pub(crate) fn watch() -> Option<WindowState> {
    let hwnd = window()?;
    unsafe {
        hook(hwnd);
        Some(read_state(hwnd))
    }
}

/// No system button sits over the content on Windows yet (the hidden title
/// bar is pending), so there is nothing to place.
pub(crate) fn set_system_button_placement(_placement: Option<SystemButtonPlacement>) -> Insets {
    Insets::default()
}

/// A `COLORREF` (`0x00BBGGRR`).
fn colorref(c: Rgba) -> COLORREF {
    COLORREF(u32::from(c.r) | (u32::from(c.g) << 8) | (u32::from(c.b) << 16))
}

/// Set one DWM colour attribute; whether DWM took it.
unsafe fn dwm_color(hwnd: HWND, attribute: windows::Win32::Graphics::Dwm::DWMWINDOWATTRIBUTE, value: u32) -> bool {
    DwmSetWindowAttribute(hwnd, attribute, std::ptr::from_ref(&value).cast(), std::mem::size_of::<u32>() as u32).is_ok()
}

/// The caption in `color` and its text black or white to read on it, or the
/// system's own with `None`.
pub(crate) fn set_title_bar_color(color: Option<Rgba>) {
    let Some(hwnd) = window() else { return };
    let (caption, text) = match color {
        Some(c) => (colorref(c).0, if light_text_on(c) { 0x00FF_FFFF } else { 0 }),
        None => (DWMWA_COLOR_DEFAULT, DWMWA_COLOR_DEFAULT),
    };
    unsafe {
        let took = dwm_color(hwnd, DWMWA_CAPTION_COLOR, caption);
        CAPTION_COLOR.with(|c| c.set(Some(took)));
        if took {
            dwm_color(hwnd, DWMWA_TEXT_COLOR, text);
        }
    }
}

/// Whether DWM takes a caption colour: asked by setting the default, which
/// changes nothing, once.
fn caption_color_supported(hwnd: HWND) -> bool {
    if let Some(known) = CAPTION_COLOR.with(Cell::get) {
        return known;
    }
    let took = unsafe { dwm_color(hwnd, DWMWA_CAPTION_COLOR, DWMWA_COLOR_DEFAULT) };
    CAPTION_COLOR.with(|c| c.set(Some(took)));
    took
}

pub(crate) fn supports(capability: Capability) -> bool {
    let Some(hwnd) = window() else { return false };
    match capability {
        Capability::TitleBarColor => caption_color_supported(hwnd),
        Capability::Close | Capability::State => true,
        Capability::SystemButtonPlacement => false,
        Capability::Title
        | Capability::SizeLimits
        | Capability::MaxSize
        | Capability::Resizable
        | Capability::AlwaysOnTop
        | Capability::MinimizeMaximize
        | Capability::Frame(Frame::Standard | Frame::Frameless)
        | Capability::DragRegion => true,
        Capability::RepresentedFile
        | Capability::Edited
        | Capability::Frame(Frame::HiddenTitleBar)
        | Capability::Backdrop(_) => false,
        // Answered by the crate from the full-screen seam.
        Capability::Fullscreen => false,
    }
}
