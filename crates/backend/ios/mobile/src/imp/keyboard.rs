//! App-level keyboard source for the iOS backend.
//!
//! Unlike the per-`UITextField` key bridge (`TextKeyDelegate`, focus-scoped),
//! this installs an invisible `UIResponder`-in-the-chain view
//! (`IdealystKeyResponder`) that becomes first responder and overrides all
//! four `presses*` methods, so it sees every HARDWARE key press AND release
//! while it holds first responder, delivering each as an [`AppKeyEvent`] into
//! the framework's [`KeyboardSink`]. Drives `IosBackend::set_keyboard_sink_impl`.
//!
//! - **Down + up**: `pressesBegan:` → `Down`; `pressesEnded:` and
//!   `pressesCancelled:` → `Up` (a cancelled press is released as far as the
//!   app is concerned). Modifier keys are presses in their own right on iOS
//!   (`UIKeyboardHIDUsageKeyboardLeftShift`, …), so they arrive here too.
//! - **`code`** comes from the `UIKey`'s HID usage, never its character
//!   (`key_input_policy::physical_code`). iOS doesn't flag auto-repeat; the
//!   dispatcher marks a down for an already-held key as a repeat.
//! - **`PreventDefault`** on a press's `began` swallows that press: neither its
//!   begin nor its end reaches `super`. Unclaimed presses are forwarded up the
//!   responder chain. `key_input_policy::PressLedger` keeps each press's end
//!   routed like its begin, which UIKit requires of a responder that doesn't
//!   forward every press.
//! - **Focus loss** — the app resigning active
//!   (`UIApplicationWillResignActiveNotification`) or this view resigning
//!   first responder (e.g. a text field took focus) — calls
//!   [`KeyboardSink::focus_lost`]: the releases for keys held then never come
//!   here, so the dispatcher synthesizes them.
//!
//! Hardware-keyboard only (the on-screen keyboard delivers text via the input
//! system, not `presses*`). A focused text field is the first responder and
//! gets its own keys; this view is not in that field's responder chain, so it
//! sees nothing until it is first responder again (reclaiming focus when the
//! field resigns is NOT automatic).
//!
//! ## Escape closes the topmost overlay
//!
//! UIKit has no Escape-to-dismiss for the window-level views a portal mounts
//! as, so the backend gives it the behavior every other platform has: an
//! Escape nothing consumed calls the topmost shown portal's `on_dismiss`
//! (`runtime_vocabulary::escape_dismiss`). Two responders carry it — whichever
//! holds first responder:
//!
//! - **This view**: an Escape the app's listeners left at `Default` closes the
//!   overlay and is swallowed (the listeners see it first, as on web).
//! - **A focused `text_input` / `text_area`** (`text_inset`): its
//!   `keyCommands` return an Escape `UIKeyCommand` while a dismissable portal
//!   is open. A key command, not a `presses*` override, because UIKit's text
//!   input owns a field's presses; a field never sees Escape as a text change,
//!   so its `on_key_down` has nothing to consume first.
//!
//! - **The overlay responder** (`IdealystEscapeResponder`, below) when no
//!   view holds first responder at all — nothing focused and no app key
//!   listener. UIKit gathers key commands only from the first responder up
//!   its chain, so with no first responder an Escape reached no view of
//!   ours and an open overlay stayed open. While a dismissable portal is
//!   open, the backend makes a responder of its own first responder
//!   whenever none holds it ([`claim_key_focus_soon`]): when the portal
//!   opens, and when a field that held focus resigns. It is a plain view,
//!   not a text input, so taking first responder shows no keyboard; and it
//!   only ever takes first responder from nothing, never from a field. With
//!   an app key listener installed, the app's key responder is the one
//!   reclaimed (it closes the overlay on Escape itself, and the app keeps
//!   hearing keys).

use std::cell::RefCell;
use std::rc::Rc;

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{declare_class, msg_send, msg_send_id, mutability, ClassType, DeclaredClass};
use objc2_foundation::{MainThreadMarker, NSObject, NSString};
use objc2_ui_kit::UIView;
use runtime_shared::primitives::key::{KeyOutcome, KeyPhase, KeyboardSink};

use super::IosBackend;
use crate::key_input_policy::{translate, PressLedger};

/// The live sink, shared with deferred focus-loss microtasks. Callers CLONE
/// the sink out and drop the borrow before calling it: a listener may
/// add/remove listeners, which re-enters `set_keyboard_sink` on the backend.
type SinkSlot = Rc<RefCell<Option<KeyboardSink>>>;

fn current_sink(slot: &SinkSlot) -> Option<KeyboardSink> {
    slot.borrow().clone()
}

/// Call `focus_lost` on the NEXT main-queue turn. Both triggers can fire
/// synchronously inside UIKit work the framework itself started (a flush
/// focusing a text field makes this view resign first responder), and the
/// synthesized releases run author listeners — so they run after the current
/// call stack unwinds. The slot is read at fire time: a teardown in between
/// clears it, and nothing is delivered to a removed sink.
fn defer_focus_lost(slot: &SinkSlot) {
    let slot = slot.clone();
    runtime_shared::schedule_microtask(move || {
        if let Some(sink) = current_sink(&slot) {
            sink.focus_lost();
        }
    });
}

/// Translate a `UIPress` (raw object) for `phase`. `None` when the press
/// carries no `key` (e.g. a game-controller / remote button).
pub(crate) unsafe fn app_key_event_from_press(
    press: *mut NSObject,
    phase: KeyPhase,
) -> Option<runtime_shared::primitives::key::AppKeyEvent> {
    let key: *mut NSObject = msg_send![press, key];
    if key.is_null() {
        return None;
    }
    let usage: isize = msg_send![key, keyCode];
    let flags: isize = msg_send![key, modifierFlags];
    let s: *mut NSString = msg_send![key, charactersIgnoringModifiers];
    let chars = if s.is_null() { None } else { Some((*s).to_string()) };
    Some(translate(phase, usage, flags, chars.as_deref()))
}

/// The presses in an `NSSet<UIPress>`.
pub(crate) unsafe fn presses_of(set: *mut NSObject) -> Vec<*mut NSObject> {
    let arr: *mut NSObject = msg_send![set, allObjects];
    if arr.is_null() {
        return Vec::new();
    }
    let count: usize = msg_send![arr, count];
    (0..count).map(|i| msg_send![arr, objectAtIndex: i]).collect()
}

/// The set to hand `super` for the presses to forward: the original set when
/// all of them are forwarded, a fresh set of just those when some are, `None`
/// when none are (don't call `super` at all).
pub(crate) unsafe fn forward_set(original: *mut NSObject, all: &[*mut NSObject], keep: &[*mut NSObject]) -> Option<Retained<NSObject>> {
    if keep.is_empty() {
        return None;
    }
    if keep.len() == all.len() {
        return Retained::retain(original);
    }
    let set: Retained<NSObject> = msg_send_id![objc2::class!(NSMutableSet), set];
    for press in keep {
        let _: () = msg_send![&*set, addObject: *press];
    }
    Some(set)
}

pub(crate) struct KeyResponderIvars {
    sink: SinkSlot,
    ledger: RefCell<PressLedger>,
}

declare_class!(
    pub(crate) struct IdealystKeyResponder;

    unsafe impl ClassType for IdealystKeyResponder {
        type Super = UIView;
        type Mutability = mutability::MainThreadOnly;
        const NAME: &'static str = crate::key_input_policy::KEY_RESPONDER_CLASS;
    }

    impl DeclaredClass for IdealystKeyResponder {
        type Ivars = KeyResponderIvars;
    }

    unsafe impl IdealystKeyResponder {
        #[method(canBecomeFirstResponder)]
        fn can_become_first_responder(&self) -> bool {
            true
        }

        #[method(resignFirstResponder)]
        fn resign_first_responder(&self) -> bool {
            let resigned: bool = unsafe { msg_send![super(self), resignFirstResponder] };
            if resigned {
                crate::imp::ffi_guard::guard_ffi("IdealystKeyResponder::resignFirstResponder", || {
                    self.ivars().ledger.borrow_mut().clear();
                    defer_focus_lost(&self.ivars().sink);
                });
            }
            resigned
        }

        #[method(appWillResignActive:)]
        fn app_will_resign_active(&self, _note: *mut NSObject) {
            crate::imp::ffi_guard::guard_ffi("IdealystKeyResponder::appWillResignActive", || {
                defer_focus_lost(&self.ivars().sink);
            });
        }

        #[method(pressesBegan:withEvent:)]
        fn presses_began(&self, presses: *mut NSObject, event: *mut NSObject) {
            // Guard the author listeners: pressesBegan: is an extern "C" IMP,
            // so a panic here would unwind into UIKit's press routing (UB) —
            // abort loudly instead.
            let forward = crate::imp::ffi_guard::guard_ffi("IdealystKeyResponder::pressesBegan", || unsafe {
                let all = presses_of(presses);
                let mut keep = Vec::with_capacity(all.len());
                for &press in &all {
                    let swallow = match app_key_event_from_press(press, KeyPhase::Down) {
                        Some(ev) => {
                            let prevented = match current_sink(&self.ivars().sink) {
                                Some(sink) => matches!(sink.key(&ev), KeyOutcome::PreventDefault),
                                None => false,
                            };
                            // Unconsumed Escape → the topmost overlay
                            // (module docs, "Escape closes the topmost
                            // overlay").
                            prevented || (ev.key == "Escape" && escape_dismiss())
                        }
                        None => false,
                    };
                    if self.ivars().ledger.borrow_mut().began(press as usize, swallow) {
                        keep.push(press);
                    }
                }
                forward_set(presses, &all, &keep)
            });
            if let Some(set) = forward {
                // Unclaimed → bubble up the responder chain.
                let _: () = unsafe { msg_send![super(self), pressesBegan: &*set, withEvent: event] };
            }
        }

        #[method(pressesEnded:withEvent:)]
        fn presses_ended(&self, presses: *mut NSObject, event: *mut NSObject) {
            let forward = crate::imp::ffi_guard::guard_ffi("IdealystKeyResponder::pressesEnded", || unsafe {
                self.release(presses)
            });
            if let Some(set) = forward {
                let _: () = unsafe { msg_send![super(self), pressesEnded: &*set, withEvent: event] };
            }
        }

        #[method(pressesCancelled:withEvent:)]
        fn presses_cancelled(&self, presses: *mut NSObject, event: *mut NSObject) {
            let forward = crate::imp::ffi_guard::guard_ffi("IdealystKeyResponder::pressesCancelled", || unsafe {
                self.release(presses)
            });
            if let Some(set) = forward {
                let _: () = unsafe { msg_send![super(self), pressesCancelled: &*set, withEvent: event] };
            }
        }
    }
);

impl IdealystKeyResponder {
    fn new(mtm: MainThreadMarker, sink: SinkSlot) -> Retained<Self> {
        let this = mtm.alloc::<Self>();
        let this = this.set_ivars(KeyResponderIvars { sink, ledger: RefCell::new(PressLedger::default()) });
        unsafe { msg_send_id![super(this), init] }
    }

    /// Shared body of `pressesEnded:` / `pressesCancelled:`: deliver an `Up`
    /// for each keyed press, and return the presses to forward — exactly those
    /// whose `began` was forwarded. A release's own outcome can't change the
    /// routing: UIKit needs each press's end to go where its begin went.
    unsafe fn release(&self, presses: *mut NSObject) -> Option<Retained<NSObject>> {
        let all = presses_of(presses);
        let mut keep = Vec::with_capacity(all.len());
        for &press in &all {
            if let Some(ev) = app_key_event_from_press(press, KeyPhase::Up) {
                if let Some(sink) = current_sink(&self.ivars().sink) {
                    let _ = sink.key(&ev);
                }
            }
            if self.ivars().ledger.borrow_mut().ended(press as usize) {
                keep.push(press);
            }
        }
        forward_set(presses, &all, &keep)
    }
}

declare_class!(
    /// The overlay responder (module docs, "Escape closes the topmost
    /// overlay"): an invisible view that can hold first responder and
    /// offers the Escape key command while a dismissable portal is open.
    pub(crate) struct IdealystEscapeResponder;

    unsafe impl ClassType for IdealystEscapeResponder {
        type Super = UIView;
        type Mutability = mutability::MainThreadOnly;
        const NAME: &'static str = crate::key_input_policy::ESCAPE_RESPONDER_CLASS;
    }

    impl DeclaredClass for IdealystEscapeResponder {
        type Ivars = ();
    }

    unsafe impl IdealystEscapeResponder {
        #[method(canBecomeFirstResponder)]
        fn can_become_first_responder(&self) -> bool {
            true
        }

        #[method_id(keyCommands)]
        fn key_commands(&self) -> Option<Retained<NSObject>> {
            escape_key_commands(None)
        }

        #[method(idealystEscapeDismiss:)]
        fn escape_dismiss(&self, _command: *mut NSObject) {
            crate::imp::ffi_guard::guard_ffi("IdealystEscapeResponder::escapeDismiss", || {
                escape_dismiss();
            });
        }
    }
);

/// The responders [`claim_key_focus`] may make first responder: the
/// overlay responder, added to the host root at first use, and the app's
/// key responder while an app key listener is installed (preferred).
#[derive(Default)]
struct KeyFocusSlots {
    host_view: Option<Retained<UIView>>,
    escape: Option<Retained<IdealystEscapeResponder>>,
    app: Option<Retained<IdealystKeyResponder>>,
}

thread_local! {
    static KEY_FOCUS: RefCell<KeyFocusSlots> = RefCell::new(KeyFocusSlots::default());
}

/// Record the host root the overlay responder lives in. Called from
/// `IosBackend::set_host_root`.
pub(crate) fn set_key_focus_host(view: &Retained<UIView>) {
    KEY_FOCUS.with(|k| {
        let mut k = k.borrow_mut();
        if let Some(old) = k.escape.take() {
            let _: () = unsafe { msg_send![&*old, removeFromSuperview] };
        }
        k.host_view = Some(view.clone());
    });
}

/// Whether `view` or any view under it is first responder.
fn holds_first_responder(view: &UIView) -> bool {
    unsafe {
        if msg_send![view, isFirstResponder] {
            return true;
        }
        let subviews: Retained<NSObject> = msg_send_id![view, subviews];
        let count: usize = msg_send![&*subviews, count];
        (0..count).any(|i| {
            let child: *mut UIView = msg_send![&*subviews, objectAtIndex: i];
            child.as_ref().is_some_and(holds_first_responder)
        })
    }
}

/// Make a responder of ours first responder when a dismissable portal is
/// open and nothing in the host's window holds first responder (module
/// docs). Returns whether one took it. Never takes first responder from a
/// view that holds it — a field the user is typing in keeps its focus.
pub(crate) fn claim_key_focus() -> bool {
    if !runtime_vocabulary::escape_dismiss::has_dismissable() {
        return false;
    }
    let Some(host) = KEY_FOCUS.with(|k| k.borrow().host_view.clone()) else {
        return false;
    };
    let window: Option<Retained<UIView>> = unsafe { msg_send_id![&*host, window] };
    let Some(window) = window else {
        return false;
    };
    let controller: *mut NSObject = unsafe { msg_send![&*window, rootViewController] };
    let controller_holds = !controller.is_null() && unsafe { msg_send![controller, isFirstResponder] };
    if controller_holds || holds_first_responder(&window) {
        return false;
    }
    let mtm = MainThreadMarker::new().expect("UIKit responders are main-thread only");
    let app: Option<Retained<IdealystKeyResponder>> = KEY_FOCUS.with(|k| k.borrow().app.clone());
    if let Some(app) = app {
        return unsafe { msg_send![&*app, becomeFirstResponder] };
    }
    let escape = KEY_FOCUS.with(|k| {
        k.borrow_mut()
            .escape
            .get_or_insert_with(|| {
                let responder: Retained<IdealystEscapeResponder> =
                    unsafe { msg_send_id![super(mtm.alloc::<IdealystEscapeResponder>().set_ivars(())), init] };
                // Zero frame, in the host root: invisible, in the window.
                let _: () = unsafe { msg_send![&*host, addSubview: &*responder] };
                responder
            })
            .clone()
    });
    unsafe { msg_send![&*escape, becomeFirstResponder] }
}

/// [`claim_key_focus`] on the next main-queue turn: after the portal being
/// mounted is in its window (and a field inside it that focuses on mount
/// has), or after focus that is moving between fields has landed.
pub(crate) fn claim_key_focus_soon() {
    crate::imp::portal::schedule_main(|| {
        crate::imp::ffi_guard::guard_ffi("keyboard::claim_key_focus", || {
            claim_key_focus();
        });
    });
}

/// The app-level sink, for a responder that holds first responder in the
/// app key responder's place and delivers keys to it itself (a focusable
/// view, `imp::focus_view`). `None` with no app key listener installed.
pub(crate) fn app_sink() -> Option<KeyboardSink> {
    let app = KEY_FOCUS.with(|k| k.borrow().app.clone())?;
    current_sink(&app.ivars().sink)
}

/// The installed app-level key source: the responder view and the slot its
/// sink lives in (swappable without re-taking first responder).
pub(crate) struct AppKeyboard {
    sink: SinkSlot,
    responder: Retained<IdealystKeyResponder>,
}

impl AppKeyboard {
    fn teardown(self) {
        // Clear the slot FIRST: resigning below would otherwise queue a
        // focus_lost into the sink being removed.
        self.sink.borrow_mut().take();
        unsafe {
            let center: *mut AnyObject = msg_send![objc2::class!(NSNotificationCenter), defaultCenter];
            let _: () = msg_send![center, removeObserver: &*self.responder];
            let _: bool = msg_send![&*self.responder, resignFirstResponder];
            let _: () = msg_send![&*self.responder, removeFromSuperview];
        }
        KEY_FOCUS.with(|k| k.borrow_mut().app = None);
    }
}

/// Install (or, with `None`, remove) the app-level key responder. A `Some`
/// while installed swaps the sink in place — it does NOT re-take first
/// responder, which would steal focus from a text field the user is in.
pub(crate) fn set_keyboard_sink(backend: &mut IosBackend, sink: Option<KeyboardSink>) {
    let Some(sink) = sink else {
        if let Some(kb) = backend.app_keyboard.take() {
            kb.teardown();
        }
        return;
    };
    if let Some(kb) = backend.app_keyboard.as_ref() {
        *kb.sink.borrow_mut() = Some(sink);
        return;
    }
    let Some(host) = backend.host_root.clone() else {
        return;
    };
    let slot: SinkSlot = Rc::new(RefCell::new(Some(sink)));
    let responder = IdealystKeyResponder::new(backend.mtm, slot.clone());
    unsafe {
        // Add to the host view (zero frame — invisible) so it's in the window's
        // responder chain, then make it first responder to receive key presses.
        let _: () = msg_send![&*host, addSubview: &*responder];
        let _: bool = msg_send![&*responder, becomeFirstResponder];
        // App deactivation (app switcher, Control Center, an incoming call):
        // held keys' releases go nowhere. NSNotificationCenter doesn't retain
        // the observer; `AppKeyboard` does, and teardown removes it.
        let center: *mut AnyObject = msg_send![objc2::class!(NSNotificationCenter), defaultCenter];
        let name = NSString::from_str("UIApplicationWillResignActiveNotification");
        let nil: *mut AnyObject = std::ptr::null_mut();
        let _: () = msg_send![
            center,
            addObserver: &*responder,
            selector: objc2::sel!(appWillResignActive:),
            name: &*name,
            object: nil,
        ];
    }
    KEY_FOCUS.with(|k| k.borrow_mut().app = Some(responder.clone()));
    backend.app_keyboard = Some(AppKeyboard { sink: slot, responder });
}

/// An Escape nothing consumed: call the topmost shown portal's `on_dismiss`
/// and commit what it wrote. Returns whether there was one (the key was used).
pub(crate) fn escape_dismiss() -> bool {
    let dismissed = runtime_vocabulary::escape_dismiss::dismiss_topmost();
    if dismissed {
        crate::newcore::schedule_flush();
    }
    dismissed
}

/// A text field's `keyCommands`: `inherited` (UIKit's own, usually nil), plus
/// an Escape command firing `idealystEscapeDismiss:` while a dismissable
/// portal is open. Without one open the field's commands are left as UIKit
/// has them, so Escape is not taken from anything else.
pub(crate) fn escape_key_commands(inherited: Option<Retained<NSObject>>) -> Option<Retained<NSObject>> {
    if !runtime_vocabulary::escape_dismiss::has_dismissable() {
        return inherited;
    }
    #[link(name = "UIKit", kind = "framework")]
    extern "C" {
        static UIKeyInputEscape: &'static NSString;
    }
    unsafe {
        let command: Retained<NSObject> = msg_send_id![
            objc2::class!(UIKeyCommand),
            keyCommandWithInput: UIKeyInputEscape,
            modifierFlags: 0isize,
            action: objc2::sel!(idealystEscapeDismiss:),
        ];
        let commands: Retained<NSObject> = match inherited {
            Some(list) => msg_send_id![&*list, arrayByAddingObject: &*command],
            None => msg_send_id![objc2::class!(NSArray), arrayWithObject: &*command],
        };
        Some(commands)
    }
}
