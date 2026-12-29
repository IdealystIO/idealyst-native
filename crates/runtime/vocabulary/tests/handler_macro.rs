//! T-20 and D-46 (docs/specs/3868-design-primitives.md §5.13): `handler!`,
//! an event handler written as data. Every row of the handler table runs
//! with its payload, in a component's prop, a primitive's handler and on its
//! own. What it refuses is in `event_ui/` and in `macros-expand`'s unit
//! tests.

use std::cell::RefCell;
use std::rc::Rc;

use host_mock::Harness;
use runtime_macros::{component, handler, jsx, ui};
use runtime_vocabulary::glue::{signal, Element, Event, IntoElement, Signal};
use runtime_world::World;

thread_local! {
    static CALLS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static FIRE: RefCell<Option<Fire>> = const { RefCell::new(None) };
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

#[derive(Clone, Debug, PartialEq)]
struct Contact {
    id: u32,
    name: String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Mode {
    Edit,
}

/// A child's events, for the test to emit.
#[derive(Clone, Copy)]
struct Fire {
    press: Event<()>,
    change: Event<bool>,
    moved: Event<(f32, f32)>,
    pick: Event<Contact>,
    typed: Event<String>,
}

fn fire() -> Fire {
    FIRE.with(|f| f.borrow().expect("a Child was built"))
}

#[component]
fn Child(
    press: Event<()>,
    change: Event<bool>,
    moved: Event<(f32, f32)>,
    pick: Event<Contact>,
    typed: Event<String>,
) -> Element {
    FIRE.with(|f| *f.borrow_mut() = Some(Fire { press, change, moved, pick, typed }));
    blank()
}

// Functions a handler calls.
fn save(form: String) {
    heard(format!("save {form}"));
}
fn scale(by: f32, mode: Mode) {
    heard(format!("scale {by} {mode:?}"));
}
fn navigate(route: &str) {
    heard(format!("navigate {route}"));
}
mod action {
    pub mod toast {
        pub fn show(text: String) {
            crate::heard(format!("toast {text}"));
        }
    }
}

/// Every handler form, on events of a child component.
#[component]
fn Forms(
    checked: bool,
    id: u32,
    form_id: String,
    remove: Event<()>,
    change: Event<bool>,
    rename: Event<(u32, String)>,
    swapped: Event<(f32, f32)>,
    picked: Event<u32>,
    close: Event<()>,
) -> Element {
    let _ = (form_id, close);
    ui! {
        Child(
            on_press = handler!(change(checked.not())),
            on_change = handler!(change(payload)),
            on_moved = handler!(swapped(payload.1, payload.0)),
            on_pick = handler!([picked(payload.id), rename(id, payload.name), remove()]),
            on_typed = handler!(rename(id, payload)),
        )
    }
}

/// Run `f` as a build in a fresh world. The tree is returned with the world
/// because it owns its components' scopes, and a handler's values live in
/// the scope of the component that wrote it.
fn build(f: impl FnOnce() -> Element) -> (Element, World) {
    take_heard();
    let world = World::new();
    let tree = world.enter(f);
    (tree, world)
}

/// `checked` and `id` are signals here: a value argument gives what it
/// holds when the event fires, not what it held at build.
#[test]
fn a_forward_maps_its_payload_and_reads_values_when_fired() {
    let mut state: Option<(Signal<bool>, Signal<u32>)> = None;
    let (_tree, world) = build(|| {
        let (checked, id) = (signal(true), signal(7u32));
        state = Some((checked, id));
        ui! {
            Forms(
                checked = checked,
                id = id,
                on_change = move |v| heard(format!("change {v}")),
                on_rename = move |id, name| heard(format!("rename {id} {name}")),
                on_swapped = move |x, y| heard(format!("swapped {x} {y}")),
                on_picked = move |id| heard(format!("picked {id}")),
                on_remove = move || heard("remove"),
            )
        }
    });
    let (checked, id) = state.unwrap();
    fire().press.emit(());
    checked.set(false);
    id.set(8);
    world.flush();
    fire().press.emit(());
    fire().change.emit(true);
    fire().moved.emit((1.0, 2.0));
    fire().typed.emit("ana".into());
    fire().pick.emit(Contact { id: 3, name: "bo".into() });
    assert_eq!(
        take_heard(),
        [
            "change false",
            "change true",
            "change true",
            "swapped 2 1",
            "rename 8 ana",
            "picked 3",
            "rename 8 bo",
            "remove",
        ]
    );
}

#[component]
fn Calls(form_id: String, close: Event<()>, change: Event<bool>) -> Element {
    ui! {
        Child(
            on_press = handler!([save(form_id), scale(1.5, Mode::Edit), close]),
            on_change = handler!([change, navigate("settings"), change(payload)]),
            on_typed = handler!(action::toast::show("Saved")),
            on_moved = handler!(close()),
        )
    }
}

/// A function, a route, a registered action, and a list run in order. The
/// unsuffixed `1.5` lands in an `f32` parameter as it does in an `f32` prop.
#[test]
fn a_handler_calls_functions_in_order() {
    let _w = build(|| {
        ui! {
            Calls(
                form_id = "f1",
                on_close = move || heard("close"),
                on_change = move |v| heard(format!("change {v}")),
            )
        }
    });
    fire().press.emit(());
    fire().change.emit(true);
    fire().typed.emit(String::new());
    fire().moved.emit((0.0, 0.0));
    assert_eq!(
        take_heard(),
        ["save f1", "scale 1.5 Edit", "close", "change true", "navigate settings", "change true", "toast Saved", "close"]
    );
}

#[component]
fn Opens(url: String) -> Element {
    ui! { Child(on_press = handler!(open_url(url)), on_typed = handler!(open_url(payload))) }
}

#[test]
fn a_handler_opens_a_url() {
    runtime_shared::host::capture_url_opens(true);
    let _w = build(|| {
        ui! { Opens(url = "https://a.example") }
    });
    fire().press.emit(());
    fire().typed.emit("https://b.example".into());
    assert_eq!(
        runtime_shared::host::captured_url_opens(),
        ["https://a.example", "https://b.example"]
    );
}

/// A component whose props are callbacks takes a handler, and one can be
/// called or named by a handler.
#[component]
fn Callbacks(
    on_ping: Option<Rc<dyn Fn()>>,
    on_text: Option<Rc<dyn Fn(String)>>,
    on_pair: Option<Rc<dyn Fn(u32, String)>>,
) -> Element {
    if let Some(ping) = &on_ping {
        ping();
    }
    if let Some(text) = &on_text {
        text("t".into());
    }
    if let Some(pair) = &on_pair {
        pair(1, "p".into());
    }
    blank()
}

#[component]
fn OldAndNew(on_close: Option<Rc<dyn Fn()>>, on_missing: Option<Rc<dyn Fn()>>, on_name: Option<Rc<dyn Fn(String)>>) -> Element {
    ui! {
        Callbacks(
            on_ping = handler!([on_close, on_missing, on_close()]),
            on_text = handler!(on_name(payload)),
            on_pair = handler!(on_name(payload.1)),
        )
    }
}

#[test]
fn callback_props_work_on_both_sides() {
    let _w = build(|| {
        ui! {
            OldAndNew(on_close = move || heard("close"), on_name = move |n: String| heard(format!("name {n}")))
        }
    });
    assert_eq!(take_heard(), ["close", "close", "name t", "name p"]);
}

#[component]
fn Prims(checked: bool, remove: Event<()>, change: Event<bool>, scrolled: Event<f32>, hover: Event<bool>, on_old: Option<Rc<dyn Fn()>>) -> Element {
    ui! {
        view(on_hover = handler!(hover)) {
            pressable(on_click = handler!(change(checked.not()))) { text { "x" } }
            pressable(on_click = handler!(remove)) { text { "x" } }
            pressable(on_click = handler!(on_old)) { text { "x" } }
            toggle(value = true, on_change = handler!([change(payload), remove()]))
            scroll_view(on_scroll = handler!(scrolled(payload.1))) { text { "x" } }
        }
    }
}

#[test]
fn a_handler_fills_a_primitives_handler() {
    take_heard();
    let h = Harness::new();
    let tree = h.world.enter(|| {
        ui! {
            Prims(
                checked = true,
                on_remove = move || heard("remove"),
                on_change = move |v| heard(format!("change {v}")),
                on_scrolled = move |y| heard(format!("scroll {y}")),
                on_old = move || heard("old"),
            )
        }
    });
    let _mounted = h.mount(tree);
    h.press_handler(0)();
    h.press_handler(1)();
    h.press_handler(2)();
    h.toggle_change(0)(true);
    h.scroll_handler(0).unwrap()(1.0, 2.0);
    assert_eq!(take_heard(), ["change false", "remove", "old", "change true", "remove", "scroll 2"]);
    assert!(h.shared.hover_handlers.borrow().is_empty(), "`handler!(hover)` is `hover`, unset here");
}

#[component]
fn JsxForms(checked: bool, change: Event<bool>, remove: Event<()>) -> Element {
    jsx! {
        <view>
            <button label="x" on_click={handler!(remove)} />
            <Child on_press={handler!(change(checked.not()))} />
        </view>
    }
}

#[test]
fn jsx_takes_a_handler_too() {
    let _w = build(|| {
        ui! { JsxForms(checked = true, on_change = move |v| heard(format!("{v}"))) }
    });
    fire().press.emit(());
    assert_eq!(take_heard(), ["false"]);
}

/// Outside `ui!` it is a closure, of no argument when the payload is unused.
#[test]
fn on_its_own_a_handler_is_a_closure() {
    let _w = build(|| {
        let change: Event<bool> = (Rc::new(|v: bool| heard(format!("{v}"))) as Rc<dyn Fn(bool)>).into();
        let checked = signal(false);
        let press: Rc<dyn Fn()> = Rc::new(handler!(change(checked)));
        let pass: Rc<dyn Fn(bool)> = Rc::new(handler!(change(payload)));
        press();
        pass(true);
        let same: Event<bool> = handler!(change);
        same.emit(true);
        blank()
    });
    assert_eq!(take_heard(), ["false", "true", "true"]);
}

/// An app's own macro that shares the framework's name. It gives the callback
/// it is handed, tagged, so a test can see that this one ran.
mod my {
    macro_rules! handler {
        ($tag:literal) => {
            std::rc::Rc::new(|| crate::heard($tag)) as std::rc::Rc<dyn Fn()>
        };
    }
    pub(crate) use handler;
}

#[component]
fn OwnMacro(close: Event<()>) -> Element {
    let _ = close;
    ui! { Child(on_press = my::handler!("app's own")) }
}

/// `ui!` / `jsx!` matched any macro whose path ended in `handler`, so an
/// app's `my::handler!` was parsed as the framework's and did not compile.
#[test]
fn regression_an_apps_own_handler_macro_works_in_ui_4126() {
    let _w = build(|| ui! { OwnMacro() });
    fire().press.emit(());
    assert_eq!(take_heard(), ["app's own"]);

    let _w = build(|| jsx! { <OwnMacro /> });
    fire().press.emit(());
    assert_eq!(take_heard(), ["app's own"]);
}

/// The framework's `handler!` by its own path is still the framework's.
#[component]
fn Pathed(close: Event<()>) -> Element {
    ui! { Child(on_press = runtime_macros::handler!(close), on_typed = ::runtime_macros::handler!(close())) }
}

#[test]
fn the_frameworks_path_is_still_its_handler() {
    let _w = build(|| ui! { Pathed(on_close = move || heard("close")) });
    fire().press.emit(());
    fire().typed.emit(String::new());
    assert_eq!(take_heard(), ["close", "close"]);
}
