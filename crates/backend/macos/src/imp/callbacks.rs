//! NSObject subclasses that bridge AppKit `target/action` selectors
//! to Rust closures. Mirrors the iOS backend's
//! `callbacks.rs` shape — different subclass per parameter shape so
//! each method's signature matches what the AppKit sender expects.
//!
//! Each control's `setTarget:` / `setAction:` keeps the target as a
//! **weak** reference. The owning [`MacosBackend`] stashes the
//! `Retained<...>` in `callback_targets` for the backend's lifetime
//! so the target survives long enough for every dispatched action
//! to find a live receiver.

use objc2::rc::Retained;
use objc2::runtime::{NSObject as NSObjectRuntime, NSObjectProtocol};
use objc2::{declare_class, msg_send, msg_send_id, mutability, ClassType, DeclaredClass};
use objc2_app_kit::NSControl;
use objc2_foundation::{MainThreadMarker, NSObject};
use std::cell::RefCell;
use std::rc::Rc;

use crate::deferred_policy::{defer_while, Liveness};

/// Queue `f` for the next turn, to run only while `live` holds — see
/// `deferred_policy`.
fn next_turn_while(live: &Rc<std::cell::Cell<bool>>, f: impl FnOnce() + 'static) {
    defer_while(live, |turn| runtime_shared::schedule_microtask(turn), f);
}

// =========================================================================
// CallbackTarget — fires a `Fn()` from `-(IBAction)invoke:(id)sender`.
// Used for NSButton clicks.
// =========================================================================

pub(crate) struct CallbackTargetIvars {
    pub(crate) callback: RefCell<Option<Rc<dyn Fn()>>>,
}

declare_class!(
    pub(crate) struct CallbackTarget;

    unsafe impl ClassType for CallbackTarget {
        type Super = NSObject;
        type Mutability = mutability::MainThreadOnly;
        const NAME: &'static str = "IdealystCallbackTarget";
    }

    impl DeclaredClass for CallbackTarget {
        type Ivars = CallbackTargetIvars;
    }

    unsafe impl NSObjectProtocol for CallbackTarget {}

    unsafe impl CallbackTarget {
        #[method(invoke:)]
        fn invoke(&self, _sender: &NSObjectRuntime) {
            if let Some(cb) = self.ivars().callback.borrow().as_ref().cloned() {
                cb();
            }
        }
    }
);

impl CallbackTarget {
    pub(crate) fn new(mtm: MainThreadMarker, callback: Rc<dyn Fn()>) -> Retained<Self> {
        let this = mtm.alloc::<Self>();
        let this = this.set_ivars(CallbackTargetIvars {
            callback: RefCell::new(Some(callback)),
        });
        unsafe { msg_send_id![super(this), init] }
    }
}

// =========================================================================
// BoolCallbackTarget — fires a `Fn(bool)` from an NSSwitch / NSButton
// in checkbox mode. Reads the sender's `state` (NSControlStateValueOn
// = 1, NSControlStateValueOff = 0) and forwards.
// =========================================================================

pub(crate) struct BoolCallbackTargetIvars {
    pub(crate) callback: RefCell<Option<Rc<dyn Fn(bool)>>>,
}

declare_class!(
    pub(crate) struct BoolCallbackTarget;

    unsafe impl ClassType for BoolCallbackTarget {
        type Super = NSObject;
        type Mutability = mutability::MainThreadOnly;
        const NAME: &'static str = "IdealystBoolCallbackTarget";
    }

    impl DeclaredClass for BoolCallbackTarget {
        type Ivars = BoolCallbackTargetIvars;
    }

    unsafe impl NSObjectProtocol for BoolCallbackTarget {}

    unsafe impl BoolCallbackTarget {
        #[method(invoke:)]
        fn invoke(&self, sender: &NSObjectRuntime) {
            if let Some(cb) = self.ivars().callback.borrow().as_ref().cloned() {
                // `state` is an NSInteger; 1 = on, 0 = off. NSSwitch
                // uses 1/0 directly; NSButton in checkbox/toggle style
                // uses NSControlStateValueOn/Off which are also 1/0.
                let state: isize = unsafe { msg_send![sender, state] };
                cb(state == 1);
            }
        }
    }
);

impl BoolCallbackTarget {
    pub(crate) fn new(mtm: MainThreadMarker, callback: Rc<dyn Fn(bool)>) -> Retained<Self> {
        let this = mtm.alloc::<Self>();
        let this = this.set_ivars(BoolCallbackTargetIvars {
            callback: RefCell::new(Some(callback)),
        });
        unsafe { msg_send_id![super(this), init] }
    }
}

// =========================================================================
// FloatCallbackTarget — fires a `Fn(f32)` from an NSSlider / NSControl
// whose `value` is a `double`. Reads `doubleValue` and forwards as f32.
// =========================================================================

pub(crate) struct FloatCallbackTargetIvars {
    pub(crate) callback: RefCell<Option<Rc<dyn Fn(f32)>>>,
}

declare_class!(
    pub(crate) struct FloatCallbackTarget;

    unsafe impl ClassType for FloatCallbackTarget {
        type Super = NSObject;
        type Mutability = mutability::MainThreadOnly;
        const NAME: &'static str = "IdealystFloatCallbackTarget";
    }

    impl DeclaredClass for FloatCallbackTarget {
        type Ivars = FloatCallbackTargetIvars;
    }

    unsafe impl NSObjectProtocol for FloatCallbackTarget {}

    unsafe impl FloatCallbackTarget {
        #[method(invoke:)]
        fn invoke(&self, sender: &NSObjectRuntime) {
            if let Some(cb) = self.ivars().callback.borrow().as_ref().cloned() {
                let value: f64 = unsafe { msg_send![sender, doubleValue] };
                cb(value as f32);
            }
        }
    }
);

impl FloatCallbackTarget {
    pub(crate) fn new(mtm: MainThreadMarker, callback: Rc<dyn Fn(f32)>) -> Retained<Self> {
        let this = mtm.alloc::<Self>();
        let this = this.set_ivars(FloatCallbackTargetIvars {
            callback: RefCell::new(Some(callback)),
        });
        unsafe { msg_send_id![super(this), init] }
    }
}

// =========================================================================
// StringCallbackTarget — fires a `Fn(String)` from an NSTextField's
// `controlTextDidChange:` notification (NotificationCenter-driven,
// not target/action).
//
// The receiver method is `controlTextDidChange:` — NSTextField fires
// this on every keystroke when its delegate or notification observer
// implements it. We register the same selector against
// NSNotificationCenter via `addObserver:selector:name:object:`.
// =========================================================================

pub(crate) struct StringCallbackTargetIvars {
    pub(crate) callback: RefCell<Option<Rc<dyn Fn(String)>>>,
}

declare_class!(
    pub(crate) struct StringCallbackTarget;

    unsafe impl ClassType for StringCallbackTarget {
        type Super = NSObject;
        type Mutability = mutability::MainThreadOnly;
        const NAME: &'static str = "IdealystStringCallbackTarget";
    }

    impl DeclaredClass for StringCallbackTarget {
        type Ivars = StringCallbackTargetIvars;
    }

    unsafe impl NSObjectProtocol for StringCallbackTarget {}

    unsafe impl StringCallbackTarget {
        #[method(controlTextDidChange:)]
        fn control_text_did_change(&self, notification: &NSObjectRuntime) {
            if let Some(cb) = self.ivars().callback.borrow().as_ref().cloned() {
                // `notification.object` is the NSTextField; ask it for
                // its `stringValue`. NSTextField is an NSControl.
                let sender: *mut NSControl = unsafe { msg_send![notification, object] };
                if sender.is_null() {
                    return;
                }
                let ns: *mut objc2_foundation::NSString =
                    unsafe { msg_send![sender, stringValue] };
                if ns.is_null() {
                    return;
                }
                let ns_ref: &objc2_foundation::NSString = unsafe { &*ns };
                cb(ns_ref.to_string());
            }
        }

        /// `NSTextDidChangeNotification` — fires for `NSTextView`
        /// (multi-line editor backing our `TextArea` primitive)
        /// on every edit. NSTextView is NOT an NSControl, so we
        /// can't reach its content through `stringValue`; the
        /// canonical accessor is `string` (returns `NSString*`).
        /// Same callback Rc carries the value back to the
        /// framework.
        #[method(textDidChange:)]
        fn text_did_change(&self, notification: &NSObjectRuntime) {
            if let Some(cb) = self.ivars().callback.borrow().as_ref().cloned() {
                let sender: *mut NSObjectRuntime =
                    unsafe { msg_send![notification, object] };
                if sender.is_null() {
                    return;
                }
                let ns: *mut objc2_foundation::NSString =
                    unsafe { msg_send![sender, string] };
                if ns.is_null() {
                    return;
                }
                let ns_ref: &objc2_foundation::NSString = unsafe { &*ns };
                cb(ns_ref.to_string());
                // Autogrow parity (§7): the edit changed the wrapped height.
                // Dirty the text view's Taffy node + schedule a coalesced pass
                // so the box grows/shrinks as the user types. A controlled
                // text_area also re-measures via `update_text_area_value` on the
                // value write-back; this covers an UNCONTROLLED one (no binding),
                // matching web, which autosizes on the raw `input` event. Runs
                // AFTER `cb` so any synchronous reactive flush has released the
                // backend borrow before `with_global_backend` re-enters it.
                let view = unsafe { &*(sender as *const objc2_app_kit::NSView) };
                crate::imp::with_global_backend(|b| b.note_text_area_edited(view));
            }
        }
    }
);

impl StringCallbackTarget {
    pub(crate) fn new(
        mtm: MainThreadMarker,
        callback: Rc<dyn Fn(String)>,
    ) -> Retained<Self> {
        let this = mtm.alloc::<Self>();
        let this = this.set_ivars(StringCallbackTargetIvars {
            callback: RefCell::new(Some(callback)),
        });
        unsafe { msg_send_id![super(this), init] }
    }
}

// =========================================================================
// SelectionObserverTarget — bridges
// `NSTextViewDidChangeSelectionNotification` (posted by an NSTextView for
// every selection change: typing, arrow keys, clicks, drags,
// `setSelectedRange:`) to a Rust `Fn(usize, usize)` taking the UTF-16
// `(start, end)` of the new selection.
// =========================================================================

pub(crate) struct SelectionObserverTargetIvars {
    pub(crate) callback: RefCell<Option<Rc<dyn Fn(usize, usize)>>>,
}

declare_class!(
    pub(crate) struct SelectionObserverTarget;

    unsafe impl ClassType for SelectionObserverTarget {
        type Super = NSObject;
        type Mutability = mutability::MainThreadOnly;
        const NAME: &'static str = "IdealystSelectionObserverTarget";
    }

    impl DeclaredClass for SelectionObserverTarget {
        type Ivars = SelectionObserverTargetIvars;
    }

    unsafe impl NSObjectProtocol for SelectionObserverTarget {}

    unsafe impl SelectionObserverTarget {
        #[method(selectionDidChange:)]
        fn selection_did_change(&self, notification: &NSObjectRuntime) {
            let Some(cb) = self.ivars().callback.borrow().as_ref().cloned() else {
                return;
            };
            let tv: *mut objc2::runtime::AnyObject = unsafe { msg_send![notification, object] };
            if tv.is_null() {
                return;
            }
            let range: objc2_foundation::NSRange = unsafe { msg_send![tv, selectedRange] };
            cb(range.location, range.location + range.length);
        }
    }
);

impl SelectionObserverTarget {
    pub(crate) fn new(mtm: MainThreadMarker, callback: Rc<dyn Fn(usize, usize)>) -> Retained<Self> {
        let this = mtm.alloc::<Self>();
        let this = this.set_ivars(SelectionObserverTargetIvars { callback: RefCell::new(Some(callback)) });
        unsafe { msg_send_id![super(this), init] }
    }
}

// =========================================================================
// ScrollObserverTarget — bridges `NSViewBoundsDidChangeNotification`
// (fired on an NSScrollView's clipView whenever the user scrolls) to
// a Rust `Fn(f32, f32)` closure.
//
// NSScrollView doesn't expose a delegate \u{2014} the canonical macOS
// pattern is to flip the contentView's `postsBoundsChangedNotifications`
// on, then observe `NSView.boundsDidChangeNotification` keyed on that
// clipView. The observer reads the clipView's `documentVisibleRect`
// origin to recover the current scroll offset.
// =========================================================================

pub(crate) struct ScrollObserverTargetIvars {
    pub(crate) callback: RefCell<Option<Rc<dyn Fn(f32, f32)>>>,
    /// Cleared on removal: gates the turns the callback deferred.
    pub(crate) live: Liveness,
}

declare_class!(
    pub(crate) struct ScrollObserverTarget;

    unsafe impl ClassType for ScrollObserverTarget {
        type Super = NSObject;
        type Mutability = mutability::MainThreadOnly;
        const NAME: &'static str = "IdealystScrollObserverTarget";
    }

    impl DeclaredClass for ScrollObserverTarget {
        type Ivars = ScrollObserverTargetIvars;
    }

    unsafe impl NSObjectProtocol for ScrollObserverTarget {}

    unsafe impl ScrollObserverTarget {
        #[method(boundsDidChange:)]
        fn bounds_did_change(&self, notification: &NSObjectRuntime) {
            let Some(cb) = self.ivars().callback.borrow().as_ref().cloned() else {
                return;
            };
            // `notification.object` is the NSClipView whose bounds
            // changed. Its `bounds.origin` is the current scroll
            // offset in the clip view's coordinate space \u{2014}
            // identical units to web/iOS (CSS pixels / points).
            let clip: *mut objc2::runtime::AnyObject =
                unsafe { msg_send![notification, object] };
            if clip.is_null() {
                return;
            }
            let bounds: objc2_foundation::CGRect = unsafe { msg_send![clip, bounds] };
            cb(bounds.origin.x as f32, bounds.origin.y as f32);
        }
    }
);

impl ScrollObserverTarget {
    pub(crate) fn new(
        mtm: MainThreadMarker,
        callback: Rc<dyn Fn(f32, f32)>,
        live: Liveness,
    ) -> Retained<Self> {
        let this = mtm.alloc::<Self>();
        let this = this.set_ivars(ScrollObserverTargetIvars {
            callback: RefCell::new(Some(callback)),
            live,
        });
        unsafe { msg_send_id![super(this), init] }
    }
}

/// Wire an author `on_scroll` closure to `scroll_view`'s clip view and
/// return the observer target for the caller to retain.
///
/// Shared by `create_scroll_view` and `create_virtualizer` — both wrap
/// an `NSScrollView` and must report offsets identically (CLAUDE.md §7:
/// the two primitives converge in observable behavior, so they cannot
/// have independently-drifting scroll-reporting code).
///
/// Delivery is ASYNCHRONOUS (next main-queue turn), matching web, where
/// a programmatic scroll fires its event after the current task rather
/// than on the caller's stack. AppKit's bounds notification is
/// synchronous, so dispatching inline re-enters the reactive system
/// while the scrolling caller may still hold an arena borrow — that is
/// the "RefCell already borrowed" abort from `handle.scroll_to(..)` in
/// a click handler combined with a `signal.set` inside `on_scroll`.
///
/// Returns `None` when the scroll view has no clip view (nothing to
/// observe); the caller then has nothing to retain.
pub(crate) fn install_scroll_observer(
    mtm: MainThreadMarker,
    scroll_view: &objc2_app_kit::NSView,
    callback: Rc<dyn Fn(f32, f32)>,
) -> Option<Retained<NSObject>> {
    let live = Liveness::new();
    let token = live.token();
    let deferred: Rc<dyn Fn(f32, f32)> = Rc::new(move |x, y| {
        let cb = callback.clone();
        next_turn_while(&token, move || cb(x, y));
    });
    let target = ScrollObserverTarget::new(mtm, deferred, live);

    let clip_view: *mut objc2::runtime::AnyObject =
        unsafe { msg_send![scroll_view, contentView] };
    if clip_view.is_null() {
        return None;
    }
    let _: () = unsafe { msg_send![clip_view, setPostsBoundsChangedNotifications: true] };
    let center: *mut objc2::runtime::AnyObject =
        unsafe { msg_send![objc2::class!(NSNotificationCenter), defaultCenter] };
    let name: Retained<objc2_foundation::NSString> =
        objc2_foundation::NSString::from_str("NSViewBoundsDidChangeNotification");
    let sel = objc2::sel!(boundsDidChange:);
    let _: () = unsafe {
        msg_send![
            center,
            addObserver: &*target,
            selector: sel,
            name: &*name,
            object: clip_view,
        ]
    };
    Some(unsafe { Retained::cast::<NSObject>(target) })
}

/// Observe `scroll_view`'s CLIP VIEW frame and call `callback` (on the
/// next main-queue turn) whenever it changes; returns the observer for
/// the caller to retain, `None` when there is no clip view.
///
/// The clip view's frame is the scrollport: `NSScrollView` re-tiles it
/// when the scroll view resizes AND when a legacy scroller appears, hides
/// or changes style (the "show scroll bars" preference flips every scroll
/// view's `scrollerStyle`) — the last two with the scroll view's own frame
/// unchanged, so a layout-pass hook alone would miss them.
///
/// Delivered through [`observe_notification`], deferred for the same
/// re-entrancy reason as [`install_scroll_observer`]: AppKit posts the
/// notification inside `setFrame:`, i.e. in the middle of a layout pass.
pub(crate) fn install_clip_frame_observer(
    mtm: MainThreadMarker,
    scroll_view: &objc2_app_kit::NSView,
    callback: Rc<dyn Fn()>,
) -> Option<Retained<NSObject>> {
    let clip_view: *mut objc2::runtime::AnyObject = unsafe { msg_send![scroll_view, contentView] };
    if clip_view.is_null() {
        return None;
    }
    let _: () = unsafe { msg_send![clip_view, setPostsFrameChangedNotifications: true] };
    Some(observe_notification(mtm, "NSViewFrameDidChangeNotification", clip_view, callback))
}

pub(crate) struct NotificationTargetIvars {
    callback: Rc<dyn Fn()>,
    live: Liveness,
}

declare_class!(
    /// Observer for [`observe_notification`]: `fire:` runs its callback
    /// whatever the notification carries — unlike `ScrollObserverTarget`,
    /// which reads a clip view off `notification.object` and so can't
    /// observe a notification posted with no object (the scroller-style
    /// preference change).
    pub(crate) struct NotificationTarget;

    unsafe impl ClassType for NotificationTarget {
        type Super = NSObject;
        type Mutability = mutability::MainThreadOnly;
        const NAME: &'static str = "IdealystNotificationTarget";
    }

    impl DeclaredClass for NotificationTarget {
        type Ivars = NotificationTargetIvars;
    }

    unsafe impl NSObjectProtocol for NotificationTarget {}

    unsafe impl NotificationTarget {
        #[method(fire:)]
        fn fire(&self, _notification: &NSObjectRuntime) {
            (self.ivars().callback)();
        }
    }
);

pub(crate) struct KeyValueTargetIvars {
    callback: Rc<dyn Fn()>,
    live: Liveness,
}

declare_class!(
    /// Key-value observer for [`observe_key_path`]: runs its callback on
    /// every change of the observed key, whatever the change dictionary
    /// says (the callback re-reads the value).
    pub(crate) struct KeyValueTarget;

    unsafe impl ClassType for KeyValueTarget {
        type Super = NSObject;
        type Mutability = mutability::MainThreadOnly;
        const NAME: &'static str = "IdealystKeyValueTarget";
    }

    impl DeclaredClass for KeyValueTarget {
        type Ivars = KeyValueTargetIvars;
    }

    unsafe impl NSObjectProtocol for KeyValueTarget {}

    unsafe impl KeyValueTarget {
        #[method(observeValueForKeyPath:ofObject:change:context:)]
        fn observe_value(
            &self,
            _key_path: *mut NSObjectRuntime,
            _object: *mut NSObjectRuntime,
            _change: *mut NSObjectRuntime,
            _context: *mut std::ffi::c_void,
        ) {
            (self.ivars().callback)();
        }
    }
);

/// A key-value observation [`observe_key_path`] registered. Dropping it
/// removes the observer: KVO keeps an unretained pointer to it, so a freed
/// observer still registered would be messaged on the next change.
pub(crate) struct KeyValueObservation {
    target: Retained<KeyValueTarget>,
    object: Retained<objc2::runtime::AnyObject>,
    key_path: Retained<objc2_foundation::NSString>,
}

impl Drop for KeyValueObservation {
    fn drop(&mut self) {
        self.target.ivars().live.retire();
        let _: () = unsafe {
            msg_send![&*self.object, removeObserver: &*self.target, forKeyPath: &*self.key_path]
        };
    }
}

/// Call `callback` (on the next main-queue turn, like
/// [`observe_notification`]) whenever `object`'s `key_path` changes, for
/// as long as the returned observation lives. `None` for a null `object`.
pub(crate) fn observe_key_path(
    mtm: MainThreadMarker,
    object: *mut objc2::runtime::AnyObject,
    key_path: &str,
    callback: Rc<dyn Fn()>,
) -> Option<KeyValueObservation> {
    let object = unsafe { Retained::retain(object) }?;
    let live = Liveness::new();
    let token = live.token();
    let deferred: Rc<dyn Fn()> = Rc::new(move || {
        let cb = callback.clone();
        next_turn_while(&token, move || cb());
    });
    let this = mtm.alloc::<KeyValueTarget>();
    let this = this.set_ivars(KeyValueTargetIvars { callback: deferred, live });
    let target: Retained<KeyValueTarget> = unsafe { msg_send_id![super(this), init] };
    let key_path = objc2_foundation::NSString::from_str(key_path);
    let nil: *mut std::ffi::c_void = std::ptr::null_mut();
    // Options 0: no old / new values in the change dictionary; the
    // callback reads the current value itself.
    let _: () = unsafe {
        msg_send![&*object, addObserver: &*target, forKeyPath: &*key_path, options: 0usize, context: nil]
    };
    Some(KeyValueObservation { target, object, key_path })
}

/// Call `callback` (on the next main-queue turn) whenever the default
/// center posts `name` — from `object`, or from anyone when it is null.
/// Returns the observer for the caller to retain and, when done, pass to
/// [`remove_observer`].
///
/// Deferred because AppKit posts these synchronously — a frame change
/// inside `setFrame:`, mid layout pass — and so that the callback runs
/// after AppKit's own observers of the same notification have acted (an
/// `NSScrollView` restyles itself on the scroller-style preference change).
pub(crate) fn observe_notification(
    mtm: MainThreadMarker,
    name: &str,
    object: *mut objc2::runtime::AnyObject,
    callback: Rc<dyn Fn()>,
) -> Retained<NSObject> {
    let center: *mut objc2::runtime::AnyObject =
        unsafe { msg_send![objc2::class!(NSNotificationCenter), defaultCenter] };
    observe_notification_on(mtm, center, name, object, callback)
}

/// [`observe_notification`] on an explicit notification center — e.g.
/// `NSWorkspace.sharedWorkspace.notificationCenter`, where the workspace
/// posts its notifications (the accessibility display-options change the
/// reduce-motion reading follows) instead of the default center. Same
/// one-turn deferral.
pub(crate) fn observe_notification_on(
    mtm: MainThreadMarker,
    center: *mut objc2::runtime::AnyObject,
    name: &str,
    object: *mut objc2::runtime::AnyObject,
    callback: Rc<dyn Fn()>,
) -> Retained<NSObject> {
    let live = Liveness::new();
    let token = live.token();
    let deferred: Rc<dyn Fn()> = Rc::new(move || {
        let cb = callback.clone();
        next_turn_while(&token, move || cb());
    });
    let this = mtm.alloc::<NotificationTarget>();
    let this = this.set_ivars(NotificationTargetIvars { callback: deferred, live });
    let target: Retained<NotificationTarget> = unsafe { msg_send_id![super(this), init] };
    let name: Retained<objc2_foundation::NSString> = objc2_foundation::NSString::from_str(name);
    let _: () = unsafe {
        msg_send![
            center,
            addObserver: &*target,
            selector: objc2::sel!(fire:),
            name: &*name,
            object: object,
        ]
    };
    unsafe { Retained::cast::<NSObject>(target) }
}

/// Undo [`install_clip_frame_observer`] (or any observer registered with
/// the default center): no notification reaches `observer` afterwards.
///
/// A callback the observer already deferred to the next turn does not run
/// either (`deferred_policy`): the component it reports to may be gone.
pub(crate) fn remove_observer(observer: &NSObject) {
    let center: *mut objc2::runtime::AnyObject =
        unsafe { msg_send![objc2::class!(NSNotificationCenter), defaultCenter] };
    let _: () = unsafe { msg_send![center, removeObserver: observer] };
    retire(observer);
}

/// Clear an observer target's [`Liveness`], whichever of ours it is.
fn retire(observer: &NSObject) {
    let ptr = observer as *const NSObject;
    if observer.is_kind_of::<NotificationTarget>() {
        unsafe { &*(ptr as *const NotificationTarget) }.ivars().live.retire();
    } else if observer.is_kind_of::<ScrollObserverTarget>() {
        unsafe { &*(ptr as *const ScrollObserverTarget) }.ivars().live.retire();
    } else if observer.is_kind_of::<EndReachObserverTarget>() {
        unsafe { &*(ptr as *const EndReachObserverTarget) }.ivars().live.retire();
    }
}

// =========================================================================
// EndReachObserverTarget — `on_end_reached` for anything wrapping an
// `NSScrollView`: `scroll_view` and the virtualizer alike.
//
// Rides the SAME clip-view `NSViewBoundsDidChangeNotification` the
// `on_scroll` observer does, as its own observer rather than a branch
// inside `ScrollObserverTarget`. NSNotificationCenter takes any number
// of observers on one notification — the web adds a second `scroll`
// listener for the same reason — so unlike iOS, where `UIScrollView`
// has one `delegate` and the end check has to share it, nothing here
// has to be threaded through an existing object. It also means a list
// with `on_end_reached` and no `on_scroll` (the common case: paging
// without caring about the offset) installs exactly what it needs.
//
// The three numbers the app cannot reach for itself: the clip view's
// `bounds.origin` is the offset (the same reading `on_scroll` reports),
// its `bounds.size` is the viewport, and the `documentView`'s frame is
// the content extent. The arm / re-arm rule lives in `EndReach`, shared
// with every backend, so "arrived" means the same thing on all of them.
// =========================================================================

pub(crate) struct EndReachObserverTargetIvars {
    pub(crate) horizontal: bool,
    pub(crate) reach: RefCell<runtime_shared::primitives::scroll_view::EndReach>,
    pub(crate) on_end: Rc<dyn Fn()>,
    /// Cleared on removal: gates the turn an arrival deferred.
    pub(crate) live: Liveness,
}

declare_class!(
    pub(crate) struct EndReachObserverTarget;

    unsafe impl ClassType for EndReachObserverTarget {
        type Super = NSObject;
        type Mutability = mutability::MainThreadOnly;
        const NAME: &'static str = "IdealystEndReachObserverTarget";
    }

    impl DeclaredClass for EndReachObserverTarget {
        type Ivars = EndReachObserverTargetIvars;
    }

    unsafe impl NSObjectProtocol for EndReachObserverTarget {}

    unsafe impl EndReachObserverTarget {
        #[method(boundsDidChange:)]
        fn bounds_did_change(&self, notification: &NSObjectRuntime) {
            let clip: *mut objc2::runtime::AnyObject =
                unsafe { msg_send![notification, object] };
            if clip.is_null() {
                return;
            }
            let bounds: objc2_foundation::CGRect = unsafe { msg_send![clip, bounds] };
            let doc: *mut objc2::runtime::AnyObject = unsafe { msg_send![clip, documentView] };
            if doc.is_null() {
                return;
            }
            let content: objc2_foundation::CGRect = unsafe { msg_send![doc, frame] };
            let iv = self.ivars();
            let (offset, viewport, extent) = if iv.horizontal {
                (
                    bounds.origin.x as f32,
                    bounds.size.width as f32,
                    content.size.width as f32,
                )
            } else {
                (
                    bounds.origin.y as f32,
                    bounds.size.height as f32,
                    content.size.height as f32,
                )
            };
            // The borrow ends before the callback runs: the arrival
            // handler loads a page, which re-enters the runtime and can
            // reach this scroller again through the relayout that
            // follows.
            let fire = iv.reach.borrow_mut().update(offset, viewport, extent);
            if fire {
                // Deferred for the same reason `on_scroll` is (see
                // `install_scroll_observer`): the bounds notification is
                // synchronous, and firing inline re-enters the reactive
                // system while the scrolling caller may still hold an
                // arena borrow.
                let cb = iv.on_end.clone();
                next_turn_while(&iv.live.token(), move || cb());
            }
        }
    }
);

impl EndReachObserverTarget {
    pub(crate) fn new(
        mtm: MainThreadMarker,
        horizontal: bool,
        threshold: f32,
        on_end: Rc<dyn Fn()>,
    ) -> Retained<Self> {
        let this = mtm.alloc::<Self>();
        let this = this.set_ivars(EndReachObserverTargetIvars {
            horizontal,
            reach: RefCell::new(runtime_shared::primitives::scroll_view::EndReach::new(
                threshold,
            )),
            on_end,
            live: Liveness::new(),
        });
        unsafe { msg_send_id![super(this), init] }
    }
}

/// Observe the end of `scroll_view`'s travel and return the observer
/// target for the caller to retain. `scroll_view` must wrap a clip view
/// — every `NSScrollView` does, and both `create_scroll_view` and the
/// virtualizer hand one in. Returns `None` when there is no clip view
/// to observe.
pub(crate) fn install_end_observer(
    mtm: MainThreadMarker,
    scroll_view: &objc2_app_kit::NSView,
    horizontal: bool,
    threshold: f32,
    on_end: Rc<dyn Fn()>,
) -> Option<Retained<NSObject>> {
    let target = EndReachObserverTarget::new(mtm, horizontal, threshold, on_end);
    let clip_view: *mut objc2::runtime::AnyObject =
        unsafe { msg_send![scroll_view, contentView] };
    if clip_view.is_null() {
        return None;
    }
    // Idempotent — `install_scroll_observer` may already have flipped
    // it, and a list without `on_scroll` needs it flipped here.
    let _: () = unsafe { msg_send![clip_view, setPostsBoundsChangedNotifications: true] };
    let center: *mut objc2::runtime::AnyObject =
        unsafe { msg_send![objc2::class!(NSNotificationCenter), defaultCenter] };
    let name: Retained<objc2_foundation::NSString> =
        objc2_foundation::NSString::from_str("NSViewBoundsDidChangeNotification");
    let sel = objc2::sel!(boundsDidChange:);
    let _: () = unsafe {
        msg_send![
            center,
            addObserver: &*target,
            selector: sel,
            name: &*name,
            object: clip_view,
        ]
    };
    Some(unsafe { Retained::cast::<NSObject>(target) })
}

// =========================================================================
// PrivateLayerPassthroughView — the screen_recorder `PrivateLayer` overlay
// window's root content view. The macOS analogue of iOS's
// `PrivateLayerPassthroughView` + `PassthroughWindow` (one view does both
// jobs here because AppKit routes passthrough purely through `hitTest:`).
//
// The overlay lives in its own borderless `NSWindow` above the app window.
// Its content is a viewport-spanning, TRANSPARENT flex root (a Taffy root
// sized to the window) with the actual controls — a toolbar, a recording
// preview — nested deep inside and sparse. AppKit's default
// `NSView.hitTest:` returns the deepest subview whose `frame` contains the
// point; for a full-screen transparent content view that's the content view
// itself everywhere, so EVERY click would be delivered to this overlay window
// and the app's canvas beneath would never see it ("can't draw at all").
//
// So we override `hitTest:`: build a HitNode tree from the live subview
// subtree and ask the host-tested `region_blocks_click` whether the point
// lands on a view that actually wants it — an interactive control (a
// `FlippedView` with an installed `on_touch` handler) or a view that paints
// visible content (a non-clear layer background). If it does, defer to
// `super` so AppKit resolves the precise deep subview. If it doesn't, return
// `nil` so AppKit proceeds to the window beneath and the click reaches the
// app's drawable canvas. This is the exact "captures iff control-or-visible,
// recurse through transparent containers" behavior the iOS module implements,
// diverging only in the AppKit mechanism (`hitTest:`-returns-nil vs UIKit's
// `pointInside:` + window override).
// =========================================================================

use objc2_app_kit::NSView;
use objc2_foundation::{CGPoint, CGRect, CGSize, NSArray};

extern "C" {
    /// CoreGraphics: alpha component of a `CGColorRef` (0.0 = fully
    /// transparent). Linked from the system CoreGraphics framework.
    fn CGColorGetAlpha(color: *const std::ffi::c_void) -> objc2_foundation::CGFloat;
}

/// Build the [`HitNode`] tree for `view`'s subviews (recursively): each
/// subview's `frame` in the parent's coordinate space + whether it itself
/// captures clicks. Hidden subviews are skipped (they can't be hit).
fn private_layer_hit_nodes(
    view: &NSView,
) -> Vec<crate::private_layer_hittest::HitNode> {
    let subviews: Retained<NSArray<NSView>> = unsafe { msg_send_id![view, subviews] };
    let mut nodes = Vec::new();
    for sub in subviews.iter() {
        let hidden: bool = unsafe { msg_send![&*sub, isHidden] };
        if hidden {
            continue;
        }
        let frame: CGRect = unsafe { msg_send![&*sub, frame] };
        nodes.push(crate::private_layer_hittest::HitNode {
            x: frame.origin.x,
            y: frame.origin.y,
            w: frame.size.width,
            h: frame.size.height,
            captures: private_layer_view_captures(&sub),
            children: private_layer_hit_nodes(&sub),
        });
    }
    nodes
}

/// A single view captures clicks if it's an interactive control (a
/// `FlippedView` with an installed `on_touch` handler) or paints visible
/// content (a non-clear layer background, alpha > 0). Mirrors the iOS
/// `private_layer_view_captures`.
fn private_layer_view_captures(view: &NSView) -> bool {
    // Interactive control: a FlippedView with a handler installed. The Taffy
    // frames place controls with plain frames (no transform), so the recursion
    // in `region_blocks_click` lines up with these frames exactly.
    let flipped_cls = super::view::FlippedView::class();
    let is_flipped: bool = unsafe { msg_send![view, isKindOfClass: flipped_cls] };
    if is_flipped {
        // SAFETY: dynamic class just confirmed `FlippedView`; the cast reads
        // its ivar-backed `has_handler` accessor.
        let fv: &super::view::FlippedView =
            unsafe { &*(view as *const NSView as *const super::view::FlippedView) };
        if fv.has_handler() {
            return true;
        }
    }
    // Visible content: a layer-backed view with a non-clear backgroundColor
    // (alpha > 0). A plain transparent layout container has either no layer or
    // a nil/clear `backgroundColor` → falls through. `setWantsLayer:` is set by
    // `apply_style_to_view` whenever a background is applied, so a styled panel
    // has a layer here.
    let layer: *mut NSObject = unsafe { msg_send![view, layer] };
    if !layer.is_null() {
        // CRITICAL: `-[CALayer backgroundColor]` returns a typed `CGColorRef`
        // (objc2 encoding `^{CGColor=}`), NOT a plain `void*` (`^v`). Receiving
        // it as `*const c_void` trips objc2's msg_send encoding check and
        // SIGABRTs inside this `hitTest:` (a non-unwinding callback) — the
        // crash on the first click. Use the backend's encoding-correct
        // `CGColorRef` newtype, then read its inner pointer for the C alpha fn.
        let cg: super::CGColorRef = unsafe { msg_send![layer, backgroundColor] };
        if !cg.0.is_null() && unsafe { CGColorGetAlpha(cg.0) } > 0.0 {
            return true;
        }
    }
    false
}

/// Recursive hit-test decision for [`PrivateLayerPassthroughView`]. Returns
/// `true` if `point` (in the content view's local, top-left coordinate space)
/// lands on a subview that should CAPTURE the click. Builds the live HitNode
/// tree and delegates the recursion + coordinate conversion to the
/// host-tested [`region_blocks_click`](crate::private_layer_hittest::region_blocks_click).
pub(crate) fn private_layer_blocks_click(view: &NSView, point: CGPoint) -> bool {
    let nodes = private_layer_hit_nodes(view);
    crate::private_layer_hittest::region_blocks_click(&nodes, point.x, point.y)
}

declare_class!(
    pub(crate) struct PrivateLayerPassthroughView;

    unsafe impl ClassType for PrivateLayerPassthroughView {
        type Super = NSView;
        type Mutability = mutability::MainThreadOnly;
        const NAME: &'static str = "IdealystMacosPrivateLayerPassthroughView";
    }

    impl DeclaredClass for PrivateLayerPassthroughView {
        type Ivars = ();
    }

    unsafe impl PrivateLayerPassthroughView {
        // Flipped origin so the content view's local coordinate space is
        // top-left (Y-down), matching Taffy frames + the iOS-authored
        // `region_blocks_click` math. Without this the subview frames (Taffy,
        // top-left) and the hit-test point (AppKit, bottom-left) would be in
        // mismatched spaces and the toolbar would be hit at the wrong Y.
        #[method(isFlipped)]
        fn is_flipped(&self) -> bool {
            true
        }

        #[method_id(hitTest:)]
        fn hit_test(&self, point: CGPoint) -> Option<Retained<NSView>> {
            // `point` arrives in the SUPERVIEW's coordinate space (AppKit's
            // `hitTest:` contract). Convert it into THIS view's local space —
            // `convertPoint:fromView:` against our `superview` — before running
            // the subtree recursion, whose HitNode frames are all in our local
            // (Taffy, top-left, since `isFlipped`) coordinate space. When there
            // is no superview yet (mid-attach) the point is already local.
            let this: &NSView = unsafe { &*(self as *const Self as *const NSView) };
            let superview: *mut NSView = unsafe { msg_send![this, superview] };
            let local: CGPoint = if superview.is_null() {
                point
            } else {
                unsafe { msg_send![this, convertPoint: point, fromView: superview] }
            };
            if private_layer_blocks_click(this, local) {
                // A control IS under the click → let `super` resolve the
                // precise deep subview so the click reaches the actual button.
                unsafe { msg_send_id![super(self), hitTest: point] }
            } else {
                // No private-layer control under the click → decline so AppKit
                // delivers the event to the window beneath (the app's canvas).
                None
            }
        }
    }
);

impl PrivateLayerPassthroughView {
    pub(crate) fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = mtm.alloc::<Self>();
        let this = this.set_ivars(());
        unsafe { msg_send_id![super(this), init] }
    }
}

// =========================================================================
// PresencePlaceholderView — the mount point a `Presence` subtree is inserted
// into (`runtime_vocabulary::handlers::presence`). Its layout node is a
// `runtime_layout` contents node (`create_presence_placeholder_impl`), so it
// has no box of its own: its children are laid out as the real parent's, and
// the view itself is framed to that parent's box. That fixes the placeholder's
// OWN geometry — but presence children routinely carry collapsed, style-less
// wrappers of their own (an `on_tap` wrapper lays out e.g. 1024×0 with the
// real button as its `position: Absolute` grandchild).
//
// AppKit's default `NSView.hitTest:` first checks the point against `self`'s
// frame and returns `nil` if it misses — it never consults subviews. Every
// collapsed view in the chain therefore rejects clicks, even though AppKit
// PAINTS the absolutely-positioned leaf (NSView doesn't clip subviews to
// bounds): the presence content renders fine yet swallows every click.
//
// We override `hitTest:` with a GEOMETRIC deep descent
// ([`presence_deep_hit`]): find the deepest subview whose frame actually
// contains the point, DESCENDING THROUGH zero-size wrappers (a plain
// `subview.hitTest:` can't — it bounds-rejects at the first collapsed view).
// AppKit then delivers `mouseDown` to that leaf, which bubbles up the responder
// chain to whichever ancestor carries the `on_touch` handler — exactly how
// nested buttons already dispatch. A miss returns `nil` so the click falls
// through to the canvas beneath. iOS/Android reach the same end via the runtime
// splice; this is the macOS analogue, scoped to the placeholder subtree so no
// other view's clipping or hit-testing changes.
// =========================================================================

/// Deepest subview of `view` whose frame contains `point` (given in `view`'s
/// flipped, top-left local coordinates), searched front-to-back (topmost
/// painted first: sibling `z_index`, then last subview). Descends through zero-area wrappers even though the point lies
/// outside their collapsed frame, so an absolutely-positioned leaf nested under
/// a 1024×0 `on_tap` wrapper is still reachable. Returns `None` if nothing under
/// the point — the placeholder then declines the click (passthrough). Assumes
/// plain Taffy frames (no transform / `bounds` offset), matching
/// `private_layer_hit_nodes`.
fn presence_deep_hit(view: &NSView, point: CGPoint) -> Option<Retained<NSView>> {
    // Topmost-PAINTED first: sibling `z_index` (`layer.zPosition`) orders
    // the walk, ties in tree order — see `backend_apple_core::z_order` —
    // with reactive anchors folded in (`hit_candidates`). An anchor's
    // frame is this view's box at the origin, so its children's frames
    // are already in this view's space.
    let candidates = crate::imp::view::hit_candidates(view);
    let subs: Vec<&NSView> = candidates.iter().map(|v| &**v).collect();
    let zs = crate::imp::view::subview_zs(&subs);
    for i in backend_apple_core::z_order::hit_test_order(&zs) {
        let sub = &subs[i];
        let hidden: bool = unsafe { msg_send![&**sub, isHidden] };
        if hidden {
            continue;
        }
        let f: CGRect = unsafe { msg_send![&**sub, frame] };
        // Point in the subview's local space (flipped, no transform → a plain
        // origin subtraction).
        let local = CGPoint {
            x: point.x - f.origin.x,
            y: point.y - f.origin.y,
        };
        let inside = point.x >= f.origin.x
            && point.x < f.origin.x + f.size.width
            && point.y >= f.origin.y
            && point.y < f.origin.y + f.size.height;
        if inside {
            // Prefer a deeper hit; otherwise this subview itself is the target.
            return presence_deep_hit(sub, local).or_else(|| {
                unsafe { Retained::retain(&**sub as *const NSView as *mut NSView) }
            });
        }
        // Collapsed wrapper (zero area): the point can't be "inside" it, but its
        // absolutely-positioned descendants may still contain the point — so
        // descend past its bounds.
        if f.size.width == 0.0 || f.size.height == 0.0 {
            if let Some(hit) = presence_deep_hit(sub, local) {
                return Some(hit);
            }
        }
    }
    None
}

declare_class!(
    pub(crate) struct PresencePlaceholderView;

    unsafe impl ClassType for PresencePlaceholderView {
        type Super = NSView;
        type Mutability = mutability::MainThreadOnly;
        const NAME: &'static str = "IdealystMacosPresencePlaceholderView";
    }

    impl DeclaredClass for PresencePlaceholderView {
        type Ivars = ();
    }

    unsafe impl PresencePlaceholderView {
        // Top-left origin so the local coordinate space matches Taffy frames —
        // same reason `FlippedView` / the private-layer view are flipped.
        #[method(isFlipped)]
        fn is_flipped(&self) -> bool {
            true
        }

        #[method_id(hitTest:)]
        fn hit_test(&self, point: CGPoint) -> Option<Retained<NSView>> {
            // `point` is in the SUPERVIEW's space (AppKit's `hitTest:`
            // contract). Convert to our local space before delegating to
            // subviews, whose own `hitTest:` expects a point in THIS view's
            // coordinates. No superview yet (mid-attach) → already local.
            let this: &NSView = unsafe { &*(self as *const Self as *const NSView) };
            let superview: *mut NSView = unsafe { msg_send![this, superview] };
            let local: CGPoint = if superview.is_null() {
                point
            } else {
                unsafe { msg_send![this, convertPoint: point, fromView: superview] }
            };

            // Geometric deep descent: find the deepest subview whose frame
            // actually contains the point, DESCENDING THROUGH zero-size wrappers
            // (`on_tap` wraps its target in a style-less view that lays out
            // 1024×0; the real button is its absolute grandchild). A `nil`
            // result declines so the click falls through to the canvas. See
            // `presence_deep_hit`.
            presence_deep_hit(this, local)
        }
    }
);

impl PresencePlaceholderView {
    pub(crate) fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = mtm.alloc::<Self>();
        let this = this.set_ivars(());
        unsafe { msg_send_id![super(this), init] }
    }
}

// =========================================================================
// LayoutObserverView — re-runs the Taffy layout pass on window resize.
//
// `LifecycleOps::finish` lays the tree out ONCE, against the host content view's
// bounds at mount. Reactive Effects schedule their own passes via
// `apply_style` → `schedule_layout_pass`, but a raw window resize (drag the
// frame, full-screen toggle, titlebar/toolbar show-hide) produces NO reactive
// change — the framework never re-enters `finish`, so the root view and every
// child keep their stale mount-time frames and the layout no longer fills the
// window.
//
// This is the AppKit analogue of the iOS backend's `LayoutObserverView`
// (`backend_ios_mobile::imp::callbacks`). The mechanism differs — UIKit calls
// `layoutSubviews` on every bounds change; AppKit has no such hook, so we
// override `setFrameSize:`, which AppKit invokes when it autoresizes this view
// in response to the host content view changing size. The observable behavior
// converges: a real size change mirrors the reactive `viewport_size()` signal
// and kicks a coalesced `schedule_layout_pass`, exactly like iOS.
//
// The observer is an invisible (hidden → excluded from drawing + hit-testing),
// zero-cost subview of the host root pinned to fill it via the
// flexible-width|flexible-height autoresizing mask. It carries no app content;
// its only job is to receive `setFrameSize:`.
//
// We dedupe by remembering the last size we re-laid out at, so the redundant
// `setFrameSize:` AppKit emits for an unchanged size (and the initial
// `setFrame:` in `set_host_root`, which is pre-seeded to match) produce no
// extra passes.
// =========================================================================

pub(crate) struct LayoutObserverIvars {
    last_size: std::cell::Cell<(f32, f32)>,
}

declare_class!(
    pub(crate) struct LayoutObserverView;

    unsafe impl ClassType for LayoutObserverView {
        type Super = NSView;
        type Mutability = mutability::MainThreadOnly;
        const NAME: &'static str = "IdealystMacosLayoutObserverView";
    }

    impl DeclaredClass for LayoutObserverView {
        type Ivars = LayoutObserverIvars;
    }

    unsafe impl LayoutObserverView {
        /// AppKit calls this when the view enters a window and whenever
        /// that window's backing scale changes (dragged to a screen of
        /// another density). Report the window's scale so `srcset` images
        /// re-pick (newcore.rs, `forward_display_scale`).
        #[method(viewDidChangeBackingProperties)]
        fn view_did_change_backing_properties(&self) {
            let _: () = unsafe { msg_send![super(self), viewDidChangeBackingProperties] };
            let window: *mut objc2::runtime::AnyObject = unsafe { msg_send![self, window] };
            if !window.is_null() {
                let scale: f64 = unsafe { msg_send![window, backingScaleFactor] };
                crate::newcore::forward_display_scale(scale as f32);
            }
        }

        #[method(setFrameSize:)]
        fn set_frame_size(&self, size: CGSize) {
            let _: () = unsafe { msg_send![super(self), setFrameSize: size] };
            let next = (size.width as f32, size.height as f32);
            let last = self.ivars().last_size.get();
            // The react/skip/dedupe decision is the host-tested pure function
            // `resize_observer_reaction` (see `layout_policy`).
            let reaction = crate::layout_policy::resize_observer_reaction(last, next);
            if reaction.mirror_viewport {
                self.ivars().last_size.set(next);
                // Push to the reactive viewport signal so `viewport_size()`
                // subscribers (responsive containers, breakpoint hooks, theme-
                // cohort restyle) re-fire. Safe to call synchronously here: a
                // window-resize `setFrameSize:` runs on the main runloop OUTSIDE
                // any framework borrow window, unlike `finish` (which defers
                // this mirror precisely because it runs mid-borrow).
                runtime_shared::set_viewport_size(runtime_shared::ViewportSize {
                    width: next.0,
                    height: next.1,
                });
                // Forward the SAME size into the mounted world's
                // viewport ctx so breakpoint-dependent author
                // reactivity re-fires on resize (no-op TLS read before
                // boot). See newcore.rs, "Viewport source".
                crate::newcore::forward_viewport(runtime_shared::ViewportSize {
                    width: next.0,
                    height: next.1,
                });
            }
            if reaction.schedule_pass {
                // Run the pass SYNCHRONOUSLY, in this same `setFrameSize:` turn,
                // rather than only deferring it. The host view has ALREADY resized;
                // a deferred-only pass re-centers the stage a frame later, so the
                // canvas "sticks to the top, then jumps down" on resize. `schedule`
                // queues it (and arms the deferred fallback); `flush` runs it now
                // against the just-updated viewport + restyled frame, so the resize
                // and the re-centering land together. No-op if nothing's queued.
                crate::imp::schedule_layout_pass();
                crate::imp::flush_pending_layout_pass();
            }
        }
    }
);

impl LayoutObserverView {
    /// Construct the observer with `last_size` pre-seeded to the host's
    /// current bounds, so the initial `setFrame:` in `set_host_root` (which
    /// matches that size) is a no-op and doesn't fire a redundant viewport
    /// mirror / layout pass while the backend is still borrowed.
    pub(crate) fn new(mtm: MainThreadMarker, seed: CGSize) -> Retained<Self> {
        let this = mtm.alloc::<Self>();
        let this = this.set_ivars(LayoutObserverIvars {
            last_size: std::cell::Cell::new((seed.width as f32, seed.height as f32)),
        });
        unsafe { msg_send_id![super(this), init] }
    }
}

#[cfg(test)]
mod end_reach_tests {
    //! `on_end_reached` on macOS, against a REAL `NSScrollView`.
    //!
    //! Host tests here can build AppKit objects (see the virtualizer's
    //! tests), and an `NSClipView` posts `NSViewBoundsDidChangeNotification`
    //! synchronously on `setBoundsOrigin:`, so the whole path — the
    //! notification, the three geometry reads, the `EndReach` decision —
    //! runs inside the test.
    //!
    //! The callback is delivered through `schedule_microtask`. With no
    //! scheduler installed that runs inline; but the global scheduler is
    //! first-wins and another test in this binary (the `newcore` suite)
    //! installs the real one, after which microtasks go to libdispatch's
    //! main queue and no test ever sees them. So each test opens the
    //! scheduler's mount-buffering window — microtasks then queue on
    //! THIS thread — and drains after every scroll. Both helpers are
    //! no-ops with no scheduler, so the tests pass in either order.
    //! Only the arm/re-arm rule itself is not re-tested here; that is
    //! `EndReach`'s own suite in runtime-shared.
    use super::*;
    use objc2_foundation::{CGPoint, CGRect, CGSize};
    use std::cell::Cell;

    /// Keep this test's microtasks on this thread for its duration.
    struct OnThread;
    impl OnThread {
        fn begin() -> Self {
            backend_apple_core::scheduler::begin_mount_buffering();
            OnThread
        }
    }
    impl Drop for OnThread {
        fn drop(&mut self) {
            backend_apple_core::scheduler::end_mount_buffering();
        }
    }

    /// A 100pt-tall viewport over 400pt of flipped content — the same
    /// assembly `create_scroll_view` performs, minus the chrome.
    fn scroll_view_over(content_height: f64) -> Retained<objc2_app_kit::NSView> {
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let scroll: Retained<objc2_app_kit::NSView> = unsafe {
            let allocated: *mut objc2::runtime::AnyObject =
                msg_send![objc2::class!(NSScrollView), alloc];
            let frame = CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(200.0, 100.0));
            let inited: *mut objc2::runtime::AnyObject =
                msg_send![allocated, initWithFrame: frame];
            Retained::from_raw(inited.cast::<objc2_app_kit::NSView>()).expect("NSScrollView")
        };
        let doc = crate::imp::view::FlippedView::new(mtm);
        let _: () = unsafe {
            msg_send![&doc, setFrame: CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(200.0, content_height))]
        };
        let _: () = unsafe { msg_send![&scroll, setDocumentView: &*doc] };
        scroll
    }

    fn scroll_to(scroll: &objc2_app_kit::NSView, y: f64) {
        let clip: *mut objc2::runtime::AnyObject = unsafe { msg_send![scroll, contentView] };
        assert!(!clip.is_null());
        let _: () = unsafe { msg_send![clip, setBoundsOrigin: CGPoint::new(0.0, y)] };
        runtime_shared::scheduling::drain_buffered_microtasks();
    }

    /// The path a paging list takes: nothing at the top, one arrival at
    /// the bottom, silence while resting there, and a fresh arrival
    /// after leaving and returning.
    #[test]
    fn fires_once_on_arrival_and_re_arms_on_leaving() {
        let _on_thread = OnThread::begin();
        let scroll = scroll_view_over(400.0);
        let fired = Rc::new(Cell::new(0u32));
        let counter = fired.clone();
        let target = install_end_observer(
            unsafe { MainThreadMarker::new_unchecked() },
            &scroll,
            false,
            0.0,
            Rc::new(move || counter.set(counter.get() + 1)),
        )
        .expect("an NSScrollView always has a clip view");

        scroll_to(&scroll, 0.0);
        assert_eq!(fired.get(), 0, "top of the list");
        scroll_to(&scroll, 150.0);
        assert_eq!(fired.get(), 0, "halfway");
        scroll_to(&scroll, 300.0);
        assert_eq!(fired.get(), 1, "400 - 100 = 300 is the end: arrived");
        scroll_to(&scroll, 300.0);
        scroll_to(&scroll, 302.0);
        assert_eq!(fired.get(), 1, "resting there, rubber-banding past it: still one");
        scroll_to(&scroll, 100.0);
        scroll_to(&scroll, 300.0);
        assert_eq!(fired.get(), 2, "left and came back");
        drop(target);
    }

    /// The threshold is measured from the end, in the same points the
    /// content is laid out in.
    #[test]
    fn threshold_fires_early() {
        let _on_thread = OnThread::begin();
        let scroll = scroll_view_over(400.0);
        let fired = Rc::new(Cell::new(0u32));
        let counter = fired.clone();
        let _target = install_end_observer(
            unsafe { MainThreadMarker::new_unchecked() },
            &scroll,
            false,
            80.0,
            Rc::new(move || counter.set(counter.get() + 1)),
        )
        .unwrap();
        scroll_to(&scroll, 200.0);
        assert_eq!(fired.get(), 0, "100 to go");
        scroll_to(&scroll, 230.0);
        assert_eq!(fired.get(), 1, "70 to go, inside the 80pt threshold");
    }

    /// Content that fits the viewport has no end to arrive at — the
    /// "asks for its next page the moment it mounts" bug, checked
    /// against real geometry rather than only `EndReach`'s numbers.
    #[test]
    fn content_that_fits_never_fires() {
        let _on_thread = OnThread::begin();
        let scroll = scroll_view_over(60.0);
        let fired = Rc::new(Cell::new(0u32));
        let counter = fired.clone();
        let _target = install_end_observer(
            unsafe { MainThreadMarker::new_unchecked() },
            &scroll,
            false,
            0.0,
            Rc::new(move || counter.set(counter.get() + 1)),
        )
        .unwrap();
        scroll_to(&scroll, 0.0);
        scroll_to(&scroll, 10.0);
        assert_eq!(fired.get(), 0);
    }

    /// Horizontal reads the other axis. A wide document scrolled to its
    /// right edge arrives; the same offsets on a vertical observer do
    /// not.
    #[test]
    fn horizontal_reads_the_x_axis() {
        let _on_thread = OnThread::begin();
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let scroll: Retained<objc2_app_kit::NSView> = unsafe {
            let allocated: *mut objc2::runtime::AnyObject =
                msg_send![objc2::class!(NSScrollView), alloc];
            let frame = CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(100.0, 50.0));
            let inited: *mut objc2::runtime::AnyObject =
                msg_send![allocated, initWithFrame: frame];
            Retained::from_raw(inited.cast::<objc2_app_kit::NSView>()).unwrap()
        };
        let doc = crate::imp::view::FlippedView::new(mtm);
        let _: () = unsafe {
            msg_send![&doc, setFrame: CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(500.0, 50.0))]
        };
        let _: () = unsafe { msg_send![&scroll, setDocumentView: &*doc] };
        let fired = Rc::new(Cell::new(0u32));
        let counter = fired.clone();
        let _target =
            install_end_observer(mtm, &scroll, true, 0.0, Rc::new(move || counter.set(counter.get() + 1)))
                .unwrap();
        let clip: *mut objc2::runtime::AnyObject = unsafe { msg_send![&scroll, contentView] };
        let _: () = unsafe { msg_send![clip, setBoundsOrigin: CGPoint::new(400.0, 0.0)] };
        runtime_shared::scheduling::drain_buffered_microtasks();
        assert_eq!(fired.get(), 1, "500 - 100 = 400 is the right edge");
    }
}
