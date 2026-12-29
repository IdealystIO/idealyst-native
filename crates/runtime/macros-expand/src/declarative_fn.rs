//! `#[declarative_fn]`: a function a declarative component's handler may
//! call (docs/specs/3868-design-primitives.md §8.6, D-49).
//!
//! The function is emitted unchanged. Beside it goes a module of its name,
//! the `#[robot_fn]` and `#[host_fn]` convention, holding the constant
//! `#[component(declarative)]` checks at each call
//! (`runtime_vocabulary::declarative::DeclarativeFn`):
//!
//! ```ignore
//! #[declarative_fn]
//! pub fn save_profile(id: String) { … }
//! // adds
//! pub mod save_profile { pub const __IDEALYST_DECLARATIVE_FN: MarkedFn = MarkedFn; }
//! ```
//!
//! The module and the function share the name in two namespaces, so one
//! `use` brings both and the check works through any import.
//!
//! Under `catalog` it registers a `DeclarativeFnEntry`: the function's
//! path, its action name, its doc and its arguments in the format's types,
//! which is how the design check knows a function without running it.
//!
//! What a definition can't call is refused here, at the marker: a generic,
//! `async` or `unsafe` function, a method, an argument with no form in the
//! format, more arguments than a handler passes, and a function that
//! returns a value (nothing answers a handler, D-45).

use proc_macro2::TokenStream as TokenStream2;
use quote::quote;
use syn::spanned::Spanned;
use syn::{FnArg, ItemFn, Pat, ReturnType, Type};

/// The most arguments a handler's call passes (`runtime_vocabulary::event`'s
/// `__CallTarget` impls).
const MAX_ARGS: usize = 6;

/// `name = "toast.show"`, or empty.
fn parse_action(attr: TokenStream2) -> syn::Result<String> {
    if attr.is_empty() {
        return Ok(String::new());
    }
    let meta: syn::MetaNameValue = syn::parse2(attr)?;
    if !meta.path.is_ident("name") {
        return Err(syn::Error::new_spanned(&meta.path, "#[declarative_fn] takes only `name = \"group.action\"`"));
    }
    let refuse = |at: &syn::Expr| {
        Err(syn::Error::new_spanned(
            at,
            "#[declarative_fn]: `name` is a dotted action name in lower snake case, such as \"toast.show\"; \
             leave it out for a function called by its path",
        ))
    };
    let syn::Expr::Lit(syn::ExprLit { lit: syn::Lit::Str(s), .. }) = &meta.value else { return refuse(&meta.value) };
    let name = s.value();
    // Each part is a segment of the Rust path `action::toast::show`.
    let part = |p: &str| {
        p.starts_with(|c: char| c.is_ascii_lowercase())
            && p.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
            && syn::parse_str::<syn::Ident>(p).is_ok()
    };
    if name.contains('.') && name.split('.').all(part) {
        Ok(name)
    } else {
        refuse(&meta.value)
    }
}

pub(crate) fn expand(attr: TokenStream2, func: ItemFn) -> syn::Result<TokenStream2> {
    let action = parse_action(attr)?;
    let sig = &func.sig;
    if !sig.generics.params.is_empty() || sig.generics.where_clause.is_some() {
        return Err(syn::Error::new_spanned(
            &sig.generics,
            "#[declarative_fn] can't be generic: a definition names no Rust types",
        ));
    }
    if let Some(a) = &sig.asyncness {
        return Err(syn::Error::new_spanned(
            a,
            "#[declarative_fn] can't be async: nothing awaits a handler's call. Start the work from a plain \
             function and give the outcome back to the component as props",
        ));
    }
    if let Some(u) = &sig.unsafety {
        return Err(syn::Error::new_spanned(u, "#[declarative_fn] can't be unsafe"));
    }
    if let Some(v) = &sig.variadic {
        return Err(syn::Error::new_spanned(v, "#[declarative_fn] can't be variadic"));
    }
    if let ReturnType::Type(_, ty) = &sig.output {
        if !matches!(&**ty, Type::Tuple(t) if t.elems.is_empty()) {
            return Err(syn::Error::new(
                ty.span(),
                "#[declarative_fn] returns nothing: a handler calls it, and nothing answers a handler. Give the \
                 outcome back to the component as props",
            ));
        }
    }
    if let Some(extra) = sig.inputs.iter().nth(MAX_ARGS) {
        return Err(syn::Error::new_spanned(
            extra,
            format!("#[declarative_fn] takes at most {MAX_ARGS} arguments; group them in a record"),
        ));
    }

    let mut args: Vec<(String, String, &'static str)> = Vec::new();
    for input in &sig.inputs {
        let pt = match input {
            FnArg::Receiver(r) => {
                return Err(syn::Error::new_spanned(r, "#[declarative_fn] goes on a free function: a definition calls it by path"))
            }
            FnArg::Typed(pt) => pt,
        };
        let Pat::Ident(pi) = &*pt.pat else {
            return Err(syn::Error::new_spanned(&pt.pat, "#[declarative_fn]: each parameter needs a plain name"));
        };
        let ty = runtime_macros_declarative::props::argument_type(&pt.ty).map_err(|e| {
            syn::Error::new(e.span(), format!("#[declarative_fn] argument `{}`: {e}", pi.ident))
        })?;
        let number = runtime_macros_declarative::props::number_type(&pt.ty).unwrap_or("");
        args.push((pi.ident.to_string(), ty.to_string(), number));
    }

    let ident = &sig.ident;
    let vis = &func.vis;
    // The attributes that decide whether the function exists decide the
    // same for its module and its entry.
    let cfgs: Vec<&syn::Attribute> = func.attrs.iter().filter(|a| a.path().is_ident("cfg")).collect();
    let entry = catalog_entry(&func, &action, &args, &cfgs);
    Ok(quote! {
        #func

        #(#cfgs)*
        #[doc(hidden)]
        #[allow(dead_code, non_snake_case)]
        #vis mod #ident {
            pub const __IDEALYST_DECLARATIVE_FN: ::runtime_vocabulary::declarative::MarkedFn =
                ::runtime_vocabulary::declarative::MarkedFn;
        }

        #entry
    })
}

#[cfg(not(feature = "catalog"))]
fn catalog_entry(_: &ItemFn, _: &str, _: &[(String, String, &str)], _: &[&syn::Attribute]) -> TokenStream2 {
    TokenStream2::new()
}

#[cfg(feature = "catalog")]
fn catalog_entry(func: &ItemFn, action: &str, args: &[(String, String, &str)], cfgs: &[&syn::Attribute]) -> TokenStream2 {
    let name = func.sig.ident.to_string();
    let doc = runtime_macros_declarative::doc_text(&func.attrs);
    let args = args.iter().map(|(name, ty, number)| {
        quote! { ::runtime_core::__mcp::DeclarativeFnArg { name: #name, ty: #ty, number: #number } }
    });
    quote! {
        #(#cfgs)*
        ::runtime_core::__mcp::inventory::submit! {
            ::runtime_core::__mcp::DeclarativeFnEntry {
                module_path: module_path!(),
                name: #name,
                action: #action,
                doc: #doc,
                args: &[ #(#args),* ],
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(attr: TokenStream2, item: TokenStream2) -> syn::Result<String> {
        expand(attr, syn::parse2(item).unwrap()).map(|t| t.to_string().chars().filter(|c| !c.is_whitespace()).collect())
    }

    #[test]
    fn keeps_the_function_and_adds_the_checked_constant() {
        let s = run(quote!(), quote! { pub(crate) fn save(id: String, form: SignupForm) { go(id, form) } }).unwrap();
        assert!(s.starts_with("pub(crate)fnsave(id:String,form:SignupForm){go(id,form)}"), "{s}");
        assert!(s.contains("pub(crate)modsave{pubconst__IDEALYST_DECLARATIVE_FN:"), "{s}");
    }

    #[test]
    fn a_cfgd_functions_module_is_cfgd_too() {
        let s = run(quote!(), quote! { #[cfg(feature = "x")] fn save() {} }).unwrap();
        assert!(s.contains("#[cfg(feature=\"x\")]#[doc(hidden)]"), "{s}");
    }

    #[cfg(feature = "catalog")]
    #[test]
    fn registers_its_arguments_in_the_formats_types() {
        let s = run(
            quote!(name = "toast.show"),
            quote! {
                /// Shows a toast.
                fn show(message: String, tags: Vec<String>, form: SignupForm, n: u32) {}
            },
        )
        .unwrap();
        assert!(s.contains("action:\"toast.show\",doc:\"Showsatoast.\""), "{s}");
        for (name, ty) in [
            ("message", r#""\"text\"""#),
            ("tags", r#""{\"list\":\"text\"}""#),
            ("form", r#""{\"record_type\":\"SignupForm\"}""#),
            ("n", r#""\"number\"""#),
        ] {
            assert!(s.contains(&format!("name:\"{name}\",ty:{ty}")), "{name}: {s}");
        }
        assert!(s.contains(r#"name:"n",ty:"\"number\"",number:"u32""#), "the number's Rust type: {s}");
    }

    #[test]
    fn what_a_definition_cannot_call_is_refused_at_the_marker() {
        for (attr, item, needle) in [
            (quote!(), quote! { fn f<T>(x: T) {} }, "generic"),
            (quote!(), quote! { fn f(x: impl Into<String>) {} }, "owned type"),
            (quote!(), quote! { fn f(&self) {} }, "free function"),
            (quote!(), quote! { fn f(s: &str) {} }, "owned value"),
            (quote!(), quote! { fn f(s: Reactive<String>) {} }, "the value itself"),
            (quote!(), quote! { fn f(s: Option<String>) {} }, "no model form"),
            (quote!(), quote! { fn f(e: Element) {} }, "no model form"),
            (quote!(), quote! { fn f(done: Rc<dyn Fn()>) {} }, "no model form"),
            (quote!(), quote! { fn f((a, b): (u8, u8)) {} }, "plain name"),
            (quote!(), quote! { unsafe fn f() {} }, "unsafe"),
            (quote!(), quote! { async fn f() {} }, "async"),
            (quote!(), quote! { fn f() -> String { String::new() } }, "returns nothing"),
            (quote!(), quote! { fn f(a: u8, b: u8, c: u8, d: u8, e: u8, g: u8, h: u8) {} }, "at most 6"),
            (quote!(label = "x"), quote! { fn f() {} }, "only `name"),
            (quote!(name = "show"), quote! { fn f() {} }, "dotted"),
            (quote!(name = "toast.Show"), quote! { fn f() {} }, "dotted"),
            (quote!(name = "toast."), quote! { fn f() {} }, "dotted"),
        ] {
            let err = run(attr, item).unwrap_err().to_string();
            assert!(err.contains(needle), "expected {needle:?} in: {err}");
        }
        assert!(run(quote!(), quote! { fn f() -> () {} }).is_ok(), "a written-out unit");
    }
}
