//! Expressions and actions compiled into closures over an instance's
//! scope (§8.2): a prop read is a read of that prop's signal, a loop item
//! is the row's value, and nothing walks JSON when an expression runs.
//!
//! The JSON was parsed once per definition revision (`Expr::parse` in the
//! compiled definition); compiling against a scope happens once per
//! instance, when its nodes build.

use std::rc::Rc;

use design_model::v3::{Action, Expr, PropType, TemplatePart};

use super::scope::{PropIn, Scope};
use super::value::V;
use super::Cx;

/// A compiled expression. `args` are an event's arguments (empty outside
/// an action).
#[derive(Clone)]
pub(crate) struct Ex {
    pub f: Rc<dyn Fn(&[V]) -> V>,
    /// Reads nothing reactive: evaluated once, it never changes (a literal,
    /// a loop item, a prop the caller passed as a literal).
    pub constant: bool,
}

impl Ex {
    fn constant(v: V) -> Ex {
        Ex { f: Rc::new(move |_| v.clone()), constant: true }
    }

    /// The value now (a tracked read when called inside an effect).
    pub fn get(&self) -> V {
        (self.f)(&[])
    }
}

/// `e` against `scope`.
pub(crate) fn compile(e: &Expr, scope: &Scope) -> Ex {
    match e {
        Expr::Lit(l) => Ex::constant(V::of(l)),
        Expr::Prop(name) => match scope.props.get(name) {
            Some(PropIn::Value { read, constant }) => {
                let read = read.clone();
                Ex { f: Rc::new(move |_| read()), constant: *constant }
            }
            // `is_set` of an event or slot prop: set when the caller gave one.
            Some(PropIn::Event(h)) => Ex::constant(if h.is_some() { V::Bool(true) } else { V::Unset }),
            Some(PropIn::Slot(f)) => Ex::constant(if f.is_some() { V::Bool(true) } else { V::Unset }),
            None => Ex::constant(V::Unset),
        },
        Expr::Item { name, field } => {
            let item = scope.items.get(name).cloned().unwrap_or(V::Unset);
            Ex::constant(match field {
                Some(f) => item.field(f),
                None => item,
            })
        }
        Expr::Arg { index, field } => {
            let (i, field) = (*index, field.clone());
            let f = move |args: &[V]| {
                let v = args.get(i).cloned().unwrap_or(V::Unset);
                match &field {
                    Some(f) => v.field(f),
                    None => v,
                }
            };
            Ex { f: Rc::new(f), constant: false }
        }
        Expr::Template(parts) => {
            let parts: Vec<Result<String, Ex>> = parts
                .iter()
                .map(|p| match p {
                    TemplatePart::Text(s) => Ok(s.clone()),
                    TemplatePart::Expr(e) => Err(compile(e, scope)),
                })
                .collect();
            let constant = parts.iter().all(|p| p.as_ref().err().is_none_or(|e| e.constant));
            fold(
                Ex {
                    f: Rc::new(move |args| {
                        let mut out = String::new();
                        for p in &parts {
                            match p {
                                Ok(s) => out.push_str(s),
                                Err(e) => out.push_str(&(e.f)(args).text()),
                            }
                        }
                        V::Text(out)
                    }),
                    constant,
                },
            )
        }
        Expr::Not(x) => map1(compile(x, scope), |v| V::Bool(!v.truthy())),
        Expr::IsSet(x) => map1(compile(x, scope), |v| V::Bool(v.is_set())),
        Expr::IsEmpty(x) => map1(compile(x, scope), |v| V::Bool(v.is_empty())),
        Expr::And(xs) => many(xs, scope, |vals| V::Bool(vals.iter().all(V::truthy))),
        Expr::Or(xs) => many(xs, scope, |vals| V::Bool(vals.iter().any(V::truthy))),
        Expr::Eq(a, b) => {
            let (a, b) = (compile(a, scope), compile(b, scope));
            let constant = a.constant && b.constant;
            fold(Ex { f: Rc::new(move |args| V::Bool(same(&(a.f)(args), &(b.f)(args)))), constant })
        }
        Expr::Ne(a, b) => {
            let (a, b) = (compile(a, scope), compile(b, scope));
            let constant = a.constant && b.constant;
            fold(Ex { f: Rc::new(move |args| V::Bool(!same(&(a.f)(args), &(b.f)(args)))), constant })
        }
        Expr::Select(c, t, e) => {
            let (c, t, e) = (compile(c, scope), compile(t, scope), compile(e, scope));
            let constant = c.constant && t.constant && e.constant;
            fold(Ex { f: Rc::new(move |args| if (c.f)(args).truthy() { (t.f)(args) } else { (e.f)(args) }), constant })
        }
        // Refused by the check before anything builds (§5.9): a definition
        // holding one never reaches the interpreter.
        Expr::State(_) | Expr::Derived(_) | Expr::Op { .. } => {
            unreachable!("the check refuses pass-2 expressions before the interpreter runs")
        }
    }
}

/// Equality of two values of one type. A choice key, a tone key and a
/// text compare by their key: `{"eq": [{"prop": "active"}, {"item": "tab",
/// "field": "id"}]}` compares a choice-or-text prop with a text field.
fn same(a: &V, b: &V) -> bool {
    match (a, b) {
        (V::Choice(x) | V::Tone(x) | V::Text(x), V::Choice(y) | V::Tone(y) | V::Text(y)) => x == y,
        _ => a == b,
    }
}

fn map1(x: Ex, f: fn(V) -> V) -> Ex {
    let constant = x.constant;
    fold(Ex { f: Rc::new(move |args| f((x.f)(args))), constant })
}

fn many(xs: &[Expr], scope: &Scope, f: fn(Vec<V>) -> V) -> Ex {
    let xs: Vec<Ex> = xs.iter().map(|x| compile(x, scope)).collect();
    let constant = xs.iter().all(|x| x.constant);
    fold(Ex { f: Rc::new(move |args| f(xs.iter().map(|x| (x.f)(args)).collect())), constant })
}

/// A constant expression evaluated now, so a read never runs its tree.
fn fold(e: Ex) -> Ex {
    if e.constant {
        Ex::constant(e.get())
    } else {
        e
    }
}

/// What an event runs: its actions, in order, with the event's arguments.
pub(crate) type Handler = Rc<dyn Fn(&[V])>;

/// `actions` against `scope`. Built when the node builds, so the navigator
/// is read from the build's context, as format 2's walker does.
pub(crate) fn actions(cx: &Rc<Cx>, list: &[Action], scope: &Scope, at: &str) -> Handler {
    let steps: Vec<Handler> = list.iter().map(|a| action(cx, a, scope, at)).collect();
    Rc::new(move |args| {
        for s in &steps {
            s(args)
        }
    })
}

/// A call of `name` the drawing can't make: noted (once), and reported to
/// the host each time it runs ([`super::Host::on_call`]).
fn unrun(cx: &Rc<Cx>, name: &str, args: Vec<Ex>, note: String) -> Handler {
    let (notes, hear, name) = (cx.notes.clone(), cx.on_call.clone(), name.to_string());
    Rc::new(move |incoming| {
        super::note(&notes, note.clone());
        if let Some(hear) = &hear {
            hear(&name, &args.iter().map(|a| (a.f)(incoming)).collect::<Vec<_>>());
        }
    })
}

fn action(cx: &Rc<Cx>, a: &Action, scope: &Scope, at: &str) -> Handler {
    let eval = |xs: &[Expr]| -> Vec<Ex> { xs.iter().map(|x| compile(x, scope)).collect() };
    match a {
        Action::Emit { event, args } => {
            // No `args` on an event that takes some: the payload as it came.
            let whole = args.is_empty()
                && cx.def(&scope.path).is_some_and(|d| {
                    d.def.prop(event).is_some_and(|p| matches!(&p.ty, PropType::Event(own) if !own.is_empty()))
                });
            let args = eval(args);
            let target = match scope.props.get(event) {
                Some(PropIn::Event(h)) => h.clone(),
                _ => None,
            };
            // A root instance's events go to whoever placed it: the studio's
            // harness (`updates` pairing, D-15) or nobody. One the harness
            // turned off (`Host::events` false) reaches nobody.
            let root = if scope.depth == 0 { cx.on_emit.clone() } else { None };
            let events = cx.events;
            let event = event.clone();
            Rc::new(move |incoming| {
                let vals: Vec<V> = if whole { incoming.to_vec() } else { args.iter().map(|a| (a.f)(incoming)).collect() };
                if let Some(h) = &target {
                    h(&vals);
                } else if let Some(root) = root.as_ref().filter(|_| !events.is_some_and(|e| e.with_untracked(|m| m.get(&event) == Some(&false)))) {
                    root(&event, &vals);
                }
            })
        }
        Action::Navigate(route) => {
            let go = runtime_world::inject::<Rc<dyn Fn(&str)>>();
            let route = route.clone();
            let notes = cx.notes.clone();
            let at = at.to_string();
            Rc::new(move |_| match &go {
                Some(go) => go(&route),
                None => super::note(&notes, format!("{at}: `navigate` to `{route}` needs a navigator, which this preview has none of")),
            })
        }
        Action::OpenUrl(url) => {
            let url = compile(url, scope);
            Rc::new(move |args| runtime_shared::open_url(&(url.f)(args).text()))
        }
        Action::Registered { name, args } => {
            let args = eval(args);
            match cx.actions.borrow().get(name).cloned() {
                Some(run) => Rc::new(move |incoming| {
                    let vals: Vec<V> = args.iter().map(|a| (a.f)(incoming)).collect();
                    run(&vals)
                }),
                None => unrun(cx, name, args, format!("{at}: action `{name}` isn't registered in this host; it does nothing here")),
            }
        }
        Action::Call { path, args } => {
            // A Rust function: the interpreter reaches none, so it notes the
            // call and does nothing.
            super::note(&cx.notes, format!("{at}: function `{path}` runs only in the app; a preview does nothing"));
            let args = eval(args);
            unrun(cx, path, args, format!("{at}: called function `{path}`"))
        }
        Action::Reserved { .. } => unreachable!("the check refuses pass-2 actions before the interpreter runs"),
    }
}
