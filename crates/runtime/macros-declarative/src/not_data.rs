//! Primitive props the model has no form for (§3.2's X column, §3.6).
//!
//! The framework manifest (`design-manifest`) decides which catalog props
//! are not data and why, from the catalog's type strings. The macro can't
//! read that manifest: building it links the runtime, far too much for a
//! proc macro, and the catalog's primitive table is an `inventory`
//! registry, which a proc-macro dylib can't rely on seeing. So the
//! decisions are copied into [`NOT_DATA`], and
//! `tests::not_data_table_matches_the_manifest` fails when the two
//! disagree, so a prop the framework adds gets a decision here before the
//! macro lets it through.
//!
//! The common `ref` prop (`bind = r` in `ui!`) is not listed: the node
//! walk refuses `bind` on every primitive. Primitives the model refuses
//! entirely are in [`REFUSED_PRIMITIVES`].

use crate::ReasonKind;
use ReasonKind::*;

/// `(primitive, prop, kind, message)` for every primitive prop the
/// manifest marks not data, except `ref`.
pub const NOT_DATA: &[(&str, &str, ReasonKind, &str)] = &[
    ("view", "on_touch", EventReturnsValue, "a handler that returns a value, which an action can't answer"),
    ("view", "on_wheel", EventReturnsValue, "a handler that returns a value, which an action can't answer"),
    ("view", "on_file_drop", EventReturnsValue, "a handler that returns a value, which an action can't answer"),
    ("view", "on_key_down", EventReturnsValue, "a handler that returns a value, which an action can't answer"),
    ("view", "on_key_up", EventReturnsValue, "a handler that returns a value, which an action can't answer"),
    ("view", "on_text", BorrowedEvent, "takes a borrowed event payload, which is not data"),
    ("view", "on_mount", Handle, "an element handle, which is not data"),
    ("text", "on_link", EventReturnsValue, "a handler that returns a `LinkAction`, which an action can't answer"),
    // Not a `text` prop in `ui!` at all (`styled_text(runs)` sets it), so
    // the walk never meets it; listed because the manifest marks it.
    ("text", "runs", CodeExpression, "a `TextRun` list, set through `styled_text(runs)`; the model has no form for styled runs yet"),
    ("link", "params", GenericType, "typed route params; the model names static params"),
    ("image", "asset", CodeExpression, "a static Rust asset item; the model names the asset path in `src`"),
    ("image", "srcset", CodeExpression, "a computed source set; the model names one image in `src`"),
    ("image", "bytes", CodeExpression, "encoded image bytes, which the model doesn't hold; it names an image in `src`"),
    ("image", "alt_reactive", CodeExpression, "a closure; the model binds `alt` instead"),
    ("text_input", "placeholder_reactive", CodeExpression, "the live twin of `placeholder`; the model sets `placeholder`"),
    ("text_input", "on_key_down", EventReturnsValue, "a handler that returns a value, which an action can't answer"),
    ("text_input", "on_paste", BorrowedEvent, "takes a borrowed event payload, which is not data"),
    ("text_area", "on_key_down", EventReturnsValue, "a handler that returns a value, which an action can't answer"),
    ("text_area", "on_paste", BorrowedEvent, "takes a borrowed event payload, which is not data"),
    ("activity_indicator", "size_reactive", CodeExpression, "a closure; the model binds `size` instead"),
    ("flat_list", "render", ClosureChild, "a row-render closure; the model's row template is the body tree"),
    ("flat_list", "key", GenericType, "a key closure over a generic item; the model gives a key expression"),
    ("flat_list", "size", GenericType, "a size closure over a generic item; the model gives a fixed row size"),
    ("overlay", "on_handle", Handle, "an element handle, which is not data"),
    ("anchored_overlay", "on_handle", Handle, "an element handle, which is not data"),
];

/// Tagged primitives a definition can't hold, with the reason.
pub const REFUSED_PRIMITIVES: &[(&str, ReasonKind, &str)] = &[
    ("graphics", Handle, "`graphics` hands out a native GPU surface, which is not data"),
    ("when", CodeExpression, "the closure form of `when`; write an `if` in the `ui!` body"),
];

/// Builtin primitives with no `ui!` tag, which a definition can't hold
/// because codegen couldn't write them back (§3.2).
pub const UNTAGGED_PRIMITIVES: &[&str] = &[
    "portal",
    "switch",
    "repeat",
    "lazy",
    "virtualizer",
    "virtual_grid",
    "swap_navigator",
    "stack_navigator",
    "navigator_outlet",
];

/// The kind and message for `primitive`'s prop `prop`, when it isn't data.
pub fn lookup(primitive: &str, prop: &str) -> Option<(ReasonKind, &'static str)> {
    NOT_DATA.iter().find(|(p, n, ..)| *p == primitive && *n == prop).map(|(_, _, k, m)| (*k, *m))
}

/// The kind and message when the model refuses `primitive` outright.
pub fn refused(primitive: &str) -> Option<(ReasonKind, &'static str)> {
    REFUSED_PRIMITIVES.iter().find(|(p, ..)| *p == primitive).map(|(_, k, m)| (*k, *m))
}
