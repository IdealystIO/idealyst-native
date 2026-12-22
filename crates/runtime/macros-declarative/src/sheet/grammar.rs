//! The `component_styles!` / `stylesheet!` grammar, read again for the
//! lowering.
//!
//! The macros themselves parse in `runtime-macros-expand`
//! (`stylesheet.rs`, `component_styles.rs`), which depends on this crate,
//! so their AST can't be shared without a cycle. This parser reads the
//! same grammar into the shape the lowering needs and nothing more. It
//! runs on input the macro has already accepted, so it validates only
//! what the lowering relies on; anything it can't read is refused as
//! `sheet_not_data` (never a panic), so a grammar the macro grows later
//! shows up as a refusal and a failing test here, not as a wrong sheet.

use proc_macro2::{Span, TokenStream};
use syn::parse::{Parse, ParseStream};
use syn::punctuated::Punctuated;
use syn::{braced, bracketed, parenthesized, Attribute, Expr, Ident, Token, Type, Visibility};

/// Which macro the input is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// `component_styles! { pub Badge<V> { axis … slot … } }`.
    ComponentStyles,
    /// `stylesheet! { pub Card<V> { base(t) { … } … } }`.
    Stylesheet,
}

/// A whole declaration.
pub struct Decl {
    pub source: Source,
    pub name: Ident,
    /// The `<…>` type: the token vocabulary.
    pub vocabulary: Type,
    /// Component-level `axis name { #[default] a, b }` (component_styles!).
    pub axes: Vec<AxisDecl>,
    /// One per `slot` (component_styles!), or the one sheet (stylesheet!).
    pub slots: Vec<Slot>,
}

/// The lowering needs only the default: an axis's values are its arms.
pub struct AxisDecl {
    pub name: Ident,
    pub default: Option<Ident>,
}

pub struct Slot {
    pub name: Ident,
    /// `extend(path)`: a Rust hook that computes arms.
    pub extend: Option<Span>,
    pub body: Body,
}

/// A sheet body: `base` then any sections.
pub struct Body {
    pub base: Block,
    pub variants: Vec<Variant>,
    /// `override name: Type` lines (stylesheet! only).
    pub overrides: Vec<Ident>,
    pub transitions: Vec<Transition>,
    pub states: Vec<(Ident, Block)>,
    pub breakpoints: Vec<(Ident, Block)>,
    /// `container (min_width: N)`: the threshold literal and its rules.
    pub containers: Vec<(syn::Lit, Block)>,
    pub compounds: Vec<(Vec<(Ident, Ident)>, Block)>,
}

/// One rules block and the token binding its values read (`t`).
pub struct Block {
    pub binding: Ident,
    pub fields: Vec<(Ident, Expr)>,
}

pub struct Variant {
    pub axis: Ident,
    pub arms: Vec<Arm>,
}

pub struct Arm {
    pub name: Ident,
    pub default: bool,
    pub rules: Block,
    /// `breakpoint lg { … }` inside the arm (#3861).
    pub breakpoints: Vec<(Ident, Block)>,
}

pub struct Transition {
    pub property: Ident,
    pub duration: syn::LitInt,
    pub easing: Ident,
    pub bezier: Option<Vec<Expr>>,
}

/// Parse a macro input (the tokens inside `component_styles! { … }` or
/// `stylesheet! { … }`).
pub fn parse(tokens: TokenStream) -> syn::Result<Decl> {
    syn::parse2(tokens)
}

impl Parse for Decl {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        input.call(Attribute::parse_outer)?;
        let _: Visibility = input.parse()?;
        let name: Ident = input.parse()?;
        input.parse::<Token![<]>()?;
        let vocabulary: Type = input.parse()?;
        input.parse::<Token![>]>()?;
        let body;
        braced!(body in input);
        // A component_styles! body opens with `axis` or `slot` (after any
        // docs); a stylesheet! body with `base`.
        let fork = body.fork();
        fork.call(Attribute::parse_outer)?;
        let first: Ident = fork.parse()?;
        if first == "base" {
            let sheet = parse_body(&body)?;
            let slot = Slot { name: name.clone(), extend: None, body: sheet };
            return Ok(Decl { source: Source::Stylesheet, name, vocabulary, axes: Vec::new(), slots: vec![slot] });
        }
        let mut axes = Vec::new();
        let mut slots = Vec::new();
        while !body.is_empty() {
            body.call(Attribute::parse_outer)?;
            let kw: Ident = body.parse()?;
            if kw == "axis" {
                let axis: Ident = body.parse()?;
                let vals;
                braced!(vals in body);
                let mut default = None;
                while !vals.is_empty() {
                    let is_default =
                        vals.call(Attribute::parse_outer)?.iter().any(|a| a.path().is_ident("default"));
                    let v: Ident = vals.parse()?;
                    if is_default {
                        default = Some(v);
                    }
                    if vals.is_empty() {
                        break;
                    }
                    vals.parse::<Token![,]>()?;
                }
                axes.push(AxisDecl { name: axis, default });
            } else if kw == "slot" {
                let slot: Ident = body.parse()?;
                let sbody;
                braced!(sbody in body);
                let extend = if sbody.fork().parse::<Ident>().is_ok_and(|i| i == "extend") {
                    let kw: Ident = sbody.parse()?;
                    let args;
                    parenthesized!(args in sbody);
                    let _: TokenStream = args.parse()?;
                    Some(kw.span())
                } else {
                    None
                };
                slots.push(Slot { name: slot, extend, body: parse_body(&sbody)? });
            } else {
                return Err(syn::Error::new(kw.span(), format!("expected `axis` or `slot`, got `{kw}`")));
            }
        }
        Ok(Decl { source: Source::ComponentStyles, name, vocabulary, axes, slots })
    }
}

fn binding(input: ParseStream) -> syn::Result<Ident> {
    let args;
    parenthesized!(args in input);
    args.parse()
}

fn parse_body(body: ParseStream) -> syn::Result<Body> {
    let base_kw: Ident = body.parse()?;
    if base_kw != "base" {
        return Err(syn::Error::new(base_kw.span(), "expected `base(theme) { … }`"));
    }
    let b = binding(body)?;
    let base = rules(body, b)?;
    let mut out = Body {
        base,
        variants: Vec::new(),
        overrides: Vec::new(),
        transitions: Vec::new(),
        states: Vec::new(),
        breakpoints: Vec::new(),
        containers: Vec::new(),
        compounds: Vec::new(),
    };
    while !body.is_empty() {
        body.call(Attribute::parse_outer)?;
        if body.peek(Token![override]) {
            body.parse::<Token![override]>()?;
            let name: Ident = body.parse()?;
            body.parse::<Token![:]>()?;
            let _: Type = body.parse()?;
            let _ = body.parse::<Token![,]>();
            out.overrides.push(name);
            continue;
        }
        let kw: Ident = body.parse()?;
        match kw.to_string().as_str() {
            "variant" => {
                let axis: Ident = body.parse()?;
                let arms_body;
                braced!(arms_body in body);
                let mut arms = Vec::new();
                while !arms_body.is_empty() {
                    arms.push(arm(&arms_body)?);
                }
                out.variants.push(Variant { axis, arms });
            }
            "transitions" => {
                let block;
                braced!(block in body);
                while !block.is_empty() {
                    let property: Ident = block.parse()?;
                    block.parse::<Token![:]>()?;
                    let duration: syn::LitInt = block.parse()?;
                    let easing: Ident = block.parse()?;
                    let bezier = if easing == "cubic_bezier" {
                        let args;
                        parenthesized!(args in block);
                        Some(Punctuated::<Expr, Token![,]>::parse_terminated(&args)?.into_iter().collect())
                    } else {
                        None
                    };
                    let _ = block.parse::<Token![,]>();
                    out.transitions.push(Transition { property, duration, easing, bezier });
                }
            }
            "state" => {
                let name: Ident = body.parse()?;
                let b = binding(body)?;
                out.states.push((name, rules(body, b)?));
            }
            "breakpoint" => {
                let name: Ident = body.parse()?;
                let b = binding(body)?;
                out.breakpoints.push((name, rules(body, b)?));
            }
            "compound" => {
                let cond;
                parenthesized!(cond in body);
                let mut when = Vec::new();
                while !cond.is_empty() {
                    let axis: Ident = cond.parse()?;
                    cond.parse::<Token![:]>()?;
                    let value: Ident = cond.parse()?;
                    when.push((axis, value));
                    if cond.is_empty() {
                        break;
                    }
                    cond.parse::<Token![,]>()?;
                }
                let b = binding(body)?;
                out.compounds.push((when, rules(body, b)?));
            }
            "container" => {
                let query;
                parenthesized!(query in body);
                let cmp: Ident = query.parse()?;
                if cmp != "min_width" {
                    return Err(syn::Error::new(cmp.span(), "only `min_width` container queries"));
                }
                query.parse::<Token![:]>()?;
                let lit: syn::Lit = query.parse()?;
                let b = binding(body)?;
                out.containers.push((lit, rules(body, b)?));
            }
            other => return Err(syn::Error::new(kw.span(), format!("unknown sheet section `{other}`"))),
        }
    }
    Ok(out)
}

fn arm(input: ParseStream) -> syn::Result<Arm> {
    let mut default = false;
    if input.peek(Token![#]) {
        input.parse::<Token![#]>()?;
        let attr;
        bracketed!(attr in input);
        let marker: Ident = attr.parse()?;
        default = marker == "default";
    }
    let name: Ident = input.parse()?;
    let b = binding(input)?;
    let content;
    braced!(content in input);
    let mut fields = Vec::new();
    let mut breakpoints: Vec<(Ident, Block)> = Vec::new();
    while !content.is_empty() {
        let field: Ident = content.parse()?;
        if field == "breakpoint" && !content.peek(Token![:]) {
            let bp: Ident = content.parse()?;
            let inner_binding = if content.peek(syn::token::Paren) { binding(&content)? } else { b.clone() };
            breakpoints.push((bp, rules(&content, inner_binding)?));
            let _ = content.parse::<Token![,]>();
            continue;
        }
        content.parse::<Token![:]>()?;
        fields.push((field, content.parse()?));
        let _ = content.parse::<Token![,]>();
    }
    Ok(Arm { name, default, rules: Block { binding: b, fields }, breakpoints })
}

fn rules(input: ParseStream, binding: Ident) -> syn::Result<Block> {
    let content;
    braced!(content in input);
    let mut fields = Vec::new();
    while !content.is_empty() {
        let field: Ident = content.parse()?;
        if field == "breakpoint" && !content.peek(Token![:]) {
            // A breakpoint block where only rules may go (inside an arm's
            // breakpoint, or in `base`): the macro refuses it too.
            return Err(syn::Error::new(field.span(), "a `breakpoint` block can't nest here"));
        }
        content.parse::<Token![:]>()?;
        fields.push((field, content.parse()?));
        let _ = content.parse::<Token![,]>();
    }
    Ok(Block { binding, fields })
}
