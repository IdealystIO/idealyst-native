//! [`Event<T>`]: how a component sends data up.
//!
//! A component's props carry data down. An `Event<T>` is a typed output: the
//! component declares it as a parameter, calls [`Event::emit`], and the
//! caller binds it as `on_<name>`.
//!
//! ```ignore
//! #[component]
//! fn Checkbox(checked: bool, change: Event<bool>) -> Element {
//!     ui! { pressable(on_click = move || change.emit(!checked.get())) { … } }
//! }
//!
//! ui! { Checkbox(checked = done, on_change = move |v| done.set(v)) }
//! ```
//!
//! - **One payload type.** `Event<()>` carries nothing (`e.emit(())`), and
//!   several values travel as one tuple (`Event<(f32, f32)>`).
//! - **Unset by default.** An event nobody binds does nothing when emitted,
//!   so an event prop is never an `Option`. [`Event::is_set`] says whether
//!   anyone listens, for a control that exists only then.
//! - **Nothing comes back.** The outcome of what the caller did (pending,
//!   failed, done) returns as props it sets.
//! - **The direct caller only.** To pass an event further up, a component
//!   declares its own and emits that.
//! - **A `Copy` handle**, like `Reactive<T>`: the handler lives in the arena
//!   slot of the scope that bound it (the caller's build), so any number of
//!   closures can hold the event. Emitting after that scope is gone panics
//!   with `idealyst[stale-signal-handle]`, like any stale handle.
//!
//! What fills an event, in any component: a closure literal in `ui!` (with
//! the payload whole, field by field for a tuple, or ignored), an
//! `Rc<dyn Fn(T)>` or an `Option` of one, another `Event<T>`, and
//! `handler!(…)`. An event in turn fills an `Rc<dyn Fn(T)>` prop, an
//! `Option` of one (unset gives `None`) and a primitive's handler.

use std::fmt;
use std::rc::Rc;

use runtime_world::{stored, Stored};

/// A component's typed output: see the [module docs](self).
pub struct Event<T> {
    slot: Option<Stored<Rc<dyn Fn(T)>>>,
}

impl<T> Clone for Event<T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T> Copy for Event<T> {}

/// An event nobody binds.
impl<T> Default for Event<T> {
    fn default() -> Self {
        Event { slot: None }
    }
}

impl<T> fmt::Debug for Event<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(if self.slot.is_some() { "Event(set)" } else { "Event(unset)" })
    }
}

impl<T: 'static> Event<T> {
    /// Tell the caller, with `value`. Does nothing when the caller bound no
    /// handler. Panics with `idealyst[stale-signal-handle]` when the scope
    /// that bound it is gone.
    pub fn emit(&self, value: T) {
        // The handler is cloned out first: it may make or free stored
        // values, which `Stored::read` forbids while it holds the arena.
        if let Some(slot) = &self.slot {
            slot.get()(value);
        }
    }

    /// Whether the caller bound a handler. Draw a control that exists only
    /// for an event under `if remove.is_set()`.
    pub fn is_set(&self) -> bool {
        self.slot.is_some()
    }
}

// ---------------------------------------------------------------------------
// Conversions with callback props, both ways.
//
// `From<Rc<dyn Fn(T)>> for Option<Event<T>>` would break the orphan rule, which
// is one reason an event holds its own unset state.
// ---------------------------------------------------------------------------

impl<T: 'static> From<Rc<dyn Fn(T)>> for Event<T> {
    /// Owned by the scope current now: call it while a component builds
    /// (`ui!` does).
    #[cfg_attr(debug_assertions, track_caller)]
    fn from(f: Rc<dyn Fn(T)>) -> Self {
        Event { slot: Some(stored(f)) }
    }
}

/// `None` is an unset event.
impl<T: 'static> From<Option<Rc<dyn Fn(T)>>> for Event<T> {
    #[cfg_attr(debug_assertions, track_caller)]
    fn from(f: Option<Rc<dyn Fn(T)>>) -> Self {
        f.map(Event::from).unwrap_or_default()
    }
}

/// The callback form of an event. It emits when called, so an unset event
/// gives a callback that does nothing.
impl<T: 'static> From<Event<T>> for Rc<dyn Fn(T)> {
    fn from(e: Event<T>) -> Self {
        Rc::new(move |v| e.emit(v))
    }
}

/// `None` when the event is unset, so the component it is passed to sees no
/// callback at all.
impl<T: 'static> From<Event<T>> for Option<Rc<dyn Fn(T)>> {
    fn from(e: Event<T>) -> Self {
        e.is_set().then(|| e.into())
    }
}

/// The same four for a callback that takes a payload's fields one by one:
/// `Rc<dyn Fn()>` for `Event<()>`, `Rc<dyn Fn(A, B)>` for `Event<(A, B)>`.
macro_rules! spread_payload {
    ($($arg:ident),*) => {
        #[allow(non_snake_case, unused_parens)]
        impl<$($arg: 'static),*> From<Rc<dyn Fn($($arg),*)>> for Event<($($arg),*)> {
            #[cfg_attr(debug_assertions, track_caller)]
            fn from(f: Rc<dyn Fn($($arg),*)>) -> Self {
                let whole: Rc<dyn Fn(($($arg),*))> = Rc::new(move |($($arg),*)| f($($arg),*));
                whole.into()
            }
        }
        impl<$($arg: 'static),*> From<Option<Rc<dyn Fn($($arg),*)>>> for Event<($($arg),*)> {
            #[cfg_attr(debug_assertions, track_caller)]
            fn from(f: Option<Rc<dyn Fn($($arg),*)>>) -> Self {
                f.map(Event::from).unwrap_or_default()
            }
        }
        #[allow(non_snake_case)]
        impl<$($arg: 'static),*> From<Event<($($arg),*)>> for Rc<dyn Fn($($arg),*)> {
            fn from(e: Event<($($arg),*)>) -> Self {
                Rc::new(move |$($arg),*| e.emit(($($arg),*)))
            }
        }
        impl<$($arg: 'static),*> From<Event<($($arg),*)>> for Option<Rc<dyn Fn($($arg),*)>> {
            fn from(e: Event<($($arg),*)>) -> Self {
                e.is_set().then(|| e.into())
            }
        }
    };
}
spread_payload!();
spread_payload!(A, B);
spread_payload!(A, B, C);

// ---------------------------------------------------------------------------
// A value written for a primitive's handler. The primitives' setters take
// `impl Fn`, which an `Event` is not (and changing them would lose the
// closures' inferred parameter types), so `ui!` / `jsx!` pass a value that is
// not a closure literal through here.
// ---------------------------------------------------------------------------

/// The type of a value written for a primitive's handler, for method
/// dispatch: `(&&__handler_value(&v)).__handler(v)`. An event becomes a
/// closure taking its payload as the setter does (nothing, one value, a
/// tuple's fields), an `Rc` callback or an `Option` of one the closure it
/// holds, and any other value is passed as it is.
#[doc(hidden)]
pub struct __HandlerValue<V>(::core::marker::PhantomData<fn() -> V>);

// `Copy`, so the last step below can take it out of the reference the
// dispatch starts from.
impl<V> Clone for __HandlerValue<V> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<V> Copy for __HandlerValue<V> {}

#[doc(hidden)]
#[inline(always)]
pub fn __handler_value<V>(_value: &V) -> __HandlerValue<V> {
    __HandlerValue(::core::marker::PhantomData)
}

/// An event whose payload the setter takes field by field.
#[doc(hidden)]
pub trait __SpreadHandler<V> {
    type Handler;
    /// For a handler the primitive always has: an unset event does nothing.
    fn __handler(self, value: V) -> Self::Handler;
    /// For an optional handler: `None` when an event is unset.
    fn __handler_opt(self, value: V) -> Option<Self::Handler>;
}

/// An event whose payload is the setter's one argument.
#[doc(hidden)]
pub trait __WholeHandler<V> {
    type Handler;
    fn __handler(self, value: V) -> Self::Handler;
    fn __handler_opt(self, value: V) -> Option<Self::Handler>;
}

/// Anything else: the value itself.
#[doc(hidden)]
pub trait __PlainHandler<V> {
    fn __handler(self, value: V) -> V;
    fn __handler_opt(self, value: V) -> Option<V>;
}

macro_rules! spread_handler {
    ($($arg:ident),*) => {
        #[allow(non_snake_case)]
        impl<$($arg: 'static),*> __SpreadHandler<Event<($($arg),*)>> for &&__HandlerValue<Event<($($arg),*)>> {
            type Handler = Box<dyn Fn($($arg),*)>;
            fn __handler(self, e: Event<($($arg),*)>) -> Self::Handler {
                Box::new(move |$($arg),*| e.emit(($($arg),*)))
            }
            fn __handler_opt(self, e: Event<($($arg),*)>) -> Option<Self::Handler> {
                e.is_set().then(|| self.__handler(e))
            }
        }
    };
}
spread_handler!();
spread_handler!(A, B);
spread_handler!(A, B, C);

impl<T: 'static> __WholeHandler<Event<T>> for &__HandlerValue<Event<T>> {
    type Handler = Box<dyn Fn(T)>;
    fn __handler(self, e: Event<T>) -> Self::Handler {
        Box::new(move |v| e.emit(v))
    }
    fn __handler_opt(self, e: Event<T>) -> Option<Self::Handler> {
        e.is_set().then(|| self.__handler(e))
    }
}

/// A callback, or an `Option` of one: what `handler!(on_remove)` names in a
/// component that still takes callback props.
macro_rules! callback_handler {
    ($trait:ident, ($($level:tt)*), $($arg:ident),*) => {
        #[allow(non_snake_case)]
        impl<$($arg: 'static),*> $trait<Rc<dyn Fn($($arg),*)>> for $($level)* __HandlerValue<Rc<dyn Fn($($arg),*)>> {
            type Handler = Box<dyn Fn($($arg),*)>;
            fn __handler(self, f: Rc<dyn Fn($($arg),*)>) -> Self::Handler {
                Box::new(move |$($arg),*| f($($arg),*))
            }
            fn __handler_opt(self, f: Rc<dyn Fn($($arg),*)>) -> Option<Self::Handler> {
                Some(self.__handler(f))
            }
        }
        #[allow(non_snake_case)]
        impl<$($arg: 'static),*> $trait<Option<Rc<dyn Fn($($arg),*)>>>
            for $($level)* __HandlerValue<Option<Rc<dyn Fn($($arg),*)>>>
        {
            type Handler = Box<dyn Fn($($arg),*)>;
            #[allow(unused_variables)]
            fn __handler(self, f: Option<Rc<dyn Fn($($arg),*)>>) -> Self::Handler {
                Box::new(move |$($arg),*| {
                    if let Some(f) = &f {
                        f($($arg),*)
                    }
                })
            }
            fn __handler_opt(self, f: Option<Rc<dyn Fn($($arg),*)>>) -> Option<Self::Handler> {
                f.is_some().then(|| self.__handler(f))
            }
        }
    };
}
callback_handler!(__SpreadHandler, (&&),);
callback_handler!(__WholeHandler, (&), A);
callback_handler!(__SpreadHandler, (&&), A, B);
callback_handler!(__SpreadHandler, (&&), A, B, C);

impl<V> __PlainHandler<V> for __HandlerValue<V> {
    #[inline(always)]
    fn __handler(self, value: V) -> V {
        value
    }
    #[inline(always)]
    fn __handler_opt(self, value: V) -> Option<V> {
        Some(value)
    }
}

/// Call an optional handler's setter, or leave it alone when there is no
/// handler: a listener that does nothing still changes the platform's event
/// routing (a pressable claims the hit, a wheel handler the scroll).
#[doc(hidden)]
#[inline(always)]
pub fn __attach<B, F>(builder: B, handler: Option<F>, set: impl FnOnce(B, F) -> B) -> B {
    match handler {
        Some(f) => set(builder, f),
        None => builder,
    }
}

// ---------------------------------------------------------------------------
// `handler!`: what its expansion calls. The macro makes every target and
// value argument while the component builds; these run them when the event
// fires.
// ---------------------------------------------------------------------------

/// Something `handler!` can call with `Args`: an event, whose payload the
/// arguments make up, a callback, or a function that returns nothing.
#[doc(hidden)]
#[diagnostic::on_unimplemented(
    message = "`handler!` can't call this with these arguments",
    label = "called with the wrong arguments, or it returns a value",
    note = "an event is called with its payload: nothing for `Event<()>`, one value, or a tuple's fields \
            one by one; a function is called with its parameters and must return nothing"
)]
pub trait __CallTarget<Args> {
    fn __call(&self, args: Args);
}

/// Something `handler!(name)` can hand the event's payload `P` to.
#[doc(hidden)]
#[diagnostic::on_unimplemented(
    message = "this doesn't take the event's payload, `{P}`",
    label = "forwarding passes the payload on as it is",
    note = "only an event or a callback prop can be named alone; to choose what is passed, or to call a \
            function, write the call: `name()`, `name(value)`, `name(payload.0)`"
)]
pub trait __Forward<P> {
    fn __forward(&self, payload: P);
}

impl<T: 'static> __Forward<T> for Event<T> {
    fn __forward(&self, payload: T) {
        self.emit(payload)
    }
}

impl<T: 'static> __CallTarget<(T,)> for Event<T> {
    fn __call(&self, (value,): (T,)) {
        self.emit(value)
    }
}

/// The parameter types of a [`__CallTarget`], known before its arguments
/// are: each value is coerced to its parameter's type as a component prop
/// is, by the `__arg` method for its place.
#[doc(hidden)]
pub struct __CallSig<Args>(::core::marker::PhantomData<fn() -> Args>);

#[doc(hidden)]
#[inline(always)]
pub fn __call_sig<C: __CallTarget<Args>, Args>(_target: &C) -> __CallSig<Args> {
    __CallSig(::core::marker::PhantomData)
}

macro_rules! call_targets {
    ($($arg:ident $nth:ident),*) => {
        #[allow(non_snake_case)]
        impl<Func: Fn($($arg),*), $($arg),*> __CallTarget<($($arg,)*)> for Func {
            fn __call(&self, ($($arg,)*): ($($arg,)*)) {
                self($($arg),*)
            }
        }
        impl<$($arg: 'static),*> __CallSig<($($arg,)*)> {
            $(
                #[inline(always)]
                pub fn $nth(&self, value: crate::glue::Reactive<$arg>) -> crate::glue::Reactive<$arg> {
                    value
                }
            )*
        }
    };
}
call_targets!();
call_targets!(A __arg0);
call_targets!(A __arg0, B __arg1);
call_targets!(A __arg0, B __arg1, C __arg2);
call_targets!(A __arg0, B __arg1, C __arg2, D __arg3);
call_targets!(A __arg0, B __arg1, C __arg2, D __arg3, E __arg4);
call_targets!(A __arg0, B __arg1, C __arg2, D __arg3, E __arg4, F __arg5);

macro_rules! callback_targets {
    ($($arg:ident),*) => {
        #[allow(non_snake_case)]
        impl<$($arg: 'static),*> __CallTarget<($($arg,)*)> for Rc<dyn Fn($($arg),*)> {
            fn __call(&self, ($($arg,)*): ($($arg,)*)) {
                self($($arg),*)
            }
        }
        #[allow(non_snake_case, unused_variables)]
        impl<$($arg: 'static),*> __CallTarget<($($arg,)*)> for Option<Rc<dyn Fn($($arg),*)>> {
            fn __call(&self, args: ($($arg,)*)) {
                if let Some(f) = self {
                    let ($($arg,)*) = args;
                    f($($arg),*)
                }
            }
        }
        // `Rc<dyn Fn(A)>` takes a payload whole, and every other one takes
        // the fields of a tuple (none, for `()`).
        #[allow(non_snake_case, unused_parens)]
        impl<$($arg: 'static),*> __Forward<($($arg),*)> for Rc<dyn Fn($($arg),*)> {
            fn __forward(&self, ($($arg),*): ($($arg),*)) {
                self($($arg),*)
            }
        }
        #[allow(unused_parens)]
        impl<$($arg: 'static),*> __Forward<($($arg),*)> for Option<Rc<dyn Fn($($arg),*)>> {
            fn __forward(&self, payload: ($($arg),*)) {
                if let Some(f) = self {
                    f.__forward(payload)
                }
            }
        }
    };
}
callback_targets!();
callback_targets!(A);
callback_targets!(A, B);
callback_targets!(A, B, C);

macro_rules! tuple_event_targets {
    ($($arg:ident),*) => {
        #[allow(non_snake_case)]
        impl<$($arg: 'static),*> __CallTarget<($($arg),*)> for Event<($($arg),*)> {
            fn __call(&self, payload: ($($arg),*)) {
                self.emit(payload)
            }
        }
    };
}
tuple_event_targets!();
tuple_event_targets!(A, B);
tuple_event_targets!(A, B, C);

/// A component prop `handler!` can fill.
#[doc(hidden)]
#[diagnostic::on_unimplemented(
    message = "`handler!` fills an `Event` or a callback prop that returns nothing, not `{Self}`",
    label = "this prop is not a handler"
)]
pub trait __HandlerField: Sized {
    type Payload: 'static;
    fn __from_handler(f: Rc<dyn Fn(Self::Payload)>) -> Self;
}

/// `field = handler!(…)` in a component call: `f` takes the payload whole,
/// whatever the field's own signature.
#[doc(hidden)]
pub fn __handler_prop<T: __HandlerField>(_field: &T, f: impl Fn(T::Payload) + 'static) -> T {
    T::__from_handler(crate::handle::handle::<(T::Payload,), _>(f))
}

impl<T: 'static> __HandlerField for Event<T> {
    type Payload = T;
    fn __from_handler(f: Rc<dyn Fn(T)>) -> Self {
        f.into()
    }
}

impl<T: __HandlerField> __HandlerField for Option<T> {
    type Payload = T::Payload;
    fn __from_handler(f: Rc<dyn Fn(T::Payload)>) -> Self {
        Some(T::__from_handler(f))
    }
}

impl<T: 'static> __HandlerField for Rc<dyn Fn(T)> {
    type Payload = T;
    fn __from_handler(f: Rc<dyn Fn(T)>) -> Self {
        f
    }
}

macro_rules! spread_handler_fields {
    ($($arg:ident),*) => {
        #[allow(non_snake_case)]
        impl<$($arg: 'static),*> __HandlerField for Rc<dyn Fn($($arg),*)> {
            type Payload = ($($arg),*);
            fn __from_handler(f: Rc<dyn Fn(($($arg),*))>) -> Self {
                Rc::new(move |$($arg),*| f(($($arg),*)))
            }
        }
    };
}
spread_handler_fields!();
spread_handler_fields!(A, B);
spread_handler_fields!(A, B, C);
