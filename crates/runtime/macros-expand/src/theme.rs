//! `#[theme]`: a fn whose value the design tools read from source
//! (docs/specs/3868-design-primitives.md §9.7, D-85).
//!
//! ```ignore
//! #[theme(name = "acme", mode = "light", scheme = "light")]
//! pub fn acme_light() -> AppTokens {
//!     AppTokens { color: AppTokensColor { border: "#DADDE3".into(), … }, … }
//! }
//! ```
//!
//! The fn is emitted as written, so a theme costs nothing at run time. What
//! its body holds that isn't data is refused where it is
//! ([`runtime_macros_declarative::theme`]), except in a `#[tokens(skip)]`
//! field. Only the token set knows those, so a refusal inside a field is a
//! check in the fn's own body that asks it at compile time.
//!
//! A const or a fn the body names is another item: whether its value is data
//! is for the reader, which reports it the same way.
//!
//! Under `catalog` the fn registers a `ThemeEntry`: its arguments, what it
//! returns, and its value as data.

use proc_macro2::TokenStream as TokenStream2;
use quote::{quote, ToTokens};
use runtime_macros_declarative::theme::{lower_theme, refused_check, without_lines, ThemeArgs};
use syn::{ItemFn, ReturnType};

pub(crate) fn expand(attr: TokenStream2, mut func: ItemFn) -> syn::Result<TokenStream2> {
    let args = ThemeArgs::parse(attr)?;
    let lowered = lower_theme(&args, &func)?;
    let returns = match &func.sig.output {
        ReturnType::Type(_, ty) => (**ty).clone(),
        ReturnType::Default => unreachable!("lower_theme refused it"),
    };
    let checks = refused_check(&returns, &lowered.refusals);
    let entry = catalog_entry(&func, without_lines(lowered.json));
    // Into the body: an associated fn has no room beside it.
    let stmts = &func.block.stmts;
    func.block = syn::parse2(quote!({ #checks #entry #(#stmts)* }))?;
    Ok(func.into_token_stream())
}

#[cfg(not(feature = "catalog"))]
fn catalog_entry(_: &ItemFn, _: serde_json::Value) -> TokenStream2 {
    TokenStream2::new()
}

#[cfg(feature = "catalog")]
fn catalog_entry(func: &ItemFn, json: serde_json::Value) -> TokenStream2 {
    let name = func.sig.ident.to_string();
    let json = json.to_string();
    quote! {
        ::runtime_core::__mcp::inventory::submit! {
            ::runtime_core::__mcp::ThemeEntry {
                module_path: module_path!(),
                name: #name,
                file: file!(),
                line: line!(),
                json: #json,
            }
        }
    }
}
