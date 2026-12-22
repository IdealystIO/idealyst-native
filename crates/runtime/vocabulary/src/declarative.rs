//! The markers `#[component(declarative)]` checks its types against
//! (docs/specs/3868-design-primitives.md D-18, §9.1).
//!
//! - [`DeclarativeChoice`]: a choice prop's type. A declarative component's
//!   choice prop is written in its definition as the type's keys, which
//!   are only known when the type is enumerable: a `#[derive(PropControl)]`
//!   enum (one key per variant) or a `component_styles!` axis type (one
//!   key per axis value). Both implement it, and a prop typed with
//!   anything else fails to compile with `choice_not_enumerable`'s
//!   message, at the prop's type.
//! - [`DeclarativeSheets`]: a styles type a style binding names. A
//!   `component_styles!` implements it when every slot's rules are data,
//!   and a binding to one that isn't fails with `sheet_not_data`'s
//!   message.
//!
//! Always on, unlike `previews`: the gate runs in every build that
//! compiles a `#[component(declarative)]`, not only design-live ones.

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
