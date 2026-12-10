//! The Windows leg: a `ToolbarWindow32` (the Common Controls toolbar)
//! docked at the top of the main window's client area.
//!
//! The window comes from `runtime_shared::host::main_window`, which the
//! Win32 host and the GPU host both record, so this needs no backend.
//!
//! # Rendering
//!
//! Unlike the macOS `NSToolbar` (which is window chrome the OS draws
//! above the content view), the Win32 toolbar is a child window inside
//! the client area. `CCS_TOP` docks it at the top and `TB_AUTOSIZE`
//! stretches it across the width; the SDK sends `TB_AUTOSIZE` again on
//! every `WM_SIZE` of the main window. It covers whatever is drawn
//! there, so [`reserved_height`] reports its height and the in-tree view
//! takes it: mounted first in the root column, it pushes the content below
//! the toolbar.
//!
//! # Clicks
//!
//! A toolbar button sends its parent, the main window, `WM_COMMAND` with
//! the button's id in `LOWORD(wParam)` and the toolbar's `HWND` in
//! `lParam`. The SDK chains the main window's procedure once
//! (`SetWindowLongPtrW(GWLP_WNDPROC)`) and answers `WM_COMMAND`s from its
//! own toolbars; everything else goes on to the host's procedure. Button
//! ids are the SDK's own: the toolbar's `HWND` already tells them apart
//! from every other control's.
//!
//! # Icon support
//!
//! Label-only. Icons via `TB_SETIMAGELIST` + a paired `HIMAGELIST` are not
//! implemented — they need a way to map the string-keyed `icon` (SF Symbol
//! names on macOS) to a Win32 icon source. The `.icon(...)` builder still
//! works on Windows; the name is ignored.

use crate::ToolbarItem;
use runtime_shared::host::{main_window, NativeWindow};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    CallWindowProcW, CreateWindowExW, DestroyWindow, GetWindowRect, SendMessageW, SetWindowLongPtrW, ShowWindow,
    GWLP_WNDPROC, SW_HIDE, SW_SHOW, WINDOW_EX_STYLE, WINDOW_STYLE, WM_COMMAND, WM_SIZE, WS_CHILD, WS_CLIPSIBLINGS,
    WS_VISIBLE,
};

type WndProc = unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT;

/// One toolbar control, by its `HWND`.
#[derive(Clone)]
pub(crate) struct Native {
    hwnd: isize,
}

/// One toolbar's button handlers, by button id.
type Handlers = HashMap<u16, Rc<dyn Fn()>>;

runtime_tls::thread_local! {
    /// Every live toolbar's button handlers, by toolbar.
    static TOOLBARS: RefCell<HashMap<isize, Handlers>> = RefCell::new(HashMap::new());
    /// The main window whose procedure is chained, and the procedure it had.
    static HOOKED: Cell<Option<(isize, isize)>> = const { Cell::new(None) };
}

/// Window class name for the Common Controls toolbar widget, which
/// comctl32 registers at process start.
const TOOLBARCLASSNAME: &[u16] = &[
    b'T' as u16, b'o' as u16, b'o' as u16, b'l' as u16, b'b' as u16, b'a' as u16,
    b'r' as u16, b'W' as u16, b'i' as u16, b'n' as u16, b'd' as u16, b'o' as u16,
    b'w' as u16, b'3' as u16, b'2' as u16, 0,
];

// Toolbar styles (commctrl.h). The `windows` crate doesn't carry them.
const TBSTYLE_FLAT: u32 = 0x0800;
const TBSTYLE_LIST: u32 = 0x1000;
const CCS_TOP: u32 = 0x0001;

// Messages.
const WM_USER: u32 = 0x0400;
const TB_BUTTONSTRUCTSIZE: u32 = WM_USER + 30;
const TB_ADDBUTTONSW: u32 = WM_USER + 68;
const TB_BUTTONCOUNT: u32 = WM_USER + 24;
const TB_DELETEBUTTON: u32 = WM_USER + 22;
const TB_AUTOSIZE: u32 = WM_USER + 33;

// Button state / style bits.
const TBSTATE_ENABLED: u8 = 0x04;
const TBSTYLE_BUTTON: u8 = 0x00;
const TBSTYLE_SEP: u8 = 0x01;

/// `TBBUTTON` from commctrl.h, under its C name.
#[allow(clippy::upper_case_acronyms)]
#[repr(C)]
#[derive(Clone, Copy)]
struct TBBUTTON {
    /// Bitmap index, or -1 for label-only.
    i_bitmap: i32,
    /// Command id sent in WM_COMMAND's LOWORD(wParam) when clicked.
    id_command: i32,
    fs_state: u8,
    fs_style: u8,
    /// `BYTE[6]` on x64, `BYTE[2]` on x86; the larger keeps the next field
    /// aligned on both.
    b_reserved: [u8; 6],
    dw_data: usize,
    /// Pointer to the button's text (the toolbar copies it).
    i_string: isize,
}

/// Make the toolbar on the main window. `None` without one.
pub(crate) fn attach(visible: bool) -> Option<Native> {
    let Some(NativeWindow::Win32(raw)) = main_window() else {
        return None;
    };
    let parent = HWND(raw as *mut std::ffi::c_void);
    // TBSTYLE_FLAT: the modern non-bezeled look. TBSTYLE_LIST: labels to
    // the right of icons (with no icons, labels stay visible). CCS_TOP:
    // docked at the top of the parent's client area.
    let mut style = WINDOW_STYLE(TBSTYLE_FLAT | TBSTYLE_LIST | CCS_TOP) | WS_CHILD | WS_CLIPSIBLINGS;
    if visible {
        style |= WS_VISIBLE;
    }
    let hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(TOOLBARCLASSNAME.as_ptr()),
            PCWSTR::null(),
            style,
            0,
            0,
            0,
            0,
            Some(parent),
            None,
            None,
            None,
        )
    }
    .ok()?;
    // Required before any TB_ADDBUTTONS: the toolbar reads the buffer with
    // this struct size.
    unsafe {
        SendMessageW(hwnd, TB_BUTTONSTRUCTSIZE, Some(WPARAM(std::mem::size_of::<TBBUTTON>())), Some(LPARAM(0)));
    }
    hook(parent);
    TOOLBARS.with(|t| t.borrow_mut().insert(hwnd.0 as isize, HashMap::new()));
    Some(Native { hwnd: hwnd.0 as isize })
}

fn hwnd(native: &Native) -> HWND {
    HWND(native.hwnd as *mut std::ffi::c_void)
}

/// Replace the toolbar's buttons.
pub(crate) fn apply(native: &Native, items: Vec<ToolbarItem>) {
    let toolbar = hwnd(native);
    let count = unsafe { SendMessageW(toolbar, TB_BUTTONCOUNT, Some(WPARAM(0)), Some(LPARAM(0))).0 as usize };
    for idx in (0..count).rev() {
        unsafe {
            SendMessageW(toolbar, TB_DELETEBUTTON, Some(WPARAM(idx)), Some(LPARAM(0)));
        }
    }

    // `i_string` points into these; the toolbar copies the text during
    // TB_ADDBUTTONSW, so they only need to outlive that call.
    let mut labels: Vec<Vec<u16>> = Vec::with_capacity(items.len());
    let mut buttons: Vec<TBBUTTON> = Vec::with_capacity(items.len());
    let mut handlers = Handlers::new();
    for item in items {
        match item {
            ToolbarItem::Button(button) => {
                let label = wide(&button.label);
                let id = buttons.len() as u16 + 1;
                if let Some(cb) = button.on_click {
                    handlers.insert(id, cb);
                }
                buttons.push(TBBUTTON {
                    i_bitmap: -1,
                    id_command: id as i32,
                    fs_state: TBSTATE_ENABLED,
                    fs_style: TBSTYLE_BUTTON,
                    b_reserved: [0; 6],
                    dw_data: 0,
                    i_string: label.as_ptr() as isize,
                });
                labels.push(label);
            }
            // Win32 toolbars have no flexible space; every spacer is a
            // separator.
            ToolbarItem::Separator | ToolbarItem::Space | ToolbarItem::FlexibleSpace => buttons.push(TBBUTTON {
                i_bitmap: 0,
                id_command: 0,
                fs_state: TBSTATE_ENABLED,
                fs_style: TBSTYLE_SEP,
                b_reserved: [0; 6],
                dw_data: 0,
                i_string: 0,
            }),
        }
    }
    TOOLBARS.with(|t| t.borrow_mut().insert(native.hwnd, handlers));
    if !buttons.is_empty() {
        unsafe {
            SendMessageW(toolbar, TB_ADDBUTTONSW, Some(WPARAM(buttons.len())), Some(LPARAM(buttons.as_ptr() as isize)));
        }
    }
    unsafe {
        SendMessageW(toolbar, TB_AUTOSIZE, Some(WPARAM(0)), Some(LPARAM(0)));
    }
    drop(labels);
}

/// Show or hide the toolbar. The space the tree reserves for it stays.
pub(crate) fn set_visible(native: &Native, visible: bool) {
    let _ = unsafe { ShowWindow(hwnd(native), if visible { SW_SHOW } else { SW_HIDE }) };
}

/// The toolbar's height in logical px: the space the in-tree view takes so
/// the content starts below it.
pub(crate) fn reserved_height(native: &Native) -> f32 {
    let toolbar = hwnd(native);
    let mut rect = RECT::default();
    if unsafe { GetWindowRect(toolbar, &mut rect) }.is_err() {
        return 0.0;
    }
    let dpi = unsafe { GetDpiForWindow(toolbar) }.max(96);
    logical_px(rect.bottom - rect.top, dpi)
}

/// Physical pixels at `dpi` as logical (96-dpi) pixels.
fn logical_px(physical: i32, dpi: u32) -> f32 {
    physical as f32 * 96.0 / dpi as f32
}

/// Destroy the toolbar and forget its handlers.
pub(crate) fn detach(native: &Native) {
    TOOLBARS.with(|t| t.borrow_mut().remove(&native.hwnd));
    let _ = unsafe { DestroyWindow(hwnd(native)) };
}

/// Chain `parent`'s procedure, once, to hear its toolbars.
fn hook(parent: HWND) {
    if HOOKED.with(Cell::get).is_some_and(|(h, _)| h == parent.0 as isize) {
        return;
    }
    let previous = unsafe { SetWindowLongPtrW(parent, GWLP_WNDPROC, chained as WndProc as usize as isize) };
    HOOKED.with(|h| h.set(Some((parent.0 as isize, previous))));
}

unsafe extern "system" fn chained(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_COMMAND {
        let id = (wparam.0 & 0xffff) as u16;
        // Cloned out first: a handler may rebuild the toolbar.
        let handler = TOOLBARS.with(|t| t.borrow().get(&lparam.0).and_then(|h| h.get(&id).cloned()));
        if let Some(handler) = handler {
            handler();
            return LRESULT(0);
        }
    }
    let previous = HOOKED.with(Cell::get).map_or(0, |(_, p)| p);
    // SAFETY: `previous` is the procedure `SetWindowLongPtrW` replaced.
    let previous: WndProc = unsafe { std::mem::transmute(previous) };
    let result = unsafe { CallWindowProcW(Some(previous), hwnd, msg, wparam, lparam) };
    if msg == WM_SIZE {
        // Keep each docked toolbar as wide as the window.
        let toolbars: Vec<isize> = TOOLBARS.with(|t| t.borrow().keys().copied().collect());
        for toolbar in toolbars {
            unsafe {
                SendMessageW(HWND(toolbar as *mut std::ffi::c_void), TB_AUTOSIZE, Some(WPARAM(0)), Some(LPARAM(0)));
            }
        }
    }
    result
}

fn wide(s: &str) -> Vec<u16> {
    let mut buf: Vec<u16> = s.encode_utf16().collect();
    buf.push(0);
    buf
}
