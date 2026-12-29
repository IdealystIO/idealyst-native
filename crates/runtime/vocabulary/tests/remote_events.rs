//! An app component's `Event` props set from a remote component
//! (docs/specs/3868-design-primitives.md §5.13): the app emits, the bundle's
//! handler runs with the payload, and an event the bundle left out is unset
//! in the app.
//!
//! ```sh
//! cargo test -p runtime-vocabulary --features remote-loopback --test remote_events
//! ```

#![cfg(feature = "remote-loopback")]

use std::cell::RefCell;
use std::rc::Rc;

use host_mock::Harness;
use runtime_macros::{component, ui};
use runtime_vocabulary::glue::{Element, Event};
use runtime_vocabulary::remote::host::{decode, uncrossable_app_props, DecodeError, Link};
use runtime_vocabulary::remote::{bundle, to_bytes, Cb};

struct InProc;

impl Link for InProc {
    fn call(&self, cb: Cb, args: &[u8]) -> Option<Vec<u8>> {
        Some(bundle::invoke(cb, args))
    }
    fn release(&self, cb: Cb) {
        bundle::release(cb)
    }
}

/// The events the app's copy was built with.
#[derive(Clone, Copy)]
struct Received {
    change: Event<bool>,
    dragged: Event<(f32, f32)>,
    remove: Event<()>,
    submit: Event<String>,
}

thread_local! {
    static RECEIVED: RefCell<Option<Received>> = const { RefCell::new(None) };
}

#[component]
pub fn Panel(
    change: Event<bool>,
    #[prop(args(x, y))] dragged: Event<(f32, f32)>,
    remove: Event<()>,
    #[prop(required)] submit: Event<String>,
) -> Element {
    RECEIVED.with(|r| *r.borrow_mut() = Some(Received { change, dragged, remove, submit }));
    ui! { view { text { "panel" } } }
}

#[test]
fn an_event_prop_runs_the_bundles_handler_and_an_unset_one_stays_unset() {
    let h = Harness::new();
    let heard: Rc<RefCell<Vec<String>>> = Rc::default();
    let hear = |tag: &'static str| {
        let heard = heard.clone();
        move |payload: String| heard.borrow_mut().push(format!("{tag} {payload}"))
    };
    let (change, dragged, submit) = (hear("change"), hear("dragged"), hear("submit"));
    // What a remote component's `ui! { Panel(…) }` does in a bundle.
    let tree = h.world.enter(|| {
        let props = PanelProps {
            on_change: (Rc::new(move |v: bool| change(v.to_string())) as Rc<dyn Fn(bool)>).into(),
            on_dragged: (Rc::new(move |x: f32, y: f32| dragged(format!("{x} {y}"))) as Rc<dyn Fn(f32, f32)>).into(),
            on_remove: Event::default(),
            on_submit: (Rc::new(submit) as Rc<dyn Fn(String)>).into(),
        };
        runtime_vocabulary::__remote_import!(
            "remote_events::Panel",
            PanelProps,
            props,
            Some(&["on_change", "on_dragged", "on_remove", "on_submit"])
        )
    });
    let bytes = h.world.enter(|| to_bytes(&bundle::tree(tree)));
    let element = h.world.enter(|| decode(Rc::new(InProc), &bytes).expect("decodes"));
    let realized = h.mount(element);
    h.flush();
    let shown = h.live_tree(realized.collect_nodes()[0]);
    assert!(shown.contains("panel"), "{shown}");

    let got = RECEIVED.with(|r| r.borrow_mut().take()).expect("the app built its copy");
    assert!(!got.remove.is_set(), "left unset by the bundle");
    got.remove.emit(());
    got.change.emit(true);
    got.dragged.emit((1.5, 2.0));
    got.submit.emit("form".into());
    assert_eq!(*heard.borrow(), ["change true", "dragged 1.5 2", "submit form"]);

    assert!(uncrossable_app_props().iter().all(|(name, _)| *name != "remote_events::Panel"));
}

/// Send `Panel` from a bundle whose `ui!` set the props named in `set`, every
/// event unbound, and decode it in the app.
fn import_unbound(h: &Harness, set: &'static [&'static str]) -> Result<Element, DecodeError> {
    let tree = h.world.enter(|| {
        let props = PanelProps {
            on_change: Event::default(),
            on_dragged: Event::default(),
            on_remove: Event::default(),
            on_submit: Event::default(),
        };
        runtime_vocabulary::__remote_import!("remote_events::Panel", PanelProps, props, Some(set))
    });
    let bytes = h.world.enter(|| to_bytes(&bundle::tree(tree)));
    h.world.enter(|| decode(Rc::new(InProc), &bytes))
}

/// The app's copy after mounting `element`.
fn mounted(h: &Harness, element: Element) -> Received {
    let realized = h.mount(element);
    h.flush();
    let shown = h.live_tree(realized.collect_nodes()[0]);
    assert!(shown.contains("panel"), "{shown}");
    RECEIVED.with(|r| r.borrow_mut().take()).expect("the app built its copy")
}

/// A bundle older than the app doesn't send a newly required event. An event
/// holds its own unset state, so the app used to build the component with it
/// unset and `emit` did nothing.
#[test]
fn regression_a_required_event_the_bundle_never_sent_fails_the_component_4126() {
    let h = Harness::new();
    match import_unbound(&h, &["on_change"]).err() {
        Some(DecodeError::BadProps { reason, .. }) => assert_eq!(
            reason,
            "`Panel`'s required prop `on_submit` was not sent by the bundle — rebuild the bundle against this app"
        ),
        other => panic!("expected BadProps, got {other:?}"),
    }
}

#[test]
fn an_optional_event_the_bundle_never_sent_is_unset() {
    let h = Harness::new();
    let element = import_unbound(&h, &["on_submit"]).expect("decodes");
    let got = mounted(&h, element);
    assert!(!got.change.is_set() && !got.dragged.is_set() && !got.remove.is_set());
}

/// A bundle component passing its own unbound event on did send the prop.
#[test]
fn a_required_event_sent_unset_renders() {
    let h = Harness::new();
    let element = import_unbound(&h, &["on_submit"]).expect("decodes");
    let got = mounted(&h, element);
    assert!(!got.submit.is_set());
    got.submit.emit("form".into());
}
