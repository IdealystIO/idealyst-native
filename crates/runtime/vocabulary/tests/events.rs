//! T-20 (docs/specs/3868-design-primitives.md §5.13): `Event<T>`, a
//! component's typed output, from the author's side. Each binding a caller
//! can write delivers the payload, an unset event does nothing and leaves a
//! primitive's optional handler unattached, and the event's lifetime is its
//! caller's. What must not compile is in `event_compile_fail.rs`.

use std::cell::RefCell;
use std::rc::Rc;

use host_mock::Harness;
use runtime_macros::{component, jsx, ui};
use runtime_vocabulary::glue::{signal, Element, Event, Handler, IntoElement};
use runtime_world::{collect_owned, World};

/// The events a `Canvas` was built with, for the test to emit.
#[derive(Clone, Copy)]
struct Outputs {
    change: Event<bool>,
    dragged: Event<(f32, f32)>,
    placed: Event<(i32, i32, i32)>,
    remove: Event<()>,
    open: Event<()>,
}

thread_local! {
    static OUTPUTS: RefCell<Option<Outputs>> = const { RefCell::new(None) };
    static CALLS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

fn outputs() -> Outputs {
    OUTPUTS.with(|o| o.borrow().expect("a Canvas was built"))
}

fn heard(what: impl Into<String>) {
    CALLS.with(|c| c.borrow_mut().push(what.into()));
}

fn take_heard() -> Vec<String> {
    CALLS.with(|c| std::mem::take(&mut *c.borrow_mut()))
}

fn blank() -> Element {
    runtime_vocabulary::glue::view(Vec::new()).into_element()
}

/// `open` is taken by the prop, so its event is spelled with `on_`.
#[component]
fn Canvas(
    open: bool,
    /// Bound as `on_change`.
    change: Event<bool>,
    #[prop(args(x, y))] dragged: Event<(f32, f32)>,
    #[prop(args(x, y, z))] placed: Event<(i32, i32, i32)>,
    remove: Event<()>,
    on_open: Event<()>,
) -> Element {
    let _ = open;
    OUTPUTS.with(|o| *o.borrow_mut() = Some(Outputs { change, dragged, placed, remove, open: on_open }));
    blank()
}

/// Run `f` as a build in a fresh world and keep the world alive.
fn build(f: impl FnOnce()) -> World {
    take_heard();
    let world = World::new();
    world.enter(f);
    world
}

#[test]
fn a_closure_gets_the_payload() {
    let _w = build(|| {
        let _: Element = ui! {
            Canvas(on_change = move |v| heard(format!("change {}", !v)), on_open = move || heard("open"))
        };
    });
    outputs().change.emit(true);
    outputs().open.emit(());
    assert_eq!(take_heard(), ["change false", "open"]);
}

/// The closure's argument count picks between a tuple's fields and the tuple.
#[test]
fn a_tuple_payload_arrives_by_field_or_whole() {
    let _w = build(|| {
        let _: Element = ui! {
            Canvas(
                on_dragged = move |x, y| heard(format!("{}", x.max(y))),
                on_placed = move |x, y, z| heard(format!("{}", x + y + z)),
            )
        };
    });
    outputs().dragged.emit((1.5, 2.5));
    outputs().placed.emit((1, 2, 3));
    assert_eq!(take_heard(), ["2.5", "6"]);

    let _w = build(|| {
        let _: Element = ui! {
            Canvas(
                on_dragged = move |(x, y)| heard(format!("{}", x + y)),
                on_placed = move |p| heard(format!("{p:?}")),
            )
        };
    });
    outputs().dragged.emit((1.5, 2.5));
    outputs().placed.emit((1, 2, 3));
    assert_eq!(take_heard(), ["4", "(1, 2, 3)"]);
}

#[test]
fn a_closure_with_no_argument_ignores_the_payload() {
    let _w = build(|| {
        let _: Element = ui! {
            Canvas(on_change = move || heard("changed"), on_dragged = move || heard("moved"))
        };
    });
    outputs().change.emit(true);
    outputs().dragged.emit((0.0, 0.0));
    assert_eq!(take_heard(), ["changed", "moved"]);
}

#[test]
fn a_callback_or_an_option_of_one_fills_an_event() {
    let _w = build(|| {
        let cb: Rc<dyn Fn(bool)> = Rc::new(|v| heard(format!("cb {v}")));
        let by_field: Handler<dyn Fn(f32, f32)> = Rc::new(|x, y| heard(format!("{x} {y}")));
        let none: Option<Rc<dyn Fn()>> = None;
        let some: Option<Rc<dyn Fn()>> = Some(Rc::new(|| heard("some")));
        let _: Element = ui! {
            Canvas(on_change = cb, on_dragged = by_field, on_remove = none, on_open = some)
        };
    });
    let o = outputs();
    o.change.emit(true);
    o.dragged.emit((1.0, 2.0));
    assert!(!o.remove.is_set(), "`None` leaves the event unset");
    o.open.emit(());
    assert_eq!(take_heard(), ["cb true", "1 2", "some"]);
}

/// Forwards its own events to a `Canvas`.
#[component]
fn Frame(change: Event<bool>, dragged: Event<(f32, f32)>, remove: Event<()>) -> Element {
    ui! { Canvas(on_change = change, on_dragged = dragged, on_remove = remove) }
}

#[test]
fn a_components_own_event_fills_a_childs() {
    let _w = build(|| {
        let _: Element = ui! {
            Frame(on_change = move |v| heard(format!("{v}")), on_dragged = move |x, _y| heard(format!("{x}")))
        };
    });
    let o = outputs();
    o.change.emit(true);
    o.dragged.emit((3.0, 4.0));
    assert!(!o.remove.is_set(), "an unset event stays unset when forwarded");
    assert_eq!(take_heard(), ["true", "3"]);
}

/// Callback props as they were before `Event`.
#[component]
fn Legacy(
    #[prop(default = Rc::new(|_: bool| {}) as Rc<dyn Fn(bool)>)] on_change: Rc<dyn Fn(bool)>,
    on_press: Option<Rc<dyn Fn()>>,
    on_drag: Option<Rc<dyn Fn(f32, f32)>>,
) -> Element {
    on_change(true);
    heard(format!("press {}, drag {}", on_press.is_some(), on_drag.is_some()));
    if let Some(drag) = on_drag {
        drag(1.0, 2.0);
    }
    blank()
}

#[component]
fn Adapter(change: Event<bool>, press: Event<()>, dragged: Event<(f32, f32)>) -> Element {
    ui! { Legacy(on_change = change, on_press = press, on_drag = dragged) }
}

#[test]
fn an_event_fills_a_callback_prop_and_an_unset_one_an_empty_option() {
    let _w = build(|| {
        let _: Element = ui! {
            Adapter(
                on_change = move |v| heard(format!("{v}")),
                on_dragged = move |x, y| heard(format!("{x} {y}")),
            )
        };
    });
    assert_eq!(take_heard(), ["true", "press false, drag true", "1 2"]);
}

#[test]
fn an_unset_event_emits_nothing() {
    let _w = build(|| {
        let _: Element = ui! { Canvas(open = true) };
    });
    let o = outputs();
    assert!(!o.change.is_set() && !o.remove.is_set());
    o.change.emit(true);
    o.dragged.emit((1.0, 1.0));
    o.remove.emit(());
    assert!(take_heard().is_empty());
}

/// Bindings `jsx!` takes: the same ones.
#[test]
fn jsx_binds_events_the_same_way() {
    let _w = build(|| {
        let cb: Rc<dyn Fn()> = Rc::new(|| heard("remove"));
        let _: Element = jsx! {
            <Canvas
                on_change={move |v| heard(format!("change {}", !v))}
                on_dragged={move |x, y| heard(format!("{}", x + y))}
                on_open={move || heard("open")}
                on_remove={cb}
            />
        };
    });
    let o = outputs();
    o.change.emit(true);
    o.dragged.emit((1.0, 2.0));
    o.open.emit(());
    o.remove.emit(());
    assert_eq!(take_heard(), ["change false", "3", "open", "remove"]);
}

/// An explicit props struct writes the field as the caller binds it.
#[runtime_macros::props]
#[derive(Default)]
pub struct PanelProps {
    pub title: String,
    #[prop(args(open))]
    pub on_toggle: Event<bool>,
}

#[component]
fn Panel(props: PanelProps) -> Element {
    props.on_toggle.emit(true);
    heard(props.title.get());
    blank()
}

#[test]
fn an_explicit_props_struct_takes_an_event_field() {
    let _w = build(|| {
        let _: Element = ui! { Panel(title = "t", on_toggle = move |v| heard(format!("{v}"))) };
    });
    assert_eq!(take_heard(), ["true", "t"]);
}

/// A handler made by the binding may create state, as one made with
/// `handle` does: a plain closure's `signal()` would panic here.
#[test]
fn a_bound_closure_can_create_state_when_it_runs() {
    let _w = build(|| {
        let _: Element = ui! {
            Canvas(on_change = move |v| {
                let made = signal(v);
                heard(format!("{}", made.get()));
            })
        };
    });
    outputs().change.emit(true);
    assert_eq!(take_heard(), ["true"]);
}

#[test]
#[should_panic(expected = "idealyst[stale-signal-handle]")]
fn emitting_after_the_callers_scope_is_gone_panics_as_stale() {
    let world = World::new();
    let ((), caller) = world.enter(|| {
        collect_owned(|| {
            let _: Element = ui! { Canvas(on_change = move |_| heard("late")) };
        })
    });
    drop(caller);
    outputs().change.emit(true);
}

/// An app's own data type named `Event` has no type argument, so it stays
/// ordinary data: wrapped, and named as declared.
mod app {
    use super::*;

    #[derive(Clone, Default, PartialEq, Debug)]
    pub struct Event {
        pub title: String,
    }

    #[component]
    pub fn EventRow(event: Event) -> super::Element {
        let event: runtime_vocabulary::glue::Reactive<Event> = event;
        super::heard(event.get().title);
        super::blank()
    }
}

#[test]
fn an_apps_own_event_type_is_untouched() {
    use app::{Event, EventRow};
    let _w = build(|| {
        let _: Element = ui! { EventRow(event = Event { title: "standup".into() }) };
    });
    assert_eq!(take_heard(), ["standup"]);
}

/// docs/component-patterns.md's emit, busy, result loop.
#[component]
fn Form(busy: bool, error: Option<String>, #[prop(required)] submit: Event<String>) -> Element {
    submit.emit("ana".into());
    heard(format!("busy {}, error {:?}", busy.get(), error.get()));
    blank()
}

#[test]
fn a_mutation_carries_an_events_outcome_back_down() {
    use runtime_vocabulary::glue::{mutation, Concurrency};
    use runtime_vocabulary::rx;
    let _w = build(|| {
        let save = mutation(|name: String| async move {
            heard(format!("save {name}"));
            Err::<(), String>("taken".into())
        })
        .concurrency(Concurrency::IgnoreWhileBusy);
        let (run, busy, failed) = (save.clone(), save.clone(), save);
        let _: Element = ui! {
            Form(
                on_submit = move |form| run.trigger(form),
                busy = rx!(busy.loading()),
                error = rx!(failed.error().map(|e| e.to_string())),
            )
        };
    });
    assert!(take_heard().iter().any(|l| l.starts_with("busy")));
}

// ---------------------------------------------------------------------------
// Primitives
// ---------------------------------------------------------------------------

/// Gives its events to primitives' handlers, required and optional.
#[component]
fn Controls(
    remove: Event<()>,
    change: Event<bool>,
    volume: Event<f32>,
    rename: Event<String>,
    hover: Event<bool>,
    scrolled: Event<(f32, f32)>,
) -> Element {
    ui! {
        view(on_hover = hover) {
            pressable(on_click = remove) { text { "x" } }
            button(label = "x", on_click = remove)
            toggle(value = true, on_change = change)
            slider(value = 0.5, on_change = volume)
            text_input(value = String::new(), on_change = rename)
            scroll_view(on_scroll = scrolled) { text { "x" } }
        }
    }
}

#[test]
fn an_event_fills_a_primitives_handler() {
    take_heard();
    let h = Harness::new();
    let tree = h.world.enter(|| {
        ui! {
            Controls(
                on_remove = move || heard("remove"),
                on_change = move |v| heard(format!("change {v}")),
                on_volume = move |v| heard(format!("volume {v}")),
                on_rename = move |v: String| heard(format!("rename {v}")),
                on_hover = move |v| heard(format!("hover {v}")),
                on_scrolled = move |x, y| heard(format!("scroll {x} {y}")),
            )
        }
    });
    let _mounted = h.mount(tree);
    h.press_handler(0)();
    let press = h.shared.button_presses.borrow()[0].clone();
    press();
    h.toggle_change(0)(false);
    h.slider_change(0)(0.25);
    h.text_input_change(0)("new".into());
    let hover = h.shared.hover_handlers.borrow()[0].1.clone();
    hover(true);
    h.scroll_handler(0).expect("a bound event attaches")(1.0, 2.0);
    assert_eq!(
        take_heard(),
        ["remove", "remove", "change false", "volume 0.25", "rename new", "hover true", "scroll 1 2"]
    );
}

/// A listener that does nothing still changes hit testing and scroll
/// routing, so an event nobody bound must not install one.
#[test]
fn an_unset_event_leaves_an_optional_handler_unattached() {
    let h = Harness::new();
    let tree = h.world.enter(|| ui! { Controls() });
    let _mounted = h.mount(tree);
    assert!(h.shared.hover_handlers.borrow().is_empty(), "no hover listener");
    assert!(h.scroll_handler(0).is_none(), "no scroll listener");
    // The required ones exist and do nothing.
    h.press_handler(0)();
    h.toggle_change(0)(false);
}

#[component]
fn JsxControls(remove: Event<()>, hover: Event<bool>) -> Element {
    jsx! { <view on_hover={hover}><button label="x" on_click={remove} /></view> }
}

#[test]
fn jsx_gives_an_event_to_a_primitive() {
    take_heard();
    let h = Harness::new();
    let tree = h.world.enter(|| ui! { JsxControls(on_remove = move || heard("remove")) });
    let _mounted = h.mount(tree);
    let press = h.shared.button_presses.borrow()[0].clone();
    press();
    assert_eq!(take_heard(), ["remove"]);
    assert!(h.shared.hover_handlers.borrow().is_empty());
}

/// The robot's Props table lists an event as the caller binds it, and says
/// whether it is bound.
#[test]
fn the_inspector_lists_an_event_by_its_bound_name() {
    use runtime_vocabulary::robot_methods::{component_props, list_components};
    let h = Harness::new();
    let tree = h.world.enter(|| ui! { JsxControls(on_remove = move || heard("remove")) });
    let _mounted = h.mount(tree);
    let instance = list_components().into_iter().find(|c| c.name == "JsxControls").expect("registered").id;
    let props = component_props(instance).expect("props");
    let rows: Vec<_> = props.iter().map(|p| (p.name, p.value.clone())).collect();
    assert_eq!(rows, [("on_remove", Some("Some(<callback>)".into())), ("on_hover", Some("None".into()))]);
}
