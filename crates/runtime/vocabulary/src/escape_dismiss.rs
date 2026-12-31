//! Escape closes the topmost overlay: the open portals that have an
//! `on_dismiss`, in mount order, for the key paths that have no
//! Escape-to-dismiss of their own.
//!
//! Every backend's user-facing behavior is the same — an Escape that
//! nothing consumed calls the `on_dismiss` of the topmost shown portal, and
//! only that one. Web (one window `keydown` listener over the backend's
//! own portal stack, `primitives::portal::EscapeStack`), macOS
//! (`field_keys`), Windows, Android (`RustModalOverlay`) and Linux (a key
//! controller on the portal container) get there through their toolkit's
//! own key routing. Three paths have no such routing and ask this registry
//! instead:
//!
//! - the robot's `key` verb in its `dispatch` mechanism (iOS, Linux), after
//!   the focused field's `on_key_down` and the app's `on_key` listeners
//!   left the Escape unconsumed;
//! - iOS's hardware-keyboard path: UIKit has no Escape-to-dismiss for the
//!   window-level views a portal mounts as, so the backend's key responders
//!   call [`dismiss_topmost`] for an unconsumed Escape;
//! - the wgpu host (`render-wgpu`'s `Host::key`), which draws its own
//!   overlays and so has no toolkit routing at all: an Escape the app's
//!   keyboard sink did not claim calls [`dismiss_topmost`].
//!
//! The portal handler ([`crate::handlers::portal`]) registers each portal
//! with an `on_dismiss` at mount and unregisters it at teardown; a portal
//! hidden because its screen is not the active route is skipped, and so is
//! one whose subtree is leaving (held mounted for an exit animation). The
//! backend's own stacks still call a leaving or hidden portal's `on_dismiss`
//! when it is their topmost; the handler hands that Escape to
//! [`dismiss_topmost`], which reaches the live portal beneath. "Topmost"
//! is the most recently mounted, the same rule macOS's `field_keys` and
//! the web's portal stack use: an overlay opened from inside another one
//! mounts after it and sits above it.
//!
//! # Surfaces a navigator presents
//!
//! A screen presented over another
//! ([`Presentation`](crate::prims::Presentation)) is in the stack too, in
//! the same order, so a menu inside a detail closes before the detail does.
//! A surface needs no portal (a region beside the list has none), so no
//! toolkit routes an Escape to it: while one is open, one app key listener
//! ([`listen`]) closes the surface when it is the topmost live entry, and
//! leaves the key alone when a portal is.
//!
//! The listener and a backend's own portal routing both see one press, in
//! either order, and one press must close one thing. So whichever acts
//! first [claims](claim) the press and the other stands down. A field that
//! used the Escape (`on_key_down` returned `PreventDefault`) claims it as
//! well. The claim ends with the key's release or in a timer task,
//! whichever is first: a microtask can run between the browser's two
//! listeners. Without an open surface there is nothing to claim.
//!
//! # A portal that hears the key under another one
//!
//! A backend that routes keys by focus hands them to the portal holding it.
//! A menu opened inside a modal takes none, so the modal underneath hears the
//! Escape or the system Back. The portal handler therefore offers each one
//! first to the portals mounted after its own ([`act_above`]). Surfaces are
//! left out of that offer: one can register after the portal that draws it,
//! and would take the key from that portal's own `on_dismiss`.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use runtime_shared::key_input::KeyListener;
use runtime_shared::primitives::key::{AppKeyEvent, KeyOutcome, KeyPhase};

struct Entry {
    id: u64,
    hidden: Rc<dyn Fn() -> bool>,
    /// Set once the portal's subtree starts leaving ([`Registration::leave`]).
    leaving: bool,
    dismiss: Rc<dyn Fn()>,
    /// What the system Back calls, when that isn't `dismiss`.
    back: Option<Rc<dyn Fn()>>,
    /// A navigator's surface: [`listen`] closes it.
    surface: bool,
}

impl Entry {
    /// Does an Escape stop here? Not while the portal's screen is hidden,
    /// and not once it is on its way out.
    fn live(&self) -> bool {
        !self.leaving && !(self.hidden)()
    }
}

#[derive(Default)]
struct Stack {
    next_id: u64,
    entries: Vec<Entry>,
}

thread_local! {
    static STACK: RefCell<Stack> = RefCell::new(Stack::default());
    /// The app key listener every open surface shares ([`listen`]).
    static LISTENER: RefCell<Weak<EscapeListener>> = const { RefCell::new(Weak::new()) };
    /// The Escape being dispatched has been used (module docs, "Surfaces").
    static CLAIMED: Cell<bool> = const { Cell::new(false) };
}

/// A portal's place in the stack; dropping it removes the portal.
#[must_use = "dropping the registration removes the portal from the Escape stack"]
pub struct Registration {
    id: u64,
}

impl Registration {
    /// Its place in the order, for [`act_above`].
    pub(crate) fn id(&self) -> u64 {
        self.id
    }

    /// The portal is leaving: its subtree was switched out and is held
    /// mounted only for an exit animation. From now on Escape passes over
    /// it to the portal beneath, as if it were already gone. A second
    /// Escape pressed while a submenu fades must close the menu under it,
    /// not land on the fading flyout and do nothing.
    pub fn leave(&self) {
        let id = self.id;
        let _ = STACK.try_with(|s| {
            if let Some(e) = s.borrow_mut().entries.iter_mut().find(|e| e.id == id) {
                e.leaving = true;
            }
        });
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        let id = self.id;
        // `try_with`: a registration dropped during thread-local teardown
        // has nothing left to remove from.
        let _ = STACK.try_with(|s| s.borrow_mut().entries.retain(|e| e.id != id));
    }
}

/// Put a portal on top of the stack. `hidden` is the portal's own
/// "not shown" flag (its screen is not the active route); while it is
/// set, Escape passes over the portal to the one beneath.
pub fn register(dismiss: Rc<dyn Fn()>, hidden: Rc<Cell<bool>>) -> Registration {
    register_with_back(dismiss, None, hidden)
}

/// [`register`] for a portal whose system Back is not its dismissal.
pub(crate) fn register_with_back(
    dismiss: Rc<dyn Fn()>,
    back: Option<Rc<dyn Fn()>>,
    hidden: Rc<Cell<bool>>,
) -> Registration {
    push(Rc::new(move || hidden.get()), dismiss, back, false)
}

/// Put a navigator's surface on top of the stack. `hidden` answers when an
/// Escape arrives: a surface that isn't open is passed over.
pub(crate) fn register_surface(
    dismiss: Rc<dyn Fn()>,
    back: Rc<dyn Fn()>,
    hidden: impl Fn() -> bool + 'static,
) -> Registration {
    push(Rc::new(hidden), dismiss, Some(back), true)
}

fn push(
    hidden: Rc<dyn Fn() -> bool>,
    dismiss: Rc<dyn Fn()>,
    back: Option<Rc<dyn Fn()>>,
    surface: bool,
) -> Registration {
    STACK.with(|s| {
        let mut s = s.borrow_mut();
        s.next_id += 1;
        let id = s.next_id;
        s.entries.push(Entry { id, hidden, leaving: false, dismiss, back, surface });
        Registration { id }
    })
}

/// Keeps the app key listener for open surfaces installed. Every surface
/// holds the same one; the last to go removes it.
pub(crate) struct EscapeListener {
    _keys: KeyListener,
}

/// Hear Escape for the open surfaces, while the returned value lives.
pub(crate) fn listen() -> Rc<EscapeListener> {
    LISTENER.with(|l| {
        if let Some(live) = l.borrow().upgrade() {
            return live;
        }
        let new = Rc::new(EscapeListener { _keys: runtime_shared::key_input::add_listener(on_app_key) });
        *l.borrow_mut() = Rc::downgrade(&new);
        new
    })
}

fn on_app_key(e: &AppKeyEvent) -> KeyOutcome {
    if e.key != ESCAPE {
        return KeyOutcome::Default;
    }
    if e.phase == KeyPhase::Up {
        CLAIMED.with(|c| c.set(false));
        return KeyOutcome::Default;
    }
    // A held key repeats, and must not close one surface after another.
    if e.repeat {
        return KeyOutcome::Default;
    }
    let surface = STACK.with(|s| {
        let s = s.borrow();
        let top = s.entries.iter().rev().find(|e| e.live())?;
        top.surface.then(|| top.dismiss.clone())
    });
    match surface {
        // A surface whose screen locks Back uses the key too, so nothing
        // beneath it closes.
        Some(dismiss) if claim() => {
            dismiss();
            KeyOutcome::PreventDefault
        }
        _ => KeyOutcome::Default,
    }
}

const ESCAPE: &str = "Escape";

/// Claim the Escape being dispatched. `false`: something already used it.
pub(crate) fn claim() -> bool {
    if LISTENER.with(|l| l.borrow().strong_count()) == 0 {
        return true;
    }
    if CLAIMED.with(|c| c.replace(true)) {
        return false;
    }
    runtime_shared::scheduling::after_ms_detached(0, || CLAIMED.with(|c| c.set(false)));
    true
}

/// Note what a field's or a focused view's own key handler did, so an
/// Escape it used closes no surface.
pub(crate) fn note_field_key(key: &str, outcome: KeyOutcome) {
    if key == ESCAPE && outcome == KeyOutcome::PreventDefault {
        claim();
    }
}

/// Whether a shown portal with an `on_dismiss` is open — what an Escape
/// would close.
pub fn has_dismissable() -> bool {
    STACK.with(|s| s.borrow().entries.iter().any(Entry::live))
}

/// Call the topmost shown portal's `on_dismiss`, as an unconsumed Escape
/// does. Returns whether there was one — the Escape was used, and the key
/// path swallows it. The handler runs with no borrow of the stack held: it
/// closes the portal, whose teardown unregisters it.
pub fn dismiss_topmost() -> bool {
    act_on_topmost(|e| e.dismiss.clone())
}

/// [`dismiss_topmost`] for the system Back: the topmost portal's `on_back`,
/// or its `on_dismiss` when it has none.
pub(crate) fn back_topmost() -> bool {
    act_on_topmost(|e| e.back.as_ref().unwrap_or(&e.dismiss).clone())
}

/// Run the Escape (or, with `system_back`, the Back) of the topmost live
/// portal mounted after registration `id`. `false`: nothing is over it.
pub(crate) fn act_above(id: u64, system_back: bool) -> bool {
    let above = STACK.with(|s| {
        let s = s.borrow();
        let e = s.entries.iter().rev().take_while(|e| e.id != id).find(|e| !e.surface && e.live())?;
        Some(if system_back { e.back.as_ref().unwrap_or(&e.dismiss).clone() } else { e.dismiss.clone() })
    });
    above.map(|act| act()).is_some()
}

fn act_on_topmost(action: impl Fn(&Entry) -> Rc<dyn Fn()>) -> bool {
    let top = STACK.with(|s| s.borrow().entries.iter().rev().find(|e| e.live()).map(action));
    match top {
        Some(act) => {
            act();
            true
        }
        None => false,
    }
}
