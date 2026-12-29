//! `jsx!` proc-macro — a JSX-flavored variant of `ui!`.
//!
//! Designed to feel familiar to React developers. Same emission backend as
//! `ui!` (`BuildElement` struct-literal dispatch for components, primitive
//! free functions, ChildList passthrough), but with angle-bracket syntax
//! and a couple of JSX-isms.
//!
//! Grammar (informal):
//!
//! ```text
//! jsx!         := node*
//! node         := element
//!               | 'if' rust_expr '{' node* '}' ('else' if_or_block)?
//!               | 'for' pat 'in' rust_expr '{' node* '}'
//!               | '{' rust_expr '}'                 // child expression
//! element      := '<' Name attr* '/>'               // self-closing
//!               | '<' Name attr* '>' node* '</' Name '>'
//! attr         := ident '=' attr_value
//! attr_value   := str_lit                           // bare string literal
//!               | '{' rust_expr '}'                 // braced expression
//! ```
//!
//! ## JSX-flavored conventions
//!
//! - **Closing tags must match.** `<Card>...</Card>` is required; a mismatched
//!   close is a compile error. `</>` shorthand is not supported.
//! - **String attrs are bare**, expression attrs are braced:
//!     `title="hi"     value={signal}     on_click={move || ...}`
//! - **`ref={r}` is a special attribute**: lifted out of the prop list and
//!   emitted as `.bind(r)` on the constructed element — the same way `style`
//!   on primitives is lifted into `.with_style(...)`.
//! - **Text content** still goes through the `Text` wrapper:
//!     `<text>"hello"</text>` or `<text>{format!("score: {}", n)}</text>`.
//!   Bare strings between tags are *not* allowed (matches `ui!`).
//! - **Reactive `if`** (condition containing `.get()`) is rewritten to
//!   `when(...)`, same as `ui!`. `for` desugars to a `Vec<Element>`.
//!
//! The emitter is shared with `ui!` wherever possible — primitive
//! dispatch (`Text`/`Button`/`View`/`When`) and user-component dispatch
//! (`BuildElement::build(Foo { … })`) both go through the existing logic.
//!
//! ## `jsx!` is NOT on the slot split
//!
//! `ui!` lowers through `runtime_macros_parse::split`, which pulls every
//! dynamic expression out of a node into a `let` prelude evaluated in
//! SOURCE order (see that module's docs for why).
//! `jsx!` does not: it has its own node type and its own `emit_node` /
//! `emit_block_as_primitive`, and it still emits props where the builder
//! chain splices them.
//!
//! The observable difference is evaluation ORDER for a side-effecting
//! prop expression — in `jsx!`, a node's `style` is still evaluated
//! after its children, because it lowers to a trailing
//! `.with_style(…)`. Both DSLs build the same tree from the same values;
//! only the order two side-effecting expressions run in can differ, and
//! only between the two DSLs, never within one.
//!
//! Bringing `jsx!` onto the shared split means either re-parsing its
//! grammar into `UiNode` or generalising the split over both node types.
//! Neither is hard; it is simply not what the split was added for. Until
//! then a `jsx!` site produces no descriptor and its nodes carry no
//! overlay tag, so a static edit inside one never takes the overlay tier:
//! it is an ordinary function-body edit, which the hot-patch tier takes
//! where it is armed and a rebuild takes everywhere else (see
//! `docs/hot-reload.md`).

use proc_macro2::{Span, TokenStream as TokenStream2};
use quote::{quote, ToTokens};
use syn::ext::IdentExt;
use syn::parse::{Parse, ParseStream};
use syn::{braced, Expr, Ident, Token};

/// Top-level entry. A `jsx! { ... }` invocation parses into a flat list of
/// elements. If there's exactly one, we emit it directly; otherwise we wrap
/// in `view(children![...])`, identical to `ui!`.
pub struct Jsx {
    elements: Vec<JsxNode>,
}

/// A single JSX node.
enum JsxNode {
    /// `<Name attr=... ref={r}>children</Name>` or `<Name />`.
    Element {
        name: Ident,
        props: Vec<Prop>,
        /// Lifted from the prop list. Maps to `.bind(...)` on the
        /// constructed value.
        ref_expr: Option<Expr>,
        /// `None` for self-closing; `Some(vec)` for `<Foo>...</Foo>` even
        /// if the children list is empty (`<Foo></Foo>`).
        children: Option<Vec<JsxNode>>,
    },
    /// `<>children</>` — a group of siblings without a container element.
    /// Emits as `Vec<Element>`; the surrounding context's `ChildList`
    /// impl flattens it (multi-child position) or it becomes a `fragment`
    /// when a single `Element` is required (if/else branch, top-level
    /// single-node).
    Fragment {
        children: Vec<JsxNode>,
    },
    /// A `for` loop whose body is itself a jsx block.
    For {
        pat: syn::Pat,
        iter: Expr,
        /// Optional `, key = EXPR` clause — required when `iter` is a
        /// reactive collection (a `Signal<Vec<_>>`); see [`emit_for`].
        key: Option<Expr>,
        body: Vec<JsxNode>,
    },
    /// An `if` / `if else` chain at the statement level. Recursively jsx'd.
    If {
        cond: Expr,
        then_body: Vec<JsxNode>,
        else_body: Option<Vec<JsxNode>>,
    },
    /// A braced Rust expression child: `{some_expr}`. Routed through
    /// `ChildList::append_to` so it can yield zero, one, or many
    /// primitives.
    Expr(Expr),
}

struct Prop {
    name: Ident,
    value: PropValue,
}

/// A prop value is either a bare string literal (`title="hi"`) or a
/// braced Rust expression (`value={signal}`). String literals get the
/// implicit `.into()` for user components, mirroring `ui!`'s coercion.
#[derive(Clone)]
enum PropValue {
    Str(syn::LitStr),
    Expr(Expr),
}

impl Parse for Jsx {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let elements = parse_nodes(input)?;
        Ok(Jsx { elements })
    }
}

fn parse_nodes(input: ParseStream) -> syn::Result<Vec<JsxNode>> {
    let mut out = Vec::new();
    while !input.is_empty() {
        // Stop at a closing tag — the caller (an element-children parser)
        // handles `</Name>`.
        if is_close_tag_ahead(input) {
            break;
        }
        out.push(parse_node(input)?);
    }
    Ok(out)
}

fn parse_node(input: ParseStream) -> syn::Result<JsxNode> {
    // Statement-level control flow.
    if input.peek(Token![if]) {
        return parse_if(input);
    }
    if input.peek(Token![for]) {
        return parse_for(input);
    }
    // `<Name ...>` — an element.
    if input.peek(Token![<]) {
        return parse_element(input);
    }
    // `{expr}` — a braced child expression. Passed through ChildList.
    if input.peek(syn::token::Brace) {
        let content;
        braced!(content in input);
        let expr: Expr = content.parse()?;
        if !content.is_empty() {
            return Err(content.error("expected a single Rust expression inside `{...}`"));
        }
        return Ok(JsxNode::Expr(expr));
    }
    // Bare string literal — only meaningful as `Text`'s single child:
    //     <text>"hello"</text>
    // We accept it anywhere a child is allowed; the parent element decides
    // what to do with it. Text's emitter routes it through `text(expr)`.
    if input.peek(syn::LitStr) {
        let s: syn::LitStr = input.parse()?;
        let expr = Expr::Lit(syn::ExprLit { attrs: Vec::new(), lit: syn::Lit::Str(s) });
        return Ok(JsxNode::Expr(expr));
    }
    Err(input.error(
        "expected a JSX element (`<Name ...>`), `{expr}`, a string literal, or `if`/`for`",
    ))
}

/// Detects `</...>` without consuming. The element-children parser uses
/// this to stop before reading into the parent's closing tag.
fn is_close_tag_ahead(input: ParseStream) -> bool {
    let fork = input.fork();
    if fork.parse::<Token![<]>().is_err() {
        return false;
    }
    fork.peek(Token![/])
}

fn parse_element(input: ParseStream) -> syn::Result<JsxNode> {
    let _lt: Token![<] = input.parse()?;

    // Fragment open: `<>` — no name, no attrs. Emits a Vec<Element> so
    // siblings flatten into the parent's child list without an extra
    // container element.
    if input.peek(Token![>]) {
        let _gt: Token![>] = input.parse()?;
        let children = parse_nodes(input)?;
        // Closing `</>`.
        let _lt: Token![<] = input.parse()?;
        let _slash: Token![/] = input.parse()?;
        let _gt: Token![>] = input.parse()?;
        return Ok(JsxNode::Fragment { children });
    }

    let name: Ident = input.parse()?;

    // Parse attributes until we hit `/>` (self-close) or `>` (open).
    let mut props: Vec<Prop> = Vec::new();
    let mut ref_expr: Option<Expr> = None;

    loop {
        if input.peek(Token![/]) && input.peek2(Token![>]) {
            let _slash: Token![/] = input.parse()?;
            let _gt: Token![>] = input.parse()?;
            return Ok(JsxNode::Element {
                name,
                props,
                ref_expr,
                children: None,
            });
        }
        if input.peek(Token![>]) {
            let _gt: Token![>] = input.parse()?;
            break;
        }
        // Otherwise: an attribute. Use `parse_any` so keywords like `ref`
        // are accepted as attribute names — `ref` is a Rust keyword, but
        // we want JSX users to be able to write `ref={r}` naturally.
        let attr_name: Ident = Ident::parse_any(input)?;
        let _eq: Token![=] = input.parse()?;
        let value = parse_prop_value(input)?;

        // `ref` is special — lift it out of the prop list. Only braced
        // expressions are meaningful here (`ref={my_ref}`); we accept the
        // string-literal form too rather than error, since the error is
        // less helpful than letting the typechecker complain.
        if attr_name == "ref" {
            let expr = match value {
                PropValue::Expr(e) => e,
                PropValue::Str(s) => {
                    let lit = syn::Expr::Lit(syn::ExprLit {
                        attrs: Vec::new(),
                        lit: syn::Lit::Str(s),
                    });
                    lit
                }
            };
            if ref_expr.is_some() {
                return Err(syn::Error::new(attr_name.span(), "duplicate `ref` attribute"));
            }
            ref_expr = Some(expr);
        } else {
            props.push(Prop { name: attr_name, value });
        }
    }

    // We've consumed the opening `>`. Now children until `</Name>`.
    let children = parse_nodes(input)?;

    // Closing tag: `</Name>`, must match.
    let _lt: Token![<] = input.parse()?;
    let _slash: Token![/] = input.parse()?;
    let close_name: Ident = input.parse()?;
    let _gt: Token![>] = input.parse()?;
    if close_name != name {
        return Err(syn::Error::new(
            close_name.span(),
            format!(
                "mismatched closing tag: expected `</{}>`, got `</{}>`",
                name, close_name
            ),
        ));
    }

    Ok(JsxNode::Element {
        name,
        props,
        ref_expr,
        children: Some(children),
    })
}

fn parse_prop_value(input: ParseStream) -> syn::Result<PropValue> {
    // Bare string literal — JSX's `attr="foo"`.
    if input.peek(syn::LitStr) {
        let s: syn::LitStr = input.parse()?;
        return Ok(PropValue::Str(s));
    }
    // Braced expression — JSX's `attr={expr}`.
    if input.peek(syn::token::Brace) {
        let content;
        braced!(content in input);
        let expr: Expr = content.parse()?;
        if !content.is_empty() {
            return Err(content.error("expected a single Rust expression inside `{...}`"));
        }
        return Ok(PropValue::Expr(expr));
    }
    Err(input.error("expected a string literal (`\"...\"`) or a braced expression (`{...}`)"))
}

fn parse_if(input: ParseStream) -> syn::Result<JsxNode> {
    let _if: Token![if] = input.parse()?;
    let cond: Expr = Expr::parse_without_eager_brace(input)?;
    let then_content;
    braced!(then_content in input);
    let then_body = parse_nodes(&then_content)?;

    let else_body = if input.peek(Token![else]) {
        let _: Token![else] = input.parse()?;
        if input.peek(Token![if]) {
            Some(vec![parse_if(input)?])
        } else {
            let else_content;
            braced!(else_content in input);
            Some(parse_nodes(&else_content)?)
        }
    } else {
        None
    };

    Ok(JsxNode::If { cond, then_body, else_body })
}

fn parse_for(input: ParseStream) -> syn::Result<JsxNode> {
    let _for: Token![for] = input.parse()?;
    let pat = syn::Pat::parse_single(input)?;
    let _in: Token![in] = input.parse()?;
    let iter: Expr = Expr::parse_without_eager_brace(input)?;
    // Optional `, key = EXPR` reconciliation key (see `ui::parse_for`).
    let key = if input.peek(Token![,]) {
        let _comma: Token![,] = input.parse()?;
        let kw: Ident = input.parse()?;
        if kw != "key" {
            return Err(syn::Error::new(
                kw.span(),
                "expected `key` after `,` in a `for` loop (the reactive-list \
                 reconciliation key), e.g. `for item in items, key = item.id { … }`",
            ));
        }
        let _eq: Token![=] = input.parse()?;
        Some(Expr::parse_without_eager_brace(input)?)
    } else {
        None
    };
    let body_content;
    braced!(body_content in input);
    let body = parse_nodes(&body_content)?;
    Ok(JsxNode::For { pat, iter, key, body })
}

// =============================================================================
// MCP catalog: composes-edge extraction
// =============================================================================

/// Walk a parsed `jsx! { ... }` and append every element-name ident
/// (`<Name ...>`) into `out`. Fragments (`<>...</>`) have no name and
/// are skipped — only their children are walked. Recurses into nested
/// element children, for/if bodies. Braced-expression children
/// (`{expr}`) are NOT captured.
///
/// Mirrors `ui::collect_component_refs`; see that doc-comment for why
/// we only capture JSX-position idents.
#[cfg(feature = "catalog")]
pub(crate) fn collect_component_refs(jsx: &Jsx, out: &mut Vec<(String, u32)>) {
    collect_from_nodes(&jsx.elements, out);
}

#[cfg(feature = "catalog")]
fn collect_from_nodes(nodes: &[JsxNode], out: &mut Vec<(String, u32)>) {
    for node in nodes {
        match node {
            JsxNode::Element { name, children, .. } => {
                let line = name.span().start().line as u32;
                out.push((name.to_string(), line));
                if let Some(c) = children {
                    collect_from_nodes(c, out);
                }
            }
            JsxNode::Fragment { children } => collect_from_nodes(children, out),
            JsxNode::For { body, .. } => collect_from_nodes(body, out),
            JsxNode::If { then_body, else_body, .. } => {
                collect_from_nodes(then_body, out);
                if let Some(e) = else_body {
                    collect_from_nodes(e, out);
                }
            }
            JsxNode::Expr(_) => {}
        }
    }
}

// =============================================================================
// Emit
// =============================================================================

/// `input` is the raw macro input, forwarded to the shared salvage shell
/// (see `ui::emit_shell`) so the happy-path expansion stays textually
/// aligned with the recovery expansion rust-analyzer compares it against
/// during completion.
pub fn emit(jsx: Jsx, input: &TokenStream2) -> TokenStream2 {
    let body = match jsx.elements.len() {
        0 => quote! { ::runtime_core::fragment(::std::vec::Vec::new()) },
        1 => match &jsx.elements[0] {
            JsxNode::Fragment { children } => emit_fragment(children),
            n => emit_node(n),
        },
        _ => {
            let kids = jsx.elements.iter().map(emit_node);
            quote! {
                ::runtime_core::fragment({
                    let mut __c: ::std::vec::Vec<::runtime_core::Element>
                        = ::std::vec::Vec::new();
                    #( ::runtime_core::ChildList::append_to(#kids, &mut __c); )*
                    __c
                })
            }
        }
    };
    crate::recovery::emit_shell(input, body)
}

/// Wraps a fragment's children in `view(...)` so it can stand in where a
/// single `Element` is required (top-level single-node, if/else branch).
/// In multi-child positions this isn't needed — the bare `Vec<Element>`
/// emission flows through `ChildList::append_to` and flattens inline.
fn emit_fragment(children: &[JsxNode]) -> TokenStream2 {
    let parts = children.iter().map(emit_node);
    quote! {
        ::runtime_core::fragment({
            let mut __c: ::std::vec::Vec<::runtime_core::Element>
                = ::std::vec::Vec::new();
            #( ::runtime_core::ChildList::append_to(#parts, &mut __c); )*
            __c
        })
    }
}

fn emit_node(node: &JsxNode) -> TokenStream2 {
    match node {
        JsxNode::Element { name, props, ref_expr, children } => {
            emit_element(name, props, ref_expr.as_ref(), children.as_deref())
        }
        JsxNode::Fragment { children } => emit_fragment_as_vec(children),
        JsxNode::If { cond, then_body, else_body } => {
            emit_if(cond, then_body, else_body.as_deref())
        }
        JsxNode::For { pat, iter, key, body } => emit_for(pat, iter, key.as_ref(), body),
        JsxNode::Expr(e) => e.to_token_stream(),
    }
}

/// Emits a fragment as a bare `Vec<Element>`. Used in child-list
/// positions where `ChildList::append_to` will flatten the Vec inline,
/// achieving the "no wrapper container" behavior fragments promise.
fn emit_fragment_as_vec(children: &[JsxNode]) -> TokenStream2 {
    let parts = children.iter().map(emit_node);
    quote! {
        {
            let mut __c: ::std::vec::Vec<::runtime_core::Element>
                = ::std::vec::Vec::new();
            #( ::runtime_core::ChildList::append_to(#parts, &mut __c); )*
            __c
        }
    }
}

/// Returns the tokens for a prop value verbatim (no `.into()`). The
/// caller adds coercion where needed — `emit_user` coerces each field
/// through `float_lit::coerce_prop_value`; primitives coerce in
/// their own emitters.
fn emit_attr_value_raw(value: &PropValue) -> TokenStream2 {
    match value {
        PropValue::Str(s) => quote! { #s },
        PropValue::Expr(e) => quote! { #e },
    }
}

fn emit_element(
    name: &Ident,
    props: &[Prop],
    ref_expr: Option<&Expr>,
    children: Option<&[JsxNode]>,
) -> TokenStream2 {
    // Primitives are canonicalized to snake_case (parity with `ui!`).
    // Both `<view>` and `<view>` are accepted during the migration window.
    let name_str = name.to_string();
    let canonical = crate::primitives::canonical_primitive(&name_str);
    let is_primitive = canonical.is_some();

    let rewritten: Vec<Prop> = props
        .iter()
        .map(|p| {
            let value = match &p.value {
                PropValue::Expr(e) => crate::handler_props::written(&p.name, e, is_primitive).map(PropValue::Expr),
                PropValue::Str(_) => None,
            };
            Prop { name: p.name.clone(), value: value.unwrap_or_else(|| p.value.clone()) }
        })
        .collect();
    let props = &rewritten[..];

    // Same prop surface and the same loud failure as `ui!`: a prop the
    // primitive does not accept is a compile error spanned on its name
    // (`ui::check_primitive_props`). `jsx!` lowers four primitives; the
    // rest fall through to component dispatch as before.
    if let Some(canon @ ("text" | "button" | "view" | "when")) = canonical {
        let names: Vec<&Ident> = props.iter().map(|p| &p.name).collect();
        let has_children = children.is_some_and(|c| !c.is_empty());
        let errors = crate::ui::check_primitive_props(name, canon, &names, has_children);
        if !errors.is_empty() {
            return quote! {{ #(#errors)* ::runtime_core::view(::std::vec::Vec::new()) }};
        }
    }

    // Same trick as `ui!`: pull `style` out of the prop list for primitives
    // and emit `.with_style(...)`. User components pass `style = ...` as an
    // ordinary field in their props struct literal.
    // Same partition as `ui!`: pull `style` and the accessibility attrs
    // (`a11y_label`, `accessibility`, …) out for primitives; they attach
    // as post-fix setter calls. User components receive them as ordinary
    // props-struct fields via `emit_user`.
    //
    // `test_id` and (on `button`) `disabled` attach post-fix too —
    // falling into the rest would drop them.
    let (style_value, a11y_props, other_props): (Option<&PropValue>, Vec<&Prop>, Vec<&Prop>) =
        if is_primitive {
            let mut style = None;
            let mut a11y = Vec::new();
            let mut rest = Vec::with_capacity(props.len());
            for p in props {
                let n = p.name.to_string();
                if n == "style" && style.is_none() {
                    style = Some(&p.value);
                } else if runtime_macros_parse::ast::is_a11y_attr(&n)
                    || n == "test_id"
                    || (n == "disabled" && canonical == Some("button"))
                {
                    a11y.push(p);
                } else {
                    rest.push(p);
                }
            }
            (style, a11y, rest)
        } else {
            (None, Vec::new(), props.iter().collect())
        };

    // As in `ui!`: an optional handler written as a value may be an unset
    // `Event`, whose setter stays uncalled.
    let (attached, other_props): (Vec<(&Ident, &Expr)>, Vec<&Prop>) = {
        let mut attached = Vec::new();
        let mut rest = Vec::new();
        for p in other_props {
            match &p.value {
                PropValue::Expr(e) if is_primitive && crate::handler_props::is_attached(&p.name, e) => {
                    attached.push((&p.name, e))
                }
                _ => rest.push(p),
            }
        }
        (attached, rest)
    };

    let inner = match canonical {
        Some("text") => emit_text(&other_props, children),
        Some("button") => emit_button(&other_props, children),
        Some("view") => emit_view(&other_props, children),
        Some("when") => emit_when(&other_props, children),
        _ => emit_user(name, props, children),
    };
    let inner = attached
        .iter()
        .fold(inner, |b, (n, v)| crate::handler_props::attach_optional(b, n, v));

    let with_style = if let Some(v) = style_value {
        let val = emit_attr_value_raw(v);
        quote! { (#inner).with_style(#val) }
    } else {
        inner
    };

    // Chain a11y setters: each attr name maps 1:1 to a `Bound` setter.
    let with_a11y = if a11y_props.is_empty() {
        with_style
    } else {
        let setters = a11y_props.iter().map(|p| {
            let n = &p.name;
            let v = emit_attr_value_raw(&p.value);
            quote! { .#n(#v) }
        });
        quote! { (#with_style) #(#setters)* }
    };

    if let Some(r) = ref_expr {
        quote! { (#with_a11y).bind(#r) }
    } else {
        with_a11y
    }
}

fn emit_text(props: &[&Prop], children: Option<&[JsxNode]>) -> TokenStream2 {
    let setters = builder_calls(props, crate::ui::prim_surface("text").table);
    // `<text runs={v} />` — the `ui!` twin: styled runs are the whole
    // text (`styled_text(v)`); the shared prop check refuses them next to
    // `content` or children.
    if let Some(p) = props.iter().find(|p| p.name == "runs") {
        let v = emit_attr_value_raw(&p.value);
        return quote! { ::runtime_core::styled_text(#v) #setters };
    }
    let base = emit_text_base(props, children);
    quote! { #base #setters }
}

fn emit_text_base(props: &[&Prop], children: Option<&[JsxNode]>) -> TokenStream2 {
    if let Some(kids) = children {
        match kids.len() {
            0 => quote! { ::runtime_core::text("") },
            1 => {
                // F-string literal child (`<text>"count: {count}"</text>`)
                // — same typed-slot interpolation as `ui!` (peer macros,
                // same text semantics; see `ui::try_emit_fstring`).
                if let JsxNode::Expr(e) = &kids[0] {
                    if let Some(src) = crate::ui::try_emit_fstring(e) {
                        return quote! { ::runtime_core::text(#src) };
                    }
                }
                let e = emit_node(&kids[0]);
                quote! { ::runtime_core::text(#e) }
            }
            _ => {
                let parts = kids.iter().map(|k| emit_node(k));
                quote! {
                    ::runtime_core::text({
                        let mut __s = ::std::string::String::new();
                        #( __s.push_str(&::std::string::ToString::to_string(&#parts)); )*
                        __s
                    })
                }
            }
        }
    } else if let Some(p) = props.iter().find(|p| p.name == "content") {
        if let PropValue::Str(lit) = &p.value {
            if let Some(src) = crate::ui::try_emit_fstring_lit(lit) {
                return quote! { ::runtime_core::text(#src) };
            }
        }
        let v = emit_attr_value_raw(&p.value);
        quote! { ::runtime_core::text(#v) }
    } else {
        quote! { ::runtime_core::text("") }
    }
}

/// `name = v` → `.name(v)` for each prop of `table` the author wrote —
/// the `jsx!` twin of `ui::builder_calls`, over the SAME tables.
fn builder_calls(props: &[&Prop], table: &[&str]) -> TokenStream2 {
    let calls = table.iter().filter_map(|name| {
        props.iter().find(|p| p.name == *name).map(|p| {
            let m = Ident::new(name, p.name.span());
            let v = emit_attr_value_raw(&p.value);
            quote! { .#m(#v) }
        })
    });
    quote! { #(#calls)* }
}

fn emit_button(props: &[&Prop], _children: Option<&[JsxNode]>) -> TokenStream2 {
    let setters = builder_calls(props, crate::ui::prim_surface("button").table);
    let label = props
        .iter()
        .find(|p| p.name == "label")
        .map(|p| emit_attr_value_raw(&p.value))
        .unwrap_or_else(|| quote! { "" });
    let on_click = props
        .iter()
        .find(|p| p.name == "on_click")
        .map(|p| match &p.value {
            PropValue::Expr(e) => crate::handler_props::required_handler(e),
            v => emit_attr_value_raw(v),
        })
        .unwrap_or_else(|| quote! { || {} });
    quote! { ::runtime_core::button(#label, #on_click) #setters }
}

fn emit_view(props: &[&Prop], children: Option<&[JsxNode]>) -> TokenStream2 {
    let kids = children.unwrap_or(&[]);
    let parts = kids.iter().map(emit_node);
    let setters = builder_calls(props, crate::ui::prim_surface("view").table);
    // `container={true}`: the same bool-literal rule as `ui!`. A string
    // attribute (`container="true"`) is not a bool literal either.
    let container = match props.iter().find(|p| p.name == "container") {
        None => Ok(TokenStream2::new()),
        Some(p) => match &p.value {
            PropValue::Expr(e) => crate::ui::container_call(Some((&p.name, e))),
            PropValue::Str(s) => crate::ui::container_call(Some((&p.name, &syn::parse_quote!(#s)))),
        },
    };
    let container = match container {
        Ok(c) => c,
        Err(e) => return quote! {{ #e ::runtime_core::view(::std::vec::Vec::new()) }},
    };
    quote! {
        ::runtime_core::view({
            let mut __c: ::std::vec::Vec<::runtime_core::Element>
                = ::std::vec::Vec::new();
            #( ::runtime_core::ChildList::append_to(#parts, &mut __c); )*
            __c
        }) #setters #container
    }
}

fn emit_when(props: &[&Prop], _children: Option<&[JsxNode]>) -> TokenStream2 {
    let cond = props
        .iter()
        .find(|p| p.name == "cond")
        .map(|p| emit_attr_value_raw(&p.value))
        .unwrap_or_else(|| quote! { || false });
    let then_e = props
        .iter()
        .find(|p| p.name == "then")
        .map(|p| emit_attr_value_raw(&p.value))
        .unwrap_or_else(|| quote! { || ::runtime_core::fragment(::std::vec::Vec::new()) });
    let other = props
        .iter()
        .find(|p| p.name == "otherwise")
        .map(|p| emit_attr_value_raw(&p.value))
        .unwrap_or_else(|| quote! { || ::runtime_core::fragment(::std::vec::Vec::new()) });
    quote! { ::runtime_core::when(#cond, #then_e, #other) }
}

fn emit_user(name: &Ident, props: &[Prop], children: Option<&[JsxNode]>) -> TokenStream2 {
    // Tag `Foo` dispatches via the `BuildElement` trait — a plain struct
    // literal plus a UFCS `build` call, no per-component macro (parity
    // with `ui!`; see `ui::emit_user` for the rationale). The tag is used
    // as the type name (a `pub type Foo = FooProps` alias bridges to the
    // real props), so `use …::Foo` imports keep working unchanged.
    let props_ty = name;

    // Closure literals are assigned after the literal, as in `ui!`
    // (`handler_props::assign_closures`).
    let mut closures: Vec<(&Ident, &Expr)> = Vec::new();
    let mut plain: Vec<&Prop> = Vec::new();
    for p in props {
        match &p.value {
            PropValue::Expr(e) if crate::handler_props::is_assigned(e) => closures.push((&p.name, e)),
            _ => plain.push(p),
        }
    }
    let field_assignments = plain.iter().map(|p| {
        let n = &p.name;
        let v = match &p.value {
            PropValue::Expr(e) => crate::float_lit::coerce_prop_value(e),
            PropValue::Str(_) => {
                let v = emit_attr_value_raw(&p.value);
                quote! { (#v).into() }
            }
        };
        quote! { #n: #v, }
    });

    let children_field = children.map(|kids| {
        let parts = kids.iter().map(emit_node);
        quote! {
            children: {
                let mut __c: ::std::vec::Vec<::runtime_core::Element>
                    = ::std::vec::Vec::new();
                #( ::runtime_core::ChildList::append_to(#parts, &mut __c); )*
                __c
            },
        }
    });

    // The fields this call site set (see `ui!`'s `emit_user`): a remote
    // bundle's import of an app component sends only these.
    let mut set: Vec<String> = props.iter().map(|p| p.name.to_string()).collect();
    if children.is_some() {
        set.push("children".to_string());
    }

    // `glue::__site` is `build_set`; `__remote_site!` spells the set for
    // this build (a slice, or a per-site type in a remote bundle build).
    let built = crate::handler_props::assign_closures(
        quote! {
            #props_ty {
                #(#field_assignments)*
                #children_field
                ..::runtime_vocabulary::__defaults()
            }
        },
        &closures,
    );
    let call = quote! {
        ::runtime_vocabulary::glue::__site(
            #built,
            ::runtime_vocabulary::__remote_site!([#(#set),*]),
        )
    };
    // Every required prop set, as `ui!` checks it.
    crate::ui::with_required_check(name, &set, call)
}

fn emit_if(cond: &Expr, then_body: &[JsxNode], else_body: Option<&[JsxNode]>) -> TokenStream2 {
    let then_expr = emit_block_as_primitive(then_body);
    let else_expr = match else_body {
        Some(body) => emit_block_as_primitive(body),
        None => quote! { ::runtime_core::fragment(::std::vec::Vec::new()) },
    };

    // Reactive when the condition can carry a signal read — a `.get()` anywhere,
    // OR a top-level call (`if use_focus()()`, `if state.is_active()`) whose read
    // isn't spelled `.get()` at the call site (the 0.0.1 freeze). Structural
    // conditions (comparisons, `&&`/`||`/`!`, literals) stay a plain static `if`
    // with borrowed captures — no `'static`/clone ceremony for no benefit. Mirrors
    // `ui!`'s `emit_if`; see that for the full rationale.
    if condition_is_reactive(cond) || matches!(cond, Expr::Call(_) | Expr::MethodCall(_)) {
        quote! {
            ::runtime_core::when(
                move || #cond,
                move || #then_expr,
                move || #else_expr,
            )
        }
    } else {
        quote! {
            if #cond { #then_expr } else { #else_expr }
        }
    }
}

fn condition_is_reactive(cond: &Expr) -> bool {
    let tokens = cond.to_token_stream().to_string();
    tokens.contains(".get()") || tokens.contains(". get ()")
}

/// Lower a `jsx!` `for` to the same type-driven dispatch `ui!` uses, so
/// reactivity is decided by the iterable's *type* (a `Signal<C>` →
/// keyed reactive `Element::Each`; any other `IntoIterator` → a flat,
/// built-once `Vec<Element>`). Each iteration contributes ONE element
/// (the body, view-wrapped if multi-node — `jsx!`'s existing per-row
/// semantics, unlike `ui!`'s sibling flattening).
///
/// Key handling matches `ui!`: with `, key = …` we emit the KEYED method
/// (both impls provide it); without one we emit the keyless method —
/// which only `StaticForEach` really has, so a keyless `for x in vec`
/// compiles while a keyless `for x in signal` is a COMPILE ERROR carrying
/// the `ReactiveListKeyed` diagnostic.
///
/// (Reactive *count ranges* — `for i in 0..n.get()` — are a `ui!`-only
/// nicety; in `jsx!` a range is `IntoIterator`, so it stays static, same
/// as before.)
fn emit_for(pat: &syn::Pat, iter: &Expr, key: Option<&Expr>, body: &[JsxNode]) -> TokenStream2 {
    let body_expr = emit_block_as_primitive(body);
    if let Some(k) = key {
        quote! {
            {
                #[allow(unused_imports)]
                use ::runtime_core::{StaticForEach as _, ReactiveForEach as _};
                (#iter).__idealyst_for_each_keyed(
                    move |#pat| #k,
                    move |#pat| {
                        let mut __row: ::std::vec::Vec<::runtime_core::Element>
                            = ::std::vec::Vec::new();
                        ::runtime_core::ChildList::append_to(#body_expr, &mut __row);
                        __row
                    },
                )
            }
        }
    } else {
        quote! {
            {
                #[allow(unused_imports)]
                use ::runtime_core::{StaticForEach as _, ReactiveForEach as _};
                (#iter).__idealyst_for_each(move |#pat| {
                    let mut __row: ::std::vec::Vec<::runtime_core::Element>
                        = ::std::vec::Vec::new();
                    ::runtime_core::ChildList::append_to(#body_expr, &mut __row);
                    __row
                })
            }
        }
    }
}

fn emit_block_as_primitive(nodes: &[JsxNode]) -> TokenStream2 {
    let body = match nodes.len() {
        0 => quote! { ::runtime_core::fragment(::std::vec::Vec::new()) },
        1 => match &nodes[0] {
            JsxNode::Fragment { children } => emit_fragment(children),
            n => emit_node(n),
        },
        _ => {
            let parts = nodes.iter().map(emit_node);
            quote! {
                ::runtime_core::fragment({
                    let mut __c: ::std::vec::Vec<::runtime_core::Element>
                        = ::std::vec::Vec::new();
                    #( ::runtime_core::ChildList::append_to(#parts, &mut __c); )*
                    __c
                })
            }
        }
    };
    quote! { ::runtime_core::IntoElement::into_element(#body) }
}

#[allow(dead_code)]
fn _unused(_: Span) {}

// =============================================================================
// Tests
// =============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_and_emit(input: TokenStream2) -> String {
        let jsx: Jsx = syn::parse2(input.clone()).expect("parse jsx");
        emit(jsx, &input).to_string()
    }

    fn parse_err(input: TokenStream2) -> String {
        match syn::parse2::<Jsx>(input.clone()) {
            Ok(j) => panic!("expected parse error, got: {}", emit(j, &input)),
            Err(e) => e.to_string(),
        }
    }

    /// Regression: `jsx!`'s `view` read none of its props, exactly like
    /// `ui!`'s did — `<view on_hover={h}>` compiled and installed
    /// nothing, and `test_id` / `disabled` were dropped too.
    #[test]
    fn regression_jsx_view_lowers_its_builder_props() {
        let out = parse_and_emit(quote! {
            <view on_hover={h} on_touch={t} test_id="v"></view>
        });
        assert!(out.contains(". on_hover ("), "{out}");
        assert!(out.contains(". on_touch ("), "{out}");
        assert!(out.contains(". test_id ("), "{out}");
        let out = parse_and_emit(quote! { <button label="x" disabled={d} leading_icon={I} /> });
        assert!(out.contains(". disabled ("), "{out}");
        assert!(out.contains(". leading_icon ("), "{out}");
    }

    /// Regression: an unknown prop on a `jsx!` primitive was dropped in
    /// silence; it is the same compile error `ui!` gives.
    #[test]
    fn regression_jsx_view_unknown_prop_is_a_compile_error() {
        let out = parse_and_emit(quote! { <view on_tuch={t}></view> });
        assert!(out.contains("`view` has no prop `on_tuch`"), "{out}");
        assert!(out.contains("did you mean `on_touch`?"), "{out}");
    }

    /// `<view container={true}>` lowers as `ui!`'s `view(container =
    /// true)` does: `true` chains `.container()`, `false` chains nothing,
    /// and a non-literal (or a string attribute) is a compile error.
    #[test]
    fn jsx_view_container_takes_a_bool_literal() {
        let out = parse_and_emit(quote! { <view container={true}></view> });
        assert!(out.contains(". container ()"), "{out}");
        let out = parse_and_emit(quote! { <view container={false}></view> });
        assert!(!out.contains(". container"), "{out}");
        assert!(!out.contains("compile_error"), "{out}");
        for src in [quote! { <view container={flag}></view> }, quote! { <view container="true"></view> }] {
            let out = parse_and_emit(src);
            assert!(out.contains("takes `true` or `false` as a literal"), "{out}");
        }
    }

    #[test]
    fn empty_jsx_emits_an_empty_fragment() {
        let out = parse_and_emit(quote! {});
        assert!(out.contains(":: runtime_core :: fragment"));
        assert!(out.contains("Vec :: new"));
    }

    #[test]
    fn self_closing_text_with_content_attr() {
        let out = parse_and_emit(quote! { <text content="hi" /> });
        assert!(out.contains(":: runtime_core :: text"));
        assert!(out.contains("\"hi\""));
    }

    #[test]
    fn text_with_string_child() {
        let out = parse_and_emit(quote! { <text>{"hello"}</text> });
        assert!(out.contains(":: runtime_core :: text"));
        assert!(out.contains("\"hello\""));
    }

    #[test]
    fn text_fstring_child_interpolates_like_ui() {
        // Peer-macro parity: `<text>{"count: {count}"}</text>` gets the
        // same typed-slot f-string lowering as `ui!`'s text literal.
        let out = parse_and_emit(quote! { <text>{"count: {count}"}</text> });
        assert!(out.contains("__idealyst_text_from_parts"), "got: {out}");
        assert!(out.contains("(count) . __idealyst_text_slot"), "got: {out}");
        // Placeholder-free literals stay verbatim.
        let out = parse_and_emit(quote! { <text>{"plain { prose"}</text> });
        assert!(!out.contains("__idealyst_text_from_parts"), "got: {out}");
    }

    #[test]
    fn text_runs_lowers_to_styled_text_like_ui() {
        // #3920 parity: `<text runs={v} />` is `ui!`'s `text(runs = v)`.
        let out = parse_and_emit(quote! { <text runs={runs} selectable={true} /> });
        assert!(out.contains(":: runtime_core :: styled_text (runs)"), "got: {out}");
        assert!(out.contains(". selectable (true)"), "got: {out}");
        assert!(!out.contains("compile_error"), "got: {out}");
        let out = parse_and_emit(quote! { <text runs={runs}>{"b"}</text> });
        assert!(out.contains("carry the whole text"), "got: {out}");
    }

    #[test]
    fn text_fstring_field_hole_like_ui() {
        // Peer-macro parity: a `{item.field}` hole reads one field, as in
        // `ui!` (routes through `ui::parse_fstring`).
        let out = parse_and_emit(quote! { <text>{"Tab {tab.label}"}</text> });
        assert!(out.contains("__idealyst_text_from_parts"), "got: {out}");
        assert!(out.contains("(& tab . label) . __idealyst_text_slot"), "got: {out}");
        assert!(!out.contains("compile_error"), "got: {out}");
    }

    #[test]
    fn regression_text_fstring_deep_path_is_error_like_ui() {
        // Peer-macro parity for the silent-literal footgun: a deeper path
        // (or an index or call) must fail to compile here too, not render
        // the literal braces.
        for lit in ["{a.b.c}", "{x.y()}", "{v[0]}"] {
            let out = parse_and_emit(quote! { <text>{#lit}</text> });
            assert!(out.contains("compile_error"), "{lit}: {out}");
            assert!(!out.contains("__idealyst_text_from_parts"), "{lit}: {out}");
        }
    }

    #[test]
    fn user_component_self_closing() {
        let out = parse_and_emit(quote! { <Counter label="x" value={score} /> });
        // Struct-literal + BuildElement dispatch (parity with ui!), through
        // `glue::__site` (`build_set` outside a remote bundle build), with
        // only the set passed through `__remote_site!`.
        assert!(out.contains("glue :: __site (Counter {"), "got: {out}");
        assert!(out.contains("__remote_site ! ([\"label\" , \"value\"])"), "got: {out}");
        // Each field is coerced via `.into()` (literal and braced expr).
        assert!(out.contains("(\"x\") . into ()"), "got: {out}");
        assert!(out.contains("(score) . into ()"), "got: {out}");
    }

    #[test]
    fn user_component_with_children() {
        let out = parse_and_emit(quote! {
            <Card title="T">
                <Counter value={s} />
            </Card>
        });
        assert!(out.contains("Card {"), "got: {out}");
        assert!(out.contains("children :"), "got: {out}");
        assert!(out.contains("Counter {"), "got: {out}");
    }

    #[test]
    fn ref_attr_emits_bind_call() {
        // Use lowercase `button` — PascalCase `Button` is reserved for
        // idea-ui's themed component and routes to user dispatch.
        let out = parse_and_emit(quote! {
            <button label="Click" on_click={f} ref={my_ref} />
        });
        assert!(out.contains(":: runtime_core :: button"));
        assert!(out.contains(". bind (my_ref)"));
    }

    #[test]
    fn ref_attr_on_user_component() {
        let out = parse_and_emit(quote! {
            <Counter value={s} ref={r} />
        });
        assert!(out.contains("Counter {"), "got: {out}");
        assert!(out.contains(". bind (r)"), "got: {out}");
    }

    #[test]
    fn mismatched_closing_tag_is_error() {
        let err = parse_err(quote! { <Card></Counter> });
        assert!(err.contains("mismatched closing tag"), "got: {err}");
    }

    #[test]
    fn reactive_if_rewrites_to_when() {
        let out = parse_and_emit(quote! {
            if flag.get() {
                <text content="on" />
            } else {
                <text content="off" />
            }
        });
        assert!(out.contains(":: runtime_core :: when"));
        assert!(out.contains("move ||"));
    }

    #[test]
    fn non_reactive_if_emits_plain_if() {
        let out = parse_and_emit(quote! {
            if some_bool {
                <text content="on" />
            } else {
                <text content="off" />
            }
        });
        assert!(!out.contains(":: runtime_core :: when"));
        assert!(out.contains("if some_bool"));
    }

    #[test]
    fn for_loop_emits_type_driven_dispatch() {
        let out = parse_and_emit(quote! {
            for n in items {
                <text content="x" />
            }
        });
        // Keyless `for` lowers to the type-driven `__idealyst_for_each`
        // dispatch (StaticForEach / ReactiveForEach), not a literal `for`.
        assert!(out.contains("__idealyst_for_each"));
        assert!(!out.contains("__idealyst_for_each_keyed"));
        assert!(out.contains("ChildList :: append_to"));
    }

    #[test]
    fn for_loop_with_key_emits_keyed_dispatch() {
        let out = parse_and_emit(quote! {
            for n in items, key = n.id {
                <text content="x" />
            }
        });
        assert!(out.contains("__idealyst_for_each_keyed"));
        assert!(out.contains("n . id"));
    }

    #[test]
    fn braced_child_expr_passes_through() {
        let out = parse_and_emit(quote! {
            <view>
                {existing_primitive}
            </view>
        });
        assert!(out.contains("existing_primitive"));
        assert!(out.contains("ChildList :: append_to"));
    }

    #[test]
    fn style_attr_on_primitive_emits_with_style() {
        let out = parse_and_emit(quote! {
            <text style={banner_style()}>{"hi"}</text>
        });
        assert!(out.contains(". with_style (banner_style"));
    }

    #[test]
    fn regression_multiple_top_level_elements_are_a_fragment_not_a_view() {
        let out = parse_and_emit(quote! {
            <text content="a" />
            <text content="b" />
        });
        assert!(out.contains(":: runtime_core :: fragment"));
        assert!(!out.contains(":: runtime_core :: view"));
        let count = out.matches(":: runtime_core :: text").count();
        assert_eq!(count, 2);
    }

    #[test]
    fn explicit_empty_children_block_works() {
        // <Foo></Foo> should be equivalent to <Foo />, just with an empty
        // children list emitted.
        let out = parse_and_emit(quote! { <view></view> });
        assert!(out.contains(":: runtime_core :: view"));
    }

    #[test]
    fn duplicate_ref_is_error() {
        let err = parse_err(quote! { <Button ref={a} ref={b} /> });
        assert!(err.contains("duplicate `ref`"), "got: {err}");
    }

    #[test]
    fn regression_fragment_as_top_level_adds_no_view() {
        // A bare fragment at the macro root has to become a Element,
        // so it is a fragment. The two text children flow through
        // ChildList::append_to.
        let out = parse_and_emit(quote! {
            <>
                <text content="a" />
                <text content="b" />
            </>
        });
        assert!(out.contains(":: runtime_core :: fragment"));
        assert!(!out.contains(":: runtime_core :: view"));
        let count = out.matches(":: runtime_core :: text").count();
        assert_eq!(count, 2);
    }

    #[test]
    fn fragment_inside_element_flattens_via_childlist() {
        // <view><><text/><text/></></view> — the fragment emits a
        // Vec<Element> that ChildList::append_to extends into the
        // view's children inline. No nested view container.
        let out = parse_and_emit(quote! {
            <view>
                <>
                    <text content="a" />
                    <text content="b" />
                </>
            </view>
        });
        // Outer view emission appears once; no inner view wrapping
        // the fragment.
        let view_count = out.matches(":: runtime_core :: view").count();
        assert_eq!(view_count, 1, "expected exactly one view emission, got: {out}");
        let text_count = out.matches(":: runtime_core :: text").count();
        assert_eq!(text_count, 2);
    }

    #[test]
    fn regression_fragment_in_if_branch_adds_no_view() {
        // `when(...)`'s branch closures return `Element`, so a fragment
        // used as a branch body needs the view wrapper.
        let out = parse_and_emit(quote! {
            if flag.get() {
                <>
                    <text content="a" />
                    <text content="b" />
                </>
            } else {
                <text content="off" />
            }
        });
        assert!(out.contains(":: runtime_core :: when"));
        // A branch closure returns one `Element`, so the fragment side is a
        // `fragment` call, not a bare Vec, and adds no view.
        assert!(out.contains(":: runtime_core :: fragment"), "{out}");
        assert!(!out.contains(":: runtime_core :: view"), "{out}");
    }

    #[test]
    fn empty_fragment_is_valid() {
        // `<></>` — degenerate but should parse.
        let out = parse_and_emit(quote! { <></> });
        assert!(out.contains(":: runtime_core :: fragment"));
    }

    #[test]
    fn fragment_with_mismatched_close_does_not_match_name() {
        // `<>` opens a fragment; `</Foo>` is *not* its close — the
        // children parser keeps going past `</>` only. A `</Foo>` after
        // `<>` should be unmatched. We expect a parse error.
        let err = parse_err(quote! { <><text content="a" /></Foo> });
        // The exact message isn't load-bearing — just confirm it errors.
        assert!(!err.is_empty());
    }

    #[test]
    fn user_component_with_fragment_child() {
        // <Card><>...</></Card> — fragment flattens into the user
        // component's children prop list.
        let out = parse_and_emit(quote! {
            <Card title="t">
                <>
                    <Counter value={s} />
                    <Counter value={t} />
                </>
            </Card>
        });
        assert!(out.contains("Card {"), "got: {out}");
        assert!(out.contains("(s) . into ()"), "got: {out}");
        assert!(out.contains("(t) . into ()"), "got: {out}");
        assert_eq!(out.matches("Counter {").count(), 2, "got: {out}");
    }
}
