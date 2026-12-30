//! `#[component(remote)]`: one component source, compiled three ways.
//!
//! - **Bundle build** (`--cfg idealyst_stream_guest`): the body compiles
//!   (into `__<Name>_remote_body`), and a `#[no_mangle]` mount export
//!   `__idealyst_remote_<Name>` decodes the props the app sent and returns
//!   the encoded tree (`runtime_vocabulary::remote::bundle::__mount`).
//! - **Native app build**: the body is NOT compiled in. The component's fn
//!   sends its props (`RemoteProp::send` — signals cross as handles into the
//!   app's graph, plain values by value) and mounts the component from the
//!   installed bundle (`runtime_vocabulary::remote::host::__mount_remote`).
//! - **Web app build**: the body compiles as for any component — remote is
//!   a native mechanism, and web ships proper bundles.
//! - **Native app build with the vocabulary's `remote-inline` feature**: the
//!   body compiles and runs in-process, as on web — the same source as
//!   native code (to measure a remote component against itself, or debug it
//!   without the bundle). Picked by `__remote_native_body!`, so it follows
//!   the vocabulary's feature and the component's crate declares no cfg.
//!
//! Everything else (`#[component]`'s props struct, `ui!` dispatch, scope
//! wrapping) is the ordinary emission: the rewritten fn goes back through
//! it, so `ui! { Greeting(name = …, count = …) }` reads the same either way.
//!
//! Props are taken as DECLARED: a remote component's parameters are not
//! wrapped `Reactive<T>`. A plain value is fixed at mount; for a live
//! value, declare `ReadSignal<T>` (or `Signal<T>` for two-way). That makes
//! what crosses explicit: a handle into the app's graph, or a copy.

use crate::inline_props::PropArg;
use proc_macro2::TokenStream as TokenStream2;
use quote::{format_ident, quote};
use syn::{FnArg, ItemFn, Pat, Type};

/// Rewrite `item_fn` for remote emission. Returns the rewritten component fn
/// (to go through the ordinary `#[component]` emission) and the extra items
/// (the body fn and the mount export) to emit beside it.
pub(crate) fn prepare(mut item_fn: ItemFn) -> syn::Result<(ItemFn, TokenStream2)> {
    if !item_fn.sig.generics.params.is_empty() {
        return Err(syn::Error::new_spanned(
            &item_fn.sig.generics,
            "#[component(remote)] components can't be generic: the bundle exports one \
             monomorphic mount per component",
        ));
    }
    if crate::methods_block::has_method_fns(&item_fn) {
        return Err(syn::Error::new_spanned(
            &item_fn.sig.ident,
            "#[method] fns can't cross to a remote component yet: their handle would have to \
             call into the bundle",
        ));
    }
    let name = item_fn.sig.ident.clone();
    let name_str = name.to_string();
    let body_fn = format_ident!("__{}_remote_body", name);
    let export_fn = format_ident!("__idealyst_remote_{}", name);

    let mut params: Vec<(syn::Ident, Type)> = Vec::new();
    for input in item_fn.sig.inputs.iter_mut() {
        let FnArg::Typed(pt) = input else {
            return Err(syn::Error::new_spanned(input, "components are free functions"));
        };
        let Pat::Ident(pi) = &*pt.pat else {
            return Err(syn::Error::new_spanned(&pt.pat, "remote component props must be plain identifiers"));
        };
        if pt.attrs.iter().any(|a| a.path().is_ident("prop")) {
            return Err(syn::Error::new_spanned(
                &pt.pat,
                "#[prop(...)] isn't supported on a remote component's props yet: they are taken \
                 as declared (declare `ReadSignal<T>` for a live value)",
            ));
        }
        // Taken as declared: never wrapped `Reactive<T>` (see module docs).
        pt.attrs.push(syn::parse_quote!(#[prop(static)]));
        params.push((pi.ident.clone(), (*pt.ty).clone()));
    }
    let names: Vec<&syn::Ident> = params.iter().map(|(n, _)| n).collect();
    let types: Vec<&Type> = params.iter().map(|(_, t)| t).collect();

    // The body, as its own fn, compiled only where it runs. Same parameter
    // list (without the `#[prop]` / doc attrs), same reactivity rewrite the
    // component fn would have had.
    let mut body = item_fn.clone();
    body.sig.ident = body_fn.clone();
    body.vis = syn::Visibility::Inherited;
    body.attrs.retain(|a| !a.path().is_ident("doc"));
    for input in body.sig.inputs.iter_mut() {
        if let FnArg::Typed(pt) = input {
            pt.attrs.clear();
        }
    }
    crate::reactivity::rewrite(&mut body);

    // Which build compiles the body is the vocabulary's call
    // (`__remote_component!`), so the component's crate declares no cfg. A
    // native app build mounts from the bundle, unless the vocabulary's
    // `remote-inline` feature runs the body in-process instead
    // (`__remote_native_body!`; see the module docs).
    item_fn.block = Box::new(syn::parse_quote! {{
        let __remote_tree = ::runtime_vocabulary::__remote_component! {
            body: { #body_fn(#(#names),*) }
            native: {
                ::runtime_vocabulary::__remote_native_body! {
                    inline: { #body_fn(#(#names),*) }
                    mount: {
                        ::runtime_vocabulary::remote::host::__mount_remote(
                            #name_str,
                            ::core::concat!(::core::module_path!(), "::", #name_str),
                            move |__out: &mut ::std::vec::Vec<u8>, __keep: &mut ::runtime_vocabulary::remote::host::Keep| {
                                #(::runtime_vocabulary::remote::RemoteProp::send(&#names, __out, __keep);)*
                            },
                        )
                    }
                }
            }
        };
        __remote_tree
    }});

    let extra = quote! {
        ::runtime_vocabulary::__remote_component! {
            body: {
                #[allow(non_snake_case)]
                #body
            }
            native: {
                ::runtime_vocabulary::__remote_native_body! {
                    inline: {
                        #[allow(non_snake_case)]
                        #body
                    }
                    mount: {
                        // What the app sends, for the release check against
                        // what a bundle's mount export decodes.
                        ::runtime_vocabulary::__remote_mount_entry!(
                            ::core::concat!(::core::module_path!(), "::", #name_str),
                            [#(#names: #types),*]
                        );
                    }
                }
            }
        }

        ::runtime_vocabulary::__remote_guest_split! {
            bundle: {
                /// The bundle's mount export for this remote component, keyed
                /// by its path (`__idealyst_remote_<module_path>::<Name>`):
                /// two remote components may share a name in different
                /// modules. The bundle compiles the app's source under the
                /// app's crate name, so both sides spell the same path.
                #[unsafe(export_name = ::core::concat!("__idealyst_remote_", ::core::module_path!(), "::", #name_str))]
                #[allow(non_snake_case)]
                pub extern "C" fn #export_fn(_ptr: u32, len: u32) -> i64 {
                    ::runtime_vocabulary::__remote_mount_site!(
                        ::core::concat!(::core::module_path!(), "::", #name_str),
                        [#(#names: #types),*]
                    );
                    ::runtime_vocabulary::remote::bundle::__mount(len, |__in: &mut &[u8]| {
                        #(let #names = <#types as ::runtime_vocabulary::remote::RemoteProp>::receive(__in);)*
                        #name(#(#names),*)
                    })
                }
            }
            app: {}
        }
    };
    Ok((item_fn, extra))
}

/// What [`import_split`] adds to a component's emission.
#[derive(Default)]
pub(crate) struct Import {
    /// The app-side registration (`__remote_app_component!`), a sibling item.
    pub(crate) registration: TokenStream2,
    /// For the explicit-props form: the import key, so its `BuildElement`
    /// can send the props by value in a bundle build.
    pub(crate) explicit_name: Option<TokenStream2>,
}

/// A component NOT marked `remote` lives in the app binary. In a bundle
/// build (`--cfg idealyst_stream_guest`) its body is not compiled: the fn
/// sends its props and imports the app's copy by name
/// (`runtime_vocabulary::__remote_import!`). In a native app it registers
/// itself (`__remote_app_component!`). Both expand to nothing unless the
/// build hosts or is a remote bundle, so apps without remote components get
/// no code.
///
/// Components whose shape can't be imported (generic, `lazy`, `#[method]`,
/// a non-`Element` return, a parameter list that is neither inline props
/// nor one props struct) are left as they are — compiled into a bundle that
/// uses them.
pub(crate) fn import_split(
    item_fn: &mut ItemFn,
    attr: &crate::component_attr::ComponentAttr,
    inline: Option<&[PropArg]>,
    has_methods: bool,
) -> Import {
    let Some(key) = import_key(item_fn, attr, has_methods) else {
        return Import::default();
    };
    let name = item_fn.sig.ident.clone();
    let name_str = name.to_string();
    let sym = table_symbol("component", &name_str, name.span());

    let (stub, registration, explicit) = if let Some(args) = inline {
        let props = format_ident!("{}Props", name);
        let inits = args.iter().map(PropArg::field_init);
        // A bundle's `ui!` can't leave a required prop out, but the installed
        // bundle may be older than the app. That is the bundle's error, so it
        // is returned to the host (which reports it) rather than panicking.
        let call_args = args.iter().map(|a| {
            let message = format!(
                "`{name_str}`'s required prop `{}` was not sent by the bundle — rebuild the \
                 bundle against this app",
                a.name
            );
            a.pass(&quote!(__p), |field| {
                quote! { #field.ok_or_else(|| ::std::string::String::from(#message))? }
            })
        });
        (
            quote! { ::runtime_vocabulary::__remote_import!(#key, #props, #props { #(#inits),* }) },
            quote! {
                ::runtime_vocabulary::__remote_app_component!(
                    @table #sym, #key, #props, <#props as ::runtime_core::BuildElement>::defaults(), |__p| #name(#(#call_args),*)
                );
            },
            false,
        )
    } else if item_fn.sig.inputs.is_empty() {
        (
            quote! { ::runtime_vocabulary::__remote_import!(#key, (), ()) },
            quote! { ::runtime_vocabulary::__remote_app_component!(@table #sym, #key, (), (), |__p| { let () = __p; #name() }); },
            false,
        )
    } else {
        let Some((param, path, by_ref)) = single_props_param(&item_fn.sig) else {
            return Import::default();
        };
        let stub = if by_ref {
            quote! {{
                let _ = #param;
                ::core::panic!(
                    "`{}` is an app component: a remote component uses it through `ui!`, not by calling it",
                    #name_str
                )
            }}
        } else {
            quote! { ::runtime_vocabulary::__remote_import!(#key, #path, #param) }
        };
        let amp = if by_ref { quote!(&) } else { quote!() };
        (
            stub,
            quote! {
                ::runtime_vocabulary::__remote_app_component!(
                    @table #sym, #key, #path, <#path as ::runtime_core::BuildElement>::defaults(), |__p| #name(#amp __p)
                );
            },
            true,
        )
    };

    // Swap the body by build kind, chosen by the vocabulary's flag
    // (`__remote_guest_split!`), so the component's crate declares no cfg
    // of its own. The body goes into the macro call as tokens: syn doesn't
    // re-parse it (a macro call stays opaque to syn), and the re-parse is
    // the cost that matters for expansion time (see
    // `wrap_component_body_new_core`). `app_expr:` takes the body's brace
    // group as ONE token tree, so the macro hands it back without walking
    // it token by token (`app:` would, to splice its contents).
    let body = std::mem::replace(&mut *item_fn.block, syn::Block { brace_token: Default::default(), stmts: Vec::new() });
    *item_fn.block = syn::parse_quote!({
        let __remote_tree: ::runtime_core::Element = ::runtime_vocabulary::__remote_guest_split! {
            bundle: { #stub }
            app_expr: #body
        };
        __remote_tree
    });
    Import { registration, explicit_name: explicit.then_some(key) }
}

/// The name a bundle imports this app component by (`module_path::Name`),
/// or `None` when its shape can't be imported (see [`import_split`]).
/// Decided once, before the inline-props glue is generated, so the glue's
/// `BuildElement::build_set` and the import agree.
pub(crate) fn import_key(
    item_fn: &ItemFn,
    attr: &crate::component_attr::ComponentAttr,
    has_methods: bool,
) -> Option<TokenStream2> {
    if attr.lazy || attr.no_import || has_methods || !item_fn.sig.generics.params.is_empty() || !returns_element(item_fn) {
        return None;
    }
    let name_str = item_fn.sig.ident.to_string();
    Some(quote! { ::core::concat!(::core::module_path!(), "::", #name_str) })
}

/// The name of an app item's wasm32 registration export
/// (`runtime_vocabulary::remote::table`), as the two literals
/// `__remote_table_entry!` joins around the module path:
/// `"__idealyst_table_<kind>__<hash>__" "<name>"` names the export
/// `__idealyst_table_<kind>__<hash>__<module_path>::<name>`. The path is the
/// one the item is registered under (`module_path::Name`), so the web build
/// reads which component an export is, and applies an app's
/// `plugin_components` list, from the name alone. The table a web build
/// installs names these exports, read back from the linked module, so a
/// name only has to be unique within one link and stable from one build to
/// the next. The hash covers the file `at` is in, not its line: a table
/// names the previous build's exports, and moving an item down a line must
/// not rename it (the table would name a symbol that no longer exists). It
/// keeps two copies of one crate (two versions in one graph) from exporting
/// one name twice.
pub(crate) fn table_symbol(kind: &str, name: &str, at: proc_macro2::Span) -> TokenStream2 {
    table_symbol_salted(kind, name, at, "")
}

/// [`table_symbol`] with `salt` in the hash too: for a registration made
/// inside a `macro_rules!` expansion, where the name says little and the
/// arguments' text tells two registrations apart.
pub(crate) fn table_symbol_salted(kind: &str, name: &str, at: proc_macro2::Span, salt: &str) -> TokenStream2 {
    // FNV-1a: stable across toolchains and runs, unlike `DefaultHasher`.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let written = at.file();
    let file = hashed_path(
        &written,
        std::env::var("OUT_DIR").ok().as_deref(),
        &std::env::var("CARGO_PKG_VERSION").unwrap_or_default(),
    );
    for b in format!("{file}:{salt}").bytes() {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    let prefix = format!("__idealyst_table_{kind}__{hash:016x}__");
    quote! { #prefix #name }
}

/// `file` as [`table_symbol`] hashes it. A file the build script wrote and
/// the crate `include!`s is under `OUT_DIR`, whose name carries the build's
/// unit hash: hashed as written, the symbol was renamed by any change to the
/// crate's version, features or dependencies, and the previous build's table
/// then failed the next link with an undefined symbol. The version stays, so
/// two versions of one crate in a link keep two names.
fn hashed_path<'a>(file: &'a str, out_dir: Option<&str>, version: &str) -> std::borrow::Cow<'a, str> {
    match out_dir.filter(|d| !d.is_empty()).and_then(|d| file.strip_prefix(d)) {
        Some(rest) => format!("$OUT_DIR@{version}{rest}").into(),
        None => file.into(),
    }
}

/// `__remote_key_table!(path::to::__remote_key; $ty, |v| $key, $value)`:
/// the call `path::to::__remote_key!(@table <name>, $ty, |v| $key, $value)`,
/// with a registration export name minted here. For a keyed value declared
/// by a `macro_rules!` (idea-theme's `tone!`), which has no span of its own
/// to hash; the name is salted with the arguments' text, so two values
/// registered from one macro call get two names.
pub(crate) fn remote_key_table(input: TokenStream2) -> syn::Result<TokenStream2> {
    let mut tokens = input.into_iter();
    let mut path = TokenStream2::new();
    for tt in tokens.by_ref() {
        if matches!(&tt, proc_macro2::TokenTree::Punct(p) if p.as_char() == ';') {
            break;
        }
        path.extend([tt]);
    }
    let args: TokenStream2 = tokens.collect();
    let at = args.clone().into_iter().last().map(|t| t.span()).ok_or_else(|| {
        syn::Error::new(proc_macro2::Span::call_site(), "expected `path::to::__remote_key; ty, |v| key, value`")
    })?;
    let sym = table_symbol_salted("keyed", "key", at, &args.to_string());
    Ok(quote! { #path!(@table #sym, #args); })
}

/// The `BuildElement` overrides a bundle build gives an imported app
/// component (`__remote_build_set!`): send only the fields the call site set,
/// and the app fills the rest from its own defaults.
pub(crate) fn build_set_override(name: &syn::Ident, props: &TokenStream2) -> TokenStream2 {
    let name = name.to_string();
    quote! { ::runtime_vocabulary::__remote_build_set!(#name, #props); }
}

/// `fn Foo(props: FooProps)` / `fn Foo(props: &FooProps)`: the param, the
/// props type, and whether it is taken by reference.
fn single_props_param(sig: &syn::Signature) -> Option<(syn::Ident, TokenStream2, bool)> {
    if sig.inputs.len() != 1 {
        return None;
    }
    let FnArg::Typed(pt) = &sig.inputs[0] else { return None };
    let Pat::Ident(pi) = &*pt.pat else { return None };
    match &*pt.ty {
        Type::Reference(r) => match &*r.elem {
            Type::Path(p) => {
                let path = &p.path;
                Some((pi.ident.clone(), quote!(#path), true))
            }
            _ => None,
        },
        Type::Path(p) => {
            let path = &p.path;
            Some((pi.ident.clone(), quote!(#path), false))
        }
        _ => None,
    }
}

fn returns_element(item_fn: &ItemFn) -> bool {
    let syn::ReturnType::Type(_, ty) = &item_fn.sig.output else { return false };
    let normalized: String = quote!(#ty).to_string().chars().filter(|c| !c.is_whitespace()).collect();
    matches!(normalized.as_str(), "Element" | "runtime_core::Element" | "::runtime_core::Element")
}

/// The mount export's name for component `name` — what the host's loader
/// calls. Kept in one place for both sides.
#[cfg(test)]
pub(crate) fn export_name(name: &str) -> String {
    format!("__idealyst_remote_{name}")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #3967: the struct holds a required prop as `Option<T>`. The bundle
    /// stub (compiled only under `--cfg idealyst_stream_guest`, so no native
    /// test reaches it) wraps it, and the app's registration unwraps it.
    #[test]
    fn regression_import_of_a_required_prop_converts_both_ways_3967() {
        let mut item_fn: ItemFn = syn::parse_quote! {
            fn Row(#[prop(required)] member: Member, label: String) -> Element { body() }
        };
        let attr = crate::component_attr::parse_component_attr(Default::default()).unwrap();
        let glue = crate::inline_props::try_expand(&mut item_fn, &attr, None).unwrap().unwrap();
        let import = import_split(&mut item_fn, &attr, Some(&glue.args), false);
        let squash = |t: String| t.replace(' ', "");
        let block = &item_fn.block;
        let stub = squash(quote!(#block).to_string());
        assert!(stub.contains("member:::core::option::Option::Some(member),label}"), "{stub}");
        let registration = squash(import.registration.to_string());
        assert!(registration.contains("Row(__p.member.ok_or_else("), "{registration}");
        assert!(registration.contains("?,__p.label)"), "{registration}");
    }

    /// A registration export's name is two literals: a prefix carrying the
    /// kind and a hash of the file and salt alone, and the item's name
    /// (`__remote_table_entry!` puts the module path between them). The same
    /// item gets the same name on every build, so the previous build's table
    /// still links after an edit that moves it.
    #[test]
    fn table_symbols_are_a_stable_prefix_and_the_item_name() {
        let at = proc_macro2::Span::call_site();
        let a = table_symbol("component", "Card", at).to_string();
        let (prefix, item) = a.split_once(' ').expect("two literals");
        assert!(prefix.starts_with("\"__idealyst_table_component__") && prefix.ends_with("__\""), "{a}");
        let hash = &prefix["\"__idealyst_table_component__".len()..prefix.len() - "__\"".len()];
        assert!(hash.len() == 16 && hash.chars().all(|c| c.is_ascii_hexdigit()), "{a}");
        assert_eq!(item, "\"Card\"");
        assert_eq!(a, table_symbol("component", "Card", at).to_string());
        assert_ne!(a, table_symbol("component", "Tag", at).to_string());
        assert_ne!(
            table_symbol_salted("keyed", "key", at, "ToneRef::from(Primary)").to_string(),
            table_symbol_salted("keyed", "key", at, "ToneRef::from(Danger)").to_string(),
            "two values one macro call registers get two names"
        );
    }

    /// #4205: `design-preview` includes its `RouteFrame` from `OUT_DIR`, so
    /// each build with another unit hash renamed its registration.
    #[test]
    fn regression_4205_a_generated_files_symbol_keeps_its_name_across_builds() {
        let at = |dir: &str, version: &str| hashed_path(&format!("{dir}/frame.rs"), Some(dir), version).into_owned();
        assert_eq!(at("/t/build/app-1111/out", "1.0.0"), at("/t/build/app-2222/out", "1.0.0"));
        assert_ne!(at("/t/build/app-1111/out", "1.0.0"), at("/t/build/app-1111/out", "2.0.0"));
        // Every other file is hashed as written.
        assert_eq!(hashed_path("src/web.rs", Some("/t/build/app-1111/out"), "1.0.0"), "src/web.rs");
        assert_eq!(hashed_path("src/web.rs", None, "1.0.0"), "src/web.rs");
    }

    /// `__remote_key_table!(path; args)` calls `path!` with a minted
    /// `@table` name and the arguments as they came.
    #[test]
    fn remote_key_table_forwards_with_a_minted_name() {
        let out = remote_key_table(quote! { crate::__vocab::__remote_key; Ref, |v| v.0.key(), Ref::from(Primary) })
            .unwrap()
            .to_string();
        assert!(out.starts_with("crate :: __vocab :: __remote_key ! (@ table \"__idealyst_table_keyed__"), "{out}");
        assert!(out.ends_with(", Ref , | v | v . 0 . key () , Ref :: from (Primary)) ;"), "{out}");
        assert!(remote_key_table(quote! { path; }).is_err(), "no arguments");
    }

    #[test]
    fn emits_a_body_fn_a_stub_and_an_export() {
        let f: ItemFn = syn::parse_quote! {
            /// Docs.
            fn Greeting(name: String, count: ReadSignal<i64>) -> Element {
                ui! { text { "{name}" } }
            }
        };
        let (component, extra) = prepare(f).unwrap();
        let component = quote!(#component).to_string();
        let extra = extra.to_string();
        assert!(component.contains("__Greeting_remote_body (name , count)"), "{component}");
        assert!(component.contains("__mount_remote"), "{component}");
        assert!(component.contains("prop (static)"), "params are taken as declared: {component}");
        assert!(extra.contains(&export_name("Greeting")), "{extra}");
        assert!(extra.contains("fn __Greeting_remote_body"), "{extra}");
        assert!(extra.contains("RemoteProp > :: receive"), "{extra}");
        // The native build's choice between running the body in-process and
        // mounting it is the vocabulary's (`remote-inline`), in both places.
        assert!(component.contains("__remote_native_body"), "{component}");
        assert!(extra.contains("__remote_native_body"), "{extra}");
    }

    /// Regression: the emission carried raw `#[cfg(idealyst_stream_guest)]`
    /// / `#[cfg(any(idealyst_stream_guest, target_arch = "wasm32"))]`, so
    /// every crate defining a remote component had to declare the cfg or
    /// warn (`unexpected_cfgs`). The vocabulary's gate macros decide now.
    #[test]
    fn regression_a_remote_component_emits_no_raw_cfg() {
        let f: ItemFn = syn::parse_quote! {
            fn Greeting(name: String) -> Element { ui! { text { "{name}" } } }
        };
        let (component, extra) = prepare(f).unwrap();
        let all = format!("{} {}", quote!(#component), extra);
        assert!(!all.contains("cfg ("), "{all}");
        assert!(all.contains("__remote_component !") && all.contains("__remote_guest_split !"), "{all}");
    }

    #[test]
    fn rejects_generic_and_prop_attributed_components() {
        let generic: ItemFn = syn::parse_quote! { fn G<T>(x: T) -> Element { todo!() } };
        assert!(prepare(generic).is_err());
        let attributed: ItemFn = syn::parse_quote! { fn P(#[prop(default = 1)] x: i32) -> Element { todo!() } };
        assert!(prepare(attributed).is_err());
    }
}
