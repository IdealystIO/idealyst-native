//! The fn signature to `"props"` (§5.2, §9.4 "Props").
//!
//! | Rust | JSON |
//! |---|---|
//! | `label: String` | `{"name": "label", "type": "text"}` |
//! | `#[prop(default = "Remove")]` | `"default": {"text": "Remove"}` |
//! | `checked: bool` | `"type": "bool"` |
//! | `count: f32` / `i32` | `"type": "number"` (`"integer": true` for integer types) |
//! | `Option<T>` | `"optional": true` |
//! | `size: Size` | `"type": {"choice_type": "Size"}`, keys filled by the catalog |
//! | `tone: ToneRef` | `"type": {"tone": "intent"}` (`#[prop(tone_group = "…")]` names another group) |
//! | `IconData`, `ImageSource` | `"icon"`, `"image"` |
//! | `Token<Color>` (`Length`, `f32`) | `{"token": "color"}` (`"length"`, `"number"`) |
//! | `Vec<T>` | `{"list": T}`; a struct `T` is `{"record_type": "T"}`, fields filled by the catalog |
//! | `Element`, `Option<Element>` | `"slot"` |
//! | `Vec<Element>` / `Children` | `"children"` |
//! | `change: Event<bool>` | `"name": "on_change"`, `{"event": ["bool"]}`, `"optional": true` unless `#[prop(required)]` |
//! | `Event<()>`, `Event<(f32, f32)>`, `Event<Form>` | `[]`, `["number", "number"]`, `[{"record_type": "Form"}]` (a choice too, filled by the catalog) |
//! | `#[prop(args(x, y))]` on an event | `"args": ["x", "y"]` |
//! | `Rc<dyn Fn(bool)>`, `Box<dyn Fn(…)>`, `impl Fn(…)` | `{"event": ["bool"]}`, under the parameter's own name |
//! | `#[prop(updates = checked)]` | `"updates": "checked"` |
//! | `#[prop(label)]` | `"label": true` |
//! | `#[prop(required)]` on a data prop | `"required": true`, for the catalog: the format has no such key, and `declarative_definition` takes it out |
//! | `///` on a parameter | `"doc"` |
//! | `#[prop(static)] styles: BadgeSlotStyles` | nothing: see below |
//!
//! `styles`, the component's own per-instance overrides, is not a prop of
//! the definition. The format lets a caller restyle any slot of any
//! component (`"restyle"` on its node), and `styles` is how the Rust side
//! takes that, so every binding of an own slot must apply it
//! ([`crate::sheet`]).
//!
//! A data prop is a `Reactive` handle in the body unless it is
//! `#[prop(static)]` or `#[prop(required)]`, or its type is one
//! [`should_wrap`] leaves alone (a list, unless `#[prop(reactive)]`).
//! That changes no JSON; [`value`] needs it to tell a handle from a plain
//! value.
//!
//! Refused: a generic component (`generic_type`), `Signal`-family props
//! (`needs_signals`), `Ref` props (`handle`), handlers taking a borrowed
//! payload or returning a value, an explicit props struct (`shape`), and
//! any type the table doesn't name (`generic_type`).

use serde_json::{json, Map, Value as Json};
use syn::ext::IdentExt;
use syn::spanned::Spanned;
use syn::{FnArg, GenericArgument, Pat, PathArguments, Type};

use crate::body::{Cx, PropRole};
use crate::value::{self, tokens};
use crate::{ChoiceUse, ReasonKind};

/// A prop type in the format, with what the body needs to know of it.
struct Mapped {
    ty: Json,
    role: PropRole,
    optional: bool,
    integer: bool,
}

impl Mapped {
    fn value(ty: Json) -> Mapped {
        Mapped { ty, role: PropRole::Value, optional: false, integer: false }
    }
}

type Refusal = (ReasonKind, String, proc_macro2::Span);

const SIGNAL_TYPES: &[&str] = &["Signal", "ReadSignal", "WriteSignal", "RwSignal", "Memo", "SignalSetter"];
const INTEGERS: &[&str] = &["i8", "i16", "i32", "i64", "i128", "isize", "u8", "u16", "u32", "u64", "u128", "usize"];

/// Lower the signature's parameters to prop declarations, recording each
/// prop's role in `cx`.
pub fn lower_signature(sig: &syn::Signature, attr_defaults: &[(String, syn::Expr)], cx: &mut Cx) -> Vec<Json> {
    let component = sig.ident.to_string();
    if !sig.generics.params.is_empty() {
        cx.refuse(
            &component,
            ReasonKind::GenericType,
            "a generic component; the format names concrete prop types",
            sig.generics.span(),
        );
    }
    let mut out = Vec::new();
    for arg in &sig.inputs {
        let FnArg::Typed(pt) = arg else {
            cx.refuse(&component, ReasonKind::Shape, "a `self` parameter; a component is a free fn", arg.span());
            continue;
        };
        let name = match &*pt.pat {
            Pat::Ident(pi) if pi.subpat.is_none() && pi.by_ref.is_none() => pi.ident.to_string(),
            other => {
                cx.refuse(&tokens(other), ReasonKind::Shape, "a destructured parameter; name each prop", other.span());
                continue;
            }
        };
        if let Type::Reference(_) = &*pt.ty {
            if !is_str_ref(&pt.ty) {
                cx.refuse(
                    &name,
                    ReasonKind::Shape,
                    "an explicit props struct; declare the props as fn parameters (inline props)",
                    pt.ty.span(),
                );
                continue;
            }
        }
        if let Some(ty) = slot_styles_name(&pt.ty) {
            styles_param(&name, &ty, pt, attr_defaults, cx);
            continue;
        }
        if let Some(p) = prop(&name, pt, attr_defaults, cx) {
            out.push(p);
        }
    }
    out
}

/// The parameter that takes a component's per-instance overrides.
pub(crate) const STYLES_PARAM: &str = "styles";

/// `BadgeSlotStyles`, the per-instance overrides `component_styles!`
/// generates beside `BadgeStyles`, by its spelling.
pub(crate) fn slot_styles_name(ty: &Type) -> Option<String> {
    single_name(ty).filter(|n| n.strip_suffix("SlotStyles").is_some_and(|stem| !stem.is_empty()))
}

/// Check the `styles` parameter and record it in `cx`. It is written the way
/// `#[props(styles = BadgeStyles)]` declares the field, so callers see the
/// same prop on a declarative component as on any other: static, and unset
/// by default.
fn styles_param(name: &str, ty: &str, pt: &syn::PatType, attr_defaults: &[(String, syn::Expr)], cx: &mut Cx) {
    let own = format!("{}SlotStyles", cx.component);
    let refused = if ty != own {
        Some(format!("`{ty}` overrides another component's slots; a component takes its own (`{own}`)"))
    } else if name != STYLES_PARAM {
        Some(format!("a component's per-instance overrides are its `styles` prop: `#[prop(static)] styles: {own}`"))
    } else {
        let mut keys = Vec::new();
        for attr in pt.attrs.iter().filter(|a| a.path().is_ident("prop")) {
            let _ = attr.parse_nested_meta(|meta| {
                keys.push(meta.path.get_ident().map(|i| i.to_string()).unwrap_or_default());
                if meta.input.peek(syn::Token![=]) {
                    let _: syn::Expr = meta.value()?.parse()?;
                }
                Ok(())
            });
        }
        let plain = keys == ["static"] && !attr_defaults.iter().any(|(n, _)| n == name);
        (!plain).then(|| {
            format!("declare it `#[prop(static)] styles: {own}` and nothing more: the overrides are read once and start unset")
        })
    };
    if let Some(message) = refused {
        cx.refuse(name, ReasonKind::SheetNotData, message, pt.span());
    }
    // Recorded when only its attribute is wrong, so that its uses in the
    // body aren't refused as well.
    if name == STYLES_PARAM && ty == own {
        cx.styles = true;
    }
}

fn prop(name: &str, pt: &syn::PatType, attr_defaults: &[(String, syn::Expr)], cx: &mut Cx) -> Option<Json> {
    let mut default: Option<syn::Expr> = attr_defaults.iter().find(|(n, _)| n == name).map(|(_, e)| e.clone());
    let mut updates = None;
    let mut label = false;
    let mut tone_group = "intent".to_string();
    // What the attribute says of the prop's wrapping, over the type's rule.
    let mut wrapped: Option<bool> = None;
    let mut required = false;
    let mut args: Vec<String> = Vec::new();
    for attr in pt.attrs.iter().filter(|a| a.path().is_ident("prop")) {
        let parsed = attr.parse_nested_meta(|meta| {
            let key = meta.path.get_ident().map(|i| i.to_string()).unwrap_or_default();
            match key.as_str() {
                "default" => default = Some(meta.value()?.parse()?),
                "updates" => {
                    let v = meta.value()?;
                    updates = Some(if v.peek(syn::LitStr) {
                        v.parse::<syn::LitStr>()?.value()
                    } else {
                        v.parse::<syn::Ident>()?.to_string()
                    });
                }
                "label" => label = true,
                // A required prop is static: its field is the value itself.
                "static" => wrapped = Some(false),
                "required" => {
                    wrapped = Some(false);
                    required = true;
                }
                "reactive" => wrapped = Some(true),
                "tone_group" => tone_group = meta.value()?.parse::<syn::LitStr>()?.value(),
                // `args(x, y)`: the names of an event's payload.
                "args" => {
                    let names;
                    syn::parenthesized!(names in meta.input);
                    let names = names.parse_terminated(syn::Ident::parse_any, syn::Token![,])?;
                    args = names.iter().map(|n| n.unraw().to_string()).collect();
                }
                _ => {
                    if meta.input.peek(syn::Token![=]) {
                        let _: syn::Expr = meta.value()?.parse()?;
                    }
                }
            }
            Ok(())
        });
        if let Err(e) = parsed {
            cx.refuse(name, ReasonKind::Shape, format!("`#[prop(…)]` doesn't parse: {e}"), e.span());
            return None;
        }
    }

    let mapped = match map_type(&pt.ty, name, &tone_group, cx) {
        Ok(m) => m,
        Err((kind, message, span)) => {
            cx.refuse(name, kind, message, span);
            return None;
        }
    };
    cx.props.insert(name.to_string(), mapped.role.clone());
    // An `Event` is named as the caller binds it, and starts unset.
    let event = is_event(&pt.ty);
    let json_name = if event { event_name(name) } else { name.to_string() };
    if json_name != name {
        cx.renamed.insert(name.to_string(), json_name.clone());
    }
    if mapped.role == PropRole::Value && wrapped.unwrap_or_else(|| is_reactive_type(&pt.ty) || should_wrap(&pt.ty)) {
        cx.handles.insert(name.to_string());
    }

    let mut o = Map::new();
    o.insert("name".into(), json_name.into());
    o.insert("type".into(), mapped.ty);
    if let Some(d) = &default {
        match value::literal(d) {
            Some(Ok(v)) => {
                o.insert("default".into(), v);
            }
            Some(Err(message)) => {
                cx.refuse(name, ReasonKind::ChoiceNotEnumerable, message, d.span());
                return None;
            }
            None => {
                cx.refuse(
                    name,
                    ReasonKind::CodeExpression,
                    format!("the default `{}` is not a literal", tokens(d)),
                    d.span(),
                );
                return None;
            }
        }
    }
    if mapped.optional || (event && !required) {
        o.insert("optional".into(), true.into());
    }
    if required && !mapped.optional && mapped.role == PropRole::Value {
        o.insert("required".into(), true.into());
    }
    if mapped.integer {
        o.insert("integer".into(), true.into());
    }
    if !args.is_empty() {
        o.insert("args".into(), args.into());
    }
    if let Some(u) = updates {
        o.insert("updates".into(), u.into());
    }
    if label {
        o.insert("label".into(), true.into());
    }
    let doc = crate::doc_text(&pt.attrs);
    if !doc.is_empty() {
        o.insert("doc".into(), doc.into());
    }
    Some(Json::Object(o))
}

fn is_str_ref(ty: &Type) -> bool {
    matches!(ty, Type::Reference(r) if matches!(&*r.elem, Type::Path(p) if p.path.is_ident("str")))
}

/// The single type argument of `seg` (`Option<T>` → `T`).
fn one_arg(seg: &syn::PathSegment) -> Option<&Type> {
    let PathArguments::AngleBracketed(a) = &seg.arguments else { return None };
    let mut types = a.args.iter().filter_map(|g| match g {
        GenericArgument::Type(t) => Some(t),
        _ => None,
    });
    let first = types.next()?;
    types.next().is_none().then_some(first)
}

fn map_type(ty: &Type, at: &str, tone_group: &str, cx: &mut Cx) -> Result<Mapped, Refusal> {
    let unnamed = |ty: &Type| -> Refusal {
        (ReasonKind::GenericType, format!("the type `{}` has no model form", tokens(ty)), ty.span())
    };
    match ty {
        Type::Paren(p) => map_type(&p.elem, at, tone_group, cx),
        Type::Group(g) => map_type(&g.elem, at, tone_group, cx),
        Type::Reference(_) if is_str_ref(ty) => Ok(Mapped::value(json!("text"))),
        Type::ImplTrait(it) => {
            for bound in &it.bounds {
                if let syn::TypeParamBound::Trait(t) = bound {
                    let last = t.path.segments.last().ok_or_else(|| unnamed(ty))?;
                    if last.ident == "Fn" || last.ident == "FnMut" {
                        return event(&last.arguments, at, cx);
                    }
                    if last.ident == "Into" {
                        if let Some(inner) = one_arg(last) {
                            return map_type(inner, at, tone_group, cx);
                        }
                    }
                }
            }
            Err(unnamed(ty))
        }
        Type::Path(p) if p.qself.is_none() => {
            let seg = p.path.segments.last().ok_or_else(|| unnamed(ty))?;
            let id = seg.ident.to_string();
            let arg = one_arg(seg);
            match (id.as_str(), arg) {
                ("Event", Some(payload)) => payload_types(payload, at, cx),
                ("Option", Some(inner)) => {
                    let mut m = map_type(inner, at, tone_group, cx)?;
                    if m.optional {
                        return Err(unnamed(ty));
                    }
                    m.optional = true;
                    Ok(m)
                }
                ("Reactive" | "LiveValue", Some(inner)) => map_type(inner, at, tone_group, cx),
                ("String", None) => Ok(Mapped::value(json!("text"))),
                ("bool", None) => Ok(Mapped::value(json!("bool"))),
                ("f32" | "f64", None) => Ok(Mapped::value(json!("number"))),
                (i, None) if INTEGERS.contains(&i) => Ok(Mapped { integer: true, ..Mapped::value(json!("number")) }),
                ("IconData", None) => Ok(Mapped::value(json!("icon"))),
                ("ImageSource", None) => Ok(Mapped::value(json!("image"))),
                ("ToneRef", None) => Ok(Mapped::value(json!({ "tone": tone_group }))),
                ("Element", None) => Ok(Mapped { role: PropRole::Slot, ..Mapped::value(json!("slot")) }),
                ("Children", None) => Ok(Mapped { role: PropRole::Children, ..Mapped::value(json!("children")) }),
                ("Vec", Some(inner)) if is_named(inner, "Element") => {
                    Ok(Mapped { role: PropRole::Children, ..Mapped::value(json!("children")) })
                }
                ("Vec", Some(inner)) => {
                    let item = match single_name(inner) {
                        Some(n) if is_record_name(&n) => {
                            if !cx.record_types.contains(&n) {
                                cx.record_types.push(n.clone());
                            }
                            json!({ "record_type": n })
                        }
                        _ => {
                            let m = map_type(inner, at, tone_group, cx)?;
                            if m.role != PropRole::Value || m.optional {
                                return Err(unnamed(ty));
                            }
                            m.ty
                        }
                    };
                    Ok(Mapped::value(json!({ "list": item })))
                }
                ("Token", Some(inner)) => {
                    let kind = match single_name(inner).as_deref() {
                        Some("Color") => "color",
                        Some("Length") => "length",
                        Some("f32") => "number",
                        _ => return Err(unnamed(ty)),
                    };
                    Ok(Mapped::value(json!({ "token": kind })))
                }
                ("Rc" | "Box" | "Arc", Some(Type::TraitObject(obj))) => {
                    for bound in &obj.bounds {
                        if let syn::TypeParamBound::Trait(t) = bound {
                            if let Some(last) = t.path.segments.last() {
                                if last.ident == "Fn" || last.ident == "FnMut" {
                                    return event(&last.arguments, at, cx);
                                }
                            }
                        }
                    }
                    Err(unnamed(ty))
                }
                (s, _) if SIGNAL_TYPES.contains(&s) => {
                    Err((ReasonKind::NeedsSignals, "two-way state: a pass-2 declarative signal".into(), ty.span()))
                }
                ("Ref", _) => Err((ReasonKind::Handle, "an element handle, which is not data".into(), ty.span())),
                (name, None) if seg.arguments.is_empty() && is_record_name(name) => {
                    cx.choice_types.push(ChoiceUse { at: at.to_string(), ty: ty.clone(), name: name.to_string() });
                    Ok(Mapped::value(json!({ "choice_type": name })))
                }
                _ => Err(unnamed(ty)),
            }
        }
        _ => Err(unnamed(ty)),
    }
}

/// `Event<T>`'s payload as event argument types: none for `()`, one per
/// field of a tuple, else one.
fn payload_types(payload: &Type, at: &str, cx: &mut Cx) -> Result<Mapped, Refusal> {
    let parts: Vec<&Type> = match payload {
        Type::Tuple(t) => t.elems.iter().collect(),
        Type::Paren(p) => vec![&p.elem],
        other => vec![other],
    };
    let mut out = Vec::new();
    for (i, part) in parts.into_iter().enumerate() {
        out.push(carried_type(part, &format!("{at}.arg{i}"), cx)?);
    }
    let arity = out.len();
    Ok(Mapped { ty: json!({ "event": out }), role: PropRole::Event { arity }, optional: false, integer: false })
}

/// The name a caller binds an event parameter by, and a definition gives
/// it: `on_change` for `change`, and `on_open` as it is.
pub fn event_name(param: &str) -> String {
    if param.starts_with("on_") {
        param.to_string()
    } else {
        format!("on_{param}")
    }
}

/// `Fn(A, B)`'s arguments as event argument types.
fn event(args: &PathArguments, at: &str, cx: &mut Cx) -> Result<Mapped, Refusal> {
    let PathArguments::Parenthesized(p) = args else {
        return Err((ReasonKind::GenericType, "an `Fn` without its argument list".into(), args.span()));
    };
    if let syn::ReturnType::Type(_, ret) = &p.output {
        if !matches!(&**ret, Type::Tuple(t) if t.elems.is_empty()) {
            return Err((
                ReasonKind::EventReturnsValue,
                "a handler that returns a value, which an action can't answer".into(),
                ret.span(),
            ));
        }
    }
    let mut out = Vec::new();
    for (i, input) in p.inputs.iter().enumerate() {
        if let Type::Reference(r) = input {
            if !is_str_ref(input) {
                return Err((ReasonKind::BorrowedEvent, "takes a borrowed event payload, which is not data".into(), r.span()));
            }
        }
        let m = map_type(input, &format!("{at}.arg{i}"), "intent", cx)?;
        if m.role != PropRole::Value || m.optional {
            return Err((ReasonKind::GenericType, format!("the event argument `{}` has no model form", tokens(input)), input.span()));
        }
        out.push(m.ty);
    }
    let arity = out.len();
    Ok(Mapped { ty: json!({ "event": out }), role: PropRole::Event { arity }, optional: false, integer: false })
}

/// The format's type for one value an event carries or a
/// `#[declarative_fn]` takes. A type of the crate's own is a record or a
/// choice, which its name doesn't say, so it stays `{"record_type": T}` for
/// the catalog to resolve to either.
fn carried_type(ty: &Type, at: &str, cx: &mut Cx) -> Result<Json, Refusal> {
    if let Some(name) = single_name(ty).filter(|n| is_record_name(n)) {
        if !cx.record_types.contains(&name) {
            cx.record_types.push(name.clone());
        }
        return Ok(json!({ "record_type": name }));
    }
    let m = map_type(ty, at, "intent", cx)?;
    if m.role != PropRole::Value || m.optional {
        return Err((ReasonKind::GenericType, format!("the type `{}` has no model form", tokens(ty)), ty.span()));
    }
    Ok(m.ty)
}

/// The format's type for a `#[declarative_fn]` argument, or why it has
/// none.
pub fn argument_type(ty: &Type) -> syn::Result<Json> {
    let refuse = |message: &str| Err(syn::Error::new(ty.span(), message));
    if matches!(ty, Type::Reference(_)) {
        return refuse("take an owned value: a definition's argument is not borrowed from anything");
    }
    if matches!(ty, Type::ImplTrait(_)) {
        return refuse("take one owned type: `impl Trait` makes the function generic");
    }
    if is_reactive_type(ty) {
        return refuse("take the value itself: a handler reads its arguments when the event fires");
    }
    carried_type(ty, "", &mut Cx::new("")).map_err(|(_, message, span)| syn::Error::new(span, message))
}

/// The Rust number type of a `#[declarative_fn]` argument that is a number
/// or a list of numbers (`u32` for `Vec<u32>`). The format's `"number"`
/// doesn't say which, and a caller's generated Rust has to: a literal is
/// written in this type, and a value of another one doesn't compile.
pub fn number_type(ty: &Type) -> Option<&'static str> {
    if let Type::Path(p) = ty {
        let seg = p.path.segments.last()?;
        if let (true, syn::PathArguments::AngleBracketed(a)) = (seg.ident == "Vec", &seg.arguments) {
            return match a.args.first()? {
                syn::GenericArgument::Type(inner) => number_type(inner),
                _ => None,
            };
        }
    }
    let name = single_name(ty)?;
    INTEGERS.iter().chain(&["f32", "f64"]).find(|n| **n == name).copied()
}

fn is_named(ty: &Type, name: &str) -> bool {
    single_name(ty).as_deref() == Some(name)
}

/// The last segment of a plain path type with no generic arguments.
fn single_name(ty: &Type) -> Option<String> {
    match ty {
        Type::Path(p) if p.qself.is_none() => {
            let seg = p.path.segments.last()?;
            seg.arguments.is_empty().then(|| seg.ident.to_string())
        }
        _ => None,
    }
}

/// Outer type idents that are not reactive *data*: a prop of one keeps its
/// type instead of becoming a `Reactive`.
const NOT_WRAPPED: &[&str] = &[
    // Handlers. `Rc`, `Arc` and `Box` only matter around a `dyn Fn`, but a
    // smart-pointer prop is virtually always a handler or a shared
    // resource, and `#[prop(reactive)]` overrides in the rare case.
    // `Handler` is `runtime_core`'s alias for `Rc<dyn Fn…>`: the rule reads
    // spellings, so the alias needs its own entry.
    "Rc", "Arc", "Box", "Handler",
    // Reactive sources (idempotent).
    "Signal", "ReadSignal", "WriteSignal", "Reactive", "Rx",
    // Imperative handles.
    "Ref", "Bound", "Bindable", "RefFill", "Action",
    // Children, slots and collections.
    "Element", "ChildList", "Children", "Slot", "Vec", "HashMap", "BTreeMap", "HashSet",
    // Not data.
    "PhantomData",
];

/// Whether a prop of type `ty` is a `Reactive<ty>` by default: every type
/// except the known non-data ones. The macros wrap `#[props]` fields and
/// inline `#[component]` parameters by it, and this lowering reads it to
/// know which props are handles.
///
/// Syntactic, since a macro has tokens and no resolved types: a type alias
/// that hides a skipped type slips through, and `#[prop(static)]` corrects
/// it.
pub fn should_wrap(ty: &Type) -> bool {
    match ty {
        Type::Path(tp) => {
            let Some(seg) = tp.path.segments.last() else { return true };
            if seg.ident == "Option" {
                // Looks through: `Option<String>` wraps, `Option<Rc<dyn
                // Fn…>>` does not.
                return option_inner(seg).map(should_wrap).unwrap_or(true);
            }
            !is_event_segment(seg) && !NOT_WRAPPED.contains(&seg.ident.to_string().as_str())
        }
        // Bare fn pointers, references and tuples are never data.
        _ => false,
    }
}

/// Whether `ty` is `Event<…>`, a component's typed output, by its spelling.
/// The type argument is part of it: `runtime_core::Event` always has one, so
/// an app's own data type named `Event` is still wrapped like any other.
pub fn is_event(ty: &Type) -> bool {
    matches!(ty, Type::Path(p) if p.path.segments.last().is_some_and(is_event_segment))
}

fn is_event_segment(seg: &syn::PathSegment) -> bool {
    seg.ident == "Event" && matches!(&seg.arguments, PathArguments::AngleBracketed(a) if !a.args.is_empty())
}

/// Whether `ty` is `Option<Event<…>>`. An event has its own unset state, so
/// the macros refuse the `Option`.
pub fn is_optional_event(ty: &Type) -> bool {
    matches!(ty, Type::Path(p) if p.path.segments.last().is_some_and(|seg| {
        seg.ident == "Option" && option_inner(seg).is_some_and(is_event)
    }))
}

/// The `T` in `Option<T>`.
fn option_inner(seg: &syn::PathSegment) -> Option<&Type> {
    let PathArguments::AngleBracketed(args) = &seg.arguments else { return None };
    args.args.iter().find_map(|a| match a {
        GenericArgument::Type(t) => Some(t),
        _ => None,
    })
}

/// Whether a type is written `Reactive<…>`: a prop declared so is a handle
/// without being wrapped.
pub fn is_reactive_type(ty: &Type) -> bool {
    matches!(ty, Type::Path(p) if p.path.segments.last().is_some_and(|s| s.ident == "Reactive"))
}

/// A user type name (PascalCase, not one the table maps).
fn is_record_name(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_uppercase())
        && !matches!(name, "String" | "IconData" | "ImageSource" | "ToneRef" | "Element" | "Children")
}
