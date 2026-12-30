//! T-6 (spec 3868 §8.4): mounting a library through the interpreter
//! against the same screens written as Rust.
//!
//! The workload is the showcase home screen (`fixtures/showcase`: two
//! Cards, three Badges, a Tabs with a `for`, a slot, a template with a
//! `select`, a route link) mounted `COPIES` times on the in-process test
//! host. The Rust twin calls the glue builders `ui!` lowers to, with the
//! same sheets (built once, as a `stylesheet!` static is) and constant
//! props: what generated Rust does at best, so the ratio is an upper
//! bound. The interpreted side includes compiling the revision (every
//! expression, action and sheet), which a mounted library pays once.
//!
//! Ignored by default. Run it in release with instrumentation off for the
//! reported number:
//!
//! ```sh
//! cargo test -p design-live --release --test mount_bench -- --ignored --nocapture
//! ```

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use design_live::sheet::{self, Fallbacks};
use design_live::theme::{self, LiveTheme};
use design_live::v3::{Host, Interpreter, Revision};
use design_manifest::Manifest;
use design_model::v3::{self, Definition, Library, ResolvedTheme, Theme, TokenSet};
use host_mock::Harness;
use runtime_core::{Element, IconData};
use runtime_shared::{AccessibilityProps, Role, StyleApplication, StyleSheet};
use runtime_vocabulary::glue::{self, IntoElement};
use runtime_world::Value;

const COPIES: usize = 50;
const ROUNDS: usize = 15;

/// `T6_ROUNDS` overrides the round count: a long run to profile.
fn rounds() -> usize {
    std::env::var("T6_ROUNDS").ok().and_then(|r| r.parse().ok()).unwrap_or(ROUNDS)
}

fn manifest() -> &'static Manifest {
    static M: OnceLock<Manifest> = OnceLock::new();
    M.get_or_init(design_manifest::generate)
}

fn fixture(name: &str) -> String {
    std::fs::read_to_string(format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

fn brand() -> ResolvedTheme {
    let mut lib = Library::new();
    lib.add(Theme::load(&fixture("brand.theme.json")).unwrap(), TokenSet::load(&fixture("tokens.json")).unwrap());
    v3::resolve("brand", &lib, manifest()).0.unwrap()
}

fn showcase() -> BTreeMap<String, Definition> {
    [
        ("app::Badge", "badge.component.json"),
        ("app::Card", "showcase/card.component.json"),
        ("app::Tabs", "showcase/tabs.component.json"),
        ("design/home.screen.json", "showcase/home.screen.json"),
    ]
    .into_iter()
    .map(|(k, f)| (k.to_string(), Definition::load(&fixture(f)).unwrap()))
    .collect()
}

// ---- the Rust twin ------------------------------------------------------------

type Sheets = BTreeMap<String, Rc<StyleSheet>>;

struct Twin {
    badge: Sheets,
    card: Sheets,
    tabs: Sheets,
    home: Sheets,
    x: IconData,
}

fn a11y(f: impl FnOnce(&mut AccessibilityProps)) -> AccessibilityProps {
    let mut a = AccessibilityProps::default();
    f(&mut a);
    a
}

/// A test id as the interpreter gives one: the instance's node id, then
/// the node's own (`b_tag/remove`). Interned, as `ui!`'s literal ids are
/// static.
fn id(instance: &str, node: &str) -> &'static str {
    thread_local!(static IDS: RefCell<std::collections::HashMap<String, &'static str>> = RefCell::default());
    let key = format!("{instance}/{node}");
    IDS.with(|ids| *ids.borrow_mut().entry(key.clone()).or_insert_with(|| Box::leak(key.into_boxed_str())))
}

fn badge(t: &Twin, at: &str, label: &str, tone: &str, remove: Option<&str>) -> Element {
    let mut kids = vec![glue::text(Value::Const(label.to_string()))
        .with_style(StyleApplication::new(t.badge["label"].clone()))
        .test_id(id(at, "label"))
        .into_element()];
    if let Some(remove_label) = remove {
        let label = remove_label.to_string();
        let icon = glue::icon(t.x).size(12.0).test_id(id(at, "remove_icon")).into_element();
        kids.push(
            glue::pressable(vec![icon], || {})
                .with_style(StyleApplication::new(t.badge["close"].clone()))
                .accessibility(a11y(|a| a.label = Some(label)))
                .test_id(id(at, "remove"))
                .into_element(),
        );
    }
    glue::view(kids)
        .with_style(StyleApplication::new(t.badge["root"].clone()).with("tone", tone.to_string()))
        .test_id(id(at, "root"))
        .into_element()
}

fn card(t: &Twin, at: &str, title: &str, elevated: bool, children: Vec<Element>, footer: Option<Element>) -> Element {
    let heading = glue::text(Value::Const(title.to_string()))
        .with_style(StyleApplication::new(t.card["title"].clone()))
        .accessibility(a11y(|a| {
            a.heading_level = Some(2);
            a.role = Some(Role::Header);
        }))
        .test_id(id(at, "title"))
        .into_element();
    let mut kids = vec![heading];
    kids.extend(children);
    if let Some(f) = footer {
        kids.push(glue::view(vec![f]).test_id(id(at, "footer")).into_element());
    }
    let arm = if elevated { "on" } else { "off" };
    glue::view(kids)
        .with_style(StyleApplication::new(t.card["root"].clone()).with("elevated", arm))
        .test_id(id(at, "root"))
        .into_element()
}

fn tabs(t: &Twin, at: &str, list: &[(&str, &str)], active: &str) -> Element {
    let rows = list
        .iter()
        .map(|(tab, label)| {
            let text = glue::text(Value::Const(label.to_string())).test_id(id(at, "tab_label")).into_element();
            let arm = if *tab == active { "on" } else { "off" };
            glue::pressable(vec![text], || {})
                .with_style(StyleApplication::new(t.tabs["tab"].clone()).with("active", arm))
                .accessibility(a11y(|a| a.role = Some(Role::Tab)))
                .test_id(id(at, "tab"))
                .into_element()
        })
        .collect();
    glue::view(rows)
        .with_style(StyleApplication::new(t.tabs["row"].clone()))
        .accessibility(a11y(|a| a.role = Some(Role::TabList)))
        .test_id(id(at, "row"))
        .into_element()
}

fn home(t: &Twin) -> Element {
    let badges = card(
        t,
        "badges",
        "Badges",
        true,
        vec![
            badge(t, "b_new", "New", "primary", None),
            badge(t, "b_err", "Failed", "danger", None),
            badge(t, "b_tag", "Draft", "neutral", Some("Remove draft")),
        ],
        None,
    );
    let link = runtime_vocabulary::builders::link()
        .url("/about")
        .on_activate(|| {})
        .children(vec![glue::text(Value::Const("About this library".to_string())).test_id("about_text").into_element()])
        .test_id("about_link")
        .build();
    let note = glue::text(Value::Const(format!("Showing {} notes", if true { "usage" } else { "overview" })))
        .with_style(StyleApplication::new(t.home["muted"].clone()))
        .test_id("note")
        .into_element();
    let tabs = tabs(t, "tabs", &[("overview", "Overview"), ("usage", "Usage")], "usage");
    let tabs_card = card(t, "tabs_card", "Tabs", false, vec![tabs, note], Some(link));
    glue::view(vec![badges, tabs_card]).with_style(StyleApplication::new(t.home["page"].clone())).test_id("page").into_element()
}

// ---- the measurement ----------------------------------------------------------

/// Mount one screen on a fresh test host; the time from building it to
/// the flushed mount. Each screen gets its own host so the copies' test
/// ids never meet (the Robot reports a duplicate id, which would time
/// its logging).
fn mount(build: impl FnOnce() -> Element) -> Duration {
    host_mock::pump::install_scheduler();
    let h = Harness::new();
    h.world.enter(|| {
        let _ = theme::install(LiveTheme::new(&brand_cached(), manifest()).unwrap());
    });
    let start = Instant::now();
    let element = h.world.enter(build);
    let realized = h.mount(element);
    h.flush();
    let took = start.elapsed();
    drop(realized);
    took
}

/// `COPIES` screens, mounted one after another.
fn mount_copies(mut build: impl FnMut() -> Element) -> Duration {
    (0..COPIES).map(|_| mount(&mut build)).sum()
}

fn brand_cached() -> ResolvedTheme {
    thread_local!(static B: ResolvedTheme = brand());
    B.with(Clone::clone)
}

fn median(mut v: Vec<Duration>) -> Duration {
    v.sort();
    v[v.len() / 2]
}

#[test]
#[ignore = "benchmark: run in release with --ignored --nocapture"]
fn t6_interpreted_mount_against_rust() {
    let defs = showcase();
    let fallbacks: Fallbacks = brand_cached().mode("light").unwrap().values.clone();
    let sheets = |path: &str| sheet::build_sheets(&defs[path], manifest(), &fallbacks).unwrap();
    let twin = Twin {
        badge: sheets("app::Badge"),
        card: sheets("app::Card"),
        tabs: sheets("app::Tabs"),
        home: sheets("design/home.screen.json"),
        x: design_live::v3::prims::icon("lucide::x").or_else(|| design_live::v3::prims::icon("x")).unwrap_or_else(|| {
            panic!("the lucide x icon is registered")
        }),
    };
    let m = Rc::new(manifest().clone());
    let rev = Revision {
        definitions: defs.clone(),
        root: "design/home.screen.json".into(),
        theme: Some(brand_cached()),
        routes: BTreeMap::from([("home".into(), "/".into()), ("about".into(), "/about".into())]),
        natives: BTreeMap::new(),
    };

    let mut rust = Vec::new();
    let mut interpreted = Vec::new();
    let mut warm = Vec::new();
    let mut one = Vec::new();
    for round in 0..rounds() + 2 {
        let r = mount_copies(|| home(&twin));
        // A fresh revision for the first copy: the compile (expressions
        // parsed, sheets built) is in the time, once.
        let fresh = RefCell::new(None::<Interpreter>);
        let i = mount_copies(|| {
            let mut f = fresh.borrow_mut();
            let interp = f.get_or_insert_with(|| {
                Interpreter::still(rev.clone(), m.clone(), &Host::default(), Rc::new(RefCell::new(Vec::new()))).unwrap()
            });
            interp.root(&BTreeMap::new())
        });
        // The same with the revision compiled before the clock starts:
        // what each further instance costs.
        let interp = Interpreter::still(rev.clone(), m.clone(), &Host::default(), Rc::new(RefCell::new(Vec::new()))).unwrap();
        let _ = mount(|| interp.root(&BTreeMap::new()));
        let w = mount_copies(|| interp.root(&BTreeMap::new()));
        // One screen from a fresh revision: the compile a studio pays.
        let o = mount(|| {
            let interp = Interpreter::still(rev.clone(), m.clone(), &Host::default(), Rc::new(RefCell::new(Vec::new()))).unwrap();
            interp.root(&BTreeMap::new())
        });
        // The first two rounds warm caches (sheets' premint, allocator).
        if round >= 2 {
            rust.push(r);
            interpreted.push(i);
            warm.push(w);
            one.push(o);
        }
    }
    let ms = |d: Duration| d.as_secs_f64() * 1e3;
    let (r, i, w, o) = (median(rust), median(interpreted), median(warm), median(one));
    println!(
        "T-6: {COPIES} showcase home screens, median of {}: rust {:.2} ms, interpreted {:.2} ms ({:.2}x), \
         interpreted with the revision compiled {:.2} ms ({:.2}x); one screen from a fresh revision {:.2} ms",
        rounds(),
        ms(r),
        ms(i),
        ms(i) / ms(r),
        ms(w),
        ms(w) / ms(r),
        ms(o),
    );
    assert!(i.as_secs_f64() <= 2.0 * r.as_secs_f64(), "the §8.4 goal is within 2x of Rust");
}
