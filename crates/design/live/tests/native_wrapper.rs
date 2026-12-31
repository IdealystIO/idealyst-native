//! Native nodes inside a wrapper (spec 3868 WP-X6a, T-36): a hand-written
//! component's event passes its values to the wrapper's actions, and a bound
//! prop follows its value without rebuilding the component. The same tests
//! run natively and on wasm32:
//!
//!   cargo test -p design-live --test native_wrapper
//!   scripts/wasm-test-headless.sh -p design-live --test native_wrapper

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;

use design_live::theme::{self, LiveTheme};
use design_live::v3::{self as live, DefinitionView, Host, Interpreter, RegisteredAction, Revision, V};
use design_manifest::Manifest;
use design_model::v3::{self, Definition, Library, ResolvedTheme, Theme, TokenSet};
use host_mock::Harness;
use runtime_core::{component, signal, ui, Element, Event, PropControl, Reactive, Signal, VariantEnum};
use runtime_scene::Realized;
use serde_json::{json, Value as Json};

#[cfg(target_arch = "wasm32")]
wasm_bindgen_test::wasm_bindgen_test_configure!(run_in_browser);

/// A test that runs on both targets.
macro_rules! both_targets {
    ($(#[$doc:meta])* fn $name:ident() $body:block) => {
        $(#[$doc])*
        #[cfg_attr(not(target_arch = "wasm32"), test)]
        #[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
        fn $name() $body
    };
}

// ---- hand-written components -------------------------------------------------

/// A choice with no `PropControl`, as a `component_styles!` axis is.
#[derive(Clone, Copy, Default, PartialEq)]
pub enum Size {
    Sm,
    #[default]
    Md,
    Lg,
}

impl VariantEnum for Size {
    fn as_variant_str(self) -> &'static str {
        match self {
            Size::Sm => "sm",
            Size::Md => "md",
            Size::Lg => "lg",
        }
    }
    fn all_variants() -> &'static [Self] {
        &[Size::Sm, Size::Md, Size::Lg]
    }
}

/// A choice with a control of its own.
#[derive(Clone, Copy, Default, PartialEq, PropControl)]
pub enum Mood {
    #[default]
    Calm,
    Happy,
}

/// A payload type with no control.
pub struct Opaque;

#[component]
pub fn Emitter(
    on_text: Event<String>,
    on_number: Event<f32>,
    on_size: Event<Size>,
    on_mood: Event<Mood>,
    on_pair: Event<(f32, f32)>,
    on_two: Option<Rc<dyn Fn(String, bool)>>,
    on_done: Event<()>,
    on_opaque: Event<Opaque>,
) -> Element {
    let two = on_two.clone();
    ui! {
        view {
            button(label = "text", on_click = move || on_text.emit("typed".to_string()))
            button(label = "number", on_click = move || on_number.emit(2.5))
            button(label = "size", on_click = move || on_size.emit(Size::Lg))
            button(label = "mood", on_click = move || on_mood.emit(Mood::Happy))
            button(label = "pair", on_click = move || on_pair.emit((1.0, 2.0)))
            button(label = "two", on_click = move || { if let Some(f) = two.as_ref() { f("x".to_string(), true) } })
            button(label = "done", on_click = move || on_done.emit(()))
            button(label = "opaque", on_click = move || on_opaque.emit(Opaque))
        }
    }
}

thread_local! {
    static COUNTERS: Cell<usize> = const { Cell::new(0) };
}

/// Holds state of its own: the count, and the `level` signal it may write.
#[component]
pub fn Counter(
    label: String,
    #[prop(static)] kind: String,
    note: Option<Reactive<String>>,
    size: Reactive<Size>,
    level: Signal<f32>,
) -> Element {
    COUNTERS.with(|c| c.set(c.get() + 1));
    let count = signal(0);
    let has_note = note.is_some();
    let note = note.unwrap_or_else(|| Reactive::Static(String::new()));
    ui! {
        view {
            text { move || format!("label={}", label.get()) }
            text { move || format!("kind={kind}") }
            text { move || format!("count={}", count.get()) }
            text { move || format!("note={has_note}:{}", note.get()) }
            text { move || format!("size={}", size.get().as_variant_str()) }
            text { move || format!("level={}", level.get()) }
            button(label = "bump", on_click = move || count.set(count.get() + 1))
            button(label = "raise", on_click = move || level.set(99.0))
        }
    }
}

// ---- harness ---------------------------------------------------------------

/// The wasm catalog is a table the web build writes from the module's
/// exports; a test binary reads its own.
#[cfg(target_arch = "wasm32")]
fn install_catalog() {
    use js_sys::{Function, Object, Reflect};
    use wasm_bindgen::{JsCast, JsValue};
    let exports: Object = wasm_bindgen::exports().unchecked_into();
    let mut previews = Vec::new();
    for name in Object::keys(&exports).iter() {
        let name = name.as_string().unwrap();
        if !name.starts_with("__idealyst_table_preview__") {
            continue;
        }
        let export: Function = Reflect::get(&exports, &JsValue::from_str(&name)).unwrap().unchecked_into();
        let addr = export.call0(&JsValue::UNDEFINED).unwrap().as_f64().unwrap() as u32 as usize;
        // SAFETY: a preview export returns its `&'static PreviewFn`
        // (`__preview_fn_entry!`).
        previews.push(unsafe { &*(addr as *const runtime_core::previews::PreviewFn) });
    }
    runtime_core::previews::install_table(&previews);
}

fn path(name: &str) -> String {
    #[cfg(target_arch = "wasm32")]
    install_catalog();
    live::native_nodes().into_iter().find(|p| p.ends_with(&format!("::{name}"))).unwrap_or_else(|| panic!("{name} is in the catalog"))
}

fn manifest() -> Rc<Manifest> {
    Rc::new(design_manifest::generate())
}

fn brand(m: &Manifest) -> ResolvedTheme {
    let mut lib = Library::new();
    lib.add(
        Theme::load(include_str!("fixtures/brand.theme.json")).unwrap(),
        TokenSet::load(include_str!("fixtures/tokens.json")).unwrap(),
    );
    let (theme, diags) = v3::resolve("brand", &lib, m);
    assert!(!design_model::has_errors(&diags), "{diags:?}");
    theme.expect("brand resolves")
}

/// A component that is one native node, with the wrapper's `props`.
fn wrapper(name: &str, props: Json, node_props: Json) -> Revision {
    let at = path(name);
    let def = json!({"format": 3, "kind": "component", "name": "Wrap", "props": props, "uses": ["log"],
        "body": [{"id": "it", "c": at, "native": true, "props": node_props}]});
    let def = Definition::load(&def.to_string()).unwrap();
    let mut rev = Revision::single("app::Wrap", def, Some(brand(&manifest())));
    rev.natives.insert(at, node_props.as_object().unwrap().keys().cloned().collect());
    rev
}

struct Mounted {
    h: Harness,
    revision: Signal<Revision>,
    props: Signal<BTreeMap<String, V>>,
    _realized: Realized<host_mock::Node>,
}

fn mount(rev: Revision, props: BTreeMap<String, V>, host: Host) -> Mounted {
    host_mock::pump::install_scheduler();
    let h = Harness::new();
    // As in the studio's frames: the web backend's lists, inside the page.
    h.shared.splice.set(true);
    let m = manifest();
    let (element, revision, props) = h.world.enter(|| {
        let _ = theme::install(LiveTheme::new(rev.theme.as_ref().unwrap(), &m).unwrap());
        let (revision, props) = (signal(rev), signal(props));
        let (r, p) = (revision.read_only(), props.read_only());
        (ui! { view { DefinitionView(revision = r, manifest = m, props = p, host = host) } }, revision, props)
    });
    let realized = h.mount(element);
    h.flush();
    Mounted { h, revision, props, _realized: realized }
}

impl Mounted {
    fn text(&self) -> String {
        self.h.live_roots().into_iter().map(|n| self.h.live_tree(n)).collect()
    }

    fn has(&self, want: &str) {
        let text = self.text();
        assert!(text.contains(&format!("text {want:?}")), "{want}:\n{text}");
    }

    fn press(&self, label: &str) {
        self.h.world.enter(|| self.h.press_labelled(label));
        self.h.flush();
    }

    /// The next save of the wrapper, whose body is `body` with each `"it"` its
    /// native node.
    fn save(&self, body: Json) {
        fn place(nodes: &mut Json, it: &Json) {
            for node in nodes.as_array_mut().into_iter().flatten() {
                if node == "it" {
                    *node = it.clone();
                }
                if let Some(children) = node.get_mut("children") {
                    place(children, it);
                }
            }
        }
        let mut next = self.h.world.enter(|| self.revision.with_untracked(Revision::clone));
        let def = next.definitions.get_mut("app::Wrap").unwrap();
        let mut json = serde_json::to_value(&*def).unwrap();
        let it = serde_json::to_value(def.find("it").expect("the native node")).unwrap();
        json["body"] = body;
        place(&mut json["body"], &it);
        *def = Definition::load(&json.to_string()).unwrap();
        self.h.world.enter(|| self.revision.set(next));
        self.h.flush();
    }

    fn set(&self, name: &str, value: V) {
        let mut next = self.h.world.enter(|| self.props.with_untracked(BTreeMap::clone));
        next.insert(name.to_string(), value);
        self.h.world.enter(|| self.props.set(next));
        self.h.flush();
    }
}

fn text_v(s: &str) -> V {
    V::Text(s.to_string())
}

// ---- events ----------------------------------------------------------------

type Heard = Rc<RefCell<Vec<(String, Vec<V>)>>>;

fn emitting() -> (Revision, Host, Heard) {
    let event = |name: &str, tys: Json| json!({"name": name, "type": {"event": tys}, "optional": true});
    let rev = wrapper(
        "Emitter",
        json!([
            event("on_text", json!(["text"])),
            event("on_number", json!(["number"])),
            event("on_size", json!([{"choice": ["sm", "md", "lg"]}])),
            event("on_mood", json!([{"choice": ["Calm", "Happy"]}])),
            json!({"name": "on_pair", "type": {"event": ["number", "number"]}, "args": ["x", "y"], "optional": true}),
            json!({"name": "on_two", "type": {"event": ["text", "bool"]}, "args": ["a", "b"], "optional": true}),
            event("on_done", json!([])),
            event("on_opaque", json!([])),
        ]),
        json!({
            "on_text": {"emit": "on_text"},
            "on_number": {"emit": "on_number", "args": [{"arg": 0}]},
            "on_size": {"emit": "on_size"},
            "on_mood": {"emit": "on_mood"},
            "on_pair": [{"emit": "on_pair"}, {"action": "log", "args": [{"arg": 1}, {"arg": 0}]}],
            "on_two": {"emit": "on_two"},
            "on_done": {"emit": "on_done"},
            "on_opaque": [{"action": "log", "args": [{"arg": 0}]}, {"emit": "on_opaque"}],
        }),
    );
    let heard: Heard = Rc::default();
    let (h, a) = (heard.clone(), heard.clone());
    let log = RegisteredAction { args: Vec::new(), run: Rc::new(move |args: &[V]| a.borrow_mut().push(("log".into(), args.to_vec()))) };
    let host = Host {
        on_emit: Some(Rc::new(move |name: &str, args: &[V]| h.borrow_mut().push((name.to_string(), args.to_vec())))),
        actions: BTreeMap::from([("log".to_string(), log)]),
        ..Host::default()
    };
    (rev, host, heard)
}

both_targets! {
    /// A preview handler took no arguments, so every value a component
    /// emitted was lost before the wrapper's actions.
    fn regression_4372_a_native_events_values_reach_the_wrappers_actions() {
        let (rev, host, heard) = emitting();
        let m = mount(rev, BTreeMap::new(), host);
        let choice = |c: &str| V::Choice(c.to_string());
        let cases: [(&str, Vec<(&str, Vec<V>)>); 7] = [
            ("text", vec![("on_text", vec![text_v("typed")])]),
            ("number", vec![("on_number", vec![V::Number(2.5)])]),
            ("size", vec![("on_size", vec![choice("lg")])]),
            ("mood", vec![("on_mood", vec![choice("Happy")])]),
            ("pair", vec![("on_pair", vec![V::Number(1.0), V::Number(2.0)]), ("log", vec![V::Number(2.0), V::Number(1.0)])]),
            ("two", vec![("on_two", vec![text_v("x"), V::Bool(true)])]),
            ("done", vec![("on_done", vec![])]),
        ];
        for (button, want) in cases {
            heard.borrow_mut().clear();
            m.press(button);
            let want: Vec<_> = want.into_iter().map(|(n, a)| (n.to_string(), a)).collect();
            assert_eq!(*heard.borrow(), want, "{button}");
        }
    }
}

both_targets! {
    fn a_value_with_no_control_passes_nothing_and_is_noted() {
        let (rev, host, heard) = emitting();
        let notes = Rc::new(RefCell::new(Vec::new()));
        let m = mount(rev.clone(), BTreeMap::new(), host.clone());
        m.press("opaque");
        assert_eq!(*heard.borrow(), [("log".to_string(), vec![V::Unset]), ("on_opaque".to_string(), vec![])]);
        drop(m);

        let n = notes.clone();
        let h = Harness::new();
        let element = h.world.enter(|| {
            let interp = Interpreter::still(rev, manifest(), &host, n).unwrap_or_else(|p| panic!("{}", p.join("\n")));
            interp.root(&BTreeMap::new())
        });
        let _realized = h.mount(element);
        let said: Vec<_> = notes.borrow().iter().filter(|n| n.contains("has no control here")).cloned().collect();
        assert_eq!(said.len(), 1, "{:?}", notes.borrow());
        assert!(said[0].contains("`it.on_opaque`"), "{said:?}");
    }
}

// ---- bound values ------------------------------------------------------------

fn counting(initial: &[(&str, V)]) -> Mounted {
    COUNTERS.with(|c| c.set(0));
    let prop = |name: &str, ty: Json| json!({"name": name, "type": ty, "optional": true});
    let rev = wrapper(
        "Counter",
        json!([
            prop("label", json!("text")),
            prop("kind", json!("text")),
            prop("note", json!("text")),
            prop("size", json!({"choice": ["sm", "md", "lg"]})),
            prop("level", json!("number")),
        ]),
        json!({
            "label": {"prop": "label"},
            "kind": {"prop": "kind"},
            "note": {"prop": "note"},
            "size": {"prop": "size"},
            "level": {"prop": "level"},
        }),
    );
    let props = initial.iter().map(|(k, v)| (k.to_string(), v.clone())).collect();
    mount(rev, props, Host::default())
}

fn builds() -> usize {
    COUNTERS.with(Cell::get)
}

both_targets! {
    /// UC-2: a node added beside a component rebuilt it, so its own state was
    /// lost; one added at the root of the body wasn't drawn at all.
    fn regression_a_node_added_beside_a_component_keeps_its_state() {
        let m = counting(&[("label", text_v("a"))]);
        let text = |id: &str| json!({"id": id, "c": "text", "props": {"content": {"text": id}}});
        m.press("bump");
        m.save(json!([text("above"), "it", text("below")]));
        for want in ["count=1", "above", "below"] {
            m.has(want);
        }
        assert_eq!(builds(), 1);

        // Inside a node, too. Moving into it is a new place for the component.
        m.save(json!([{"id": "box", "c": "view", "children": ["it"]}]));
        m.press("bump");
        m.save(json!([{"id": "box", "c": "view", "children": [text("first"), "it", text("last")]}]));
        for want in ["count=1", "first", "last"] {
            m.has(want);
        }
        m.save(json!([{"id": "box", "c": "view", "children": ["it", text("first")]}]));
        m.has("count=1");
        assert!(!m.text().contains("last"), "{}", m.text());
        assert_eq!(builds(), 2);
    }
}

both_targets! {
    /// Every bound value rebuilt the component, so its own state was lost.
    fn regression_4372_a_bound_prop_keeps_the_components_state() {
        let m = counting(&[
            ("label", text_v("a")),
            ("kind", text_v("k")),
            ("size", V::Choice("sm".into())),
            ("level", V::Number(1.0)),
        ]);
        m.press("bump");
        m.press("bump");
        m.set("label", text_v("b"));
        m.set("size", V::Choice("lg".into()));
        m.set("level", V::Number(5.0));
        for want in ["label=b", "size=lg", "level=5", "count=2", "kind=k"] {
            m.has(want);
        }
        assert_eq!(builds(), 1);

        // A `#[prop(static)]` value needs a new component.
        m.set("kind", text_v("z"));
        for want in ["kind=z", "count=0", "label=b", "level=5", "size=lg"] {
            m.has(want);
        }
        assert_eq!(builds(), 2);
    }
}

both_targets! {
    /// Setting or unsetting an `Option<Reactive<T>>` prop is a new component;
    /// changing a set one is not.
    fn an_optional_reactive_prop_rebuilds_only_when_it_is_set_or_unset() {
        let m = counting(&[("label", text_v("a"))]);
        m.has("note=false:");
        m.press("bump");
        m.set("note", text_v("one"));
        m.has("note=true:one");
        assert_eq!(builds(), 2);
        m.press("bump");
        m.set("note", text_v("two"));
        m.has("note=true:two");
        m.has("count=1");
        assert_eq!(builds(), 2);
        m.set("note", V::Unset);
        m.has("note=false:");
        assert_eq!(builds(), 3);
    }
}

both_targets! {
    /// A component that writes its own signal prop keeps what it wrote until
    /// the wrapper's value changes.
    fn a_components_own_write_stands_until_the_value_changes() {
        let m = counting(&[("label", text_v("a")), ("level", V::Number(1.0))]);
        m.press("raise");
        m.has("level=99");
        m.set("label", text_v("b"));
        m.has("level=99");
        m.set("level", V::Number(3.0));
        m.has("level=3");
        assert_eq!(builds(), 1);
    }
}
