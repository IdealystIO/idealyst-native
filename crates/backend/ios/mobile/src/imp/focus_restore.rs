//! `PortalOps::save_focus` / `restore_focus` on iOS: which view was first
//! responder, and which element VoiceOver was on, before a navigator opened
//! a surface over a screen or moved a live screen, and giving both back.
//!
//! Both are held weakly. The change is made on a later main-queue turn:
//! `becomeFirstResponder` drives the focus state synchronously and the
//! caller holds a borrow of the backend, and a surface's portal joins the
//! window on a queued turn of its own (`portal.rs`).

use std::any::Any;

use objc2::rc::{Retained, WeakId};
use objc2::runtime::{AnyObject, NSObject};
use objc2::{msg_send, msg_send_id};
use objc2_ui_kit::{UIAccessibilityLayoutChangedNotification, UIAccessibilityPostNotification, UIView};

extern "C" {
    /// The element an assistive technology has focus on; `nil` asks for any
    /// of them. Nil when none runs.
    fn UIAccessibilityFocusedElement(technology: *const AnyObject) -> *mut AnyObject;
}

struct SavedFocus {
    responder: Option<WeakId<UIView>>,
    accessibility: Option<WeakId<NSObject>>,
}

/// The first responder in `view`'s subtree. UIKit has no public getter.
fn first_responder(view: &UIView) -> Option<Retained<UIView>> {
    let is_first: bool = unsafe { msg_send![view, isFirstResponder] };
    if is_first {
        // SAFETY: a live view; the retain takes its own count.
        return unsafe { Retained::retain(view as *const UIView as *mut UIView) };
    }
    view.subviews().iter().find_map(first_responder)
}

fn window_of(view: &UIView) -> Option<Retained<UIView>> {
    unsafe { msg_send_id![view, window] }
}

fn save(host: Option<&UIView>) -> Option<Box<dyn Any>> {
    let responder = host.and_then(window_of).and_then(|window| first_responder(&window));
    let element: Option<Retained<NSObject>> =
        unsafe { Retained::retain(UIAccessibilityFocusedElement(std::ptr::null()).cast::<NSObject>()) };
    if responder.is_none() && element.is_none() {
        return None;
    }
    Some(Box::new(SavedFocus {
        responder: responder.map(|view| WeakId::from_retained(&view)),
        accessibility: element.map(|element| WeakId::from_retained(&element)),
    }))
}

/// Whether the user moved on: a view other than the saved one is first
/// responder, and not one of the backend's own that only hears keys
/// (`key_input_policy::user_moved_on`).
fn moved_on(view: &UIView) -> bool {
    let holder = window_of(view).and_then(|window| first_responder(&window));
    let is_saved = holder.as_ref().is_some_and(|holder| std::ptr::eq(&**holder, view));
    let class = holder.as_ref().map(|holder| {
        let object: &AnyObject = holder;
        object.class().name()
    });
    crate::key_input_policy::user_moved_on(class, is_saved)
}

fn restore(saved: Box<dyn Any>) -> bool {
    let Ok(saved) = saved.downcast::<SavedFocus>() else { return false };
    let responder = saved.responder.as_ref().and_then(|w| w.load());
    let element = saved.accessibility.as_ref().and_then(|w| w.load());
    // A released screen's views have left their superviews.
    let mounted = responder.as_ref().is_some_and(|v| v.superview().is_some() && !moved_on(v));
    if !mounted && element.is_none() {
        return false;
    }
    super::portal::schedule_main(move || {
        if let Some(view) = saved.responder.as_ref().and_then(|w| w.load()) {
            if window_of(&view).is_some() && !moved_on(&view) {
                let _: bool = unsafe { msg_send![&view, becomeFirstResponder] };
            }
        }
        // VoiceOver always has focus on something, so it can't say the user
        // moved on: an element still on screen takes it back.
        let Some(element) = saved.accessibility.as_ref().and_then(|w| w.load()) else { return };
        let is_view: bool = unsafe { msg_send![&element, isKindOfClass: objc2::class!(UIView)] };
        if is_view {
            let view: &UIView = unsafe { &*(Retained::as_ptr(&element).cast::<UIView>()) };
            if window_of(view).is_none() {
                return;
            }
        }
        unsafe {
            UIAccessibilityPostNotification(UIAccessibilityLayoutChangedNotification, Some(&element));
        }
    });
    true
}

impl super::IosBackend {
    pub(crate) fn save_focus_impl(&self) -> Option<Box<dyn Any>> {
        save(self.host_root.as_deref())
    }

    pub(crate) fn restore_focus_impl(&self, saved: Box<dyn Any>) -> bool {
        restore(saved)
    }
}
