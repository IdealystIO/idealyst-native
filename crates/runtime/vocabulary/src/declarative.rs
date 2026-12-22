//! The marker `#[component(declarative)]` checks a choice prop's type
//! against (docs/specs/3868-design-primitives.md D-18, §9.1).
//!
//! A declarative component's choice prop is written in its definition as
//! the type's keys. Those keys are only known when the type is enumerable:
//! a `#[derive(PropControl)]` enum (one key per variant) or a
//! `component_styles!` axis type (one key per axis value). Both implement
//! [`DeclarativeChoice`], in every build, and the gate the component macro
//! emits asks for it, so a prop typed with anything else fails to compile
//! with `choice_not_enumerable`'s message, at the prop's type.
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
