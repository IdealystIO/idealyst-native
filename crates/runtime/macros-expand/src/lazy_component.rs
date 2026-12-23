//! Lazy-component glue: the `BuildElement` a `#[component(lazy)]` /
//! `#[lazy]` component gets instead of the eager one.
//!
//! Where an eager component's `build(self)` calls the component fn inline,
//! a lazy component's `build(self)` compiles the fn's body into a separate
//! wasm chunk (via a nested `#[wasm_split]` async fn) and returns an
//! `Element::Lazy` that loads it on first mount. The component's props cross
//! the chunk boundary as the loader's argument, so runtime input Just Works —
//! no separate "typed args" surface.
//!
//! The generated props struct gains two config fields the component fn never
//! sees — `loading` and `error` — typed as [`LazyLoadingUi`] / [`LazyErrorUi`]
//! so the `ui!` call site can pass an ordinary closure
//! (`Profile(id = 5, loading = || ui! { … })`).
//!
//! Retry: a chunk that fails to load (`#[wasm_split(.., fallible)]` returns
//! `Err`) never runs the body, so the props are still in the loader and
//! `LazyError::retry()` works on every lazy component. `#[component(lazy,
//! retryable)]` additionally derives `Clone` on the props so the body can be
//! built again after it has already run once.

use crate::inline_props::PropArg;
use proc_macro2::TokenStream as TokenStream2;
use quote::{format_ident, quote};
use syn::{Attribute, Ident, Visibility};

/// Everything `emit_inline_lazy_glue` needs to build a lazy component's props
/// struct + `BuildElement`. Fields mirror the eager inline-props glue plus the
/// component's argument names (for the chunk body) and the `retryable` flag.
pub(crate) struct LazyGlue<'a> {
    pub(crate) fn_name: &'a Ident,
    pub(crate) props_ident: &'a Ident,
    pub(crate) vis: &'a Visibility,
    pub(crate) fn_docs: &'a [&'a Attribute],
    pub(crate) struct_doc: &'a str,
    /// Pre-rendered `pub #name: #ty,` field declarations for the component's
    /// own props (the fn parameters).
    pub(crate) field_defs: Vec<TokenStream2>,
    /// Pre-rendered `#name: <default>,` entries for those same fields.
    pub(crate) default_fields: Vec<TokenStream2>,
    /// The component fn's parameters, in order — read off `props` inside
    /// the chunk body to call the fn.
    pub(crate) args: &'a [PropArg],
    pub(crate) retryable: bool,
}

pub(crate) fn emit_inline_lazy_glue(g: LazyGlue<'_>) -> TokenStream2 {
    let LazyGlue {
        fn_name,
        props_ident,
        vis,
        fn_docs,
        struct_doc,
        field_defs,
        default_fields,
        args,
        retryable,
    } = g;

    // Chunk boundary marker + a readable chunk filename (`…_lazy_Profile.wasm`
    // instead of a content hash).
    let split_name = format_ident!("__idealyst_lazy_{}", fn_name);

    // Derive `Clone` only when retry is opted in — that's the sole reason the
    // loader needs to reproduce the props, and the only thing that imposes a
    // `Clone` bound on the author's prop fields.
    let clone_derive = if retryable {
        quote! { #[derive(::core::clone::Clone)] }
    } else {
        quote! {}
    };

    // The loader closure. `lazy_split` wants `Fn() -> LazyFuture`; each call
    // is one load attempt. The props reach the chunk body inside a shared
    // take-once cell that the body empties only once the chunk has LOADED —
    // a failed fetch never runs the body, so the props stay put and the next
    // attempt (the error UI's `retry()`) finds them. So:
    //   - one-shot: one cell for the boundary's life; a second invocation
    //     after the body ran (only reachable by driving retry after success)
    //     panics in the body with a pointer to `retryable`.
    //   - retryable: props are `Clone`; each attempt gets a fresh cell.
    // The loader is bound to a `let` before being handed to `lazy_split`, so
    // the closure's return type is pinned to the concrete future — the unsize
    // coercion to `LazyFuture` (`Pin<Box<dyn Future>>`) has to be forced with an
    // explicit annotation at the `Box::pin` site, or inference keeps the
    // concrete type and the `Fn() -> LazyFuture` bound fails.
    let attempt = quote! {
        ::std::boxed::Box::pin(async move {
            __lazy_body(__c)
                .await
                .map_err(|__e| ::std::string::ToString::to_string(&__e))
        })
    };
    let loader_expr = if retryable {
        quote! {
            {
                let __props = self;
                move || -> ::runtime_core::primitives::lazy::LazyFuture {
                    let __c = ::std::rc::Rc::new(::std::cell::RefCell::new(
                        ::core::option::Option::Some(::core::clone::Clone::clone(&__props)),
                    ));
                    #attempt
                }
            }
        }
    } else {
        quote! {
            {
                let __cell = ::std::rc::Rc::new(::std::cell::RefCell::new(
                    ::core::option::Option::Some(self),
                ));
                move || -> ::runtime_core::primitives::lazy::LazyFuture {
                    let __c = ::std::rc::Rc::clone(&__cell);
                    #attempt
                }
            }
        }
    };

    let call_args = args.iter().map(|a| a.pass_or_panic(fn_name, &quote!(props)));

    // The boundary's container style — generated unless the component
    // declares its own `style` param, which then belongs to the BODY (it
    // crosses the chunk boundary with the other props) and the container
    // keeps its default fill. Two `style`s on one struct would not
    // compile; silently renaming the author's would be worse.
    let author_declares_style = args.iter().any(|a| a.name == "style");
    let style_doc = "Style of this boundary's CONTAINER view (the wrapper around the \
                     loading / body / error state), REPLACING its default fill — a \
                     bounded, fillable flex column, like a navigator outlet. Accepts \
                     anything a builder's `.style(...)` does. Unset: the default fill.";
    let style_field = if author_declares_style {
        quote! {}
    } else {
        quote! {
            #[doc = #style_doc]
            pub style: ::runtime_core::primitives::lazy::LazyBoundaryStyle,
        }
    };
    let style_default = if author_declares_style {
        quote! {}
    } else {
        quote! { style: ::core::default::Default::default(), }
    };
    // Read out BEFORE the loader takes `self` (the one-shot loader moves
    // the whole props struct into its take-once cell), alongside
    // `loading` / `error`; applied to the builder after.
    let style_take = if author_declares_style {
        quote! {}
    } else {
        quote! {
            let __style = ::core::clone::Clone::clone(&self.style).__into_style_prop();
        }
    };
    let style_apply = if author_declares_style {
        quote! {}
    } else {
        quote! {
            if let ::core::option::Option::Some(__s) = __style {
                __b = __b.with_style(__s);
            }
        }
    };

    let loading_doc = "Loading UI shown while this component's chunk loads. \
                       A `Fn() -> impl IntoElement` closure. Default: empty.";
    let error_doc = "Error UI shown if this component's chunk fails to load. \
                     A `Fn(&LazyError) -> impl IntoElement` closure; the error \
                     carries `.message()` and `.retry()`. Default: log + keep loading.";

    // The chunk body fn. A future poll runs on the executor with NO world
    // entered — constructing the component's `Element` there would panic
    // in `component_scope` — so `__lazy_body` returns a **body thunk**
    // (`LazyBodyThunk`) and the vocabulary's mount handler invokes it
    // inside its swap effect (world entered, `component_scope`-collected,
    // so construction-time reactive state has an owner). The
    // `::runtime_core::…` paths below are retargeted to
    // `runtime_vocabulary::glue::…` (glue::primitives::lazy defines the
    // thunk types).
    let lazy_body_fn = quote! {
        #[::runtime_core::__wasm_split::wasm_split(#split_name, fallible)]
        async fn __lazy_body(
            __cell: ::std::rc::Rc<::std::cell::RefCell<::core::option::Option<#props_ident>>>,
        ) -> ::runtime_core::primitives::lazy::LazyBodyThunk {
            let props = __cell.borrow_mut().take().expect(
                "lazy component body ran twice without `retryable` — \
                 add `#[component(lazy, retryable)]` to load it again after it rendered",
            );
            // Explicitly typed binding: the wasm `#[wasm_split]`
            // expansion re-homes these statements inside a
            // `Box::pin(async move { … })`, where the async block's
            // tail has NO return-type coercion context — an
            // unannotated `Box::new(closure)` stays `Box<{closure}>`
            // and fails the `Box<dyn FnOnce() -> Element>` output.
            let __thunk: ::runtime_core::primitives::lazy::LazyBodyThunk =
                ::std::boxed::Box::new(move || {
                    ::runtime_core::IntoElement::into_element(
                        #fn_name(#(#call_args),*)
                    )
                });
            __thunk
        }
    };

    let impls = crate::symbol_scope::scoped(
        crate::symbol_scope::Owner::Component,
        fn_name,
        quote! {
            #[automatically_derived]
            impl ::core::default::Default for #props_ident {
                fn default() -> Self {
                    Self {
                        #(#default_fields)*
                        loading: ::core::default::Default::default(),
                        error: ::core::default::Default::default(),
                        #style_default
                    }
                }
            }

            #[automatically_derived]
            impl ::runtime_core::BuildElement for #props_ident {
                fn build(self) -> ::runtime_core::Element {
                    // The `#[wasm_split]` attribute expands to `wasm_split::…`
                    // paths; alias runtime-core's re-export so the author crate
                    // needs no direct `wasm-split` dep. `#[allow(unused_imports)]`
                    // covers the native expansion, which names no `wasm_split`.
                    #[allow(unused_imports)]
                    use ::runtime_core::__wasm_split as wasm_split;

                    // The component's body — hoisted into a chunk. Receives the
                    // props (config fields ride along, unused) and calls the fn,
                    // which returns the body thunk (see `lazy_body_fn` above).
                    #lazy_body_fn

                    // Pull the loading/error config out (cheap `Rc` clones) before
                    // the props move into the loader.
                    let __loading = ::core::clone::Clone::clone(&self.loading).__into_handler();
                    let __error = ::core::clone::Clone::clone(&self.error).__into_handler();
                    #style_take

                    let __loader = #loader_expr;
                    let mut __b = ::runtime_core::primitives::lazy::lazy_split(__loader);
                    if let ::core::option::Option::Some(__l) = __loading {
                        __b = __b.placeholder(move || __l());
                    }
                    if let ::core::option::Option::Some(__e) = __error {
                        __b = __b.on_error(move |__err| __e(__err));
                    }
                    #style_apply
                    ::runtime_core::IntoElement::into_element(__b)
                }
            }
        },
    );

    quote! {
        #[doc = #struct_doc]
        #clone_derive
        #[allow(non_camel_case_types)]
        #vis struct #props_ident {
            #(#field_defs)*
            #[doc = #loading_doc]
            pub loading: ::runtime_core::primitives::lazy::LazyLoadingUi,
            #[doc = #error_doc]
            pub error: ::runtime_core::primitives::lazy::LazyErrorUi,
            #style_field
        }

        #(#fn_docs)*
        #[allow(non_camel_case_types)]
        #vis type #fn_name = #props_ident;

        #impls
    }
}
