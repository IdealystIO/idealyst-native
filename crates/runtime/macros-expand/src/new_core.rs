//! Path retargeting for every macro's output.
//!
//! Every proc-macro entry point that emits core paths pipes its OUTPUT
//! through [`retarget`] (via `finish()` in lib.rs), which rewrites
//! absolute `::runtime_core::…` path heads to
//! `::runtime_vocabulary::glue::…`. The glue module
//! (`crates/runtime/vocabulary/src/glue.rs`) provides the names and call
//! shapes the emission relies on (`view(children)`, `ChildList`,
//! `IntoElement`, `BuildElement`, `when`/`switch`, the dispatch traits,
//! the f-string slot machinery). Landing on the vocabulary means a
//! component library needs no `runtime-core` dependency.
//!
//! ## Why output rewriting instead of editing ~300 emission sites
//!
//! Threading a different path root through every `quote!` in
//! ui.rs/jsx.rs/inline_props.rs/… touches every emission site; rewriting
//! the assembled output keeps the retarget a single reviewable seam.
//!
//! ## Scope of the rewrite — and its documented edge
//!
//! Only absolute path heads are rewritten: the token sequence
//! `:: runtime_core` (a joint `::` punct pair immediately followed by
//! the ident `runtime_core`), recursively inside groups. Macro-emitted
//! core references are always absolute, so this catches all of them. A
//! USER expression inside a `ui!` body or `#[component]` fn that spells
//! an absolute `::runtime_core::…` path is rewritten too, documented
//! here on purpose: `runtime_core`'s root is `glue::*`, so the remap
//! either lands on the same item or fails loudly with a
//! `runtime_vocabulary::glue` path in the error. Unqualified
//! `runtime_core::…` user paths are NOT touched.
//!
//! The body of a `ui! { … }` / `jsx! { … }` invocation found in the
//! output is passed through as is: it is that macro's input, and what the
//! macro emits from it is retargeted by the macro's own `finish()`. A
//! user path inside one is still rewritten, one expansion later.
//!
//! ## An app that depends only on `idealyst`
//!
//! An absolute `::runtime_vocabulary::…` path resolves only in a crate that
//! depends on `runtime-vocabulary` itself. An app may depend on the
//! `idealyst` facade alone, which re-exports the runtime crates under
//! `idealyst::__private`. [`root`] reads the manifest of the crate being
//! compiled (`CARGO_MANIFEST_DIR`, once per crate) and picks
//! [`Root::Facade`] for such a crate: the runtime crate heads
//! (`::runtime_core`, `::runtime_vocabulary`, `::runtime_scene`,
//! `::runtime_world`) are then rewritten to
//! `::idealyst::__private::<crate>`. A crate that names
//! `runtime-vocabulary` among its dependencies (the framework's own
//! crates, idea-ui, the SDKs, an app that lists the runtime crates) keeps
//! [`Root::Vocabulary`], so its output is what it always was.
//!
//! The derives (`Tokens`, `Key`, `Remote`, `IdealystSchema`), `#[host_fn]`,
//! `#[robot_fn]`, `__remote_key_table!` and the catalog macros (`recipe!`,
//! `doc_scope!`, `#[idealyst_tool]`) go through `finish_paths()` instead:
//! the facade rewrite only. Their output spells the runtime crates as a
//! crate that depends on them names them, and the `::runtime_core` →
//! `::runtime_vocabulary::glue` step would break a crate that depends on
//! `runtime-core` alone. `crates/dev/facade-only` uses each of them, and
//! is checked with `--features idealyst/dev` too, where the catalog macros
//! emit their registrations.

use proc_macro2::{Delimiter, Group, Ident, Punct, Spacing, TokenStream as TokenStream2, TokenTree};

/// Where macro output roots its absolute paths, for the crate being
/// compiled. See the module docs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Root {
    /// `::runtime_vocabulary::…`, with `::runtime_core` mapped to
    /// `::runtime_vocabulary::glue`.
    Vocabulary,
    /// `::<facade>::__private::<crate>::…`, the facade being the
    /// dependency's name in the crate (`idealyst`, or its rename).
    Facade(String),
}

/// The [`Root`] for the crate being compiled, read from its manifest once
/// per crate. [`Root::Vocabulary`] when the manifest cannot be read
/// (a macro expanded outside cargo).
pub(crate) fn root() -> Root {
    use std::cell::RefCell;
    use std::collections::HashMap;
    thread_local! {
        static CACHE: RefCell<HashMap<String, Root>> = RefCell::new(HashMap::new());
    }
    let Ok(dir) = std::env::var("CARGO_MANIFEST_DIR") else { return Root::Vocabulary };
    if let Some(r) = CACHE.with(|c| c.borrow().get(&dir).cloned()) {
        return r;
    }
    let r = std::fs::read_to_string(std::path::Path::new(&dir).join("Cargo.toml"))
        .map(|text| root_for_manifest(&text))
        .unwrap_or(Root::Vocabulary);
    CACHE.with(|c| c.borrow_mut().insert(dir, r.clone()));
    r
}

/// [`root`] for a manifest's text: [`Root::Facade`] when a dependency is
/// the `idealyst` package and none is `runtime-vocabulary`. Every
/// dependency table counts (`[dependencies]`, `[dev-dependencies]`, and
/// their `[target.'…'.…]` forms), since the macros expand in tests and
/// examples too, and a `package = "…"` rename is followed.
pub(crate) fn root_for_manifest(text: &str) -> Root {
    let Ok(doc) = text.parse::<toml::Table>() else { return Root::Vocabulary };
    fn take<'a>(t: &'a toml::Table, tables: &mut Vec<&'a toml::Table>) {
        for key in ["dependencies", "dev-dependencies"] {
            if let Some(toml::Value::Table(deps)) = t.get(key) {
                tables.push(deps);
            }
        }
    }
    let mut tables: Vec<&toml::Table> = Vec::new();
    take(&doc, &mut tables);
    if let Some(toml::Value::Table(targets)) = doc.get("target") {
        for target in targets.values() {
            if let toml::Value::Table(t) = target {
                take(t, &mut tables);
            }
        }
    }
    let mut facade = None;
    for deps in tables {
        for (key, value) in deps {
            let package = value.get("package").and_then(|p| p.as_str()).unwrap_or(key);
            match package {
                "runtime-vocabulary" => return Root::Vocabulary,
                "idealyst" if facade.is_none() => facade = Some(key.replace('-', "_")),
                _ => {}
            }
        }
    }
    facade.map(Root::Facade).unwrap_or(Root::Vocabulary)
}

/// Rewrite absolute `::runtime_core` path heads to
/// `::runtime_vocabulary::glue` throughout `stream` (recursing into
/// groups), preserving spans. [`retarget_to`] with [`Root::Vocabulary`];
/// the macros call `retarget_to` with the crate's own root, so only the
/// tests pin this fixed one.
#[cfg(test)]
pub(crate) fn retarget(stream: TokenStream2) -> TokenStream2 {
    retarget_to(stream, &Root::Vocabulary)
}

/// The path heads a [`Root::Facade`] rewrites, and the crate each lands on
/// under `__private` (`runtime_core`'s root is the vocabulary's `glue`).
fn facade_target(head: &str) -> Option<(&'static str, bool)> {
    match head {
        "runtime_core" => Some(("runtime_vocabulary", true)),
        "runtime_vocabulary" => Some(("runtime_vocabulary", false)),
        "runtime_scene" => Some(("runtime_scene", false)),
        "runtime_world" => Some(("runtime_world", false)),
        _ => None,
    }
}

/// Rewrite absolute runtime path heads in `stream` for `root`.
pub(crate) fn retarget_to(stream: TokenStream2, root: &Root) -> TokenStream2 {
    let tokens: Vec<TokenTree> = stream.into_iter().collect();
    let mut out: Vec<TokenTree> = Vec::with_capacity(tokens.len());
    let mut i = 0;
    while i < tokens.len() {
        // Match `:` (joint) `:` `runtime_core`.
        if i + 2 < tokens.len() {
            if let (TokenTree::Punct(p1), TokenTree::Punct(p2), TokenTree::Ident(id)) =
                (&tokens[i], &tokens[i + 1], &tokens[i + 2])
            {
                // A LEADING `::` only: if the previous token is a
                // path-segment ident, this `::` is a mid-path separator
                // (`some_seg::runtime_core::…`) — a user path rooted
                // elsewhere; leave it alone. Keywords are `Ident`
                // tokens too (`as ::runtime_core::X`,
                // `impl ::runtime_core::T for …`, `use ::runtime_core::…`)
                // but can never be a path segment, so they do NOT
                // suppress the rewrite.
                //
                // Order matters for cost: `as_char` and `spacing` are
                // free, while comparing an `Ident` to a string and
                // `to_string()` on the previous one each allocate —
                // inside a real proc-macro server they are round trips
                // to the compiler. They run only once the cheap checks
                // have established this really is `::runtime_core`.
                if let Root::Facade(facade) = root {
                    if p1.as_char() == ':' && p1.spacing() == Spacing::Joint && p2.as_char() == ':' {
                        let head = id.to_string();
                        if let Some((krate, glue)) = facade_target(&head) {
                            if !matches!(
                                out.last(),
                                Some(TokenTree::Ident(prev)) if !is_non_segment_keyword(&prev.to_string())
                            ) {
                                let span = id.span();
                                let sep = |out: &mut Vec<TokenTree>| {
                                    let mut c1 = Punct::new(':', Spacing::Joint);
                                    c1.set_span(span);
                                    let mut c2 = Punct::new(':', Spacing::Alone);
                                    c2.set_span(span);
                                    out.push(TokenTree::Punct(c1));
                                    out.push(TokenTree::Punct(c2));
                                };
                                out.push(tokens[i].clone());
                                out.push(tokens[i + 1].clone());
                                out.push(TokenTree::Ident(Ident::new(facade, span)));
                                sep(&mut out);
                                out.push(TokenTree::Ident(Ident::new("__private", span)));
                                sep(&mut out);
                                out.push(TokenTree::Ident(Ident::new(krate, span)));
                                if glue {
                                    sep(&mut out);
                                    out.push(TokenTree::Ident(Ident::new("glue", span)));
                                }
                                i += 3;
                                continue;
                            }
                        }
                    }
                } else if p1.as_char() == ':'
                    && p1.spacing() == Spacing::Joint
                    && p2.as_char() == ':'
                    && id == "runtime_core"
                    && !matches!(
                        out.last(),
                        Some(TokenTree::Ident(prev)) if !is_non_segment_keyword(&prev.to_string())
                    )
                {
                    let span = id.span();
                    out.push(tokens[i].clone());
                    out.push(tokens[i + 1].clone());
                    out.push(TokenTree::Ident(Ident::new("runtime_vocabulary", span)));
                    let mut c1 = Punct::new(':', Spacing::Joint);
                    c1.set_span(span);
                    let mut c2 = Punct::new(':', Spacing::Alone);
                    c2.set_span(span);
                    out.push(TokenTree::Punct(c1));
                    out.push(TokenTree::Punct(c2));
                    out.push(TokenTree::Ident(Ident::new("glue", span)));
                    i += 3;
                    continue;
                }
            }
        }
        // `ui! { … }` / `jsx! { … }` inside the output (a `#[component]`
        // body is mostly these): push the invocation through untouched.
        // Its tokens are that macro's INPUT, and whatever it emits from
        // them passes through its own `finish()` → `retarget` when it
        // expands, so walking them here only rebuilt every group of every
        // component body for nothing — ~75% of the retarget cost of
        // `#[component]` output on CrewForge's projects crate.
        if let (TokenTree::Ident(id), Some(TokenTree::Punct(bang)), Some(TokenTree::Group(_))) =
            (&tokens[i], tokens.get(i + 1), tokens.get(i + 2))
        {
            if bang.as_char() == '!' && (id == "ui" || id == "jsx") {
                out.extend(tokens[i..i + 3].iter().cloned());
                i += 3;
                continue;
            }
        }
        match &tokens[i] {
            TokenTree::Group(g) => {
                let mut ng = Group::new(g.delimiter(), retarget_to(g.stream(), root));
                ng.set_span(g.span());
                // Preserve the delimiter kind (None-delimited groups
                // matter for precedence).
                debug_assert!(matches!(
                    g.delimiter(),
                    Delimiter::Parenthesis
                        | Delimiter::Brace
                        | Delimiter::Bracket
                        | Delimiter::None
                ));
                out.push(TokenTree::Group(ng));
            }
            other => out.push(other.clone()),
        }
        i += 1;
    }
    out.into_iter().collect()
}

/// Keywords that may directly precede an ABSOLUTE `::path` (they can
/// never be path segments themselves). `crate`/`self`/`super`/`Self`
/// are deliberately absent — those ARE segments (`self::runtime_core`
/// would be a user path).
fn is_non_segment_keyword(ident: &str) -> bool {
    matches!(
        ident,
        "as" | "use" | "impl" | "for" | "in" | "dyn" | "where" | "pub" | "fn" | "let" | "mut"
            | "ref" | "move" | "if" | "else" | "match" | "return" | "break" | "continue"
            | "type" | "const" | "static" | "trait" | "enum" | "struct" | "mod" | "unsafe"
            | "box" | "async" | "await" | "yield" | "while" | "loop" | "extern"
    )
}

#[cfg(test)]
mod tests {
    /// A `ui!`/`jsx!` invocation in the output is left for that macro's
    /// own `finish()`: its body is not walked (the cost this skips was
    /// ~75% of retargeting `#[component]` output on CrewForge), while
    /// paths around it still are.
    #[test]
    fn a_ui_invocation_body_is_left_for_that_macro() {
        let out = super::retarget(quote::quote! {
            ::runtime_core::component_scope(move || {
                ui! { view() { ::runtime_core::x() } }
            });
            jsx! { <a b={::runtime_core::y()} /> };
            let ne = ui != ::runtime_core::z;
        })
        .to_string();
        assert!(out.starts_with(":: runtime_vocabulary :: glue :: component_scope"), "{out}");
        assert!(out.contains("ui ! { view () { :: runtime_core :: x () } }"), "{out}");
        assert!(out.contains(":: runtime_core :: y ()"), "{out}");
        // `ui != …` is a comparison, not an invocation.
        assert!(out.contains("ui != :: runtime_vocabulary :: glue :: z"), "{out}");
    }

    use super::*;
    use quote::quote;

    fn squash(t: TokenStream2) -> String {
        t.to_string().chars().filter(|c| !c.is_whitespace()).collect()
    }

    /// An app that depends only on `idealyst` has no `runtime_vocabulary`
    /// in its extern prelude: every runtime crate head goes under the
    /// facade's `__private`, `runtime_core` landing on the vocabulary's glue.
    #[test]
    fn a_facade_root_rewrites_every_runtime_head() {
        let root = Root::Facade("idealyst".into());
        let out = retarget_to(
            quote! {
                ::runtime_core::view(::runtime_vocabulary::builders::text());
                let s: ::runtime_world::Signal<u8> = x;
                ::runtime_scene::component_scope(f);
                ::std::vec::Vec::new();
                some::runtime_core::not_a_head();
            },
            &root,
        );
        let s = squash(out);
        assert!(s.contains("::idealyst::__private::runtime_vocabulary::glue::view("), "{s}");
        assert!(s.contains("::idealyst::__private::runtime_vocabulary::builders::text()"), "{s}");
        assert!(s.contains("::idealyst::__private::runtime_world::Signal<u8>"), "{s}");
        assert!(s.contains("::idealyst::__private::runtime_scene::component_scope(f)"), "{s}");
        assert!(s.contains("::std::vec::Vec::new()"), "{s}");
        assert!(s.contains("some::runtime_core::not_a_head()"), "a mid-path segment is left: {s}");
    }

    #[test]
    fn the_root_follows_the_manifest() {
        let facade = root_for_manifest("[package]\nname = \"app\"\n[dependencies]\nidealyst = \"9\"\n");
        assert_eq!(facade, Root::Facade("idealyst".into()));
        let renamed = root_for_manifest("[dependencies]\nfw = { package = \"idealyst\", version = \"9\" }\n");
        assert_eq!(renamed, Root::Facade("fw".into()));
        let target = root_for_manifest("[target.'cfg(target_arch = \"wasm32\")'.dependencies]\nidealyst = { workspace = true }\n");
        assert_eq!(target, Root::Facade("idealyst".into()));
        let both = root_for_manifest("[dependencies]\nidealyst = \"9\"\nruntime-vocabulary = \"9\"\n");
        assert_eq!(both, Root::Vocabulary, "a crate naming the vocabulary keeps today's paths");
        let library = root_for_manifest("[dependencies]\nruntime-core = \"8\"\n");
        assert_eq!(library, Root::Vocabulary);
        assert_eq!(root_for_manifest("not toml ["), Root::Vocabulary);
    }

    #[test]
    fn rewrites_absolute_core_paths() {
        let out = retarget(quote! { ::runtime_core::view(::std::vec::Vec::new()) });
        assert_eq!(
            squash(out),
            "::runtime_vocabulary::glue::view(::std::vec::Vec::new())"
        );
    }

    #[test]
    fn rewrites_inside_nested_groups() {
        let out = retarget(quote! {
            f({ let x: ::runtime_core::Element = y; [::runtime_core::text("a")] })
        });
        let s = squash(out);
        assert!(s.contains("::runtime_vocabulary::glue::Element"), "{s}");
        assert!(s.contains("::runtime_vocabulary::glue::text"), "{s}");
        assert!(!s.contains("runtime_core"), "{s}");
    }

    #[test]
    fn leaves_unqualified_user_paths_alone() {
        let out = retarget(quote! { runtime_core::Element::Item });
        assert_eq!(squash(out), "runtime_core::Element::Item");
    }

    #[test]
    fn leaves_mid_path_segments_alone() {
        let out = retarget(quote! { my_crate::runtime_core::thing });
        assert_eq!(squash(out), "my_crate::runtime_core::thing");
    }

    /// Regression: keywords are
    /// `Ident` tokens, and `as ::runtime_core::X` / `impl
    /// ::runtime_core::T for` / `use ::runtime_core::…` were wrongly
    /// treated as mid-path separators and left untouched, so every
    /// expansion kept unresolvable `runtime_core` imports.
    #[test]
    fn regression_keyword_before_absolute_path_still_rewrites() {
        for (input, needle) in [
            (
                quote! { <Foo as ::runtime_core::BuildElement>::defaults() },
                "as::runtime_vocabulary::glue::BuildElement",
            ),
            (
                quote! { impl ::runtime_core::BuildElement for FooProps {} },
                "impl::runtime_vocabulary::glue::BuildElement",
            ),
            (
                quote! { use ::runtime_core::{StaticCond as _, ReactiveCond as _}; },
                "use::runtime_vocabulary::glue::",
            ),
        ] {
            let s = squash(retarget(input));
            assert!(s.contains(needle), "{s}");
            assert!(!s.contains("runtime_core"), "{s}");
        }
    }

    #[test]
    fn leaves_other_idents_alone() {
        let out = retarget(quote! { ::runtime_world::signal(0) });
        assert_eq!(squash(out), "::runtime_world::signal(0)");
    }
}
