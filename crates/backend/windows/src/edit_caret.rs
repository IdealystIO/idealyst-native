//! The caret's rectangle in a Win32 `EDIT`, for `TextAreaHandle::caret_rect`.
//!
//! `EM_POSFROMCHAR` gives the top-left of the character AT an offset, and
//! nothing for the offset after the last character — exactly where a
//! typing caret usually is. There the rect is the previous character's
//! position plus its width, or, on an empty last line, the formatting
//! rect's left edge on that line. The result goes from the edit's client
//! space into the top-level window's, in logical pixels, the space every
//! `ViewportRect` on this backend is in.

use runtime_shared::primitives::portal::ViewportRect;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    GetDC, GetTextExtentPoint32W, GetTextMetricsW, MapWindowPoints, ReleaseDC, SelectObject, HGDIOBJ, TEXTMETRICW,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{GetAncestor, SendMessageW, GA_ROOT, WM_GETFONT};

const EM_GETRECT: u32 = 0x00B2;
const EM_LINEINDEX: u32 = 0x00BB;
const EM_LINEFROMCHAR: u32 = 0x00C9;
const EM_GETFIRSTVISIBLELINE: u32 = 0x00CE;
const EM_POSFROMCHAR: u32 = 0x00D6;

fn send(hwnd: HWND, msg: u32, w: usize, l: isize) -> isize {
    unsafe { SendMessageW(hwnd, msg, Some(WPARAM(w)), Some(LPARAM(l))).0 }
}

/// `EM_POSFROMCHAR`'s packed client point, or `None` past the text.
fn pos_from_char(hwnd: HWND, pos: usize) -> Option<(i32, i32)> {
    let r = send(hwnd, EM_POSFROMCHAR, pos, 0);
    if r == -1 {
        return None;
    }
    let x = (r & 0xFFFF) as u16 as i16 as i32;
    let y = ((r >> 16) & 0xFFFF) as u16 as i16 as i32;
    Some((x, y))
}

pub(crate) fn caret_rect(hwnd: HWND) -> Option<ViewportRect> {
    let text = crate::field_keys::native_text(hwnd);
    let pos = crate::field_keys::native_selection(hwnd).1.min(text.len());
    let hdc = unsafe { GetDC(Some(hwnd)) };
    if hdc.is_invalid() {
        return None;
    }
    let font = send(hwnd, WM_GETFONT, 0, 0);
    let previous = unsafe { SelectObject(hdc, HGDIOBJ(font as *mut std::ffi::c_void)) };
    let mut tm = TEXTMETRICW::default();
    let _ = unsafe { GetTextMetricsW(hdc, &mut tm) };
    let line_h = tm.tmHeight;
    let point = if pos < text.len() {
        pos_from_char(hwnd, pos)
    } else {
        let line = send(hwnd, EM_LINEFROMCHAR, pos, 0).max(0) as usize;
        let line_start = send(hwnd, EM_LINEINDEX, line, 0).max(0) as usize;
        if line_start < pos {
            // The last character, a whole surrogate pair if it ends one.
            let from = if pos >= 2 && (0xDC00..0xE000).contains(&text[pos - 1]) { pos - 2 } else { pos - 1 };
            pos_from_char(hwnd, from).map(|(x, y)| {
                let mut size = SIZE::default();
                let _ = unsafe { GetTextExtentPoint32W(hdc, &text[from..pos], &mut size) };
                (x + size.cx, y)
            })
        } else {
            let mut rect = RECT::default();
            send(hwnd, EM_GETRECT, 0, &mut rect as *mut RECT as isize);
            let first = send(hwnd, EM_GETFIRSTVISIBLELINE, 0, 0).max(0) as i32;
            Some((rect.left, rect.top + (line as i32 - first) * line_h))
        }
    };
    unsafe {
        SelectObject(hdc, previous);
        ReleaseDC(Some(hwnd), hdc);
    }
    let (x, y) = point?;
    let root = unsafe { GetAncestor(hwnd, GA_ROOT) };
    let mut pts = [POINT { x, y }];
    unsafe { MapWindowPoints(Some(hwnd), Some(root), &mut pts) };
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    let scale = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };
    Some(ViewportRect {
        x: pts[0].x as f32 / scale,
        y: pts[0].y as f32 / scale,
        width: 0.0,
        height: line_h as f32 / scale,
    })
}
