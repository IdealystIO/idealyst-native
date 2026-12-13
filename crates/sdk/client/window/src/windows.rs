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
//!   (`ReleaseCapture`, then `WM_NCLBUTTONDOWN` with `HTCAPTION`).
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

use runtime_shared::host::{main_window, NativeWindow};
use windows::core::HSTRING;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Foundation::POINT;
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, ReleaseCapture, VK_LBUTTON};
use windows::Win32::UI::WindowsAndMessaging::{
    CallWindowProcW, GetClientRect, GetCursorPos, SendMessageW, HTCAPTION, WM_NCLBUTTONDOWN, WS_CAPTION, GetMenu, GetWindowLongPtrW, SetWindowLongPtrW, SetWindowPos,
    SetWindowTextW, ShowWindow, GWLP_WNDPROC, GWL_EXSTYLE, GWL_STYLE, HWND_NOTOPMOST, HWND_TOPMOST, MINMAXINFO,
    SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE,
    WINDOW_EX_STYLE, WINDOW_STYLE, WM_GETMINMAXINFO, WS_MAXIMIZEBOX, WS_THICKFRAME,
};

use crate::policy::Limits;
use crate::{Backdrop, Capability, Frame, Insets, Size};

type WndProc = unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT;

/// The DPI at which a logical pixel is one device pixel.
const BASE_DPI: f32 = 96.0;

runtime_tls::thread_local! {
    static LIMITS: Cell<Limits> = const { Cell::new(Limits { min: None, max: None }) };
    /// The window whose procedure is chained, and the procedure it had.
    static HOOKED: Cell<Option<(isize, isize)>> = const { Cell::new(None) };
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

unsafe extern "system" fn limits_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let previous = HOOKED.with(Cell::get).map_or(0, |(_, p)| p);
    // SAFETY: `previous` is the procedure `hook` replaced, still valid.
    let previous: Option<WndProc> = std::mem::transmute::<isize, Option<WndProc>>(previous);
    let result = CallWindowProcW(previous, hwnd, msg, wparam, lparam);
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
    let previous = SetWindowLongPtrW(hwnd, GWLP_WNDPROC, limits_proc as *const () as isize);
    HOOKED.with(|c| c.set(Some((hwnd.0 as isize, previous))));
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
        let _ = ReleaseCapture();
        let packed = ((at.y as u32 & 0xffff) << 16) | (at.x as u32 & 0xffff);
        SendMessageW(hwnd, WM_NCLBUTTONDOWN, Some(WPARAM(HTCAPTION as usize)), Some(LPARAM(packed as isize)));
    }
    true
}

/// Not yet (see the module docs).
pub(crate) fn set_backdrop(_backdrop: Backdrop) {}

pub(crate) fn supports(capability: Capability) -> bool {
    if window().is_none() {
        return false;
    }
    match capability {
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
