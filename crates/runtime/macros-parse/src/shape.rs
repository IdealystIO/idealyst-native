//! A file's SHAPE: everything a hot patch cannot change.
//!
//! The overlay tier asks "did anything outside the `ui!` bodies move?"
//! ([`crate::file_skeleton`]). The subsecond tier asks a different and
//! strictly weaker question: **did anything outside the FUNCTION bodies
//! move?** A jump table rebinds function addresses and nothing else, so
//! a save that only rewrites statements inside functions can be applied
//! to a running process, while a save that changes a signature, a
//! struct, a `static`, an attribute or the set of items in the file
//! cannot.
//!
//! That distinction is not a performance tier — it is a safety
//! boundary. A patch dylib is linked from freshly-emitted objects for
//! the edited crate and spliced into a process where everything else is
//! the OLD build. If the edit changed a props struct's fields, the
//! patched code computes offsets the rest of the process does not
//! agree with, and the framework's own generic instantiations over that
//! type — compiled into a framework rlib that is NOT re-emitted — keep
//! the old layout. The result is silent memory corruption, not a stale
//! render. Rebuild-and-respawn is the only correct answer for those,
//! and [`shape_of`] is how the dev loop tells them apart. The one shape
//! change the web's dev loop lets through is adding items, which
//! [`crate::additive`] decides.
//!
//! # What "blanked" means
//!
//! Every function body in the file — free functions, methods, trait
//! default bodies, nested `fn` items, closures' enclosing fns — is
//! replaced by `{}`, save for the `static`s, `thread_local!`s, types and
//! consts it declares (see below). Everything else survives verbatim as tokens:
//! signatures, generics, where clauses, attributes, items, fields,
//! variants, `static` initializers, a `const`'s name and type, `use`
//! statements, macro items at item position. A `const` item's
//! INITIALIZER is blanked too (see below).
//!
//! Tokens rather than text, because whitespace and comments must not
//! decide whether a save is patchable — reformatting a signature is a
//! rebuild either way, but reindenting a function should not be. Text
//! is what [`crate::skeleton_of`] compares, and it is right to: there,
//! the question really is "did any byte outside a site move".
//!
//! # Deliberately conservative edges
//!
//! - A `const` ITEM's initializer is blanked — outside function bodies,
//!   at item level, in an `impl`, as a trait's default — so editing
//!   `const HEADLINE: &str = "…"` keeps the shape. Its name and TYPE stay,
//!   so a type change still rebuilds. That alone would be unsound: a
//!   const's value is copied into every use, and a use in an array
//!   length, a const generic, an enum discriminant, a `static`, a `const
//!   fn` — or, in another crate, anywhere — is not something a patch
//!   re-emits. The decider therefore pairs the shape with
//!   [`crate::const_facts`], which records each blanked value and where
//!   every const is read, and rebuilds when an edited value can reach one
//!   of those places (see `crate::consts` for the rule and why it is by
//!   use rather than by type). Two kinds of const keep their initializer
//!   in the shape: `const _` (it exists for what it does — an assertion,
//!   a registration — not to be read), and one whose initializer declares
//!   items (`= { static S: … ; &S }`), whose items are shape like any
//!   other.
//! - A `static` / `thread_local!` is NOT blanked — at item level or
//!   inside a function body — and an edit to one rebuilds. A patch never
//!   re-initializes a static's storage: it binds the patch's statics to
//!   the running program's by symbol name
//!   (`build_runtime_server::hotpatch::statics`), so patched code keeps
//!   reading the OLD value, and a changed type would read the old storage
//!   as the new type. A blanked body therefore keeps the statics it
//!   declares, in order, and only those; adding, removing or reordering
//!   one rebuilds too, since a static's symbol counts its same-named
//!   siblings. `static mut` is no different.
//! - A TYPE declared inside a function body is not blanked, nor is a
//!   `const` declared there, value included. Code of the edited crate is
//!   re-emitted with the new layout, but values of the old one outlive the
//!   patch, and they are found again by `TypeId`: a carried `signal()`, a
//!   context value, a prop handle in a world the rebuild keeps. rustc
//!   builds a struct's or enum's `TypeId` from its path and its field and
//!   variant NAMES, so `struct Row { v: u32 }` edited to
//!   `struct Row { v: f32 }` still answers to the old value, and patched
//!   code would read a `u32`'s bytes as an `f32` (or a `String`'s as a
//!   `Vec<u32>`'s). A local const is kept because it can size such a type's
//!   array. In a body that declares a type, so are the other things its
//!   field types can resolve through: a `use`, and the associated types and
//!   consts of a local `impl` or `trait`.
//!
//!   One hole is left: a type that a MACRO in a body expands to is not
//!   visible here (LumiTask #4039). The macro's arguments are body
//!   tokens, and keeping them would make every `ui!` edit a rebuild. For
//!   those, `runtime-world` still checks a carried value's size and
//!   alignment, and keeps each compile's prop values apart.
//! - A doc comment on a function is an attribute, so editing one
//!   rebuilds. Conservative, and it matches what the overlay tier does
//!   with the same edit today.
//! - A macro invocation in item position is opaque to `syn`, so any edit
//!   inside one changes the shape and rebuilds. Correct in general: it
//!   can expand to items.
//!
//! # The one macro whose values are blanked: `stylesheet!`
//!
//! `stylesheet!` expands to items — a builder struct, one enum per
//! `variant` axis, a setter per axis and per `override`, a
//! `<name>_style()` fn — but every item is derived from the sheet's
//! SIGNATURE: its name and vocabulary type, its axes and their arm names
//! and `#[default]` markers, its `override` names and types, its
//! `state` / `breakpoint` / `container` / `compound` keys, and its
//! `transitions` block. The rule VALUES land only inside the
//! `<name>_style()` body (a `StyleRules { … }` literal) and in string
//! literals inside the builder's methods (the premint class name, which
//! hashes the whole invocation). So a value edit is a body edit, and
//! [`blank_stylesheet_values`] blanks exactly that: the contents of every
//! rules block, which is always the brace group right after a
//! parenthesized binding (`base(t) { … }`, `small(t) { … }`,
//! `state hovered(t) { … }`), and the `transitions { … }` block, whose
//! entries become `*_transition` VALUES in the base `StyleRules` literal
//! (`emit_rules_struct_with_transitions`) with no type, setter or enum per
//! entry — so a changed duration or easing, or an added or removed entry,
//! is a body edit too. Other structural braces follow an identifier or `>`
//! and are kept, as are the keys in parentheses: which state or
//! breakpoint, a container's threshold, a compound's axis/value pairs.
//!
//! A premint session bakes that class-name hash into a stylesheet built
//! at session start, so there a value edit must still rebuild; see
//! [`stylesheet_tokens`], which the decider compares when premint is on.

use quote::ToTokens;
use syn::visit_mut::VisitMut;

/// The file with every function body blanked, as token text.
///
/// `None` when the file does not parse — the caller must treat that as
/// "cannot decide", which means rebuild.
pub fn shape_of(text: &str) -> Option<String> {
    let mut file: syn::File = syn::parse_file(text).ok()?;
    BlankBodies.visit_file_mut(&mut file);
    Some(file.to_token_stream().to_string())
}

pub(crate) struct BlankBodies;

/// Every `stylesheet!` invocation in item position, as token text,
/// values included. `None` when the file does not parse.
///
/// What a PREMINT session compares: there the class names the page uses
/// were generated from these tokens at session start, so any change to
/// them, a value included, has to rebuild.
pub fn stylesheet_tokens(text: &str) -> Option<String> {
    let file: syn::File = syn::parse_file(text).ok()?;
    let mut out = String::new();
    for item in &file.items {
        if let syn::Item::Macro(m) = item {
            if is_stylesheet(&m.mac) {
                out.push_str(&m.mac.tokens.to_string());
                out.push('\n');
            }
        }
    }
    Some(out)
}

pub(crate) fn is_stylesheet(mac: &syn::Macro) -> bool {
    mac.path.segments.last().is_some_and(|s| s.ident == "stylesheet")
}

/// Empty the contents of every rules block in a `stylesheet!` body,
/// keeping everything else. See the module docs for why a rules block
/// is exactly "a brace group right after a parenthesized group".
fn blank_stylesheet_values(tokens: proc_macro2::TokenStream) -> proc_macro2::TokenStream {
    use proc_macro2::{Delimiter, Group, TokenTree};
    let mut out: Vec<TokenTree> = Vec::new();
    for tt in tokens {
        let after_parens = matches!(
            out.last(),
            Some(TokenTree::Group(g)) if g.delimiter() == Delimiter::Parenthesis
        ) || matches!(out.last(), Some(TokenTree::Ident(i)) if i == "transitions");
        match tt {
            TokenTree::Group(g) if g.delimiter() == Delimiter::Brace && after_parens => {
                out.push(TokenTree::Group(Group::new(
                    Delimiter::Brace,
                    proc_macro2::TokenStream::new(),
                )));
            }
            TokenTree::Group(g) if g.delimiter() == Delimiter::Brace => {
                // A structural block — the sheet body, a `variant` axis:
                // keep it, and look inside for the rules blocks it holds.
                let mut inner = Group::new(Delimiter::Brace, blank_stylesheet_values(g.stream()));
                inner.set_span(g.span());
                out.push(TokenTree::Group(inner));
            }
            other => out.push(other),
        }
    }
    out.into_iter().collect()
}

impl VisitMut for BlankBodies {
    fn visit_item_const_mut(&mut self, c: &mut syn::ItemConst) {
        if crate::consts::blanks_value(&c.ident, &c.expr) {
            *c.expr = blank_value();
        }
    }

    fn visit_impl_item_const_mut(&mut self, c: &mut syn::ImplItemConst) {
        if crate::consts::blanks_value(&c.ident, &c.expr) {
            c.expr = blank_value();
        }
    }

    fn visit_trait_item_const_mut(&mut self, c: &mut syn::TraitItemConst) {
        if let Some((_, expr)) = &mut c.default {
            if crate::consts::blanks_value(&c.ident, expr) {
                *expr = blank_value();
            }
        }
    }

    fn visit_item_macro_mut(&mut self, m: &mut syn::ItemMacro) {
        if is_stylesheet(&m.mac) {
            m.mac.tokens = blank_stylesheet_values(std::mem::take(&mut m.mac.tokens));
        }
    }

    fn visit_item_fn_mut(&mut self, f: &mut syn::ItemFn) {
        // Signature and attributes first: a nested `fn` inside the body
        // is about to be discarded with it, and a generic parameter's
        // default could itself contain a block.
        self.visit_signature_mut(&mut f.sig);
        *f.block = kept_items(&f.block);
    }

    fn visit_impl_item_fn_mut(&mut self, f: &mut syn::ImplItemFn) {
        self.visit_signature_mut(&mut f.sig);
        f.block = kept_items(&f.block);
    }

    fn visit_trait_item_fn_mut(&mut self, f: &mut syn::TraitItemFn) {
        self.visit_signature_mut(&mut f.sig);
        if let Some(block) = &f.default {
            f.default = Some(kept_items(block));
        }
    }
}

/// What a blanked body keeps, in source order and at any depth (nested
/// blocks, closures, nested `fn`s): every `static` and `thread_local!`,
/// every type and every `const`. The rest of the body goes.
///
/// A patch binds the statics it defines to the running program's by
/// symbol name (`build_runtime_server::hotpatch::statics`), and a static
/// declared in a body is one of them. Its type and initializer must
/// therefore still be the program's: a new type over the old storage is
/// memory corruption, and a new initializer is never run (the storage
/// already holds the old value).
///
/// A type declared in a body must keep its layout for the reason the
/// module docs give: values of it made before the patch are found again by
/// a `TypeId` that does not cover the types of its fields.
///
/// Keeping the declarations in the shape makes editing, adding, removing
/// or reordering one a rebuild, while every other statement of the body
/// stays a hot patch.
fn kept_items(block: &syn::Block) -> syn::Block {
    #[derive(Default)]
    struct Collect {
        /// Each kept item, and whether it matters only to a body that
        /// declares a type.
        items: Vec<(syn::Stmt, bool)>,
        declares_type: bool,
    }
    impl Collect {
        fn keep(&mut self, item: syn::Item) {
            self.items.push((syn::Stmt::Item(item), false));
        }
        fn keep_type(&mut self, item: syn::Item) {
            self.declares_type = true;
            self.keep(item);
        }
        fn keep_for_types(&mut self, item: syn::Item) {
            self.items.push((syn::Stmt::Item(item), true));
        }
    }
    impl<'ast> syn::visit::Visit<'ast> for Collect {
        fn visit_item_static(&mut self, s: &'ast syn::ItemStatic) {
            self.keep(syn::Item::Static(s.clone()));
        }
        fn visit_item_struct(&mut self, s: &'ast syn::ItemStruct) {
            self.keep_type(syn::Item::Struct(s.clone()));
        }
        fn visit_item_enum(&mut self, e: &'ast syn::ItemEnum) {
            self.keep_type(syn::Item::Enum(e.clone()));
        }
        fn visit_item_union(&mut self, u: &'ast syn::ItemUnion) {
            self.keep_type(syn::Item::Union(u.clone()));
        }
        fn visit_item_type(&mut self, t: &'ast syn::ItemType) {
            self.keep_type(syn::Item::Type(t.clone()));
        }
        // Whole, unlike an item-level const: `const_facts` records no value
        // for a const declared in a body, so nothing else would see it move.
        fn visit_item_const(&mut self, c: &'ast syn::ItemConst) {
            self.keep(syn::Item::Const(c.clone()));
        }
        fn visit_item_use(&mut self, u: &'ast syn::ItemUse) {
            self.keep_for_types(syn::Item::Use(u.clone()));
        }
        fn visit_item_impl(&mut self, i: &'ast syn::ItemImpl) {
            let mut assoc = i.clone();
            assoc.items.retain(|it| matches!(it, syn::ImplItem::Type(_) | syn::ImplItem::Const(_)));
            if !assoc.items.is_empty() {
                self.keep_for_types(syn::Item::Impl(assoc));
            }
            // Its methods may declare statics and types of their own.
            syn::visit::visit_item_impl(self, i);
        }
        fn visit_item_trait(&mut self, t: &'ast syn::ItemTrait) {
            let mut assoc = t.clone();
            assoc.items.retain(|it| matches!(it, syn::TraitItem::Type(_) | syn::TraitItem::Const(_)));
            if !assoc.items.is_empty() {
                self.keep_for_types(syn::Item::Trait(assoc));
            }
            syn::visit::visit_item_trait(self, t);
        }
        fn visit_macro(&mut self, m: &'ast syn::Macro) {
            if m.path.segments.last().is_some_and(|s| s.ident == "thread_local") {
                self.keep(syn::Item::Macro(syn::ItemMacro {
                    attrs: Vec::new(),
                    ident: None,
                    mac: m.clone(),
                    semi_token: None,
                }));
            }
        }
    }
    let mut collect = Collect::default();
    syn::visit::visit_block(&mut collect, block);
    let Collect { items, declares_type } = collect;
    let stmts = items.into_iter().filter(|(_, for_types)| declares_type || !for_types).map(|(stmt, _)| stmt).collect();
    syn::Block { brace_token: Default::default(), stmts }
}

/// What a blanked const initializer becomes: nothing, so the shape
/// reads `const NAME: Type = ;` — never valid Rust, and never compared
/// to anything but another shape.
fn blank_value() -> syn::Expr {
    syn::Expr::Verbatim(proc_macro2::TokenStream::new())
}


#[cfg(test)]
mod tests {
    use super::*;

    fn same(a: &str, b: &str) -> bool {
        shape_of(a).unwrap() == shape_of(b).unwrap()
    }

    const BASE: &str = r#"
        use runtime_core::{component, signal, ui, Element};

        #[component]
        fn Badge(label: String, count: i32) -> Element {
            let doubled = count * 2;
            ui! { view { text { "{label} {doubled}" } } }
        }

        pub struct Config { pub retries: u32 }

        pub static LIMIT: u32 = 10;

        pub fn app() -> Element {
            let n = signal(0i32);
            ui! { view { Badge(label = "x".into(), count = 1) } }
        }
    "#;

    // ---------------------------------------------------------------
    // Body-only edits: the shape holds, so the save is hot-patchable.
    // ---------------------------------------------------------------

    #[test]
    fn changing_an_expression_keeps_the_shape() {
        assert!(same(BASE, &BASE.replace("count * 2", "count * 3")));
    }

    #[test]
    fn adding_a_statement_keeps_the_shape() {
        let edited = BASE.replace(
            "let doubled = count * 2;",
            "let tripled = count * 3; let doubled = tripled - count;",
        );
        assert!(same(BASE, &edited));
    }

    /// The dangerous one the decision table names: a new `signal()`
    /// changes what state the component owns, but NOT what the rest of
    /// the process believes about its layout. It is body-only, so it
    /// patches; keeping its state across the patch is the slot
    /// registry's problem, not this one's.
    #[test]
    fn adding_a_signal_call_keeps_the_shape() {
        let edited = BASE.replace(
            "let n = signal(0i32);",
            "let n = signal(0i32); let m = signal(String::new());",
        );
        assert!(same(BASE, &edited));
    }

    #[test]
    fn changing_a_closures_captures_keeps_the_shape() {
        let edited = BASE.replace(
            "let n = signal(0i32);",
            "let n = signal(0i32); let f = move || n.get() + 1; let _ = f();",
        );
        assert!(same(BASE, &edited));
    }

    #[test]
    fn reindenting_a_body_keeps_the_shape() {
        let edited = BASE.replace(
            "            let doubled = count * 2;",
            "let doubled  =  count*2;",
        );
        assert!(same(BASE, &edited));
    }

    /// A free fn edited next to the components that call it. Body-only,
    /// so it patches — and it reaches the running app through those
    /// components, since the whole crate is re-emitted into one patch
    /// dylib and the patched `__*_hot_impl` calls the dylib's copy.
    #[test]
    fn editing_a_free_fn_body_keeps_the_shape() {
        let src = format!("{BASE}\n fn helper(n: u32) -> u32 {{ n + 1 }}");
        let edited = src.replace("n + 1", "n + 2");
        assert!(same(&src, &edited));
    }

    // ---------------------------------------------------------------
    // Shape edits: the process and the patch would disagree about
    // layout, so these must reach rebuild-and-respawn.
    // ---------------------------------------------------------------

    #[test]
    fn changing_a_prop_type_changes_the_shape() {
        assert!(!same(BASE, &BASE.replace("count: i32", "count: u64")));
    }

    #[test]
    fn adding_a_prop_changes_the_shape() {
        assert!(!same(BASE, &BASE.replace("count: i32)", "count: i32, tone: Tone)")));
    }

    #[test]
    fn adding_a_struct_field_changes_the_shape() {
        assert!(!same(BASE, &BASE.replace("pub retries: u32", "pub retries: u32, pub tries: u8")));
    }

    #[test]
    fn changing_a_static_initializer_changes_the_shape() {
        assert!(!same(BASE, &BASE.replace("LIMIT: u32 = 10", "LIMIT: u32 = 20")));
    }

    /// A static inside a body is bound to the running program's by name,
    /// so its declaration is shape like an item-level one: a new type
    /// would read the old storage as the new type.
    #[test]
    fn regression_a_static_inside_a_body_is_shape() {
        let src = format!(
            "{BASE}\n fn visits() -> u32 {{ let x = 1; {{ static VISITS: AtomicU32 = AtomicU32::new(0); }} \
             let f = || {{ thread_local! {{ static T: Cell<u8> = Cell::new(0); }} }}; x }}"
        );
        // Every other statement of that body is still body.
        assert!(same(&src, &src.replace("let x = 1;", "let x = 2; let y = 3;")));
        assert!(!same(&src, &src.replace("AtomicU32::new(0)", "AtomicU32::new(5)")));
        assert!(!same(&src, &src.replace("VISITS: AtomicU32 = AtomicU32", "VISITS: AtomicU64 = AtomicU64")));
        assert!(!same(&src, &src.replace("Cell<u8> = Cell::new(0)", "Cell<u16> = Cell::new(0)")));
        assert!(!same(&src, &src.replace("let x = 1;", "let x = 1; static NEW: u8 = 0;")));
    }

    /// A type declared in a body is a layout like any other, and one a
    /// patch must not change: `TypeId` does not cover the types of a
    /// struct's fields, so a value made before the patch is found again and
    /// read at the new layout. Everything that finds a value by `TypeId`
    /// relies on this rule: the values `runtime_world::hot_state` carries
    /// (`signal(Form { .. })` below), the prop handles of a kept world, and
    /// context (`provide(Density { .. })` below, read by a patched
    /// `inject::<Density>()`), which has no layout check of its own.
    #[test]
    fn regression_a_type_declared_inside_a_body_is_shape_3990() {
        let src = format!(
            "{BASE}\n fn form() -> Element {{\n\
               use crate::units::Px as Unit;\n\
               const SLOTS: usize = 4;\n\
               type Amount = u32;\n\
               struct Inner {{ on: bool }}\n\
               #[derive(PartialEq)] struct Form {{ width: u32, slots: [u8; SLOTS], total: Amount, inner: Inner }}\n\
               enum Step {{ First(u8), Done }}\n\
               union Bits {{ i: u32, f: f32 }}\n\
               impl Units for Form {{ type Out = u8; fn get(&self) -> u8 {{ 1 }} }}\n\
               let f = || {{ struct Density {{ row: f32 }} provide(Density {{ row: 1.0 }}); }};\n\
               let s = signal(Form::new());\n\
               text(\"form\") }}"
        );
        // Body edits still patch, in the very function that declares them.
        for (from, to) in [
            ("text(\"form\")", "text(\"a form\")"),
            ("let s = signal(Form::new());", "let s = signal(Form::new()); let n = s.get();"),
            ("Density { row: 1.0 }", "Density { row: 2.0 }"),
            ("-> u8 { 1 }", "-> u8 { 2 }"),
        ] {
            let edited = src.replace(from, to);
            assert_ne!(src, edited, "fixture did not contain {from}");
            assert!(same(&src, &edited), "{from} -> {to} should be body-only");
        }
        // An edit that can move a layout rebuilds.
        for (from, to) in [
            ("width: u32", "width: f32"),
            ("struct Inner { on: bool }", "struct Inner { on: String }"),
            ("First(u8)", "First(String)"),
            ("union Bits { i: u32", "union Bits { i: u64"),
            ("type Amount = u32", "type Amount = f32"),
            ("SLOTS: usize = 4", "SLOTS: usize = 8"),
            ("struct Density { row: f32 }", "struct Density { row: u32 }"),
            ("units::Px as Unit", "units::Dp as Unit"),
            ("type Out = u8", "type Out = u16"),
            ("enum Step { First(u8), Done }", ""),
        ] {
            let edited = src.replace(from, to);
            assert_ne!(src, edited, "fixture did not contain {from}");
            assert!(!same(&src, &edited), "{from} -> {to} should rebuild");
        }
    }

    /// Without a type in the body there is no layout a `use` could move,
    /// so adding one while editing the body stays a hot patch.
    #[test]
    fn a_use_inside_a_body_that_declares_no_type_is_body() {
        let edited = BASE.replace("let doubled = count * 2;", "use crate::math::twice; let doubled = twice(count);");
        assert!(same(BASE, &edited));
    }

    /// An item-level const sizing a body's type is `const_facts`' half: the
    /// value is blanked here and recorded there as read by a layout.
    #[test]
    fn an_item_const_sizing_a_bodys_type_is_a_compile_time_read() {
        let facts = crate::const_facts("const N: usize = 4; fn f() { struct S { a: [u8; N] } }").unwrap();
        assert!(facts.compile_time.contains("N"));
    }

    /// A `static mut` too: same storage problem, and more of it.
    #[test]
    fn changing_a_static_mut_initializer_changes_the_shape() {
        let src = format!("{BASE}\n pub static mut HITS: u32 = 0;");
        assert!(!same(&src, &src.replace("HITS: u32 = 0", "HITS: u32 = 1")));
    }

    /// The shape lets go of a const's VALUE — whether that value may be
    /// patched is `const_facts`' question, not this one's.
    #[test]
    fn changing_a_const_value_keeps_the_shape() {
        let src = format!(
            "{BASE}\n const HEADLINE: &str = \"v1\";\n impl Config {{ const LABEL: &str = \"a\"; }}\n              trait Named {{ const NAME: &str = \"n\"; }}\n mod inner {{ pub const N: usize = 3; }}"
        );
        for (from, to) in [
            ("\"v1\"", "\"v2\""),
            ("\"a\"", "\"b\""),
            ("\"n\"", "concat!(\"n\", \"m\")"),
            ("N: usize = 3", "N: usize = 4"),
        ] {
            let edited = src.replace(from, to);
            assert_ne!(src, edited, "fixture did not contain {from}");
            assert!(same(&src, &edited), "{from} -> {to} should keep the shape");
        }
    }

    #[test]
    fn changing_a_const_type_or_name_changes_the_shape() {
        let src = format!("{BASE}\n const HEADLINE: &str = \"v1\";");
        assert!(!same(&src, &src.replace("HEADLINE: &str", "HEADLINE: &'static str")));
        assert!(!same(&src, &src.replace("HEADLINE:", "TITLE:")));
        assert!(!same(&src, &format!("{src}\n const MORE: u8 = 1;")));
    }

    /// `const _` exists for what it does, and a const whose initializer
    /// declares items carries those items: both stay shape.
    #[test]
    fn underscore_consts_and_item_declaring_initializers_stay_shape() {
        let src = format!("{BASE}\n const _: () = assert!(1 > 0);");
        assert!(!same(&src, &src.replace("1 > 0", "2 > 0")));
        let src = format!("{BASE}\n const R: &u8 = {{ static S: u8 = 1; &S }};");
        assert!(!same(&src, &src.replace("u8 = 1", "u8 = 2")));
    }

    #[test]
    fn adding_an_item_changes_the_shape() {
        assert!(!same(BASE, &format!("{BASE}\n pub enum Tone {{ Warm }}")));
    }

    #[test]
    fn changing_an_attribute_changes_the_shape() {
        assert!(!same(BASE, &BASE.replace("#[component]", "#[component(children)]")));
    }

    #[test]
    fn renaming_a_component_changes_the_shape() {
        assert!(!same(BASE, &BASE.replace("fn Badge", "fn Chip")));
    }

    #[test]
    fn changing_a_return_type_changes_the_shape() {
        assert!(!same(BASE, &BASE.replace("fn app() -> Element", "fn app() -> Option<Element>")));
    }

    /// `syn` cannot see inside a macro, so an item-position macro's
    /// tokens are part of the shape — any macro but `stylesheet!`, whose
    /// values are known to land only in function bodies.
    #[test]
    fn editing_an_unknown_item_position_macro_changes_the_shape() {
        let src = format!("{BASE}\n widgets! {{ card {{ padding: 8 }} }}");
        let edited = src.replace("padding: 8", "padding: 12");
        assert!(!same(&src, &edited));
    }

    const SHEET: &str = r#"
        stylesheet! {
            pub Banner<IdeaThemeRef> {
                base(t) {
                    padding: 8,
                    background: t.color.surface(),
                }
                variant tone {
                    #[default]
                    calm(t) { border_color: t.color.border() }
                    loud(_t) { border_width: 2 }
                }
                state hovered(t) { background: t.color.hover() }
                breakpoint md(_t) { padding: 16 }
                override width: f32
                transitions { background: 150ms ease_out }
            }
        }
    "#;

    /// The point of the stylesheet blanking: a VALUE edit — a number, a
    /// token path, an added rule, a transition's duration or easing, an
    /// added or removed transition — is body-only, so it can be a hot
    /// patch instead of a rebuild. (Regression: transitions were first
    /// kept as shape, so a transition tweak still rebuilt.)
    #[test]
    fn a_stylesheet_value_edit_is_body_only() {
        let src = format!("{BASE}\n{SHEET}");
        for (from, to) in [
            ("padding: 8,", "padding: 12,"),
            ("t.color.surface()", "t.color.accent()"),
            ("border_width: 2", "border_width: 3, opacity: 0.5"),
            ("breakpoint md(_t) { padding: 16 }", "breakpoint md(_t) { padding: 24 }"),
            ("state hovered(t) { background: t.color.hover() }", "state hovered(t) { }"),
            // Transitions are values folded into the base rules.
            ("background: 150ms ease_out", "background: 600ms ease_out"),
            ("background: 150ms ease_out", "background: 150ms ease_in"),
            (
                "transitions { background: 150ms ease_out }",
                "transitions { background: 150ms ease_out padding: 200ms linear }",
            ),
            ("transitions { background: 150ms ease_out }", "transitions { }"),
        ] {
            let edited = src.replace(from, to);
            assert_ne!(src, edited, "fixture did not contain {from}");
            assert!(same(&src, &edited), "{from} -> {to} should be body-only");
        }
    }

    /// Everything the generated ITEMS are derived from stays shape. A
    /// renamed arm is a renamed enum variant; a moved `#[default]` is a
    /// different `Default` impl; a new override is a new setter.
    #[test]
    fn a_stylesheet_signature_edit_changes_the_shape() {
        let src = format!("{BASE}\n{SHEET}");
        for (from, to) in [
            ("loud(_t)", "shouty(_t)"),
            ("variant tone", "variant mood"),
            ("#[default]\n                    calm", "calm"),
            ("override width: f32", "override width: f64"),
            ("pub Banner<", "pub Ribbon<"),
            ("state hovered(t)", "state pressed(t)"),
            ("breakpoint md(_t)", "breakpoint lg(_t)"),
        ] {
            let edited = src.replace(from, to);
            assert_ne!(src, edited, "fixture did not contain {from}");
            assert!(!same(&src, &edited), "{from} -> {to} must rebuild");
        }
    }

    /// A premint session compares the raw invocation, values and all.
    #[test]
    fn stylesheet_tokens_see_a_value_edit() {
        let src = format!("{BASE}\n{SHEET}");
        let edited = src.replace("padding: 8,", "padding: 12,");
        assert_ne!(stylesheet_tokens(&src), stylesheet_tokens(&edited));
        assert_eq!(stylesheet_tokens(&src), stylesheet_tokens(&src.replace("fn app", "fn app ")));
    }

    // ---------------------------------------------------------------

    #[test]
    fn a_file_that_does_not_parse_has_no_shape() {
        assert!(shape_of("fn broken( {").is_none());
    }

    #[test]
    fn impl_and_trait_bodies_are_blanked_too() {
        let src = "trait T { fn d(&self) -> u8 { 1 } } struct S; impl S { fn m(&self) -> u8 { 2 } }";
        let edited = "trait T { fn d(&self) -> u8 { 9 } } struct S; impl S { fn m(&self) -> u8 { 8 } }";
        assert!(same(src, edited));
        // …but their signatures are not.
        assert!(!same(src, "trait T { fn d(&self) -> u16 { 1 } } struct S; impl S { fn m(&self) -> u8 { 2 } }"));
    }
}
