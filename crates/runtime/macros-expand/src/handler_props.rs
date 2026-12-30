//! Handler values, as `ui!` and `jsx!` lower them: a closure literal into a
//! component's prop, and an `Event` into a primitive's handler.
//!
//! **A component's prop.** `.into()` gives a closure no expected signature,
//! so a closure literal is assigned after the props struct literal, through
//! `runtime_vocabulary::__ClosureSlot`, which reads the field's type first.
//! The closure's argument count goes along: it decides whether a tuple
//! payload arrives field by field or whole ([`assign_closures`]).
//!
//! **A primitive's handler.** The setters take `impl Fn`, which gives
//! closure literals their parameter types but which an `Event` isn't. A
//! value that is not a closure literal goes through
//! `runtime_vocabulary::event::__HandlerValue`, which turns an `Event` into
//! the closure the setter takes and passes anything else on as it is
//! ([`required_handler`], [`attach_optional`]).
//!
//! A `handler!(…)` value ([`crate::handler`]) becomes a closure of the shape
//! the prop takes: by the field's type in a component, by the setter's
//! argument count on a primitive ([`written`]).

use proc_macro2::{Span, TokenStream as TokenStream2};
use quote::quote;
use syn::{Expr, Ident};

use crate::handler::{self, Lowered};

/// The optional handler setters an `Event` can fill: every glue setter
/// taking an owned payload and returning nothing. The others can't: a
/// borrowed payload (`on_touch`) isn't an `Event`'s, and an event has no
/// answer to give (`on_key_down`, `on_blur`'s veto on `text_input`).
/// `optional_handlers_match_the_glue_setters` reads `glue.rs` and fails when
/// this list falls behind it.
///
/// Each with its argument count, which is how many a `handler!` closure for
/// it takes.
const OPTIONAL_HANDLERS: &[(&str, usize)] = &[
    ("on_activate", 0),
    ("on_at_end", 1),
    ("on_back", 0),
    ("on_dismiss", 0),
    ("on_end_reached", 0),
    ("on_error", 0),
    ("on_focus", 1),
    ("on_focus_change", 1),
    ("on_hover", 1),
    ("on_lost", 0),
    ("on_resize", 1),
    ("on_scroll", 2),
    ("on_selection_change", 1),
    ("on_start_reached", 0),
];

/// A closure literal, seen through parentheses and the invisible group a
/// `macro_rules!` fragment arrives in.
fn closure_literal(value: &Expr) -> Option<&syn::ExprClosure> {
    match value {
        Expr::Closure(c) => Some(c),
        Expr::Paren(p) => closure_literal(&p.expr),
        Expr::Group(g) => closure_literal(&g.expr),
        _ => None,
    }
}

/// Whether a component's prop value is assigned after the props literal, once
/// the field's type is known: a closure literal or a `handler!`.
pub(crate) fn is_assigned(value: &Expr) -> bool {
    closure_literal(value).is_some() || handler::of_value(value).is_some()
}

/// The value to lower in place of `value`, when it is a `handler!` that
/// needs no assignment of its own: the event or callback `handler!(remove)`
/// names, or, on a primitive, the closure its handler takes.
pub(crate) fn written(name: &Ident, value: &Expr, is_primitive: bool) -> Option<Expr> {
    let parsed = handler::of_value(value)?;
    let handler = match parsed {
        Ok(h) => h,
        Err(e) => return is_primitive.then(|| Expr::Verbatim(e.to_compile_error())),
    };
    if let Some(target) = handler.lone() {
        return Some(target.clone());
    }
    if !is_primitive {
        return None;
    }
    let args = if name == "on_click" {
        0
    } else {
        // Not in the table: `on_change` / `on_ready`, or a handler that
        // borrows its payload. All take one.
        OPTIONAL_HANDLERS.iter().find(|(h, _)| name == h).map_or(1, |(_, n)| *n)
    };
    let Lowered { setup, run, payload, uses_payload } = handler.lower();
    let closure = match (uses_payload, args) {
        (false, n) => {
            let ignored = (0..n).map(|_| quote!(_));
            quote! { move |#(#ignored),*| { #run } }
        }
        (true, 1) => quote! { move |#payload| { #run } },
        (true, n) => {
            let fields: Vec<Ident> =
                (0..n).map(|i| Ident::new(&format!("__idealyst_field{i}"), Span::mixed_site())).collect();
            quote! { move |#(#fields),*| { let #payload = (#(#fields),*); #run } }
        }
    };
    Some(Expr::Verbatim(quote! {{ #setup #closure }}))
}

/// The marker naming how a closure literal takes its arguments.
fn args_marker(value: &Expr) -> TokenStream2 {
    let name = match closure_literal(value).map(|c| c.inputs.len()) {
        Some(0) => "__Args0",
        Some(1) => "__Args1",
        Some(2) => "__Args2",
        Some(3) => "__Args3",
        _ => "__ArgsAny",
    };
    let name = Ident::new(name, Span::call_site());
    quote! { ::runtime_vocabulary::#name }
}

/// A `slot` block of a component call: the field it fills and the closure
/// that builds it, with one parameter when the block binds the slot's data.
pub(crate) struct Fill<'a> {
    pub(crate) name: &'a Ident,
    pub(crate) takes_data: bool,
    pub(crate) closure: TokenStream2,
}

/// `literal` (a component's props struct literal) with its closure props and
/// slot fills assigned after it, each through the slot of its field's type.
/// A [`Fill`] is the closure `ui!` made of a `slot` block.
pub(crate) fn assign_closures(
    literal: TokenStream2,
    closures: &[(&Ident, &Expr)],
    fills: &[Fill<'_>],
) -> TokenStream2 {
    if closures.is_empty() && fills.is_empty() {
        return literal;
    }
    // Mixed-site: the author's closures can't name (or shadow) it.
    let props = Ident::new("__idealyst_props", Span::mixed_site());
    let assigns = closures.iter().map(|(name, value)| {
        match handler::of_value(value) {
            Some(Err(e)) => return e.to_compile_error(),
            // The payload whole, whatever the field's signature.
            Some(Ok(h)) => {
                let Lowered { setup, run, payload, uses_payload } = h.lower();
                let arg = if uses_payload { quote!(#payload) } else { quote!(_) };
                return quote! {
                    #props.#name = {
                        #setup
                        ::runtime_vocabulary::event::__handler_prop(&#props.#name, move |#arg| { #run })
                    };
                };
            }
            None => {}
        }
        let args = args_marker(value);
        quote! {
            #props.#name = (&&::runtime_vocabulary::__closure_slot_of::<#args, _>(&#props.#name)).__closure_prop(#value);
        }
    });
    let fills = fills.iter().map(|Fill { name, takes_data, closure }| {
        let method = Ident::new(if *takes_data { "__fill_data" } else { "__fill" }, name.span());
        quote::quote_spanned! {name.span()=>
            #props.#name = (&&&::runtime_vocabulary::slot::__fill_slot_of(&#props.#name)).#method(#closure);
        }
    });
    quote! {{
        #[allow(unused_imports)]
        use ::runtime_vocabulary::{__ViaHandler as _, __ViaInto as _};
        #[allow(unused_imports)]
        use ::runtime_vocabulary::slot::{__FillData as _, __FillExact as _, __FillFrom as _, __FillOption as _};
        let mut #props = #literal;
        #(#assigns)*
        #(#fills)*
        #props
    }}
}

/// Whether a primitive's handler value goes to its setter as written: a
/// closure literal, which takes its parameter types from the setter, or a
/// macro call, which may expand to one (`Verbatim` is what [`written`] made
/// of a `handler!`).
fn as_written(value: &Expr) -> bool {
    match value {
        Expr::Closure(_) | Expr::Macro(_) | Expr::Verbatim(_) => true,
        Expr::Paren(p) => as_written(&p.expr),
        Expr::Group(g) => as_written(&g.expr),
        _ => false,
    }
}

fn handler_traits() -> TokenStream2 {
    quote! {
        #[allow(unused_imports)]
        use ::runtime_vocabulary::event::{__PlainHandler as _, __SpreadHandler as _, __WholeHandler as _};
    }
}

/// The value of a handler the primitive always has (`pressable`'s
/// `on_click`, `toggle`'s `on_change`).
pub(crate) fn required_handler(value: &Expr) -> TokenStream2 {
    if as_written(value) {
        return quote! { #value };
    }
    let traits = handler_traits();
    let handler = Ident::new("__idealyst_handler", Span::mixed_site());
    quote! {
        match #value {
            #handler => {
                #traits
                (&&::runtime_vocabulary::event::__handler_value(&#handler)).__handler(#handler)
            }
        }
    }
}

/// Whether `name = value` on a primitive is applied by [`attach_optional`]
/// and not by the setter table.
pub(crate) fn is_attached(name: &Ident, value: &Expr) -> bool {
    OPTIONAL_HANDLERS.iter().any(|(h, _)| name == h) && !as_written(value)
}

/// `builder.name(value)`, where an unset event leaves the setter uncalled.
pub(crate) fn attach_optional(builder: TokenStream2, name: &Ident, value: &Expr) -> TokenStream2 {
    let traits = handler_traits();
    let (b, handler, f) = (
        Ident::new("__idealyst_builder", Span::mixed_site()),
        Ident::new("__idealyst_handler", Span::mixed_site()),
        Ident::new("__idealyst_fn", Span::mixed_site()),
    );
    quote! {
        match (#builder, #value) {
            (#b, #handler) => {
                #traits
                ::runtime_vocabulary::event::__attach(
                    #b,
                    (&&::runtime_vocabulary::event::__handler_value(&#handler)).__handler_opt(#handler),
                    |#b, #f| #b.#name(#f),
                )
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every `on_*` setter in `glue.rs` whose handler takes owned values and
    /// returns nothing is in [`OPTIONAL_HANDLERS`], and nothing else is. A
    /// setter missing here would refuse an `Event` with a bare "expected an
    /// `Fn` closure".
    #[test]
    fn optional_handlers_match_the_glue_setters() {
        let glue = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../vocabulary/src/glue.rs"))
            .expect("read runtime-vocabulary/src/glue.rs");
        let mut found: Vec<(String, usize)> = Vec::new();
        for (i, _) in glue.match_indices("pub fn on_") {
            let sig = &glue[i + "pub fn ".len()..];
            let sig: String = sig[..sig.find('{').unwrap()].split_whitespace().collect::<Vec<_>>().join(" ");
            let name = sig[..sig.find('(').unwrap()].to_string();
            let Some(bound) = ["impl Fn(", "impl FnMut("].iter().find_map(|k| sig.split_once(k)).map(|(_, b)| b) else {
                continue;
            };
            let args = &bound[..bound.find(')').unwrap()];
            let answers = bound[args.len()..].starts_with(") ->");
            let count = args.split(',').filter(|a| !a.trim().is_empty()).count();
            let entry = (name, count);
            if !args.contains('&') && !answers && !found.contains(&entry) {
                found.push(entry);
            }
        }
        found.sort();
        let found: Vec<(&str, usize)> = found.iter().map(|(n, c)| (n.as_str(), *c)).collect();
        assert_eq!(found, OPTIONAL_HANDLERS);
    }

    #[test]
    fn a_closure_carries_its_argument_count() {
        for (value, marker) in [
            ("move || a()", "__Args0"),
            ("|v| a(v)", "__Args1"),
            ("move |(x, y)| a(x, y)", "__Args1"),
            ("(move |x, y| a(x, y))", "__Args2"),
            ("|x, y, z| ()", "__Args3"),
            ("|a, b, c, d| ()", "__ArgsAny"),
        ] {
            let value: Expr = syn::parse_str(value).unwrap();
            assert!(args_marker(&value).to_string().ends_with(marker), "{marker}");
        }
    }
}
