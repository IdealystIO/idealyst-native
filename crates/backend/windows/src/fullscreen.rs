//! `set_fullscreen` on Win32: the host window drops its frame and covers
//! its monitor, then gets its frame and place back.
//!
//! Win32 has no full-screen window state. The usual way, which this follows,
//! is to take `WS_OVERLAPPEDWINDOW` off the window and size it to the whole
//! monitor rect (`rcMonitor`, not the work area, so the taskbar is covered).
//! Leaving puts the style back and restores the saved `WINDOWPLACEMENT`,
//! which carries the maximised state and the normal rect together.
//! `SWP_FRAMECHANGED` makes Windows recompute the non-client area; without it
//! the old caption stays drawn until the next resize.
//!
//! Idempotent: entering twice keeps the first saved placement, and leaving
//! a windowed window changes nothing, so `set_fullscreen(true)` from every
//! render does no harm.

use std::cell::Cell;

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowLongPtrW, GetWindowPlacement, SetWindowLongPtrW, SetWindowPlacement, SetWindowPos, GWL_STYLE,
    HWND_TOP, SWP_FRAMECHANGED, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_NOZORDER, WINDOWPLACEMENT,
    WS_OVERLAPPEDWINDOW,
};

thread_local! {
    /// Where the window was before it went full-screen; `Some` while it is.
    static SAVED: Cell<Option<WINDOWPLACEMENT>> = const { Cell::new(None) };
}

/// The window style for full-screen: the frame bits off, everything else
/// (visibility, clipping) kept.
pub(crate) fn fullscreen_style(style: u32) -> u32 {
    style & !WS_OVERLAPPEDWINDOW.0
}

/// The window style after leaving full-screen: the frame bits back on.
pub(crate) fn windowed_style(style: u32) -> u32 {
    style | WS_OVERLAPPEDWINDOW.0
}

/// Enter (`true`) or leave (`false`) full-screen on `hwnd`.
pub(crate) fn set(hwnd: HWND, enabled: bool) {
    let saved = SAVED.with(Cell::get);
    match (enabled, saved) {
        (true, None) => enter(hwnd),
        (false, Some(placement)) => leave(hwnd, placement),
        // Already in the state asked for.
        _ => {}
    }
}

fn enter(hwnd: HWND) {
    let mut placement = WINDOWPLACEMENT { length: std::mem::size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
    let mut monitor = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    // SAFETY: plain Win32 calls on the live host window, on its own thread.
    unsafe {
        if GetWindowPlacement(hwnd, &mut placement).is_err() {
            return;
        }
        let screen = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        if !GetMonitorInfoW(screen, &mut monitor).as_bool() {
            return;
        }
        let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
        SetWindowLongPtrW(hwnd, GWL_STYLE, fullscreen_style(style) as isize);
        let r = monitor.rcMonitor;
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOP),
            r.left,
            r.top,
            r.right - r.left,
            r.bottom - r.top,
            SWP_NOOWNERZORDER | SWP_FRAMECHANGED,
        );
    }
    SAVED.with(|s| s.set(Some(placement)));
}

fn leave(hwnd: HWND, placement: WINDOWPLACEMENT) {
    SAVED.with(|s| s.set(None));
    // SAFETY: as in `enter`.
    unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
        SetWindowLongPtrW(hwnd, GWL_STYLE, windowed_style(style) as isize);
        let _ = SetWindowPlacement(hwnd, &placement);
        let _ = SetWindowPos(
            hwnd,
            None,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_FRAMECHANGED,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::{WS_CLIPCHILDREN, WS_VISIBLE};

    /// Full-screen takes off exactly the frame bits and leaving puts them
    /// back, keeping the host's own bits (visible, clip-children) both ways.
    #[test]
    fn fullscreen_style_drops_only_the_frame_and_windowed_restores_it() {
        let host = WS_OVERLAPPEDWINDOW.0 | WS_VISIBLE.0 | WS_CLIPCHILDREN.0;
        let full = fullscreen_style(host);
        assert_eq!(full & WS_OVERLAPPEDWINDOW.0, 0, "no caption, border or system menu");
        assert_eq!(full, WS_VISIBLE.0 | WS_CLIPCHILDREN.0);
        assert_eq!(windowed_style(full), host);
    }
}
