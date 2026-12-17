//! LumiTask #3511 (lumibrowse): a closure passed to `Tabs`' `on_change`
//! under `ui!` did not compile unless written `Rc::new(move |key: String|
//! …)` with its parameter type spelled out. Every component prop lowered to
//! `(value).into()`, which gives a closure no expected signature, and
//! nothing converts a closure into a handler field's `Rc<dyn Fn(A) -> R>`:
//! `Button(on_click = move || …)` failed the same way (E0277), and a
//! parameter the body calls a method on failed first (E0282).
//!
//! A closure literal now reaches its field through the field's type
//! (`runtime_vocabulary::__ClosureSlot`): a handler field takes `Rc::new`
//! of it with the signature inferred, an optional handler `Some(…)`, and
//! every other field the `.into()` it always had.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use idea_theme::theme::{install_idea_theme, light_theme};
use idea_ui::{Button, Tab, Tabs};
use runtime_core::{component, signal, ui, Element, IdealystSchema, IntoElement};

thread_local! {
    static HEARD: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static COUNT: Cell<usize> = const { Cell::new(0) };
    static KEPT: RefCell<Option<Rc<dyn Fn()>>> = const { RefCell::new(None) };
}

/// A slot type with its own `From<closure>`, as `ModalContent` and
/// idea-ui-layout's `Slot` have.
#[derive(Clone)]
pub struct Caption(Rc<dyn Fn() -> String>);

impl<F: Fn() -> String + 'static> From<F> for Caption {
    fn from(f: F) -> Self {
        Caption(Rc::new(f))
    }
}

/// A component that calls each handler once while it builds, so the
/// test can see the closures the call site wrote actually ran.
#[runtime_core::props]
#[derive(IdealystSchema)]
pub struct ProbeProps {
    pub on_change: Rc<dyn Fn(String)>,
    pub on_pick: Option<Rc<dyn Fn(usize, String) -> bool>>,
    pub on_ping: Rc<dyn Fn()>,
    #[prop(static)]
    pub caption: Caption,
}

impl Default for ProbeProps {
    fn default() -> Self {
        ProbeProps {
            on_change: Rc::new(|_| {}),
            on_pick: None,
            on_ping: Rc::new(|| {}),
            caption: Caption(Rc::new(String::new)),
        }
    }
}

#[component]
pub fn Probe(props: ProbeProps) -> Element {
    (props.on_change)("tab-two".to_string());
    if let Some(pick) = &props.on_pick {
        assert!(pick(2, "row".to_string()));
    }
    (props.on_ping)();
    KEPT.with(|k| *k.borrow_mut() = Some(props.on_ping.clone()));
    let caption = (props.caption.0)();
    HEARD.with(|h| h.borrow_mut().push(format!("caption {caption}")));
    runtime_core::view(Vec::new()).into_element()
}

#[test]
fn regression_3511_untyped_closures_reach_handler_props() {
    let h = host_mock::Harness::new();
    h.world.enter(|| {
        install_idea_theme(light_theme());
        let active = signal("one".to_string());
        // The reported shape: the body calls a method on the untyped key.
        let _tabs: Element = ui! {
            Tabs(
                tabs = signal(vec![Tab::new("one", "One"), Tab::new("two", "Two")]),
                active = active,
                on_change = move |key| active.set(key.to_uppercase()),
            )
        };
        let _button: Element = ui! { Button(label = "Save", on_click = move || active.set("saved".into())) };

        let suffix = "!".to_string();
        let _probe: Element = ui! {
            Probe(
                on_change = move |id| HEARD.with(|h| h.borrow_mut().push(format!("{}{}", id.replace('-', " "), suffix))),
                on_pick = |i, name| i == 2 && name.starts_with('r'),
                on_ping = || COUNT.with(|c| c.set(c.get() + 1)),
                // A closure into any other field keeps `.into()`: the
                // field type's own `From<closure>`.
                caption = move || "live".to_string(),
            )
        };
    });
    assert_eq!(HEARD.with(|h| h.borrow().clone()), vec!["tab two!".to_string(), "caption live".to_string()]);
    assert_eq!(COUNT.with(Cell::get), 1);
}

/// A handler already made (an `Rc`, a `handle(…)`) is passed as before.
#[test]
fn a_prebuilt_handler_still_passes_as_a_value() {
    let h = host_mock::Harness::new();
    h.world.enter(|| {
        install_idea_theme(light_theme());
        let on_change: Rc<dyn Fn(String)> = Rc::new(|id| HEARD.with(|h| h.borrow_mut().push(id)));
        let _probe: Element = ui! { Probe(on_change = on_change.clone()) };
    });
    assert_eq!(HEARD.with(|h| h.borrow().first().cloned()), Some("tab-two".to_string()));
}

/// An inline closure prop is made with `handle`, as §9.6 asks of a
/// handler: run later, outside any build (a press), it may still create
/// state, which its component owns. A plain `Rc::new` closure would panic
/// with `idealyst[created-outside-build]` here.
#[test]
fn an_inline_handler_may_create_state_when_it_runs_later() {
    let h = host_mock::Harness::new();
    h.world.enter(|| {
        install_idea_theme(light_theme());
        let _probe: Element = ui! {
            Probe(on_ping = || {
                let made = signal(5usize);
                COUNT.with(|c| c.set(made.get()));
            })
        };
    });
    COUNT.with(|c| c.set(0));
    let kept = KEPT.with(|k| k.borrow().clone()).expect("the probe kept its handler");
    kept();
    assert_eq!(COUNT.with(Cell::get), 5);
}
