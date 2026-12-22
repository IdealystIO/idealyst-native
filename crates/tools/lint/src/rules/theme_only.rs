//! `theme-only` — a hard-coded colour or size where the theme should
//! decide: a literal colour (`Color::from("#ff0000")`, `"rgb(…)"` in a
//! style block), or a literal on a spacing or type-scale property
//! (`padding: Length::Px(12.0)`, `font_size: 15.0`).
//!
//! Looked for in `stylesheet!` and `component_styles!` bodies, in
//! `StyleRules { … }` literals and `Color` constructors, including inside
//! `ui!` and `jsx!`. A token (`t.spacing.md()`, `Tokenized::token(…)`) follows
//! the theme, and a hard-coded value never does. `brand.rs` is exempt,
//! since that is where an app's theme is made (the engine drops this
//! rule's findings there). Widths, heights and border widths are layout,
//! not theme, and are not flagged; nor are `0`, percentages or `auto`.
//!
//! The design model's `design_check` runs this rule over the code a
//! model reaches through its escape nodes; it is a warning there unless
//! the model sets `strict_theme`.

use proc_macro2::{Delimiter, TokenStream, TokenTree};
use quote::ToTokens;

use crate::diagnostic::RawDiag;

pub(crate) const RULE: &str = "theme-only";

// The three predicates below are copied into the design model's
// `crates/design/model/src/v3/theme_only.rs`, which gives the same advice
// over JSON sheets and can't depend on this crate (it builds for wasm32).
// Keep both in step: the table in
// `crates/design/model/src/v3/theme_only_cases.txt` runs against each copy.

/// Properties a theme's colours decide (`StyleRules` field names).
fn colour_property(name: &str) -> bool {
    name.contains("color") || name.contains("background") || matches!(name, "fill" | "stroke" | "tint" | "shadow")
}

/// Properties the theme's spacing and type scales decide.
fn size_property(name: &str) -> bool {
    name.starts_with("padding") || name.starts_with("margin") || name.contains("radius") || name.contains("gap") || name == "font_size"
}

/// A string that is a CSS colour literal.
fn colour_literal(s: &str) -> bool {
    let s = s.trim();
    let hex = s.strip_prefix('#').is_some_and(|h| matches!(h.len(), 3 | 4 | 6 | 8) && h.chars().all(|c| c.is_ascii_hexdigit()));
    hex || ["rgb(", "rgba(", "hsl(", "hsla("].iter().any(|p| s.starts_with(p))
}

/// A numeric literal that isn't zero.
fn nonzero_number(t: &TokenTree) -> bool {
    let TokenTree::Literal(l) = t else { return false };
    let s = l.to_string();
    let digits: String = s.chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
    !digits.is_empty() && digits.parse::<f64>().is_ok_and(|n| n != 0.0)
}

fn string_literal(t: &TokenTree) -> Option<String> {
    let TokenTree::Literal(l) = t else { return None };
    let s = l.to_string();
    s.strip_prefix('"').and_then(|r| r.strip_suffix('"')).map(str::to_string)
}

/// `stylesheet! { … }` / `component_styles! { … }`: every `property:
/// value` inside, at any depth.
pub(crate) fn check_macro(node: &syn::Macro, out: &mut Vec<RawDiag>) {
    let Some(name) = node.path.segments.last().map(|s| s.ident.to_string()) else { return };
    match name.as_str() {
        "stylesheet" | "component_styles" => scan_block(node.tokens.clone(), out),
        "ui" | "jsx" => scan_ui(node.tokens.clone(), out),
        _ => {}
    }
}

/// Rust expressions in a UI macro are opaque to the file's AST walk.
fn scan_ui(tokens: TokenStream, out: &mut Vec<RawDiag>) {
    let tokens: Vec<_> = tokens.into_iter().collect();
    for (index, token) in tokens.iter().enumerate() {
        let TokenTree::Ident(name) = token else { continue };
        let tail = &tokens[index..];
        if name == "StyleRules" && matches!(tail.get(1), Some(TokenTree::Group(body)) if body.delimiter() == Delimiter::Brace) {
            if let Ok(style) = syn::parse2(tail[..2].iter().cloned().collect()) {
                check_struct(&style, out);
            }
        } else if name == "Color" {
            let call = match tail {
                [_, TokenTree::Group(args), ..] if args.delimiter() == Delimiter::Parenthesis => &tail[..2],
                [_, TokenTree::Punct(a), TokenTree::Punct(b), TokenTree::Ident(_), TokenTree::Group(args), ..]
                    if a.as_char() == ':' && b.as_char() == ':' && args.delimiter() == Delimiter::Parenthesis => &tail[..5],
                _ => continue,
            };
            if let Ok(call) = syn::parse2(call.iter().cloned().collect()) {
                check_call(&call, out);
            }
        }
    }
    for token in tokens {
        if let TokenTree::Group(group) = token {
            scan_ui(group.stream(), out);
        }
    }
}

/// `StyleRules { field: value, … }`.
pub(crate) fn check_struct(node: &syn::ExprStruct, out: &mut Vec<RawDiag>) {
    if node.path.segments.last().is_none_or(|s| s.ident != "StyleRules") {
        return;
    }
    for field in &node.fields {
        let syn::Member::Named(name) = &field.member else { continue };
        check_value(&name.to_string(), field.expr.to_token_stream(), out);
    }
}

/// `Color::from("#…")`, `Color::rgb(…)`, `Color("#…")` anywhere.
pub(crate) fn check_call(node: &syn::ExprCall, out: &mut Vec<RawDiag>) {
    let syn::Expr::Path(func) = &*node.func else { return };
    let segs: Vec<String> = func.path.segments.iter().map(|s| s.ident.to_string()).collect();
    let is_colour_ctor = match segs.as_slice() {
        [.., ty, f] if ty == "Color" => matches!(f.as_str(), "from" | "new" | "rgb" | "rgba" | "hex" | "hsl"),
        [.., ty] => ty == "Color",
        _ => false,
    };
    if !is_colour_ctor {
        return;
    }
    let numeric = segs.last().is_some_and(|f| matches!(f.as_str(), "rgb" | "rgba" | "hsl"));
    let span = node.args.iter().find_map(|a| match a {
        syn::Expr::Lit(syn::ExprLit { lit: syn::Lit::Str(s), .. }) if colour_literal(&s.value()) => Some(s.span()),
        syn::Expr::Lit(syn::ExprLit { lit: syn::Lit::Int(_) | syn::Lit::Float(_), .. }) if numeric => {
            let color = func.path.segments.iter().rev().nth(1)?;
            Some(color.ident.span())
        }
        _ => None,
    });
    if let Some(span) = span {
        out.push(colour_diag(span));
    }
}

fn colour_diag(span: proc_macro2::Span) -> RawDiag {
    RawDiag::new(RULE, "a hard-coded colour: it won't follow the theme".to_string(), span)
        .with_help("use a theme token (`t.colors.…()` in a sheet, a tone or variant on a component); colours are made in brand.rs")
}

fn size_diag(property: &str, span: proc_macro2::Span) -> RawDiag {
    RawDiag::new(RULE, format!("a hard-coded size on `{property}`: it won't follow the theme's scale"), span)
        .with_help("use a theme token (`t.spacing.md()`, `t.radius.sm()`, a type scale step)")
}

/// Walk a style block's tokens: each `ident : value` pair, and nested
/// groups (`base(t) { … }`, `variant size { … }`).
fn scan_block(tokens: TokenStream, out: &mut Vec<RawDiag>) {
    let trees: Vec<TokenTree> = tokens.into_iter().collect();
    let mut i = 0;
    while i < trees.len() {
        match &trees[i] {
            TokenTree::Ident(name) if matches!(trees.get(i + 1), Some(TokenTree::Punct(p)) if p.as_char() == ':' && p.spacing() == proc_macro2::Spacing::Alone) =>
            {
                // The value runs to the next top-level comma.
                let start = i + 2;
                let mut end = start;
                while end < trees.len() && !matches!(&trees[end], TokenTree::Punct(p) if p.as_char() == ',') {
                    end += 1;
                }
                let value: TokenStream = trees[start..end].iter().cloned().collect();
                check_value(&name.to_string(), value, out);
                i = end + 1;
            }
            TokenTree::Group(g) if g.delimiter() == Delimiter::Brace => {
                scan_block(g.stream(), out);
                i += 1;
            }
            _ => i += 1,
        }
    }
}

/// One property's value: a colour literal on a colour property, a literal
/// number on a scale property.
fn check_value(property: &str, value: TokenStream, out: &mut Vec<RawDiag>) {
    let flat = flatten(value);
    if colour_property(property) {
        if let Some(t) = flat.iter().find(|t| string_literal(t).is_some_and(|s| colour_literal(&s))) {
            out.push(colour_diag(t.span()));
            return;
        }
        // `Color::rgb(255, 0, 0)` inside a macro body, where the call
        // check can't see it.
        for w in flat.windows(4) {
            if matches!((&w[0], &w[3]), (TokenTree::Ident(ty), TokenTree::Ident(f)) if ty == "Color" && matches!(f.to_string().as_str(), "rgb" | "rgba" | "hsl")) {
                out.push(colour_diag(w[0].span()));
                return;
            }
        }
    }
    if size_property(property) {
        // Any token read (`t.…`, `Tokenized::token`) makes it themed.
        let themed = flat.iter().any(|t| matches!(t, TokenTree::Ident(i) if i == "t" || i == "token" || i == "Tokenized"));
        // A percent or a viewport unit (`Length::Vh(100.0)`, `vh(100.0)`)
        // is relative to its container or the screen, never a magic size.
        let relative = flat.iter().any(|t| matches!(t, TokenTree::Ident(i) if relative_unit(&i.to_string())));
        if !themed && !relative {
            if let Some(t) = flat.iter().find(|t| nonzero_number(t)) {
                out.push(size_diag(property, t.span()));
            }
        }
    }
}

/// A `Length` constructor or variant for a relative size: a percent or a
/// viewport unit.
fn relative_unit(ident: &str) -> bool {
    matches!(
        ident,
        "pct" | "Percent" | "Vw" | "Vh" | "Vmin" | "Vmax" | "Dvh" | "Svh" | "Lvh" | "vw" | "vh" | "vmin" | "vmax" | "dvh" | "svh" | "lvh"
    )
}

/// Every token, groups opened.
fn flatten(tokens: TokenStream) -> Vec<TokenTree> {
    let mut out = Vec::new();
    for t in tokens {
        match t {
            TokenTree::Group(g) => out.extend(flatten(g.stream())),
            other => out.push(other),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use crate::{lint_source, Config};
    use std::path::Path;

    fn rules(src: &str, file: &str) -> Vec<(usize, &'static str)> {
        lint_source(src, Path::new(file), &Config::default())
            .unwrap()
            .into_iter()
            .filter(|d| d.rule == super::RULE)
            .map(|d| (d.line_start, d.rule))
            .collect()
    }

    #[test]
    fn hard_coded_colours_and_scale_sizes_are_flagged() {
        let src = r##"
stylesheet! {
    Bar<IdeaThemeRef> {
        base(t) {
            background: Color::from("#ff0000"),
            padding: Length::Px(12.0),
            gap: t.spacing.md(),
            width: Length::Px(120.0),
            margin_top: 0.0,
            color: t.colors.text(),
        }
    }
}
fn chart() -> StyleRules {
    let _ = Color::rgb(10, 20, 30);
    StyleRules { border_radius: Some(Length::Px(6.0).into()), height: Some(Length::Px(8.0).into()), ..Default::default() }
}
"##;
        let found: Vec<usize> = rules(src, "src/charts.rs").into_iter().map(|(l, _)| l).collect();
        assert_eq!(found, [5, 6, 15, 16], "colour, padding, a Color::rgb call, a radius; width, height, 0 and tokens pass");
    }

    /// A viewport unit sizes against the screen, like a percent against
    /// the parent: neither is a magic number the theme should own.
    #[test]
    fn viewport_units_are_not_magic_sizes() {
        let src = r##"
stylesheet! {
    Hero<IdeaThemeRef> {
        base(_t) {
            padding_top: Length::Vh(10.0),
            gap: Length::vw(2.0),
            font_size: Length::Vmin(4.0),
            margin_bottom: Length::Dvh(5.0),
            padding_left: Length::Px(64.0),
        }
    }
}
"##;
        let found: Vec<usize> = rules(src, "src/hero.rs").into_iter().map(|(l, _)| l).collect();
        assert_eq!(found, [9], "only the px padding is flagged");
    }

    #[test]
    fn brand_rs_makes_the_theme_and_is_exempt() {
        let src = r##"fn install() { let _ = Color::from("#335"); }"##;
        assert_eq!(rules(src, "src/charts.rs").len(), 1);
        assert!(rules(src, "src/brand.rs").is_empty());
    }

    /// The design model's copy of the predicates runs the same table
    /// (see the comment above `colour_property`).
    #[test]
    fn predicates_match_the_design_model_copy() {
        let table = include_str!("../../../../design/model/src/v3/theme_only_cases.txt");
        let mut n = 0;
        for line in table.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
            let [pred, input, verdict] = line.split('|').collect::<Vec<_>>()[..] else { panic!("bad line `{line}`") };
            let got = match pred {
                "colour_property" => super::colour_property(input),
                "size_property" => super::size_property(input),
                "colour_literal" => super::colour_literal(input),
                other => panic!("unknown predicate `{other}`"),
            };
            assert_eq!(got.to_string(), verdict, "{line}");
            n += 1;
        }
        assert!(n >= 10);
    }
}
