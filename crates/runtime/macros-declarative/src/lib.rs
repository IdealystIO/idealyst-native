//! The declarative lowering: a `#[component]` fn to its format-3
//! definition (docs/specs/3868-design-primitives.md §5, §9.2, §9.4), or
//! the reasons it can't be one (§7).
//!
//! ```text
//!   #[component] fn ──lower_component──▶ Ok(Lowered { definition, choice_types, … })
//!                                     └─▶ Err(Vec<Reason>)   one per refusal, each with a kind
//! ```
//!
//! # Two callers, one answer
//!
//! - `#[component(declarative)]` runs it in every build and turns each
//!   [`Reason`] into a compile error, so a component that leaves the
//!   subset fails to build (D-2).
//! - Under the `catalog` feature, `#[component]` runs it for every
//!   component and registers a `DeclarativeVerdict` (and, for an opted-in
//!   one, the definition as a `DeclarativeEntry`). The catalog scan runs
//!   the same expansion from source.
//!
//! # What is resolved later
//!
//! A macro sees type names, not types. Three things therefore come out of
//! here as placeholders the catalog resolves (`mcp_catalog::declarative`):
//! - a choice prop's keys: `"type": {"choice_type": "Size"}`, filled from
//!   the type's `ChoiceTypeEntry` (`#[derive(PropControl)]`) or its
//!   `component_styles!` axis. The macro also emits a trait-bound check per
//!   choice type ([`Lowered::choice_types`]), so a type that is neither
//!   fails to compile with `choice type not enumerable` (D-18);
//! - a record type's fields: `{"record_type": "TabItem"}`, filled from the
//!   struct's `#[derive(IdealystSchema)]` entry;
//! - a called function's full path, and whether it is marked
//!   (`{"call": "save"}`, as the source spells it). The macro emits a
//!   check per function here too ([`Lowered::calls`]), which fails with
//!   `function_not_declarative`;
//! - whether a component placed in the body is declarative itself or a
//!   native placement (`"native": true`, D-16).
//!
//! # The subset
//!
//! The body is pure `let` bindings followed by one `ui!` call (D-10). A
//! `let` lowers by substitution at each use. A prop is a `Reactive`
//! handle, so an expression over one is a chain of combinators
//! (`compact.select(a, b)`, `checked.not()`), never a read; on plain
//! values (a `#[prop(static)]` prop, a loop item) it is plain Rust
//! (D-39). Everything else is refused with one of the closed
//! [`ReasonKind`]s. See the module docs of [`body`],
//! [`value`], [`action`] and [`props`] for each rule.
//!
//! Style sheets (`component_styles!`/`stylesheet!` bodies) and a node's
//! use of a sheet (`Styles::root().tone(tone)`) are lowered by [`sheet`].

#![forbid(unsafe_code)]

use proc_macro2::Span;
use serde_json::Value as Json;

/// The shared names (`choice_key`, `snake_case`, `pascal_case`), for the
/// macros that emit choice keys.
pub use design_manifest;

pub mod action;
pub mod body;
pub mod formula;
pub mod not_data;
pub mod props;
pub mod sheet;
pub mod theme;
pub mod value;

#[cfg(test)]
mod tests;

/// Why a component isn't declarative: the closed list of §7, so the MCP
/// can group verdicts by kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ReasonKind {
    /// Not pure `let`s and one `ui!` call.
    Shape,
    /// Local state, a two-way `Signal` prop, an effect: pass 2.
    NeedsSignals,
    /// An element or component handle (`bind`, `Ref`, `#[method]`).
    Handle,
    /// A closure that returns elements.
    ClosureChild,
    /// Rust code the format has no form for.
    CodeExpression,
    /// A handler whose return value answers the framework.
    EventReturnsValue,
    /// A handler taking a borrowed event payload.
    BorrowedEvent,
    /// A generic component, or a type the format can't name.
    GenericType,
    /// Primitives built with builder calls instead of `ui!`.
    BuilderPrimitive,
    /// A style that isn't a sheet slot with axis bindings.
    SheetNotData,
    /// A primitive with no `ui!` tag, or one the model refuses.
    UnknownPrimitive,
    /// A `let` that calls a function or method, is `mut`, destructures, or
    /// computes (§9.2).
    ImpureLet,
    /// An enum prop whose keys can't be listed (D-18).
    ChoiceNotEnumerable,
    /// An animation beyond style transitions and `presence` (D-17).
    Animation,
    /// A `.get()`, an operator or a method other than a combinator on a
    /// prop handle (D-39).
    ReactiveRead,
    /// A prop handle given to a primitive prop that is read once, at mount
    /// (D-38).
    SetOnceReactive,
    /// A handler that calls a function without `#[declarative_fn]` (D-49).
    FunctionNotDeclarative,
}

impl ReasonKind {
    /// Every kind, in §7's order.
    pub const ALL: [ReasonKind; 17] = [
        ReasonKind::Shape,
        ReasonKind::NeedsSignals,
        ReasonKind::Handle,
        ReasonKind::ClosureChild,
        ReasonKind::CodeExpression,
        ReasonKind::EventReturnsValue,
        ReasonKind::BorrowedEvent,
        ReasonKind::GenericType,
        ReasonKind::BuilderPrimitive,
        ReasonKind::SheetNotData,
        ReasonKind::UnknownPrimitive,
        ReasonKind::ImpureLet,
        ReasonKind::ChoiceNotEnumerable,
        ReasonKind::Animation,
        ReasonKind::ReactiveRead,
        ReasonKind::SetOnceReactive,
        ReasonKind::FunctionNotDeclarative,
    ];

    /// The kind as the catalog and MCP spell it (`needs_signals`).
    pub fn as_str(self) -> &'static str {
        match self {
            ReasonKind::Shape => "shape",
            ReasonKind::NeedsSignals => "needs_signals",
            ReasonKind::Handle => "handle",
            ReasonKind::ClosureChild => "closure_child",
            ReasonKind::CodeExpression => "code_expression",
            ReasonKind::EventReturnsValue => "event_returns_value",
            ReasonKind::BorrowedEvent => "borrowed_event",
            ReasonKind::GenericType => "generic_type",
            ReasonKind::BuilderPrimitive => "builder_primitive",
            ReasonKind::SheetNotData => "sheet_not_data",
            ReasonKind::UnknownPrimitive => "unknown_primitive",
            ReasonKind::ImpureLet => "impure_let",
            ReasonKind::ChoiceNotEnumerable => "choice_not_enumerable",
            ReasonKind::Animation => "animation",
            ReasonKind::ReactiveRead => "reactive_read",
            ReasonKind::SetOnceReactive => "set_once_reactive",
            ReasonKind::FunctionNotDeclarative => "function_not_declarative",
        }
    }

    pub fn parse(s: &str) -> Option<ReasonKind> {
        ReasonKind::ALL.into_iter().find(|k| k.as_str() == s)
    }
}

/// One refusal.
#[derive(Clone, Debug)]
pub struct Reason {
    /// What it is about: a prop or `let` name, or `<tag>.<prop>` on a node.
    pub at: String,
    pub kind: ReasonKind,
    pub message: String,
    /// Where the compile error points.
    pub span: Span,
}

impl Reason {
    pub fn new(at: impl Into<String>, kind: ReasonKind, message: impl Into<String>, span: Span) -> Reason {
        Reason { at: at.into(), kind, message: message.into(), span }
    }

    /// The compile error's text: `` `Tooltip` is not declarative: open: local
    /// state: needs pass-2 declarative signals `` (§6.2).
    pub fn compile_message(&self, component: &str) -> String {
        format!("`{component}` is not declarative: {}: {}", self.at, self.message)
    }
}

/// A choice prop's type, which the macro checks is enumerable.
#[derive(Clone, Debug)]
pub struct ChoiceUse {
    /// The prop (or `prop.arg<i>` for an event argument) that uses it.
    pub at: String,
    /// The type as written.
    pub ty: syn::Type,
    /// Its last path segment, the catalog key (`Size`).
    pub name: String,
}

/// A function a handler calls, which the macro checks is marked
/// `#[declarative_fn]`.
#[derive(Clone, Debug)]
pub struct FnUse {
    /// As the definition writes it: the path as spelled
    /// (`actions::save`), or a registered action's name (`toast.show`).
    pub name: String,
    /// The path the source calls.
    pub path: syn::Path,
}

/// A component that lowers.
#[derive(Clone, Debug)]
pub struct Lowered {
    /// The format-3 definition, with the placeholders the module docs list.
    pub definition: Json,
    /// Every choice type a prop names, for the enumerable check.
    pub choice_types: Vec<ChoiceUse>,
    /// Every record type a list prop names (`TabItem`).
    pub record_types: Vec<String>,
    /// Every styles type a style binding names (`BadgeStyles`), whose
    /// sheets must be data.
    pub style_types: Vec<syn::Path>,
    /// Every function a handler calls, `navigate` and `open_url` aside.
    pub calls: Vec<FnUse>,
}

/// Lower `item` (the fn as the author wrote it) to its definition.
/// `attr_defaults` are `#[component(default(name = expr))]` entries, which
/// count as `#[prop(default = expr)]` on the named prop.
pub fn lower_component(item: &syn::ItemFn, attr_defaults: &[(String, syn::Expr)]) -> Result<Lowered, Vec<Reason>> {
    let name = item.sig.ident.to_string();
    let mut cx = body::Cx::new(&name);

    let props = props::lower_signature(&item.sig, attr_defaults, &mut cx);
    let doc = doc_text(&item.attrs);
    let body = body::lower_block(&item.block, &mut cx);

    if !cx.reasons.is_empty() {
        return Err(cx.reasons);
    }
    let mut def = serde_json::Map::new();
    def.insert("format".into(), Json::from(3));
    def.insert("kind".into(), Json::from("component"));
    def.insert("name".into(), Json::from(name));
    if !doc.is_empty() {
        def.insert("doc".into(), Json::from(doc));
    }
    if !props.is_empty() {
        def.insert("props".into(), Json::Array(props));
    }
    if !body.is_empty() {
        def.insert("body".into(), Json::Array(body));
    }
    if !cx.uses.is_empty() {
        def.insert("uses".into(), Json::Array(cx.uses.iter().cloned().map(Json::from).collect()));
    }
    Ok(Lowered {
        definition: Json::Object(def),
        choice_types: cx.choice_types,
        record_types: cx.record_types,
        style_types: cx.style_types,
        calls: cx.calls,
    })
}

/// `///` lines joined by newlines, one leading space trimmed from each
/// (the catalog's `collect_doc_comments` rule).
pub fn doc_text(attrs: &[syn::Attribute]) -> String {
    let mut lines = Vec::new();
    for attr in attrs {
        if !attr.path().is_ident("doc") {
            continue;
        }
        if let syn::Meta::NameValue(nv) = &attr.meta {
            if let syn::Expr::Lit(syn::ExprLit { lit: syn::Lit::Str(s), .. }) = &nv.value {
                let raw = s.value();
                lines.push(raw.strip_prefix(' ').unwrap_or(&raw).to_string());
            }
        }
    }
    lines.join("\n")
}

/// What `#[component(declarative)]` adds to the component's expansion: one
/// compile error per [`Reason`], spanned where the reason points, or, when
/// the component lowers, a trait-bound check per choice prop type, per
/// styles type its style bindings name and per function its handlers call:
/// - a choice type that can't list its keys fails with `choice type not
///   enumerable: derive PropControl` (D-18);
/// - a styles type whose sheets aren't all data fails with
///   `sheet_not_data` (the `component_styles!` implements
///   `DeclarativeSheets` only when [`sheet::check`] passes);
/// - a function without `#[declarative_fn]` fails with
///   `function_not_declarative` ([`marked_check`]).
///
/// Each message is the trait's `on_unimplemented`. The checks name
/// `::runtime_vocabulary::declarative::…`, which the macro's path retarget
/// rewrites for a crate that reaches the runtime through the `idealyst`
/// facade.
pub fn gate(component: &str, lowering: &Result<Lowered, Vec<Reason>>) -> proc_macro2::TokenStream {
    match lowering {
        Err(reasons) => reasons
            .iter()
            .map(|r| syn::Error::new(r.span, r.compile_message(component)).to_compile_error())
            .collect(),
        Ok(lowered) => {
            let choices = lowered.choice_types.iter().map(|c| {
                let ty = &c.ty;
                quote::quote_spanned! { syn::spanned::Spanned::span(ty) =>
                    const _: () = {
                        fn __idealyst_declarative_choice<
                            T: ?::core::marker::Sized + ::runtime_vocabulary::declarative::DeclarativeChoice,
                        >() {
                        }
                        #[allow(dead_code)]
                        fn __idealyst_declarative_check() {
                            __idealyst_declarative_choice::<#ty>();
                        }
                    };
                }
            });
            let sheets = lowered.style_types.iter().map(|ty| {
                quote::quote_spanned! { syn::spanned::Spanned::span(ty) =>
                    const _: () = {
                        fn __idealyst_declarative_sheets<
                            T: ?::core::marker::Sized + ::runtime_vocabulary::declarative::DeclarativeSheets,
                        >() {
                        }
                        #[allow(dead_code)]
                        fn __idealyst_declarative_check() {
                            __idealyst_declarative_sheets::<#ty>();
                        }
                    };
                }
            });
            choices.chain(sheets).chain(lowered.calls.iter().map(|c| marked_check(&c.path))).collect()
        }
    }
}

/// A check that the function at `path` is marked `#[declarative_fn]`.
///
/// The marker's constant is in a module of the function's name, beside the
/// function. For `actions::save`, `use actions::*` in a block brings that
/// module in over one of the same name in the block around it, which holds
/// `UnmarkedFn`; without a marker the outer one is what the name finds.
fn marked_check(path: &syn::Path) -> proc_macro2::TokenStream {
    let span = syn::spanned::Spanned::span(path);
    let mut beside: Vec<syn::Ident> = path.segments.iter().map(|s| s.ident.clone()).collect();
    let Some(name) = beside.pop() else { return Default::default() };
    // `save::save`: the module `save` is the one outside this block.
    if beside.is_empty() || beside[0] == name {
        beside.insert(0, syn::Ident::new("self", span));
    }
    let leading = path.leading_colon;
    quote::quote_spanned! { span =>
        const _: () = {
            #[allow(dead_code, non_snake_case)]
            mod #name {
                pub const __IDEALYST_DECLARATIVE_FN: ::runtime_vocabulary::declarative::UnmarkedFn =
                    ::runtime_vocabulary::declarative::UnmarkedFn;
            }
            #[allow(dead_code)]
            fn __idealyst_declarative_fn<T: ::runtime_vocabulary::declarative::DeclarativeFn>(_: T) {}
            #[allow(dead_code)]
            fn __idealyst_declarative_check() {
                #[allow(unused_imports)]
                use #leading #(#beside)::* ::*;
                __idealyst_declarative_fn(#name::__IDEALYST_DECLARATIVE_FN);
            }
        };
    }
}
