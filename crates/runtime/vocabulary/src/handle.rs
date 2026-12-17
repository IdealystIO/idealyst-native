//! Event handlers: the [`Handler`] type props take, and [`handle`], the way
//! to make one.
//!
//! # What `handle` does
//!
//! A component's body runs once, while it builds; its event handlers run
//! later, whenever the user acts, called by the platform with no component
//! building. Reading and setting signals works anywhere, but *creating*
//! reactive state (`signal()`, `memo()`, …) needs an owner to free it, and
//! the build is what provides one. A plain closure made in the build and
//! run later has none, so a `signal()` in it panics with
//! `idealyst[created-outside-build]`.
//!
//! `handle` remembers the owner. Called in the build, it captures the
//! component's world and its ownership scope; when the handler runs, it
//! enters that world, and whatever it creates becomes the component's, freed
//! when the component unmounts. A handler that creates nothing pays only
//! for entering the world.
//!
//! ```ignore
//! #[component]
//! fn NewColumn() -> Element {
//!     let options = signal(Vec::<OptionDraft>::new());
//!     let add: Handler = handle(move || {
//!         // Each option keeps its own signal: typing in one updates only
//!         // the row that reads it.
//!         let label = signal(String::new());
//!         options.update(|l| { let mut l = l.clone(); l.push(OptionDraft { label }); l });
//!     });
//!     ui! { Button(label = "Add option", on_click = add) }
//! }
//! ```
//!
//! What a handler creates lives as long as the component that called
//! `handle`, not as long as the item it was made for: removing an option
//! does not free its signal until the component goes. A handler made in a
//! row component makes the row its owner.
//!
//! Outside a build (no world entered), `handle` captures nothing and the
//! handler is the closure as written.
//!
//! # What changes for a handler, and what to keep out of one
//!
//! A handler made this way runs with its component's world entered, so:
//!
//! - **`inject` does not panic, but cannot be trusted.** A handler runs
//!   outside the tree, where `inject` returns whichever live component
//!   provided that type most recently. Inject in the body and move the value
//!   into the handler.
//! - **An `effect()` or `watch` it creates keeps running** until the
//!   component unmounts, one more per event. Create those in the body.
//! - **A handler kept past its component** (stored in an app-wide store)
//!   still runs, but has no owner for what it creates, which is freed at
//!   once: a signal it puts somewhere long-lived panics with
//!   `idealyst[stale-signal-handle]` when it is read later.
//! - **`runtime_world::is_entered()` is true** inside it, so code that forks
//!   on it takes its "entered" path, against the component's own world.
//!
//! Reading and setting signals behave exactly as in a plain handler, so a
//! handler that does only that converts from `Rc::new` unchanged. The
//! `create-in-handler` lint flags the first two cases.

use std::cell::RefCell;
use std::rc::{Rc, Weak};

use runtime_shared::ByIdentity;
use runtime_world::{collect_owned, signal, Owned, WorldRef};

/// An event handler, as props take it: `Handler` for one with no
/// arguments, `Handler<dyn Fn(String)>` for one taking a `String`, and so
/// on for any signature (`Handler<dyn Fn(&KeyEvent) -> KeyOutcome>`).
/// An optional handler prop is `Option<Handler…>`.
///
/// The same type as `Rc<dyn Fn(…)>`, so `Rc::new(closure)` still makes one;
/// [`handle`] is the way to make one, because it lets the handler create
/// state.
pub type Handler<F = dyn Fn()> = Rc<F>;

/// Make an event handler. Call it while the component builds; the handler
/// may then create reactive state (`signal()`, `memo()`, …) when it runs,
/// and the component owns what it creates. See the [module docs](self).
///
/// Returns the [`Handler`] for the closure's signature: `Handler` for
/// `move || …`, `Handler<dyn Fn(A)>` for `move |a: A| …`, up to three
/// arguments. An argument the body only calls methods on needs its type
/// written (`move |v: String| n.set(v.len())`): the prop's type does not
/// reach the closure through `handle`. A closure written inline for a
/// component's handler prop in `ui!` (`on_change = move |id| …`) is made
/// with `handle` by the macro and does get the prop's types
/// (`crate::__ClosureSlot`). Handlers taking a reference
/// (`&KeyEvent`) are made with `Rc::new`.
pub fn handle<Args, F: IntoHandler<Args>>(f: F) -> F::Handler {
    f.into_handler(HandlerOwner::capture())
}

/// Where a handler's creations go: the world it was made in, and a list
/// the component that made it owns.
#[derive(Clone)]
#[doc(hidden)]
pub struct HandlerOwner {
    #[cfg(feature = "robot")]
    component: Option<runtime_world::robot_owner::Owner>,
    world: WorldRef,
    /// Weak: the component holds the list, so a handler kept past its
    /// component never keeps what it made alive.
    owned: Weak<RefCell<Vec<Owned>>>,
}

impl HandlerOwner {
    /// Capture the ambient world, and give the current ownership scope a
    /// list to hold what the handler will create. `None` outside every
    /// world.
    fn capture() -> Option<HandlerOwner> {
        let world = WorldRef::ambient()?;
        let collection = runtime_world::collector_id();
        // Every handler one build makes shares the build's list: the
        // second `handle` in a component costs a lookup, not a list and a
        // slot. The id is never reused, so a match is this same build.
        if let Some(id) = collection {
            let shared = LAST_LIST.with(|last| {
                let last = last.borrow();
                let (w, c, list) = last.as_ref()?;
                (*w == world && *c == id && list.strong_count() > 0).then(|| list.clone())
            });
            if let Some(owned) = shared {
                return Some(HandlerOwner { #[cfg(feature = "robot")] component: runtime_world::robot_owner::current(), world, owned });
            }
        }
        let list: Rc<RefCell<Vec<Owned>>> = Rc::default();
        let owned = Rc::downgrade(&list);
        // The scope owns the list through a signal holding it: one arena
        // slot, no effect, and a scope frees its signals after its
        // effects' cleanups, so those cleanups can still read what the
        // handlers made. (At the world root, the world owns it.)
        let _ = signal(ByIdentity::from_ptr(list));
        if let Some(id) = collection {
            LAST_LIST.with(|last| *last.borrow_mut() = Some((world, id, owned.clone())));
        }
        Some(HandlerOwner { #[cfg(feature = "robot")] component: runtime_world::robot_owner::current(), world, owned })
    }

    fn run<R>(&self, f: impl FnOnce() -> R) -> R {
        #[cfg(feature = "robot")]
        let _restore = runtime_world::robot_owner::enter(self.component.clone());
        self.world.enter(|| {
            let (result, created) = collect_owned(f);
            // A handler run after its component is gone has no one to
            // own what it made, so that goes now.
            if !created.is_empty() {
                if let Some(list) = self.owned.upgrade() {
                    list.borrow_mut().push(created);
                }
            }
            result
        })
    }
}

thread_local! {
    /// The list the last `handle` made, with the world and collection it
    /// was made in, so the next `handle` in the same build reuses it.
    static LAST_LIST: RefCell<Option<(WorldRef, u64, Weak<RefCell<Vec<Owned>>>)>> =
        const { RefCell::new(None) };
}

/// A closure [`handle`] can wrap: any `Fn` of zero to three arguments.
pub trait IntoHandler<Args> {
    type Handler;
    #[doc(hidden)]
    fn into_handler(self, owner: Option<HandlerOwner>) -> Self::Handler;
}

macro_rules! into_handler {
    ($($arg:ident),*) => {
        impl<F, R, $($arg: 'static),*> IntoHandler<($($arg,)*)> for F
        where
            F: Fn($($arg),*) -> R + 'static,
            R: 'static,
        {
            type Handler = Handler<dyn Fn($($arg),*) -> R>;

            #[allow(non_snake_case)]
            fn into_handler(self, owner: Option<HandlerOwner>) -> Self::Handler {
                match owner {
                    Some(owner) => Rc::new(move |$($arg: $arg),*| owner.run(|| self($($arg),*))),
                    None => Rc::new(self),
                }
            }
        }
    };
}

into_handler!();
into_handler!(A);
into_handler!(A, B);
into_handler!(A, B, C);
