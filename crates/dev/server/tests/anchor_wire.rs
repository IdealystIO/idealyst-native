//! In-page anchors over the runtime-server wire (#3925).
//!
//! The anchor logic runs on the dev side; the frames are the client's.
//! The dev side asks for them only when work waits for a layout pass
//! (`Command::ReportLayout`); the client answers after its next pass with
//! the window frames of every anchor and scroll view
//! (`AppToDev::LaidOut`), and the waiting work (the anchor's reveal) runs
//! with those frames in place. Before, the recorder answered no frames
//! and ran the reveal on a microtask, before the client had even received
//! the new screen, so under `idealyst dev` an anchor set the URL and
//! never scrolled.
//!
//! The recorder's stream is replayed into the real client replayer
//! (`dev_client::WireBackend`) over the mock host, which plays the
//! platform: the test places frames and runs the client's layout pass.
//!
//! Run with `cargo test -p dev-server --test anchor_wire`.

// idealyst-lint-disable-file prefer-ui-macro -- builder-layer test like navigator_scroll_wire; this crate builds without `ui!`

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc;

use dev_client::WireBackend;
use dev_server::newcore::SceneSession;
use dev_server::WireRecordingBackend;
use host_mock::{HostMock, Shared};
use runtime_shared::primitives::navigator::Route;
use runtime_shared::primitives::portal::ViewportRect;
use runtime_vocabulary::builders::{navigator_outlet, scroll_view, swap_navigator, text, view};
use runtime_vocabulary::prims::MountPolicy;
use wire::{AppToDev, Command};

const HOME: Route<()> = Route::new("home", "/");
const ABOUT: Route<()> = Route::new("about", "/about");

/// The page scroller's top, the band it keeps clear, and where the
/// section sits below the scroller's top with the page at 0.
const SCROLLER_TOP: f32 = 50.0;
const PADDING: f32 = 40.0;
const SECTION_AT: f32 = 700.0;

fn rect(y: f32) -> ViewportRect {
    ViewportRect { x: 0.0, y, width: 300.0, height: 40.0 }
}

struct Wire {
    recorder: WireRecordingBackend,
    session: SceneSession,
    client: WireBackend<HostMock>,
    shared: Rc<Shared>,
    outbound: mpsc::Receiver<AppToDev>,
}

impl Wire {
    /// A website: one scroll view around a swap navigator's outlet; the
    /// about screen has a `team` section.
    fn mount() -> Wire {
        dev_server::scheduler::install();
        let recorder = WireRecordingBackend::new();
        let session = SceneSession::mount(&recorder, |_r| {}, move || {
            swap_navigator(&HOME)
                .screen(HOME, |_| text().content("home").build())
                .screen(ABOUT, |_| {
                    view()
                        .child(text().content("about").build())
                        .child(view().anchor("team").child(text().content("team").build()).build())
                        .build()
                })
                .mount_policy(MountPolicy::LazyDisposing)
                .layout(move || scroll_view().scroll_padding_top(PADDING).child(navigator_outlet()).build())
                .build()
        });
        let shared: Rc<Shared> = Rc::new(Shared::default());
        let (tx, outbound) = mpsc::channel::<AppToDev>();
        let client = WireBackend::new_with_shared(Rc::new(RefCell::new(HostMock::new(shared.clone()))), tx);
        let mut wire = Wire { recorder, session, client, shared, outbound };
        wire.pump();
        wire
    }

    /// Run the wire both ways until it is quiet, routing the client's
    /// reports as the sidecar does (a flush after each). Returns every
    /// command shipped.
    fn pump(&mut self) -> Vec<Command> {
        let mut shipped = Vec::new();
        loop {
            dev_server::scheduler::drive_pending();
            let cmds = self.recorder.drain_commands();
            if let Err(e) = self.client.apply_batch(cmds.clone()) {
                panic!("the client refused a command: {e:?}");
            }
            shipped.extend(cmds.iter().cloned());
            let msgs: Vec<AppToDev> = self.outbound.try_iter().collect();
            let quiet = msgs.is_empty();
            for msg in msgs {
                match msg {
                    AppToDev::ScrollViewScrolled { node, x, y } => self.recorder.dispatch_scroll(node, x, y),
                    AppToDev::LaidOut { pass, frames } => self.recorder.dispatch_laid_out(pass, frames),
                    _ => continue,
                }
                self.session.flush();
            }
            if quiet && cmds.is_empty() {
                return shipped;
            }
        }
    }

    /// The client's platform runs its layout pass.
    fn client_lays_out(&mut self) -> Vec<Command> {
        runtime_shared::after_layout::run_queued();
        self.pump()
    }

    /// The client's (mock platform) scroller.
    fn scroller(&self) -> host_mock::Node {
        let kinds = self.shared.kinds.borrow();
        let mut it = kinds.iter().filter(|(_, k)| k.as_str() == "scroll_view").map(|(n, _)| *n);
        let node = it.next().expect("the client created the scroll view");
        assert!(it.next().is_none(), "one scroll view");
        node
    }

    /// The client node the dev side named `name`.
    fn anchor(&self, name: &str) -> host_mock::Node {
        let suffix = format!(" {name}");
        self.shared
            .log
            .borrow()
            .iter()
            .filter_map(|l| l.strip_prefix("set_anchor n")?.strip_suffix(suffix.as_str())?.parse().ok())
            .last()
            .expect("the client named the anchor")
    }

    fn offset(&self) -> (f32, f32) {
        self.shared.scroll_offsets.borrow().get(&self.scroller()).copied().unwrap_or((0.0, 0.0))
    }
}

#[test]
fn regression_anchor_scrolls_over_the_dev_wire() {
    let mut w = Wire::mount();
    assert!(runtime_vocabulary::handlers::navigate("/about#team"));
    w.session.flush();
    let shipped = w.pump();
    let probe = shipped.iter().position(|c| matches!(c, Command::ReportLayout { .. }));
    let anchor = shipped.iter().position(|c| matches!(c, Command::SetAnchor { .. }));
    assert!(
        matches!((anchor, probe), (Some(a), Some(p)) if a < p),
        "the dev side asks for a layout report after the screen it waits for: {shipped:?}"
    );
    assert_eq!(w.offset(), (0.0, 0.0), "nothing scrolls before the client has laid out");

    let (page, team) = (w.scroller(), w.anchor("team"));
    w.shared.frames.borrow_mut().insert(page, rect(SCROLLER_TOP));
    w.shared.frames.borrow_mut().insert(team, rect(SCROLLER_TOP + SECTION_AT));
    let shipped = w.client_lays_out();
    assert!(
        shipped.iter().any(|c| matches!(c, Command::SetNodeScroll { y, .. } if *y == SECTION_AT - PADDING)),
        "the reveal ran with the client's frames: {shipped:?}"
    );
    assert_eq!(w.offset(), (0.0, SECTION_AT - PADDING));
}

/// The frames the client reported are what the recorder's
/// `absolute_frame` answers, for anchors and scroll views only.
#[test]
fn the_recorder_answers_absolute_frame_from_the_clients_report() {
    let mut w = Wire::mount();
    runtime_vocabulary::handlers::navigate("/about#team");
    w.session.flush();
    let shipped = w.pump();
    let team_id = shipped
        .iter()
        .find_map(|c| match c {
            Command::SetAnchor { node, name } if name == "team" => Some(*node),
            _ => None,
        })
        .expect("the anchor crossed");
    assert_eq!(w.recorder.absolute_frame(&team_id), None, "no report yet");
    let (page, team) = (w.scroller(), w.anchor("team"));
    w.shared.frames.borrow_mut().insert(page, rect(SCROLLER_TOP));
    w.shared.frames.borrow_mut().insert(team, rect(SCROLLER_TOP + SECTION_AT));
    w.client_lays_out();
    assert_eq!(w.recorder.absolute_frame(&team_id), Some(rect(SCROLLER_TOP + SECTION_AT)));
}
