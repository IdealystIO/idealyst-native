//! A focusable view over the runtime-server wire (#3034): the session's
//! recorder sends the view's focusability and handlers to the client
//! (`SetFocusable`, `InstallViewKeyHandlers`, `InstallViewTextHandler`,
//! `InstallOwnFocusHandler`), the client's backend installs them, and what
//! the user does on the client comes back as events the app's handlers run.
//! `ViewHandle::focus` / `blur` cross as `FocusView` / `BlurView`.
//!
//! The client can't wait for the app's `KeyOutcome`, so it prevents keys by
//! policy (`dev_client::view_key_policy`), and the app types an unprevented
//! character into `on_text` itself.
//!
//! The recorder's stream is replayed into the real client replayer
//! (`dev_client::WireBackend`) over the all-caps mock host, which records
//! the handlers it is given so the test can fire them as a platform would.
//!
//! Run with `cargo test -p dev-server --test focusable_view_wire`.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc;

use dev_client::WireBackend;
use dev_server::newcore::SceneSession;
use dev_server::WireRecordingBackend;
use host_mock::{HostMock, Shared};
use runtime_shared::primitives::key::KeySource;
use runtime_shared::{KeyEvent, KeyOutcome, TextEvent, TextEventSource, ViewHandle};
use runtime_vocabulary::builders::view;
use wire::{AppToDev, Command};

#[derive(Default)]
struct AppLog {
    keys: RefCell<Vec<String>>,
    ups: RefCell<Vec<String>>,
    texts: RefCell<Vec<(String, TextEventSource)>>,
    focus: RefCell<Vec<bool>>,
}

fn new_client() -> (WireBackend<HostMock>, Rc<Shared>, mpsc::Receiver<AppToDev>) {
    let (tx, rx) = mpsc::channel::<AppToDev>();
    let shared: Rc<Shared> = Rc::new(Shared::default());
    (WireBackend::new_with_shared(Rc::new(RefCell::new(HostMock::new(shared.clone()))), tx), shared, rx)
}

fn key(k: &str) -> KeyEvent {
    KeyEvent { key: k.into(), source: KeySource::Keyboard, ..KeyEvent::default() }
}

/// Mount a focusable view with every handler; the app prevents `x`.
fn mount(recorder: &WireRecordingBackend, log: &Rc<AppLog>) -> (SceneSession, ViewHandle) {
    let slot: Rc<RefCell<Option<ViewHandle>>> = Rc::new(RefCell::new(None));
    let (l, s) = (log.clone(), slot.clone());
    let session = SceneSession::mount(recorder, |_r| {}, move || {
        let (l1, l2, l3, l4) = (l.clone(), l.clone(), l.clone(), l.clone());
        let s = s.clone();
        view()
            .focusable(true)
            .on_key_down(move |ev| {
                l1.keys.borrow_mut().push(ev.key.clone());
                if ev.key == "x" { KeyOutcome::PreventDefault } else { KeyOutcome::Default }
            })
            .on_key_up(move |ev| {
                l4.ups.borrow_mut().push(ev.key.clone());
                KeyOutcome::Default
            })
            .on_text(move |ev| l2.texts.borrow_mut().push((ev.text.clone(), ev.source)))
            .on_focus_change(move |f| l3.focus.borrow_mut().push(f))
            .on_handle(move |h| *s.borrow_mut() = Some(h))
            .build()
    });
    let handle = slot.borrow_mut().take().expect("handle filled");
    (session, handle)
}

/// Deliver every event the client sent to the recorder, as the sidecar does.
fn deliver(session: &SceneSession, recorder: &WireRecordingBackend, rx: &mpsc::Receiver<AppToDev>) {
    for msg in rx.try_iter() {
        if let AppToDev::Event { handler, args } = msg {
            assert!(session.world().enter(|| recorder.dispatch_event(handler, args)), "a known handler");
        }
    }
    session.flush();
}

#[test]
fn focusable_view_keys_text_and_focus_cross_the_wire() {
    let recorder = WireRecordingBackend::new();
    let log = Rc::new(AppLog::default());
    let (session, handle) = mount(&recorder, &log);

    let (mut client, shared, rx) = new_client();
    client.apply_batch(recorder.drain_commands()).expect("the client applies every command");
    let installed = shared.log.borrow().join("\n");
    assert!(installed.contains("install_key_handlers") && installed.contains("down=true up=true"), "{installed}");
    assert!(installed.contains("install_text_handler"), "{installed}");
    assert!(installed.contains("set_focusable") && installed.contains(" true"), "{installed}");

    // The client's key handler answers by policy: a character, Enter and
    // the arrows are prevented on the client; Tab, a Ctrl/Meta chord and a
    // composing key keep their default.
    let (_, down, up) = shared.view_key_handlers.borrow()[0].clone();
    let (down, up) = (down.expect("on_key_down"), up.expect("on_key_up"));
    assert_eq!(down(&key("a")), KeyOutcome::PreventDefault);
    assert_eq!(down(&key("x")), KeyOutcome::PreventDefault);
    assert_eq!(down(&key("Enter")), KeyOutcome::PreventDefault);
    assert_eq!(down(&key("Tab")), KeyOutcome::Default);
    assert_eq!(down(&KeyEvent { ctrl: true, ..key("c") }), KeyOutcome::Default);
    assert_eq!(down(&KeyEvent { composing: true, ..key("k") }), KeyOutcome::Default);
    assert_eq!(up(&key("a")), KeyOutcome::Default, "a release keeps its default");
    deliver(&session, &recorder, &rx);

    // Every key reached the app's handler; the app typed only the
    // character it did not prevent (not `x`, not a named key, not a chord,
    // not a composing key).
    assert_eq!(*log.keys.borrow(), ["a", "x", "Enter", "Tab", "c", "k"]);
    assert_eq!(*log.ups.borrow(), ["a"]);
    assert_eq!(*log.texts.borrow(), [("a".to_string(), TextEventSource::Typed)]);

    // Text the client's platform delivered (a paste, an IME commit) comes
    // back with its source.
    let (_, on_text) = shared.view_text_handlers.borrow()[0].clone();
    on_text(&TextEvent::new("ls\n", TextEventSource::Paste));
    on_text(&TextEvent::new("日本", TextEventSource::Ime));
    // The client's own-focus report reaches on_focus_change.
    let (_, own_focus) = shared.own_focus_handlers.borrow()[0].clone();
    own_focus(true);
    deliver(&session, &recorder, &rx);
    assert_eq!(
        log.texts.borrow()[1..],
        [("ls\n".to_string(), TextEventSource::Paste), ("日本".to_string(), TextEventSource::Ime)]
    );
    assert_eq!(*log.focus.borrow(), [true]);

    // ViewHandle::focus / blur reach the client's view handle.
    let _ = host_mock::take_handle_log();
    handle.focus();
    handle.blur();
    let cmds = recorder.drain_commands();
    assert!(cmds.iter().any(|c| matches!(c, Command::FocusView { .. })), "{cmds:?}");
    client.apply_batch(cmds).expect("applies");
    let handles = host_mock::take_handle_log();
    assert!(handles.iter().any(|l| l.starts_with("view_focus")), "{handles:?}");
    assert!(handles.iter().any(|l| l.starts_with("view_blur")), "{handles:?}");

    // A client that joins later gets the view's handlers and focusability
    // from the snapshot, but no stale focus move.
    let snap = recorder.snapshot();
    assert!(!snap.iter().any(|c| matches!(c, Command::FocusView { .. } | Command::BlurView { .. })));
    let (mut late, late_shared, late_rx) = new_client();
    late.apply_batch(snap).expect("the snapshot applies");
    assert_eq!(late_shared.view_key_handlers.borrow().len(), 1);
    assert_eq!(late_shared.view_text_handlers.borrow().len(), 1);
    let (_, down, _) = late_shared.view_key_handlers.borrow()[0].clone();
    down.expect("on_key_down")(&key("b"));
    deliver(&session, &recorder, &late_rx);
    assert_eq!(log.texts.borrow().last(), Some(&("b".to_string(), TextEventSource::Typed)));
}
