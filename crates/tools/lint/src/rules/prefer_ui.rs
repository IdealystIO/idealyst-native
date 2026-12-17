//! `prefer-ui-macro` — flag elements built by hand instead of through the
//! `ui!` / `jsx!` macro.
//!
//! Four hand-built shapes are caught:
//!
//! - `runtime_core::view(…)`, `glue::text(…)`, `builders::view()`, … — a
//!   call to one of the framework's primitive constructors qualified by a
//!   framework path segment. These are the free functions `ui!` lowers
//!   its tags to; calling them directly is *exactly* the hand-built form
//!   the rule exists for.
//! - `view(…)`, `text(…)`, … written bare, when the file imports that
//!   name from the framework (`use runtime_core::view;` or a glob
//!   `use runtime_core::*;`) and nothing in the file shadows it — a local
//!   `fn text`, a `let text = …`, a closure/fn parameter named `text`.
//!   This is the only place the rule reasons from an unqualified ident,
//!   and it only does so with import evidence in hand.
//! - `BuildElement::build(props)` — the trait call the macro emits for
//!   component dispatch; writing it by hand is the manual form.
//! - `Element::View { … }`, `Element::Text { … }`, … — a struct literal of
//!   a primitive `Element` variant. The current `Element` has no such
//!   variants; this shape only matches sources written against the
//!   pre-v2 element enum, so they still get the pointer.
//!
//! `Element::External { … }` / `Element::Component { … }` literals (same
//! pre-v2 enum) are deliberately **not** flagged: `Component` was the
//! macro's own wrapper and `External` the extension seam (now the scene
//! `Registry`).
//!
//! The reactive control-flow glue (`when`, `switch`) is reported under
//! its own id, [`CONTROL_FLOW_RULE`] (`prefer-ui-control-flow`): those
//! are what `ui!` lowers `if` / `match` to, so a hand call is usually an
//! `if` / `match` written outside the tree. A few shapes the macro cannot
//! express DO need the direct call — a separate id lets those sites opt out
//! one by one, with the reason on the directive
//! (`// idealyst-lint-disable-next-line prefer-ui-control-flow -- <why>`),
//! without silencing the primitive-constructor findings around them.
//! `dynamic` / `each_keyed` stay unflagged: they have no `ui!` spelling
//! (a `dynamic` rebuilt from a `Ref`, a hand-keyed row list).
//!
//! Because `syn` never descends into `ui! { … }` token streams, every node
//! this rule sees is genuinely outside the macro.

use std::collections::{HashMap, HashSet};

use syn::visit::Visit;

use crate::diagnostic::RawDiag;
use crate::rules::{has_module_segment, last_segment, nth_from_end};

pub(crate) const RULE: &str = "prefer-ui-macro";

/// Hand calls to the reactive branch glue `ui!` lowers `if` / `match` to.
pub(crate) const CONTROL_FLOW_RULE: &str = "prefer-ui-control-flow";

/// The glue behind `ui!`'s reactive `if` (`when`) and `match` (`switch`).
/// Tracked through the same import/shadow evidence as the constructors, so
/// a bare `switch(…)` counts only when the file imported the framework's.
const CONTROL_FLOW: &[&str] = &["when", "switch"];

/// Element variants that are legitimate to construct by hand — the
/// extension escape hatches — and so are exempt from this rule.
const EXEMPT_VARIANTS: &[&str] = &["External", "Component"];

/// The free constructor functions `ui!` lowers its primitive tags to —
/// every snake_case tag the macro accepts (`canonical_primitive` in
/// `runtime-macros-parse/src/primitives.rs`) plus the glue siblings the
/// macro emits for a tag's prop variants (`image(asset = …)` →
/// `image_asset`, `image(bytes = …)` → `image_bytes`, `image(src = …)` →
/// `image_from`, `link(external = …)` → `external_link`). All reachable as `runtime_core::<name>` /
/// `runtime_vocabulary::glue::<name>` (or, for `slider` /
/// `activity_indicator` / `graphics`, under
/// `runtime_core::primitives::<name>::<name>`).
///
/// The rule's advice is "write it as a tag inside `ui!`", so a name
/// belongs here ONLY if `ui!` has a tag for it. `pressable` and
/// `text_area` were listed and are deliberately gone: neither has a `ui!`
/// lowering (the macro leaves the `Pressable` tag to idea-ui, and a bare
/// pressable / text area is reachable only through the fn), so the
/// finding could only be suppressed, never fixed.
const PRIMITIVE_CONSTRUCTORS: &[&str] = &[
    "view",
    "keyboard_avoiding_view",
    "text",
    "button",
    "icon",
    "image",
    "image_asset",
    "image_bytes",
    "image_from",
    "link",
    "external_link",
    "overlay",
    "anchored_overlay",
    "presence",
    "scroll_view",
    "text_input",
    "flat_list",
    "toggle",
    "slider",
    "activity_indicator",
    "graphics",
];

/// Path segments that mark a path as pointing INTO the framework. Any
/// one of these anywhere in a constructor call's path (or in a `use`
/// path that brings a constructor into scope) is the evidence the rule
/// needs: `runtime_core::view`, `idealyst::runtime_core::view`,
/// `runtime_vocabulary::glue::view`, `runtime_vocabulary::builders::view`,
/// `runtime_core::prelude::*`, `runtime_core::primitives::slider::slider`.
const FRAMEWORK_ROOTS: &[&str] = &[
    "runtime_core",
    "runtime_vocabulary",
    "idealyst",
    "glue",
    "builders",
    "builder",
    "prelude",
    "primitives",
];

/// Element constructors with NO `ui!` tag — never reported by this rule,
/// but still evidence that a fn builds a tree (`prefer-component`).
const TAGLESS_CONSTRUCTORS: &[&str] = &["pressable", "text_area"];

/// The canonical constructor `name` spells, if it is one.
pub(crate) fn constructor(name: &str) -> Option<&'static str> {
    PRIMITIVE_CONSTRUCTORS.iter().copied().find(|c| *c == name)
}

/// Whether a call to `name` builds an element, `ui!` tag or not.
pub(crate) fn builds_element(name: &str) -> bool {
    constructor(name).is_some() || TAGLESS_CONSTRUCTORS.contains(&name)
}

/// A framework name this module tracks through imports: a constructor or
/// one of the [`CONTROL_FLOW`] glue fns.
fn tracked(name: &str) -> Option<&'static str> {
    constructor(name).or_else(|| CONTROL_FLOW.iter().copied().find(|c| *c == name))
}

/// The framework's own crate names: a path through one of these is the
/// framework's wherever it appears.
const FRAMEWORK_CRATES: &[&str] = &["runtime_core", "runtime_vocabulary", "idealyst"];

/// Whether a path whose module segments are `segs` (the called fn or
/// imported item excluded) points into the framework: through one of
/// [`FRAMEWORK_CRATES`], or STARTING at one of the framework's module
/// names (`glue::text`, `builders::view`, a `use prelude::*` of a module
/// brought in earlier). Not a module name further in: `diesel::prelude::*`
/// is another crate's prelude, and counting it read every bare `text(…)`
/// in a Diesel file as the framework's.
fn framework_path<'a>(mut segs: impl Iterator<Item = &'a str>) -> bool {
    let Some(first) = segs.next() else { return false };
    FRAMEWORK_ROOTS.contains(&first) || FRAMEWORK_CRATES.contains(&first) || segs.any(|s| FRAMEWORK_CRATES.contains(&s))
}

fn has_framework_root(path: &syn::Path) -> bool {
    let idents: Vec<String> = path.segments.iter().map(|s| s.ident.to_string()).collect();
    let modules = &idents[..idents.len().saturating_sub(1)];
    framework_path(modules.iter().map(String::as_str))
}

/// The framework's raw builder layer, called directly: a fn whose OWNING
/// module is `builder` / `builders` — `builders::view()`,
/// `runtime_vocabulary::builders::scroll_view()`, `builder::text(…)`.
///
/// Only a builder that HAS a `ui!` tag is reported (see
/// [`PRIMITIVE_CONSTRUCTORS`]): `builders::swap_navigator(&ROUTE)`,
/// `stack_navigator`, `navigator_outlet`, `portal`, `virtualizer`,
/// `virtual_grid`, `pressable`, `text_area` are the author surface for
/// things the macro cannot spell, and a finding there could only be
/// suppressed.
///
/// Two conditions keep this to the framework's layer (#26 / #105):
///
/// - the `builder(s)` segment must be the one directly before the called
///   fn. A trailing `builder` is the ubiquitous builder-PATTERN
///   constructor — `r2d2::Pool::builder()`, `reqwest::Client::builder()`,
///   `Foo::builder()` — and a type nested under some crate's `builders`
///   module (`aws_sdk_s3::types::builders::ObjectBuilder::default()`)
///   puts it further back;
/// - it is either the path's first segment (the module brought into scope
///   by a `use`, the spelling the framework's docs show) or sits under a
///   framework root (`runtime_vocabulary::`, `runtime_core::`,
///   `idealyst::`). `some_crate::builders::make()` is some other crate's.
fn is_builder_layer_call(path: &syn::Path) -> bool {
    let segs: Vec<String> = path.segments.iter().map(|s| s.ident.to_string()).collect();
    let n = segs.len();
    if n < 2 || !matches!(segs[n - 2].as_str(), "builder" | "builders") {
        return false;
    }
    if constructor(&segs[n - 1]).is_none() {
        return false; // no `ui!` spelling to point at
    }
    let owners = &segs[..n - 2];
    owners.is_empty()
        || owners.iter().any(|s| {
            FRAMEWORK_ROOTS.contains(&s.as_str()) && !matches!(s.as_str(), "builder" | "builders")
        })
}

/// What the file says about bare constructor idents: which of them were
/// imported from the framework, and which idents are shadowed by a local
/// definition. Built once per file by [`FileContext::scan`] and consulted
/// for every bare `view(…)` / `text(…)` call.
#[derive(Default)]
pub(crate) struct FileContext {
    /// Constructors imported by name, keyed by the LOCAL name → the
    /// framework constructor it is (`use runtime_core::view;` records
    /// `view → view`; `use runtime_core::{text as t, …}` records
    /// `t → text`).
    named_imports: HashMap<String, &'static str>,
    /// A glob import from a framework root (`use runtime_core::*;`,
    /// `use runtime_core::prelude::*;`) brings EVERY constructor in.
    framework_glob: bool,
    /// Idents bound locally anywhere in the file — `fn text`, `let view`,
    /// a parameter or closure argument. A bare call to one of these is
    /// the local, not the framework constructor (a local item wins over a
    /// glob import; a `let` shadows a named import), so it's never
    /// flagged. Coarse (file-wide, not scope-aware) on purpose: a false
    /// negative costs one missed warning, a false positive costs trust.
    shadowed: HashSet<String>,
}

impl FileContext {
    pub(crate) fn scan(file: &syn::File) -> Self {
        let mut cx = FileContext::default();
        cx.visit_file(file);
        cx
    }

    /// The framework constructor a bare call `name(…)` resolves to, as
    /// far as this file's imports say — `None` when it's the author's
    /// own `name`.
    fn bare_call_constructor(&self, name: &str) -> Option<&'static str> {
        if self.shadowed.contains(name) {
            return None;
        }
        if let Some(ctor) = self.named_imports.get(name) {
            return Some(ctor);
        }
        if self.framework_glob {
            return tracked(name);
        }
        None
    }

    /// Walk one `use` tree, carrying whether a framework root has been
    /// seen on the path so far. `use runtime_core::{view, text as t}` →
    /// `named_imports = {view, t}`; `use runtime_core::*` → glob.
    fn record_use_tree(&mut self, tree: &syn::UseTree, under_framework: bool) {
        self.record_use_path(tree, &mut Vec::new(), under_framework);
    }

    /// `prefix` is the module path walked so far; whether it points into
    /// the framework is [`framework_path`]'s call.
    fn record_use_path(&mut self, tree: &syn::UseTree, prefix: &mut Vec<String>, under_framework: bool) {
        match tree {
            syn::UseTree::Path(p) => {
                prefix.push(p.ident.to_string());
                let under = under_framework || framework_path(prefix.iter().map(String::as_str));
                self.record_use_path(&p.tree, prefix, under);
                prefix.pop();
            }
            syn::UseTree::Group(g) => {
                for item in &g.items {
                    self.record_use_path(item, prefix, under_framework);
                }
            }
            syn::UseTree::Name(n) if under_framework => {
                if let Some(ctor) = tracked(&n.ident.to_string()) {
                    self.named_imports.insert(ctor.to_string(), ctor);
                }
            }
            syn::UseTree::Rename(r) if under_framework => {
                if let Some(ctor) = tracked(&r.ident.to_string()) {
                    self.named_imports.insert(r.rename.to_string(), ctor);
                }
            }
            syn::UseTree::Glob(_) if under_framework => {
                self.framework_glob = true;
            }
            syn::UseTree::Name(_) | syn::UseTree::Rename(_) | syn::UseTree::Glob(_) => {}
        }
    }
}

impl<'ast> Visit<'ast> for FileContext {
    fn visit_item_use(&mut self, node: &'ast syn::ItemUse) {
        self.record_use_tree(&node.tree, false);
        syn::visit::visit_item_use(self, node);
    }

    fn visit_item_fn(&mut self, node: &'ast syn::ItemFn) {
        self.shadowed.insert(node.sig.ident.to_string());
        syn::visit::visit_item_fn(self, node);
    }

    // `PatIdent` is every binding site at once: `let view = …`, a fn
    // parameter, a closure argument, a `match` arm binding.
    fn visit_pat_ident(&mut self, node: &'ast syn::PatIdent) {
        self.shadowed.insert(node.ident.to_string());
        syn::visit::visit_pat_ident(self, node);
    }
}

pub(crate) fn check_call(call: &syn::ExprCall, cx: &FileContext, out: &mut Vec<RawDiag>) {
    let syn::Expr::Path(path_expr) = &*call.func else {
        return;
    };
    let path = &path_expr.path;
    let Some(name) = last_segment(path) else {
        return;
    };

    // `builder::…` / `builders::…` — the raw builder layer, qualified (see
    // `is_builder_layer_call` for what does NOT count).
    // Kept as its own arm (ahead of the constructor-name check) so the
    // message names the builder layer rather than the glue constructor.
    if is_builder_layer_call(path) {
        out.push(
            RawDiag::new(
                RULE,
                format!("building an element through `{}` bypasses the `ui!` macro", render(path)),
                span_of(path_expr),
            )
            .with_help("compose the tree inside `ui! { … }` (or `jsx! { … }`) instead"),
        );
        return;
    }

    // A primitive constructor: qualified into the framework, or bare with
    // import evidence (possibly under a renamed local name).
    let ctor = if path.segments.len() > 1 {
        tracked(&name).filter(|_| has_framework_root(path))
    } else {
        cx.bare_call_constructor(&name)
    };
    if let Some(glue) = ctor.filter(|c| CONTROL_FLOW.contains(c)) {
        let (spelling, form) = if glue == "when" {
            ("if", "`if cond.get() { … } else { … }`")
        } else {
            ("match", "`match key.get() { A => …, B => … }`")
        };
        out.push(
            RawDiag::new(
                CONTROL_FLOW_RULE,
                format!(
                    "calling `{}(…)` by hand — this is the reactive `{spelling}` that `ui!` \
                     generates",
                    render(path)
                ),
                span_of(path_expr),
            )
            .with_help(format!(
                "write {form} inside `ui! {{ … }}`; the macro supplies an out-of-flow \
                 placeholder for a missing branch and picks static vs reactive from the \
                 condition: any call or method call in it (`.get()`, `f(sig)`, `x.len()`) \
                 lowers reactively, and in an `if` a bare `Signal` / `Memo` is reactive by \
                 type — but a bare plain-value binding (a hoisted `let x = sig.get();`) is \
                 static and never updates, so keep the read inline or bind a \
                 `memo(move || …)`. If this shape genuinely needs the direct call, suppress \
                 it with the reason: `// idealyst-lint-disable-next-line {CONTROL_FLOW_RULE} \
                 -- <why>`"
            )),
        );
        return;
    }
    if let Some(ctor) = ctor {
        out.push(
            RawDiag::new(
                RULE,
                format!(
                    "calling the `{ctor}` constructor by hand (`{}(…)`) bypasses the `ui!` macro",
                    render(path)
                ),
                span_of(path_expr),
            )
            .with_help(format!(
                "write it as a tag inside `ui! {{ … }}` — `{ctor}(…) {{ … }}` — so the \
                 macro owns reconciliation and reactive-scope inference"
            )),
        );
        return;
    }

    if name == "build" && nth_from_end(path, 1).as_deref() == Some("BuildElement") {
        out.push(
            RawDiag::new(
                RULE,
                "calling `BuildElement::build` by hand bypasses the `ui!` macro",
                span_of(path_expr),
            )
            .with_help("render the component inside `ui! { … }` so reconciliation tracks it"),
        );
    }
}

pub(crate) fn check_struct(node: &syn::ExprStruct, out: &mut Vec<RawDiag>) {
    // Looking for `Element::Variant { … }`: the owner segment is `Element`
    // and the last segment is the variant name.
    if nth_from_end(&node.path, 1).as_deref() != Some("Element") {
        return;
    }
    let Some(variant) = last_segment(&node.path) else {
        return;
    };
    if EXEMPT_VARIANTS.contains(&variant.as_str()) {
        return;
    }
    out.push(
        RawDiag::new(
            RULE,
            format!("constructing `Element::{variant}` by hand bypasses the `ui!` macro"),
            span_of_struct(node),
        )
        .with_help("write this element inside `ui! { … }` (or `jsx! { … }`) instead"),
    );
}

/// `a::b::c` as the author wrote it, for the message.
fn render(path: &syn::Path) -> String {
    path.segments.iter().map(|s| s.ident.to_string()).collect::<Vec<_>>().join("::")
}

fn span_of(path_expr: &syn::ExprPath) -> proc_macro2::Span {
    use syn::spanned::Spanned;
    path_expr.path.span()
}

fn span_of_struct(node: &syn::ExprStruct) -> proc_macro2::Span {
    use syn::spanned::Spanned;
    node.path.span()
}

#[cfg(test)]
mod tests {
    use super::*;
    use quote::quote;

    /// Route through the shared visitor so the `FileContext` pre-scan in
    /// `mod.rs` is exercised — the bare-ident arm depends on it.
    fn diags(file_tokens: proc_macro2::TokenStream) -> Vec<RawDiag> {
        let file: syn::File = syn::parse2(file_tokens).unwrap();
        crate::rules::collect(&file).into_iter().filter(|d| d.rule == RULE).collect()
    }

    /// The reported bug: `runtime_core::view(vec![…])` — the positional
    /// constructor spelled the way the framework's own docs spell it —
    /// went unflagged, and a consumer project hand-built its whole tree
    /// on the strength of the linter's silence.
    #[test]
    fn regression_qualified_runtime_core_constructor_is_flagged() {
        let out = diags(quote! {
            fn card() -> Element {
                let label = runtime_core::text("hi").into_element();
                runtime_core::view(vec![label]).into_element()
            }
        });
        assert_eq!(out.len(), 2, "{out:?}");
        assert!(out[0].message.contains("runtime_core::text"), "{out:?}");
        assert!(out[1].message.contains("runtime_core::view"), "{out:?}");
        assert!(out[1].help.as_deref().unwrap_or("").contains("view(…) { … }"), "{out:?}");
    }

    #[test]
    fn every_framework_root_spelling_is_flagged() {
        for src in [
            quote! { fn f() { idealyst::runtime_core::view(vec![]); } },
            quote! { fn f() { runtime_vocabulary::glue::text("x"); } },
            quote! { fn f() { glue::scroll_view(vec![]); } },
            quote! { fn f() { runtime_core::primitives::slider::slider(v, |_| {}); } },
            quote! { fn f() { runtime_core::image_from("a.png"); } },
        ] {
            let out = diags(src.clone());
            assert_eq!(out.len(), 1, "{src} → {out:?}");
        }
    }

    /// The raw builder layer, singular or plural module name.
    #[test]
    fn builder_and_builders_segments_are_flagged() {
        let out = diags(quote! {
            fn f() {
                builder::view(vec![]);
                runtime_vocabulary::builders::view().child(x).build();
                builders::scroll_view();
            }
        });
        assert_eq!(out.len(), 3, "{out:?}");
    }

    /// The reported bug: `pressable(…)` and `builders::swap_navigator(…)`
    /// were told to "compose inside `ui!`", but `ui!` has no tag for
    /// either (and idea-ui ships no `Pressable`), so the finding could
    /// only be suppressed. Constructors and builders with no `ui!`
    /// spelling are not this rule's business.
    #[test]
    fn regression_constructors_without_a_ui_tag_are_clean() {
        let out = diags(quote! {
            use runtime_core::*;
            fn f() {
                runtime_core::pressable(vec![], || {});
                pressable(vec![], || {});
                runtime_core::text_area(value, |_| {});
                runtime_vocabulary::builders::swap_navigator(&HOME).screen(&A, a);
                runtime_vocabulary::builders::stack_navigator(&HOME);
                builders::navigator_outlet();
                builders::virtual_grid();
                builders::virtualizer();
                builders::portal();
                builders::pressable(|| {});
            }
        });
        assert!(out.is_empty(), "{out:?}");
    }

    /// The reported bug (#26 / #105): the builder arm matched a `builder`
    /// segment ANYWHERE in the path — including the last one — so every
    /// third-party builder-pattern constructor (`r2d2::Pool::builder()`,
    /// `reqwest::Client::builder()`) was reported as a hand-built element.
    /// Only a `builder` / `builders` MODULE directly owning the called fn
    /// is the framework's builder layer.
    #[test]
    fn regression_third_party_builder_pattern_is_not_flagged() {
        let out = diags(quote! {
            fn f() {
                let pool = Pool::builder().max_size(4).build(manager);
                let pool = r2d2::Pool::builder().build(manager);
                let client = reqwest::Client::builder().build();
                let client = reqwest::blocking::Client::builder().build();
                let foo = Foo::builder().build();
                let b = builder();
                // A third-party crate's own `builders` module, and a type
                // UNDER such a module (the aws-sdk shape) — not ours.
                let o = aws_sdk_s3::types::builders::ObjectBuilder::default();
                let x = some_crate::builders::make_thing();
            }
        });
        assert!(out.is_empty(), "{out:?}");
    }

    /// The framework's builder layer keeps being caught under every
    /// spelling the rule exists for, including through `idealyst::`.
    #[test]
    fn framework_builder_layer_spellings_are_still_flagged() {
        for src in [
            quote! { fn f() { builders::view(); } },
            quote! { fn f() { builder::text("x"); } },
            quote! { fn f() { runtime_vocabulary::builders::scroll_view(); } },
            quote! { fn f() { idealyst::runtime_vocabulary::builders::text_input(); } },
            quote! { fn f() { runtime_core::builders::view().child(x).build(); } },
        ] {
            let out = diags(src.clone());
            assert_eq!(out.len(), 1, "{src} → {out:?}");
            assert!(out[0].message.contains("bypasses the `ui!` macro"), "{out:?}");
        }
    }

    /// Bare `view(…)` with an explicit framework import is the same call
    /// as the qualified form — flag it.
    #[test]
    fn bare_call_with_named_import_is_flagged() {
        let out = diags(quote! {
            use runtime_core::{text, view};
            fn f() -> Element {
                let label = text("hi").into_element();
                view(vec![label]).into_element()
            }
        });
        assert_eq!(out.len(), 2, "{out:?}");
        assert!(out[1].message.contains("`view(…)`"), "{out:?}");
    }

    #[test]
    fn bare_call_with_framework_glob_import_is_flagged() {
        for glob in [
            quote! { use runtime_core::*; },
            quote! { use runtime_core::prelude::*; },
            quote! { use runtime_vocabulary::glue::*; },
        ] {
            let out = diags(quote! {
                #glob
                fn f() -> Element { view(vec![]).into_element() }
            });
            assert_eq!(out.len(), 1, "{glob} → {out:?}");
        }
    }

    /// Another crate's `prelude` is not the framework's. CrewForge's Diesel
    /// files (`use diesel::prelude::*;` plus a local `text(…) -> Value`
    /// reached through `use super::*;`) drew 30 findings.
    #[test]
    fn regression_another_crates_prelude_glob_is_not_framework_evidence() {
        for src in [
            quote! {
                use diesel::prelude::*;
                use super::*;
                fn f(name: String) { let _ = ("name", text(Some(name))); }
            },
            quote! { use sea_orm::prelude::text; fn f() { text(1); } },
            quote! { fn f() { diesel::prelude::text(1); } },
            quote! { fn f() { some_crate::glue::view(); } },
        ] {
            let out = diags(src.clone());
            assert!(out.is_empty(), "{src} → {out:?}");
        }
        // The framework's own modules still count, at the start of a path
        // or under a framework crate.
        for src in [
            quote! { use glue::*; fn f() { text("x"); } },
            quote! { use idealyst::runtime_core::prelude::*; fn f() { text("x"); } },
            quote! { fn f() { glue::text("x"); } },
        ] {
            assert_eq!(diags(src.clone()).len(), 1, "{src}");
        }
    }

    /// A `use` inside a fn body counts too — that's where a quick
    /// hand-built helper tends to import from.
    #[test]
    fn fn_local_import_is_seen() {
        let out = diags(quote! {
            fn f() -> Element {
                use runtime_core::view;
                view(vec![]).into_element()
            }
        });
        assert_eq!(out.len(), 1, "{out:?}");
    }

    /// `use runtime_core::text as t;` — the call is spelled `t(…)`.
    #[test]
    fn renamed_import_is_tracked_under_its_local_name() {
        let out = diags(quote! {
            use runtime_core::text as t;
            fn f() -> Element { t("hi").into_element() }
        });
        assert_eq!(out.len(), 1, "{out:?}");
        assert!(out[0].message.contains("`text` constructor"), "{out:?}");
    }

    /// No import evidence → a bare `text(…)` is whatever the author's
    /// own `text` is. Never guess from the ident alone.
    #[test]
    fn bare_call_without_import_is_clean() {
        let out = diags(quote! {
            fn f() { let s = text("hello"); let v = view(3); }
        });
        assert!(out.is_empty(), "{out:?}");
    }

    /// A glob import from somewhere else is not framework evidence.
    #[test]
    fn non_framework_glob_is_clean() {
        let out = diags(quote! {
            use my_helpers::*;
            fn f() { text("hello"); }
        });
        assert!(out.is_empty(), "{out:?}");
    }

    /// A local definition wins over a glob import (Rust's own rule) and a
    /// `let` / parameter shadows a named import — none of those calls
    /// reach the framework constructor.
    #[test]
    fn locally_shadowed_names_are_clean() {
        let out = diags(quote! {
            use runtime_core::*;
            fn text(s: &str) -> String { s.to_string() }
            fn f(view: impl Fn(u32) -> u32) {
                text("local fn");
                view(1);
                let icon = |d| d;
                icon(2);
                let button = make();
                button(3);
            }
        });
        assert!(out.is_empty(), "{out:?}");
    }

    /// The control-flow glue is the sanctioned library-level escape and
    /// is NOT a hand-built element — see the module docs.
    #[test]
    fn control_flow_glue_is_clean() {
        let out = diags(quote! {
            use runtime_core::*;
            fn f() {
                runtime_core::when(move || c.get(), move || a(), move || b());
                runtime_core::switch(move || k.get(), vec![]);
                dynamic(move || build());
            }
        });
        assert!(out.is_empty(), "{out:?}");
    }

    /// Method calls are never constructor calls — `.text(…)` on a
    /// builder, `.view()` on a buffer — and a qualified path whose LAST
    /// segment isn't a constructor is not one either.
    #[test]
    fn method_calls_and_non_constructor_paths_are_clean() {
        let out = diags(quote! {
            use runtime_core::*;
            fn f() {
                b.text("x").view();
                runtime_core::signal(0);
                runtime_core::memo(move || 1);
                runtime_core::fixed_size(20.0);
            }
        });
        assert!(out.is_empty(), "{out:?}");
    }

    /// Inside `ui! { … }` the tags ARE the constructors — invisible to
    /// syn, never flagged, whatever the file imports.
    #[test]
    fn tags_inside_ui_macro_are_clean() {
        let out = diags(quote! {
            use runtime_core::*;
            fn f() -> Element {
                ui! { view() { text { "hi" } scroll_view() { icon(data = D) } } }
            }
        });
        assert!(out.is_empty(), "{out:?}");
    }

    #[test]
    fn build_element_build_and_element_literals_still_flagged() {
        let out = diags(quote! {
            fn f() {
                BuildElement::build(props);
                let e = Element::View { children: vec![] };
                let x = Element::External { name: "x" };
            }
        });
        assert_eq!(out.len(), 2, "{out:?}");
    }

    fn control_flow_diags(file_tokens: proc_macro2::TokenStream) -> Vec<RawDiag> {
        let file: syn::File = syn::parse2(file_tokens).unwrap();
        crate::rules::collect(&file)
            .into_iter()
            .filter(|d| d.rule == CONTROL_FLOW_RULE)
            .collect()
    }

    /// The reported bug: an agent reached for `runtime_core::switch` all over
    /// a component library because nothing said otherwise — the rule
    /// exempted the control-flow glue outright, so hand-written `if` /
    /// `match` outside the tree linted clean.
    #[test]
    fn regression_hand_called_switch_and_when_are_flagged() {
        let out = control_flow_diags(quote! {
            fn f() -> Element {
                let a = runtime_core::switch(move || on.get(), |on| mark(*on));
                let b = runtime_core::when(move || open.get(), panel, placeholder);
                glue::switch(move || k.get(), render)
            }
        });
        assert_eq!(out.len(), 3, "{out:?}");
        assert!(out[0].message.contains("reactive `match`"), "{out:?}");
        assert!(out[1].message.contains("reactive `if`"), "{out:?}");
        let help = out[0].help.as_deref().unwrap_or("");
        assert!(help.contains("-- <why>"), "the help names the reasoned opt-out: {help}");
        // The reported trap: the advice must say when the `ui!` form is
        // reactive, or a hoisted snapshot silently becomes a static match.
        assert!(help.contains("bare plain-value binding"), "{help}");
    }

    /// Its own id, so a site that legitimately needs the call can opt out
    /// without also silencing the constructor findings — and vice versa.
    #[test]
    fn control_flow_is_reported_under_its_own_id() {
        let out = diags(quote! {
            fn f() { runtime_core::switch(move || k.get(), render); }
        });
        assert!(out.is_empty(), "not a prefer-ui-macro finding: {out:?}");
    }

    #[test]
    fn bare_control_flow_needs_import_evidence() {
        let imported = control_flow_diags(quote! {
            use runtime_core::{switch, when};
            fn f() { switch(move || k.get(), render); when(c, t, e); }
        });
        assert_eq!(imported.len(), 2, "{imported:?}");

        let glob = control_flow_diags(quote! {
            use runtime_core::*;
            fn f() { when(c, t, e); }
        });
        assert_eq!(glob.len(), 1, "{glob:?}");

        // The author's own `switch` (a docs page named after the Switch
        // component, say) is not the framework's.
        let own = control_flow_diags(quote! {
            use runtime_core::*;
            pub fn switch() -> Element { page() }
            fn nav() { switch(); }
        });
        assert!(own.is_empty(), "{own:?}");

        let unimported = control_flow_diags(quote! {
            fn f() { when(c, t, e); }
        });
        assert!(unimported.is_empty(), "{unimported:?}");
    }

    /// `if` / `match` inside `ui!` are the sanctioned spelling — invisible.
    #[test]
    fn ui_if_and_match_are_clean() {
        let out = control_flow_diags(quote! {
            use runtime_core::*;
            fn f() -> Element {
                ui! { view { if open.get() { text { "x" } } match k.get() { A => text { "a" }, _ => view {} } } }
            }
        });
        assert!(out.is_empty(), "{out:?}");
    }

    /// `syn` doesn't descend into macro bodies, so a switch built straight
    /// into a child list — `vec![runtime_core::switch(…)]`, the SubMenu
    /// rows' shape — linted clean.
    #[test]
    fn regression_calls_inside_vec_macro_are_seen() {
        let out = control_flow_diags(quote! {
            fn f() -> Vec<Element> { vec![runtime_core::switch(move || k.get(), render)] }
        });
        assert_eq!(out.len(), 1, "{out:?}");
        let ctor = diags(quote! {
            fn f() -> Element { runtime_core::view(vec![runtime_core::text("a"), x]) }
        });
        assert_eq!(ctor.len(), 2, "{ctor:?}");
        // The repeat form isn't a list of exprs; it's skipped, not an error.
        let repeat = diags(quote! { fn f() { let v = vec![0u8; 4]; } });
        assert!(repeat.is_empty(), "{repeat:?}");
    }
}
