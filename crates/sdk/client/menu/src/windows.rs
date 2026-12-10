//! Windows implementation of the menu-bar SDK.
//!
//! Builds an `HMENU` tree from the supplied [`MenuBarSpec`] and puts it
//! on the host's main window (`runtime_shared::host::main_window`) with
//! [`SetMenu`]: the in-window menu strip below the title bar, the Windows
//! counterpart of the macOS menu bar. Any host that records an `HWND`
//! gets it: the Win32 host and the GPU host on Windows.
//!
//! # WM_COMMAND routing
//!
//! Choosing a menu item sends its window `WM_COMMAND` with the item's id
//! in `LOWORD(wParam)`, `0` in `HIWORD(wParam)` and `0` in `lParam`
//! (a control's notification carries its `HWND` there instead, and an
//! accelerator's carries `1` in `HIWORD`). The SDK chains the window's
//! procedure once (`SetWindowLongPtrW(GWLP_WNDPROC)`) and answers the
//! menu `WM_COMMAND`s whose id it handed out; everything else goes on to
//! the host's procedure. Item ids are the SDK's own, numbered from 1 for
//! each bar: control ids cannot collide with them, since a control's
//! `WM_COMMAND` names its `HWND`.
//!
//! # Keyboard shortcuts
//!
//! The shortcut is shown in the item's label after the tab Windows
//! expects (`"Save\tCtrl+S"`). Pressing it needs an accelerator table
//! (`CreateAcceleratorTable` + `TranslateAccelerator` in the host's
//! message loop), which no host has yet, so it is a label only.
//!
//! # Re-installation
//!
//! Calling `install` a second time replaces the previous menu.
//! `SetMenu(hwnd, new)` swaps it, then the previous `HMENU` is destroyed
//! and its ids forgotten.

use crate::{MenuBarSpec, MenuCommand, MenuItem, Modifiers, Shortcut};
use runtime_shared::host::{main_window, NativeWindow};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CallWindowProcW, CreateMenu, CreatePopupMenu, DestroyMenu, DrawMenuBar, SetMenu,
    SetWindowLongPtrW, GWLP_WNDPROC, HMENU, MF_ENABLED, MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING,
    WM_COMMAND,
};

type WndProc = unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT;

runtime_tls::thread_local! {
    /// The installed bar, so the next `install` can `DestroyMenu` it.
    static LAST_MENU: Cell<Option<HMENU>> = const { Cell::new(None) };
    /// The installed bar's handlers, by item id.
    static COMMANDS: RefCell<HashMap<u16, Rc<dyn Fn()>>> = RefCell::new(HashMap::new());
    /// The window whose procedure is chained, and the procedure it had.
    static HOOKED: Cell<Option<(isize, isize)>> = const { Cell::new(None) };
}

/// Install (or replace) the menu bar on the host's main window. Without
/// one (no host window yet, or a host that records none) nothing happens.
pub(crate) fn install(spec: MenuBarSpec) {
    let Some(NativeWindow::Win32(raw)) = main_window() else {
        return;
    };
    let hwnd = HWND(raw as *mut std::ffi::c_void);
    let Ok(new_menu) = (unsafe { CreateMenu() }) else {
        return;
    };
    let mut commands: HashMap<u16, Rc<dyn Fn()>> = HashMap::new();
    for menu in &spec.menus {
        let Ok(popup) = (unsafe { CreatePopupMenu() }) else {
            let _ = unsafe { DestroyMenu(new_menu) };
            return;
        };
        populate_popup(&popup, &menu.items, &mut commands);
        let label = wide(&menu.title);
        unsafe {
            let _ = AppendMenuW(new_menu, MF_POPUP, popup.0 as usize, PCWSTR(label.as_ptr()));
        }
    }

    hook(hwnd);
    COMMANDS.with(|c| *c.borrow_mut() = commands);
    // `SetMenu` doesn't destroy the bar it replaces; the app does.
    let _ = unsafe { SetMenu(hwnd, Some(new_menu)) };
    // Draw the new bar now rather than on the next non-client paint.
    let _ = unsafe { DrawMenuBar(hwnd) };
    if let Some(prev) = LAST_MENU.with(|m| m.replace(Some(new_menu))) {
        let _ = unsafe { DestroyMenu(prev) };
    }
}

/// Chain `hwnd`'s procedure, once, to hear menu `WM_COMMAND`s.
fn hook(hwnd: HWND) {
    if HOOKED.with(Cell::get).is_some_and(|(h, _)| h == hwnd.0 as isize) {
        return;
    }
    let previous = unsafe { SetWindowLongPtrW(hwnd, GWLP_WNDPROC, chained as WndProc as usize as isize) };
    HOOKED.with(|h| h.set(Some((hwnd.0 as isize, previous))));
}

/// The id of the menu item `WM_COMMAND`'s arguments name, if they come
/// from a menu (not a control, not an accelerator).
fn menu_item_id(wparam: usize, lparam: isize) -> Option<u16> {
    (lparam == 0 && (wparam >> 16) & 0xffff == 0).then_some((wparam & 0xffff) as u16)
}

unsafe extern "system" fn chained(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_COMMAND {
        let handler = menu_item_id(wparam.0, lparam.0)
            .and_then(|id| COMMANDS.with(|c| c.borrow().get(&id).cloned()));
        // Cloned out first: a handler may install a new bar.
        if let Some(handler) = handler {
            handler();
            return LRESULT(0);
        }
    }
    let previous = HOOKED.with(Cell::get).map_or(0, |(_, p)| p);
    // SAFETY: `previous` is the procedure `SetWindowLongPtrW` replaced.
    let previous: WndProc = unsafe { std::mem::transmute(previous) };
    unsafe { CallWindowProcW(Some(previous), hwnd, msg, wparam, lparam) }
}

// =========================================================================
// Popup-menu population
// =========================================================================

fn populate_popup(popup: &HMENU, items: &[MenuItem], commands: &mut HashMap<u16, Rc<dyn Fn()>>) {
    for item in items {
        match item {
            MenuItem::Command(cmd) => append_command(popup, cmd, commands),
            MenuItem::Separator => unsafe {
                let _ = AppendMenuW(*popup, MF_SEPARATOR, 0, PCWSTR::null());
            },
            MenuItem::Submenu(sub) => {
                let Ok(inner) = (unsafe { CreatePopupMenu() }) else {
                    continue;
                };
                populate_popup(&inner, &sub.items, commands);
                let label = wide(&sub.title);
                unsafe {
                    let _ = AppendMenuW(*popup, MF_POPUP, inner.0 as usize, PCWSTR(label.as_ptr()));
                }
            }
        }
    }
}

fn append_command(popup: &HMENU, cmd: &MenuCommand, commands: &mut HashMap<u16, Rc<dyn Fn()>>) {
    // Win32 splits "label\tshortcut" at the tab and right-aligns the
    // shortcut, as native apps show it.
    let label = match &cmd.shortcut {
        Some(s) => format!("{}\t{}", cmd.label, format_shortcut(s)),
        None => cmd.label.clone(),
    };
    let label_wide = wide(&label);
    // An id only for a row with a handler. Ids start at 1: 0 is no item.
    let id = match &cmd.on_click {
        Some(cb) => {
            let id = commands.len() as u16 + 1;
            commands.insert(id, cb.clone());
            id
        }
        None => 0,
    };
    let flags = MF_STRING | if cmd.enabled { MF_ENABLED } else { MF_GRAYED };
    unsafe {
        let _ = AppendMenuW(*popup, flags, id as usize, PCWSTR(label_wide.as_ptr()));
    }
}

/// Render a shortcut as the suffix Win32 expects in menu labels.
/// Examples: `"Ctrl+S"`, `"Ctrl+Shift+Z"`, `"Alt+F4"`.
///
/// Note: on Windows, our `Modifiers::COMMAND` maps to `Ctrl` (the
/// platform's primary modifier, per the `Shortcut` docs). Author
/// code that writes `Shortcut::cmd('s')` gets the natural Ctrl+S
/// here without per-platform branching.
fn format_shortcut(s: &Shortcut) -> String {
    let mut parts: Vec<&'static str> = Vec::new();
    if s.modifiers.contains(Modifiers::CONTROL) || s.modifiers.contains(Modifiers::COMMAND) {
        parts.push("Ctrl");
    }
    if s.modifiers.contains(Modifiers::OPTION) {
        // macOS Option → Windows Alt. Same physical key on most
        // cross-platform keyboards.
        parts.push("Alt");
    }
    if s.modifiers.contains(Modifiers::SHIFT) {
        parts.push("Shift");
    }
    let key_upper = s.key.to_ascii_uppercase();
    let mut out = parts.join("+");
    if !out.is_empty() {
        out.push('+');
    }
    out.push(key_upper);
    out
}

// =========================================================================
// Wide-string helper — `AppendMenuW` takes a wide-char PCWSTR.
// =========================================================================

/// UTF-16 buffer terminated with a null. Returned as `Vec<u16>` so
/// the caller keeps it alive across the AppendMenuW call (PCWSTR is
/// a raw pointer to the buffer).
fn wide(s: &str) -> Vec<u16> {
    let mut buf: Vec<u16> = s.encode_utf16().collect();
    buf.push(0);
    buf
}
