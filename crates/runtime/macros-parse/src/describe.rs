//! Parsed tree → [`Descriptor`].
//!
//! This is the build-time half of the overlay: the CLI hands it a `ui!`
//! body from a source file and gets back the data a differ compares.
//! The same function is NOT run by the proc macro — the macro emits only
//! tags — but it walks the tree in the same order the macro numbers it,
//! and it checks that at every node (see [`crate::number::check_stamp`]).
//!
//! # What ends up in the descriptor
//!
//! | source | node |
//! |---|---|
//! | a primitive tag | [`Node::Prim`], `kind` = its canonical snake_case name |
//! | a `#[component]` tag | [`Node::Component`], `path` = the tag as written |
//! | either of those with a trailing `.method(…)` chain | the same node, with the chain's text as its [`CHAIN_PROP`] |
//! | `if` / `match` / `for` | [`Node::Opaque`], `expr` = the condition / the scrutinee and arm heads / the iterable, pattern and chain |
//! | a bare Rust expression child | [`Node::Opaque`], `expr` = the expression |
//!
//! A prop's value is descriptor DATA when [`classify_static`] says so,
//! a [`PropValue::Slot`] when the split pass hoisted it to a `Prelude`
//! local (the local's name carries the index), and otherwise the
//! expression's squashed source text as a [`LiteralValue::Path`].
//!
//! That last case — a closure, a macro, a reactive-call shape, anything
//! the split pass leaves in place — is deliberate. Such a value is code
//! and can never be patched. Recording its TEXT still lets a differ see
//! that it changed, which is the difference between "rebuild needed" and
//! "silently served a stale tree".
//!
//! That is the rule for every piece of a site: each token of its body
//! must reach the descriptor, as data or as text. The dev loop reads "two
//! equal descriptors" as "this save changed nothing", so a piece left out
//! is an edit that never reaches the screen. (The dev loop also checks
//! [`crate::Site::code`] as a backstop.)

use std::collections::BTreeMap;

use proc_macro2::TokenStream;
use quote::ToTokens;
use runtime_template::{
    Descriptor, LiteralValue, Node, PropEntry, PropValue, SiteId, SlotInfo, SlotSig,
    WrappedLiteral, CHAIN_PROP,
};

use crate::ast::{MatchArm, Prop, Ui, UiNode};
use crate::number::{check_stamp, number_elements, StampMismatch};
use crate::primitives::canonical_primitive;
use crate::split::{
    children_kind, classify_static, reset_slot_counter, slot_index_of, split, wrapped_literal,
    ChildrenKind, Scope, StaticValue,
};

/// Describe one `ui!` site.
///
/// `ui` is numbered in place first, so the stamps the descriptor is
/// checked against are the same ones an expansion of these tokens would
/// tag with.
pub fn describe(site: SiteId, ui: &mut Ui) -> Result<Descriptor, StampMismatch> {
    let numbering = number_elements(&mut ui.elements);
    reset_slot_counter();

    let mut b = Builder {
        nodes: vec![None; numbering.count as usize],
        slots: BTreeMap::new(),
        counter: 0,
    };
    let roots = b.scope(&ui.elements)?;

    let slot_count = b.slots.keys().next_back().map_or(0, |k| k + 1);
    let slots: Vec<SlotInfo> = (0..slot_count)
        .map(|i| {
            b.slots.remove(&i).unwrap_or(SlotInfo {
                name: None,
                role: "unused".into(),
                kind: "unused".into(),
                code: "".into(),
                literal: None,
            })
        })
        .collect();

    Ok(Descriptor {
        site,
        slots: SlotSig { slots: slots.into() },
        // A node left `None` would be a walk bug; there is no such path
        // (every index the counter hands out is filled by the same
        // iteration), and an `Opaque` is the safe filling if one ever
        // appears.
        nodes: b
            .nodes
            .into_iter()
            .map(|n| n.unwrap_or(Node::Opaque { expr: None, children: [].as_slice().into() }))
            .collect::<Vec<_>>()
            .into(),
        roots: roots.into(),
    })
}

struct Builder {
    nodes: Vec<Option<Node>>,
    slots: BTreeMap<usize, SlotInfo>,
    counter: u32,
}

impl Builder {
    /// Describe one template SCOPE: split it, record its slots, then
    /// walk the rewritten nodes.
    ///
    /// Splitting per scope rather than once is not an optimization — a
    /// scope is a Rust scope, and the split pass's whole job is deciding
    /// what gets hoisted to the head of one. The emission splits the
    /// same scopes at the same boundaries (`children_kind` decides
    /// them), which is why both sides see the same `Prelude` locals.
    fn scope(&mut self, nodes: &[UiNode]) -> Result<Vec<u32>, StampMismatch> {
        let scope: Scope = split(nodes);
        for slot in &scope.slots {
            // The code, so a differ can see it move; and, for a string
            // literal in a conversion wrapper, the literal and the
            // wrapper, so an edit to the literal alone is still data.
            let literal = syn::parse2::<syn::Expr>(slot.expr.clone())
                .ok()
                .and_then(|e| wrapped_literal(&e))
                .map(|(wrapper, value)| WrappedLiteral {
                    wrapper: wrapper.into(),
                    value: LiteralValue::Str(value.into()),
                });
            self.slots.insert(
                slot.index,
                SlotInfo {
                    name: slot.name.map(Into::into),
                    role: slot.role.as_str().into(),
                    kind: slot.kind.into(),
                    code: squash(&slot.expr).into(),
                    literal,
                },
            );
        }
        self.nodes_in_scope(&scope.nodes)
    }

    fn nodes_in_scope(&mut self, nodes: &[UiNode]) -> Result<Vec<u32>, StampMismatch> {
        let mut out = Vec::with_capacity(nodes.len());
        for node in nodes {
            out.push(self.node(node)?);
        }
        Ok(out)
    }

    fn node(&mut self, node: &UiNode) -> Result<u32, StampMismatch> {
        let index = self.counter;
        self.counter += 1;
        check_stamp(node, index)?;

        let described = match node {
            UiNode::Component { name, props, children, chain, .. } => {
                let name_str = name.to_string();
                let canonical = canonical_primitive(&name_str);
                let children = self.component_children(canonical, children)?;
                let entries = prop_entries(props, canonical, node);
                match canonical {
                    Some(kind) => Node::Prim {
                        kind: kind.into(),
                        props: self.with_chain(entries, chain, true).into(),
                        children: children.into(),
                    },
                    None => {
                        let entries = self.with_chain(entries, chain, false);
                        let dynamic: Vec<runtime_template::Text> = entries
                            .iter()
                            .filter(|e| e.name != CHAIN_PROP && !is_data(&e.value))
                            .map(|e| e.name.clone())
                            .collect();
                        Node::Component {
                            path: name_str.into(),
                            props: entries.into(),
                            children: children.into(),
                            dynamic: dynamic.into(),
                        }
                    }
                }
            }
            UiNode::For { pat, iter, body, chain, .. } => {
                // The `key` is a slot, so its text is already recorded.
                let children = self.scope(body)?;
                let expr = format!("{}in{}{}", squash(pat), squash(iter), chain_text(chain));
                Node::Opaque { expr: Some(expr.into()), children: children.into() }
            }
            UiNode::If { cond, then_body, else_body } => {
                let mut children = self.scope(then_body)?;
                let mut expr = squash(cond);
                if let Some(other) = else_body {
                    // Where the flat child list divides: a child moved
                    // from one branch to the other changes nothing else.
                    expr.push_str(&format!("{{{}}}else", children.len()));
                    children.extend(self.scope(other)?);
                }
                Node::Opaque { expr: Some(expr.into()), children: children.into() }
            }
            UiNode::Match { scrutinee, arms } => {
                let mut children = Vec::new();
                let mut expr = squash(scrutinee);
                for MatchArm { pat, guard, body } in arms {
                    let body = self.scope(body)?;
                    expr.push_str(&format!("|{}", squash(pat)));
                    if let Some(guard) = guard {
                        expr.push_str(&format!(" if {}", squash(guard)));
                    }
                    expr.push_str(&format!("=>{}", body.len()));
                    children.extend(body);
                }
                Node::Opaque { expr: Some(expr.into()), children: children.into() }
            }
            UiNode::Expr(e) => {
                Node::Opaque { expr: Some(squash(e).into()), children: [].as_slice().into() }
            }
            // Its name and patterns are compiled code. As an `Opaque` it
            // can't be added, removed, renamed or reordered by a patch;
            // the nodes inside it are addressed as usual.
            UiNode::Fill { name, args, body } => {
                let children = self.scope(body)?;
                let args: Vec<String> = args.iter().map(|a| squash(a)).collect();
                let expr = format!("slot {name}({})", args.join(","));
                Node::Opaque { expr: Some(expr.into()), children: children.into() }
            }
        };
        self.nodes[index as usize] = Some(described);
        Ok(index)
    }

    /// `entries` plus the node's trailing `.method(…)` chain, recorded as
    /// code under [`CHAIN_PROP`].
    ///
    /// The chain runs on the finished node, inside the node's tag, so the
    /// node is as addressable as one without. What it costs is certainty
    /// about the props: `.a11y_label("b")` overrides `a11y_label = "a"`, and
    /// a live edit to the prop would show a value the source does not. So
    /// the literals stay data only on a primitive whose whole chain hands
    /// out its handle ([`HANDLE_METHODS`]); under any other chain they are
    /// recorded as code, and an edit to one goes to the compiler. A
    /// component's do too: a live edit may rebuild it from its props, and
    /// that rebuild does not run the chain.
    fn with_chain(
        &self,
        mut entries: Vec<PropEntry>,
        chain: &[TokenStream],
        primitive: bool,
    ) -> Vec<PropEntry> {
        if chain.is_empty() {
            return entries;
        }
        if !(primitive && chain.iter().all(only_hands_out_the_handle)) {
            for entry in &mut entries {
                let code = match &entry.value {
                    PropValue::Lit(LiteralValue::Path(_)) => continue,
                    PropValue::Lit(value) => format!("{value:?}"),
                    // A wrapped literal is data too (`SlotInfo::literal`);
                    // any other slot is code already.
                    PropValue::Slot(i) => match self.slots.get(&(*i as usize)) {
                        Some(slot) if slot.literal.is_some() => slot.code.to_string(),
                        _ => continue,
                    },
                };
                entry.value = PropValue::Lit(LiteralValue::Path(code.into()));
            }
        }
        entries.push(PropEntry {
            name: CHAIN_PROP.into(),
            value: PropValue::Lit(LiteralValue::Path(chain_text(chain).into())),
        });
        entries
    }

    /// A component's children, recursed by the SAME rule the split pass
    /// and the emission use: a child list built inline shares its
    /// parent's scope; one built inside a closure is its own.
    fn component_children(
        &mut self,
        canonical: Option<&'static str>,
        children: &Option<Vec<UiNode>>,
    ) -> Result<Vec<u32>, StampMismatch> {
        let Some(kids) = children else { return Ok(Vec::new()) };
        match children_kind(canonical, canonical.is_some()) {
            ChildrenKind::List | ChildrenKind::Ignored => self.nodes_in_scope(kids),
            ChildrenKind::NestedScope => self.scope(kids),
            // `text`'s block is CONTENT, and it is recorded as the
            // node's `content` prop (see `prop_entries`) — not as a
            // child. Recording it both ways would make one edit look
            // like two, and the child copy would be an `Opaque` whose
            // text changed, which a differ reads as "the code changed"
            // and refuses.
            //
            // The nodes are still WALKED, because they still consume
            // indices: the emission numbers them too, and a descriptor
            // that skipped them would address every later node one
            // short.
            ChildrenKind::Content => {
                self.nodes_in_scope(kids)?;
                Ok(Vec::new())
            }
        }
    }
}

/// Builder methods that only hand out the node's handle, on every
/// primitive that has them. None can change a prop the call site wrote.
const HANDLE_METHODS: &[&str] = &["bind", "on_handle", "on_mount"];

/// Whether one `.method(args)` chain entry is a [`HANDLE_METHODS`] call.
fn only_hands_out_the_handle(call: &TokenStream) -> bool {
    call.clone().into_iter().find_map(|tt| match tt {
        proc_macro2::TokenTree::Ident(method) => Some(method),
        _ => None,
    })
    .is_some_and(|method| HANDLE_METHODS.iter().any(|m| method == m))
}

/// A trailing `.method(…)` chain as squashed source text.
fn chain_text(chain: &[TokenStream]) -> String {
    chain.iter().map(squash).collect()
}

fn is_data(value: &PropValue) -> bool {
    matches!(value, PropValue::Lit(v) if !matches!(v, LiteralValue::Path(_)))
}

/// Every prop of a node, plus `text`'s body promoted to a `content`
/// prop.
///
/// `text { "hi" }` and `text(content = "hi")` are the same tree to an
/// author and the same emission; recording them the same way is what
/// lets a differ see an edit to either spelling as one changed prop
/// rather than as a changed child.
///
/// A DYNAMIC body is promoted too, as its source text. That is what
/// makes changing it visible: the differ sees `content` go from one
/// path-shaped value to another and refuses, instead of seeing nothing
/// and shipping a patch that leaves the old closure running.
fn prop_entries(
    props: &[Prop],
    canonical: Option<&'static str>,
    node: &UiNode,
) -> Vec<PropEntry> {
    let mut out: Vec<PropEntry> =
        props.iter().map(|p| PropEntry { name: p.name.to_string().into(), value: value_of(p) }).collect();

    // The body wins over a `content` prop, as it does in `emit_text`.
    if let (Some("text"), UiNode::Component { children: Some(kids), .. }) = (canonical, node) {
        let value = match kids.as_slice() {
            [] => None,
            [UiNode::Expr(e)] => Some(match classify_static(e) {
                Some(v) => lit(v),
                None => LiteralValue::Path(squash(e).into()),
            }),
            // Not a body `text` takes a literal from; its text, so that
            // an edit to any of it is seen.
            many => Some(LiteralValue::Path(
                many.iter()
                    .map(|k| match k {
                        UiNode::Expr(e) => squash(e),
                        _ => String::new(),
                    })
                    .collect::<Vec<_>>()
                    .join(",")
                    .into(),
            )),
        };
        if let Some(value) = value {
            out.retain(|p| p.name != "content");
            out.push(PropEntry { name: "content".into(), value: PropValue::Lit(value) });
        }
    }
    out
}

fn value_of(prop: &Prop) -> PropValue {
    // `on_click = method(sig) => out`: both halves are code.
    if let Some(target) = &prop.arrow_target {
        let text = format!("{}=>{}", squash(&prop.value), squash(target));
        return PropValue::Lit(LiteralValue::Path(text.into()));
    }
    if let Some(index) = slot_index_of(&prop.value) {
        return PropValue::Slot(index as u32);
    }
    match classify_static(&prop.value) {
        Some(v) => PropValue::Lit(lit(v)),
        None => PropValue::Lit(LiteralValue::Path(squash(&prop.value).into())),
    }
}

fn lit(value: StaticValue) -> LiteralValue {
    match value {
        StaticValue::Str(s) => LiteralValue::Str(s.into()),
        StaticValue::Int(i) => LiteralValue::Int(i),
        StaticValue::Float(f) => LiteralValue::Float(f),
        StaticValue::Bool(b) => LiteralValue::Bool(b),
        StaticValue::Path(p) => LiteralValue::Path(p.into()),
    }
}

/// Whitespace-squashed source text of an expression, with every `ui!`
/// body inside it blanked. Squashed so that reformatting alone never
/// reads as a change.
///
/// Blanked because a nested `ui!` is a site of its own, scanned and
/// diffed on its own. Recording it again inside the enclosing site's
/// text made a literal edit in a `content = move || { ui! { … } }`
/// dialog body — the commonest place for one in a real app — a change of
/// the OUTER site's code, which refused the overlay and cost a hot patch
/// (49 s on CrewForge) for what the inner site's own diff would have
/// patched in milliseconds. Everything outside the nested bodies still
/// counts: a changed `let` in the closure is still code.
///
/// Whitespace is dropped BETWEEN tokens, never inside one: a string
/// literal's spaces are its value, and `format!("a b")` becoming
/// `format!("a  b")` is a change.
pub(crate) fn squash(expr: &impl ToTokens) -> String {
    fn push(tokens: TokenStream, out: &mut String) {
        use proc_macro2::{Delimiter, TokenTree};
        for tt in tokens {
            let TokenTree::Group(g) = tt else {
                out.push_str(&tt.to_string());
                continue;
            };
            let (open, close) = match g.delimiter() {
                Delimiter::Parenthesis => ("(", ")"),
                Delimiter::Brace => ("{", "}"),
                Delimiter::Bracket => ("[", "]"),
                Delimiter::None => ("", ""),
            };
            out.push_str(open);
            push(g.stream(), out);
            out.push_str(close);
        }
    }
    let mut out = String::new();
    push(blank_nested_sites(expr.to_token_stream()), &mut out);
    out
}

/// `tokens` with the body of every `ui ! { … }` in it emptied, at any
/// depth.
fn blank_nested_sites(tokens: proc_macro2::TokenStream) -> proc_macro2::TokenStream {
    use proc_macro2::{Group, TokenTree};
    let mut out: Vec<TokenTree> = Vec::new();
    let mut iter = tokens.into_iter().peekable();
    while let Some(tt) = iter.next() {
        match tt {
            TokenTree::Group(g) => {
                let mut blanked = Group::new(g.delimiter(), blank_nested_sites(g.stream()));
                blanked.set_span(g.span());
                out.push(TokenTree::Group(blanked));
            }
            TokenTree::Ident(ref id) if id == "ui" => {
                out.push(tt.clone());
                let bang = matches!(iter.peek(), Some(TokenTree::Punct(p)) if p.as_char() == '!');
                if !bang {
                    continue;
                }
                out.push(iter.next().expect("peeked"));
                if let Some(TokenTree::Group(g)) = iter.peek() {
                    let empty = Group::new(g.delimiter(), proc_macro2::TokenStream::new());
                    let _ = iter.next();
                    out.push(TokenTree::Group(empty));
                }
            }
            other => out.push(other),
        }
    }
    out.into_iter().collect()
}
