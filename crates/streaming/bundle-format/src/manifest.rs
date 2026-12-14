//! What a bundle requires of an app, what an app provides, and whether
//! they fit.
//!
//! The release build writes a bundle's [`Requires`] into the bundle
//! (`idealyst.requires`, a custom section the signature covers). The app
//! builds its [`Provides`] at run time from what it registered
//! (`remote_host::remote::provides`). [`check`] compares them, before a
//! bundle runs or before an app downloads one.
//!
//! The rule is a subset: every component, prop, host function, remote
//! component and plugin point the bundle uses must be in the app, with the
//! same shape. Shapes
//! are text (`runtime_vocabulary::remote::shape`), equal when the types
//! cross the same way; `?` stands for a type whose shape isn't known, and
//! matches anything. So an app that adds a component or a prop still runs
//! every older bundle, and a bundle that starts using something newer
//! fails only on the apps that lack it, each problem named.

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};

/// What a bundle uses from an app.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Requires {
    /// App components it builds: name → each prop some call site sets → its shape.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub components: BTreeMap<String, BTreeMap<String, String>>,
    /// Host functions it calls: import name (`path#schema`) → signature shape.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub host_fns: BTreeMap<String, String>,
    /// Remote components it provides: name → parameters in order.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub remote: BTreeMap<String, Vec<Param>>,
    /// Types it can read as context: name → shape. Every `#[derive(Remote)]`
    /// type compiled into the bundle, used or not, so a mismatch here is a
    /// warning (see [`Problem::is_error`]).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub contexts: BTreeMap<String, String>,
    /// Plugin points it implements: point path → implementation name →
    /// the point's parameters in order, as the bundle was compiled against
    /// them.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub points: BTreeMap<String, BTreeMap<String, Vec<Param>>>,
}

/// What an app offers bundles. The same maps as [`Requires`], for
/// everything the app registered.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Provides {
    /// The value codec (`CODEC_VERSION`).
    pub codec: u32,
    pub components: BTreeMap<String, BTreeMap<String, String>>,
    pub host_fns: BTreeMap<String, String>,
    pub remote: BTreeMap<String, Vec<Param>>,
    pub contexts: BTreeMap<String, String>,
    /// The plugin points it offers: path → parameters in order. Left out of
    /// the JSON when empty, so an app that offers none keeps the id it
    /// had before points existed.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub points: BTreeMap<String, Vec<Param>>,
}

/// The version of the compatibility rule: what [`check`] decides for a
/// given bundle and app. Part of every [`Provides::id`], and recorded in
/// every answer computed elsewhere (a resolution service, a precomputed
/// file), so an app never acts on an answer an older or newer rule gave.
///
/// Bump it whenever [`check`] or [`shapes_match`] can decide differently
/// for some input — a new problem kind that is an error, a shape that
/// matches where it didn't. A new field in [`Provides`] changes the ids by
/// itself.
///
/// - 2: plugin points ([`Problem::MissingPoint`], [`Problem::PointShape`]).
pub const RULE: u32 = 2;

impl Provides {
    /// The manifest's id: the SHA-256 (hex) of its canonical JSON together
    /// with [`RULE`]. Two app builds that offer bundles the same things
    /// have the same id, so an answer computed for one serves the other;
    /// an app can send its id instead of its manifest.
    ///
    /// Canonical because every map is a `BTreeMap` (sorted keys) and
    /// `serde_json` writes struct fields in declaration order with one
    /// escaping: the same value always gives the same bytes, on any
    /// platform. So the order of the fields in [`Provides`] is part of
    /// the id — reordering them changes every id (the regression test
    /// `the_id_is_stable` pins one).
    pub fn id(&self) -> String {
        self.id_under(RULE)
    }

    fn id_under(&self, rule: u32) -> String {
        #[derive(Serialize)]
        struct Keyed<'a> {
            rule: u32,
            provides: &'a Provides,
        }
        crate::content_hash(&serde_json::to_vec(&Keyed { rule, provides: self }).expect("a manifest serializes"))
    }
}

/// One parameter of a remote component: its name and shape.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Param {
    pub name: String,
    pub shape: String,
}

/// One way a bundle doesn't fit an app. Serialized with its `kind`
/// (`missing-component`, …), for answers sent to apps and the console.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Problem {
    /// The bundle was built with another value codec.
    Codec { bundle: u32, app: u32 },
    /// The bundle builds an app component the app doesn't have.
    MissingComponent { component: String },
    /// The bundle sets a prop the app's component doesn't have.
    MissingProp { component: String, prop: String },
    /// A prop crosses differently.
    PropShape { component: String, prop: String, bundle: String, app: String },
    /// The bundle calls a host function the app doesn't export (`changed`:
    /// the app exports one by that path with another signature).
    MissingHostFn { path: String, changed: bool },
    /// A host function's arguments or result cross differently.
    HostFnShape { path: String, bundle: String, app: String },
    /// The app mounts a remote component with parameters the bundle's
    /// doesn't take.
    RemoteParams { component: String, bundle: String, app: String },
    /// A context type crosses differently (a warning: the bundle may never
    /// read it).
    ContextShape { name: String, bundle: String, app: String },
    /// The bundle implements a plugin point the app doesn't offer.
    MissingPoint { point: String, name: String },
    /// The bundle implements a point the app offers, compiled against other
    /// parameters (an older or newer version of the point).
    PointShape { point: String, name: String, bundle: String, app: String },
}

impl Problem {
    /// Whether the bundle can't run on the app. The one warning is a
    /// context type, which the bundle lists whether or not it reads it.
    pub fn is_error(&self) -> bool {
        !matches!(self, Problem::ContextShape { .. })
    }
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Problem::Codec { bundle, app } => {
                write!(f, "the bundle uses value codec {bundle}, the app codec {app}")
            }
            Problem::MissingComponent { component } => write!(f, "the app has no component `{component}`"),
            Problem::MissingProp { component, prop } => {
                write!(f, "`{component}` has no prop `{prop}` in the app")
            }
            Problem::PropShape { component, prop, bundle, app } => {
                write!(f, "`{component}.{prop}`: the bundle sends `{bundle}`, the app takes `{app}`")
            }
            Problem::MissingHostFn { path, changed: false } => write!(f, "the app has no host function `{path}`"),
            Problem::MissingHostFn { path, changed: true } => {
                write!(f, "host function `{path}`: the app's has another signature")
            }
            Problem::HostFnShape { path, bundle, app } => {
                write!(f, "host function `{path}`: the bundle calls `{bundle}`, the app has `{app}`")
            }
            Problem::RemoteParams { component, bundle, app } => {
                write!(f, "remote component `{component}`: the app sends `{app}`, the bundle takes `{bundle}`")
            }
            Problem::ContextShape { name, bundle, app } => {
                write!(f, "context `{name}`: the bundle reads `{bundle}`, the app provides `{app}`")
            }
            Problem::MissingPoint { point, name } => {
                write!(f, "the bundle implements plugin point `{point}` (as `{name}`), which the app doesn't offer")
            }
            Problem::PointShape { point, name, bundle, app } => {
                write!(f, "plugin point `{point}` (`{name}`): the app sends `{app}`, the bundle takes `{bundle}`")
            }
        }
    }
}

/// Every way `requires` (a bundle built with value codec `codec`) doesn't
/// fit `provides`. Empty of errors ([`Problem::is_error`]) means the bundle
/// runs on that app.
pub fn check(requires: &Requires, codec: u32, provides: &Provides) -> Vec<Problem> {
    let mut out = Vec::new();
    if codec != provides.codec {
        out.push(Problem::Codec { bundle: codec, app: provides.codec });
    }
    for (component, props) in &requires.components {
        let Some(app_props) = provides.components.get(component) else {
            out.push(Problem::MissingComponent { component: component.clone() });
            continue;
        };
        for (prop, shape) in props {
            match app_props.get(prop) {
                None => out.push(Problem::MissingProp { component: component.clone(), prop: prop.clone() }),
                Some(app) if !shapes_match(shape, app) => out.push(Problem::PropShape {
                    component: component.clone(),
                    prop: prop.clone(),
                    bundle: shape.clone(),
                    app: app.clone(),
                }),
                Some(_) => {}
            }
        }
    }
    for (import, shape) in &requires.host_fns {
        let path = import.rsplit_once('#').map_or(import.as_str(), |(p, _)| p);
        match provides.host_fns.get(import) {
            None => {
                let changed = provides.host_fns.keys().any(|k| k.rsplit_once('#').is_some_and(|(p, _)| p == path));
                out.push(Problem::MissingHostFn { path: path.to_string(), changed });
            }
            Some(app) if !shapes_match(shape, app) => out.push(Problem::HostFnShape {
                path: path.to_string(),
                bundle: shape.clone(),
                app: app.clone(),
            }),
            Some(_) => {}
        }
    }
    // Only the remote components this app mounts: a bundle may provide
    // more, and the app may mount others from other bundles.
    for (component, params) in &requires.remote {
        let Some(app) = provides.remote.get(component) else { continue };
        if !params_match(params, app) {
            out.push(Problem::RemoteParams {
                component: component.clone(),
                bundle: param_list(params),
                app: param_list(app),
            });
        }
    }
    for (name, shape) in &requires.contexts {
        if let Some(app) = provides.contexts.get(name) {
            if !shapes_match(shape, app) {
                out.push(Problem::ContextShape { name: name.clone(), bundle: shape.clone(), app: app.clone() });
            }
        }
    }
    // Every point a bundle implements must be one the app offers: an
    // implementation of anything else could never be mounted, and a bundle
    // the app installs for its points is refused whole rather than half.
    for (point, implementations) in &requires.points {
        for (name, params) in implementations {
            match provides.points.get(point) {
                None => out.push(Problem::MissingPoint { point: point.clone(), name: name.clone() }),
                Some(app) if !params_match(params, app) => out.push(Problem::PointShape {
                    point: point.clone(),
                    name: name.clone(),
                    bundle: param_list(params),
                    app: param_list(app),
                }),
                Some(_) => {}
            }
        }
    }
    out
}

/// Whether two parameter lists cross the same way: the same names in the
/// same order, each pair of shapes matching ([`shapes_match`]).
pub fn params_match(a: &[Param], b: &[Param]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.name == y.name && shapes_match(&x.shape, &y.shape))
}

/// `(name: shape, …)`, for problems and the app's own messages.
pub fn param_list(params: &[Param]) -> String {
    let parts: Vec<String> = params.iter().map(|p| format!("{}: {}", p.name, p.shape)).collect();
    format!("({})", parts.join(", "))
}

/// Whether two shapes describe the same crossing: equal, where `?` on
/// either side matches one whole term on the other.
pub fn shapes_match(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let (mut i, mut j) = (0, 0);
    loop {
        match (a.get(i), b.get(j)) {
            (None, None) => return true,
            (Some(b'?'), _) if j < b.len() => {
                i += 1;
                j = skip_term(b, j);
            }
            (_, Some(b'?')) if i < a.len() => {
                j += 1;
                i = skip_term(a, i);
            }
            (Some(x), Some(y)) if x == y => {
                i += 1;
                j += 1;
            }
            _ => return false,
        }
    }
}

/// The end of the term starting at `at`: up to the first separator or
/// closing bracket outside any brackets it opens.
fn skip_term(s: &[u8], mut at: usize) -> usize {
    let mut depth = 0usize;
    while let Some(&c) = s.get(at) {
        match c {
            b'<' | b'(' | b'{' | b'[' => depth += 1,
            b'>' | b')' | b'}' | b']' if depth == 0 => return at,
            b'>' | b')' | b'}' | b']' => depth -= 1,
            b',' | b';' | b'|' if depth == 0 => return at,
            // `->` inside a term is part of it; at depth 0 it ends the
            // arguments, which a term never spans.
            b'-' if depth == 0 && s.get(at + 1) == Some(&b'>') => return at,
            _ => {}
        }
        at += 1;
    }
    at
}

#[cfg(test)]
mod tests {
    use super::*;

    fn props(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    fn app() -> Provides {
        let mut p = Provides { codec: 2, ..Default::default() };
        p.components.insert("ui::Card".into(), props(&[("title", "reactive<str>"), ("tone", "key<ToneRef>"), ("children", "list<Element>")]));
        p.host_fns.insert("app::sort#00000000000000aa".into(), "fn(list<u32>)->list<u32>".into());
        p.remote.insert("shop::Offer".into(), vec![Param { name: "id".into(), shape: "u64".into() }]);
        p.contexts.insert("app::Prefs".into(), "Prefs{dark:bool}".into());
        p
    }

    fn params(pairs: &[(&str, &str)]) -> Vec<Param> {
        pairs.iter().map(|(n, s)| Param { name: n.to_string(), shape: s.to_string() }).collect()
    }

    /// A bundle's implementations are checked against the points the app
    /// offers: one the app doesn't offer, or offers with other parameters,
    /// is an error naming the point and the implementation.
    #[test]
    fn point_requires_checked_against_provides() {
        let mut app = app();
        app.points.insert("ui::Tab".into(), params(&[("title", "str"), ("width", "signal<f32>")]));
        let mut r = Requires::default();
        let tab = r.points.entry("ui::Tab".into()).or_default();
        tab.insert("pr".into(), params(&[("title", "str"), ("width", "signal<f32>")]));
        tab.insert("old".into(), params(&[("title", "str")]));
        tab.insert("swapped".into(), params(&[("width", "signal<f32>"), ("title", "str")]));
        r.points.entry("ui::Gone".into()).or_default().insert("x".into(), vec![]);
        let text: Vec<String> = check(&r, 2, &app).iter().map(|p| p.to_string()).collect();
        assert_eq!(
            text,
            [
                "the bundle implements plugin point `ui::Gone` (as `x`), which the app doesn't offer",
                "plugin point `ui::Tab` (`old`): the app sends `(title: str, width: signal<f32>)`, the bundle takes `(title: str)`",
                "plugin point `ui::Tab` (`swapped`): the app sends `(title: str, width: signal<f32>)`, the bundle takes `(width: signal<f32>, title: str)`",
            ]
        );
        assert!(check(&r, 2, &app).iter().all(Problem::is_error));
        r.points.remove("ui::Gone");
        r.points.get_mut("ui::Tab").unwrap().retain(|name, _| name == "pr");
        assert_eq!(check(&r, 2, &app), vec![], "an implementation of an offered point, as offered, fits");
    }

    /// An app that offers no points keeps its id's JSON (the field is left
    /// out); one that offers a point has another id.
    #[test]
    fn points_change_the_id_only_when_offered() {
        let json = serde_json::to_string(&app()).unwrap();
        assert!(!json.contains("points"), "{json}");
        let mut p = app();
        p.points.insert("ui::Tab".into(), vec![]);
        assert_ne!(p.id(), app().id());
    }

    #[test]
    fn a_bundle_using_a_subset_fits() {
        let mut r = Requires::default();
        r.components.insert("ui::Card".into(), props(&[("title", "reactive<str>")]));
        r.host_fns.insert("app::sort#00000000000000aa".into(), "fn(list<u32>)->list<u32>".into());
        r.remote.insert("shop::Offer".into(), vec![Param { name: "id".into(), shape: "u64".into() }]);
        // A remote component the app doesn't mount is the bundle's business.
        r.remote.insert("shop::Extra".into(), vec![]);
        assert_eq!(check(&r, 2, &app()), vec![]);
    }

    #[test]
    fn each_mismatch_is_named() {
        let mut r = Requires::default();
        r.components.insert("ui::Card".into(), props(&[("title", "reactive<f64>"), ("elevation", "u8")]));
        r.components.insert("ui::Chart".into(), props(&[]));
        r.host_fns.insert("app::sort#00000000000000bb".into(), "fn(list<u32>)->list<u32>".into());
        r.host_fns.insert("app::gone#0000000000000001".into(), "fn()->()".into());
        r.remote.insert("shop::Offer".into(), vec![Param { name: "id".into(), shape: "str".into() }]);
        r.contexts.insert("app::Prefs".into(), "Prefs{dark:bool,size:u8}".into());
        let problems = check(&r, 3, &app());
        let text: Vec<String> = problems.iter().map(|p| p.to_string()).collect();
        assert_eq!(
            text,
            [
                "the bundle uses value codec 3, the app codec 2",
                "`ui::Card` has no prop `elevation` in the app",
                "`ui::Card.title`: the bundle sends `reactive<f64>`, the app takes `reactive<str>`",
                "the app has no component `ui::Chart`",
                "the app has no host function `app::gone`",
                "host function `app::sort`: the app's has another signature",
                "remote component `shop::Offer`: the app sends `(id: u64)`, the bundle takes `(id: str)`",
                "context `app::Prefs`: the bundle reads `Prefs{dark:bool,size:u8}`, the app provides `Prefs{dark:bool}`",
            ]
        );
        assert_eq!(problems.iter().filter(|p| !p.is_error()).count(), 1, "only the context is a warning");
    }

    #[test]
    fn an_unknown_shape_matches_one_whole_term() {
        assert!(shapes_match("list<?>", "list<opt<(u32,str)>>"));
        assert!(shapes_match("(?,u8)", "(Person{a:u8},u8)"));
        assert!(shapes_match("fn(?)->bool", "fn(list<u8>)->bool"));
        assert!(shapes_match("?", "Person{a:u8}"));
        assert!(!shapes_match("(?,u8)", "(str,u16)"));
        assert!(!shapes_match("list<?>", "opt<u8>"));
        assert!(!shapes_match("Person{a:u8}", "Person{a:u8,b:u8}"));
    }

    /// The id is the hash of the canonical JSON with the rule version: the
    /// same on every platform and run, so a device, the CLI and a server
    /// agree on it. Pinned: a change here means every registered manifest
    /// and precomputed answer stops matching the apps that use them.
    #[test]
    fn the_id_is_stable() {
        assert_eq!(app().id(), "4411cd89be0c2b980a881c176e08185c545bedcd0910dc3b148a4c5ff4d2d8a1");
        assert_eq!(app().id(), app().clone().id());
    }

    /// Anything a bundle could be checked against changes the id, and so
    /// does the rule: an answer is never reused across either.
    #[test]
    fn the_id_follows_the_manifest_and_the_rule() {
        let base = app().id();
        let mut p = app();
        p.codec = 3;
        assert_ne!(p.id(), base);
        let mut p = app();
        p.components.get_mut("ui::Card").unwrap().insert("elevation".into(), "u8".into());
        assert_ne!(p.id(), base);
        let mut p = app();
        p.host_fns.insert("app::sort#00000000000000aa".into(), "fn(list<u64>)->list<u32>".into());
        assert_ne!(p.id(), base);
        let mut p = app();
        p.remote.get_mut("shop::Offer").unwrap()[0].shape = "u32".into();
        assert_ne!(p.id(), base);
        let mut p = app();
        p.contexts.clear();
        assert_ne!(p.id(), base);
        assert_ne!(app().id_under(RULE + 1), base);
    }

    /// Problems cross to apps and the console as JSON, tagged by kind.
    #[test]
    fn problems_round_trip() {
        let p = Problem::MissingHostFn { path: "app::gone".into(), changed: true };
        let json = serde_json::to_string(&p).unwrap();
        assert_eq!(json, r#"{"kind":"missing-host-fn","path":"app::gone","changed":true}"#);
        assert_eq!(serde_json::from_str::<Problem>(&json).unwrap(), p);
    }

    #[test]
    fn requires_round_trips_and_omits_what_is_empty() {
        let mut r = Requires::default();
        r.components.insert("ui::Card".into(), props(&[("title", "reactive<str>")]));
        let json = serde_json::to_string(&r).unwrap();
        assert_eq!(json, r#"{"components":{"ui::Card":{"title":"reactive<str>"}}}"#);
        assert_eq!(serde_json::from_str::<Requires>(&json).unwrap(), r);
    }
}
