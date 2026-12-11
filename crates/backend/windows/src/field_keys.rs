//! `on_key_down` for `text_input` / `text_area`.
//!
//! A field is a child `EDIT` window: its key messages go to the edit's own
//! window procedure, never the host's. Every key message for every window
//! of the thread passes through the host's message pump, though (the seam
//! `app_keys` uses), so the host offers each one here first, before the
//! app-level keyboard — the DOM's order, where the focused input's
//! `keydown` runs before window listeners.
//!
//! `KeyOutcome::PreventDefault` makes the pump skip translating and
//! dispatching the message: the edit never sees the key, so nothing is
//! typed (and Enter in a text area inserts no line break).
//!
//! It also carries `text_area`'s selection listener. An `EDIT` sends no
//! notification when only its selection moves, so the host asks after
//! every message it dispatches ([`post_dispatch`]) whether a watched
//! field's selection is still where it was, and the handle asks after its
//! own moves ([`report_selection`]). Offsets are reported in the
//! framework's text, where a line break is `\n`; the control holds `\r\n`.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use runtime_shared::primitives::key::{KeyEvent, KeyOutcome, KeySource};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{SendMessageW, MSG, WM_KEYDOWN, WM_SYSKEYDOWN};

use crate::WindowsBackend;

/// Offer a retrieved message to the focused field's `on_key_down`. `true`
/// = the handler prevented the default: skip `TranslateMessage` and
/// `DispatchMessageW`. A busy backend (re-entrant pump) declines.
pub fn pre_dispatch(cell: &RefCell<WindowsBackend>, msg: &MSG) -> bool {
    if msg.message != WM_KEYDOWN && msg.message != WM_SYSKEYDOWN {
        return false;
    }
    let handler = match cell.try_borrow() {
        Ok(b) => b.field_keys.get(&(msg.hwnd.0 as isize)).cloned(),
        Err(_) => return false,
    };
    let Some(handler) = handler else { return false };
    let key = unsafe { crate::app_keys::translate(true, msg.wParam.0 as u32, msg.lParam.0) };
    let (start, end) = selection(msg.hwnd);
    let ev = KeyEvent {
        key: key.key,
        shift: key.shift,
        ctrl: key.ctrl,
        alt: key.alt,
        meta: key.meta,
        selection_start: start,
        selection_end: end,
        composing: is_composing(msg.wParam.0 as u32),
        source: KeySource::Keyboard,
    };
    matches!(handler(&ev), KeyOutcome::PreventDefault)
}

/// Whether a `WM_KEYDOWN`'s virtual key says an IME took the key: an open
/// IME hands the pump `VK_PROCESSKEY` in place of the real key.
fn is_composing(vk: u32) -> bool {
    /// `VK_PROCESSKEY`.
    const VK_PROCESSKEY: u32 = 0xE5;
    vk == VK_PROCESSKEY
}

/// The edit's selection `(start, end)` in UTF-16 units (`EM_GETSEL`).
fn selection(hwnd: HWND) -> (usize, usize) {
    let mut start = 0u32;
    let mut end = 0u32;
    unsafe {
        SendMessageW(
            hwnd,
            crate::EM_GETSEL,
            Some(WPARAM(&mut start as *mut u32 as usize)),
            Some(LPARAM(&mut end as *mut u32 as isize)),
        );
    }
    (start as usize, end as usize)
}

/// A watched field's listener and the selection it last heard, in the
/// control's own (CRLF) UTF-16 units.
struct Watch {
    listener: Rc<dyn Fn(usize, usize)>,
    last: Cell<Option<(usize, usize)>>,
}

thread_local! {
    /// Watched fields by `HWND`. A thread-local, not backend state: the
    /// handle reports its own moves from inside author code that may run
    /// under a backend borrow, and the pump checks without taking one.
    static WATCHED: RefCell<HashMap<isize, Rc<Watch>>> = RefCell::new(HashMap::new());
}

/// Watch `hwnd`'s selection for `listener` (UTF-16 offsets into the LF text).
pub(crate) fn watch_selection(hwnd: HWND, listener: Rc<dyn Fn(usize, usize)>) {
    let watch = Rc::new(Watch { listener, last: Cell::new(Some(selection(hwnd))) });
    WATCHED.with(|w| w.borrow_mut().insert(hwnd.0 as isize, watch));
}

/// The field is gone.
pub(crate) fn forget(hwnd: HWND) {
    WATCHED.with(|w| w.borrow_mut().remove(&(hwnd.0 as isize)));
}

/// The field was rebuilt as `new` (see `sync_edit_align`).
pub(crate) fn moved(old: HWND, new: HWND) {
    WATCHED.with(|w| {
        let mut w = w.borrow_mut();
        if let Some(watch) = w.remove(&(old.0 as isize)) {
            watch.last.set(None);
            w.insert(new.0 as isize, watch);
        }
    });
}

/// After the pump dispatched `msg`: report the target field's selection if
/// it moved. Keys, clicks, drags and typing all arrive as messages to the
/// field itself.
pub fn post_dispatch(msg: &MSG) {
    report_selection(msg.hwnd);
}

/// Report `hwnd`'s selection to its listener if it differs from the last
/// one heard. A no-op for a field nobody watches.
pub(crate) fn report_selection(hwnd: HWND) {
    let Some(watch) = WATCHED.with(|w| w.borrow().get(&(hwnd.0 as isize)).cloned()) else {
        return;
    };
    let now = selection(hwnd);
    if watch.last.get() == Some(now) {
        return;
    }
    watch.last.set(Some(now));
    let text = native_text(hwnd);
    (watch.listener)(crlf_to_lf(&text, now.0), crlf_to_lf(&text, now.1));
}

/// The control's text as UTF-16, CRLF line breaks and all.
pub(crate) fn native_text(hwnd: HWND) -> Vec<u16> {
    use windows::Win32::UI::WindowsAndMessaging::{GetWindowTextLengthW, GetWindowTextW};
    unsafe {
        let len = GetWindowTextLengthW(hwnd);
        if len <= 0 {
            return Vec::new();
        }
        let mut buf = vec![0u16; (len + 1) as usize];
        let n = GetWindowTextW(hwnd, &mut buf);
        buf.truncate(n.max(0) as usize);
        buf
    }
}

const CR: u16 = b'\r' as u16;
const LF: u16 = b'\n' as u16;

/// A UTF-16 offset in the control's CRLF text as one in the LF text: less
/// one for every `\r\n` that ends before it.
pub(crate) fn crlf_to_lf(native: &[u16], pos: usize) -> usize {
    let pos = pos.min(native.len());
    let pairs = native[..pos].windows(2).filter(|p| p[0] == CR && p[1] == LF).count();
    pos - pairs
}

/// A UTF-16 offset in the LF text as one in the control's CRLF text.
pub(crate) fn lf_to_crlf(native: &[u16], pos: usize) -> usize {
    let mut lf = 0;
    let mut i = 0;
    while i < native.len() && lf < pos {
        if native[i] == CR && native.get(i + 1) == Some(&LF) {
            i += 2;
        } else {
            i += 1;
        }
        lf += 1;
    }
    i
}

/// The edit's selection in its own units (`EM_GETSEL`).
pub(crate) fn native_selection(hwnd: HWND) -> (usize, usize) {
    selection(hwnd)
}

#[cfg(test)]
mod crlf_tests {
    use super::{crlf_to_lf, lf_to_crlf};

    fn w(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    #[test]
    fn offsets_cross_crlf_line_breaks() {
        let native = w("ab\r\ncd\r\n\r\ne");
        // LF text: "ab\ncd\n\ne"
        for (lf, crlf) in [(0, 0), (2, 2), (3, 4), (5, 6), (6, 8), (7, 10), (8, 11)] {
            assert_eq!(lf_to_crlf(&native, lf), crlf, "lf {lf}");
            assert_eq!(crlf_to_lf(&native, crlf), lf, "crlf {crlf}");
        }
        assert_eq!(lf_to_crlf(&native, 99), native.len());
        assert_eq!(crlf_to_lf(&native, 99), 8);
    }
}
