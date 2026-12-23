//! A focusable `view` (`view(focusable = …)`) on Win32: focus, keys,
//! `on_text` and its own focus (LumiTask #3034).
//!
//! Views have no HWNDs, so a view's focus is the backend's: at most one
//! focusable view is [`FocusViews::focused`], and it holds keyboard focus
//! while the host window does (no child `EDIT` has it).
//!
//! - **Focus.** A primary press on a focusable view or anything painted
//!   inside it ([`press`], from `view_input::mouse_down`) focuses it and
//!   takes Win32 focus back to the host window from a field. A field taking
//!   focus (`EN_SETFOCUS`) blurs the view ([`edit_took_focus`]).
//! - **A press elsewhere blurs.** A primary press on painted content outside
//!   every focusable view blurs whatever holds focus, as a click on a
//!   non-focusable element does on web: the focused view hears
//!   `on_focus_change(false)`, and a focused field (a child `EDIT`) loses
//!   Win32 focus to the host window, so its own `EN_KILLFOCUS` runs its
//!   `on_blur` (and a `BlurOutcome::Keep` takes it back, `blur_policy`).
//!   Win32 never does this itself: a click on the parent's client area
//!   leaves keyboard focus in the child. A press inside a subtree marked
//!   with `InputOps::mark_preserves_focus` (a combobox's option menu, an
//!   input's adornments) blurs nothing, so the field keeps focus while its
//!   menu takes the click ([`mark_preserves_focus`]).
//!   `ViewHandle::focus` needs no attach: the view is focused at once and
//!   hears keys as soon as it is on screen. The backend has no Tab
//!   traversal for any control, fields included, so a view is no Tab stop
//!   here.
//! - **Keys.** The host's message pump offers every message to
//!   [`pre_dispatch`] before the field and app-level key paths. While a view
//!   is focused, a key message for the host window runs the view's
//!   `on_key_down` / `on_key_up`, then the app's `on_key` sink (which hears
//!   a key the view prevented), and the pump skips the app path for it. A
//!   prevented down is swallowed (no `TranslateMessage`, so no `WM_CHAR`,
//!   and no Escape dismissal), and so is its release.
//! - **Text.** With `on_text`, an unprevented key's `WM_CHAR` is `Typed`
//!   text (UTF-16 surrogate pairs joined; control characters, which Enter,
//!   Tab, Backspace and Ctrl chords make, are keys and never text); the
//!   `WM_CHAR` that completes a dead key (`WM_DEADCHAR`) is `Ime`. An input
//!   method's result string (`WM_IME_COMPOSITION` with `GCS_RESULTSTR`,
//!   [`ime_composition`]) is one `Ime` event; its composition is the
//!   system's to draw (commit-only). Ctrl+V and Shift+Insert read the
//!   clipboard through the clipboard SDK as `Paste`.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use runtime_shared::primitives::key::{KeyDownHandler, KeyOutcome};
use runtime_shared::{FocusWithinHandler, KeyUpHandler, TextEvent, TextEventSource, TextHandler};
use windows::Win32::UI::WindowsAndMessaging::MSG;

use crate::app_keys::KeyboardSlot;
use crate::WindowsBackend;

/// `WM_CHAR`, `WM_DEADCHAR`, `WM_IME_COMPOSITION`.
const WM_CHAR: u32 = 0x0102;
const WM_DEADCHAR: u32 = 0x0103;
pub const WM_IME_COMPOSITION: u32 = 0x010F;
/// `GCS_RESULTSTR`: the composition's committed string is ready.
const GCS_RESULTSTR: u32 = 0x0800;
/// `VK_PROCESSKEY`: an open input method took the key.
const VK_PROCESSKEY: u32 = 0xE5;
const VK_V: u32 = 0x56;
const VK_INSERT: u32 = 0x2D;

/// One focusable view's handlers.
#[derive(Default)]
struct FocusView {
    focusable: bool,
    down: Option<KeyDownHandler>,
    up: Option<KeyUpHandler>,
    text: Option<TextHandler>,
    own_focus: Option<FocusWithinHandler>,
}

/// Every focusable view, and which one holds focus.
#[derive(Default)]
pub(crate) struct FocusViews {
    views: HashMap<u64, FocusView>,
    focused: Option<u64>,
    /// A high surrogate whose low half hasn't arrived yet.
    high: Option<u16>,
    /// A `WM_DEADCHAR` came: the next `WM_CHAR` completes a dead key.
    after_dead: bool,
    /// Keys whose down was swallowed and that haven't been released.
    swallowed: Vec<u32>,
    /// Roots of the subtrees a press inside of blurs nothing
    /// (`InputOps::mark_preserves_focus`).
    preserving: HashSet<u64>,
}

impl FocusViews {
    fn view(&mut self, id: u64) -> &mut FocusView {
        self.views.entry(id).or_default()
    }

    /// Whether node `id`'s subtree is marked focus-preserving.
    #[cfg(test)]
    pub(crate) fn preserves(&self, id: u64) -> bool {
        self.preserving.contains(&id)
    }

    /// A node left the tree.
    pub(crate) fn forget(&mut self, id: u64) {
        self.views.remove(&id);
        self.preserving.remove(&id);
        if self.focused == Some(id) {
            self.focused = None;
            self.reset_input();
        }
    }

    fn reset_input(&mut self) {
        self.high = None;
        self.after_dead = false;
        self.swallowed.clear();
    }

    /// The focused view's text handler.
    fn focused_text(&self) -> Option<TextHandler> {
        self.focused.and_then(|id| self.views.get(&id)).and_then(|v| v.text.clone())
    }

    /// Whether a view holds focus.
    pub(crate) fn has_focus(&self) -> bool {
        self.focused.is_some()
    }

    /// Drop focus (a field took it): the old view's report.
    pub(crate) fn take_focus(&mut self) -> Option<FocusWithinHandler> {
        let id = self.focused.take()?;
        self.reset_input();
        self.views.get(&id).and_then(|v| v.own_focus.clone())
    }
}

/// `on_focus_change`, on the next turn: a focus change can happen inside a
/// flush, and the handler runs author code. The vocabulary drops repeats.
pub(crate) fn report(handler: Option<FocusWithinHandler>, focused: bool) {
    if let Some(h) = handler {
        runtime_shared::schedule_microtask(move || runtime_shared::cycle(|| h(focused)));
    }
}

pub(crate) fn set_focusable(b: &mut WindowsBackend, id: u64, focusable: bool) {
    b.focus_views.view(id).focusable = focusable;
    if !focusable && b.focus_views.focused == Some(id) {
        report(b.focus_views.take_focus(), false);
    }
}

pub(crate) fn set_key_handlers(b: &mut WindowsBackend, id: u64, down: Option<KeyDownHandler>, up: Option<KeyUpHandler>) {
    let v = b.focus_views.view(id);
    v.down = down;
    v.up = up;
}

pub(crate) fn set_text_handler(b: &mut WindowsBackend, id: u64, handler: TextHandler) {
    b.focus_views.view(id).text = Some(handler);
}

pub(crate) fn set_own_focus_handler(b: &mut WindowsBackend, id: u64, handler: FocusWithinHandler) {
    b.focus_views.view(id).own_focus = Some(handler);
}

/// Focus `id` (`ViewHandle::focus`, a press). A view that isn't focusable
/// refuses.
pub(crate) fn focus(cell: &RefCell<WindowsBackend>, id: u64) {
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetFocus, SetFocus};
    let Ok(mut b) = cell.try_borrow_mut() else { return };
    if !b.focus_views.views.get(&id).is_some_and(|v| v.focusable) || b.focus_views.focused == Some(id) {
        return;
    }
    let old = b.focus_views.take_focus();
    b.focus_views.focused = Some(id);
    let new = b.focus_views.views.get(&id).and_then(|v| v.own_focus.clone());
    let host = b.host_hwnd;
    drop(b);
    // From a field back to the host window, so the keys come to the pump
    // addressed to it. The field's EN_KILLFOCUS runs its blur.
    unsafe {
        if GetFocus() != host {
            let _ = SetFocus(Some(host));
        }
    }
    report(old, false);
    report(new, true);
}

/// `ViewHandle::blur`.
pub(crate) fn blur(cell: &RefCell<WindowsBackend>, id: u64) {
    let Ok(mut b) = cell.try_borrow_mut() else { return };
    if b.focus_views.focused == Some(id) {
        let old = b.focus_views.take_focus();
        drop(b);
        report(old, false);
    }
}

/// A primary press on the hit `chain` (deepest first): the nearest
/// focusable view on it takes focus.
pub(crate) fn press(cell: &RefCell<WindowsBackend>, chain: &[u64]) {
    let (target, preserves, host) = {
        let Ok(b) = cell.try_borrow() else { return };
        let fv = &b.focus_views;
        let target = chain.iter().copied().find(|id| fv.views.get(id).is_some_and(|v| v.focusable));
        (target, chain.iter().any(|id| fv.preserving.contains(id)), b.host_hwnd)
    };
    match target {
        Some(id) => focus(cell, id),
        None if !preserves => blur_on_press(cell, host),
        None => {}
    }
}

/// Mark `id`'s subtree as one a press inside of blurs nothing (module docs).
pub(crate) fn mark_preserves_focus(b: &mut WindowsBackend, id: u64) {
    b.focus_views.preserving.insert(id);
}

/// A live `preserves_focus`.
pub(crate) fn set_preserves_focus(b: &mut WindowsBackend, id: u64, preserve: bool) {
    if preserve {
        b.focus_views.preserving.insert(id);
    } else {
        b.focus_views.preserving.remove(&id);
    }
}

/// A press outside every focusable view: blur the focused view, and take
/// Win32 focus from a child control (a field) back to the host window.
/// No backend borrow is held while the field's `EN_KILLFOCUS` runs.
fn blur_on_press(cell: &RefCell<WindowsBackend>, host: windows::Win32::Foundation::HWND) {
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetFocus, SetFocus};
    use windows::Win32::UI::WindowsAndMessaging::IsChild;
    let old = {
        let Ok(mut b) = cell.try_borrow_mut() else { return };
        b.focus_views.take_focus()
    };
    report(old, false);
    unsafe {
        let focus = GetFocus();
        if !focus.is_invalid() && focus != host && IsChild(host, focus).as_bool() {
            let _ = SetFocus(Some(host));
        }
    }
}

/// What [`pre_dispatch`] did with a message.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Routed {
    /// Not the focused view's: the pump goes on as before.
    NotMine,
    /// The view and the app sink heard it and let it through: the pump
    /// skips the field and app-level paths and dispatches it.
    Delivered,
    /// Swallowed: the pump neither translates nor dispatches it.
    Swallow,
}

/// Offer a retrieved message to the focused view (module docs). No backend
/// borrow is held while a handler runs.
pub fn pre_dispatch(cell: &RefCell<WindowsBackend>, keyboard: &KeyboardSlot, msg: &MSG) -> Routed {
    let down = crate::keymap::key_message_is_down(msg.message);
    if down.is_none() && msg.message != WM_CHAR && msg.message != WM_DEADCHAR {
        return Routed::NotMine;
    }
    let Ok(b) = cell.try_borrow() else { return Routed::NotMine };
    let Some(id) = b.focus_views.focused else { return Routed::NotMine };
    if msg.hwnd != b.host_hwnd {
        return Routed::NotMine;
    }
    let Some(view) = b.focus_views.views.get(&id).filter(|v| v.focusable) else { return Routed::NotMine };
    let (down_h, up_h, text) = (view.down.clone(), view.up.clone(), view.text.clone());
    drop(b);

    let Some(down) = down else {
        return char_message(cell, msg, text);
    };
    crate::user_activity::observe_key(msg.message, crate::newcore::schedule_flush);
    let vk = msg.wParam.0 as u32 & 0xFFFF;
    let ev = unsafe { crate::app_keys::translate(down, vk, msg.lParam.0) };
    if !down {
        if let Some(h) = up_h {
            let _ = h(&ev.to_key_event());
        }
        let _ = keyboard.deliver(&ev);
        let swallowed = cell.try_borrow_mut().is_ok_and(|mut b| {
            let keys = &mut b.focus_views.swallowed;
            let held = keys.contains(&vk);
            keys.retain(|&k| k != vk);
            held
        });
        return if swallowed { Routed::Swallow } else { Routed::Delivered };
    }
    let mut view_event = ev.to_key_event();
    view_event.composing = vk == VK_PROCESSKEY;
    let view = down_h.map_or(KeyOutcome::Default, |h| h(&view_event));
    // The app hears the key whatever the view answered.
    let app = keyboard.deliver(&ev);
    let mut swallow = view == KeyOutcome::PreventDefault || app == KeyOutcome::PreventDefault;
    if !swallow && text.is_some() && is_paste_chord(vk, ev.ctrl, ev.shift, ev.alt, ev.meta) {
        if let (Some(h), Some(pasted)) = (&text, clipboard::text_now()) {
            deliver(h, pasted, TextEventSource::Paste);
        }
        swallow = true;
    }
    if let Ok(mut b) = cell.try_borrow_mut() {
        let keys = &mut b.focus_views.swallowed;
        keys.retain(|&k| k != vk);
        if swallow {
            keys.push(vk);
        }
    }
    if swallow { Routed::Swallow } else { Routed::Delivered }
}

/// `WM_CHAR` / `WM_DEADCHAR` for the focused view.
fn char_message(cell: &RefCell<WindowsBackend>, msg: &MSG, text: Option<TextHandler>) -> Routed {
    let Some(text) = text else { return Routed::NotMine };
    let Ok(mut b) = cell.try_borrow_mut() else { return Routed::NotMine };
    let fv = &mut b.focus_views;
    if msg.message == WM_DEADCHAR {
        fv.after_dead = true;
        return Routed::Swallow;
    }
    let got = char_text(&mut fv.high, msg.wParam.0 as u16);
    let source = if got.is_some() && std::mem::take(&mut fv.after_dead) {
        TextEventSource::Ime
    } else {
        TextEventSource::Typed
    };
    drop(b);
    if let Some(s) = got {
        deliver(&text, s, source);
    }
    Routed::Swallow
}

/// `WM_IME_COMPOSITION` on the host window: `true` when it carried a result
/// string for the focused view, which then took it as `Ime`. The host
/// returns 0 without `DefWindowProc`, so no `WM_IME_CHAR` / `WM_CHAR` types
/// it a second time.
pub fn ime_composition(cell: &RefCell<WindowsBackend>, hwnd: windows::Win32::Foundation::HWND, lparam: isize) -> bool {
    use windows::Win32::UI::Input::Ime::{ImmGetCompositionStringW, ImmGetContext, ImmReleaseContext, GCS_RESULTSTR as RESULT};
    if lparam as u32 & GCS_RESULTSTR == 0 {
        return false;
    }
    let text = {
        let Ok(b) = cell.try_borrow() else { return false };
        if hwnd != b.host_hwnd {
            return false;
        }
        b.focus_views.focused_text()
    };
    let Some(text) = text else { return false };
    let result = unsafe {
        let himc = ImmGetContext(hwnd);
        if himc.is_invalid() {
            return false;
        }
        let bytes = ImmGetCompositionStringW(himc, RESULT, None, 0);
        let mut buf = vec![0u16; (bytes.max(0) as usize) / 2];
        if !buf.is_empty() {
            ImmGetCompositionStringW(himc, RESULT, Some(buf.as_mut_ptr().cast()), (buf.len() * 2) as u32);
        }
        let _ = ImmReleaseContext(hwnd, himc);
        String::from_utf16_lossy(&buf)
    };
    deliver(&text, result, TextEventSource::Ime);
    true
}

/// A field took Win32 focus (`EN_SETFOCUS`): the view loses it.
pub(crate) fn edit_took_focus(cell: &RefCell<WindowsBackend>) {
    let Ok(mut b) = cell.try_borrow_mut() else { return };
    let old = b.focus_views.take_focus();
    drop(b);
    report(old, false);
}

fn deliver(h: &TextHandler, text: String, source: TextEventSource) {
    if !text.is_empty() {
        h(&TextEvent::new(text, source));
    }
}

/// One `WM_CHAR` UTF-16 unit → the text it completes. A high surrogate waits
/// for its low half; control characters (Enter, Tab, Backspace, Escape,
/// Ctrl chords) are keys, not text.
fn char_text(high: &mut Option<u16>, unit: u16) -> Option<String> {
    match unit {
        0xD800..=0xDBFF => {
            *high = Some(unit);
            None
        }
        0xDC00..=0xDFFF => {
            let h = high.take()?;
            String::from_utf16(&[h, unit]).ok()
        }
        _ => {
            *high = None;
            char::from_u32(unit as u32).filter(|c| !c.is_control()).map(String::from)
        }
    }
}

/// Ctrl+V or Shift+Insert, with no Alt or Win.
fn is_paste_chord(vk: u32, ctrl: bool, shift: bool, alt: bool, meta: bool) -> bool {
    !alt && !meta && ((ctrl && vk == VK_V) || (shift && !ctrl && vk == VK_INSERT))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn surrogate_pairs_join_and_control_chars_are_keys() {
        let mut high = None;
        assert_eq!(char_text(&mut high, 'a' as u16), Some("a".into()));
        assert_eq!(char_text(&mut high, 0xD83D), None, "a high surrogate waits");
        assert_eq!(char_text(&mut high, 0xDE00), Some("😀".into()));
        for c in ['\r', '\t', '\u{8}', '\u{1b}', '\u{1}', '\u{7f}'] {
            assert_eq!(char_text(&mut high, c as u16), None, "{c:?} is a key");
        }
        assert_eq!(char_text(&mut high, 0xDE00), None, "a lone low surrogate is nothing");
        char_text(&mut high, 0xD83D);
        assert_eq!(char_text(&mut high, 'b' as u16), Some("b".into()), "a broken pair drops its high half");
        assert_eq!(high, None);
    }

    #[test]
    fn paste_chords() {
        assert!(is_paste_chord(VK_V, true, false, false, false));
        assert!(is_paste_chord(VK_V, true, true, false, false), "Ctrl+Shift+V, the terminal paste");
        assert!(is_paste_chord(VK_INSERT, false, true, false, false));
        assert!(!is_paste_chord(VK_V, false, false, false, false));
        assert!(!is_paste_chord(VK_V, true, false, true, false), "Ctrl+Alt is AltGr");
        assert!(!is_paste_chord(VK_INSERT, true, true, false, false));
    }

    #[test]
    fn regression_a_field_taking_focus_blurs_the_view_and_forgets_input_state() {
        let mut fv = FocusViews::default();
        let reported = std::rc::Rc::new(std::cell::Cell::new(None));
        let r = reported.clone();
        fv.view(7).own_focus = Some(std::rc::Rc::new(move |f| r.set(Some(f))));
        fv.view(7).focusable = true;
        fv.focused = Some(7);
        fv.high = Some(0xD83D);
        fv.swallowed.push(VK_V);
        let h = fv.take_focus().expect("the view's report");
        h(false);
        assert_eq!(reported.get(), Some(false));
        assert_eq!(fv.focused, None);
        assert!(fv.high.is_none() && fv.swallowed.is_empty());
        assert!(fv.take_focus().is_none(), "nothing focused now");
    }
}
