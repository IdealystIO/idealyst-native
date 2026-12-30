//! The markers `#[component(declarative)]` checks its types against
//! (docs/specs/3868-design-primitives.md D-18, §9.1).
//!
//! - [`DeclarativeChoice`]: a choice prop's type. A declarative component's
//!   choice prop is written in its definition as the type's keys, which
//!   are only known when the type is enumerable: a `#[derive(PropControl)]`
//!   enum (one key per variant) or a `component_styles!` axis type (one
//!   key per axis value). Both implement it, as do the framework's own
//!   unit-only enums ([`FRAMEWORK_CHOICE_TYPES`]), and a prop typed with
//!   anything else fails to compile with `choice_not_enumerable`'s
//!   message, at the prop's type.
//! - [`DeclarativeSheets`]: a styles type a style binding names. A
//!   `component_styles!` implements it when every slot's rules are data,
//!   and a binding to one that isn't fails with `sheet_not_data`'s
//!   message.
//! - [`DeclarativeFn`]: a function a handler calls. `#[declarative_fn]`
//!   puts a [`MarkedFn`] constant in the module it adds beside the
//!   function, and a call to a function without one fails with
//!   `function_not_declarative`'s message, at the call.
//!
//! [`SharedStyles`] is what the macro keeps a component's `styles` prop in
//! when the body applies it inside `ui!`'s closures.
//!
//! Always on, unlike `previews`: the gate runs in every build that
//! compiles a `#[component(declarative)]`, not only design-live ones.

use runtime_shared::component_styles::SlotOverride;

/// A type whose values are a closed set of named keys, so a declarative
/// definition can write a value of it as one of those keys. Implemented by
/// `#[derive(PropControl)]` and by `component_styles!` for its axis types;
/// don't implement it by hand for a type no catalog can list the keys of.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not enumerable, so a declarative component can't take it as a choice prop (choice_not_enumerable)",
    label = "not a closed set of keys",
    note = "derive `PropControl` on a unit-only enum, or use a `component_styles!` axis type"
)]
pub trait DeclarativeChoice {}

macro_rules! framework_choices {
    ($($ty:ident = $path:path { $($variant:ident),+ $(; $open:tt)? })+) => {
        $(
            // Left out of a refusal's "types that implement it" list: the
            // fix for an app's enum is the derive the note names.
            #[diagnostic::do_not_recommend]
            impl DeclarativeChoice for $path {}
            // A new variant stops compiling here until it is listed. A
            // `#[non_exhaustive]` enum (`; ..`) can't be matched whole from
            // here; `mcp-catalog`'s test checks it against the manifest.
            const _: () = {
                use $path as Listed;
                #[allow(dead_code)]
                fn every_variant(v: Listed) {
                    match v {
                        $(Listed::$variant => (),)+
                        $(_ => { stringify!($open); })?
                    }
                }
            };
        )+

        /// The framework enums that are choice types, with their variants.
        /// The catalog lists their keys (`mcp_catalog::FRAMEWORK_CHOICES`).
        #[doc(hidden)]
        pub const FRAMEWORK_CHOICE_TYPES: &[(&str, &[&str])] =
            &[$((stringify!($ty), &[$(stringify!($variant)),+])),+];
    };
}

framework_choices! {
    Breakpoint = runtime_shared::breakpoint::Breakpoint { Xs, Sm, Md, Lg, Xl }
    ContentSensitivity = runtime_shared::primitives::text_input::ContentSensitivity { Auto, Sensitive, NotSensitive }
    ElementAlign = runtime_shared::primitives::portal::ElementAlign { Start, Center, End }
    ElementSide = runtime_shared::primitives::portal::ElementSide { Above, Below, Start, End }
    FetchPriority = runtime_shared::primitives::image::FetchPriority { Auto, High, Low }
    FontWeight = runtime_shared::style::FontWeight {
        Thin, ExtraLight, Light, Normal, Medium, SemiBold, Bold, ExtraBold, Black
    }
    ImageLoading = runtime_shared::primitives::image::ImageLoading { Eager, Lazy }
    KeyboardKind = runtime_shared::primitives::text_input::KeyboardKind {
        Default, Email, Phone, Number, Decimal, Url, SignedDecimal
    }
    LinkTarget = runtime_shared::primitives::link::LinkTarget { Auto, SameWindow, NewTab }
    PressActivation = runtime_shared::primitives::pressable::PressActivation { Release, Down }
    ReturnKey = runtime_shared::primitives::text_input::ReturnKey { Default, Next, Go, Done, Send, Search }
    Role = runtime_shared::accessibility::Role {
        Button, Link, Image, Text, Header, List, ListItem, Group, Separator, Table, Row, Cell, ColumnHeader,
        TextField, TextArea, Switch, Slider, Checkbox, RadioButton, RadioGroup, ComboBox, SearchField, Tab,
        TabList, TabPanel, NavigationLink, MenuItem, Menu, MenuBar, Toolbar, Navigation, Alert, Status,
        ProgressBar, Spinner, Dialog, AlertDialog, Drawer, Popover, Tooltip, Region; ..
    }
    TextAlign = runtime_shared::style::TextAlign { Left, Right, Center, Justify }
}

/// A `component_styles!` styles type whose every slot's rules are data
/// (literals and token reads), so a declarative definition can hold its
/// sheets (docs/specs/3868-design-primitives.md §9.1). Implemented by
/// `component_styles!` when its sheet lowering passes, in every build;
/// `#[component(declarative)]` requires it of each styles type its style
/// bindings name, so a declarative component on a sheet that isn't data
/// fails to compile at the binding. Don't implement it by hand.
#[diagnostic::on_unimplemented(
    message = "the sheets of `{Self}` are not all data, so a declarative component can't bind them (sheet_not_data)",
    label = "a styles type with rules that are code",
    note = "a declarative component's sheets hold literal values and token reads (`t.group.token()`); no `extend(…)` hooks, no computed values, and every axis has a `#[default]`"
)]
pub trait DeclarativeSheets {}

/// What a function a declarative handler calls must be: marked
/// `#[declarative_fn]` (docs/specs/3868-design-primitives.md §8.6).
///
/// A macro sees a call's path and not the function's attributes, so the
/// check goes through names: the marker adds a module of the function's
/// name holding [`MarkedFn`] as `__IDEALYST_DECLARATIVE_FN`, and
/// `#[component(declarative)]` reads that constant beside each function it
/// calls, with [`UnmarkedFn`] standing in where there is no such module.
#[diagnostic::on_unimplemented(
    message = "a declarative component calls a function that isn't marked `#[declarative_fn]` (function_not_declarative)",
    label = "not a `#[declarative_fn]`",
    note = "put `#[declarative_fn]` on the function, and import it by name or call it by path"
)]
pub trait DeclarativeFn {}

/// The constant `#[declarative_fn]` puts beside a function.
#[doc(hidden)]
#[derive(Clone, Copy)]
pub struct MarkedFn;

impl DeclarativeFn for MarkedFn {}

/// What the check reads for a function with no marker.
#[doc(hidden)]
#[derive(Clone, Copy)]
pub struct UnmarkedFn;

/// A component's per-instance overrides (`BadgeSlotStyles`), kept in the
/// component's scope so that any number of `ui!`'s closures can apply them.
/// `#[component(declarative)]` binds `styles` to one in a body with an
/// `if`, a `match` or a `for`; don't use it by hand.
#[doc(hidden)]
pub struct SharedStyles<S>(runtime_world::Stored<S>);

impl<S> Clone for SharedStyles<S> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<S> Copy for SharedStyles<S> {}

impl<S: 'static> SharedStyles<S> {
    /// Call it while the component builds, whose scope then owns the value.
    #[cfg_attr(debug_assertions, track_caller)]
    pub fn new(styles: S) -> Self {
        SharedStyles(runtime_world::stored(styles))
    }

    /// The override `pick` clones out of the kept value.
    pub fn slot(&self, pick: impl FnOnce(&S) -> Option<SlotOverride>) -> Option<SlotOverride> {
        self.0.read(pick)
    }
}
