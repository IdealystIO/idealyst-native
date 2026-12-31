//! Nodes as elements: instancing, structure, and live patching by id.

use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

use design_model::v3::{Action, Definition, Expr, Node, NodeKind, PropType, StyleBinding};
use runtime_core::{fragment, Element, ReadSignal};
use runtime_vocabulary::robot::with_test_id;
use serde_json::{json, Value as Json};

use super::expr::{self, Ex};
use super::scope::{Anchor, Fill, PropIn, Scope};
use super::value::V;
use super::{native, prims, Compiled, Cx, Def};

/// A node prop's value, parsed once per definition revision.
pub(crate) enum Parsed {
    Expr(Expr),
    Actions(Vec<Action>),
    Style(StyleBinding),
}

/// How to read a prop's JSON.
#[derive(Clone, Copy)]
pub(crate) enum Want {
    Expr,
    Actions,
    Style,
}

impl Def {
    /// Node `id`'s prop `name`, parsed as `want` (cached for the
    /// revision). The check parsed it already, so a failure is a bug.
    pub fn parsed(&self, id: &str, name: &str, json: &Json, want: Want) -> Rc<Parsed> {
        // Two levels, so a hit (every instance after the first) looks up
        // by `&str` with no key to allocate.
        if let Some(p) = self.parsed.borrow().get(id).and_then(|props| props.get(name)) {
            return p.clone();
        }
        let fail = |e: String| -> ! { panic!("node `{id}`: `{name}`: {e}") };
        let p = Rc::new(match want {
            Want::Expr => Parsed::Expr(Expr::parse(json).unwrap_or_else(|e| fail(e))),
            Want::Actions => Parsed::Actions(Action::parse_list(json).unwrap_or_else(|e| fail(e))),
            Want::Style => Parsed::Style(serde_json::from_value(json.clone()).unwrap_or_else(|e| fail(e.to_string()))),
        });
        self.parsed.borrow_mut().entry(id.to_string()).or_default().insert(name.to_string(), p.clone());
        p
    }

    /// Node `id`'s prop `name` as an expression.
    pub fn expr(&self, n: &Node, name: &str) -> Option<Expr> {
        let json = n.props.get(name)?;
        match &*self.parsed(&n.id, name, json, Want::Expr) {
            Parsed::Expr(e) => Some(e.clone()),
            _ => None,
        }
    }
}

/// The root of a still drawing: the root definition with its props at
/// `given` or their defaults.
pub(crate) fn root(cx: &Rc<Cx>, given: Rc<dyn Fn(&str) -> Option<V>>) -> Element {
    let c = cx.compiled();
    let path = c.rev.root.clone();
    let def = c.defs[&path].clone();
    let props = def
        .def
        .props
        .iter()
        .map(|p| {
            let v = given(&p.name).unwrap_or_else(|| default_of(p));
            (p.name.clone(), root_prop(cx, p, Rc::new(move || v.clone()), true))
        })
        .collect();
    let scope = root_scope(cx, &def, &path, props, false);
    one(body(cx, &scope, &def.def.body))
}

/// The root of a live drawing: rebuilt only when the root changes or its
/// prop declarations do; each node below patches itself.
pub(crate) fn live_root(cx: &Rc<Cx>, given: ReadSignal<BTreeMap<String, V>>) -> Element {
    let revision = cx.revision.expect("a live drawing");
    let key_cx = cx.clone();
    let build_cx = cx.clone();
    runtime_scene::dyn_keyed(
        move || {
            revision.get();
            let c = key_cx.compiled();
            let decls = c.defs.get(&c.rev.root).map(|d| serde_json::to_string(&d.def.props).unwrap_or_default());
            let events = key_cx.events.map(|e| e.get()).unwrap_or_default();
            (c.rev.root.clone(), decls, events)
        },
        move |(path, _, _): &(String, Option<String>, BTreeMap<String, bool>)| {
            let Some(def) = build_cx.def(path) else { return fragment(Vec::new()) };
            let props = def
                .def
                .props
                .iter()
                .map(|p| {
                    let name = p.name.clone();
                    let default = default_of(p);
                    let held = runtime_core::memo(move || given.with(|g| g.get(&name).cloned()).unwrap_or_else(|| default.clone()));
                    (p.name.clone(), root_prop(&build_cx, p, Rc::new(move || held.get()), false))
                })
                .collect();
            let scope = root_scope(&build_cx, &def, path, props, true);
            live_list(&build_cx, &scope, |def| Some(&def.body))
        },
    )
}

fn root_prop(cx: &Rc<Cx>, p: &design_model::v3::PropDecl, read: super::scope::Read, constant: bool) -> PropIn {
    match p.ty {
        PropType::Event(_) => PropIn::Event(root_listener(cx, p)),
        PropType::Slot | PropType::Children => PropIn::Slot(None),
        _ => PropIn::Value { read, constant },
    }
}

/// The root's listener for event `p`: a required event always has one, an
/// optional one only when the host binds it ([`super::Host::events`]). It
/// hands the call to the host's `on_emit`.
fn root_listener(cx: &Rc<Cx>, p: &design_model::v3::PropDecl) -> Option<expr::Handler> {
    let bound = !p.optional || cx.events.is_some_and(|e| e.with_untracked(|m| m.get(&p.name) == Some(&true)));
    if !bound {
        return None;
    }
    let (hear, name) = (cx.on_emit.clone(), p.name.clone());
    Some(Rc::new(move |args: &[V]| {
        if let Some(hear) = &hear {
            hear(&name, args)
        }
    }))
}

fn root_scope(cx: &Rc<Cx>, def: &Def, path: &str, props: HashMap<String, PropIn>, patch: bool) -> Scope {
    *cx.builds.borrow_mut().entry(path.to_string()).or_default() += 1;
    Scope {
        path: path.into(),
        props: Rc::new(props),
        items: HashMap::new(),
        restyle: Rc::default(),
        anchors: Rc::new(anchors(def)),
        prefix: "".into(),
        depth: 0,
        patch,
    }
}

/// A prop's default: its literal, or unset.
fn default_of(p: &design_model::v3::PropDecl) -> V {
    p.default.as_ref().map(V::of).unwrap_or(V::Unset)
}

/// A fresh ref for every node an overlay of `def` opens against.
fn anchors(def: &Def) -> HashMap<String, Anchor> {
    def.anchors
        .iter()
        .filter_map(|id| {
            let a = match def.def.find(id)?.c.as_deref()? {
                "pressable" => Anchor::Pressable(runtime_core::Ref::new()),
                "button" => Anchor::Button(runtime_core::Ref::new()),
                _ => Anchor::View(runtime_core::Ref::new()),
            };
            Some((id.clone(), a))
        })
        .collect()
}

pub(crate) fn one(nodes: Vec<Element>) -> Element {
    if nodes.len() == 1 {
        nodes.into_iter().next().expect("one")
    } else {
        fragment(nodes)
    }
}

/// A list of nodes of `scope`'s definition: patched by id in a live
/// drawing's own definition, built in place otherwise.
pub(crate) fn body(cx: &Rc<Cx>, scope: &Scope, list: &[Node]) -> Vec<Element> {
    if scope.patch {
        list.iter().map(|n| live_node(cx, scope, &n.id)).collect()
    } else {
        list.iter().map(|n| node(cx, scope, n)).collect()
    }
}

/// A primitive's or component's children: in a live drawing's own
/// definition, a [`live_list`].
pub(crate) fn children(cx: &Rc<Cx>, scope: &Scope, n: &Node) -> Vec<Element> {
    if !scope.patch {
        return n.children.iter().map(|c| node(cx, scope, c)).collect();
    }
    let id = n.id.clone();
    vec![live_list(cx, scope, move |def| def.find(&id).map(|n| &n.children))]
}

/// A list of the drawn definition's nodes, which `find` finds in each
/// revision: one row per node, keyed by its id. Each patches itself, so a
/// revision that adds, removes or moves one keeps the others and their state,
/// where the host can splice a list. Elsewhere it builds the list again, so
/// the ids are a memo: a revision that leaves them alone builds nothing here.
fn live_list(cx: &Rc<Cx>, scope: &Scope, find: impl Fn(&Definition) -> Option<&Vec<Node>> + 'static) -> Element {
    let revision = cx.revision.expect("a live drawing");
    let (list_cx, path) = (cx.clone(), scope.path.clone());
    let (build_cx, scope) = (cx.clone(), scope.clone());
    let ids = runtime_core::memo(move || {
        revision.get();
        let def = list_cx.def(&path);
        let nodes = def.as_ref().and_then(|d| find(&d.def));
        nodes.into_iter().flatten().map(|n| n.id.clone()).collect::<Vec<String>>()
    });
    runtime_scene::keyed(move || ids.get(), String::clone, move |id| live_node(&build_cx, &scope, &id))
}

/// `nodes` as a slot fill, built in the caller's `scope` each time the
/// slot mounts.
pub(crate) fn fill(cx: &Rc<Cx>, scope: &Scope, nodes: &[Node]) -> Fill {
    let (cx, scope, nodes) = (cx.clone(), scope.clone(), nodes.to_vec());
    Rc::new(move || one(body(&cx, &scope, &nodes)))
}

/// `n`'s children as a fill.
pub(crate) fn children_fill(cx: &Rc<Cx>, scope: &Scope, n: &Node) -> Fill {
    let (cx, scope, n) = (cx.clone(), scope.clone(), n.clone());
    Rc::new(move || one(children(&cx, &scope, &n)))
}

/// Node `id` of the drawn definition, rebuilt only when its own content
/// changes.
fn live_node(cx: &Rc<Cx>, scope: &Scope, id: &str) -> Element {
    let revision = cx.revision.expect("a live drawing");
    let (key_cx, build_cx) = (cx.clone(), cx.clone());
    let (key_path, build_path) = (scope.path.clone(), scope.path.clone());
    let (key_id, build_id) = (id.to_string(), id.to_string());
    let scope_in = scope.clone();
    runtime_scene::dyn_keyed(
        move || {
            revision.get();
            let c = key_cx.compiled();
            c.defs.get(&*key_path).and_then(|d| d.def.find(&key_id).map(|n| own_key(&c, &key_path, n)))
        },
        move |key: &Option<String>| {
            if key.is_none() {
                return fragment(Vec::new());
            }
            let Some(def) = build_cx.def(&build_path) else { return fragment(Vec::new()) };
            let Some(n) = def.def.find(&build_id).cloned() else { return fragment(Vec::new()) };
            node(&build_cx, &scope_in, &n)
        },
    )
}

/// Instance `n`, tagged with its node id in a live drawing, where the
/// Robot and the studio find nodes by id (its root's own id is prefixed
/// by the instance's). A still page has no Robot, and the tag's region
/// would add wrapper elements to its HTML. A primitive carries its own
/// test id, and an `if`, `match`, `for` or slot draws no element of its
/// own: tagging one would rename the first element it draws (a `for`'s
/// first row, say).
fn tagged(cx: &Rc<Cx>, scope: &Scope, n: &Node, built: Element) -> Element {
    if cx.revision.is_some() {
        with_test_id(built, scope.test_id(&n.id))
    } else {
        built
    }
}

/// What node `n` of the definition at `path` rebuilds on: its own content
/// with its child lists as ids (each child patches itself), a `for`'s
/// body whole (its rows build in place), the sheets it and that body
/// style with, the token fallbacks those sheets carry, and the deep hash
/// of every definition it instances.
fn own_key(c: &Compiled, path: &str, n: &Node) -> String {
    let ids = |l: &Vec<Node>| l.iter().map(|x| x.id.clone()).collect::<Vec<_>>();
    let shape = json!({
        "then": ids(&n.then),
        "else": ids(&n.otherwise),
        "arms": n.arms.iter().map(|(k, v)| (k.clone(), ids(v))).collect::<BTreeMap<_, _>>(),
        "slots": n.slots.iter().map(|(k, v)| (k.clone(), ids(v))).collect::<BTreeMap<_, _>>(),
    });
    let mut own = n.clone();
    own.children.clear();
    own.then.clear();
    own.otherwise.clear();
    own.arms.clear();
    own.slots.clear();
    let mut deep = Vec::new();
    let mut sheets = Vec::new();
    let mut visit = |x: &Node| {
        if let Some(NodeKind::Component(p)) = x.kind() {
            deep.push(c.deep_hash(p));
        }
        if let Some(name) = x.props.get("style").and_then(|s| s.get("sheet")).and_then(Json::as_str) {
            let sheet = c.rev.definitions.get(path).and_then(|d| d.sheets.get(name)).or_else(|| super::exported_sheet(&c.rev, name));
            sheets.push(serde_json::to_string(&sheet).unwrap_or_default());
        }
    };
    visit(n);
    for b in &n.body {
        let mut all = Vec::new();
        subtree(b, &mut all);
        all.into_iter().for_each(&mut visit);
    }
    format!("{}{shape}{deep:?}{sheets:?}{}", serde_json::to_string(&own).unwrap_or_default(), c.fallbacks_key)
}

/// Node `n` of `scope`'s definition.
pub(crate) fn node(cx: &Rc<Cx>, scope: &Scope, n: &Node) -> Element {
    match n.kind() {
        Some(NodeKind::Primitive(tag)) => prims::primitive(cx, scope, n, tag),
        Some(NodeKind::Component(path)) => tagged(cx, scope, n, component(cx, scope, n, path)),
        Some(NodeKind::Native(path)) => tagged(cx, scope, n, native::build(cx, scope, n, path)),
        Some(NodeKind::Slot(name)) => match scope.props.get(name) {
            Some(PropIn::Slot(Some(fill))) => fill(),
            _ => fragment(Vec::new()),
        },
        Some(NodeKind::If) => branch(cx, scope, n),
        Some(NodeKind::Match) => arms(cx, scope, n),
        Some(NodeKind::For) => each(cx, scope, n),
        None => unreachable!("node `{}`: the check refuses a node of no kind", n.id),
    }
}

/// An instance of the definition at `path`.
fn component(cx: &Rc<Cx>, scope: &Scope, n: &Node, path: &str) -> Element {
    let def = cx.def(path).unwrap_or_else(|| panic!("node `{}`: no definition `{path}`", n.id));
    if scope.depth + 1 > design_model::v3::check::MAX_INSTANCE_DEPTH {
        panic!("node `{}`: instances nest deeper than {}", n.id, design_model::v3::check::MAX_INSTANCE_DEPTH);
    }
    *cx.builds.borrow_mut().entry(path.to_string()).or_default() += 1;
    let caller = cx.def(&scope.path).expect("the scope's definition is in the revision");
    let mut props = HashMap::new();
    for decl in &def.def.props {
        let given = n.props.get(&decl.name);
        let p = match &decl.ty {
            PropType::Event(_) => PropIn::Event(given.map(|json| {
                let Parsed::Actions(list) = &*caller.parsed(&n.id, &decl.name, json, Want::Actions) else { unreachable!() };
                expr::actions(cx, list, scope, &format!("{}.{}", n.id, decl.name))
            })),
            PropType::Slot => PropIn::Slot(n.slots.get(&decl.name).map(|nodes| fill(cx, scope, nodes))),
            PropType::Children => PropIn::Slot((!n.children.is_empty()).then(|| children_fill(cx, scope, n))),
            _ => match given {
                None => {
                    let v = default_of(decl);
                    PropIn::Value { read: Rc::new(move || v.clone()), constant: true }
                }
                Some(_) => {
                    let e = expr::compile(&caller.expr(n, &decl.name).expect("parsed"), scope);
                    bound(e)
                }
            },
        };
        props.insert(decl.name.clone(), p);
    }
    let inner = Scope {
        path: path.into(),
        props: Rc::new(props),
        items: HashMap::new(),
        restyle: Rc::new(n.restyle.clone()),
        anchors: Rc::new(anchors(&def)),
        prefix: format!("{}{}/", scope.prefix, n.id).into(),
        depth: scope.depth + 1,
        patch: false,
    };
    one(body(cx, &inner, &def.def.body))
}

/// A prop the caller passed: the constant path for a constant, else one
/// memo, so the instance's readers wake only when the value changes.
fn bound(e: Ex) -> PropIn {
    if e.constant {
        let v = e.get();
        return PropIn::Value { read: Rc::new(move || v.clone()), constant: true };
    }
    let m = runtime_core::memo(move || e.get());
    PropIn::Value { read: Rc::new(move || m.get()), constant: false }
}

fn branch(cx: &Rc<Cx>, scope: &Scope, n: &Node) -> Element {
    let cond = expr::compile(n.cond.as_ref().expect("an if"), scope);
    let (then, otherwise) = (n.then.clone(), n.otherwise.clone());
    if cond.constant {
        let list = if cond.get().truthy() { &then } else { &otherwise };
        return one(body(cx, scope, list));
    }
    let (c1, s1, c2, s2) = (cx.clone(), scope.clone(), cx.clone(), scope.clone());
    runtime_core::when(move || cond.get().truthy(), move || one(body(&c1, &s1, &then)), move || one(body(&c2, &s2, &otherwise)))
}

fn arms(cx: &Rc<Cx>, scope: &Scope, n: &Node) -> Element {
    let scrutinee = expr::compile(n.scrutinee.as_ref().expect("a match"), scope);
    let arms = n.arms.clone();
    let pick = move |key: &str| arms.get(key).or_else(|| arms.get("_")).cloned().unwrap_or_default();
    if scrutinee.constant {
        return one(body(cx, scope, &pick(&scrutinee.get().arm().unwrap_or_default())));
    }
    let (cx, scope) = (cx.clone(), scope.clone());
    runtime_core::switch(move || scrutinee.get().arm().unwrap_or_default(), move |key: &String| one(body(&cx, &scope, &pick(key))))
}

/// A `for`: one row per item, keyed by the key expression. A row's item
/// is a plain value, so an item whose content changes under the same key
/// is a new row; rows that keep key and content keep their elements.
fn each(cx: &Rc<Cx>, scope: &Scope, n: &Node) -> Element {
    let list = expr::compile(n.each.as_ref().expect("a for"), scope);
    let name = n.item.clone().unwrap_or_default();
    let key = n.key.clone();
    let rows = n.body.clone();
    let mut row_scope = scope.clone();
    // Rows are copies of one template: they build in place, not by id.
    row_scope.patch = false;
    let constant = list.constant;
    let items = move || match list.get() {
        V::List(xs) => xs,
        _ => Vec::new(),
    };
    let (rcx, rscope, rname) = (cx.clone(), row_scope.clone(), name.clone());
    let row = move |item: V| one(body(&rcx, &rscope.with_item(&rname, item), &rows));
    if constant {
        return fragment(items().into_iter().map(row).collect());
    }
    let key_of = move |item: &V| -> String {
        let k = key.as_ref().map(|k| expr::compile(k, &row_scope.with_item(&name, item.clone())).get().key()).unwrap_or_default();
        format!("{k}|{}", item.key())
    };
    runtime_scene::keyed(items, key_of, row)
}

/// `n` and every node under it.
fn subtree<'a>(n: &'a Node, out: &mut Vec<&'a Node>) {
    out.push(n);
    for list in n.child_lists() {
        for c in list {
            subtree(c, out);
        }
    }
}
