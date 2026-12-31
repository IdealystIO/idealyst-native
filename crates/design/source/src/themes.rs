//! Themes written in Rust (§9.7): the values of a crate's `#[theme]` fns,
//! put together from its source and its dependencies', as the token set and
//! theme a design file would hold.
//!
//! A fn's body is a tree that still names what its macro can't look up
//! (`runtime_macros_declarative::theme`). Here a name is looked up in the
//! source of every crate read ([`Linked::theme_item`]):
//!
//! 1. [`Shape`]: the token struct's tokens, named as its derive names them.
//! 2. [`Eval`]: a mode's value, each const, base and private fn in it
//!    followed. A value that isn't data is refused where it is written.
//! 3. [`assemble`]: the modes as one [`Theme`]. What they share goes in
//!    `tokens`, a formula in `derive`, and what is another theme's own value
//!    is left to `extends`.
//!
//! A theme with a problem isn't in the catalog: a value that can't be read
//! has nothing to draw with.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use catalog_scan::read::{Linked, ThemeItem, ThemeItemKind};
use design_model::v3::derive::tone_token;
use design_model::v3::theme::set_token;
use design_model::v3::{Formula as ModelFormula, Mode, OrderedMap, Srgb8, Theme, TokenSet, ToneGroupDecl};
use runtime_macros_declarative::formula::{kebab, Formula};
use serde_json::{json, Value as Json};

/// How deep a value may go through consts, fns and namespaces.
const MAX_DEPTH: usize = 32;

/// Something wrong in a theme's source.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ThemeProblem {
    pub file: PathBuf,
    pub line: usize,
    pub message: String,
}

/// One theme.
#[derive(Clone, Debug)]
pub(crate) struct ReadTheme {
    /// Its crate's own name.
    pub krate: String,
    pub set: TokenSet,
    /// Named, as the theme it extends is, `<crate's own name>::<theme>`.
    pub theme: Theme,
    /// Mode → the path its fn is declared at.
    pub fns: BTreeMap<String, String>,
    pub file: PathBuf,
    pub line: usize,
}

/// Every theme of the crates in `linked`, and what is wrong with the others.
pub(crate) fn read(linked: &Linked) -> (Vec<ReadTheme>, Vec<ThemeProblem>) {
    let mut modes: BTreeMap<String, Vec<Arc<ThemeItem>>> = BTreeMap::new();
    for item in linked.themes.values().filter(|t| t.kind == ThemeItemKind::Theme) {
        modes.entry(theme_path(item)).or_default().push(item.clone());
    }
    for fns in modes.values_mut() {
        fns.sort_by(|a, b| (&a.file, a.line).cmp(&(&b.file, b.line)));
    }
    let names: Vec<String> = modes.keys().cloned().collect();
    let mut reader = Reader { linked, modes, done: BTreeMap::new(), problems: Vec::new(), refused: 0 };
    for name in &names {
        reader.theme(name);
    }
    let themes = reader.done.into_values().flatten().map(|d| d.read.clone()).collect();
    (themes, reader.problems)
}

/// What a `#[theme]` fn's theme is called: `idea_theme::idea`.
fn theme_path(item: &ThemeItem) -> String {
    format!("{}::{}", crate_of(item), text(&item.json, "theme"))
}

fn crate_of(item: &ThemeItem) -> &str {
    item.module_path.split("::").next().unwrap_or(&item.module_path)
}

fn text<'a>(json: &'a Json, key: &str) -> &'a str {
    json[key].as_str().unwrap_or_default()
}

fn flag(json: &Json, key: &str) -> bool {
    json[key].as_bool().unwrap_or(false)
}

fn list<'a>(json: &'a Json, key: &str) -> impl Iterator<Item = &'a Json> {
    json[key].as_array().into_iter().flatten()
}

/// `a-b`, or the one that isn't empty.
fn join(a: &str, b: &str) -> String {
    match (a, b) {
        ("", x) | (x, "") => x.to_string(),
        (a, b) => format!("{a}-{b}"),
    }
}

// ---- the token struct -----------------------------------------------------

/// Why a struct isn't a token set, and where.
struct Refusal {
    at: At,
    message: String,
}

/// A token struct's tokens, in the derive's order.
#[derive(Default)]
struct Shape {
    leaves: Vec<LeafDecl>,
    groups: Vec<GroupDecl>,
}

struct LeafDecl {
    /// The fields to it, from the theme's struct.
    access: Vec<String>,
    /// Its name's segments, kebab, without the prefix.
    segments: Vec<String>,
    /// `color`, `length` or `number`, for a type whose name says so.
    kind: Option<&'static str>,
    from: From,
}

enum From {
    Field,
    /// `computed(name: T = "…")`.
    Formula(String),
    /// `computed(name: T = path)`, in the module of the struct. `access` is
    /// the struct's.
    Func { path: String, near: String },
}

struct GroupDecl {
    name: String,
    access: Vec<String>,
    /// A namespace's members, `(tone, field)`; `None` for a `ToneGroup`,
    /// whose value says them.
    members: Option<Vec<(String, String)>>,
    /// What every member holds, by its own segments.
    tokens: Vec<LeafDecl>,
    /// `(token, formula)`.
    computed: Vec<(String, String)>,
    /// The group whose members this one has too.
    also: Option<String>,
}

fn kind_of(ty: &str) -> Option<&'static str> {
    match ty.rsplit("::").next().unwrap_or(ty) {
        "Color" => Some("color"),
        "Length" => Some("length"),
        "f32" | "f64" => Some("number"),
        _ => None,
    }
}

impl Shape {
    fn of(linked: &Linked, item: &ThemeItem) -> Result<Shape, Refusal> {
        let mut out = Shape::default();
        out.walk(linked, item, text(&item.json, "prefix"), &[], &[], 0)?;
        Ok(out)
    }

    fn walk(&mut self, linked: &Linked, item: &ThemeItem, prefix: &str, segments: &[String], access: &[String], depth: usize) -> Result<(), Refusal> {
        let refuse = |item: &ThemeItem, message: String| Refusal { at: (item.file.clone(), item.line), message };
        if depth > MAX_DEPTH {
            return Err(refuse(item, format!("the token set `{}` holds itself", item.name)));
        }
        if let Some(e) = item.json["error"].as_str() {
            return Err(refuse(item, e.to_string()));
        }
        let with = |list: &[String], one: &str| -> Vec<String> { list.iter().cloned().chain([one.to_string()]).collect() };
        for field in list(&item.json, "fields").filter(|f| !flag(f, "skip")) {
            let own = text(field, "field");
            let ty = text(field, "type");
            let access = with(access, own);
            let segment = kebab(field["name"].as_str().unwrap_or(own));
            let set = linked.theme_item(ty, &item.module_path).filter(|t| t.kind == ThemeItemKind::Set && field["kind"].is_null());
            let named = with(segments, &segment);
            let in_tones = set.is_some_and(|s| flag(&s.json, "tones"));
            match set {
                Some(set) if flag(field, "flatten") => self.walk(linked, set, prefix, segments, &access, depth + 1)?,
                Some(set) if flag(field, "tones") || in_tones => {
                    let shape_item = match in_tones {
                        false => set.clone(),
                        true => list(&set.json, "fields")
                            .next()
                            .and_then(|f| linked.theme_item(text(f, "type"), &set.module_path))
                            .cloned()
                            .ok_or_else(|| refuse(set, format!("the tones of `{}` have a type whose source wasn't read", set.name)))?,
                    };
                    let mut shape = Shape::default();
                    shape.walk(linked, &shape_item, "", &[], &[], depth + 1)?;
                    let members = list(&set.json, "fields").map(|f| {
                        let own = text(f, "field");
                        (kebab(f["name"].as_str().unwrap_or(own)), own.to_string())
                    });
                    self.groups.push(GroupDecl {
                        name: join(prefix, &named.join("-")),
                        access,
                        members: in_tones.then(|| members.collect()),
                        tokens: shape.leaves,
                        computed: list(&set.json, "computed").filter(|_| in_tones).map(|c| (kebab(text(c, "name")), text(c, "formula").to_string())).collect(),
                        also: set.json["also"].as_str().filter(|_| in_tones).map(|a| join(prefix, a)),
                    });
                }
                Some(set) => self.walk(linked, set, prefix, &named, &access, depth + 1)?,
                None if flag(field, "flatten") || flag(field, "tones") => {
                    return Err(refuse(item, format!("the source of `{ty}`, the type of `{}.{own}`, wasn't read", item.name)));
                }
                None => {
                    let kind = field["kind"].as_str().unwrap_or(ty);
                    self.leaves.push(LeafDecl { access, segments: named, kind: kind_of(kind), from: From::Field });
                }
            }
        }
        for c in list(&item.json, "computed") {
            let from = match c["formula"].as_str() {
                Some(f) => From::Formula(f.to_string()),
                None => From::Func { path: text(c, "fn").to_string(), near: item.module_path.clone() },
            };
            let segments = with(segments, &kebab(text(c, "name")));
            self.leaves.push(LeafDecl { access: access.to_vec(), segments, kind: kind_of(text(c, "type")), from });
        }
        Ok(())
    }
}

/// A token's group and name in a [`TokenSet`]. One at the top of a set with
/// no prefix is in no group.
fn grouped(prefix: &str, segments: &[String]) -> (String, String) {
    let snake = |s: &str| s.replace('-', "_");
    match segments {
        [one] => (snake(prefix), snake(one)),
        [first, rest @ ..] => (snake(&join(prefix, first)), snake(&rest.join("-"))),
        [] => Default::default(),
    }
}

// ---- values ---------------------------------------------------------------

type At = (PathBuf, usize);

#[derive(Clone, Debug)]
enum Val {
    Struct {
        fields: BTreeMap<String, Val>,
        /// What the fields not given are, when the base isn't a struct.
        rest: Option<Box<Val>>,
    },
    Tones(Vec<(String, Val)>),
    Leaf {
        leaf: Leaf,
        /// The theme whose fn gave it.
        of: Option<String>,
        at: At,
    },
    Refused(String, At),
}

#[derive(Clone, Debug)]
enum Leaf {
    /// `Color("…")`, or a string made into whatever the field is.
    Color(String),
    Px(f64),
    Pct(f64),
    Full,
    Number(f64),
    Formula(String),
    /// A value under another token's name, or its own.
    Named(String, Box<Leaf>),
}

/// Where an expression is, and what its names may be.
struct Env<'e> {
    near: &'e str,
    file: &'e PathBuf,
    line: usize,
    params: &'e HashMap<String, Val>,
    depth: usize,
}

impl Env<'_> {
    fn at(&self, node: &Json) -> At {
        (self.file.clone(), node["line"].as_u64().map_or(self.line, |l| l as usize))
    }
}

impl Val {
    fn get(&self, field: &str, at: &At) -> Val {
        match self {
            Val::Struct { fields, rest } => match (fields.get(field), rest) {
                (Some(v), _) => v.clone(),
                (None, Some(rest)) => (**rest).clone(),
                (None, None) => Val::Refused(format!("`{field}` isn't given a value"), at.clone()),
            },
            Val::Refused(..) => self.clone(),
            _ => Val::Refused(format!("this has no field `{field}` that a theme can read"), at.clone()),
        }
    }

    /// Say `theme` gave every value nothing else did.
    fn given_by(&mut self, theme: &str) {
        match self {
            Val::Struct { fields, .. } => fields.values_mut().for_each(|v| v.given_by(theme)),
            Val::Tones(tones) => tones.iter_mut().for_each(|(_, v)| v.given_by(theme)),
            Val::Leaf { of, .. } => {
                of.get_or_insert_with(|| theme.to_string());
            }
            Val::Refused(..) => {}
        }
    }
}

// ---- one mode's tokens ----------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Slot {
    Token(String),
    Tone { group: String, member: String, token: String },
}

impl Slot {
    /// The token's name at run time.
    fn name(&self) -> String {
        match self {
            Slot::Token(t) => t.clone(),
            Slot::Tone { group, member, token } => tone_token(group, member, token),
        }
    }

    /// The token as `derive` spells it.
    fn key(&self) -> String {
        match self {
            Slot::Token(t) => t.clone(),
            Slot::Tone { group, member, token } => format!("{group}.{member}.{token}"),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Cell {
    Value(Json),
    Formula {
        text: String,
        /// With `*` for the tone, when it reads the tone's own tokens.
        star: Option<String>,
    },
}

struct Got {
    cell: Cell,
    /// The theme whose fn gave it; `None` for a formula of the token
    /// struct's own.
    of: Option<String>,
}

type Cells = BTreeMap<Slot, Got>;

/// A theme that was read, with every token's value in each mode.
struct Done {
    read: ReadTheme,
    cells: BTreeMap<String, Cells>,
    /// Group → members.
    members: BTreeMap<String, Vec<String>>,
}

struct Reader<'a> {
    linked: &'a Linked,
    /// Theme → its fns, in source order.
    modes: BTreeMap<String, Vec<Arc<ThemeItem>>>,
    /// `None` for one with a problem, and while it is being read.
    done: BTreeMap<String, Option<Rc<Done>>>,
    /// Each once, however many themes take the value it is about.
    problems: Vec<ThemeProblem>,
    /// Every time one was found, known or not.
    refused: usize,
}

impl Reader<'_> {
    fn problem(&mut self, at: At, message: String) {
        self.refused += 1;
        let found = ThemeProblem { file: at.0, line: at.1, message };
        if !self.problems.contains(&found) {
            self.problems.push(found);
        }
    }

    fn theme(&mut self, path: &str) -> Option<Rc<Done>> {
        if let Some(done) = self.done.get(path) {
            return done.clone();
        }
        self.done.insert(path.to_string(), None);
        let read = self.read_theme(path).map(Rc::new);
        self.done.insert(path.to_string(), read.clone());
        read
    }

    fn read_theme(&mut self, path: &str) -> Option<Done> {
        let fns = self.modes.get(path)?.clone();
        let first = fns.first()?.clone();
        let place = |f: &ThemeItem| (f.file.clone(), f.line);
        let set_of = |f: &ThemeItem| self.linked.theme_item(text(&f.json, "returns"), &f.module_path).filter(|t| t.kind == ThemeItemKind::Set).cloned();
        let Some(set_item) = set_of(&first) else {
            let message = format!("`{}` returns `{}`, which isn't a `#[derive(Tokens)]` struct whose source was read", first.name, text(&first.json, "returns"));
            self.problem(place(&first), message);
            return None;
        };
        let mut seen = BTreeSet::new();
        for f in &fns {
            if !seen.insert(text(&f.json, "mode")) {
                let message = format!("the theme `{}` has two fns for its mode `{}`", text(&f.json, "theme"), text(&f.json, "mode"));
                self.problem(place(f), message);
                return None;
            }
            if set_of(f).is_none_or(|s| s.path() != set_item.path()) {
                let message = format!("every mode of a theme returns the same token set: `{}` returns a `{}`", first.name, set_item.name);
                self.problem(place(f), message);
                return None;
            }
        }
        let shape = match Shape::of(self.linked, &set_item) {
            Ok(shape) => shape,
            Err(refused) => {
                self.problem(refused.at, refused.message);
                return None;
            }
        };

        let before = self.refused;
        let prefix = text(&set_item.json, "prefix").to_string();
        let mut cells: BTreeMap<String, Cells> = BTreeMap::new();
        let mut members: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut set = TokenSet { format: 3, kind: "tokens".into(), name: set_item.name.clone(), groups: OrderedMap::new() };
        for f in &fns {
            let value = self.value_of(f, 0);
            let mut mode = Cells::new();
            // The tones first: any formula may name one.
            self.tones(&shape, &value, &prefix, f, &mut mode, &mut members);
            for leaf in &shape.leaves {
                let (group, token) = grouped(&prefix, &leaf.segments);
                let slot = Slot::Token(set_token(&group, &token));
                let scope = join(&prefix, &leaf.segments[..leaf.segments.len() - 1].join("-"));
                let owner = &leaf.access;
                let val = match &leaf.from {
                    From::Field | From::Func { .. } => {
                        let held = owner.iter().fold(value.clone(), |v, f_| v.get(f_, &place(f)));
                        match &leaf.from {
                            From::Func { path, near } => self.call(path, vec![held], true, &Env { near, file: &set_item.file, line: set_item.line, params: &HashMap::new(), depth: 0 }, &json!({})),
                            _ => held,
                        }
                    }
                    From::Formula(formula) => Val::Leaf { leaf: Leaf::Formula(formula.clone()), of: None, at: (set_item.file.clone(), set_item.line) },
                };
                let names = Named { slot: &slot, scope: &scope, prefix: &prefix, groups: &shape.groups, members: &members, place: &place(f) };
                let Some((got, kind)) = self.cell(val, leaf.kind, &names) else { continue };
                if set.groups.get(&group).is_none() {
                    set.groups.insert(group.clone(), OrderedMap::new());
                }
                if let Some(tokens) = set.groups.get_mut(&group) {
                    if !tokens.contains_key(&token) {
                        tokens.insert(token, kind);
                    }
                }
                mode.insert(slot, got);
            }
            cells.insert(text(&f.json, "mode").to_string(), mode);
        }
        if self.refused > before {
            return None;
        }
        self.assemble(path, &fns, set, cells, members, &shape)
    }

    /// Every tone group's tokens in the mode `f` gives.
    fn tones(&mut self, shape: &Shape, value: &Val, prefix: &str, f: &ThemeItem, mode: &mut Cells, members: &mut BTreeMap<String, Vec<String>>) {
        let place = (f.file.clone(), f.line);
        let mut held: Vec<(&GroupDecl, Vec<(String, Val)>)> = Vec::new();
        for group in &shape.groups {
            let val = group.access.iter().fold(value.clone(), |v, field| v.get(field, &place));
            let tones: Vec<(String, Val)> = match (&group.members, val) {
                (Some(fields), val) => fields.iter().map(|(tone, field)| (tone.clone(), val.get(field, &place))).collect(),
                (None, Val::Tones(tones)) => tones,
                (None, Val::Refused(message, at)) => {
                    self.problem(at, message);
                    continue;
                }
                (None, _) => {
                    self.problem(place.clone(), format!("the tone group `{}` isn't a `ToneGroup::new().tone(…)`", group.name));
                    continue;
                }
            };
            held.push((group, tones));
        }
        // Every group's members first: a formula may name another's.
        for (group, tones) in &held {
            let mut names: Vec<String> = tones.iter().map(|(t, _)| t.clone()).collect();
            if let Some(also) = &group.also {
                match held.iter().find(|(g, _)| g.name == *also) {
                    Some((_, theirs)) => {
                        let extra: Vec<String> = theirs.iter().map(|(t, _)| t.clone()).filter(|t| !names.contains(t)).collect();
                        names.extend(extra);
                    }
                    None => self.problem(place.clone(), format!("the tone group `{}` takes the members of `{also}`, which the theme lacks", group.name)),
                }
            }
            match members.get(&group.name) {
                Some(before) if before.iter().collect::<BTreeSet<_>>() != names.iter().collect() => {
                    let message = format!("the tone group `{}` has other tones here than in the theme's first mode; every mode has the same ones", group.name);
                    self.problem(place.clone(), message);
                }
                Some(_) => {}
                None => {
                    members.insert(group.name.clone(), names);
                }
            }
        }
        for (group, tones) in held {
            let slot = |member: &str, token: &str| Slot::Tone { group: group.name.clone(), member: member.to_string(), token: token.to_string() };
            for (member, val) in &tones {
                for leaf in &group.tokens {
                    let at_member = slot(member, &leaf.segments.join("-"));
                    let held = leaf.access.iter().fold(val.clone(), |v, field| v.get(field, &place));
                    self.tone_cell(held, leaf.kind, at_member, shape, prefix, members, &place, mode);
                }
            }
            for member in members.get(&group.name).cloned().unwrap_or_default() {
                if !tones.iter().any(|(t, _)| *t == member) {
                    for leaf in &group.tokens {
                        let token = leaf.segments.join("-");
                        let theirs = format!("{}.{member}.{token}", group.also.as_deref().unwrap_or_default());
                        mode.insert(slot(&member, &token), Got { cell: Cell::Formula { text: theirs, star: None }, of: None });
                    }
                }
                for (token, formula) in &group.computed {
                    let val = Val::Leaf { leaf: Leaf::Formula(formula.clone()), of: None, at: place.clone() };
                    self.tone_cell(val, Some("color"), slot(&member, token), shape, prefix, members, &place, mode);
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn tone_cell(&mut self, val: Val, kind: Option<&'static str>, slot: Slot, shape: &Shape, prefix: &str, members: &BTreeMap<String, Vec<String>>, place: &At, mode: &mut Cells) {
        let names = Named { slot: &slot, scope: "", prefix, groups: &shape.groups, members, place };
        if let Some((got, _)) = self.cell(val, kind, &names) {
            mode.insert(slot, got);
        }
    }

    // ---- a value ----------------------------------------------------------

    /// What a `#[theme]` fn returns, each value given by its theme.
    fn value_of(&mut self, f: &ThemeItem, depth: usize) -> Val {
        let params = HashMap::new();
        let mut value = self.eval(&f.json["value"], &Env { near: &f.module_path, file: &f.file, line: f.line, params: &params, depth });
        value.given_by(&theme_path(f));
        value
    }

    fn eval(&mut self, node: &Json, env: &Env) -> Val {
        let at = env.at(node);
        if env.depth > MAX_DEPTH {
            return Val::Refused("this value is made of itself".into(), at);
        }
        let leaf = |leaf: Leaf| Val::Leaf { leaf, of: None, at: at.clone() };
        let Some(o) = node.as_object() else { return Val::Refused("this value can't be read".into(), at) };
        if let Some(fields) = o.get("struct").and_then(Json::as_object) {
            let mut given: BTreeMap<String, Val> = fields.iter().map(|(name, v)| (name.clone(), self.eval(v, env))).collect();
            let mut rest = None;
            if let Some(base) = o.get("base") {
                match self.eval(base, env) {
                    Val::Struct { fields, rest: theirs } => {
                        for (name, v) in fields {
                            given.entry(name).or_insert(v);
                        }
                        rest = theirs;
                    }
                    Val::Refused(message, at) => rest = Some(Box::new(Val::Refused(message, at))),
                    _ => rest = Some(Box::new(Val::Refused("`..` takes a token set's other fields".into(), at.clone()))),
                }
            }
            return Val::Struct { fields: given, rest };
        }
        if let Some(refused) = o.get("refused").and_then(Json::as_str) {
            return Val::Refused(refused.to_string(), at);
        }
        if let Some(text) = o.get("text").and_then(Json::as_str) {
            return leaf(Leaf::Color(text.to_string()));
        }
        if let Some(n) = o.get("number").and_then(Json::as_f64) {
            return leaf(Leaf::Number(n));
        }
        if o.contains_key("full") {
            return leaf(Leaf::Full);
        }
        if let Some(f) = o.get("formula").and_then(Json::as_str) {
            return leaf(Leaf::Formula(f.to_string()));
        }
        if let Some(inner) = o.get("color") {
            return match self.eval(inner, env) {
                Val::Leaf { leaf: Leaf::Color(c), .. } => leaf(Leaf::Color(c)),
                refused @ Val::Refused(..) => refused,
                _ => Val::Refused("`Color(…)` holds a string".into(), at),
            };
        }
        for (key, form) in [("px", Leaf::Px as fn(f64) -> Leaf), ("pct", Leaf::Pct)] {
            if let Some(inner) = o.get(key) {
                return match self.eval(inner, env) {
                    Val::Leaf { leaf: Leaf::Number(n), .. } => leaf(form(n)),
                    refused @ Val::Refused(..) => refused,
                    _ => Val::Refused("a length holds a number".into(), at),
                };
            }
        }
        if let (Some(name), Some(value)) = (o.get("named"), o.get("value")) {
            return match (self.eval(name, env), self.eval(value, env)) {
                (Val::Leaf { leaf: Leaf::Color(name), .. }, Val::Leaf { leaf: value, .. }) => leaf(Leaf::Named(name, Box::new(value))),
                (refused @ Val::Refused(..), _) | (_, refused @ Val::Refused(..)) => refused,
                _ => Val::Refused("`Tokenized::token(…)` holds a token's name and its value".into(), at),
            };
        }
        if let Some(tones) = o.get("tones").and_then(Json::as_array) {
            let mut out: Vec<(String, Val)> = match o.get("base").map(|base| self.eval(base, env)) {
                None => Vec::new(),
                Some(Val::Tones(theirs)) => theirs,
                Some(refused @ Val::Refused(..)) => return refused,
                Some(_) => return Val::Refused("`.tone(…)` goes on a tone group".into(), at),
            };
            for tone in tones {
                let (key, value) = (tone[0].as_str().unwrap_or_default(), self.eval(&tone[1], env));
                match out.iter_mut().find(|(k, _)| k == key) {
                    Some(held) => held.1 = value,
                    None => out.push((key.to_string(), value)),
                }
            }
            return Val::Tones(out);
        }
        if let (Some(value), Some(field)) = (o.get("get"), o.get("field").and_then(Json::as_str)) {
            return self.eval(value, env).get(field, &at);
        }
        if let Some(param) = o.get("param").and_then(Json::as_str) {
            return env.params.get(param).cloned().unwrap_or_else(|| Val::Refused(format!("`{param}` has no value here"), at));
        }
        if let Some(path) = o.get("ref").and_then(Json::as_str) {
            let Some(item) = self.linked.theme_item(path, env.near).filter(|t| t.kind == ThemeItemKind::Const).cloned() else {
                return Val::Refused(format!("`{path}` isn't a const whose value is data"), at);
            };
            let params = HashMap::new();
            return self.eval(&item.json["value"], &Env { near: &item.module_path, file: &item.file, line: item.line, params: &params, depth: env.depth + 1 });
        }
        if let Some(path) = o.get("call").and_then(Json::as_str) {
            let args = list(node, "args").map(|a| self.eval(a, env)).collect();
            return self.call(path, args, false, env, node);
        }
        Val::Refused("this value can't be read".into(), at)
    }

    /// The value of a call. `computed`: a token set's own `computed` fn,
    /// which may be public.
    fn call(&mut self, path: &str, args: Vec<Val>, computed: bool, env: &Env, node: &Json) -> Val {
        let at = env.at(node);
        let item = self.linked.theme_item(path, env.near).cloned();
        match item {
            Some(item) if item.kind == ThemeItemKind::Theme && args.is_empty() => self.value_of(&item, env.depth + 1),
            Some(item) if item.kind == ThemeItemKind::Fn => {
                if flag(&item.json, "public") && !computed {
                    return Val::Refused(format!("`{path}` is public: a theme calls a `#[theme]` fn, or a private one of its own file"), at);
                }
                if item.file != *env.file && !computed {
                    return Val::Refused(format!("`{path}` is in another file: a theme calls a `#[theme]` fn, or a private one of its own file"), at);
                }
                let names: Vec<String> = list(&item.json, "params").filter_map(Json::as_str).map(str::to_string).collect();
                let params: HashMap<String, Val> = names.into_iter().zip(args).collect();
                self.eval(&item.json["value"], &Env { near: &item.module_path, file: &item.file, line: item.line, params: &params, depth: env.depth + 1 })
            }
            _ => Val::Refused(format!("`{path}` isn't a `#[theme]` fn or a private fn of this file whose value is data"), at),
        }
    }

    /// A token's value in the design file's form, and its kind.
    fn cell(&mut self, val: Val, kind: Option<&'static str>, names: &Named) -> Option<(Got, String)> {
        let name = names.slot.name();
        let (leaf, of, at) = match val {
            Val::Leaf { leaf, of, at } => (leaf, of, at),
            Val::Refused(message, at) => {
                self.problem(at, message);
                return None;
            }
            Val::Struct { .. } | Val::Tones(_) => {
                // The type's source wasn't read, so its value says it is a set.
                self.problem(names.place.clone(), format!("`{name}` holds a struct whose `#[derive(Tokens)]` source wasn't read"));
                return None;
            }
        };
        let said = kind.unwrap_or(match own_value(&leaf) {
            Leaf::Color(_) | Leaf::Formula(_) | Leaf::Named(..) => "color",
            Leaf::Number(_) => "number",
            Leaf::Px(_) | Leaf::Pct(_) | Leaf::Full => "length",
        });
        let cell = match leaf {
            Leaf::Formula(f) if said == "color" => names.formula(&f),
            Leaf::Named(token, value) if token == name => value_json(&value, said).map(Cell::Value),
            Leaf::Named(token, _) if said == "color" => Ok(Cell::Formula { text: names.spelled(&token), star: None }),
            leaf => value_json(&leaf, said).map(Cell::Value),
        };
        match cell {
            Ok(cell) => Some((Got { cell, of }, said.to_string())),
            Err(message) => {
                self.problem(at, format!("`{name}`: {message}"));
                None
            }
        }
    }

    // ---- the theme --------------------------------------------------------

    fn assemble(
        &mut self,
        path: &str,
        fns: &[Arc<ThemeItem>],
        set: TokenSet,
        cells: BTreeMap<String, Cells>,
        members: BTreeMap<String, Vec<String>>,
        shape: &Shape,
    ) -> Option<Done> {
        let first = fns.first()?;
        let base = self.base(path, fns, &set, &cells, &members);
        let chain = self.chain(base.as_deref());
        let mut theme = Theme {
            format: 3,
            kind: "theme".into(),
            name: path.to_string(),
            extends: base.as_ref().map(|b| b.read.theme.name.clone()),
            tokens: Default::default(),
            modes: OrderedMap::new(),
            default_mode: None,
            tones: OrderedMap::new(),
            derive: OrderedMap::new(),
        };
        for f in fns {
            let scheme = f.json["scheme"].as_str().map(str::to_string);
            theme.modes.insert(text(&f.json, "mode"), Mode { scheme, ..Mode::default() });
        }
        for f in fns {
            let Some(mode) = f.json["default_mode"].as_str() else { continue };
            if theme.default_mode.as_deref().is_some_and(|m| m != mode) {
                self.problem((f.file.clone(), f.line), "another mode of the theme gives another `default_mode`".into());
                return None;
            }
            if mode != "system" && !theme.modes.contains_key(mode) {
                self.problem((f.file.clone(), f.line), format!("the theme has no mode `{mode}` to start in"));
                return None;
            }
            theme.default_mode = Some(mode.to_string());
        }
        // One left out is the base's; the rule says otherwise here.
        if theme.default_mode.is_none() && chain.iter().any(|t| t.read.theme.default_mode.is_some()) {
            let has = |scheme: &str| theme.modes.values().any(|m| m.scheme.as_deref() == Some(scheme));
            let start = if has("light") && has("dark") { "system" } else { theme.modes.keys().next().unwrap_or_default() };
            theme.default_mode = Some(start.to_string());
        }

        for group in &shape.groups {
            let names = &members[&group.name];
            let tokens: Vec<String> =
                group.tokens.iter().map(|t| t.segments.join("-")).chain(group.computed.iter().map(|(t, _)| t.clone())).collect();
            let theirs = chain.iter().find_map(|t| t.read.theme.tones.get(&group.name)).map(|g| &g.tokens);
            let mut decl = ToneGroupDecl { tokens: tokens.clone(), members: OrderedMap::new() };
            if theirs.is_some_and(|t| t.iter().collect::<BTreeSet<_>>() == tokens.iter().collect()) {
                decl.tokens = Vec::new();
            }
            let known = base.as_ref().and_then(|b| b.members.get(&group.name));
            for member in names.iter().filter(|m| known.is_none_or(|k| !k.contains(m))) {
                decl.members.insert(member.clone(), Default::default());
            }
            theme.tones.insert(group.name.clone(), decl);
        }

        let slots: Vec<Slot> = {
            let mut all = Vec::new();
            for (group, tokens) in set.groups.iter() {
                all.extend(tokens.keys().map(|t| Slot::Token(set_token(group, t))));
            }
            for group in &shape.groups {
                let tokens = group.tokens.iter().map(|t| t.segments.join("-")).chain(group.computed.iter().map(|(t, _)| t.clone()));
                for token in tokens {
                    for member in &members[&group.name] {
                        all.push(Slot::Tone { group: group.name.clone(), member: member.clone(), token: token.clone() });
                    }
                }
            }
            all
        };
        let mut failed = false;
        let starred = starred(&slots, &cells);
        for slot in &slots {
            let theirs = |mode: &str| base.as_ref().and_then(|b| b.cells.get(mode)).and_then(|c| c.get(slot));
            // Each mode's own value; `None` where it is the base's.
            let own: Vec<(&String, Option<&Cell>)> = cells
                .iter()
                .map(|(mode, c)| {
                    let got = &c[slot];
                    // One no fn gave is the token struct's, the same in both.
                    let from_base = got.of.is_none() || got.of.as_ref() == base.as_ref().map(|b| &b.read.theme.name);
                    let taken = from_base && theirs(mode).is_some_and(|t| t.cell == got.cell);
                    (mode, (!taken).then_some(&got.cell))
                })
                .collect();
            let given: Vec<&Cell> = own.iter().filter_map(|(_, c)| *c).collect();
            let Some(one) = given.first() else { continue };
            // A mode's value in the base would win over a shared one here.
            let in_a_mode = chain.iter().any(|t| t.read.theme.modes.values().any(|m| mode_value(m, slot).is_some()));
            if given.len() == own.len() && given.iter().all(|c| c == one) && !in_a_mode {
                if let Cell::Value(v) = one {
                    put(&mut theme, None, slot, v.clone());
                    continue;
                }
            }
            let mut formulas: BTreeSet<&String> = BTreeSet::new();
            for (mode, cell) in &own {
                match cell {
                    Some(Cell::Value(v)) => put(&mut theme, Some(mode), slot, v.clone()),
                    // A value of the base's wins over a formula: what this
                    // one gives now is written in its place.
                    Some(Cell::Formula { .. }) if theirs(mode).is_some_and(|t| matches!(t.cell, Cell::Value(_))) => {
                        match color(&cells[*mode], &slot.name(), 0) {
                            Some(c) => put(&mut theme, Some(mode), slot, json!({ "color": c.to_hex() })),
                            None => failed = true,
                        }
                    }
                    Some(Cell::Formula { text, .. }) => {
                        formulas.insert(text);
                    }
                    None => {}
                }
            }
            for (mode, cell) in &own {
                if let (None, Some(Cell::Formula { text, .. }), false) = (cell, theirs(mode).map(|t| &t.cell), formulas.is_empty()) {
                    formulas.insert(text);
                }
            }
            match formulas.len() {
                0 => {}
                1 => {
                    let star = match slot {
                        Slot::Tone { group, token, .. } => starred.get(&(group.clone(), token.clone())),
                        Slot::Token(_) => None,
                    };
                    let (key, text) = match (star, slot, formulas.first()) {
                        (Some(text), Slot::Tone { group, token, .. }, _) => (format!("{group}.*.{token}"), text.clone()),
                        (_, _, Some(text)) => (slot.key(), (*text).clone()),
                        (_, _, None) => continue,
                    };
                    theme.derive.insert(key, text);
                }
                _ => {
                    let message = format!("the formula of `{}` isn't the same in every mode; make it a value in one of them", slot.name());
                    self.problem((first.file.clone(), first.line), message);
                    failed = true;
                }
            }
        }
        if failed {
            return None;
        }
        if base.is_some() {
            let same: Vec<String> =
                theme.tones.iter().filter(|(_, g)| g.tokens.is_empty() && g.members.is_empty()).map(|(name, _)| name.to_string()).collect();
            for name in same {
                theme.tones.remove(&name);
            }
        }
        let read = ReadTheme {
            krate: crate_of(first).to_string(),
            set,
            theme,
            fns: fns.iter().map(|f| (text(&f.json, "mode").to_string(), f.path())).collect(),
            file: first.file.clone(),
            line: first.line,
        };
        Some(Done { read, cells, members })
    }

    /// The other theme this one takes values from, mode for mode, when what
    /// `extends` means is what the fns say: the same modes, and every token
    /// and tone of the base's. Of several, the one that gives the most.
    fn base(&mut self, path: &str, fns: &[Arc<ThemeItem>], set: &TokenSet, cells: &BTreeMap<String, Cells>, members: &BTreeMap<String, Vec<String>>) -> Option<Rc<Done>> {
        let mut from: BTreeMap<&String, usize> = BTreeMap::new();
        for got in cells.values().flat_map(Cells::values) {
            if let Some(of) = got.of.as_ref().filter(|of| *of != path) {
                *from.entry(of).or_default() += 1;
            }
        }
        let mut from: Vec<(&String, usize)> = from.into_iter().collect();
        from.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
        let names: BTreeMap<String, String> = set.tokens().into_iter().collect();
        from.into_iter().find_map(|(name, _)| {
            let base = self.theme(name)?;
            let same_modes = base.cells.keys().eq(cells.keys());
            let schemes = fns.iter().all(|f| f.json["scheme"].is_string() || self.scheme(&base, text(&f.json, "mode")).is_none());
            let tokens = base.read.set.tokens().iter().all(|(t, kind)| names.get(t) == Some(kind));
            let tones = base.members.iter().all(|(g, theirs)| members.get(g).is_some_and(|m| theirs.iter().all(|t| m.contains(t))));
            let has = |slot: &Slot| cells.values().all(|c| c.contains_key(slot));
            let all = base.cells.values().flat_map(BTreeMap::keys).all(has);
            (same_modes && schemes && tokens && tones && all).then_some(base)
        })
    }

    /// `base` and the themes it extends, nearest first.
    fn chain(&self, base: Option<&Done>) -> Vec<Rc<Done>> {
        let mut out = Vec::new();
        let mut at = base.map(|b| b.read.theme.name.clone());
        while let Some(done) = at.and_then(|name| self.done.get(&name).cloned().flatten()) {
            at = done.read.theme.extends.clone();
            out.push(done);
        }
        out
    }

    fn scheme(&self, base: &Done, mode: &str) -> Option<String> {
        self.chain(Some(base)).iter().find_map(|t| t.read.theme.modes.get(mode)?.scheme.clone())
    }
}

/// How a formula names tokens, for the token it is the value of.
struct Named<'n> {
    slot: &'n Slot,
    /// The names of the token set it is in start with this.
    scope: &'n str,
    prefix: &'n str,
    groups: &'n [GroupDecl],
    members: &'n BTreeMap<String, Vec<String>>,
    /// The mode's fn.
    place: &'n At,
}

impl Named<'_> {
    fn formula(&self, text: &str) -> Result<Cell, String> {
        let parsed = Formula::parse(text)?;
        let mut stars = false;
        let mut write = |star: bool| {
            parsed.write(&mut |path, own| {
                let name = kebab(path);
                Ok(match (own, self.slot) {
                    (true, Slot::Tone { group, member, .. }) => {
                        stars = true;
                        format!("{group}.{}.{name}", if star { "*" } else { member })
                    }
                    (true, Slot::Token(_)) => join(self.scope, &name),
                    (false, _) => self.spelled(&join(self.prefix, &name)),
                })
            })
        };
        let (text, star) = (write(false)?, write(true)?);
        Ok(Cell::Formula { text, star: stars.then_some(star) })
    }

    /// The token `name`, as `group.tone.token` when it is a tone's.
    fn spelled(&self, name: &str) -> String {
        for group in self.groups {
            let Some(rest) = name.strip_prefix(&group.name).and_then(|r| r.strip_prefix('-')) else { continue };
            for member in self.members.get(&group.name).into_iter().flatten() {
                if let Some(token) = rest.strip_prefix(member.as_str()).and_then(|r| r.strip_prefix('-')) {
                    return format!("{}.{member}.{token}", group.name);
                }
            }
        }
        name.to_string()
    }
}

/// A named value's own.
fn own_value(leaf: &Leaf) -> &Leaf {
    match leaf {
        Leaf::Named(_, value) => own_value(value),
        leaf => leaf,
    }
}

fn value_json(leaf: &Leaf, kind: &str) -> Result<Json, String> {
    // A whole number is written as one, as a design file does.
    let number = |n: f64| if n.fract() == 0.0 && n.abs() < 1e15 { json!(n as i64) } else { json!(n) };
    match (kind, leaf) {
        ("color", Leaf::Color(c)) => match runtime_shared::color::parse(c) {
            Ok(rgba) => Ok(json!({ "color": Srgb8::from(rgba).to_hex() })),
            Err(e) => Err(format!("`{c}` isn't a colour: {e}")),
        },
        ("length", Leaf::Px(n) | Leaf::Number(n)) => Ok(json!({ "px": number(*n) })),
        ("length", Leaf::Pct(n)) => Ok(json!({ "percent": number(*n) })),
        ("length", Leaf::Full) => Ok(json!({ "full": true })),
        ("number", Leaf::Number(n)) => Ok(json!({ "number": number(*n) })),
        (kind, Leaf::Named(_, value)) => value_json(value, kind),
        (kind, _) => Err(format!("this isn't a {kind}")),
    }
}

/// `(group, token)` → its one `*` formula, where every tone that has a
/// formula for the token has that one.
fn starred(slots: &[Slot], cells: &BTreeMap<String, Cells>) -> BTreeMap<(String, String), String> {
    let mut found: BTreeMap<(String, String), BTreeSet<Option<&String>>> = BTreeMap::new();
    for slot in slots {
        let Slot::Tone { group, token, .. } = slot else { continue };
        for got in cells.values().filter_map(|c| c.get(slot)) {
            if let Cell::Formula { star, .. } = &got.cell {
                found.entry((group.clone(), token.clone())).or_default().insert(star.as_ref());
            }
        }
    }
    found.into_iter().filter(|(_, texts)| texts.len() == 1).filter_map(|(key, texts)| Some((key, texts.into_iter().next()??.clone()))).collect()
}

fn mode_value<'m>(mode: &'m Mode, slot: &Slot) -> Option<&'m Json> {
    match slot {
        Slot::Token(t) => mode.tokens.get(t),
        Slot::Tone { group, member, token } => mode.tones.get(group)?.get(member)?.get(token),
    }
}

/// Set `slot`'s value, in every mode or in one.
fn put(theme: &mut Theme, mode: Option<&str>, slot: &Slot, value: Json) {
    match (mode, slot) {
        (None, Slot::Token(t)) => {
            theme.tokens.insert(t.clone(), value);
        }
        (None, Slot::Tone { group, member, token }) => {
            let Some(group) = theme.tones.get_mut(group) else { return };
            if group.members.get(member).is_none() {
                group.members.insert(member.clone(), Default::default());
            }
            if let Some(values) = group.members.get_mut(member) {
                values.insert(token.clone(), value);
            }
        }
        (Some(mode), slot) => {
            let Some(mode) = theme.modes.get_mut(mode) else { return };
            match slot {
                Slot::Token(t) => mode.tokens.insert(t.clone(), value),
                Slot::Tone { group, member, token } => {
                    mode.tones.entry(group.clone()).or_default().entry(member.clone()).or_default().insert(token.clone(), value)
                }
            };
        }
    }
}

/// The colour a mode gives the token `name`.
fn color(cells: &Cells, name: &str, depth: usize) -> Option<Srgb8> {
    if depth > MAX_DEPTH {
        return None;
    }
    let (_, got) = cells.iter().find(|(slot, _)| slot.name() == name)?;
    match &got.cell {
        Cell::Value(v) => Srgb8::parse(v["color"].as_str()?),
        Cell::Formula { text, .. } => {
            let get = &mut |token: &str| color(cells, token, depth + 1).ok_or_else(|| format!("`{token}` has no colour"));
            ModelFormula::parse(text).ok()?.eval(None, get).ok()
        }
    }
}
