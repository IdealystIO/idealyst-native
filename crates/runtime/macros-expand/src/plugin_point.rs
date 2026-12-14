//! `#[plugin_point]` and `#[implements]`: an app declares a point (a
//! component signature, in a crate both sides compile); bundles the app has
//! never seen implement it under their own names.
//!
//! - **`#[plugin_point]`** on a body-less signature,
//!   `pub fn PreviewTab(session: ReadSignal<Head>, width: ReadSignal<f32>);`,
//!   emits the unit type `PreviewTab`, its props struct `PreviewTabProps`
//!   (one public field per parameter), and the `PluginPoint` impl
//!   (`runtime_vocabulary::__plugin_point!`: the point's path, its
//!   parameters' shapes, and how its props cross).
//! - **`#[implements(PreviewTab, name = "pr")]`** on an ordinary function
//!   with the point's parameters keeps the function, checks at compile time
//!   that it fits the point (`__point_check!`: the props taken apart must
//!   call it, and the names must be the point's, in order), and in a bundle
//!   build adds its description and mount exports (`__point_export!`).
//!
//! The cfg choices are the vocabulary's (its gate macros), so neither crate
//! declares a cfg of its own. See `runtime_vocabulary::remote::point`.

use proc_macro2::TokenStream as TokenStream2;
use quote::{format_ident, quote};
use syn::parse::{Parse, ParseStream};
use syn::{FnArg, ForeignItemFn, ItemFn, Pat, Type};

/// The plain-identifier parameters of `sig`, with their types.
fn params(sig: &syn::Signature, what: &str) -> syn::Result<Vec<(syn::Ident, Type)>> {
    if !sig.generics.params.is_empty() {
        return Err(syn::Error::new_spanned(
            &sig.generics,
            format!("{what} can't be generic: a bundle exports one monomorphic mount per implementation"),
        ));
    }
    if let Some(a) = &sig.asyncness {
        return Err(syn::Error::new_spanned(a, format!("{what} can't be async")));
    }
    let mut out = Vec::new();
    for input in &sig.inputs {
        let FnArg::Typed(pt) = input else {
            return Err(syn::Error::new_spanned(input, format!("{what} is a free function")));
        };
        let Pat::Ident(pi) = &*pt.pat else {
            return Err(syn::Error::new_spanned(&pt.pat, format!("{what}'s parameters must be plain identifiers")));
        };
        if let Some(a) = pt.attrs.first() {
            return Err(syn::Error::new_spanned(
                a,
                format!("{what}'s parameters take no attributes: props cross as declared (declare `ReadSignal<T>` for a live value)"),
            ));
        }
        out.push((pi.ident.clone(), (*pt.ty).clone()));
    }
    Ok(out)
}

/// `#[plugin_point]`.
pub(crate) fn plugin_point(attr: TokenStream2, item: TokenStream2) -> TokenStream2 {
    if !attr.is_empty() {
        return syn::Error::new_spanned(attr, "#[plugin_point] takes no arguments").to_compile_error();
    }
    let decl: ForeignItemFn = match syn::parse2(item) {
        Ok(d) => d,
        Err(e) => {
            return syn::Error::new(
                e.span(),
                "#[plugin_point] goes on a signature without a body: `pub fn Name(prop: Type, …);`",
            )
            .to_compile_error()
        }
    };
    match expand_point(decl) {
        Ok(out) => out,
        Err(e) => e.to_compile_error(),
    }
}

fn expand_point(decl: ForeignItemFn) -> syn::Result<TokenStream2> {
    let sig = &decl.sig;
    if let syn::ReturnType::Type(_, ty) = &sig.output {
        return Err(syn::Error::new_spanned(
            ty,
            "a plugin point declares no return type: every implementation returns an `Element`",
        ));
    }
    let params = params(sig, "a plugin point")?;
    let name = &sig.ident;
    let props = format_ident!("{}Props", name);
    let vis = &decl.vis;
    let attrs = &decl.attrs;
    let names: Vec<&syn::Ident> = params.iter().map(|(n, _)| n).collect();
    let types: Vec<&Type> = params.iter().map(|(_, t)| t).collect();
    let props_doc = format!("The props of [`{name}`]: what each implementation receives.");
    Ok(quote! {
        #(#attrs)*
        #vis struct #name;

        #[doc = #props_doc]
        #vis struct #props {
            #( pub #names: #types, )*
        }

        ::runtime_vocabulary::__plugin_point!(#name, #props, [#(#names: #types),*]);
    })
}

/// `#[implements(Point, name = "…")]`'s arguments.
struct ImplementsAttr {
    point: syn::Path,
    name: Option<syn::LitStr>,
}

impl Parse for ImplementsAttr {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let point: syn::Path = input.parse()?;
        let mut name = None;
        while input.parse::<Option<syn::Token![,]>>()?.is_some() {
            if input.is_empty() {
                break;
            }
            let key: syn::Ident = input.parse()?;
            if key != "name" {
                return Err(syn::Error::new_spanned(key, "unexpected argument; only `name = \"…\"` is supported"));
            }
            input.parse::<syn::Token![=]>()?;
            name = Some(input.parse()?);
        }
        Ok(ImplementsAttr { point, name })
    }
}

/// `#[implements]`.
pub(crate) fn implements(attr: TokenStream2, item: TokenStream2) -> TokenStream2 {
    let attr: ImplementsAttr = match syn::parse2(attr) {
        Ok(a) => a,
        Err(e) => {
            return syn::Error::new(e.span(), format!("{e}: write `#[implements(Point, name = \"…\")]`")).to_compile_error()
        }
    };
    let item_fn: ItemFn = match syn::parse2(item) {
        Ok(f) => f,
        Err(e) => return e.to_compile_error(),
    };
    match expand_implements(attr, item_fn) {
        Ok(out) => out,
        Err(e) => e.to_compile_error(),
    }
}

fn expand_implements(attr: ImplementsAttr, mut item_fn: ItemFn) -> syn::Result<TokenStream2> {
    let params = params(&item_fn.sig, "an implementation")?;
    let f = item_fn.sig.ident.clone();
    let name = match &attr.name {
        Some(lit) => {
            let v = lit.value();
            if v.is_empty() || v.contains(['\n', '\t']) {
                return Err(syn::Error::new_spanned(lit, "an implementation's name is one non-empty line"));
            }
            v
        }
        None => f.to_string(),
    };
    let point = &attr.point;
    let names: Vec<&syn::Ident> = params.iter().map(|(n, _)| n).collect();
    // The same rewrite a component body gets (direct `text(…)` calls), and
    // `Element` coercion of the tail.
    crate::reactivity::rewrite(&mut item_fn);
    item_fn.attrs.push(syn::parse_quote!(#[allow(non_snake_case)]));
    Ok(quote! {
        #item_fn

        ::runtime_vocabulary::__point_check!(#point, #f, [#(#names),*]);

        ::runtime_vocabulary::__remote_guest_split! {
            bundle: {
                ::runtime_vocabulary::__point_export!(#point, #f, #name, [#(#names),*]);
            }
            app: {}
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_point_emits_its_type_props_and_impl() {
        let out = plugin_point(
            TokenStream2::new(),
            quote! {
                /// A tab.
                pub fn PreviewTab(session: ReadSignal<Head>, width: ReadSignal<f32>);
            },
        )
        .to_string();
        assert!(out.contains("pub struct PreviewTab ;"), "{out}");
        assert!(out.contains("pub struct PreviewTabProps { pub session : ReadSignal < Head > , pub width : ReadSignal < f32 > , }"), "{out}");
        assert!(out.contains("__plugin_point ! (PreviewTab , PreviewTabProps"), "{out}");
        assert!(out.contains("A tab."), "the docs go on the point's type: {out}");
    }

    #[test]
    fn a_point_with_a_body_return_type_or_generics_is_refused() {
        let with_body = plugin_point(TokenStream2::new(), quote! { pub fn P(a: u8) {} }).to_string();
        assert!(with_body.contains("without a body"), "{with_body}");
        let returns = plugin_point(TokenStream2::new(), quote! { pub fn P(a: u8) -> Element; }).to_string();
        assert!(returns.contains("no return type"), "{returns}");
        let generic = plugin_point(TokenStream2::new(), quote! { pub fn P<T>(a: T); }).to_string();
        assert!(generic.contains("can't be generic"), "{generic}");
    }

    #[test]
    fn an_implementation_checks_and_exports_under_its_name() {
        let out = implements(
            quote! { lumicode::PreviewTab, name = "pr" },
            quote! { fn PullRequestTab(session: ReadSignal<Head>, width: ReadSignal<f32>) -> Element { todo!() } },
        )
        .to_string();
        assert!(out.contains("fn PullRequestTab"), "the function stays: {out}");
        assert!(out.contains("__point_check ! (lumicode :: PreviewTab , PullRequestTab , [session , width])"), "{out}");
        assert!(out.contains("__point_export ! (lumicode :: PreviewTab , PullRequestTab , \"pr\" , [session , width])"), "{out}");
        assert!(out.contains("__remote_guest_split"), "exports only in a bundle build: {out}");
        assert!(!out.contains("cfg ("), "no raw cfg: {out}");
    }

    #[test]
    fn an_implementation_is_named_after_its_function_by_default() {
        let out = implements(quote! { PreviewTab }, quote! { fn Checks() -> Element { todo!() } }).to_string();
        assert!(out.contains("\"Checks\""), "{out}");
    }

    #[test]
    fn an_implementation_with_a_bad_name_or_argument_is_refused() {
        let empty = implements(quote! { P, name = "" }, quote! { fn F() -> Element { todo!() } }).to_string();
        assert!(empty.contains("non-empty line"), "{empty}");
        let other = implements(quote! { P, title = "x" }, quote! { fn F() -> Element { todo!() } }).to_string();
        assert!(other.contains("only `name"), "{other}");
    }
}
