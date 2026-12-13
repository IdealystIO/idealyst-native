//! `font_metrics(spec)` over the runtime-server wire (#3034): the session's
//! recorder asks the client (`Command::QueryFontMetrics`), the client's own
//! backend measures and answers (`AppToDev::FontMetrics`), and the answer
//! reaches the author's signal. A client that joins later, or reconnects
//! after a remount, is asked again through the scene snapshot.
//!
//! The recorder's stream is replayed into the real client replayer
//! (`dev_client::WireBackend`) over the all-caps mock host, whose
//! `font_metrics` gives a fixed answer.
//!
//! Run with `cargo test -p dev-server --test font_metrics_wire`.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc;

use dev_client::WireBackend;
use dev_server::newcore::SceneSession;
use dev_server::WireRecordingBackend;
use host_mock::{HostMock, Shared};
use runtime_shared::{font_metrics, FontFamily, FontMetrics, FontSpec};
use runtime_vocabulary::builders::text;
use runtime_world::ReadSignal;
use wire::{AppToDev, Command};

fn mono() -> FontSpec {
    FontSpec { family: FontFamily::Monospace, size: 12.5, ..FontSpec::default() }
}

fn client() -> (WireBackend<HostMock>, mpsc::Receiver<AppToDev>) {
    let (tx, rx) = mpsc::channel::<AppToDev>();
    let shared: Rc<Shared> = Rc::new(Shared::default());
    (WireBackend::new_with_shared(Rc::new(RefCell::new(HostMock::new(shared))), tx), rx)
}

/// Apply `cmds` on a client and return its `FontMetrics` replies.
fn answers(client: &mut WireBackend<HostMock>, rx: &mpsc::Receiver<AppToDev>, cmds: Vec<Command>) -> Vec<(u64, Option<wire::WireFontMetrics>)> {
    client.apply_batch(cmds).expect("the client applies every command");
    rx.try_iter()
        .filter_map(|m| match m {
            AppToDev::FontMetrics { id, metrics } => Some((id, metrics)),
            _ => None,
        })
        .collect()
}

#[test]
fn font_metrics_round_trip_reaches_the_author_signal_and_survives_reconnect() {
    let recorder = WireRecordingBackend::new();
    let slot: Rc<RefCell<Option<ReadSignal<Option<FontMetrics>>>>> = Rc::new(RefCell::new(None));
    let s = slot.clone();
    let session = SceneSession::mount(&recorder, |_r| {}, move || {
        *s.borrow_mut() = Some(font_metrics(mono()));
        text().content("grid").build()
    });
    let signal = slot.borrow_mut().take().expect("the app asked");
    assert_eq!(session.world().enter(|| signal.get()), None, "no answer before the client replies");

    // The recorder asked the client, once.
    let cmds = recorder.drain_commands();
    let queries: Vec<u64> = cmds
        .iter()
        .filter_map(|c| match c {
            Command::QueryFontMetrics { id, .. } => Some(*id),
            _ => None,
        })
        .collect();
    assert_eq!(queries.len(), 1, "one query for one spec: {cmds:?}");

    // The client measures with its own backend and answers the same id.
    let (mut first, rx) = client();
    let replies = answers(&mut first, &rx, cmds);
    assert_eq!(replies.len(), 1, "one reply: {replies:?}");
    let (id, metrics) = replies[0].clone();
    assert_eq!(id, queries[0]);
    let metrics = metrics.expect("the mock measures");
    assert!(metrics.monospace && (metrics.advance - 7.5).abs() < 1e-4, "{metrics:?}");

    // The reply reaches the author's signal.
    session.world().enter(|| recorder.dispatch_font_metrics(id, Some(metrics.clone())));
    session.flush();
    let got = session.world().enter(|| signal.get()).expect("answered");
    assert_eq!((got.advance, got.line_height, got.monospace), (metrics.advance, metrics.line_height, true));
    assert_eq!(got.resolved_family, "mock-mono");

    // The same spec asked again is answered from the recorder at once,
    // without a second query.
    let again = session.world().enter(|| font_metrics(mono()));
    assert_eq!(session.world().enter(|| again.get()), Some(got.clone()));
    assert!(
        !recorder.drain_commands().iter().any(|c| matches!(c, Command::QueryFontMetrics { .. })),
        "a known spec is not asked twice"
    );

    // A client that joins (or reconnects) is asked through the snapshot.
    let (mut late, late_rx) = client();
    let replies = answers(&mut late, &late_rx, recorder.snapshot());
    assert_eq!(replies.iter().map(|r| r.0).collect::<Vec<_>>(), vec![id], "the snapshot re-asks");

    // So is one re-snapshotting after a remount.
    recorder.reset_log_and_scene();
    let (mut after, after_rx) = client();
    let replies = answers(&mut after, &after_rx, recorder.snapshot());
    assert_eq!(replies.iter().map(|r| r.0).collect::<Vec<_>>(), vec![id], "a reset keeps the query");

    // An answer for an id the recorder never asked is ignored.
    session.world().enter(|| recorder.dispatch_font_metrics(id + 100, None));
    session.flush();
    assert_eq!(session.world().enter(|| signal.get()), Some(got));
}
