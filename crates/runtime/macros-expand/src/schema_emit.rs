//! Phase 3b — `#[derive(IdealystSchema)]` emission.
//!
//! For named structs: registers
//! - one `mcp_catalog::PropsSchemaEntry` (legacy/back-compat path
//!   the existing MCP server reads when joining `ParamSpec` to the
//!   prop schema), AND
//! - one `mcp_catalog::TypeEntry { shape: Struct }` (the unified
//!   type catalog).
//!
//! For enums: registers
//! - one `mcp_catalog::TypeEntry { shape: Enum }` containing each
//!   variant's name, docs, and payload (unit / tuple / struct).
//!
//! For a type carrying `#[schema(value_of = "ToneRef")]` (any shape):
//! registers one `mcp_catalog::ValueEntry` — "this type is a value an
//! author can write for a prop of type `ToneRef`". This is how the
//! open-set vocabularies (idea-theme's tone/variant/kind/size/shape
//! markers, and an app's own) become completable: nothing else in the
//! program enumerates the implementors of an open trait. A unit or
//! tuple struct with `value_of` emits ONLY the value entry (an empty
//! `TypeEntry` for a marker is noise); named structs and enums keep
//! their shape entry as well.
//!
//! An inline-props `#[component]` registers the same two entries for the
//! `<Name>Props` struct it generates ([`props_struct`]), so a prop's docs
//! reach the catalog whichever way the component declares its props.
//!
//! Recognised `#[schema(...)]` field attributes:
//! - `constraint = "..."` — free-form constraint hint. Surfaces as
//!   `PropFieldSpec.constraint`. Empty when absent.
//!
//! Recognised `#[schema(...)]` type-level attributes:
//! - `value_of = "ToneRef"` — short name of the prop type this value
//!   coerces into.
//! - `via = "idea_ui::tone"` — the `use` path call sites reach the value
//!   through: spells `tone::Primary`, imports `idea_ui::tone`. The brace
//!   form `"idea_ui::components::{card::variant}"` spells
//!   `card::variant::Flat` and imports `idea_ui::components::card`.
//!   Optional; the catalog falls back to the defining module.
//!
//! Like `mcp_emit`, this is no-op'd at the macro level when the
//! `mcp` feature is off (call site in `lib.rs`).

use proc_macro2::TokenStream as TokenStream2;
use quote::quote;
use syn::{Data, DeriveInput, Fields};

pub(crate) fn emit(input: DeriveInput) -> TokenStream2 {
    let struct_ident = &input.ident;
    let struct_name_str = struct_ident.to_string();
    let type_docs = collect_field_docs(&input.attrs);
    let value_of = collect_value_of(&input.attrs);

    let mut out = TokenStream2::new();
    if let Some((target, via)) = &value_of {
        out.extend(emit_value(&struct_name_str, &type_docs, target, via));
    }
    out.extend(match &input.data {
        Data::Struct(s) => match &s.fields {
            Fields::Named(named) => emit_named_struct(&struct_name_str, &type_docs, &named.named),
            // A marker (`value_of`) is described by its value entry
            // alone. Otherwise tuple/unit structs emit an empty
            // `TypeEntry` (shape `Struct`, no fields) so consumers know
            // the type exists, but no `PropsSchemaEntry` since prop
            // names don't apply.
            _ if value_of.is_some() => TokenStream2::new(),
            _ => emit_empty_struct(&struct_name_str, &type_docs),
        },
        Data::Enum(e) => emit_enum(&struct_name_str, &type_docs, e),
        // Unions: silently inert. The catalog has no use for them.
        Data::Union(_) => TokenStream2::new(),
    });
    out
}

fn emit_value(name_str: &str, docs: &str, value_of: &str, via: &str) -> TokenStream2 {
    quote! {
        ::runtime_core::__mcp::inventory::submit! {
            ::runtime_core::__mcp::ValueEntry {
                short_name: #name_str,
                module_path: module_path!(),
                docs: #docs,
                value_of: #value_of,
                via: #via,
            }
        }
    }
}

fn emit_named_struct(
    struct_name_str: &str,
    type_docs: &str,
    fields: &syn::punctuated::Punctuated<syn::Field, syn::Token![,]>,
) -> TokenStream2 {
    struct_entries(
        struct_name_str,
        type_docs,
        fields.iter().filter_map(|f| Some(field_spec(f.ident.as_ref()?, &f.ty, &f.attrs))).collect(),
    )
}

/// The entries of an inline-props component's generated struct. `fields`
/// are its name, type and doc attributes, as the struct declares them.
#[cfg(feature = "catalog")]
pub(crate) fn props_struct<'a>(
    struct_name_str: &str,
    type_docs: &str,
    fields: impl Iterator<Item = (&'a syn::Ident, &'a syn::Type, &'a [syn::Attribute])>,
) -> TokenStream2 {
    struct_entries(struct_name_str, type_docs, fields.map(|(name, ty, attrs)| field_spec(name, ty, attrs)).collect())
}

fn field_spec(name: &syn::Ident, ty: &syn::Type, attrs: &[syn::Attribute]) -> TokenStream2 {
    let name = name.to_string();
    let type_str = crate::token_text::token_text(&quote! { #ty });
    let doc = collect_field_docs(attrs);
    let constraint = collect_constraint(attrs);
    quote! {
        ::runtime_core::__mcp::PropFieldSpec {
            name: #name,
            type_str: #type_str,
            doc: #doc,
            constraint: #constraint,
        }
    }
}

fn struct_entries(struct_name_str: &str, type_docs: &str, field_specs: Vec<TokenStream2>) -> TokenStream2 {
    quote! {
        ::runtime_core::__mcp::inventory::submit! {
            ::runtime_core::__mcp::PropsSchemaEntry {
                short_name: #struct_name_str,
                module_path: module_path!(),
                fields: &[ #(#field_specs),* ],
            }
        }
        ::runtime_core::__mcp::inventory::submit! {
            ::runtime_core::__mcp::TypeEntry {
                short_name: #struct_name_str,
                module_path: module_path!(),
                docs: #type_docs,
                shape: ::runtime_core::__mcp::TypeShape::Struct {
                    fields: &[ #(#field_specs),* ],
                },
            }
        }
    }
}

fn emit_empty_struct(struct_name_str: &str, type_docs: &str) -> TokenStream2 {
    quote! {
        ::runtime_core::__mcp::inventory::submit! {
            ::runtime_core::__mcp::TypeEntry {
                short_name: #struct_name_str,
                module_path: module_path!(),
                docs: #type_docs,
                shape: ::runtime_core::__mcp::TypeShape::Struct {
                    fields: &[],
                },
            }
        }
    }
}

fn emit_enum(enum_name_str: &str, type_docs: &str, data: &syn::DataEnum) -> TokenStream2 {
    let variants: Vec<TokenStream2> = data
        .variants
        .iter()
        .map(|v| {
            let name = v.ident.to_string();
            let docs = collect_field_docs(&v.attrs);
            let payload: Vec<TokenStream2> = match &v.fields {
                Fields::Unit => Vec::new(),
                Fields::Named(named) => named
                    .named
                    .iter()
                    .filter_map(|f| {
                        let name = f.ident.as_ref()?.to_string();
                        let ty = &f.ty;
                        let type_str = crate::token_text::token_text(&quote! { #ty });
                        let doc = collect_field_docs(&f.attrs);
                        let constraint = collect_constraint(&f.attrs);
                        Some(quote! {
                            ::runtime_core::__mcp::PropFieldSpec {
                                name: #name,
                                type_str: #type_str,
                                doc: #doc,
                                constraint: #constraint,
                            }
                        })
                    })
                    .collect(),
                Fields::Unnamed(unnamed) => unnamed
                    .unnamed
                    .iter()
                    .map(|f| {
                        let ty = &f.ty;
                        let type_str = crate::token_text::token_text(&quote! { #ty });
                        let doc = collect_field_docs(&f.attrs);
                        let constraint = collect_constraint(&f.attrs);
                        // Tuple variants have no field name — emit
                        // empty string so consumers can detect the
                        // positional shape.
                        quote! {
                            ::runtime_core::__mcp::PropFieldSpec {
                                name: "",
                                type_str: #type_str,
                                doc: #doc,
                                constraint: #constraint,
                            }
                        }
                    })
                    .collect(),
            };
            quote! {
                ::runtime_core::__mcp::VariantSpec {
                    name: #name,
                    docs: #docs,
                    payload: &[ #(#payload),* ],
                }
            }
        })
        .collect();

    quote! {
        ::runtime_core::__mcp::inventory::submit! {
            ::runtime_core::__mcp::TypeEntry {
                short_name: #enum_name_str,
                module_path: module_path!(),
                docs: #type_docs,
                shape: ::runtime_core::__mcp::TypeShape::Enum {
                    variants: &[ #(#variants),* ],
                },
            }
        }
    }
}

fn collect_field_docs(attrs: &[syn::Attribute]) -> String {
    let mut lines: Vec<String> = Vec::new();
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

/// Parse the type-level `#[schema(value_of = "ToneRef", via = "tone")]`.
/// `None` without `value_of`; `via` defaults to empty (the catalog
/// derives the spelling from the defining module then).
pub(crate) fn collect_value_of(attrs: &[syn::Attribute]) -> Option<(String, String)> {
    let mut target = None;
    let mut via = String::new();
    for attr in attrs {
        if !attr.path().is_ident("schema") {
            continue;
        }
        let _ = attr.parse_nested_meta(|m| {
            if m.path.is_ident("value_of") {
                let s: syn::LitStr = m.value()?.parse()?;
                target = Some(s.value());
            } else if m.path.is_ident("via") {
                let s: syn::LitStr = m.value()?.parse()?;
                via = s.value();
            }
            Ok(())
        });
    }
    target.map(|t| (t, via))
}

/// Parse `#[schema(constraint = "...")]` off a field. Quietly ignores
/// other `#[schema(...)]` arguments — the derive is forward-compatible
/// with future hint kinds the spec might add.
fn collect_constraint(attrs: &[syn::Attribute]) -> String {
    for attr in attrs {
        if !attr.path().is_ident("schema") {
            continue;
        }
        let mut found = String::new();
        let _ = attr.parse_nested_meta(|m| {
            if m.path.is_ident("constraint") {
                let value = m.value()?;
                let s: syn::LitStr = value.parse()?;
                found = s.value();
            }
            Ok(())
        });
        if !found.is_empty() {
            return found;
        }
    }
    String::new()
}
