//! Component previews: live props controls for generated documentation.
//!
//! Compiled only with the `previews` feature, which nothing but the
//! `idealyst docs` build turns on. With it off this module, the
//! `#[prop_control]` impls and every macro emission that references it are
//! absent, so dev and release builds carry none of it.
//!
//! ## The pieces
//!
//! - [`PropControl`] — how one prop *type* is edited: a [`Control`]
//!   description plus a round-trip through [`ControlValue`]. Implemented
//!   here for the std scalars, `Option<T>`, [`Reactive<T>`] and the signal
//!   handles; a crate implements it for its own types inside
//!   `#[prop_control]`, which removes the impl when previews are off.
//! - [`PropControl::example`] is a type's representative value (a sample
//!   image, the first registered icon): what an optional prop starts at
//!   when switched on. A component's own starting values are
//!   `#[prop(example = …)]`, applied by [`PreviewProps::preview_base`].
//! - [`PropControl::code`] is how a value is written in a `ui!` call —
//!   what the docs page's Usage snippet shows for the current controls.
//! - Callbacks (`Rc<dyn Fn()>`, one or two arguments) get
//!   [`Control::Handler`]: an optional callback prop can be attached (a
//!   no-op handler) or left out, which changes what a component renders (a
//!   close button, a pressable row). An [`Event`] prop is the same control,
//!   unset when left out. A handler a design model names is given the values
//!   the callback is called with ([`HandlerProp`], [`HandlerResolver`]).
//! - A type with no `PropControl` impl that is a [`VariantEnum`] (every
//!   `stylesheet!` / `component_styles!` axis) gets a [`Control::Choice`]
//!   over its built-in values. Anything else has no control and keeps the
//!   value its props struct defaults to.
//! - `#[props]` and inline-props `#[component]` implement [`PreviewProps`]
//!   for the props struct: one [`PreviewField`] per controllable field.
//! - `#[component]` exports one `#[no_mangle]` function per component
//!   returning its [`Preview`], and registers the symbol with the catalog
//!   (a `PreviewEntry`, written as the component's `"preview"` key in the
//!   catalog document). The docs app declares those symbols in an `extern` block
//!   generated from the catalog. That is what gets a callable for every
//!   component into the wasm bundle: inventory registrations are pruned
//!   there, and a path to a component in a private module can't be named
//!   from outside its crate, but an exported symbol can always be linked.
//! - Beside it, `#[component]` registers the component's controls as data
//!   (a `PreviewControlsEntry`, written as its `"controls"` key): each
//!   controlled field's [`Control`], starting value and default as JSON
//!   ([`controls_json`]), what a design model checks prop values against.
//!
//! - Overlays preview like any component: a `Modal` is held open by its
//!   `open` value (or state bound to it), and an anchored overlay (a
//!   `Menu`, a `Popover`) is open while its `Option<AnchorTarget>` is set
//!   ([`Control::Anchor`]), against a stand-in anchor or a model's trigger
//!   node ([`Fill::Anchor`]). Their content builders are lazy regions
//!   ([`region_from_value`]). The docs page still leaves overlays out of
//!   its live previews: a portal escapes the preview box there.
//!
//! Controls are plain data on purpose: the trait depends on no UI library,
//! and the docs app decides how a `Text` or a `Choice` is drawn.

use std::any::Any;
use std::marker::PhantomData;
use std::rc::Rc;

use runtime_scene::Element;
use runtime_shared::primitives::portal::{AnchorTarget, ViewportRect};
use runtime_shared::VariantEnum;
use runtime_world::{signal, untrack, ReadSignal, Signal};

use crate::glue::{BuildElement, Event, Reactive};

// =============================================================================
// Controls
// =============================================================================

/// How a prop is edited.
///
/// Serialized (for the catalog's `"controls"`, [`controls_json`]) as
/// `{"kind": "<variant>", "of": <payload>}` in snake case.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", content = "of", rename_all = "snake_case")]
pub enum Control {
    /// A single-line text field. Value: [`ControlValue::Text`].
    Text,
    /// An on/off switch. Value: [`ControlValue::Bool`].
    Bool,
    /// A number field; a slider when both bounds are set. Value:
    /// [`ControlValue::Number`].
    Number {
        min: Option<f64>,
        max: Option<f64>,
        step: f64,
        /// Whole numbers only.
        integer: bool,
    },
    /// One of a fixed set of keys. Value: [`ControlValue::Choice`] holding
    /// one of these keys.
    Choice(Vec<String>),
    /// A value that may be absent: a switch, plus the inner control while
    /// on. Value: [`ControlValue::Optional`]. `example` is the inner value
    /// switching it on starts from (the inner type's
    /// [`PropControl::example`]); `None` starts from an empty one.
    Optional { inner: Box<Control>, example: Option<Box<ControlValue>> },
    /// A composite edited part by part, each part a labelled control.
    /// Value: [`ControlValue::Group`], one value per part in this order.
    Group(Vec<(String, Control)>),
    /// A callback. Only meaningful inside [`Control::Optional`], where it
    /// means "attach a handler or not"; the preview attaches a no-op.
    /// Value: [`ControlValue::Handler`], or [`ControlValue::HandlerId`] for
    /// a handler a design model names.
    Handler,
    /// A region of content: an `Element` prop, or a builder the component
    /// calls each time it mounts the content (`lazy`, a layout's `Slot`).
    /// The docs page edits it as the text of one `text` element (value:
    /// [`ControlValue::Text`]); a design model fills it with a subtree
    /// ([`Preview::render_filled`]). Optional regions are
    /// [`Control::Optional`] around it.
    Element {
        /// Built on demand, possibly more than once.
        lazy: bool,
    },
    /// A list of values of one kind (a header's actions, a trail's crumbs),
    /// each edited with `item`. Value: [`ControlValue::List`].
    List {
        /// How each entry is edited.
        item: Box<Control>,
    },
    /// What an anchored overlay (a menu, a popover) opens against. Only
    /// meaningful inside [`Control::Optional`], where it means "open or
    /// closed": an anchored overlay is open while its target is set. The
    /// preview anchors it to a stand-in at the viewport's top-left corner
    /// ([`preview_anchor`]); a design model anchors it to its trigger node
    /// ([`Fill::Anchor`]). Value: [`ControlValue::Anchor`].
    Anchor,
}

/// The value a [`Control`] holds. Each variant pairs with the `Control`
/// variant of the same name. Serialized as [`Control`] is.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", content = "of", rename_all = "snake_case")]
pub enum ControlValue {
    Text(String),
    Bool(bool),
    Number(f64),
    Choice(String),
    Optional(Option<Box<ControlValue>>),
    Group(Vec<ControlValue>),
    Handler,
    /// A handler a design model names by id ([`Control::Handler`]): built
    /// as the handler [`with_handlers`]' resolver returns for the id, a
    /// no-op outside one. What lets a live design's press run its model's
    /// actions, including a handler inside a record (a header's `Action`).
    HandlerId(String),
    /// One value per entry, each of the list's item control.
    List(Vec<ControlValue>),
    /// An anchor is set ([`Control::Anchor`]).
    Anchor,
}

/// How a prop type is edited in a component preview.
///
/// Implement it for your own types inside `#[prop_control]`, which keeps
/// the impl out of every build that isn't generating docs:
///
/// ```ignore
/// #[runtime_core::prop_control]
/// impl runtime_core::previews::PropControl for Rating {
///     fn control() -> Control {
///         Control::Number { min: Some(0.0), max: Some(5.0), step: 1.0, integer: true }
///     }
///     fn to_value(&self) -> ControlValue {
///         ControlValue::Number(self.0 as f64)
///     }
///     fn from_value(value: &ControlValue) -> Option<Self> {
///         match value {
///             ControlValue::Number(n) => Some(Rating(*n as u8)),
///             _ => None,
///         }
///     }
/// }
/// ```
/// The choice marker `derive(PropControl)` implements beside
/// [`PropControl`]; it lives in the always-on `declarative` module.
pub use crate::declarative::DeclarativeChoice;

pub trait PropControl: Sized {
    /// The control that edits this type.
    fn control() -> Control;
    /// This value as the control's value.
    fn to_value(&self) -> ControlValue;
    /// Build a value from the control's value. `None` when `value` is not
    /// the variant [`control`](Self::control) produces; the preview then
    /// keeps the prop's previous value.
    fn from_value(value: &ControlValue) -> Option<Self>;
    /// A representative value of this type, for when a preview needs one
    /// out of nothing — today, the value an optional prop of this type
    /// starts at when its "Some" box is ticked (a sample image rather
    /// than an empty URL). What a particular component's prop should
    /// start at is the component's call: `#[prop(example = …)]`.
    fn example() -> Option<Self> {
        None
    }
    /// [`example`](Self::example) as the control's value — what an
    /// optional prop's editor shows when switched on. Override only when
    /// `to_value` can't read the example back (an element's text).
    fn example_value() -> Option<ControlValue> {
        Self::example().map(|v| v.to_value())
    }
    /// This value as a `ui!` prop value (`"Save"`, `tone::Danger`,
    /// `Some(3)`) — what the docs page's Usage snippet shows. `None` when
    /// the type can't spell it; the snippet then marks the prop as set
    /// without a value.
    fn code(&self) -> Option<String> {
        None
    }
    /// The control's `value` as `ui!` prop code — what the Usage snippet
    /// calls, from a press handler (its Copy buttons), where no world is
    /// entered. Defaults to [`from_value`](Self::from_value) then
    /// [`code`](Self::code); override when the built value can't say what
    /// it was made from (an element's text), or when building it makes
    /// reactive state (a signal, a `Reactive`), which panics there.
    fn value_code(value: &ControlValue) -> Option<String> {
        Self::from_value(value)?.code()
    }
    /// A value of this type holding the content `build` makes: what a
    /// region ([`Control::Element`]) is filled with when a design model
    /// renders a subtree into it. `None` (default) for a type that is not
    /// a region.
    fn from_region(build: Rc<dyn Fn() -> Element>) -> Option<Self> {
        let _ = build;
        None
    }
    /// A value of this type bound to `state`: what a design model passes
    /// when two nodes read or write one piece of state. `None` (default)
    /// for a type that does not bind, or when `state` holds another type.
    fn from_bound(state: &State) -> Option<Self> {
        let _ = state;
        None
    }
    /// New state holding `value` that a field of this type can bind to
    /// ([`State`]); `None` (default) for a type that holds no state.
    fn new_state(value: &ControlValue) -> Option<State> {
        let _ = value;
        None
    }
    /// Whether a field of this type, bound to [`new_state`](Self::new_state),
    /// takes each value written to that state without a rebuild of its
    /// component. [`Follows::Never`] (default) for a plain value, which the
    /// component only gets by being built again.
    fn follows() -> Follows {
        Follows::Never
    }
    /// A value of this type anchored to `target`: what a design model
    /// passes to an anchored overlay ([`Control::Anchor`]) so it opens
    /// against its trigger node. `None` (default) for a type that is not
    /// an anchor.
    fn from_anchor(target: AnchorTarget) -> Option<Self> {
        let _ = target;
        None
    }
    /// The paths a [`value_code`](Self::value_code) spelling of `value`
    /// needs in scope (`"std::rc::Rc"`, `"idea_theme::extensible::tone"`),
    /// each the item's defining path — the docs page rewrites a path to a
    /// shorter re-export where the component's crate has one. Empty
    /// (default) when the code is fully qualified or names nothing.
    fn imports(value: &ControlValue) -> Vec<String> {
        let _ = value;
        Vec::new()
    }
}

impl PropControl for String {
    fn control() -> Control {
        Control::Text
    }
    fn to_value(&self) -> ControlValue {
        ControlValue::Text(self.clone())
    }
    fn from_value(value: &ControlValue) -> Option<Self> {
        match value {
            ControlValue::Text(s) => Some(s.clone()),
            _ => None,
        }
    }
    fn code(&self) -> Option<String> {
        Some(format!("{self:?}"))
    }
}

impl PropControl for bool {
    fn control() -> Control {
        Control::Bool
    }
    fn to_value(&self) -> ControlValue {
        ControlValue::Bool(*self)
    }
    fn from_value(value: &ControlValue) -> Option<Self> {
        match value {
            ControlValue::Bool(b) => Some(*b),
            _ => None,
        }
    }
    fn code(&self) -> Option<String> {
        Some(self.to_string())
    }
}

/// Integers: bounded by the type when the whole range fits a slider's
/// `f64` exactly (8- and 16-bit), unbounded otherwise. Out-of-range input
/// saturates (`as` casts from `f64` saturate and drop the fraction).
macro_rules! integer_controls {
    ($($ty:ty => $bounded:expr),* $(,)?) => {$(
        impl PropControl for $ty {
            fn control() -> Control {
                let (min, max) = if $bounded {
                    (Some(<$ty>::MIN as f64), Some(<$ty>::MAX as f64))
                } else {
                    (None, None)
                };
                Control::Number { min, max, step: 1.0, integer: true }
            }
            fn to_value(&self) -> ControlValue {
                ControlValue::Number(*self as f64)
            }
            fn from_value(value: &ControlValue) -> Option<Self> {
                match value {
                    ControlValue::Number(n) => Some(n.round() as $ty),
                    _ => None,
                }
            }
            fn code(&self) -> Option<String> {
                Some(self.to_string())
            }
        }
    )*};
}
integer_controls!(
    i8 => true, u8 => true, i16 => true, u16 => true,
    i32 => false, u32 => false, i64 => false, u64 => false,
    isize => false, usize => false,
);

macro_rules! float_controls {
    ($($ty:ty),*) => {$(
        impl PropControl for $ty {
            fn control() -> Control {
                Control::Number { min: None, max: None, step: 0.1, integer: false }
            }
            /// Through the shortest decimal that reads back as this value,
            /// not a widening cast: `0.6f32 as f64` is `0.6000000238418579`,
            /// which is what the number field would show.
            fn to_value(&self) -> ControlValue {
                ControlValue::Number(self.to_string().parse().unwrap_or(*self as f64))
            }
            fn from_value(value: &ControlValue) -> Option<Self> {
                match value {
                    ControlValue::Number(n) => Some(*n as $ty),
                    _ => None,
                }
            }
            /// `Debug` keeps the decimal point (`2.0`, not `2`), so the
            /// literal lands in a float prop.
            fn code(&self) -> Option<String> {
                Some(format!("{self:?}"))
            }
        }
    )*};
}
float_controls!(f32, f64);

impl<T: PropControl> PropControl for Option<T> {
    fn control() -> Control {
        Control::Optional {
            inner: Box::new(T::control()),
            example: T::example_value().map(Box::new),
        }
    }
    fn to_value(&self) -> ControlValue {
        ControlValue::Optional(self.as_ref().map(|v| Box::new(v.to_value())))
    }
    fn from_value(value: &ControlValue) -> Option<Self> {
        match value {
            ControlValue::Optional(None) => Some(None),
            ControlValue::Optional(Some(inner)) => T::from_value(inner).map(Some),
            _ => None,
        }
    }
    fn from_region(build: Rc<dyn Fn() -> Element>) -> Option<Self> {
        T::from_region(build).map(Some)
    }
    fn from_bound(state: &State) -> Option<Self> {
        T::from_bound(state).map(Some)
    }
    /// `T`'s state, written with the optional's value. It can't turn the
    /// field back to `None`: that is another field value, so another build.
    fn new_state(value: &ControlValue) -> Option<State> {
        let ControlValue::Optional(Some(inner)) = value else { return None };
        let mut state = T::new_state(inner)?;
        state.write = state.write.map(|write| {
            Rc::new(move |value: &ControlValue| match value {
                ControlValue::Optional(Some(inner)) => write(inner),
                _ => false,
            }) as WriteValue
        });
        Some(state)
    }
    fn follows() -> Follows {
        match T::follows() {
            Follows::Always => Follows::WhileSet,
            _ => Follows::Never,
        }
    }
    fn from_anchor(target: AnchorTarget) -> Option<Self> {
        T::from_anchor(target).map(Some)
    }
    /// `Some(…)` / `None`. A string literal inside is spelled
    /// `String::from("…")`: `Some("…")` is an `Option<&str>`, which no
    /// `Option<String>` prop accepts.
    fn code(&self) -> Option<String> {
        Some(match self {
            None => "None".to_string(),
            Some(v) => some_code(v.code()?),
        })
    }
    fn value_code(value: &ControlValue) -> Option<String> {
        match value {
            ControlValue::Optional(None) => Some("None".to_string()),
            ControlValue::Optional(Some(inner)) => Some(some_code(T::value_code(inner)?)),
            _ => None,
        }
    }
    fn imports(value: &ControlValue) -> Vec<String> {
        match value {
            ControlValue::Optional(Some(inner)) => T::imports(inner),
            _ => Vec::new(),
        }
    }
}

/// `Some(inner)`, with a string literal spelled `String::from("…")`.
fn some_code(inner: String) -> String {
    if inner.starts_with('"') {
        format!("Some(String::from({inner}))")
    } else {
        format!("Some({inner})")
    }
}

/// A list is edited entry by entry, each with its item type's control. Its
/// code is a `vec![…]` of the entries' own spellings.
impl<T: PropControl> PropControl for Vec<T> {
    fn control() -> Control {
        Control::List { item: Box::new(T::control()) }
    }
    fn to_value(&self) -> ControlValue {
        ControlValue::List(self.iter().map(T::to_value).collect())
    }
    /// Every entry must read back, or the list keeps its previous value.
    fn from_value(value: &ControlValue) -> Option<Self> {
        match value {
            ControlValue::List(items) => items.iter().map(T::from_value).collect(),
            _ => None,
        }
    }
    fn code(&self) -> Option<String> {
        let items: Option<Vec<String>> = self.iter().map(T::code).collect();
        Some(format!("vec![{}]", items?.join(", ")))
    }
    fn value_code(value: &ControlValue) -> Option<String> {
        let ControlValue::List(items) = value else { return None };
        let items: Option<Vec<String>> = items.iter().map(T::value_code).collect();
        Some(format!("vec![{}]", items?.join(", ")))
    }
    fn imports(value: &ControlValue) -> Vec<String> {
        let ControlValue::List(items) = value else { return Vec::new() };
        let mut paths: Vec<String> = items.iter().flat_map(T::imports).collect();
        paths.sort();
        paths.dedup();
        paths
    }
}

/// A reactive prop is edited as its value; the docs preview passes a static
/// one (each edit rebuilds the preview). Bound to state, it follows.
impl<T: PropControl + Clone + 'static> PropControl for Reactive<T> {
    fn control() -> Control {
        T::control()
    }
    fn to_value(&self) -> ControlValue {
        self.get_untracked().to_value()
    }
    fn from_value(value: &ControlValue) -> Option<Self> {
        T::from_value(value).map(Reactive::Static)
    }
    /// Bound to state, a reactive prop follows it.
    fn from_bound(state: &State) -> Option<Self> {
        state.reader::<T>().map(Reactive::Dynamic)
    }
    fn from_anchor(target: AnchorTarget) -> Option<Self> {
        T::from_anchor(target).map(Reactive::Static)
    }
    fn new_state(value: &ControlValue) -> Option<State> {
        State::following(value, T::from_value, T::to_value)
    }
    fn follows() -> Follows {
        Follows::Always
    }
    fn example() -> Option<Self> {
        T::example().map(Reactive::Static)
    }
    fn code(&self) -> Option<String> {
        self.get_untracked().code()
    }
    fn value_code(value: &ControlValue) -> Option<String> {
        T::value_code(value)
    }
    fn imports(value: &ControlValue) -> Vec<String> {
        T::imports(value)
    }
}

/// A record's live value is edited as its value; the docs preview passes a
/// static one (each edit rebuilds the preview). Bound to state, it follows.
impl<T: PropControl + Clone + 'static> PropControl for crate::glue::LiveValue<T> {
    fn control() -> Control {
        T::control()
    }
    fn to_value(&self) -> ControlValue {
        self.get_untracked().to_value()
    }
    fn from_value(value: &ControlValue) -> Option<Self> {
        T::from_value(value).map(crate::glue::LiveValue::Static)
    }
    /// Bound to state, a reactive prop follows it.
    fn from_bound(state: &State) -> Option<Self> {
        state.reader::<T>().map(crate::glue::LiveValue::Dynamic)
    }
    fn from_anchor(target: AnchorTarget) -> Option<Self> {
        T::from_anchor(target).map(crate::glue::LiveValue::Static)
    }
    fn new_state(value: &ControlValue) -> Option<State> {
        State::following(value, T::from_value, T::to_value)
    }
    fn follows() -> Follows {
        Follows::Always
    }
    fn example() -> Option<Self> {
        T::example().map(crate::glue::LiveValue::Static)
    }
    fn code(&self) -> Option<String> {
        self.get_untracked().code()
    }
    fn value_code(value: &ControlValue) -> Option<String> {
        T::value_code(value)
    }
    fn imports(value: &ControlValue) -> Vec<String> {
        T::imports(value)
    }
}

/// One piece of state a design model binds props to: a `Signal<T>`, a
/// reader of it and a writer to it, type-erased, so a preview host holds
/// state of any value type and each field takes the part its type needs (a
/// two-way prop the signal, a reactive one the reader, a component's
/// `on_change` the writer).
#[derive(Clone)]
pub struct State {
    signal: Rc<dyn Any>,
    reader: Rc<dyn Any>,
    writer: Rc<dyn Any>,
    write: Option<WriteValue>,
}

/// Writes a control value into a [`State`]; `false` when its type can't hold
/// the value.
type WriteValue = Rc<dyn Fn(&ControlValue) -> bool>;

/// Whether a bound field takes a new value without a rebuild
/// ([`PropControl::follows`], [`Preview::follows`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Follows {
    /// The component gets a new value only by being built again
    /// (`#[prop(static)]`).
    Never,
    /// Every value written to its state reaches it.
    Always,
    /// Every value reaches it while the prop is set. Setting it or leaving it
    /// unset needs a build (`Option<Reactive<T>>`).
    WhileSet,
}

impl State {
    /// State backed by `signal`.
    pub fn new<T: Clone + PartialEq + 'static>(signal: Signal<T>) -> Self {
        let read: Rc<dyn Fn() -> T> = Rc::new(move || signal.get());
        let write: Rc<dyn Fn(T)> = Rc::new(move |v| signal.set(v));
        State { signal: Rc::new(signal), reader: Rc::new(read), writer: Rc::new(write), write: None }
    }

    /// [`new`](Self::new), also written from control values
    /// ([`write_value`](Self::write_value)) that `parse` reads.
    fn editable<T: Clone + PartialEq + 'static>(signal: Signal<T>, parse: fn(&ControlValue) -> Option<T>) -> Self {
        let mut state = State::new(signal);
        state.write = Some(Rc::new(move |value| parse(value).map(|v| signal.set(v)).is_some()));
        state
    }

    /// State for a field that only follows, holding the control value itself
    /// so `T` needs no `PartialEq`. `None` when `parse` can't read `value`.
    fn following<T: Clone + 'static>(
        value: &ControlValue,
        parse: fn(&ControlValue) -> Option<T>,
        spell: fn(&T) -> ControlValue,
    ) -> Option<Self> {
        let first = parse(value)?;
        let held = signal(value.clone());
        let read: Rc<dyn Fn() -> T> = Rc::new(move || parse(&held.get()).unwrap_or_else(|| first.clone()));
        let write: Rc<dyn Fn(T)> = Rc::new(move |v| held.set(spell(&v)));
        let write_value: WriteValue = Rc::new(move |value| {
            let fits = parse(value).is_some();
            if fits {
                held.set(value.clone());
            }
            fits
        });
        Some(State { signal: Rc::new(held), reader: Rc::new(read), writer: Rc::new(write), write: Some(write_value) })
    }

    /// Put `value` in the state, so every field bound to it follows. `false`,
    /// changing nothing, when the state's type can't hold it or the state was
    /// made with [`new`](Self::new).
    pub fn write_value(&self, value: &ControlValue) -> bool {
        self.write.as_ref().is_some_and(|write| write(value))
    }

    /// The signal, when this state holds a `T`.
    pub fn signal<T: 'static>(&self) -> Option<Signal<T>> {
        self.signal.downcast_ref::<Signal<T>>().copied()
    }

    /// A reader of the value, when this state holds a `T`.
    pub fn reader<T: 'static>(&self) -> Option<Rc<dyn Fn() -> T>> {
        self.reader.downcast_ref::<Rc<dyn Fn() -> T>>().cloned()
    }

    /// A writer of the value (`signal.set`), when this state holds a `T`.
    pub fn writer<T: 'static>(&self) -> Option<Rc<dyn Fn(T)>> {
        self.writer.downcast_ref::<Rc<dyn Fn(T)>>().cloned()
    }
}

/// A two-way signal prop gets a fresh signal holding the edited value, in
/// the preview's scope. Interacting with the previewed component still
/// writes it as usual.
impl<T: PropControl + Clone + PartialEq + 'static> PropControl for Signal<T> {
    fn control() -> Control {
        T::control()
    }
    fn to_value(&self) -> ControlValue {
        untrack(|| self.get()).to_value()
    }
    fn from_value(value: &ControlValue) -> Option<Self> {
        T::from_value(value).map(signal)
    }
    /// Bound to state, a two-way prop is that very signal: what the
    /// component writes, every other node bound to it reads.
    fn from_bound(state: &State) -> Option<Self> {
        state.signal::<T>()
    }
    fn new_state(value: &ControlValue) -> Option<State> {
        T::from_value(value).map(|v| State::editable(signal(v), T::from_value))
    }
    fn follows() -> Follows {
        Follows::Always
    }
    fn example() -> Option<Self> {
        T::example().map(signal)
    }
    /// The caller passes its own signal; the snippet shows one holding the
    /// value.
    fn code(&self) -> Option<String> {
        Some(format!("signal({})", untrack(|| self.get()).code()?))
    }
    fn value_code(value: &ControlValue) -> Option<String> {
        Some(format!("signal({})", T::value_code(value)?))
    }
    fn imports(value: &ControlValue) -> Vec<String> {
        let mut paths = T::imports(value);
        paths.push("runtime_core::signal".to_string());
        paths
    }
}

impl<T: PropControl + Clone + PartialEq + 'static> PropControl for ReadSignal<T> {
    fn control() -> Control {
        T::control()
    }
    fn to_value(&self) -> ControlValue {
        untrack(|| self.get()).to_value()
    }
    fn from_value(value: &ControlValue) -> Option<Self> {
        T::from_value(value).map(|v| signal(v).read_only())
    }
    fn from_bound(state: &State) -> Option<Self> {
        state.signal::<T>().map(|s| s.read_only())
    }
    fn new_state(value: &ControlValue) -> Option<State> {
        T::from_value(value).map(|v| State::editable(signal(v), T::from_value))
    }
    fn follows() -> Follows {
        Follows::Always
    }
    fn example() -> Option<Self> {
        T::example().map(|v| signal(v).read_only())
    }
    fn code(&self) -> Option<String> {
        Some(format!("signal({}).read_only()", untrack(|| self.get()).code()?))
    }
    fn value_code(value: &ControlValue) -> Option<String> {
        Some(format!("signal({}).read_only()", T::value_code(value)?))
    }
    fn imports(value: &ControlValue) -> Vec<String> {
        let mut paths = T::imports(value);
        paths.push("runtime_core::signal".to_string());
        paths
    }
}

/// Callbacks: attached (a no-op the preview passes) or, inside an
/// `Option`, left out. One impl per arity the framework's components use.
/// A one-argument callback bound to state of its argument's type
/// ([`PropControl::from_bound`]) writes each value it is called with into
/// that state: a design model's `bind` on a controlled component (a
/// `Switch`'s `value`) wires the component's `on_change` that way, so an
/// edit reaches the state.
macro_rules! handler_controls {
    ($( [$($arg:ident),*] => $code:literal, bound: $bound:ident ),* $(,)?) => {$(
        impl<$($arg: 'static),*> PropControl for Rc<dyn Fn($($arg),*)> {
            fn control() -> Control {
                Control::Handler
            }
            fn to_value(&self) -> ControlValue {
                ControlValue::Handler
            }
            #[allow(non_snake_case)]
            fn from_value(value: &ControlValue) -> Option<Self> {
                match value {
                    ControlValue::Handler => Some(Rc::new(|$(_: $arg),*| {})),
                    // No values to give: the arguments have no control
                    // here. A field whose arguments do is built through
                    // `HandlerProp` instead.
                    ControlValue::HandlerId(id) => {
                        let arguments: &[&str] = &[$(stringify!($arg)),*];
                        let payload: Option<&[Control]> = arguments.is_empty().then_some(&[]);
                        Some(match resolve_handler(id, payload) {
                            Some(run) => Rc::new(move |$(_: $arg),*| run(&[])),
                            None => Rc::new(|$(_: $arg),*| {}),
                        })
                    }
                    _ => None,
                }
            }
            #[allow(non_snake_case)]
            fn example() -> Option<Self> {
                Some(Rc::new(|$(_: $arg),*| {}))
            }
            fn from_bound(state: &State) -> Option<Self> {
                $bound::<$($arg),*>(state)
            }
            fn code(&self) -> Option<String> {
                Some($code.to_string())
            }
            fn imports(_: &ControlValue) -> Vec<String> {
                vec!["std::rc::Rc".to_string()]
            }
        }
    )*};
}

/// A callback with no argument writes nothing.
fn bound_none(_: &State) -> Option<Rc<dyn Fn()>> {
    None
}

/// A one-argument callback writing what it is called with into `state`.
fn bound_writer<A: 'static>(state: &State) -> Option<Rc<dyn Fn(A)>> {
    state.writer::<A>()
}

/// A two-argument callback writes nothing.
fn bound_none2<A: 'static, B: 'static>(_: &State) -> Option<Rc<dyn Fn(A, B)>> {
    None
}

handler_controls!(
    [] => "Rc::new(|| {})", bound: bound_none,
    [A] => "Rc::new(|_| {})", bound: bound_writer,
    [A, B] => "Rc::new(|_, _| {})", bound: bound_none2,
);

/// An event is edited as the optional callback it holds: attached or left
/// unset. Bound to state of its payload's type, it writes each payload there.
impl<T: 'static> PropControl for Event<T> {
    fn control() -> Control {
        <Option<Rc<dyn Fn(T)>>>::control()
    }
    fn to_value(&self) -> ControlValue {
        ControlValue::Optional(self.is_set().then(|| Box::new(ControlValue::Handler)))
    }
    fn from_value(value: &ControlValue) -> Option<Self> {
        <Option<Rc<dyn Fn(T)>>>::from_value(value).map(Event::from)
    }
    fn from_bound(state: &State) -> Option<Self> {
        <Rc<dyn Fn(T)>>::from_bound(state).map(Event::from)
    }
    fn code(&self) -> Option<String> {
        Self::value_code(&self.to_value())
    }
    /// The closure a caller binds, which takes any payload. Spelled from the
    /// control's value: an event is a handle, and making one needs a world.
    fn value_code(value: &ControlValue) -> Option<String> {
        match value {
            ControlValue::Optional(Some(_)) => Some("|| {}".to_string()),
            ControlValue::Optional(None) => Some("Event::default()".to_string()),
            _ => None,
        }
    }
    fn imports(value: &ControlValue) -> Vec<String> {
        match value {
            ControlValue::Optional(None) => vec!["runtime_core::Event".to_string()],
            _ => Vec::new(),
        }
    }
}

/// What a handler's argument gives a design model: one control per value,
/// and the values. Any [`PropControl`] type is one value, `()` is none, and a
/// tuple is one per element.
pub trait HandlerPayload: 'static {
    fn controls() -> Vec<Control>;
    fn values(&self) -> Vec<ControlValue>;
}

impl<T: PropControl + 'static> HandlerPayload for T {
    fn controls() -> Vec<Control> {
        vec![T::control()]
    }
    fn values(&self) -> Vec<ControlValue> {
        vec![self.to_value()]
    }
}

impl HandlerPayload for () {
    fn controls() -> Vec<Control> {
        Vec::new()
    }
    fn values(&self) -> Vec<ControlValue> {
        Vec::new()
    }
}

macro_rules! tuple_payloads {
    ($( [$($t:ident),*] ),* $(,)?) => {$(
        impl<$($t: PropControl + 'static),*> HandlerPayload for ($($t,)*) {
            fn controls() -> Vec<Control> {
                vec![$($t::control()),*]
            }
            #[allow(non_snake_case)]
            fn values(&self) -> Vec<ControlValue> {
                let ($($t,)*) = self;
                vec![$($t.to_value()),*]
            }
        }
    )*};
}
tuple_payloads!([A, B], [A, B, C], [A, B, C, D]);

/// A callback field that gives the handler a design model names
/// ([`ControlValue::HandlerId`]) the values it is called with: an
/// `Rc<dyn Fn(…)>` or an [`Event`] whose values have controls, or an
/// `Option` of one.
pub trait HandlerProp: Sized {
    /// The callback running the handler for `id` under the installed
    /// resolver ([`with_handlers`]); one that does nothing for an unknown id.
    fn from_handler_id(id: &str) -> Self;
}

/// A callback passing `values` of each argument to the handler for `id`.
fn handler_giving<A: 'static>(id: &str, controls: Vec<Control>, values: impl Fn(&A) -> Vec<ControlValue> + 'static) -> Rc<dyn Fn(A)> {
    match resolve_handler(id, Some(&controls)) {
        Some(run) => Rc::new(move |a: A| run(&values(&a))),
        None => Rc::new(|_: A| {}),
    }
}

impl<A: PropControl + 'static> HandlerProp for Rc<dyn Fn(A)> {
    fn from_handler_id(id: &str) -> Self {
        handler_giving(id, vec![A::control()], |a: &A| vec![a.to_value()])
    }
}

impl<A: PropControl + 'static, B: PropControl + 'static> HandlerProp for Rc<dyn Fn(A, B)> {
    fn from_handler_id(id: &str) -> Self {
        match resolve_handler(id, Some(&[A::control(), B::control()])) {
            Some(run) => Rc::new(move |a: A, b: B| run(&[a.to_value(), b.to_value()])),
            None => Rc::new(|_: A, _: B| {}),
        }
    }
}

impl<T: HandlerPayload> HandlerProp for Event<T> {
    fn from_handler_id(id: &str) -> Self {
        Event::from(Some(handler_giving(id, T::controls(), T::values)))
    }
}

impl<H: HandlerProp> HandlerProp for Option<H> {
    fn from_handler_id(id: &str) -> Self {
        Some(H::from_handler_id(id))
    }
}

/// [`HandlerProp`] for a callback of a [`VariantEnum`] with no
/// [`PropControl`] of its own.
pub trait VariantHandlerProp: Sized {
    fn from_handler_id(id: &str) -> Self;
}

impl<E: VariantEnum> VariantHandlerProp for Rc<dyn Fn(E)> {
    fn from_handler_id(id: &str) -> Self {
        handler_giving(id, vec![variant_choice::<E>()], |e: &E| vec![variant_to_value(e)])
    }
}

impl<E: VariantEnum> VariantHandlerProp for Event<E> {
    fn from_handler_id(id: &str) -> Self {
        Event::from(Some(<Rc<dyn Fn(E)> as VariantHandlerProp>::from_handler_id(id)))
    }
}

impl<H: VariantHandlerProp> VariantHandlerProp for Option<H> {
    fn from_handler_id(id: &str) -> Self {
        Some(H::from_handler_id(id))
    }
}

/// The text an element slot's preview starts with.
const ELEMENT_EXAMPLE_TEXT: &str = "Action";

/// An element slot (`action: Option<Element>`) is edited as the text of
/// a stand-in `text` element. An existing element can't be read back as
/// text, so it shows as an empty field.
impl PropControl for Element {
    fn control() -> Control {
        Control::Element { lazy: false }
    }
    fn from_region(build: Rc<dyn Fn() -> Element>) -> Option<Self> {
        Some(build())
    }
    fn to_value(&self) -> ControlValue {
        ControlValue::Text(String::new())
    }
    fn from_value(value: &ControlValue) -> Option<Self> {
        match value {
            ControlValue::Text(s) => Some(crate::builders::text().content(s.clone()).build()),
            _ => None,
        }
    }
    fn example() -> Option<Self> {
        Self::from_value(&ControlValue::Text(ELEMENT_EXAMPLE_TEXT.to_string()))
    }
    fn example_value() -> Option<ControlValue> {
        Some(ControlValue::Text(ELEMENT_EXAMPLE_TEXT.to_string()))
    }
    /// A built element doesn't keep its text, so only the control's value
    /// can be spelled ([`value_code`](PropControl::value_code)).
    fn value_code(value: &ControlValue) -> Option<String> {
        match value {
            ControlValue::Text(s) => Some(format!("ui! {{ text {{ {s:?} }} }}")),
            _ => None,
        }
    }
    fn imports(_: &ControlValue) -> Vec<String> {
        vec!["runtime_core::ui".to_string()]
    }
}

/// A lazy region's content as the docs page edits it: the text of one
/// `text` element, built each time the region mounts. For a crate's own
/// region types (an overlay's content builder): their
/// [`PropControl::from_value`] wraps this, and their
/// [`PropControl::value_code`] is [`region_value_code`].
pub fn region_from_value(value: &ControlValue) -> Option<Rc<dyn Fn() -> Element>> {
    match value {
        ControlValue::Text(s) => {
            let s = s.clone();
            Some(Rc::new(move || crate::builders::text().content(s.clone()).build()))
        }
        _ => None,
    }
}

/// [`region_from_value`]'s content as `ui!` prop code: the closure a call
/// site passes (`move || ui! { text { "…" } }`). Needs `runtime_core::ui`
/// in scope.
pub fn region_value_code(value: &ControlValue) -> Option<String> {
    match value {
        ControlValue::Text(s) => Some(format!("move || ui! {{ text {{ {s:?} }} }}")),
        _ => None,
    }
}

/// The stand-in an anchored overlay opens against in a preview with no
/// trigger: a zero-size rect at the viewport's top-left corner. A design
/// model anchors to its trigger node instead ([`Fill::Anchor`]).
pub fn preview_anchor() -> AnchorTarget {
    AnchorTarget::from_fn(|| Some(ViewportRect::default()))
}

/// An anchor is set or not: `Option<AnchorTarget>` is the open/closed
/// switch of an anchored overlay ([`Control::Anchor`]). Its code can't be
/// spelled, since the anchor is a ref to the call site's own trigger.
impl PropControl for AnchorTarget {
    fn control() -> Control {
        Control::Anchor
    }
    fn to_value(&self) -> ControlValue {
        ControlValue::Anchor
    }
    fn from_value(value: &ControlValue) -> Option<Self> {
        match value {
            ControlValue::Anchor => Some(preview_anchor()),
            _ => None,
        }
    }
    fn example() -> Option<Self> {
        Some(preview_anchor())
    }
    fn from_anchor(target: AnchorTarget) -> Option<Self> {
        Some(target)
    }
}

/// The image every image preview starts from: an inline SVG (a figure on
/// an indigo square), so it shows without a network or a bundled asset.
pub const SAMPLE_IMAGE_URL: &str = "data:image/svg+xml;utf8,<svg xmlns='http://www.w3.org/2000/svg' \
     viewBox='0 0 64 64'><rect width='64' height='64' fill='%236366f1'/><circle cx='32' cy='25' \
     r='11' fill='%23e0e7ff'/><rect x='13' y='41' width='38' height='23' rx='11' fill='%23e0e7ff'/></svg>";

/// An image is edited as its URL. A bundled asset shows as an empty
/// field; typing a URL replaces it.
impl PropControl for runtime_shared::ImageSource {
    fn control() -> Control {
        Control::Text
    }
    fn to_value(&self) -> ControlValue {
        ControlValue::Text(match self {
            runtime_shared::ImageSource::Url(url) => url.get_untracked(),
            _ => String::new(),
        })
    }
    fn from_value(value: &ControlValue) -> Option<Self> {
        match value {
            ControlValue::Text(url) => Some(url.as_str().into()),
            _ => None,
        }
    }
    fn example() -> Option<Self> {
        Some(SAMPLE_IMAGE_URL.into())
    }
    fn code(&self) -> Option<String> {
        match self {
            runtime_shared::ImageSource::Url(url) => Some(format!("{:?}", url.get_untracked())),
            _ => None,
        }
    }
    /// From the control's text: the URL source holds a `Reactive`.
    fn value_code(value: &ControlValue) -> Option<String> {
        match value {
            ControlValue::Text(url) => Some(format!("{url:?}")),
            _ => None,
        }
    }
}

/// One icon an icon prop's preview control offers.
#[derive(Clone, Copy, Debug)]
pub struct IconChoice {
    /// The picker's label and key (`"star"`).
    pub name: &'static str,
    /// How the icon is written in a `ui!` call (`"icons_lucide::STAR"`).
    pub code: &'static str,
    pub icon: runtime_shared::IconData,
}

/// The handler a design model names: called with the values the callback was
/// given, one per control the resolver was told of.
pub type HandlerFn = Rc<dyn Fn(&[ControlValue])>;

/// What a [`ControlValue::HandlerId`] builds: the handler for an id, `None`
/// for an id the caller doesn't know (built as a no-op).
///
/// It is also told what the callback carries, one control per value (empty
/// for a callback of no arguments). That is `None` when a value's type has no
/// control: the handler is then called with no values.
pub type HandlerResolver = Rc<dyn Fn(&str, Option<&[Control]>) -> Option<HandlerFn>>;

thread_local! {
    static HANDLERS: std::cell::RefCell<Option<HandlerResolver>> = const { std::cell::RefCell::new(None) };
}

/// Run `build` with `resolve` answering every [`ControlValue::HandlerId`] a
/// handler prop is built from inside it, then put back the resolver that
/// was installed before. A live design model wraps each component's build
/// in it, so a press runs the handler its model names, with the values the
/// component passes ([`HandlerProp`]).
pub fn with_handlers<R>(resolve: HandlerResolver, build: impl FnOnce() -> R) -> R {
    struct Restore(Option<HandlerResolver>);
    impl Drop for Restore {
        fn drop(&mut self) {
            let prior = self.0.take();
            HANDLERS.with(|h| *h.borrow_mut() = prior);
        }
    }
    let _restore = Restore(HANDLERS.with(|h| h.borrow_mut().replace(resolve)));
    build()
}

/// The handler for `id` under the installed resolver; `None` outside
/// [`with_handlers`] or for an id it doesn't know.
fn resolve_handler(id: &str, payload: Option<&[Control]>) -> Option<HandlerFn> {
    let resolve = HANDLERS.with(|h| h.borrow().clone())?;
    resolve(id, payload)
}

thread_local! {
    static ICON_CHOICES: std::cell::RefCell<Vec<IconChoice>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// The icons an icon prop's preview control offers. The framework ships
/// no icon pack, so whoever renders the previews (the docs app) registers
/// a set at startup; until then an icon prop's picker is empty. The first
/// one is the type's [`PropControl::example`].
pub fn set_icon_choices(choices: Vec<IconChoice>) {
    ICON_CHOICES.with(|c| *c.borrow_mut() = choices);
}

fn icon_choice(find: impl Fn(&IconChoice) -> bool) -> Option<IconChoice> {
    ICON_CHOICES.with(|c| c.borrow().iter().copied().find(|choice| find(choice)))
}

/// A choice over the [`set_icon_choices`] icons. An icon that isn't one of
/// them (an app's own glyph) shows as no selection.
impl PropControl for runtime_shared::IconData {
    fn control() -> Control {
        Control::Choice(ICON_CHOICES.with(|c| c.borrow().iter().map(|choice| choice.name.to_string()).collect()))
    }
    fn to_value(&self) -> ControlValue {
        ControlValue::Choice(icon_choice(|c| c.icon == *self).map(|c| c.name.to_string()).unwrap_or_default())
    }
    fn from_value(value: &ControlValue) -> Option<Self> {
        let ControlValue::Choice(key) = value else { return None };
        icon_choice(|c| c.name == key).map(|c| c.icon)
    }
    fn example() -> Option<Self> {
        ICON_CHOICES.with(|c| c.borrow().first().map(|choice| choice.icon))
    }
    fn code(&self) -> Option<String> {
        icon_choice(|c| c.icon == *self).map(|c| c.code.to_string())
    }
}

/// The framework's own unit enums that appear as props: a choice over
/// every variant, keyed by its name.
/// A choice per variant for the framework's own unit enums: each entry
/// is the enum's defining path, then where an author imports it from.
macro_rules! unit_enum_controls {
    ($($path:path => $import:literal { $($variant:ident),* $(,)? }),* $(,)?) => {$(
        impl PropControl for $path {
            fn control() -> Control {
                Control::Choice(vec![$(stringify!($variant).to_string()),*])
            }
            fn to_value(&self) -> ControlValue {
                ControlValue::Choice(match self {
                    $(Self::$variant => stringify!($variant),)*
                }.to_string())
            }
            fn from_value(value: &ControlValue) -> Option<Self> {
                let ControlValue::Choice(key) = value else { return None };
                match key.as_str() {
                    $(stringify!($variant) => Some(Self::$variant),)*
                    _ => None,
                }
            }
            /// The import's last segment is the name the code spells.
            fn code(&self) -> Option<String> {
                let name = $import.rsplit("::").next().unwrap_or($import);
                Some(match self {
                    $(Self::$variant => format!("{name}::{}", stringify!($variant)),)*
                })
            }
            fn imports(_: &ControlValue) -> Vec<String> {
                vec![$import.to_string()]
            }
        }
    )*};
}
unit_enum_controls!(
    runtime_shared::TextAlign => "runtime_core::TextAlign" { Left, Right, Center, Justify },
    runtime_shared::TextTransform => "runtime_core::TextTransform" { None, Uppercase, Lowercase, Capitalize },
    runtime_shared::FontWeight => "runtime_core::FontWeight" {
        Thin, ExtraLight, Light, Normal, Medium, SemiBold, Bold, ExtraBold, Black,
    },
    // Where an anchored overlay (Tooltip, Popover, HoverCard) sits against
    // its trigger.
    runtime_shared::primitives::portal::ElementSide => "runtime_core::primitives::portal::ElementSide" {
        Above, Below, Start, End,
    },
    runtime_shared::primitives::portal::ElementAlign => "runtime_core::primitives::portal::ElementAlign" {
        Start, Center, End,
    },
);

/// The [`Control::Choice`] a [`VariantEnum`] gets when it has no
/// [`PropControl`] impl of its own: its built-in values, keyed by
/// `as_variant_str`.
fn variant_choice<E: VariantEnum>() -> Control {
    Control::Choice(E::all_variants().iter().map(|v| v.as_variant_str().to_string()).collect())
}

fn variant_to_value<E: VariantEnum>(value: &E) -> ControlValue {
    ControlValue::Choice(value.as_variant_str().to_string())
}

/// `ButtonVariant::Filled`: an axis value's const is the PascalCase of its
/// key (the `component_styles!` / `stylesheet!` naming), on the type's
/// last path segment.
fn variant_code<E: VariantEnum>(value: &E) -> Option<String> {
    let full = std::any::type_name::<E>();
    let ty = full.split('<').next().unwrap_or(full).rsplit("::").next().unwrap_or(full);
    let mut konst = String::new();
    let mut upper = true;
    for c in value.as_variant_str().chars() {
        if c == '_' {
            upper = true;
        } else if upper {
            konst.extend(c.to_uppercase());
            upper = false;
        } else {
            konst.push(c);
        }
    }
    Some(format!("{ty}::{konst}"))
}

/// An axis value's type, by its defining path — what [`variant_code`]'s
/// `Type::Const` spelling needs in scope.
fn variant_imports<E: VariantEnum>(_: &ControlValue) -> Vec<String> {
    let full = std::any::type_name::<E>();
    vec![full.split('<').next().unwrap_or(full).to_string()]
}

fn variant_from_value<E: VariantEnum>(value: &ControlValue) -> Option<E> {
    let ControlValue::Choice(key) = value else { return None };
    E::all_variants().iter().copied().find(|v| v.as_variant_str() == key)
}

// =============================================================================
// Fields and previews
// =============================================================================

/// One controllable field of a props struct `P`.
pub struct PreviewField<P> {
    /// The field's name.
    pub name: &'static str,
    /// The field's declared type, as written (`Reactive<String>`), for the
    /// docs page's labels.
    pub type_name: &'static str,
    /// How it is edited.
    pub control: Control,
    /// Whether this is the component's children slot (shown as a child
    /// block, not a prop, in the Usage snippet).
    pub children: bool,
    get: Box<dyn Fn(&P) -> ControlValue>,
    set: Box<dyn Fn(&mut P, &ControlValue)>,
    /// Fill the field with content or bind it to state ([`Fill`]).
    fill: Box<dyn Fn(&mut P, &Fill)>,
    /// New state for this field's value type, if it holds state.
    new_state: fn(&ControlValue) -> Option<State>,
    follows: Follows,
    code: Box<dyn Fn(&ControlValue) -> Option<String>>,
    imports: fn(&ControlValue) -> Vec<String>,
}

/// The id of a named handler, optional or not.
fn handler_id(value: &ControlValue) -> Option<&str> {
    match value {
        ControlValue::HandlerId(id) => Some(id),
        ControlValue::Optional(Some(inner)) => handler_id(inner),
        _ => None,
    }
}

impl<P: 'static> PreviewField<P> {
    /// A field edited through `adapter` — the `#[props]` / `#[component]`
    /// emission obtains the adapter from [`__probe`].
    pub fn new<T: 'static>(
        name: &'static str,
        type_name: &'static str,
        adapter: Adapter<T>,
        field: fn(&mut P) -> &mut T,
        field_ref: fn(&P) -> &T,
    ) -> Self {
        let Adapter { control, to_value, from_value, code, from_region, from_bound, new_state, from_anchor, handler, follows } =
            adapter;
        let control = control();
        let fill = Box::new(move |p: &mut P, fill: &Fill| {
            let value = match fill {
                Fill::Region(build) => from_region(build.clone()),
                Fill::Bound(state) => from_bound(state),
                Fill::Anchor(target) => from_anchor(target.clone()),
            };
            if let Some(value) = value {
                *field(p) = value;
            }
        });
        PreviewField {
            name,
            type_name,
            control,
            children: false,
            get: Box::new(move |p| to_value(field_ref(p))),
            set: Box::new(move |p, v| {
                if let (Some(handler), Some(id)) = (handler, handler_id(v)) {
                    *field(p) = handler(id);
                } else if let Some(value) = from_value(v) {
                    *field(p) = value;
                }
            }),
            fill,
            new_state,
            follows: follows(),
            code: Box::new(code),
            imports: |_| Vec::new(),
        }
    }

    /// What [`Preview::imports`] reports for this field — the macros pass
    /// the field type's [`PropControl::imports`], picked by the same
    /// dispatch as its adapter.
    pub fn with_imports(mut self, imports: fn(&ControlValue) -> Vec<String>) -> Self {
        self.imports = imports;
        self
    }

    /// A component's children, edited as the text of one `text` child.
    pub fn children(name: &'static str, field: fn(&mut P) -> &mut Vec<Element>, placeholder: &'static str) -> Self {
        PreviewField {
            name,
            type_name: "Vec<Element>",
            control: Control::Text,
            children: true,
            get: Box::new(move |_| ControlValue::Text(placeholder.to_string())),
            set: Box::new(move |p, v| {
                if let ControlValue::Text(s) = v {
                    *field(p) = vec![crate::builders::text().content(s.clone()).build()];
                }
            }),
            // The children are a region too: one built element.
            fill: Box::new(move |p, fill| {
                if let Fill::Region(build) = fill {
                    *field(p) = vec![build()];
                }
            }),
            new_state: |_| None,
            follows: Follows::Never,
            code: Box::new(|v| match v {
                ControlValue::Text(s) => Some(format!("text {{ {s:?} }}")),
                _ => None,
            }),
            imports: |_| Vec::new(),
        }
    }
}

impl<P: 'static> PreviewField<P> {
    /// A children slot its `#[prop(example)]` fixes: the docs preview
    /// renders the example and shows it as written, so the slot has no
    /// editor (a value set on it is ignored), but a design model still
    /// fills it with its own children ([`Fill::Region`]). Its control is
    /// [`Control::Element`], which tells it apart from an editable
    /// children slot ([`FieldSpec::fixed_children`]).
    pub fn fixed_children(name: &'static str, field: fn(&mut P) -> &mut Vec<Element>) -> Self {
        PreviewField {
            name,
            type_name: "Vec<Element>",
            control: Control::Element { lazy: false },
            children: true,
            get: Box::new(|_| ControlValue::Text(String::new())),
            set: Box::new(|_, _| {}),
            fill: Box::new(move |p, fill| {
                if let Fill::Region(build) = fill {
                    *field(p) = vec![build()];
                }
            }),
            new_state: |_| None,
            follows: Follows::Never,
            code: Box::new(|_| None),
            imports: |_| Vec::new(),
        }
    }
}

/// A `#[prop(example = …)]` as written: the field it sets and its source.
/// For a field with no control, this is how the Usage snippet spells the
/// value the preview shows (see [`Preview::fixed`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PreviewExample {
    pub name: &'static str,
    /// The example expression, formatted.
    pub code: &'static str,
    /// Whether the field is the children slot.
    pub children: bool,
}

/// A children slot's example: one element (a `ui!` block, fragments
/// included) or the list itself. What the emission converts a children
/// `#[prop(example = …)]` through.
pub trait IntoPreviewChildren {
    fn into_preview_children(self) -> Vec<Element>;
}

impl IntoPreviewChildren for Element {
    fn into_preview_children(self) -> Vec<Element> {
        vec![self]
    }
}

impl IntoPreviewChildren for Vec<Element> {
    fn into_preview_children(self) -> Vec<Element> {
        self
    }
}

/// What `#[props]` and inline-props `#[component]` implement for a props
/// struct when previews are on.
pub trait PreviewProps: BuildElement + 'static {
    /// One entry per field that has a control, in declaration order.
    fn preview_fields() -> Vec<PreviewField<Self>>;
    /// The props the preview starts from: [`BuildElement::defaults`] with
    /// every `#[prop(example = …)]` applied.
    fn preview_base() -> Self {
        Self::defaults()
    }
    /// Every `#[prop(example = …)]`, in declaration order.
    fn preview_examples() -> &'static [PreviewExample] {
        &[]
    }
}

/// `preview`'s controls as the catalog records them: a JSON array with one
/// object per field, `{name, type, control, initial, default, children}`.
/// Builds the preview in a world of its own, since reading the initial
/// values mints the signals a signal-typed default holds.
///
/// What `#[component]` registers as its `PreviewControlsEntry` in a
/// `previews` build, so a design model validates prop values against a
/// component's own types without linking it.
#[cfg(feature = "previews")]
pub fn controls_json(preview: fn() -> Preview) -> String {
    let fields = crate::glue::__with_fresh_world(|| {
        preview()
            .fields
            .iter()
            .map(|f| {
                serde_json::json!({
                    "name": f.name,
                    "type": f.type_name,
                    "control": f.control,
                    "initial": f.initial,
                    "default": f.default,
                    "children": f.children,
                })
            })
            .collect::<Vec<_>>()
    });
    serde_json::Value::Array(fields).to_string()
}

/// A component's preview function, registered by `#[component]` in a
/// `design-live` build (a `previews` build too, beside its catalog
/// `PreviewEntry`): how a native process (a design model's preview host, a
/// live design in an app) builds any linked component from data by its
/// `(module_path, name)`. The docs app reaches previews by their exported symbols
/// instead, because inventory registrations are pruned from a wasm bundle.
#[derive(Debug)]
pub struct PreviewFn {
    /// `module_path!()` of the component.
    pub module_path: &'static str,
    /// The component's name, as its catalog entry records it.
    pub name: &'static str,
    /// Its preview ([`Preview::of`] or [`Preview::uncontrolled`]).
    pub preview: fn() -> Preview,
}

::inventory::collect!(PreviewFn);

/// A native host builds a sheet in the preview's world so theme reads
/// resolve against the selected theme. Catalog metadata alone has no factory.
#[cfg(feature = "previews")]
pub struct PreviewSheet {
    pub module_path: &'static str,
    pub name: &'static str,
    pub build: fn() -> crate::style_attach::StyleProp,
}

#[cfg(feature = "previews")]
::inventory::collect!(PreviewSheet);

/// The registry `#[component]` submits its [`PreviewFn`] to.
#[doc(hidden)]
pub use ::inventory as __inventory;

/// Register a component's [`PreviewFn`] where [`preview_fns`] finds it:
/// natively an `inventory` submission; on wasm32, where a bundle drops
/// those, an exported function returning it, named `$sym`, the module the
/// component is declared in, `::`, `$name`. `idealyst build/dev --web`
/// reads those exports and installs them with the app's component table
/// ([`install_table`]). `runtime-macros` mints `$sym`
/// (`__idealyst_table_preview__<hash>__`).
#[macro_export]
#[doc(hidden)]
macro_rules! __preview_fn_entry {
    ($sym:literal $name:literal, $preview:ident) => {
        const _: () = {
            #[cfg(not(target_arch = "wasm32"))]
            $crate::previews::__inventory::submit! {
                $crate::previews::PreviewFn { module_path: ::core::module_path!(), name: $name, preview: $preview }
            }
            #[cfg(target_arch = "wasm32")]
            static __ENTRY: $crate::previews::PreviewFn =
                $crate::previews::PreviewFn { module_path: ::core::module_path!(), name: $name, preview: $preview };
            /// A preview registration export: the generated table names it.
            #[cfg(target_arch = "wasm32")]
            #[doc(hidden)]
            #[unsafe(export_name = ::core::concat!($sym, ::core::module_path!(), "::", $name))]
            pub fn __idealyst_table_export() -> &'static $crate::previews::PreviewFn {
                &__ENTRY
            }
        };
    };
}

// `#[macro_export]` puts it at the crate root; the emission names it here.
#[doc(hidden)]
pub use crate::__preview_fn_entry;

#[cfg(target_arch = "wasm32")]
std::thread_local! {
    static TABLE: std::cell::RefCell<Vec<&'static PreviewFn>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Install the previews a wasm32 app links: what each preview registration
/// export returned. `idealyst::entry!` calls it from the table the web
/// build writes; a host booting without `entry!` (a test) calls it itself.
/// Replaces any table installed before.
#[cfg(target_arch = "wasm32")]
pub fn install_table(previews: &[&'static PreviewFn]) {
    TABLE.with(|t| *t.borrow_mut() = previews.to_vec());
}

/// Every linked component's [`PreviewFn`]. On wasm32, the installed table's
/// ([`install_table`]): empty until one is.
pub fn preview_fns() -> impl Iterator<Item = &'static PreviewFn> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        ::inventory::iter::<PreviewFn>.into_iter()
    }
    #[cfg(target_arch = "wasm32")]
    {
        TABLE.with(|t| t.borrow().clone()).into_iter()
    }
}

/// The preview function of the component `name` declared in `module_path`.
pub fn preview_fn(module_path: &str, name: &str) -> Option<fn() -> Preview> {
    preview_fns().find(|p| p.module_path == module_path && p.name == name).map(|p| p.preview)
}

/// What [`Preview::render_filled`] puts in a field beyond its control's
/// value.
#[derive(Clone)]
pub enum Fill {
    /// Content for a region: the builder that makes it (called once for an
    /// `Element`, on each mount for a lazy `Slot`).
    Region(Rc<dyn Fn() -> Element>),
    /// State the field binds to, of the field's value type
    /// ([`Preview::new_state`] makes one). A two-way prop gets its signal,
    /// a read-only or reactive prop follows it.
    Bound(State),
    /// The node an anchored overlay opens against: a design model's
    /// trigger node, so the menu or popover it renders open sits beside
    /// it. Taken by a [`Control::Anchor`] field (or an optional one).
    Anchor(AnchorTarget),
}

/// A control as the docs app sees it: no props type attached.
#[derive(Clone, Debug, PartialEq)]
pub struct FieldSpec {
    pub name: &'static str,
    /// The field's declared type, as written.
    pub type_name: &'static str,
    pub control: Control,
    /// The value the preview starts from (`#[prop(example)]` applied).
    pub initial: ControlValue,
    /// The value the component gets when the call site leaves the prop
    /// out — a Usage snippet omits props still at it.
    pub default: ControlValue,
    /// Whether this is the children slot.
    pub children: bool,
}

impl FieldSpec {
    /// A children slot fixed by its example: filled by a design model,
    /// never edited ([`PreviewField::fixed_children`]).
    pub fn fixed_children(&self) -> bool {
        self.children && matches!(self.control, Control::Element { .. })
    }
}

/// A component's preview: its controls, and a renderer that builds the
/// component from one value per control.
#[derive(Clone)]
pub struct Preview {
    pub fields: Vec<FieldSpec>,
    /// The examples set on fields without a control: shown as given, so
    /// the Usage snippet spells them as written.
    pub fixed: Vec<PreviewExample>,
    render: Rc<dyn Fn(&[ControlValue]) -> Element>,
    render_filled: Rc<dyn Fn(&[ControlValue], &[(usize, Fill)]) -> Element>,
    code: Rc<dyn Fn(usize, &ControlValue) -> Option<String>>,
    imports: Rc<dyn Fn(usize, &ControlValue) -> Vec<String>>,
    new_state: Rc<dyn Fn(usize, &ControlValue) -> Option<State>>,
    follows: Rc<[Follows]>,
}

impl Preview {
    /// The preview of a component whose props implement [`PreviewProps`].
    /// Reads the initial values, so it must run in a reactive scope (a
    /// signal-typed default mints its signal there).
    pub fn of<P: PreviewProps>() -> Self {
        let base = P::preview_base();
        let defaults = P::defaults();
        let fields: Rc<Vec<PreviewField<P>>> = Rc::new(P::preview_fields());
        let specs = fields
            .iter()
            .map(|f| FieldSpec {
                name: f.name,
                type_name: f.type_name,
                control: f.control.clone(),
                initial: (f.get)(&base),
                default: (f.get)(&defaults),
                children: f.children,
            })
            .collect::<Vec<FieldSpec>>();
        drop((base, defaults));
        let fixed = P::preview_examples()
            .iter()
            .filter(|e| !specs.iter().any(|f| f.name == e.name && !f.fixed_children()))
            .copied()
            .collect();
        let render_fields = fields.clone();
        let fill_fields = fields.clone();
        let import_fields = fields.clone();
        let state_fields = fields.clone();
        let follows = fields.iter().map(|f| f.follows).collect();
        Preview {
            follows,
            fields: specs,
            fixed,
            render: Rc::new(move |values| {
                let mut props = P::preview_base();
                for (field, value) in render_fields.iter().zip(values) {
                    (field.set)(&mut props, value);
                }
                props.build()
            }),
            render_filled: Rc::new(move |values, fills| {
                let mut props = P::preview_base();
                for (field, value) in fill_fields.iter().zip(values) {
                    (field.set)(&mut props, value);
                }
                for (index, fill) in fills {
                    if let Some(field) = fill_fields.get(*index) {
                        (field.fill)(&mut props, fill);
                    }
                }
                props.build()
            }),
            code: Rc::new(move |index, value| fields.get(index).and_then(|f| (f.code)(value))),
            imports: Rc::new(move |index, value| import_fields.get(index).map_or_else(Vec::new, |f| (f.imports)(value))),
            new_state: Rc::new(move |index, value| state_fields.get(index).and_then(|f| (f.new_state)(value))),
        }
    }

    /// The preview of a component without [`PreviewProps`] (a hand-written
    /// props struct): no controls, rendered from its defaults.
    pub fn uncontrolled<P: BuildElement + 'static>() -> Self {
        Preview {
            fields: Vec::new(),
            fixed: Vec::new(),
            render: Rc::new(|_| P::defaults().build()),
            render_filled: Rc::new(|_, _| P::defaults().build()),
            code: Rc::new(|_, _| None),
            imports: Rc::new(|_, _| Vec::new()),
            new_state: Rc::new(|_, _| None),
            follows: Rc::from([]),
        }
    }

    /// Run `setup` before every build of the component, in the scope the
    /// preview is rendered in. This is where a component that reads
    /// context or fetches data gets stand-ins: `provide` a demo value,
    /// register canned server replies. `#[component(preview_setup = …)]`
    /// emits the call.
    ///
    /// It runs per render rather than once because a provision lives only
    /// as long as the scope that made it, and the docs rebuild the
    /// component in a fresh scope each time a control changes.
    pub fn with_setup(mut self, setup: impl Fn() + 'static) -> Self {
        let setup = Rc::new(setup);
        let render = self.render;
        let before = setup.clone();
        self.render = Rc::new(move |values| {
            before();
            render(values)
        });
        let render_filled = self.render_filled;
        self.render_filled = Rc::new(move |values, fills| {
            setup();
            render_filled(values, fills)
        });
        self
    }

    /// The initial value of every control, in order.
    pub fn initial_values(&self) -> Vec<ControlValue> {
        self.fields.iter().map(|f| f.initial.clone()).collect()
    }

    /// Build the component with `values`, one per entry of
    /// [`fields`](Self::fields). Missing trailing values keep the
    /// component's starting props.
    pub fn render(&self, values: &[ControlValue]) -> Element {
        (self.render)(values)
    }

    /// [`render`](Self::render), with some fields filled: each
    /// `(index, fill)` puts content in a region ([`Fill::Region`]: a
    /// [`Control::Element`] field, an optional one, or the children) or
    /// binds a field to state ([`Fill::Bound`]), or anchors an overlay to
    /// a node ([`Fill::Anchor`]). What a design model's preview host
    /// renders a node with: its child nodes as the regions, its `read` /
    /// `bind` props as the model's state, an overlay's trigger as its
    /// anchor. A fill a field can't take is ignored.
    pub fn render_filled(&self, values: &[ControlValue], fills: &[(usize, Fill)]) -> Element {
        (self.render_filled)(values, fills)
    }

    /// New state holding `value`, of the value type field `index` binds
    /// to: a design model's state, made from the first field bound to it
    /// and then passed to every bound field as [`Fill::Bound`]. A value
    /// written to it later ([`State::write_value`]) reaches the built
    /// component. `None` for a field that holds no state (a
    /// `#[prop(static)]` one), or a value the field can't hold.
    pub fn new_state(&self, index: usize, value: &ControlValue) -> Option<State> {
        (self.new_state)(index, value)
    }

    /// Whether field `index`, bound to [`new_state`](Self::new_state), takes
    /// later values without a rebuild.
    pub fn follows(&self, index: usize) -> Follows {
        self.follows.get(index).copied().unwrap_or(Follows::Never)
    }

    /// `value` for field `index` as `ui!` code (see [`PropControl::code`]),
    /// or `None` when its type can't spell it.
    pub fn code(&self, index: usize, value: &ControlValue) -> Option<String> {
        (self.code)(index, value)
    }

    /// The paths [`code`](Self::code)'s spelling of `value` for field
    /// `index` needs in scope (see [`PropControl::imports`]).
    pub fn imports(&self, index: usize, value: &ControlValue) -> Vec<String> {
        (self.imports)(index, value)
    }
}

// =============================================================================
// Dispatch the macros emit
// =============================================================================

/// The control functions for one field type, picked at compile time.
pub struct Adapter<T> {
    pub control: fn() -> Control,
    pub to_value: fn(&T) -> ControlValue,
    pub from_value: fn(&ControlValue) -> Option<T>,
    /// A control value as `ui!` code ([`PropControl::value_code`]).
    pub code: fn(&ControlValue) -> Option<String>,
    /// A region filled with content ([`PropControl::from_region`]).
    pub from_region: fn(Rc<dyn Fn() -> Element>) -> Option<T>,
    /// A prop bound to state ([`PropControl::from_bound`]).
    pub from_bound: fn(&State) -> Option<T>,
    /// New state for this field's value ([`PropControl::new_state`]).
    pub new_state: fn(&ControlValue) -> Option<State>,
    /// A field anchored to a node ([`PropControl::from_anchor`]).
    pub from_anchor: fn(AnchorTarget) -> Option<T>,
    /// A named handler given the callback's values ([`HandlerProp`]);
    /// `None` for a field that isn't such a callback.
    pub handler: Option<fn(&str) -> T>,
    /// Whether the field follows its state ([`PropControl::follows`]).
    pub follows: fn() -> Follows,
}

impl<T> Adapter<T> {
    /// What the macros add from their `__handler` probe.
    pub fn with_handler(mut self, handler: Option<fn(&str) -> T>) -> Self {
        self.handler = handler;
        self
    }
}

/// Compile-time choice of how a field type is edited, by autoref
/// specialization. A trait bound can't say "the first of these that
/// applies", so the choice is made by method resolution per concrete
/// type, and a type with no control is never a compile error.
///
/// The macros emit `(&&&&Probe::<Ty>::new()).__adapter()` with every
/// `Via*` trait in scope. Method lookup walks the receiver's autoderef
/// steps (`&&&&Probe`, `&&&Probe`, `&&Probe`, `&Probe`) and at each step
/// takes a method whose `&self` type is exactly that receiver, skipping
/// impls whose bounds fail. So the impl on `&&&Probe` (`&self` =
/// `&&&&Probe`) is tried first and the one on `Probe` last:
/// [`PropControl`], then `Reactive<E>` of a [`VariantEnum`], then a bare
/// `VariantEnum`, then nothing. The props probe is the same two levels
/// deep: `(&&PropsProbe::<P>::new()).__preview()`.
///
/// Keep the receiver depth and the impl depths in step: one `&` too few
/// lets a fallback's `&self` match first and shadow every level above it.
#[doc(hidden)]
pub mod __probe {
    use super::*;

    pub struct Probe<T>(PhantomData<T>);

    impl<T> Probe<T> {
        #[allow(clippy::new_without_default)]
        pub fn new() -> Self {
            Probe(PhantomData)
        }
    }

    pub trait ViaPropControl<T> {
        fn __adapter(&self) -> Option<Adapter<T>>;
        /// The field type's imports ([`PropControl::imports`]); resolved
        /// by the same autoref levels as `__adapter`.
        fn __imports(&self) -> fn(&ControlValue) -> Vec<String> {
            |_| Vec::new()
        }
    }
    impl<T: PropControl> ViaPropControl<T> for &&&Probe<T> {
        fn __adapter(&self) -> Option<Adapter<T>> {
            Some(Adapter {
                control: T::control,
                to_value: T::to_value,
                from_value: T::from_value,
                code: T::value_code,
                from_region: T::from_region,
                from_bound: T::from_bound,
                new_state: T::new_state,
                from_anchor: T::from_anchor,
                handler: None,
                follows: T::follows,
            })
        }
        fn __imports(&self) -> fn(&ControlValue) -> Vec<String> {
            T::imports
        }
    }

    pub trait ViaReactiveVariant<T> {
        fn __adapter(&self) -> Option<Adapter<T>>;
        fn __imports(&self) -> fn(&ControlValue) -> Vec<String> {
            |_| Vec::new()
        }
    }
    impl<E: VariantEnum> ViaReactiveVariant<Reactive<E>> for &&Probe<Reactive<E>> {
        fn __adapter(&self) -> Option<Adapter<Reactive<E>>> {
            Some(Adapter {
                control: variant_choice::<E>,
                to_value: |r| variant_to_value(&r.get_untracked()),
                from_value: |v| variant_from_value::<E>(v).map(Reactive::Static),
                code: |v| variant_code(&variant_from_value::<E>(v)?),
                from_region: |_| None,
                from_bound: |state| state.reader::<E>().map(Reactive::Dynamic),
                new_state: |v| State::following(v, variant_from_value::<E>, variant_to_value::<E>),
                from_anchor: |_| None,
                handler: None,
                follows: || Follows::Always,
            })
        }
        fn __imports(&self) -> fn(&ControlValue) -> Vec<String> {
            variant_imports::<E>
        }
    }

    pub trait ViaVariant<T> {
        fn __adapter(&self) -> Option<Adapter<T>>;
        fn __imports(&self) -> fn(&ControlValue) -> Vec<String> {
            |_| Vec::new()
        }
    }
    impl<E: VariantEnum> ViaVariant<E> for &Probe<E> {
        fn __adapter(&self) -> Option<Adapter<E>> {
            Some(Adapter {
                control: variant_choice::<E>,
                to_value: variant_to_value,
                from_value: variant_from_value,
                code: |v| variant_code(&variant_from_value::<E>(v)?),
                from_region: |_| None,
                from_bound: |_| None,
                new_state: |_| None,
                from_anchor: |_| None,
                handler: None,
                follows: || Follows::Never,
            })
        }
        fn __imports(&self) -> fn(&ControlValue) -> Vec<String> {
            variant_imports::<E>
        }
    }

    pub trait ViaNone<T> {
        fn __adapter(&self) -> Option<Adapter<T>>;
        fn __imports(&self) -> fn(&ControlValue) -> Vec<String> {
            |_| Vec::new()
        }
    }
    impl<T> ViaNone<T> for Probe<T> {
        fn __adapter(&self) -> Option<Adapter<T>> {
            None
        }
    }

    /// The same specialization for a callback's values, called as
    /// `(&&&Probe::<Ty>::new()).__handler()`: [`HandlerProp`], then
    /// [`VariantHandlerProp`], then nothing.
    pub trait ViaHandler<T> {
        fn __handler(&self) -> Option<fn(&str) -> T>;
    }
    impl<H: HandlerProp> ViaHandler<H> for &&Probe<H> {
        fn __handler(&self) -> Option<fn(&str) -> H> {
            Some(H::from_handler_id)
        }
    }

    pub trait ViaVariantHandler<T> {
        fn __handler(&self) -> Option<fn(&str) -> T>;
    }
    impl<H: VariantHandlerProp> ViaVariantHandler<H> for &Probe<H> {
        fn __handler(&self) -> Option<fn(&str) -> H> {
            Some(H::from_handler_id)
        }
    }

    pub trait ViaNoHandler<T> {
        fn __handler(&self) -> Option<fn(&str) -> T>;
    }
    impl<T> ViaNoHandler<T> for Probe<T> {
        fn __handler(&self) -> Option<fn(&str) -> T> {
            None
        }
    }

    /// Same specialization for the whole props type, called as
    /// `(&&PropsProbe::<P>::new()).__preview()`: [`Preview::of`] when the
    /// macros implemented [`PreviewProps`], [`Preview::uncontrolled`]
    /// otherwise.
    pub struct PropsProbe<P>(PhantomData<P>);

    impl<P> PropsProbe<P> {
        #[allow(clippy::new_without_default)]
        pub fn new() -> Self {
            PropsProbe(PhantomData)
        }
    }

    pub trait ViaPreviewProps {
        fn __preview(&self) -> Preview;
    }
    impl<P: PreviewProps> ViaPreviewProps for &PropsProbe<P> {
        fn __preview(&self) -> Preview {
            Preview::of::<P>()
        }
    }

    pub trait ViaBuildElement {
        fn __preview(&self) -> Preview;
    }
    impl<P: BuildElement + 'static> ViaBuildElement for PropsProbe<P> {
        fn __preview(&self) -> Preview {
            Preview::uncontrolled::<P>()
        }
    }
}
