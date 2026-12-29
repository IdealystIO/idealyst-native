//! `create-in-handler` — reactive state created, or context injected, inside
//! an event handler. It panics at runtime with
//! `idealyst[created-outside-build]`.
//!
//! ```ignore
//! #[component]
//! fn NewColumn() -> Element {
//!     let options = signal(Vec::<Signal<String>>::new());
//!     ui! {
//!         MenuItem(label = "Choice", on_select = move || {
//!             // WRONG: the handler runs after the build; nothing owns
//!             // these signals, so `signal()` panics.
//!             options.set(vec![signal("A".into()), signal("B".into())]);
//!         })
//!     }
//! }
//!
//! // RIGHT: the signal holds plain data and the handler sets it. Per-item
//! // state belongs to the component that renders the item (a keyed `for`
//! // row creates its own `signal()` in its build).
//! let options = signal(Vec::<String>::new());
//! MenuItem(label = "Choice", on_select = move || options.set(vec!["A".into(), "B".into()]))
//! ```
//!
//! The fix this rule points to is [`handle`]: a handler made with
//! `handle(move || …)` may create signals and memos, which its component
//! then owns. Inside `handle` the rule still flags effects and `watch`
//! (each event would start another reaction, running until the component
//! unmounts) and `provide` / `inject` (a handler has no context).
//!
//! [`handle`]: https://docs.rs/runtime-vocabulary/latest/runtime_vocabulary/handle/
//!
//! # A `Reactive` counts too
//!
//! `Reactive::Static(…)` / `Dynamic` / `derive` / `from` / `default` and
//! `let x: Reactive<…> = ….into()` take a slot the world holds, as
//! `signal()` does, so making one in a handler panics the same way. The fix
//! is owned data: `rx!(…)` or `LiveValue`, which take no slot, `prop.live()`
//! for a prop's contents, or the plain value. `handle` may make them. So may
//! a closure written inline for a component's handler prop in `ui!`
//! (`Field(on_change = move |v| …)`), which the macro makes with `handle`.
//!
//! # Timers and tasks
//!
//! What a timer or a task runs has no build around it either, wherever it
//! was started: the closure or async block given to `after_ms` (and its
//! `_scoped` / `_detached` forms), `after_animation_frame`, `raf_loop`,
//! `schedule_microtask`, `spawn_then`, `spawn_detached` and the like
//! (`DEFERRED_FNS`) is checked as a handler is. A `handle(…)` around the
//! call does not help: it owns what the handler creates while it runs, and
//! the callback runs later.
//!
//! Code that brings its own world passes: what `world.enter(…)` or
//! `enter_mounted_world(…)` runs, and a same-file fn that asks
//! `world_is_entered()` before it creates.
//!
//! This is the idealyst form of React's rules of hooks. `signal()`,
//! `memo()`, `effect()`, `watch()`, `provide()` and `inject()` only work while
//! a component builds: the build is what owns the state it creates (and
//! frees it when the component goes), and what holds the context `inject`
//! reads. A handler runs later, from the platform's event loop, with no
//! build and no owner. Entering a world for it would not help: what it
//! created would belong to the whole app and outlive the component.
//!
//! # What counts as a handler
//!
//! A closure that is the value of an event-handler prop or registration:
//!
//! - a `ui!` / `jsx!` prop named `on_*` (`MenuItem(on_select = move || …)`);
//! - a builder method named `on_*` (`button().on_click(move || …)`);
//! - a struct-literal field named `on_*` (`Props { on_change: Rc::new(…) }`);
//! - a `let` named `on_*` (`let on_save = move || …`), or any local handed
//!   to one of the handler positions here by name (`let pick = Rc::new(move
//!   || …)` … `on_select = pick`), the usual way a handler is written;
//! - the closure given to `on_key`, `on_pointer`, `add_key_listener` or
//!   `add_pointer_listener`.
//!
//! Only calls inside a closure count: `on_select = make_handler(signal(0))`
//! calls `signal()` during the build, which is fine. A closure nested in
//! the handler whose body contains `ui!` / `jsx!` is a deferred builder
//! (the element is realized later, in a build), so it is not searched.
//!
//! # One call away
//!
//! A handler that reaches a creator through fns of the same file is
//! flagged at the call, with the chain: free fns, methods (`draft.pick()`),
//! associated fns (`OptionDraft::new`), and fns passed by name
//! (`.map(OptionDraft::new)`), through any number of calls. State created
//! inside `unscope(…)` or `world_local(…)` is app-lifetime on purpose (a
//! lazily made global) and is not counted. Creation behind another
//! module's or crate's API (`Store::get()` injecting) is out of reach of a
//! one-file lint; the runtime panic names that case.

use std::collections::HashMap;

use proc_macro2::{Delimiter, TokenStream, TokenTree};
use syn::spanned::Spanned;
use syn::visit::{self, Visit};

use crate::diagnostic::RawDiag;

pub(crate) const RULE: &str = "create-in-handler";

/// Functions that create reactive state, or read build-time context. Each
/// needs a component building.
const CREATORS: &[&str] = &[
    "signal",
    "memo",
    "effect",
    "watch",
    "provide",
    "inject",
    "resource",
    "reducer",
    "persisted_signal",
];

/// `Type::new(…)` constructors that create the same slots as the free fns.
const CREATOR_TYPES: &[&str] = &["Signal", "Memo", "Effect"];

/// Fns that create what their closure creates for the app's lifetime, an
/// owner chosen on purpose.
const OWNER_FNS: &[&str] = &["unscope", "world_local"];

/// Free fns that register an app-level listener; the closure they take is
/// a handler.
const LISTENER_FNS: &[&str] = &["on_key", "on_pointer", "add_key_listener", "add_pointer_listener"];

/// Fns that run what they are given later, outside every build: timers,
/// frame callbacks and tasks.
const DEFERRED_FNS: &[&str] = &[
    "after_ms",
    "after_ms_scoped",
    "after_ms_detached",
    "session_after_ms",
    "after_animation_frame",
    "raf_loop",
    "raf_loop_scoped",
    "schedule_microtask",
    "spawn_then",
    "spawn_then_in",
    "spawn_detached",
    "spawn_async",
    "spawn_scoped",
];

const HELP: &str = "make the handler with `handle(…)` (`let add: Handler = handle(move || …)`): \
`handle` remembers the component, which then owns what the handler creates. Or keep plain data \
in a signal made in the component body and `.set()` it here.";

const HELP_DEFERRED: &str = "create it in the component body and `.set()` it from the callback, \
or let the component that shows the result create it in its own build.";

const HELP_REACTIVE: &str = "a `Reactive` is a slot the world holds, for props. Use `rx!(…)` or a \
`LiveValue`, which take no slot and convert into a prop later, `prop.live()` for what a prop holds, \
or the plain value.";

const HELP_INJECT: &str = "call `inject()` in the component body and move the value into the handler.";

const HELP_EFFECT: &str = "create the effect in the component body, reading signals the handler \
sets; a handler should change state, not start new reactions.";

/// What `handle(…)` lets a handler create: state, which the component then
/// owns. Effects and `watch` stay flagged inside it (each event would
/// start another reaction that runs until the component unmounts), and so
/// do `provide` / `inject` (a handler has no context to read).
const OWNED_BY_HANDLE: &[&str] =
    &["signal()", "memo()", "reducer()", "persisted_signal()", "Signal::new()", "Memo::new()"];

/// Whether creator `what` (as [`Facts::direct`] spells it) makes a `Reactive`.
fn is_reactive(what: &str) -> bool {
    what.starts_with("Reactive::")
}

/// What the code being walked runs as, which decides what it may create.
#[derive(Clone, Copy, PartialEq)]
enum Runs {
    /// A handler made with a plain closure.
    Handler,
    /// Inside `handle(…)`.
    Handle,
    /// A closure written inline for a component's handler prop in `ui!`.
    /// The macro makes it with `handle` when the field is a handler type,
    /// which this lint can't see. Only a `Reactive` gets the benefit of
    /// that doubt.
    Inline,
    /// In a timer or a task ([`DEFERRED_FNS`]).
    Deferred,
}

impl Runs {
    fn may_create(self, what: &str) -> bool {
        match self {
            Runs::Handler | Runs::Deferred => false,
            Runs::Inline => is_reactive(what),
            Runs::Handle => is_reactive(what) || OWNED_BY_HANDLE.contains(&what),
        }
    }
}

/// The fns, methods and associated fns of this file that create reactive
/// state, directly or through each other, keyed `name` (free fn) or
/// `Type::name` (in an `impl Type`), each with the chain that reaches the
/// creator (`OptionDraft::new() → signal()`).
#[derive(Default)]
pub(crate) struct FileContext {
    creating: HashMap<String, String>,
    /// Method name → the `Type::name` keys defining it, for `.name(…)`.
    methods: HashMap<String, Vec<String>>,
}

/// Method names a signal or memo answers. A same-file method of the same
/// name is not what `items.set(…)` calls, so they never resolve.
const SIGNAL_METHODS: &[&str] = &[
    "set", "get", "update", "peek", "with", "with_untracked", "read_only", "split", "clone", "track",
];

impl FileContext {
    pub(crate) fn scan(file: &syn::File) -> Self {
        // Every same-file fn body, by key.
        let mut bodies: Vec<(String, &syn::Block)> = Vec::new();
        let mut methods: HashMap<String, Vec<String>> = HashMap::new();
        // `fn hint() -> Reactive<String> { rx!(…).into() }`: the return type
        // says what the `.into()` makes.
        let mut converts_into_reactive: HashMap<String, proc_macro2::Span> = HashMap::new();
        for item in &file.items {
            match item {
                syn::Item::Fn(f) if is_plain_fn(&f.attrs, &f.sig) => {
                    if let Some(span) = returned_conversion(&f.sig, &f.block) {
                        converts_into_reactive.insert(f.sig.ident.to_string(), span);
                    }
                    bodies.push((f.sig.ident.to_string(), &f.block));
                }
                syn::Item::Impl(imp) => {
                    let syn::Type::Path(ty) = &*imp.self_ty else { continue };
                    let Some(ty) = ty.path.segments.last().map(|s| s.ident.to_string()) else { continue };
                    for it in &imp.items {
                        let syn::ImplItem::Fn(f) = it else { continue };
                        if !is_plain_fn(&f.attrs, &f.sig) {
                            continue;
                        }
                        let key = format!("{ty}::{}", f.sig.ident);
                        if let Some(span) = returned_conversion(&f.sig, &f.block) {
                            converts_into_reactive.insert(key.clone(), span);
                        }
                        if f.sig.receiver().is_some() {
                            methods.entry(f.sig.ident.to_string()).or_default().push(key.clone());
                        }
                        bodies.push((key, &f.block));
                    }
                }
                _ => {}
            }
        }
        let facts: Vec<(String, Facts)> = bodies
            .into_iter()
            .filter(|(_, block)| !asks_for_a_world(block))
            .map(|(key, block)| {
                let self_ty = key.split_once("::").map(|(t, _)| t.to_string());
                let mut c = Collector::new(None, self_ty);
                c.visit_block(block);
                if let Some(span) = converts_into_reactive.get(&key) {
                    c.facts.direct.push(("Reactive::from()".into(), *span, Runs::Handler));
                }
                (key, c.facts)
            })
            .collect();

        let mut cx = FileContext { creating: HashMap::new(), methods };
        for (key, f) in &facts {
            // State before a `Reactive`: more callers may make a `Reactive`.
            let worst = f.direct.iter().find(|(what, _, _)| !is_reactive(what)).or(f.direct.first());
            if let Some((what, _, _)) = worst {
                cx.creating.insert(key.clone(), what.clone());
            }
        }
        // Spread through same-file calls until nothing changes.
        loop {
            let mut grew = false;
            for (key, f) in &facts {
                if cx.creating.contains_key(key) {
                    continue;
                }
                let found = f.callees.iter().find_map(|(callee, _, _)| cx.resolve(callee));
                if let Some((callee_key, chain)) = found {
                    cx.creating.insert(key.clone(), format!("{callee_key}() → {chain}"));
                    grew = true;
                }
            }
            if !grew {
                break;
            }
        }
        cx
    }

    /// A recorded call (`name`, `Type::name`, or `.name` for a method) to
    /// a same-file fn that creates, with that fn's key and chain.
    fn resolve(&self, callee: &str) -> Option<(String, String)> {
        if let Some(method) = callee.strip_prefix('.') {
            return self
                .methods
                .get(method)?
                .iter()
                .find_map(|k| self.creating.get(k).map(|c| (k.clone(), c.clone())));
        }
        self.creating.get(callee).map(|c| (callee.to_string(), c.clone()))
    }
}

/// A fn that a handler could call to create state: not a component, and
/// not an element builder (calling one of those is a build, not this bug).
fn is_plain_fn(attrs: &[syn::Attribute], sig: &syn::Signature) -> bool {
    let is_component = attrs.iter().any(|a| a.path().segments.last().is_some_and(|s| s.ident == "component"));
    !is_component && !returns_element(sig)
}

/// The `.into()` ending a fn declared `-> Reactive<…>`.
fn returned_conversion(sig: &syn::Signature, block: &syn::Block) -> Option<proc_macro2::Span> {
    let syn::ReturnType::Type(_, ty) = &sig.output else { return None };
    if !super::reactive_in_effect::is_reactive_type(ty) {
        return None;
    }
    match block.stmts.last()? {
        syn::Stmt::Expr(syn::Expr::MethodCall(m), None) if m.method == "into" => Some(m.span()),
        _ => None,
    }
}

fn returns_element(sig: &syn::Signature) -> bool {
    match &sig.output {
        syn::ReturnType::Type(_, ty) => matches!(&**ty, syn::Type::Path(p) if p.path.segments.last().is_some_and(|s| s.ident == "Element")),
        syn::ReturnType::Default => false,
    }
}

/// `.on_select(move || …)`: a builder method registering a handler.
pub(crate) fn check_method_call(node: &syn::ExprMethodCall, cx: &FileContext, out: &mut Vec<RawDiag>) {
    if is_handler_name(&node.method.to_string()) {
        for arg in &node.args {
            check_handler(arg, Runs::Handler, cx, out);
        }
    }
}

/// `on_key(move |e| …)`, an app-level listener, or `after_ms(300, move || …)`,
/// a timer or task.
pub(crate) fn check_call(node: &syn::ExprCall, cx: &FileContext, out: &mut Vec<RawDiag>) {
    let runs = if calls_one_of(node, LISTENER_FNS) {
        Runs::Handler
    } else if calls_one_of(node, DEFERRED_FNS) {
        Runs::Deferred
    } else {
        return;
    };
    for arg in &node.args {
        check_handler(arg, runs, cx, out);
    }
}

/// The timers and tasks started in an `effect!({ … })`, whose body `syn`
/// leaves as tokens. The body itself runs in its world and may create.
pub(crate) fn check_effect_macro(node: &syn::Macro, cx: &FileContext, out: &mut Vec<RawDiag>) {
    struct Deferred<'a>(&'a FileContext, &'a mut Vec<RawDiag>);
    impl<'ast> Visit<'ast> for Deferred<'_> {
        fn visit_expr_call(&mut self, node: &'ast syn::ExprCall) {
            check_call(node, self.0, self.1);
            visit::visit_expr_call(self, node);
        }
    }
    if let Some(block) = super::signal_across_await::effect_body(node) {
        Deferred(cx, out).visit_block(&block);
    }
}

/// `world.enter(|| …)`, `entered(|| …)`, `enter_mounted_world(|| …)`: what
/// they run has the world this rule finds missing.
fn enters_a_world(name: &str) -> bool {
    matches!(name, "enter" | "entered" | "enter_mounted_world")
}

/// Whether a fn asks if a world is entered: it creates only where it may,
/// so calling it is fine anywhere.
fn asks_for_a_world(block: &syn::Block) -> bool {
    struct Asks(bool);
    impl<'ast> Visit<'ast> for Asks {
        fn visit_path(&mut self, node: &'ast syn::Path) {
            self.0 |= node.segments.last().is_some_and(|s| s.ident.to_string().ends_with("is_entered"));
        }
    }
    let mut asks = Asks(false);
    asks.visit_block(block);
    asks.0
}

/// Whether `node` calls a free fn (or a path ending in one) of `names`.
fn calls_one_of(node: &syn::ExprCall, names: &[&str]) -> bool {
    matches!(&*node.func, syn::Expr::Path(p)
        if p.path.segments.last().is_some_and(|s| names.iter().any(|n| s.ident == n)))
}

/// `Props { on_change: Rc::new(move |v| …) }`.
pub(crate) fn check_struct(node: &syn::ExprStruct, cx: &FileContext, out: &mut Vec<RawDiag>) {
    for field in &node.fields {
        if let syn::Member::Named(name) = &field.member {
            if is_handler_name(&name.to_string()) {
                check_handler(&field.expr, Runs::Handler, cx, out);
            }
        }
    }
}

/// `let on_save = move || …`.
pub(crate) fn check_local(node: &syn::Local, cx: &FileContext, out: &mut Vec<RawDiag>) {
    let syn::Pat::Ident(pat) = strip_type(&node.pat) else { return };
    if !is_handler_name(&pat.ident.to_string()) {
        return;
    }
    if let Some(init) = &node.init {
        check_handler(&init.expr, Runs::Handler, cx, out);
    }
}

fn strip_type(pat: &syn::Pat) -> &syn::Pat {
    match pat {
        syn::Pat::Type(t) => &t.pat,
        other => other,
    }
}

/// `on_select = move || …` props inside a `ui!` / `jsx!` body. `syn` never
/// descends into macro tokens, so the body is tokenized: every group is
/// split at its top-level commas, and a segment `on_* = <expr>` has its
/// value parsed as a Rust expression and checked like any other handler.
pub(crate) fn check_ui_macro(node: &syn::Macro, cx: &FileContext, out: &mut Vec<RawDiag>) {
    if is_ui_macro(node) {
        for_each_handler_prop(node.tokens.clone(), false, &mut |expr, on_component| {
            let inline = on_component && matches!(expr, syn::Expr::Closure(_));
            check_handler(expr, if inline { Runs::Inline } else { Runs::Handler }, cx, out);
        });
    }
}

fn is_ui_macro(node: &syn::Macro) -> bool {
    node.path.segments.last().is_some_and(|s| s.ident == "ui" || s.ident == "jsx")
}

/// Call `f` with the value of every `on_* = <expr>` prop in a `ui!` body,
/// at any depth, and whether the tag is a component's (`Field(…)`) rather
/// than a primitive's (`button(…)`). `on_component` says that of the tag
/// `stream` is the props of.
fn for_each_handler_prop(stream: TokenStream, on_component: bool, f: &mut dyn FnMut(&syn::Expr, bool)) {
    let tokens: Vec<TokenTree> = stream.into_iter().collect();
    for segment in tokens.split(|t| matches!(t, TokenTree::Punct(p) if p.as_char() == ',')) {
        if let [TokenTree::Ident(name), TokenTree::Punct(eq), value @ ..] = segment {
            if eq.as_char() == '=' && is_handler_name(&name.to_string()) && !value.is_empty() {
                let value: TokenStream = value.iter().cloned().collect();
                if let Ok(expr) = syn::parse2::<syn::Expr>(value) {
                    f(&expr, on_component);
                    continue;
                }
            }
        }
        // Not a handler prop (or one that didn't parse): its groups hold
        // children, nested props and nested `ui!` trees.
        for (i, t) in segment.iter().enumerate() {
            if let TokenTree::Group(g) = t {
                if g.delimiter() != Delimiter::None || !g.stream().is_empty() {
                    let tag = i.checked_sub(1).and_then(|p| segment.get(p));
                    let component = matches!(tag, Some(TokenTree::Ident(name))
                        if name.to_string().starts_with(|c: char| c.is_uppercase()));
                    for_each_handler_prop(g.stream(), component, f);
                }
            }
        }
    }
}

/// A handler built in a local and handed over by name (`let pick =
/// Rc::new(move || …)`, then `on_select = pick`): the usual way to write
/// one. Finds the locals a fn hands to a handler prop, a handler method, a
/// handler field or a listener, and checks each one's initializer.
pub(crate) fn check_fn_body(block: &syn::Block, cx: &FileContext, out: &mut Vec<RawDiag>) {
    let mut uses = HandlerUses::default();
    uses.visit_block(block);
    if uses.names.is_empty() {
        return;
    }
    let mut lets = HandlerLets { names: &uses.names, cx, out };
    lets.visit_block(block);
}

/// Bare local names in a handler value: `pick`, `Some(pick)`,
/// `pick.clone()`.
#[derive(Default)]
struct HandlerUses {
    names: std::collections::HashSet<String>,
}

impl HandlerUses {
    fn take_names(&mut self, expr: &syn::Expr) {
        struct Names<'n>(&'n mut std::collections::HashSet<String>);
        impl<'ast> Visit<'ast> for Names<'_> {
            fn visit_expr_closure(&mut self, _: &'ast syn::ExprClosure) {}
            fn visit_expr_path(&mut self, node: &'ast syn::ExprPath) {
                if let Some(ident) = node.path.get_ident() {
                    self.0.insert(ident.to_string());
                }
            }
        }
        Names(&mut self.names).visit_expr(expr);
    }
}

impl<'ast> Visit<'ast> for HandlerUses {
    fn visit_expr_method_call(&mut self, node: &'ast syn::ExprMethodCall) {
        if is_handler_name(&node.method.to_string()) {
            node.args.iter().for_each(|a| self.take_names(a));
        }
        visit::visit_expr_method_call(self, node);
    }

    fn visit_expr_struct(&mut self, node: &'ast syn::ExprStruct) {
        for field in &node.fields {
            if matches!(&field.member, syn::Member::Named(n) if is_handler_name(&n.to_string())) {
                self.take_names(&field.expr);
            }
        }
        visit::visit_expr_struct(self, node);
    }

    fn visit_expr_call(&mut self, node: &'ast syn::ExprCall) {
        if let syn::Expr::Path(p) = &*node.func {
            if p.path.segments.last().is_some_and(|s| LISTENER_FNS.contains(&s.ident.to_string().as_str())) {
                node.args.iter().for_each(|a| self.take_names(a));
            }
        }
        visit::visit_expr_call(self, node);
    }

    fn visit_macro(&mut self, node: &'ast syn::Macro) {
        if is_ui_macro(node) {
            for_each_handler_prop(node.tokens.clone(), false, &mut |expr, _| self.take_names(expr));
        }
    }
}

struct HandlerLets<'a> {
    names: &'a std::collections::HashSet<String>,
    cx: &'a FileContext,
    out: &'a mut Vec<RawDiag>,
}

impl<'ast> Visit<'ast> for HandlerLets<'_> {
    fn visit_local(&mut self, node: &'ast syn::Local) {
        if let syn::Pat::Ident(pat) = strip_type(&node.pat) {
            let name = pat.ident.to_string();
            // An `on_*` local is already checked on its own (`check_local`).
            if self.names.contains(&name) && !is_handler_name(&name) {
                if let Some(init) = &node.init {
                    check_handler(&init.expr, Runs::Handler, self.cx, self.out);
                }
            }
        }
        visit::visit_local(self, node);
    }
}

/// `on_close`, `on_select`, … — but not `on_cleanup`, which runs a
/// teardown, and not the bare word `on`.
fn is_handler_name(name: &str) -> bool {
    name.starts_with("on_") && name != "on_cleanup" && name != "on_scope_drop" && name != "on_owned_drop"
}

/// Report every creator a closure of `expr` calls, directly or through a
/// same-file fn.
fn check_handler(expr: &syn::Expr, runs: Runs, cx: &FileContext, out: &mut Vec<RawDiag>) {
    let mut c = Collector::new(Some(runs), None);
    c.visit_expr(expr);
    for (what, span, runs) in c.facts.direct {
        if !runs.may_create(&what) {
            out.push(diagnostic(&what, None, runs, span));
        }
    }
    for (callee, span, runs) in c.facts.callees {
        if let Some((key, chain)) = cx.resolve(&callee) {
            let what = chain.rsplit(" → ").next().unwrap_or(&chain).to_string();
            if !runs.may_create(&what) {
                let via = format!("`{key}()`, which reaches `{what}` ({key}() → {chain}),");
                out.push(diagnostic(&what, Some(via), runs, span));
            }
        }
    }
}

/// The finding for creator `what`, reached directly or through `via`.
fn diagnostic(what: &str, via: Option<String>, runs: Runs, span: proc_macro2::Span) -> RawDiag {
    let subject = via.unwrap_or_else(|| format!("`{what}`"));
    let (place, runner) = match runs {
        Runs::Deferred => ("a timer or task callback", "the callback"),
        Runs::Handler | Runs::Handle | Runs::Inline => ("an event handler", "the handler"),
    };
    let (message, help) = if matches!(what, "inject()" | "provide()") {
        (
            format!(
                "{subject} in {place}: context only exists while a component builds, and {runner} \
                 runs after the build, so this panics at runtime"
            ),
            HELP_INJECT,
        )
    } else if runs == Runs::Handle {
        (
            format!(
                "{subject} in a `handle(…)` handler: the component owns it, but every event starts \
                 another one that runs until the component unmounts"
            ),
            HELP_EFFECT,
        )
    } else {
        let help = match runs {
            _ if is_reactive(what) => HELP_REACTIVE,
            Runs::Deferred => HELP_DEFERRED,
            _ => HELP,
        };
        (
            format!(
                "{subject} in {place}: {runner} runs after the build with nothing to own \
                 what it creates, so this panics at runtime"
            ),
            help,
        )
    };
    RawDiag::new(RULE, message, span).with_help(help)
}

/// What a body does that matters here: creators it calls itself, and
/// same-file fns it calls (unresolved; `FileContext` decides which create).
#[derive(Default)]
struct Facts {
    /// Creator, where, and what the code around it runs as.
    direct: Vec<(String, proc_macro2::Span, Runs)>,
    /// `name`, `Type::name`, or `.name` for a method call; same place.
    callees: Vec<(String, proc_macro2::Span, Runs)>,
}

/// Walks a handler expression or a fn body for [`Facts`]. For a handler
/// (`in_closures`), only what sits inside a closure or async block counts:
/// that is what runs when the event fires. A closure that builds an
/// element (`ui!` / `jsx!` in its body) is realized later in a build, and
/// is not searched, nor is a `ui!` / `jsx!` itself.
struct Collector {
    in_closures: bool,
    closure_depth: usize,
    /// The `impl` type when walking a method, so `Self::x` resolves.
    self_ty: Option<String>,
    /// What the code being walked runs as. Changes inside a `handle(…)` or
    /// a [`DEFERRED_FNS`] call. Unused for a fn body, whose caller decides.
    runs: Runs,
    /// What the next closure or async block runs as, inside the arguments
    /// of such a call. The arguments themselves are evaluated here and now.
    closures_run: Option<Runs>,
    facts: Facts,
}

impl Collector {
    /// To walk a handler that runs as `handler`, or a fn body (`None`).
    fn new(handler: Option<Runs>, self_ty: Option<String>) -> Self {
        Collector {
            in_closures: handler.is_some(),
            closure_depth: 0,
            self_ty,
            runs: handler.unwrap_or(Runs::Handler),
            closures_run: None,
            facts: Facts::default(),
        }
    }

    /// Walk a call's arguments, whose closures run as `runs`.
    fn visit_args_as(&mut self, runs: Runs, node: &syn::ExprCall) {
        let outer = self.closures_run.replace(runs);
        for arg in &node.args {
            self.visit_expr(arg);
        }
        self.closures_run = outer;
    }

    /// Walk a closure's or async block's body.
    fn enter_closure(&mut self, walk: impl FnOnce(&mut Self)) {
        let closures_run = self.closures_run.take();
        let outer = self.runs;
        self.runs = closures_run.unwrap_or(outer);
        self.closure_depth += 1;
        walk(self);
        self.closure_depth -= 1;
        self.runs = outer;
        self.closures_run = closures_run;
    }

    fn counting(&self) -> bool {
        !self.in_closures || self.closure_depth > 0
    }

    /// A path naming a fn: a creator (recorded as direct) or a possible
    /// same-file fn (recorded as a callee).
    fn path_use(&mut self, path: &syn::Path, span: proc_macro2::Span) {
        if !self.counting() {
            return;
        }
        let segs = &path.segments;
        let last = segs.last().map(|s| s.ident.to_string()).unwrap_or_default();
        let prev = (segs.len() >= 2).then(|| segs[segs.len() - 2].ident.to_string());
        let runs = self.runs;
        if let Some(maker) = super::reactive_in_effect::makes_reactive(path) {
            self.facts.direct.push((format!("Reactive::{maker}()"), span, runs));
        } else if CREATORS.contains(&last.as_str()) && segs.len() <= 3 {
            self.facts.direct.push((format!("{last}()"), span, runs));
        } else if last == "new" && prev.as_deref().is_some_and(|t| CREATOR_TYPES.contains(&t)) {
            self.facts.direct.push((format!("{}::new()", prev.unwrap()), span, runs));
        } else if segs.len() == 1 {
            self.facts.callees.push((last, span, runs));
        } else if segs.len() == 2 {
            let ty = match prev.as_deref() {
                Some("Self") => self.self_ty.clone(),
                other => other.map(str::to_string),
            };
            if let Some(ty) = ty {
                self.facts.callees.push((format!("{ty}::{last}"), span, runs));
            }
        }
    }
}

impl<'ast> Visit<'ast> for Collector {
    fn visit_expr_closure(&mut self, node: &'ast syn::ExprClosure) {
        // Depth 0 of a handler is the handler itself; of a fn body, a closure
        // the fn hands on.
        let nested = self.closure_depth > 0 || !self.in_closures;
        if nested && builds_element(&node.body) {
            return;
        }
        self.enter_closure(|c| visit::visit_expr_closure(c, node));
    }

    fn visit_expr_async(&mut self, node: &'ast syn::ExprAsync) {
        self.enter_closure(|c| visit::visit_expr_async(c, node));
    }

    fn visit_expr_call(&mut self, node: &'ast syn::ExprCall) {
        // `unscope(|| signal(…))` / `world_local(|| …)`: state created on
        // purpose for the app's lifetime (a lazily made global, cached
        // after its first build-time call). Choosing the owner is the
        // point, so it is not this mistake.
        let name = match &*node.func {
            syn::Expr::Path(p) => super::last_segment(&p.path).unwrap_or_default(),
            _ => String::new(),
        };
        if OWNER_FNS.contains(&name.as_str()) || enters_a_world(&name) {
            return;
        }
        // `handle(move || …)`: the closure may create state, which its
        // component owns. Effects and context inside it are still flagged.
        if calls_one_of(node, &["handle"]) {
            return self.visit_args_as(Runs::Handle, node);
        }
        // `spawn_then(save(), move |r| …)`: `save()` runs now, the closure
        // once nothing around the call is running any more.
        if calls_one_of(node, DEFERRED_FNS) {
            return self.visit_args_as(Runs::Deferred, node);
        }
        // The callee path is recorded here, not again by `visit_expr_path`.
        match &*node.func {
            syn::Expr::Path(p) => self.path_use(&p.path, node.span()),
            other => self.visit_expr(other),
        }
        for arg in &node.args {
            self.visit_expr(arg);
        }
    }

    /// A fn named as a value: `.map(OptionDraft::new)` calls it.
    fn visit_expr_path(&mut self, node: &'ast syn::ExprPath) {
        if node.qself.is_none() && node.path.segments.len() == 2 {
            self.path_use(&node.path, node.span());
        }
    }

    fn visit_expr_method_call(&mut self, node: &'ast syn::ExprMethodCall) {
        let name = node.method.to_string();
        if self.counting() && !SIGNAL_METHODS.contains(&name.as_str()) {
            self.facts.callees.push((format!(".{name}"), node.method.span(), self.runs));
        }
        if enters_a_world(&name) {
            return;
        }
        visit::visit_expr_method_call(self, node);
    }

    /// `let hint: Reactive<String> = text.into()`.
    fn visit_local(&mut self, node: &'ast syn::Local) {
        if self.counting() {
            if let Some(span) = super::reactive_in_effect::converts_into_reactive(node) {
                self.facts.direct.push(("Reactive::from()".into(), span, self.runs));
            }
        }
        visit::visit_local(self, node);
    }

    fn visit_macro(&mut self, node: &'ast syn::Macro) {
        let name = node.path.segments.last().map(|s| s.ident.to_string()).unwrap_or_default();
        if name == "effect" {
            if self.counting() {
                self.facts.direct.push(("effect!".into(), node.path.span(), self.runs));
            }
            return;
        }
        // An element built here is realized in a build.
        if name == "ui" || name == "jsx" {
            return;
        }
        // `syn` never descends into macro tokens, and `vec![signal(…), …]`
        // is exactly where the #35 shape puts its creators. Ordinary
        // macros (`vec!`, `format!`, …) take comma-separated expressions:
        // re-parse those and walk them.
        let parser = syn::punctuated::Punctuated::<syn::Expr, syn::Token![,]>::parse_terminated;
        if let Ok(args) = syn::parse::Parser::parse2(parser, node.tokens.clone()) {
            for arg in &args {
                self.visit_expr(arg);
            }
        }
    }
}

/// Whether a closure body builds an element: it invokes `ui!` / `jsx!`,
/// fills a component's props by hand (`ToastCard(&ToastCardProps { … })`),
/// or ends in a builder's `.build()` / `.into_element()`.
fn builds_element(body: &syn::Expr) -> bool {
    let tail = match body {
        syn::Expr::Block(b) => match b.block.stmts.last() {
            Some(syn::Stmt::Expr(e, None)) => e,
            _ => body,
        },
        _ => body,
    };
    if matches!(tail, syn::Expr::MethodCall(m) if m.method == "build" || m.method == "into_element") {
        return true;
    }
    struct Seen(bool);
    impl<'ast> Visit<'ast> for Seen {
        fn visit_macro(&mut self, node: &'ast syn::Macro) {
            if node.path.segments.last().is_some_and(|s| s.ident == "ui" || s.ident == "jsx") {
                self.0 = true;
            }
        }
        fn visit_expr_struct(&mut self, node: &'ast syn::ExprStruct) {
            self.0 |= node.path.segments.last().is_some_and(|s| s.ident.to_string().ends_with("Props"));
            visit::visit_expr_struct(self, node);
        }
    }
    let mut seen = Seen(false);
    seen.visit_expr(body);
    seen.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use quote::quote;

    fn diags(file: proc_macro2::TokenStream) -> Vec<RawDiag> {
        // Through the shared visitor, so the wiring in `mod.rs` is tested.
        let file: syn::File = syn::parse2(file).unwrap();
        crate::rules::collect(&file).into_iter().filter(|d| d.rule == RULE).collect()
    }

    /// idealyst#35, as LumiTask hit it: a `MenuItem`'s `on_select` built
    /// option signals, so picking "Choice" panicked and the dialog never
    /// opened.
    #[test]
    fn regression_flags_signals_created_in_a_ui_on_select() {
        let out = diags(quote! {
            #[component]
            fn NewColumn() -> Element {
                let options = signal(Vec::new());
                ui! {
                    Menu() {
                        MenuItem(label = "Choice", on_select = move || {
                            options.set(vec![signal("A".to_string()), signal("B".to_string())]);
                        })
                    }
                }
            }
        });
        assert_eq!(out.len(), 2, "{:?}", out.iter().map(|d| &d.message).collect::<Vec<_>>());
        assert!(out[0].message.contains("`signal()` in an event handler"));
    }

    #[test]
    fn setting_plain_data_from_a_handler_is_fine() {
        let out = diags(quote! {
            #[component]
            fn NewColumn() -> Element {
                let options = signal(Vec::<String>::new());
                let picked = memo(move || options.get().len());
                ui! {
                    MenuItem(label = "Choice", on_select = move || options.set(vec!["A".into()]))
                }
            }
        });
        assert!(out.is_empty(), "{:?}", out.iter().map(|d| &d.message).collect::<Vec<_>>());
    }

    #[test]
    fn flags_builder_methods_struct_fields_lets_and_listeners() {
        let out = diags(quote! {
            #[component]
            fn Panel() -> Element {
                let on_save = move || { let busy = signal(true); };
                let props = RowProps { on_change: Rc::new(move |v| { provide(v); }), label: x };
                on_key(move |e| { let t = inject::<Theme>(); KeyOutcome::Default });
                button().on_click(move || { effect!({ log() }); }).build()
            }
        });
        let found: Vec<_> = out.iter().map(|d| d.message.split('`').nth(1).unwrap_or("").to_string()).collect();
        assert_eq!(found, ["signal()", "provide()", "inject()", "effect!"], "{:?}", out.iter().map(|d| &d.message).collect::<Vec<_>>());
    }

    #[test]
    fn flags_creation_in_a_nested_update_closure_and_an_async_block() {
        let out = diags(quote! {
            #[component]
            fn List() -> Element {
                let rows = signal(Vec::new());
                ui! {
                    button(on_click = move || {
                        rows.update(|v| { let mut v = v.clone(); v.push(Signal::new(0)); v });
                        spawn_detached(async move { let s = memo(|| 1); });
                    })
                }
            }
        });
        let found: Vec<_> = out.iter().map(|d| d.message.split('`').nth(1).unwrap_or("").to_string()).collect();
        assert_eq!(found, ["Signal::new()", "memo()"]);
    }

    /// `on_select = make_handler(signal(0))` evaluates `signal()` in the
    /// build; only what runs when the event fires is the handler.
    #[test]
    fn creation_evaluated_in_the_build_is_fine() {
        let out = diags(quote! {
            #[component]
            fn Picker() -> Element {
                ui! { MenuItem(on_select = make_handler(signal(0))) }
            }
        });
        assert!(out.is_empty());
    }

    /// A handler that hands a builder closure to something that realizes
    /// it later (a toast, a dialog) creates in a build.
    #[test]
    fn a_deferred_builder_closure_in_a_handler_is_not_searched() {
        let out = diags(quote! {
            #[component]
            fn Shell() -> Element {
                ui! {
                    button(on_click = move || toast::show(move || {
                        let open = signal(true);
                        ui! { Toast(open = open) }
                    }))
                }
            }
        });
        assert!(out.is_empty(), "{:?}", out.iter().map(|d| &d.message).collect::<Vec<_>>());
    }

    #[test]
    fn flags_a_same_file_helper_that_creates() {
        let out = diags(quote! {
            fn new_option(label: String) -> Signal<String> {
                signal(label)
            }
            #[component]
            fn NewColumn() -> Element {
                let options = signal(Vec::new());
                ui! { MenuItem(on_select = move || options.set(vec![new_option("A".into())])) }
            }
        });
        assert_eq!(out.len(), 1);
        assert!(out[0].message.starts_with("`new_option()`, which reaches `signal()` (new_option() → signal()), in an event handler"), "{}", out[0].message);
    }

/// The shape LumiTask actually shipped (lumitask 9bc6ce8^): the menu's
    /// pick calls a method on a `Copy` form-state struct, which maps an
    /// associated fn over a range, which creates the signals. Two calls
    /// and a fn passed by name stand between the handler and `signal()`.
    #[test]
    fn regression_flags_creation_reached_through_a_method_and_an_assoc_fn() {
        let out = diags(quote! {
            struct OptionDraft { label: Signal<String> }
            impl OptionDraft {
                fn new(n: usize) -> Self {
                    Self { label: signal(String::new()) }
                }
            }
            #[derive(Clone, Copy)]
            struct Draft { options: Signal<Vec<OptionDraft>> }
            impl Draft {
                fn pick(self, t: Type) {
                    if t == Type::Choice {
                        self.options.set((0..3).map(OptionDraft::new).collect());
                    }
                }
            }
            #[component]
            fn TypeMenu(draft: Draft) -> Element {
                ui! { MenuItem(label = "Choice", on_select = move || draft.pick(Type::Choice)) }
            }
        });
        assert_eq!(out.len(), 1, "{:?}", out.iter().map(|d| &d.message).collect::<Vec<_>>());
        assert!(
            out[0].message.starts_with("`Draft::pick()`, which reaches `signal()` (Draft::pick() → OptionDraft::new() → signal()), in an event handler"),
            "{}",
            out[0].message
        );
    }

    /// LumiTask wrote the handler as a local and handed it over by name.
    #[test]
    fn regression_flags_a_handler_local_handed_to_a_prop_by_name() {
        let out = diags(quote! {
            struct OptionDraft { label: Signal<String> }
            impl OptionDraft {
                fn new(n: usize) -> Self { Self { label: signal(String::new()) } }
            }
            #[component]
            fn Settings(options: Signal<Vec<OptionDraft>>) -> Element {
                let add: Rc<dyn Fn()> = Rc::new(move || {
                    let n = options.peek().len();
                    options.update(|l| { let mut l = l.clone(); l.push(OptionDraft::new(n)); l });
                });
                let label = signal(String::new());
                ui! { Button(label = "Add", on_click = add) }
            }
        });
        assert_eq!(out.len(), 1, "{:?}", out.iter().map(|d| &d.message).collect::<Vec<_>>());
        assert!(out[0].message.starts_with("`OptionDraft::new()`, which reaches `signal()`"), "{}", out[0].message);
        assert!(out[0].help.as_deref().is_some_and(|h| h.contains("handle(")), "the fix names `handle`");
    }

    /// A lazily made app-wide signal: `unscope` chooses its owner, and the
    /// build's first call creates it before any handler runs.
    #[test]
    fn creation_inside_unscope_is_not_counted() {
        let out = diags(quote! {
            fn widths() -> Signal<u32> {
                WIDTHS.with(|c| *c.get_or_init(|| unscope(|| signal(0))))
            }
            fn set_local(w: u32) { widths().set(w); }
            #[component]
            fn Table() -> Element {
                let on_resize = Rc::new(move |w: u32| set_local(w));
                ui! { view() }
            }
        });
        assert!(out.is_empty(), "{:?}", out.iter().map(|d| &d.message).collect::<Vec<_>>());
    }

    /// `handle(…)` gives a handler an owner: creating signals and memos in
    /// it, directly or through same-file helpers, is the point.
    #[test]
    fn state_created_inside_handle_is_fine() {
        let out = diags(quote! {
            struct OptionDraft { label: Signal<String> }
            impl OptionDraft {
                fn new(n: usize) -> Self { Self { label: signal(String::new()) } }
            }
            #[component]
            fn Settings(options: Signal<Vec<OptionDraft>>) -> Element {
                let add: Handler = handle(move || {
                    let n = options.peek().len();
                    let total = memo(move || n + 1);
                    options.update(|l| { let mut l = l.clone(); l.push(OptionDraft::new(n)); l });
                });
                ui! {
                    Button(label = "Add", on_click = add)
                    MenuItem(on_select = handle(move || { let s = signal(0); }))
                }
            }
        });
        assert!(out.is_empty(), "{:?}", out.iter().map(|d| &d.message).collect::<Vec<_>>());
    }

    /// Inside `handle` an effect is owned, but each event starts another
    /// that runs until unmount; and a handler still has no context.
    #[test]
    fn effects_and_context_inside_handle_are_still_flagged() {
        let out = diags(quote! {
            #[component]
            fn Panel() -> Element {
                let save: Handler = handle(move || {
                    effect!({ log() });
                    let t = inject::<Theme>();
                });
                ui! { Button(on_click = save) }
            }
        });
        let found: Vec<_> = out.iter().map(|d| d.message.split('`').nth(1).unwrap_or("").to_string()).collect();
        assert_eq!(found, ["effect!", "inject()"], "{:?}", out.iter().map(|d| &d.message).collect::<Vec<_>>());
        assert!(out[0].message.contains("in a `handle(…)` handler"));
    }

    /// A same-file method that only uses signals is not a creator.
    #[test]
    fn calling_a_method_that_only_sets_is_fine() {
        let out = diags(quote! {
            #[derive(Clone, Copy)]
            struct Draft { kind: Signal<Type> }
            impl Draft {
                fn new() -> Self { Self { kind: signal(Type::Text) } }
                fn pick(self, t: Type) { self.kind.set(t); }
            }
            #[component]
            fn TypeMenu() -> Element {
                let draft = Draft::new();
                ui! { MenuItem(on_select = move || draft.pick(Type::Choice)) }
            }
        });
        assert!(out.is_empty(), "{:?}", out.iter().map(|d| &d.message).collect::<Vec<_>>());
    }

    #[test]
    fn on_cleanup_is_not_a_handler() {
        let out = diags(quote! {
            #[component]
            fn Panel() -> Element {
                let on_cleanup = move || { let x = signal(0); };
                Props { on_cleanup: Rc::new(move || { let x = signal(0); }) };
                ui! { view() }
            }
        });
        assert!(out.is_empty());
    }

    #[test]
    fn handlers_in_nested_ui_children_are_found() {
        let out = diags(quote! {
            #[component]
            fn Page() -> Element {
                ui! {
                    view() {
                        if open {
                            Card() {
                                button(label = "x", on_click = move || { let s = signal(1); })
                            }
                        }
                    }
                }
            }
        });
        assert_eq!(out.len(), 1);
    }

    /// Every finding in `src`, a file's worth of source, so spans are real.
    fn in_source(src: &str) -> Vec<RawDiag> {
        let file: syn::File = syn::parse_str(src).unwrap();
        crate::rules::collect(&file).into_iter().filter(|d| d.rule == RULE).collect()
    }

    fn names(out: &[RawDiag]) -> Vec<&str> {
        out.iter().map(|d| d.message.split('`').nth(1).unwrap_or("")).collect()
    }

    /// #4177: `t::saved()` made a `Reactive`, and a handler calling it
    /// panicked. The spellings of making one that a file shows are flagged.
    #[test]
    fn regression_4177_flags_a_reactive_made_in_a_handler() {
        let out = in_source(
            r#"
            #[component]
            fn Form() -> Element {
                let on_save = Rc::new(move || {
                    show(Reactive::Static(1));
                    show(runtime_core::Reactive::<String>::from("a"));
                    let hint: Reactive<String> = "b".into();
                    rows.map(Reactive::Dynamic);
                });
                button().on_click(move || toast(Reactive::derive(move || n.get()).get())).build()
            }
            "#,
        );
        assert_eq!(
            names(&out),
            ["Reactive::Static()", "Reactive::from()", "Reactive::from()", "Reactive::Dynamic()", "Reactive::derive()"],
            "{:?}",
            out.iter().map(|d| &d.message).collect::<Vec<_>>()
        );
        assert!(out.iter().all(|d| d.help.as_deref().is_some_and(|h| h.contains("rx!("))));
    }

    #[test]
    fn regression_4177_flags_a_same_file_fn_returning_a_new_reactive() {
        let out = in_source(
            r#"
            fn saved() -> Reactive<String> { Reactive::derive(|| lookup("saved")) }
            fn hint() -> runtime_core::Reactive<String> { rx!(lookup("hint")).into() }
            struct Row { on: Reactive<bool> }
            impl Row { fn is_on(&self) -> Reactive<bool> { self.on } }
            #[component]
            fn Form(row: Row) -> Element {
                let on_save = Rc::new(move || log(saved().get(), hint().get(), row.is_on().get()));
                ui! { Button(on_click = on_save) }
            }
            "#,
        );
        assert_eq!(names(&out), ["saved()", "hint()"], "{:?}", out.iter().map(|d| &d.message).collect::<Vec<_>>());
    }

    #[test]
    fn owned_data_in_a_handler_is_fine() {
        let out = in_source(
            r#"
            #[component]
            fn Form(label: Reactive<String>) -> Element {
                let on_save = Rc::new(move || {
                    show(rx!(n.get()));
                    show(LiveValue::derive(move || n.get()));
                    let hint: LiveValue<String> = "b".into();
                    log(label.get(), label.live());
                });
                ui! { button(on_click = on_save) }
            }
            "#,
        );
        assert!(out.is_empty(), "{:?}", out.iter().map(|d| &d.message).collect::<Vec<_>>());
    }

    /// `handle` enters the component's world, and `ui!` makes a closure
    /// written inline for a component's prop with `handle`. A primitive's
    /// is the closure as written.
    #[test]
    fn a_reactive_made_inside_handle_is_fine() {
        let out = in_source(
            r#"
            #[component]
            fn Form() -> Element {
                let save = handle(move || show(Reactive::Static(1)));
                ui! {
                    Card() {
                        Field(on_change = move |v| show(Reactive::Static(v)))
                        Button(on_click = save)
                        button(on_click = move || show(Reactive::Static(2)))
                    }
                }
            }
            "#,
        );
        assert_eq!(out.len(), 1, "{:?}", out.iter().map(|d| &d.message).collect::<Vec<_>>());
    }

    /// A timer or task runs outside every build wherever it was started:
    /// a component body, an effect, a plain fn, or inside `handle`.
    #[test]
    fn regression_4177_flags_creation_in_timers_and_tasks() {
        let out = in_source(
            r#"
            #[component]
            fn Clock() -> Element {
                after_ms_scoped(300, move || show(Reactive::Static(1)));
                effect!({
                    let id = id.get();
                    spawn_then(load(id), move |r| rows.set(vec![signal(r)]));
                });
                let save = handle(move || spawn_then(store(signal(0)), move |r| last.set(memo(move || r))));
                ui! { button(on_click = save) }
            }
            fn poll() {
                runtime_core::spawn_detached(async move {
                    let theme = inject::<Theme>();
                });
            }
            "#,
        );
        let mut found = names(&out);
        found.sort();
        assert_eq!(
            found,
            ["Reactive::Static()", "inject()", "memo()", "signal()"],
            "{:?}",
            out.iter().map(|d| &d.message).collect::<Vec<_>>()
        );
        assert!(out.iter().all(|d| d.message.contains("in a timer or task callback")));
    }

    /// The timer is walked with its handler and as a call of its own.
    #[test]
    fn a_timer_in_a_handler_is_reported_once() {
        let out = in_source(
            r#"
            #[component]
            fn Form() -> Element {
                let on_save = Rc::new(move || { after_ms(10, move || { signal(0); }); });
                ui! { button(on_click = on_save) }
            }
            "#,
        );
        assert_eq!(out.len(), 1, "{:?}", out.iter().map(|d| &d.message).collect::<Vec<_>>());
    }

    /// Code given to a task that enters a world, and an element built later.
    #[test]
    fn creation_with_a_world_or_a_later_build_is_fine() {
        let out = in_source(
            r#"
            fn show_card() {
                push_toast_node(move |id| ToastCard(&ToastCardProps { gap: Reactive::Static(1.0), id }));
            }
            fn queue() -> Option<Signal<u32>> {
                if world_is_entered() { return Some(signal(0)); }
                None
            }
            fn start(world: World) {
                after_ms(10, move || world.enter(|| { signal(0); }));
                after_ms(10, move || crate::robot::entered(|| provide(1)));
                after_ms(10, move || drop(queue()));
                spawn_detached(async move {
                    mount(Rc::new(|| { let n = signal(0); view().child(text().content(n)).build() })).await;
                });
                let on_done = Rc::new(move || show_card());
            }
            "#,
        );
        assert!(out.is_empty(), "{:?}", out.iter().map(|d| &d.message).collect::<Vec<_>>());
    }
}
