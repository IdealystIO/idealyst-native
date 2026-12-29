//! `reactive-in-effect` — a `Reactive` made in the body of an effect that
//! reads signals.
//!
//! ```ignore
//! effect!({
//!     let n = count.get();                        // re-runs on `count`
//!     show(Reactive::Static(format!("{n}")));     // one more slot per run
//! });
//! ```
//!
//! # What it flags
//!
//! A call to `Reactive::Static`, `Reactive::Dynamic`, `Reactive::derive`,
//! `Reactive::from` or `Reactive::default` (with or without a path or type
//! arguments), or a `let` annotated `Reactive<…>` that converts with
//! `.into()`, made directly in the body of an effect that also reads a
//! signal. Effect bodies and signal reads are those of `load-in-effect`.
//!
//! # Why
//!
//! A `Reactive` is a slot owned by the scope being built. An effect's re-run
//! builds no scope, so the slot belongs to the world: every run adds one and
//! none is freed until the world drops. Debug builds also say so at run time
//! (`idealyst[reactive-in-effect]`), for the spellings this can't see.
//!
//! # The fix
//!
//! Make the `Reactive` once, outside the effect, or keep the plain value.
//! `rx!(…)` works in an effect: it is a `LiveValue`, which takes no slot.
//!
//! # Suppressing
//!
//! `// idealyst-lint-disable-next-line reactive-in-effect -- reason` on the
//! line above, or `// idealyst-lint-disable-file reactive-in-effect`.
//!
//! # Known misses
//!
//! - A bare `.into()` whose target type is written somewhere else (an
//!   argument, a struct field), and `.map(…)` on a `Reactive`.
//! - A `Reactive` made by a function the effect calls.
//! - Anything in a nested closure or `async` block. Those are skipped on
//!   purpose too: `collect_owned(|| …)` and `unscoped(|| …)` give what they
//!   make an owner.
//! - An effect body passed by name, and one inside `ui!` / `jsx!`.

use syn::spanned::Spanned;
use syn::visit::{self, Visit};

use crate::diagnostic::RawDiag;

pub(crate) const RULE: &str = "reactive-in-effect";

/// The functions on `Reactive` that make one.
const MAKERS: &[&str] = &["Static", "Dynamic", "derive", "from", "default"];

/// The [`MAKERS`] fn `path` names, if it names one (`Reactive::derive`).
pub(super) fn makes_reactive(path: &syn::Path) -> Option<&'static str> {
    let mut names = path.segments.iter().rev();
    let maker = names.next()?;
    let maker = MAKERS.iter().copied().find(|m| maker.ident == m)?;
    (names.next()?.ident == "Reactive").then_some(maker)
}

/// Whether `ty` is `Reactive<…>`, however it is qualified.
pub(super) fn is_reactive_type(ty: &syn::Type) -> bool {
    matches!(ty, syn::Type::Path(t) if t.path.segments.last().is_some_and(|s| s.ident == "Reactive"))
}

/// The `….into()` of a `let x: Reactive<…> = ….into()`.
pub(super) fn converts_into_reactive(node: &syn::Local) -> Option<proc_macro2::Span> {
    let (syn::Pat::Type(pat), Some(init)) = (&node.pat, &node.init) else { return None };
    let converts = matches!(&*init.expr, syn::Expr::MethodCall(m) if m.method == "into");
    (converts && is_reactive_type(&pat.ty)).then(|| init.expr.span())
}

/// `effect!({ … })` — its tokens parse as a block.
pub(crate) fn check_macro(node: &syn::Macro, out: &mut Vec<RawDiag>) {
    if let Some(block) = super::signal_across_await::effect_body(node) {
        scan(|s| s.visit_block(&block), out);
    }
}

/// `effect(move || …)` / `Effect::new(move || …)`.
pub(crate) fn check_call(node: &syn::ExprCall, out: &mut Vec<RawDiag>) {
    if !super::load_in_effect::is_effect_call(node) {
        return;
    }
    for arg in &node.args {
        if let syn::Expr::Closure(c) = arg {
            scan(|s| s.visit_expr(&c.body), out);
        }
    }
}

fn scan(walk: impl FnOnce(&mut BodyScan), out: &mut Vec<RawDiag>) {
    let mut s = BodyScan { reads: false, made: Vec::new() };
    walk(&mut s);
    if !s.reads {
        return; // a one-shot effect: nothing re-runs it
    }
    for span in s.made {
        out.push(
            RawDiag::new(
                RULE,
                "a `Reactive` made in the body of an effect that reads signals: every re-run makes \
                 another, and none is freed before the world drops",
                span,
            )
            .with_help(
                "make it once outside the effect and read it inside, or keep the plain value or an \
                 `rx!(…)` (a `LiveValue`, which takes no slot)",
            ),
        );
    }
}

/// One effect body. Nested closures and async blocks are skipped (see the
/// module docs).
struct BodyScan {
    reads: bool,
    made: Vec<proc_macro2::Span>,
}

impl<'ast> Visit<'ast> for BodyScan {
    fn visit_expr_closure(&mut self, _: &'ast syn::ExprClosure) {}
    fn visit_expr_async(&mut self, _: &'ast syn::ExprAsync) {}

    fn visit_expr_call(&mut self, node: &'ast syn::ExprCall) {
        if let syn::Expr::Path(p) = &*node.func {
            if makes_reactive(&p.path).is_some() {
                self.made.push(node.span());
            }
        }
        visit::visit_expr_call(self, node);
    }

    fn visit_local(&mut self, node: &'ast syn::Local) {
        self.made.extend(converts_into_reactive(node));
        visit::visit_local(self, node);
    }

    fn visit_expr_method_call(&mut self, node: &'ast syn::ExprMethodCall) {
        self.reads |= super::load_in_effect::is_signal_read(node);
        visit::visit_expr_method_call(self, node);
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use crate::config::{Config, Level};
    use crate::engine::lint_source;

    fn flagged(body: &str) -> usize {
        let src = format!("fn f() {{ {body} }}");
        lint_source(&src, Path::new("test.rs"), &Config::default())
            .unwrap()
            .iter()
            .filter(|d| d.rule == super::RULE)
            .count()
    }

    #[test]
    fn flags_every_spelling_that_makes_one() {
        for make in [
            "Reactive::Static(n)",
            "Reactive::<u32>::Static(n)",
            "runtime_core::Reactive::Dynamic(Rc::new(move || n))",
            "Reactive::derive(move || n)",
            "Reactive::from(n)",
            "Reactive::<u32>::default()",
        ] {
            assert_eq!(flagged(&format!("effect!({{ let n = count.get(); show({make}); }});")), 1, "{make}");
            assert_eq!(flagged(&format!("effect(move || {{ let n = count.get(); show({make}); }});")), 1, "{make}");
        }
        assert_eq!(flagged("effect!({ let r: Reactive<u32> = count.get().into(); show(r); });"), 1);
    }

    #[test]
    fn one_nested_in_a_struct_or_a_branch_counts() {
        assert_eq!(
            flagged("Effect::new(move || { if on.get() { show(Row { label: Reactive::Static(1), hint: Reactive::Static(2) }); } });"),
            2
        );
    }

    #[test]
    fn what_has_an_owner_or_takes_no_slot_is_not_flagged() {
        for body in [
            // Made once, read inside.
            "let r = Reactive::Static(1); effect!({ show(count.get() + r.get()); });",
            // Nothing re-runs it.
            "effect!({ show(Reactive::Static(1)); });",
            // Owned by the subtree, or the world on purpose.
            "effect!({ let n = count.get(); let (_, o) = collect_owned(|| Reactive::Static(n)); keep(o); });",
            "effect!({ let n = count.get(); unscoped(|| Reactive::Static(n)); });",
            // A LiveValue takes no slot.
            "effect!({ let n = count.get(); show(rx!(n)); show(LiveValue::Static(n)); });",
            "effect!({ let r: LiveValue<u32> = count.get().into(); show(r); });",
        ] {
            assert_eq!(flagged(body), 0, "{body}");
        }
    }

    #[test]
    fn the_disable_directive_suppresses_it() {
        assert_eq!(
            flagged(
                "effect!({ let n = count.get();\n// idealyst-lint-disable-next-line reactive-in-effect -- runs twice at most\nshow(Reactive::Static(n)); });"
            ),
            0
        );
    }

    #[test]
    fn default_level_is_warn() {
        let info = crate::rules::all_rules().iter().find(|r| r.id == super::RULE).unwrap();
        assert_eq!(info.default_level, Level::Warn);
    }
}
