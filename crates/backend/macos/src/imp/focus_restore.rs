//! `PortalOps::save_focus` / `restore_focus` on macOS: which view had
//! keyboard focus before a navigator opened a surface over a screen, or
//! moved a live screen, and giving it first responder again.
//!
//! The saved view is held weakly. A text field being typed into is first
//! responder through the window's shared field editor, so the field is what
//! is saved; `makeFirstResponder:` selects a field's whole text, so the
//! selection is saved with it and put back.
//!
//! The change is made on a later turn: `becomeFirstResponder` runs a text
//! view's state and focus handlers inside the call, and the caller holds a
//! borrow of the backend.

use std::any::Any;

use objc2::rc::{Retained, WeakId};
use objc2::runtime::AnyObject;
use objc2::{class, msg_send};
use objc2_app_kit::NSView;
use objc2_foundation::NSRange;

struct SavedFocus {
    view: WeakId<NSView>,
    selection: Option<NSRange>,
}

unsafe fn is_kind(object: *mut AnyObject, class: &objc2::runtime::AnyClass) -> bool {
    msg_send![object, isKindOfClass: class]
}

/// The view a window's first responder stands for: the field behind a field
/// editor, the responder itself for any other view. `None` when nothing but
/// the window has focus.
unsafe fn focused_view(window: *mut AnyObject) -> Option<*mut NSView> {
    let first: *mut AnyObject = msg_send![window, firstResponder];
    if first.is_null() || first == window || !is_kind(first, class!(NSView)) {
        return None;
    }
    if is_kind(first, class!(NSTextView)) {
        let editor: bool = msg_send![first, isFieldEditor];
        if editor {
            let field: *mut AnyObject = msg_send![first, delegate];
            return (!field.is_null() && is_kind(field, class!(NSView))).then_some(field.cast());
        }
    }
    Some(first.cast())
}

/// The text object editing `view`: a text view itself, or the field editor
/// of a focused field.
unsafe fn editor_of(view: &NSView) -> Option<*mut AnyObject> {
    let object = view as *const NSView as *mut AnyObject;
    if is_kind(object, class!(NSTextView)) {
        return Some(object);
    }
    if !is_kind(object, class!(NSTextField)) {
        return None;
    }
    let editor: *mut AnyObject = msg_send![view, currentEditor];
    (!editor.is_null()).then_some(editor)
}

/// The window the user is typing in, else the host's.
unsafe fn window_of(host: Option<&NSView>) -> *mut AnyObject {
    let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
    let key: *mut AnyObject = msg_send![app, keyWindow];
    match host {
        _ if !key.is_null() => key,
        Some(host) => msg_send![host, window],
        None => key,
    }
}

fn save(host: Option<&NSView>) -> Option<Box<dyn Any>> {
    unsafe {
        let window = window_of(host);
        if window.is_null() {
            return None;
        }
        let view = Retained::retain(focused_view(window)?)?;
        let selection = editor_of(&view).map(|editor| msg_send![editor, selectedRange]);
        Some(Box::new(SavedFocus { view: WeakId::from_retained(&view), selection }))
    }
}

/// The saved view when focus may go back to it: still in a window, whose
/// focus is on the window or the view itself. Another focused view means
/// the user moved on.
fn target(saved: &SavedFocus) -> Option<(Retained<NSView>, *mut AnyObject)> {
    let view = saved.view.load()?;
    unsafe {
        let window: *mut AnyObject = msg_send![&*view, window];
        if window.is_null() {
            return None;
        }
        match focused_view(window) {
            Some(other) if !std::ptr::eq(other, &*view) => None,
            _ => Some((view, window)),
        }
    }
}

fn restore(saved: Box<dyn Any>) -> bool {
    let Ok(saved) = saved.downcast::<SavedFocus>() else { return false };
    if target(&saved).is_none() {
        return false;
    }
    runtime_shared::scheduling::after_ms_detached(0, move || {
        // Asked again: the user may have moved on since.
        let Some((view, window)) = target(&saved) else { return };
        unsafe {
            // Not again on the view that has it: a field would start a new
            // editing session.
            if !crate::imp::view::holds_keyboard_focus(&view) {
                let _: bool = msg_send![window, makeFirstResponder: &*view];
            }
            if let (Some(selection), Some(editor)) = (saved.selection, editor_of(&view)) {
                let _: () = msg_send![editor, setSelectedRange: selection];
            }
        }
    });
    true
}

impl super::MacosBackend {
    pub(crate) fn save_focus_impl(&self) -> Option<Box<dyn Any>> {
        save(self.host_root.as_deref())
    }

    pub(crate) fn restore_focus_impl(&self, saved: Box<dyn Any>) -> bool {
        restore(saved)
    }
}
