//! [`Slot<T>`]: UI passed into a component.
//!
//! A component declares a slot as a parameter and places it in its `ui!`;
//! the caller fills it with a `slot` block inside the component's children.
//!
//! ```ignore
//! use idealyst::slot::Slot;
//!
//! #[component]
//! fn ContactList(
//!     contacts: Vec<Contact>,
//!     header: Slot,                                         // no data
//!     #[prop(required, args(contact))] row: Slot<Contact>,  // receives one contact
//!     children: Children,
//! ) -> Element {
//!     ui! {
//!         view {
//!             if header.is_set() { header }
//!             for contact in contacts, key = contact.id { row.build(contact) }
//!             children
//!         }
//!     }
//! }
//!
//! ui! {
//!     ContactList(contacts = contacts) {
//!         slot header { Heading(text = "Team") }
//!         slot row(contact) { text { contact.name } }
//!         text { "Everything else is children." }
//!     }
//! }
//! ```
//!
//! - **A builder, not an element.** The component may build a slot on demand
//!   and more than once. Placing a `Slot<()>` as a node builds it there;
//!   [`Slot::build`] builds one with its data. Several values travel as one
//!   tuple (`Slot<(usize, Contact)>`), bound one by one by
//!   `slot cell(index, contact)`.
//! - **Unset by default.** An unset slot draws nothing, and [`Slot::is_set`]
//!   says whether the caller filled it, for structure that exists only then.
//! - **A `Copy` handle**, like [`Event`](crate::event::Event): the builder
//!   lives in the arena slot of the scope that filled it (the caller's
//!   build). What a fill creates when it is built belongs to the scope that
//!   builds it, so it is freed with the branch or row it was built in.
//!   Building after the caller is gone panics with
//!   `idealyst[stale-signal-handle]`, like any stale handle.
//!
//! The `slot name { … }` syntax also fills the other slot types a component
//! already has: `Element`, `Option<Element>`, `Rc<dyn Fn() -> Element>`,
//! `Option` of one, and a type with `From<closure>` (idea-ui-layout's `Slot`
//! and `OptionalSlot`, idea-ui's `ModalContent`). A fill is a `move` closure
//! for every one of them, `Element` props included, so it takes what it
//! names; clone a value the rest of the call still needs.
//!
//! This module is `idealyst::slot`. The plain name `Slot` is still the
//! deprecated region marker trait ([`Region`](crate::regions::Region)), so
//! the type is imported by path until the next major.

use std::fmt;
use std::marker::PhantomData;
use std::rc::Rc;

use runtime_scene::Element;
use runtime_world::{stored, Stored};

use crate::glue::{fragment, ChildList, IntoElement};

/// A component's children, the default slot: what a call site writes in its
/// block that isn't a `slot` fill.
pub type Children = Vec<Element>;

/// UI a component is handed, built with a value of `T`: see the
/// [module docs](self).
pub struct Slot<T = ()> {
    builder: Option<Stored<Rc<dyn Fn(T) -> Element>>>,
}

impl<T> Clone for Slot<T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T> Copy for Slot<T> {}

/// A slot nobody fills.
impl<T> Default for Slot<T> {
    fn default() -> Self {
        Slot { builder: None }
    }
}

impl<T> fmt::Debug for Slot<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(if self.builder.is_some() { "Slot(set)" } else { "Slot(unset)" })
    }
}

impl<T: 'static> Slot<T> {
    /// A slot filled with `builder`, owned by the scope current now: call it
    /// while a component builds (`ui!` does).
    #[cfg_attr(debug_assertions, track_caller)]
    pub fn new(builder: impl Fn(T) -> Element + 'static) -> Self {
        Slot::from(Rc::new(builder) as Rc<dyn Fn(T) -> Element>)
    }

    /// Build the slot's content for `data`. An unset slot draws nothing.
    pub fn build(&self, data: T) -> Element {
        // The builder is cloned out first: it makes state, which
        // `Stored::read` forbids while it holds the arena.
        match &self.builder {
            Some(builder) => builder.get()(data),
            None => fragment(Vec::new()),
        }
    }

    /// Whether the caller filled the slot.
    pub fn is_set(&self) -> bool {
        self.builder.is_some()
    }
}

impl<T: 'static> From<Rc<dyn Fn(T) -> Element>> for Slot<T> {
    #[cfg_attr(debug_assertions, track_caller)]
    fn from(builder: Rc<dyn Fn(T) -> Element>) -> Self {
        Slot { builder: Some(stored(builder)) }
    }
}

/// `None` is an unset slot.
impl<T: 'static> From<Option<Rc<dyn Fn(T) -> Element>>> for Slot<T> {
    #[cfg_attr(debug_assertions, track_caller)]
    fn from(builder: Option<Rc<dyn Fn(T) -> Element>>) -> Self {
        builder.map(Slot::from).unwrap_or_default()
    }
}

/// A builder taking nothing, the shape an `Rc<dyn Fn() -> Element>` prop has.
impl From<Rc<dyn Fn() -> Element>> for Slot<()> {
    #[cfg_attr(debug_assertions, track_caller)]
    fn from(builder: Rc<dyn Fn() -> Element>) -> Self {
        Slot::new(move |()| builder())
    }
}

/// A slot with no data, placed as a node: built there, or nothing when unset.
impl ChildList for Slot<()> {
    fn append_to(self, out: &mut Vec<Element>) {
        if self.is_set() {
            out.push(self.build(()));
        }
    }
}

/// The same, where one node is wanted.
impl IntoElement for Slot<()> {
    fn into_element(self) -> Element {
        self.build(())
    }
}

// ---------------------------------------------------------------------------
// A `slot` block's closure into a component's field, by the field's type.
//
// `ui!` assigns it after the props literal, as
// `p.f = (&&&__fill_slot_of(&p.f)).__fill(closure)`: naming the field pins its
// type before the closure is checked, which gives a closure binding the
// slot's data its parameter type. `__fill` is for a block binding nothing
// (`Fn() -> Element`), picked in three autoref steps (a type this module
// knows, then an `Option` of a `From<closure>` type, then a `From<closure>`
// type); `__fill_data` is for one binding the slot's data.
// ---------------------------------------------------------------------------

/// The field a `slot` block fills, for method dispatch.
#[doc(hidden)]
pub struct __FillSlot<F>(PhantomData<fn() -> F>);

#[doc(hidden)]
#[inline(always)]
pub fn __fill_slot_of<F>(_field: &F) -> __FillSlot<F> {
    __FillSlot(PhantomData)
}

#[doc(hidden)]
pub trait __FillExact<B> {
    type Field;
    fn __fill(self, build: B) -> Self::Field;
}

#[doc(hidden)]
pub trait __FillOption<B> {
    type Field;
    fn __fill(self, build: B) -> Self::Field;
}

#[doc(hidden)]
pub trait __FillFrom<B> {
    type Field;
    fn __fill(self, build: B) -> Self::Field;
}

impl<B: From<F>, F> __FillFrom<F> for &__FillSlot<B> {
    type Field = B;
    fn __fill(self, build: F) -> B {
        build.into()
    }
}

impl<B: From<F>, F> __FillOption<F> for &&__FillSlot<Option<B>> {
    type Field = Option<B>;
    fn __fill(self, build: F) -> Option<B> {
        Some(build.into())
    }
}

/// `__fill` impls for the field types named here. Each is written once for the
/// field and once for the `Option` of it, which is how an optional prop (and a
/// `#[prop(required)]` one) is stored.
macro_rules! fill_exact {
    ([$($gen:tt)*] $field:ty, ($($bound:tt)*), $build:ident => $make:expr) => {
        impl<B, $($gen)*> __FillExact<B> for &&&__FillSlot<$field>
        where
            B: $($bound)*,
        {
            type Field = $field;
            fn __fill(self, $build: B) -> Self::Field {
                $make
            }
        }
        impl<B, $($gen)*> __FillExact<B> for &&&__FillSlot<Option<$field>>
        where
            B: $($bound)*,
        {
            type Field = Option<$field>;
            fn __fill(self, $build: B) -> Self::Field {
                Some($make)
            }
        }
    };
}
fill_exact!([T: 'static] Slot<T>, (Fn() -> Element + 'static), build => Slot::new(move |_| build()));
// Built once, here, into the element the prop holds.
fill_exact!([] Element, (FnOnce() -> Element), build => build());
fill_exact!([] Rc<dyn Fn() -> Element>, (Fn() -> Element + 'static), build => Rc::new(build));

#[doc(hidden)]
pub trait __FillData<B> {
    type Field;
    fn __fill_data(self, build: B) -> Self::Field;
}

/// As `fill_exact!`, for a block binding the slot's data.
macro_rules! fill_data {
    ($field:ty, $build:ident => $make:expr) => {
        impl<B: Fn(T) -> Element + 'static, T: 'static> __FillData<B> for &&&__FillSlot<$field> {
            type Field = $field;
            fn __fill_data(self, $build: B) -> Self::Field {
                $make
            }
        }
        impl<B: Fn(T) -> Element + 'static, T: 'static> __FillData<B> for &&&__FillSlot<Option<$field>> {
            type Field = Option<$field>;
            fn __fill_data(self, $build: B) -> Self::Field {
                Some($make)
            }
        }
    };
}
fill_data!(Slot<T>, build => Slot::new(build));
fill_data!(Rc<dyn Fn(T) -> Element>, build => Rc::new(build));
