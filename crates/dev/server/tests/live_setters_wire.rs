//! Live setters over the runtime-server wire (spec 3868 §9.5, T-17): a
//! signal change on the dev side ships an update command, and the device
//! applies it to its backend.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc;

use dev_client::WireBackend;
use dev_server::newcore::SceneSession;
use dev_server::WireRecordingBackend;
use host_mock::{HostMock, Shared};
use runtime_shared::primitives::link::LinkTarget;
use runtime_shared::PressActivation;
use runtime_vocabulary::builders::{link, pressable, slider, text, text_area, view};
use runtime_world::{signal, Signal};
use wire::{AppToDev, Command};

#[test]
fn live_setters_cross_the_wire() {
    let recorder = WireRecordingBackend::new();
    let slot: Rc<RefCell<Option<Signal<bool>>>> = Rc::default();
    let s = slot.clone();
    let session = SceneSession::mount(&recorder, |_r| {}, move || {
        let on = signal(false);
        *s.borrow_mut() = Some(on);
        view()
            .preserves_focus(move || on.get())
            .child(text().content("x").selectable(move || on.get()).build())
            .child(
                pressable(|| {})
                    .activation(move || if on.get() { PressActivation::Down } else { PressActivation::Release })
                    .build(),
            )
            .child(slider().range(0.0, move || if on.get() { 40.0 } else { 1.0 }).build())
            .child(
                link()
                    .url("/next")
                    .on_activate(|| {})
                    .target(move || if on.get() { LinkTarget::NewTab } else { LinkTarget::SameWindow })
                    .build(),
            )
            .child(text_area().wrap(move || !on.get()).build())
            .build()
    });
    let on = slot.borrow_mut().take().expect("the app ran at mount");

    let shared: Rc<Shared> = Rc::new(Shared::default());
    let (tx, _outbound) = mpsc::channel::<AppToDev>();
    let mut client = WireBackend::new_with_shared(Rc::new(RefCell::new(HostMock::new(shared.clone()))), tx);
    client.apply_batch(recorder.drain_commands()).expect("mount applies");
    shared.log.borrow_mut().clear();

    on.set(true);
    session.flush();
    let updates = recorder.drain_commands();
    let has = |want: fn(&Command) -> bool| updates.iter().any(want);
    assert!(has(|c| matches!(c, Command::SetPreservesFocus { preserve: true, .. })), "{updates:?}");
    assert!(has(|c| matches!(c, Command::SetTextSelectable { selectable: true, .. })), "{updates:?}");
    assert!(has(|c| matches!(c, Command::SetPressableActivation { on_down: true, .. })), "{updates:?}");
    assert!(has(|c| matches!(c, Command::UpdateSliderRange { max, .. } if *max == 40.0)), "{updates:?}");
    assert!(has(|c| matches!(c, Command::UpdateLinkNewTab { new_tab: true, .. })), "{updates:?}");
    assert!(has(|c| matches!(c, Command::UpdateTextAreaLayout { wrap: false, .. })), "{updates:?}");

    client.apply_batch(updates).expect("the updates apply");
    let log = shared.log.borrow().join("\n");
    for op in [
        "set_preserves_focus",
        "set_text_selectable",
        "set_pressable_activation",
        "update_slider_range",
        "update_link_new_tab",
        "update_text_area_layout",
    ] {
        assert!(log.contains(op), "{op} did not reach the device backend:\n{log}");
    }
}

/// #4319: the phone's tap-outside dismissal is the client's, so the mark has
/// to reach its backend, including a client that joins late.
#[test]
fn regression_4319_keeps_keyboard_crosses_the_wire() {
    let recorder = WireRecordingBackend::new();
    let _session = SceneSession::mount(&recorder, |_r| {}, || view().keeps_keyboard(true).build());

    let shared: Rc<Shared> = Rc::new(Shared::default());
    shared.verbose.set(true);
    let (tx, _outbound) = mpsc::channel::<AppToDev>();
    let mut client = WireBackend::new_with_shared(Rc::new(RefCell::new(HostMock::new(shared.clone()))), tx);
    client.apply_batch(recorder.drain_commands()).expect("mount applies");
    let log = shared.log.borrow().join("\n");
    assert!(log.contains("mark_keeps_keyboard"), "{log}");
}
