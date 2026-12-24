//! `load-in-effect` — a request started from an effect that reads signals.
//!
//! ```ignore
//! effect!({
//!     let q = query.get();                       // the effect re-runs on `query`
//!     spawn_then(search(q), move |r| results.set(r));
//! });
//! ```
//!
//! # What it flags
//!
//! A call to `spawn_then`, `spawn_then_in`, `spawn_detached` or
//! `spawn_async` (matched on the last path segment, so
//! `runtime_core::spawn_then(…)` counts) made directly in the body of an
//! effect that also reads a signal. Effect bodies are the `effect!` macro
//! and the closure argument of `effect(…)` / `Effect::new(…)`. "Reads a
//! signal" means a `.get()` (no arguments), `.with(…)` or `.track()` method
//! call in the body, outside the arguments of the spawn call itself: a read
//! inside the spawned future or the then-callback does not subscribe the
//! effect, so it does not count.
//!
//! # Why
//!
//! Every re-run starts another request and nothing cancels the one already
//! in flight. There is no "latest wins": a slow older answer can land after
//! a newer one and overwrite it. The superseded requests also stay on the
//! network, and the robot's wait-for-idle waits on them.
//!
//! # The fix
//!
//! `resource(deps, |value, _| load(value))`, with `.refetch()` behind a
//! reload button. It drops the superseded fetch (which aborts the request)
//! on a dep change, on `refetch()` and on unmount, and writes only the
//! latest answer.
//!
//! `spawn_scoped(…)` is not flagged: it is the primitive for streams and
//! loops, and it is dropped when its scope tears down. An effect that reads
//! no signal runs once, so a spawn in it is not flagged either.
//!
//! # Suppressing
//!
//! `// idealyst-lint-disable-next-line load-in-effect -- reason` on the line
//! above the spawn (the report is at the spawn call), or
//! `// idealyst-lint-disable-file load-in-effect` for a file.
//!
//! # Known misses
//!
//! - An effect body built elsewhere and passed by name
//!   (`effect(body)`, where `body` is a closure bound earlier).
//! - A load inside a helper fn that the effect calls.
//! - A spawn inside a nested closure or async block in the effect body; only
//!   plain block / `if` / `match` / `let` structure is walked.
//! - A `.get()` on something that is not a signal (a `Cell`) still counts as
//!   a read.
//! - An `effect!` written inside a `ui!` / `jsx!` body (those are a DSL and
//!   are never re-parsed as Rust).

use syn::spanned::Spanned;
use syn::visit::{self, Visit};

use crate::diagnostic::RawDiag;

pub(crate) const RULE: &str = "load-in-effect";

/// Spawners that start a load nothing cancels on a re-run. `spawn_scoped`
/// is deliberately absent: it is dropped on scope teardown.
const LOAD_SPAWNERS: &[&str] = &["spawn_then", "spawn_then_in", "spawn_detached", "spawn_async"];

/// Methods that subscribe the running effect to a signal. `get` only counts
/// with no arguments (`map.get(key)` is not a signal read).
const READ_METHODS: &[&str] = &["get", "with", "track"];

/// `effect!({ … })` — its tokens parse as a block.
pub(crate) fn check_macro(node: &syn::Macro, out: &mut Vec<RawDiag>) {
    if let Some(block) = super::signal_across_await::effect_body(node) {
        scan(|s| s.visit_block(&block), out);
    }
}

/// Is `node` a call of `effect(…)` / `Effect::new(…)`?
pub(super) fn is_effect_call(node: &syn::ExprCall) -> bool {
    let syn::Expr::Path(p) = &*node.func else { return false };
    match p.path.segments.len() {
        0 => false,
        1 => p.path.segments[0].ident == "effect",
        n => {
            let last = &p.path.segments[n - 1].ident;
            let prev = &p.path.segments[n - 2].ident;
            (last == "effect") || (prev == "Effect" && last == "new")
        }
    }
}

/// Is `node` a method call that subscribes the running effect to a signal?
pub(super) fn is_signal_read(node: &syn::ExprMethodCall) -> bool {
    let m = node.method.to_string();
    READ_METHODS.contains(&m.as_str()) && (m != "get" || node.args.is_empty())
}

/// `effect(move || …)` / `Effect::new(move || …)`.
pub(crate) fn check_call(node: &syn::ExprCall, out: &mut Vec<RawDiag>) {
    if !is_effect_call(node) {
        return;
    }
    for arg in &node.args {
        if let syn::Expr::Closure(c) = arg {
            scan(|s| s.visit_expr(&c.body), out);
        }
    }
}

fn scan(walk: impl FnOnce(&mut BodyScan), out: &mut Vec<RawDiag>) {
    let mut s = BodyScan { reads: false, spawns: Vec::new() };
    walk(&mut s);
    if !s.reads {
        return; // a one-shot effect: nothing re-runs it
    }
    for span in s.spawns {
        out.push(
            RawDiag::new(
                RULE,
                "a load started from an effect that reads signals: a re-run starts another \
                 request without cancelling the one in flight, and an older answer can land last",
                span,
            )
            .with_help(
                "use `resource(deps, |value, _| load(value))` (and `.refetch()` for a reload \
                 button): it drops the superseded fetch and keeps only the latest answer",
            ),
        );
    }
}

/// One effect body. Spawn calls are recorded without descending into their
/// arguments (reads there do not subscribe the effect), and nested closures
/// and async blocks are skipped (see the module docs).
struct BodyScan {
    reads: bool,
    spawns: Vec<proc_macro2::Span>,
}

impl<'ast> Visit<'ast> for BodyScan {
    fn visit_expr_closure(&mut self, _: &'ast syn::ExprClosure) {}
    fn visit_expr_async(&mut self, _: &'ast syn::ExprAsync) {}

    fn visit_expr_call(&mut self, node: &'ast syn::ExprCall) {
        if let syn::Expr::Path(p) = &*node.func {
            if p.path.segments.last().is_some_and(|s| LOAD_SPAWNERS.iter().any(|n| s.ident == n)) {
                self.spawns.push(node.span());
                return;
            }
        }
        visit::visit_expr_call(self, node);
    }

    fn visit_expr_method_call(&mut self, node: &'ast syn::ExprMethodCall) {
        self.reads |= is_signal_read(node);
        visit::visit_expr_method_call(self, node);
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use crate::config::{Config, Level};
    use crate::diagnostic::Severity;
    use crate::engine::lint_source;

    fn flagged(src: &str) -> usize {
        lint_source(src, Path::new("test.rs"), &Config::default())
            .unwrap()
            .iter()
            .filter(|d| d.rule == super::RULE)
            .count()
    }

    #[test]
    fn flags_effect_macro_get_then_spawn_then() {
        let src = r#"
fn f() {
    effect!({
        let q = query.get();
        spawn_then(search(q), move |r| results.set(r));
    });
}
"#;
        assert_eq!(flagged(src), 1);
    }

    #[test]
    fn flags_effect_fn_with_spawn_detached() {
        let src = r#"
fn f() {
    effect(move || {
        let id = id.get();
        driver::spawn_detached(async move { load(id).await; });
    });
}
"#;
        assert_eq!(flagged(src), 1);
    }

    #[test]
    fn flags_effect_new_with_spawn_then_in() {
        let src = r#"
fn f() {
    Effect::new(move || {
        let _ = reload.get();
        spawn_then_in(&alive, fetch(), move |r| out.set(r));
    });
}
"#;
        assert_eq!(flagged(src), 1);
    }

    #[test]
    fn effect_reading_no_signal_is_not_flagged() {
        let src = r#"
fn f() {
    effect!({
        spawn_then(load_once(), move |r| out.set(r));
    });
}
"#;
        assert_eq!(flagged(src), 0);
    }

    #[test]
    fn a_get_only_inside_the_spawned_future_is_not_flagged() {
        let src = r#"
fn f() {
    effect!({
        spawn_then(async move { load(id.get()).await }, move |r| out.set(r.len() + n.get()));
    });
}
"#;
        assert_eq!(flagged(src), 0);
    }

    #[test]
    fn spawn_scoped_in_an_effect_is_not_flagged() {
        let src = r#"
fn f() {
    effect!({
        let id = id.get();
        spawn_scoped(async move { stream(id).await; });
    });
}
"#;
        assert_eq!(flagged(src), 0);
    }

    #[test]
    fn spawn_then_in_an_event_handler_outside_any_effect_is_not_flagged() {
        let src = r#"
fn f() {
    let on_click = move || {
        let q = query.get();
        spawn_then(search(q), move |r| results.set(r));
    };
}
"#;
        assert_eq!(flagged(src), 0);
    }

    #[test]
    fn the_disable_directive_suppresses_it() {
        let src = r#"
fn f() {
    effect!({
        let q = query.get();
        // idealyst-lint-disable-next-line load-in-effect -- fire and forget analytics ping
        spawn_then(ping(q), move |_| {});
    });
}
"#;
        assert_eq!(flagged(src), 0);
    }

    #[test]
    fn default_level_is_warn() {
        let info = crate::rules::all_rules().iter().find(|r| r.id == super::RULE).unwrap();
        assert_eq!(info.default_level, Level::Warn);
        let src = "fn f() { effect!({ let q = a.get(); spawn_detached(go(q)); }); }";
        let d = lint_source(src, Path::new("t.rs"), &Config::default()).unwrap();
        let d: Vec<_> = d.iter().filter(|d| d.rule == super::RULE).collect();
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].severity, Severity::Warn);
    }
}
