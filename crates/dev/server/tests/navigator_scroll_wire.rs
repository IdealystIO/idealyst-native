//! A navigator's scroll restore over the runtime-server wire (#3923).
//!
//! The navigator runs on the dev side; the scroller is the client's. The
//! client reports every offset change (`AppToDev::ScrollViewScrolled`),
//! the recorder keeps the last one as the node's `node_scroll`, and a
//! restore crosses back as `Command::SetNodeScroll`. Before this, the
//! recorder had no `node_scroll` / `set_node_scroll`, so under `idealyst
//! dev` a new screen kept the old one's offset and Back restored nothing,
//! and a scroll view's `on_scroll` never ran.
//!
//! The recorder's stream is replayed into the real client replayer
//! (`dev_client::WireBackend`) over the mock host, which plays the
//! platform scroller: the test moves its offset and calls the `on_scroll`
//! the client handed it, as a reader scrolling would.
//!
//! Run with `cargo test -p dev-server --test navigator_scroll_wire`.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc;

use dev_client::WireBackend;
use dev_server::newcore::SceneSession;
use dev_server::WireRecordingBackend;
use host_mock::{HostMock, Shared};
use runtime_shared::primitives::navigator::Route;
use runtime_vocabulary::builders::{navigator_outlet, scroll_view, swap_navigator, text};
use runtime_vocabulary::prims::{MountPolicy, NavHandle};
use wire::{AppToDev, Command};

const HOME: Route<()> = Route::new("home", "/");
const ABOUT: Route<()> = Route::new("about", "/about");

struct Wire {
    recorder: WireRecordingBackend,
    session: SceneSession,
    client: WireBackend<HostMock>,
    shared: Rc<Shared>,
    outbound: mpsc::Receiver<AppToDev>,
    nav: NavHandle,
    /// The offsets the author's `on_scroll` saw, on the dev side.
    seen: Rc<RefCell<Vec<(f32, f32)>>>,
}

impl Wire {
    /// A website: one scroll view around a swap navigator's outlet.
    fn mount() -> Wire {
        // A restore is written again after the next layout pass, on a
        // microtask (`LifecycleOps::after_next_layout_pass`); a session
        // runs them on the sidecar's scheduler.
        dev_server::scheduler::install();
        let recorder = WireRecordingBackend::new();
        let nav_slot: Rc<RefCell<Option<NavHandle>>> = Rc::new(RefCell::new(None));
        let seen: Rc<RefCell<Vec<(f32, f32)>>> = Rc::default();
        let (fill, log) = (nav_slot.clone(), seen.clone());
        let session = SceneSession::mount(&recorder, |_r| {}, move || {
            let fill = fill.clone();
            let log = log.clone();
            swap_navigator(&HOME)
                .screen(HOME, |_| text().content("home").build())
                .screen(ABOUT, |_| text().content("about").build())
                .mount_policy(MountPolicy::LazyDisposing)
                .back_history(true)
                .layout(move || {
                    let log = log.clone();
                    scroll_view()
                        .on_scroll(move |x, y| log.borrow_mut().push((x, y)))
                        .child(navigator_outlet())
                        .build()
                })
                .on_handle(move |h| *fill.borrow_mut() = Some(h))
                .build()
        });
        let nav = nav_slot.borrow_mut().take().expect("on_handle filled at mount");
        let shared: Rc<Shared> = Rc::new(Shared::default());
        let (tx, outbound) = mpsc::channel::<AppToDev>();
        let client = WireBackend::new_with_shared(Rc::new(RefCell::new(HostMock::new(shared.clone()))), tx);
        let mut wire = Wire { recorder, session, client, shared, outbound, nav, seen };
        wire.pump();
        wire
    }

    /// Run the wire both ways until it is quiet, routing the client's
    /// scroll reports as the sidecar does (a flush after each) and running
/// the sidecar scheduler's pending microtasks. Returns
    /// every command shipped.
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
                if let AppToDev::ScrollViewScrolled { node, x, y } = msg {
                    self.recorder.dispatch_scroll(node, x, y);
                    self.session.flush();
                }
            }
            if quiet && cmds.is_empty() {
                return shipped;
            }
        }
    }

    /// The client's (mock platform) scroller.
    fn scroller(&self) -> host_mock::Node {
        let kinds = self.shared.kinds.borrow();
        let mut it = kinds.iter().filter(|(_, k)| k.as_str() == "scroll_view").map(|(n, _)| *n);
        let node = it.next().expect("the client created the scroll view");
        assert!(it.next().is_none(), "one scroll view");
        node
    }

    /// The reader scrolls the client's scroller to `y`.
    fn user_scrolls(&mut self, y: f32) {
        let node = self.scroller();
        self.shared.scroll_offsets.borrow_mut().insert(node, (0.0, y));
        let on_scroll = self.shared.scroll_handlers.borrow()[0].clone().expect("the client watches the scroller");
        on_scroll(0.0, y);
        self.pump();
    }

    /// Where the client's scroller is.
    fn offset(&self) -> (f32, f32) {
        self.shared.scroll_offsets.borrow().get(&self.scroller()).copied().unwrap_or((0.0, 0.0))
    }

    fn navigate(&mut self, act: impl FnOnce(&NavHandle)) -> Vec<Command> {
        act(&self.nav);
        self.session.flush();
        self.pump()
    }
}

#[test]
fn regression_back_restores_the_offset_over_the_dev_wire() {
    let mut w = Wire::mount();
    w.user_scrolls(300.0);
    assert_eq!(w.seen.borrow().last(), Some(&(0.0, 300.0)), "the author's on_scroll runs on the dev side");

    let shipped = w.navigate(|nav| nav.select(&ABOUT, ()));
    assert!(
        shipped.iter().any(|c| matches!(c, Command::SetNodeScroll { y, .. } if *y == 0.0)),
        "the new screen starts at its top: {shipped:?}"
    );
    assert_eq!(w.offset(), (0.0, 0.0));
    w.user_scrolls(40.0);

    w.navigate(|nav| nav.pop());
    assert_eq!(w.offset(), (0.0, 300.0), "Back lands where home was left");
}

/// The client's report is the truth: the recorder caches what it wrote,
/// and a report of where the client actually landed (clamped to shorter
/// content) replaces it.
#[test]
fn the_clients_report_replaces_the_offset_written() {
    let mut w = Wire::mount();
    w.user_scrolls(300.0);
    w.navigate(|nav| nav.select(&ABOUT, ()));
    w.navigate(|nav| nav.pop());
    // The client clamped the restore to 120 and says so.
    w.user_scrolls(120.0);
    w.navigate(|nav| nav.select(&ABOUT, ()));
    w.navigate(|nav| nav.pop());
    assert_eq!(w.offset(), (0.0, 120.0), "home was left at the offset the client reported");
}
