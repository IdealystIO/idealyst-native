//! Windows: the main window's taskbar button and title-bar icon.
//!
//! - **Badge:** `ITaskbarList3::SetOverlayIcon`, an icon laid over the
//!   taskbar button. A desktop app has no other badge, so the crate draws one
//!   (`overlay.rs`): a red disk, with the count in white from GDI. The
//!   description is read to screen readers.
//! - **Icon:** `WM_SETICON`, big and small, from `CreateIconIndirect`. The
//!   window's own icons are kept and put back for `None`.
//! - **Progress:** `ITaskbarList3::SetProgressValue` / `SetProgressState`.
//! - **Attention:** `FlashWindowEx` on the taskbar button.
//!
//! The taskbar ignores overlay calls until it has made the window's button,
//! and makes it again when Explorer restarts; it says so with the registered
//! `TaskbarButtonCreated` message. The leg chains the window's procedure to
//! hear it and shows the badge and the progress again then.

use std::cell::{Cell, RefCell};
use std::ffi::c_void;

use runtime_shared::host::{main_window, NativeWindow};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateBitmap, CreateCompatibleDC, CreateDIBSection, CreateFontW, DeleteDC, DeleteObject, DrawTextW,
    SelectObject, SetBkMode, SetTextColor, ANTIALIASED_QUALITY, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DIB_RGB_COLORS, DT_CENTER, DT_SINGLELINE, DT_VCENTER, FF_DONTCARE,
    FW_BOLD, HBITMAP, OUT_DEFAULT_PRECIS, TRANSPARENT,
};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows::Win32::UI::Shell::{ITaskbarList3, TaskbarList, TBPF_NOPROGRESS, TBPF_NORMAL};
use windows::Win32::UI::WindowsAndMessaging::{
    CallWindowProcW, CreateIconIndirect, FlashWindowEx, GetForegroundWindow, FLASHWINFO, FLASHW_TIMERNOFG,
    FLASHW_TRAY, DestroyIcon, RegisterWindowMessageW, SendMessageW, SetWindowLongPtrW,
    GWLP_WNDPROC, HICON, ICONINFO, SM_CXSMICON, WM_SETICON,
};

use crate::{overlay, Attention, Badge, Capability, Icon};

type WndProc = unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT;

/// `WM_SETICON`'s `wParam`.
const ICON_SMALL: usize = 0;
const ICON_BIG: usize = 1;

runtime_tls::thread_local! {
    /// The badge to show, kept for `TaskbarButtonCreated`.
    static BADGE: Cell<Option<Badge>> = const { Cell::new(None) };
    /// The progress to show, kept for `TaskbarButtonCreated`.
    static PROGRESS: Cell<Option<f32>> = const { Cell::new(None) };
    /// The app's own overlay image, drawn in place of the crate's.
    static BADGE_IMAGE: RefCell<Option<Icon>> = const { RefCell::new(None) };
    static TASKBAR: RefCell<Option<ITaskbarList3>> = const { RefCell::new(None) };
    /// The window whose procedure is chained, and the procedure it had.
    static HOOKED: Cell<Option<(isize, isize)>> = const { Cell::new(None) };
    /// The window's own `(big, small)` icons, from before the first
    /// `set_icon`.
    static ORIGINAL_ICONS: Cell<Option<(isize, isize)>> = const { Cell::new(None) };
    /// The icon this leg set last, destroyed when replaced.
    static OURS: Cell<Option<isize>> = const { Cell::new(None) };
}

fn window() -> Option<HWND> {
    match main_window() {
        Some(NativeWindow::Win32(h)) => Some(HWND(h as *mut c_void)),
        _ => None,
    }
}

fn button_created_message() -> u32 {
    unsafe { RegisterWindowMessageW(windows::core::w!("TaskbarButtonCreated")) }
}

pub(crate) fn set_badge_image(image: Option<Icon>) {
    BADGE_IMAGE.with(|i| *i.borrow_mut() = image);
    let Some(hwnd) = window() else { return };
    if BADGE.with(Cell::get).is_some() {
        hook(hwnd);
        show_badge(hwnd);
    }
}

pub(crate) fn set_badge(badge: Option<Badge>) {
    BADGE.with(|b| b.set(badge));
    let Some(hwnd) = window() else { return };
    hook(hwnd);
    show_badge(hwnd);
}

fn show_badge(hwnd: HWND) {
    let Some(taskbar) = taskbar() else { return };
    let badge = BADGE.with(Cell::get);
    let labels = crate::app_icon_labels();
    let (icon, description) = match badge {
        None => (None, String::new()),
        Some(Badge::Dot) => (overlay_icon(hwnd, None), labels.dot_description.clone()),
        Some(Badge::Count(n)) => {
            (overlay_icon(hwnd, Some(&(labels.count_text)(n))), (labels.count_description)(n))
        }
    };
    let description: Vec<u16> = description.encode_utf16().chain([0]).collect();
    unsafe {
        // Before the button exists this fails; `TaskbarButtonCreated` retries.
        let _ = taskbar.SetOverlayIcon(hwnd, icon.unwrap_or_default(), PCWSTR(description.as_ptr()));
        // The taskbar keeps its own copy.
        if let Some(icon) = icon {
            let _ = DestroyIcon(icon);
        }
    }
}

fn taskbar() -> Option<ITaskbarList3> {
    TASKBAR.with(|t| {
        if t.borrow().is_none() {
            // The UI thread is a single-threaded apartment; when the host has
            // set it up already this answers S_FALSE, which is fine.
            let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            let made: windows::core::Result<ITaskbarList3> =
                unsafe { CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER) };
            match made.and_then(|tb| unsafe { tb.HrInit() }.map(|()| tb)) {
                Ok(tb) => *t.borrow_mut() = Some(tb),
                Err(e) => runtime_shared::logging::log(
                    runtime_shared::logging::LogLevel::Warn,
                    &format!("app_icon: no taskbar ({e}); the badge does not show"),
                ),
            }
        }
        t.borrow().clone()
    })
}

/// Chain `hwnd`'s procedure, once, to hear `TaskbarButtonCreated`.
fn hook(hwnd: HWND) {
    if HOOKED.with(Cell::get).is_some_and(|(h, _)| h == hwnd.0 as isize) {
        return;
    }
    let previous = unsafe { SetWindowLongPtrW(hwnd, GWLP_WNDPROC, chained as WndProc as usize as isize) };
    HOOKED.with(|h| h.set(Some((hwnd.0 as isize, previous))));
}

unsafe extern "system" fn chained(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let previous = HOOKED.with(Cell::get).map_or(0, |(_, p)| p);
    // SAFETY: `previous` is the procedure `SetWindowLongPtrW` replaced.
    let previous: WndProc = unsafe { std::mem::transmute(previous) };
    let result = unsafe { CallWindowProcW(Some(previous), hwnd, msg, wparam, lparam) };
    if msg == button_created_message() {
        show_badge(hwnd);
        show_progress(hwnd);
    }
    result
}

/// The overlay: the app's image, else, at the window's small-icon size, a
/// disk with `text` on it.
fn overlay_icon(hwnd: HWND, text: Option<&str>) -> Option<HICON> {
    if let Some(icon) = BADGE_IMAGE.with(|i| i.borrow().as_ref().map(|i| icon_from_rgba(i.width(), i.height(), i.rgba()))) {
        return icon;
    }
    let size = unsafe { GetSystemMetricsForDpi(SM_CXSMICON, GetDpiForWindow(hwnd)) }.max(16) as u32;
    let coverage = text.map(|t| glyph_coverage(size, t));
    let rgba = overlay::compose(size, coverage.as_deref());
    icon_from_rgba(size, size, &rgba)
}

/// `text`'s coverage, one byte a pixel, centred in a `size`-pixel square:
/// white grayscale-antialiased glyphs drawn on black, read back.
fn glyph_coverage(size: u32, text: &str) -> Vec<u8> {
    let n = size as usize;
    let mut coverage = vec![0u8; n * n];
    unsafe {
        let dc = CreateCompatibleDC(None);
        let mut bits: *mut c_void = std::ptr::null_mut();
        let Ok(bitmap) = CreateDIBSection(Some(dc), &dib_header(size, size), DIB_RGB_COLORS, &mut bits, None, 0)
        else {
            let _ = DeleteDC(dc);
            return coverage;
        };
        // Fewer pixels a glyph as the count grows.
        let height = match text.chars().count() {
            0 | 1 => size as f32 * 0.8,
            2 => size as f32 * 0.7,
            _ => size as f32 * 0.55,
        };
        let face: Vec<u16> = "Segoe UI".encode_utf16().chain([0]).collect();
        let font = CreateFontW(
            -(height.round() as i32),
            0,
            0,
            0,
            FW_BOLD.0 as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            ANTIALIASED_QUALITY,
            FF_DONTCARE.0 as u32,
            PCWSTR(face.as_ptr()),
        );
        let old_bitmap = SelectObject(dc, bitmap.into());
        let old_font = SelectObject(dc, font.into());
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, windows::Win32::Foundation::COLORREF(0x00FF_FFFF));
        let mut wide: Vec<u16> = text.encode_utf16().collect();
        let mut rect = RECT { left: 0, top: 0, right: size as i32, bottom: size as i32 };
        DrawTextW(dc, &mut wide, &mut rect, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        // BGRA, black where nothing was drawn: any channel is the coverage.
        let pixels = std::slice::from_raw_parts(bits as *const u8, n * n * 4);
        for (c, px) in coverage.iter_mut().zip(pixels.chunks_exact(4)) {
            *c = px[0].max(px[1]).max(px[2]);
        }
        SelectObject(dc, old_font);
        SelectObject(dc, old_bitmap);
        let _ = DeleteObject(font.into());
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(dc);
    }
    coverage
}

/// A top-down 32-bit DIB header.
fn dib_header(width: u32, height: u32) -> BITMAPINFO {
    BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width as i32,
            biHeight: -(height as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    }
}

/// An icon from RGBA (not premultiplied): a 32-bit BGRA colour bitmap,
/// whose alpha the icon uses, and an empty mask.
fn icon_from_rgba(width: u32, height: u32, rgba: &[u8]) -> Option<HICON> {
    unsafe {
        let mut bits: *mut c_void = std::ptr::null_mut();
        let colour: HBITMAP =
            CreateDIBSection(None, &dib_header(width, height), DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
        let out = std::slice::from_raw_parts_mut(bits as *mut u8, rgba.len());
        for (o, i) in out.chunks_exact_mut(4).zip(rgba.chunks_exact(4)) {
            o.copy_from_slice(&[i[2], i[1], i[0], i[3]]);
        }
        let mask = CreateBitmap(width as i32, height as i32, 1, 1, None);
        let info = ICONINFO { fIcon: true.into(), xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: colour };
        let icon = CreateIconIndirect(&info).ok();
        let _ = DeleteObject(mask.into());
        let _ = DeleteObject(colour.into());
        icon
    }
}

pub(crate) fn set_icon(icon: Option<&Icon>) {
    let Some(hwnd) = window() else { return };
    let send = |which: usize, icon: isize| unsafe {
        SendMessageW(hwnd, WM_SETICON, Some(WPARAM(which)), Some(LPARAM(icon))).0
    };
    let previous = match icon {
        Some(icon) => {
            let Some(made) = icon_from_rgba(icon.width(), icon.height(), icon.rgba()) else { return };
            let made = made.0 as isize;
            let big = send(ICON_BIG, made);
            let small = send(ICON_SMALL, made);
            ORIGINAL_ICONS.with(|o| {
                if o.get().is_none() {
                    o.set(Some((big, small)));
                }
            });
            OURS.with(|o| o.replace(Some(made)))
        }
        None => {
            let Some((big, small)) = ORIGINAL_ICONS.with(Cell::take) else { return };
            send(ICON_BIG, big);
            send(ICON_SMALL, small);
            OURS.with(Cell::take)
        }
    };
    // The window no longer shows the icon this leg set before.
    if let Some(old) = previous {
        unsafe {
            let _ = DestroyIcon(HICON(old as *mut c_void));
        }
    }
}

/// The taskbar's progress is a count of steps: this many make the whole.
const PROGRESS_STEPS: u64 = 10_000;

pub(crate) fn set_progress(fraction: Option<f32>) {
    PROGRESS.with(|p| p.set(fraction));
    let Some(hwnd) = window() else { return };
    hook(hwnd);
    show_progress(hwnd);
}

fn show_progress(hwnd: HWND) {
    let Some(taskbar) = taskbar() else { return };
    unsafe {
        // Before the button exists this fails; `TaskbarButtonCreated` retries.
        match PROGRESS.with(Cell::get) {
            None => {
                let _ = taskbar.SetProgressState(hwnd, TBPF_NOPROGRESS);
            }
            Some(f) => {
                let _ = taskbar.SetProgressState(hwnd, TBPF_NORMAL);
                let done = (f64::from(f) * PROGRESS_STEPS as f64).round() as u64;
                let _ = taskbar.SetProgressValue(hwnd, done, PROGRESS_STEPS);
            }
        }
    }
}

pub(crate) fn request_attention(kind: Attention) {
    let Some(hwnd) = window() else { return };
    let (flags, count) = match kind {
        Attention::Once => (FLASHW_TRAY, 1),
        // Flashes until the window comes to the front.
        Attention::UntilFocused => (FLASHW_TRAY | FLASHW_TIMERNOFG, 0),
    };
    let info = FLASHWINFO {
        cbSize: std::mem::size_of::<FLASHWINFO>() as u32,
        hwnd,
        dwFlags: flags,
        uCount: count,
        dwTimeout: 0,
    };
    unsafe {
        let _ = FlashWindowEx(&info);
    }
}

pub(crate) fn is_focused() -> bool {
    window().is_some_and(|hwnd| unsafe { GetForegroundWindow() } == hwnd)
}

pub(crate) fn supports(_capability: Capability) -> bool {
    window().is_some()
}
