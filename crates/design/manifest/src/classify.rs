//! Each catalog prop's model kind and data mark (§3.2).
//!
//! The catalog's primitive table types props as Rust type strings, which
//! is all it has. This module reads a [`PropKind`] and a [`Data`] mark off
//! each string; a few props whose meaning in the model differs from their
//! Rust type (an image `src` is an image, a link `route` is a route id)
//! are matched by primitive and prop first. A type string matched by
//! neither returns `None`, and `every_catalog_prop_is_classified` fails,
//! so a new catalog prop gets a decision before it reaches the model.

use crate::{Data, PropKind, Reason};

fn no(reason: Reason, message: &str) -> Data {
    Data::No { reason, message: message.to_string() }
}

fn event(args: Vec<PropKind>) -> PropKind {
    PropKind::Event { args }
}

const NUMBER: PropKind = PropKind::Number { integer: false };
const INTEGER: PropKind = PropKind::Number { integer: true };

/// The model kind and data mark of `primitive`'s prop `prop`, typed `ty`
/// in the catalog. `None` when nothing classifies it.
pub fn classify(primitive: &str, prop: &str, ty: &str) -> Option<(PropKind, Data)> {
    if let Some(found) = by_primitive(primitive, prop) {
        return Some(found);
    }
    by_type(ty)
}

/// Props whose model meaning isn't their Rust type's.
fn by_primitive(primitive: &str, prop: &str) -> Option<(PropKind, Data)> {
    use Reason::*;
    Some(match (primitive, prop) {
        ("image", "src") => (PropKind::Image, Data::Yes),
        ("image", "asset") => (
            PropKind::Opaque,
            no(CodeExpression, "a static Rust asset item; the model names the asset path in `src`"),
        ),
        // `ImageLoadEvent { width, height }`, passed by reference: the
        // model's event carries the two numbers.
        ("image", "on_load") => (event(vec![NUMBER, NUMBER]), Data::Yes),
        ("image", "srcset") => (
            PropKind::Opaque,
            no(CodeExpression, "a computed source set; the model names one image in `src`"),
        ),
        ("image", "bytes") => (
            PropKind::Opaque,
            no(CodeExpression, "encoded image bytes, which the model doesn't hold; it names an image in `src`"),
        ),
        // `alt` takes a live source too; this is its closure-only twin.
        ("image", "alt_reactive") => (PropKind::Opaque, no(CodeExpression, "a closure; the model binds `alt` instead")),
        ("text_input", "placeholder_reactive") => {
            (PropKind::Opaque, no(CodeExpression, "the live twin of `placeholder`; the model sets `placeholder`"))
        }
        // `text(runs = …)` (the `styled_text(runs)` constructor): the
        // model has no form for a list of `TextRun` records yet (#3920).
        ("text", "runs") => (
            PropKind::Opaque,
            no(CodeExpression, "a `TextRun` list (`text(runs = …)`); the model has no form for styled runs yet (#3920)"),
        ),
        // `ImageSize`, written as a `(width, height)` pair.
        ("image", "intrinsic_size") => (PropKind::Tuple { items: vec![NUMBER, NUMBER] }, Data::Yes),
        ("link", "route") => (PropKind::Route, Data::Yes),
        ("link", "params") => (
            PropKind::Opaque,
            no(GenericType, "typed route params are a generic Rust value; the model names static params"),
        ),
        ("anchored_overlay", "target") => (PropKind::NodeRef, Data::Yes),
        ("flat_list", "data") => (PropKind::List, Data::Yes),
        ("flat_list", "render") => (
            PropKind::Opaque,
            no(ClosureChild, "a row-render closure; the model's row template is the body tree"),
        ),
        ("flat_list", "key") => (
            PropKind::Opaque,
            no(GenericType, "a key closure over a generic item; the model gives a key expression"),
        ),
        ("flat_list", "size") => (
            PropKind::Opaque,
            no(GenericType, "a size closure over a generic item; the model gives a fixed row size"),
        ),
        ("presence", "present") => (PropKind::Bool, Data::Yes),
        ("activity_indicator", "size_reactive") => {
            (PropKind::Opaque, no(CodeExpression, "a closure; the model binds `size` instead"))
        }
        // `on_blur` answers with a `BlurOutcome`; the model's handler
        // always answers `Allow` (§3.2).
        ("text_input" | "text_area", "on_blur") => (event(vec![]), Data::Yes),
        ("graphics", _) => (PropKind::Opaque, no(Handle, "hands out a native GPU surface, which is not data")),
        ("when", _) => (PropKind::Opaque, no(CodeExpression, "the model's `if` node replaces `when`")),
        ("switch", _) => (PropKind::Opaque, no(CodeExpression, "the model's `match` node replaces `switch`")),
        ("repeat", _) => (PropKind::Opaque, no(ClosureChild, "the model's `for` node replaces `repeat`")),
        _ => return None,
    })
}

fn by_type(ty: &str) -> Option<(PropKind, Data)> {
    use Reason::*;
    let ty = ty.trim();
    Some(match ty {
        "Vec<Element>" => (PropKind::Children, Data::Yes),
        "Option<StyleSource>" | "impl IntoStyleProp" => (PropKind::Style, Data::Yes),
        "AccessibilityProps" => (PropKind::Accessibility, Data::Yes),
        "bool" | "impl IntoValue<bool>" | "impl Into<Reactive<bool>>" | "Signal<bool>"
        | "Option<impl Fn() -> bool>" => (PropKind::Bool, Data::Yes),
        "f32" | "impl IntoValue<f32>" | "Signal<f32>" => (NUMBER, Data::Yes),
        "u32" | "usize" | "i32" => (INTEGER, Data::Yes),
        "String" | "TextSource" | "impl IntoValue<String>" | "impl Into<Reactive<Option<String>>>"
        | "Signal<String>" => (PropKind::Text, Data::Yes),
        "IconData" | "Option<IconData>" => (PropKind::Icon, Data::Yes),
        "Color" | "impl IntoValue<Color>" | "impl Into<Reactive<Option<Color>>>" => (PropKind::Color, Data::Yes),
        "Action" | "Fn()" | "impl Fn()" => (event(vec![]), Data::Yes),
        "Fn(bool)" => (event(vec![PropKind::Bool]), Data::Yes),
        "Fn(String)" => (event(vec![PropKind::Text]), Data::Yes),
        "Fn(f32)" => (event(vec![NUMBER]), Data::Yes),
        "Fn(f32, f32)" => (event(vec![NUMBER, NUMBER]), Data::Yes),
        // A selection range: start and end.
        "Fn(Range<usize>)" => (event(vec![INTEGER, INTEGER]), Data::Yes),
        "SafeAreaSides" => (PropKind::Flags { of: "SafeAreaSides".into() }, Data::Yes),
        "impl IntoValue<AccessibilityTraits>" => (PropKind::Flags { of: "AccessibilityTraits".into() }, Data::Yes),
        "(u32, Easing)" => (PropKind::Tuple { items: vec![INTEGER, PropKind::Choice { of: "Easing".into() }] }, Data::Yes),
        "Option<Ref<...Handle>>" => {
            (PropKind::Opaque, no(Handle, "`bind` hands out an element handle, which is not data"))
        }
        // A live prop classifies as the value it takes.
        _ => match ty.strip_prefix("impl IntoValue<").and_then(|t| t.strip_suffix('>')) {
            Some(inner) => return by_type(inner),
            None => return by_pattern(ty),
        },
    })
}

fn by_pattern(ty: &str) -> Option<(PropKind, Data)> {
    use Reason::*;
    let not = |reason, message: &str| Some((PropKind::Opaque, no(reason, message)));
    if ty.starts_with("Ref<") || ty.starts_with("FnOnce(") && ty.contains("Handle") {
        return not(Handle, "an element handle, which is not data");
    }
    if ty.contains("-> Element") || ty.contains("IntoElement") {
        return not(ClosureChild, "a closure that returns elements");
    }
    if ty.starts_with("Fn(&") {
        return if ty.contains(") ->") {
            not(EventReturnsValue, "a handler that returns a value, which an action can't answer")
        } else {
            not(BorrowedEvent, "takes a borrowed event payload, which is not data")
        };
    }
    if ty.contains("-> ") && (ty.starts_with("Fn(") || ty.starts_with("impl Fn(")) {
        return not(EventReturnsValue, "a handler that returns a value, which an action can't answer");
    }
    // `impl Into<Reactive<ReturnKey>>` and friends: a reactive enum.
    let inner = ty.strip_prefix("impl Into<Reactive<").and_then(|t| t.strip_suffix(">>")).unwrap_or(ty);
    if is_type_name(inner) {
        return Some((PropKind::Choice { of: inner.to_string() }, Data::Yes));
    }
    None
}

/// A bare type name (`ScrollAxis`): a choice or struct the generator
/// resolves against the traced types.
fn is_type_name(ty: &str) -> bool {
    ty.chars().next().is_some_and(|c| c.is_ascii_uppercase()) && ty.chars().all(|c| c.is_ascii_alphanumeric())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handlers_are_sorted_by_what_they_take_and_return() {
        let (_, data) = classify("view", "on_touch", "Fn(&TouchEvent) -> TouchResponse").unwrap();
        assert!(matches!(data, Data::No { reason: Reason::EventReturnsValue, .. }));
        let (_, data) = classify("text_input", "on_paste", "Fn(&PasteEvent)").unwrap();
        assert!(matches!(data, Data::No { reason: Reason::BorrowedEvent, .. }));
        let (kind, data) = classify("view", "on_hover", "Fn(bool)").unwrap();
        assert_eq!((kind, data), (event(vec![PropKind::Bool]), Data::Yes));
        let (kind, _) = classify("text_input", "return_key", "impl Into<Reactive<ReturnKey>>").unwrap();
        assert_eq!(kind, PropKind::Choice { of: "ReturnKey".into() });
    }

    #[test]
    fn an_unknown_type_string_is_unclassified() {
        assert_eq!(classify("view", "mystery", "HashMap<u8, Widget>"), None);
    }
}
