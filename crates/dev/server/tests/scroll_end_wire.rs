//! `on_end_reached` over the runtime-server wire: the device installs the
//! observer, reports each arrival, and follows a live threshold.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::mpsc;

use dev_client::WireBackend;
use dev_server::newcore::SceneSession;
use dev_server::WireRecordingBackend;
use host_mock::{HostMock, Shared};
use runtime_vocabulary::builders::scroll_view;
use runtime_world::{signal, Signal};
use wire::{AppToDev, Command};

/// The recorder dropped `observe_scroll_end` and its threshold, so
/// `on_end_reached` never fired under a dev session.
#[test]
fn regression_scroll_end_observer_and_threshold_cross_the_wire_3977() {
    let recorder = WireRecordingBackend::new();
    let arrivals = Rc::new(Cell::new(0));
    let slot: Rc<RefCell<Option<Signal<f32>>>> = Rc::default();
    let (s, a) = (slot.clone(), arrivals.clone());
    let session = SceneSession::mount(&recorder, |_r| {}, move || {
        let threshold = signal(40.0f32);
        *s.borrow_mut() = Some(threshold);
        let a = a.clone();
        scroll_view()
            .on_end_reached(move || a.set(a.get() + 1))
            .end_reached_threshold(move || threshold.get())
            .build()
    });
    let threshold = slot.borrow_mut().take().expect("the app ran at mount");

    let shared: Rc<Shared> = Rc::new(Shared::default());
    let (tx, outbound) = mpsc::channel::<AppToDev>();
    let mut client = WireBackend::new_with_shared(Rc::new(RefCell::new(HostMock::new(shared.clone()))), tx);
    client.apply_batch(recorder.drain_commands()).expect("mount applies");
    {
        let observers = shared.end_observers.borrow();
        assert_eq!(observers.len(), 1, "the device watches the scroller");
        assert_eq!((observers[0].1, observers[0].2), (false, 40.0));
        (observers[0].3)();
    }
    for msg in outbound.try_iter() {
        if let AppToDev::Event { handler, args } = msg {
            assert!(session.world().enter(|| recorder.dispatch_event(handler, args)), "a known handler");
        }
    }
    session.flush();
    assert_eq!(arrivals.get(), 1, "the arrival reaches the app");

    shared.log.borrow_mut().clear();
    threshold.set(120.0);
    session.flush();
    let updates = recorder.drain_commands();
    assert!(
        updates.iter().any(|c| matches!(c, Command::UpdateScrollEndThreshold { px, .. } if *px == 120.0)),
        "{updates:?}"
    );
    client.apply_batch(updates).expect("the update applies");
    let log = shared.log.borrow().join("\n");
    assert!(log.contains("update_scroll_end_threshold"), "{log}");

    // A client connecting now gets one observer, at the current threshold.
    let replayed: Vec<f32> = recorder
        .snapshot()
        .into_iter()
        .filter_map(|c| match c {
            Command::ObserveScrollEnd { threshold, .. } => Some(threshold),
            Command::UpdateScrollEndThreshold { .. } => panic!("folded into the observer"),
            _ => None,
        })
        .collect();
    assert_eq!(replayed, [120.0]);
}
