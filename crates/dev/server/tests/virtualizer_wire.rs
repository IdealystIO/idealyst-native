//! A `flat_list` over the runtime-server wire: the dev side renders the
//! rows, the client's real virtualizer decides which ones it shows.
//!
//! The recorder's stream is replayed into the real client replayer
//! (`dev_client::WireBackend`) over the all-caps mock host, and the
//! client's messages go back through `WireRecordingBackend::
//! dispatch_virtualizer`, as the sidecar routes them. The mock host keeps
//! the `VirtualizerCallbacks` the client hands its backend, so each test
//! plays the backend: it asks for rows, releases them, measures them and
//! scrolls, the way a platform virtualizer does as the reader scrolls.
//!
//! Run with `cargo test -p dev-server --test virtualizer_wire`.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc;

use dev_client::WireBackend;
use dev_server::newcore::SceneSession;
use dev_server::WireRecordingBackend;
use host_mock::{HostMock, Node, Shared};
use runtime_shared::primitives::virtualizer::VirtualizerHandle;
use runtime_shared::VirtualizerCallbacks;
use runtime_vocabulary::glue::{flat_list, text, FlatListItemSize, IntoElement as _, ListAnchor};
use runtime_world::{signal, Signal};
use wire::{AppToDev, Command};

#[derive(Clone, PartialEq)]
struct Item {
    id: u64,
    label: &'static str,
}

fn items(list: &[(u64, &'static str)]) -> Vec<Item> {
    list.iter().map(|&(id, label)| Item { id, label }).collect()
}

/// The size every row starts at (a Measured list's estimate).
const ESTIMATE: f32 = 20.0;

struct Wire {
    recorder: WireRecordingBackend,
    session: SceneSession,
    client: WireBackend<HostMock>,
    shared: Rc<Shared>,
    outbound: mpsc::Receiver<AppToDev>,
    data: Signal<Vec<Item>>,
    handle: Rc<RefCell<Option<VirtualizerHandle>>>,
    /// What the author's callbacks saw, on the dev side.
    events: Rc<RefCell<Vec<String>>>,
}

impl Wire {
    fn mount(initial: Vec<Item>) -> Wire {
        let recorder = WireRecordingBackend::new();
        let data_slot: Rc<RefCell<Option<Signal<Vec<Item>>>>> = Rc::new(RefCell::new(None));
        let handle: Rc<RefCell<Option<VirtualizerHandle>>> = Rc::new(RefCell::new(None));
        let events: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
        let (d, h) = (data_slot.clone(), handle.clone());
        let (e1, e2, e3) = (events.clone(), events.clone(), events.clone());
        let session = SceneSession::mount(&recorder, |_r| {}, move || {
            let data = signal(initial);
            *d.borrow_mut() = Some(data);
            flat_list::<_, _, (), _>(
                data,
                |_, item: &Item| item.id,
                FlatListItemSize::Measured(Rc::new(|_, _| ESTIMATE)),
                |_, item: &Item| text(item.label).into_element(),
            )
            .anchor(ListAnchor::End)
            .content_inset_end(64.0)
            .on_at_end(move |at_end| e1.borrow_mut().push(format!("at_end {at_end}")))
            .on_start_reached(move || e2.borrow_mut().push("start_reached".into()))
            .on_scroll(move |x, y| e3.borrow_mut().push(format!("scroll {x} {y}")))
            .on_handle(move |handle| *h.borrow_mut() = Some(handle))
            .into_element()
        });
        let data = data_slot.borrow_mut().take().expect("the app ran at mount");
        let shared: Rc<Shared> = Rc::new(Shared::default());
        let (tx, outbound) = mpsc::channel::<AppToDev>();
        let client = WireBackend::new_with_shared(Rc::new(RefCell::new(HostMock::new(shared.clone()))), tx);
        let mut wire = Wire { recorder, session, client, shared, outbound, data, handle, events };
        wire.pump();
        wire
    }

    /// Run the wire both ways until it is quiet: the recorder's commands
    /// to the client, the client's messages to the recorder (each one
    /// flushed after, as the sidecar does). Returns every command shipped.
    fn pump(&mut self) -> Vec<Command> {
        let mut shipped = Vec::new();
        loop {
            let cmds = self.recorder.drain_commands();
            if let Err(e) = self.client.apply_batch(cmds.clone()) {
                panic!("the client refused a command: {e:?}");
            }
            shipped.extend(cmds.iter().cloned());
            let msgs: Vec<AppToDev> = self.outbound.try_iter().collect();
            let quiet = msgs.is_empty();
            for msg in msgs {
                if self.recorder.dispatch_virtualizer(&msg) {
                    self.session.flush();
                }
            }
            if quiet && cmds.is_empty() {
                return shipped;
            }
        }
    }

    /// The callbacks the client handed its backend.
    fn callbacks(&self) -> VirtualizerCallbacks<Node> {
        let all = self.shared.virtualizers.borrow();
        assert_eq!(all.len(), 1, "the client created exactly one backend virtualizer");
        let c = &all[0];
        VirtualizerCallbacks {
            item_count: c.item_count.clone(),
            item_key: c.item_key.clone(),
            item_size: c.item_size.clone(),
            measure_sizes: c.measure_sizes,
            mount_item: c.mount_item.clone(),
            release_item: c.release_item.clone(),
            set_measured_size: c.set_measured_size.clone(),
            on_scroll: c.on_scroll.clone(),
            item_changed: c.item_changed.clone(),
        }
    }

    /// What the backend's slot `node` shows: its one child's create line.
    fn row_in(&self, slot: Node) -> Option<String> {
        let children = self.shared.children.borrow();
        let kids = children.get(&slot)?;
        assert!(kids.len() <= 1, "a slot holds one row: {kids:?}");
        kids.first().map(|k| self.shared.kinds.borrow()[k].clone())
    }

    fn set_data(&mut self, list: &[(u64, &'static str)]) {
        let data = self.data;
        self.session.world().enter(|| data.set(items(list)));
        self.session.flush();
    }
}

/// REGRESSION (#2916): over the runtime-server wire a `flat_list` showed
/// nothing. The recorder dropped the list's callbacks and the client's
/// `CreateVirtualizer` was a stub, so no backend virtualizer existed and
/// no row ever mounted. Now the client's backend gets a virtualizer
/// over the dev side's data, and each row it asks for arrives in the slot
/// it was handed.
#[test]
fn regression_a_flat_list_over_the_wire_shows_the_rows_its_client_asks_for() {
    let mut wire = Wire::mount(items(&[(1, "one"), (2, "two"), (3, "three")]));
    let cb = wire.callbacks();
    assert_eq!((cb.item_count)(), 3);
    assert_eq!((0..3).map(|i| (cb.item_key)(i)).collect::<Vec<_>>(), vec![1, 2, 3]);
    assert!(cb.measure_sizes);
    assert_eq!((cb.item_size)(1), ESTIMATE);

    let (slot0, _) = (cb.mount_item)(0);
    let (slot2, _) = (cb.mount_item)(2);
    assert_eq!(wire.row_in(slot0), None, "a slot is empty until its row arrives");
    wire.pump();
    assert_eq!(wire.row_in(slot0).as_deref(), Some("text \"one\""));
    assert_eq!(wire.row_in(slot2).as_deref(), Some("text \"three\""));
}

/// The slot holds the row's size until the row arrives, then lets the
/// row size it, so a Measured backend never measures an empty slot.
#[test]
fn an_empty_slot_holds_its_rows_size_until_the_row_arrives() {
    let mut wire = Wire::mount(items(&[(1, "one")]));
    let cb = wire.callbacks();
    wire.shared.log.borrow_mut().clear();
    *wire.shared.style_line.borrow_mut() =
        Some(Rc::new(|node, style| format!("apply_style n{node} height={:?}", style.height)));
    let (slot, _) = (cb.mount_item)(0);
    wire.pump();
    let styles: Vec<String> = wire
        .shared
        .log
        .borrow()
        .iter()
        .filter(|l| l.starts_with(&format!("apply_style n{slot} ")))
        .cloned()
        .collect();
    assert_eq!(styles.len(), 2, "{styles:?}");
    assert!(styles[0].contains("Px(20.0)"), "the empty slot is the estimate: {}", styles[0]);
    assert!(styles[1].ends_with("height=None"), "the filled slot sizes to its row: {}", styles[1]);
}

/// A row the backend recycles is released on the dev side, freeing its
/// scope and its nodes on both ends; the next row it asks for arrives.
#[test]
fn a_released_row_is_freed_on_both_ends() {
    let mut wire = Wire::mount(items(&[(1, "one"), (2, "two"), (3, "three")]));
    let cb = wire.callbacks();
    let (_slot0, id0) = (cb.mount_item)(0);
    wire.pump();
    let baseline = wire.client.node_count();

    (cb.release_item)(id0);
    let shipped = wire.pump();
    assert!(
        shipped.iter().any(|c| matches!(c, Command::ReleaseSubtree { .. })),
        "the dev side drops the row's scope and releases its nodes: {shipped:?}"
    );
    assert!(wire.client.node_count() < baseline, "the client forgets the row's nodes");

    let (slot2, _) = (cb.mount_item)(2);
    wire.pump();
    assert_eq!(wire.row_in(slot2).as_deref(), Some("text \"three\""));
}

/// A row released before it arrived is released on the dev side when it
/// does, and never fills the slot the backend already let go.
#[test]
fn a_row_released_before_it_arrives_is_freed_when_it_does() {
    let mut wire = Wire::mount(items(&[(1, "one")]));
    let cb = wire.callbacks();
    let (slot, id) = (cb.mount_item)(0);
    (cb.release_item)(id);
    let shipped = wire.pump();
    assert!(shipped.iter().any(|c| matches!(c, Command::VirtualizerAttachItem { .. })));
    assert!(
        shipped.iter().any(|c| matches!(c, Command::ReleaseSubtree { .. })),
        "the late row is released: {shipped:?}"
    );
    assert_eq!(wire.row_in(slot), None);
}

/// A data change reaches the client's copy before its backend
/// reconciles, and a surviving key whose item changed is reported stale
/// (`item_changed`) until its row is remounted.
#[test]
fn a_data_change_rekeys_the_client_and_marks_changed_survivors() {
    let mut wire = Wire::mount(items(&[(1, "one"), (2, "two"), (3, "three")]));
    let cb = wire.callbacks();
    let (_, _) = (cb.mount_item)(0);
    let (_, _) = (cb.mount_item)(1);
    wire.pump();

    wire.shared.log.borrow_mut().clear();
    wire.set_data(&[(2, "TWO"), (1, "one"), (4, "four")]);
    wire.pump();
    assert!(
        wire.shared.log.borrow().iter().any(|l| l.starts_with("virtualizer_data_changed")),
        "the client's backend is told"
    );
    assert_eq!((0..(cb.item_count)()).map(|i| (cb.item_key)(i)).collect::<Vec<_>>(), vec![2, 1, 4]);
    let changed = cb.item_changed.clone().expect("flat_list data has change detection");
    assert!(changed(0), "key 2's row was rendered from \"two\"");
    assert!(!changed(1), "key 1 is unchanged");
    assert!(!changed(2), "key 4 has no live row");

    // The backend remounts the stale row: it shows the new item.
    let (slot, _) = (cb.mount_item)(0);
    assert!(!changed(0), "remounting clears it");
    wire.pump();
    assert_eq!(wire.row_in(slot).as_deref(), Some("text \"TWO\""));
}

/// A row the client measured takes that size at once on the client (so
/// its backend's measure loop converges) and on the dev side (so the next
/// data snapshot carries it).
#[test]
fn a_measured_row_size_reaches_both_ends() {
    let mut wire = Wire::mount(items(&[(1, "one"), (2, "two")]));
    let cb = wire.callbacks();
    let (_, id) = (cb.mount_item)(1);
    wire.pump();
    (cb.set_measured_size)(id, 33.0);
    assert_eq!((cb.item_size)(1), 33.0);
    wire.pump();

    wire.set_data(&[(1, "one"), (2, "two"), (3, "three")]);
    let shipped = wire.pump();
    let sizes = shipped
        .iter()
        .find_map(|c| match c {
            Command::VirtualizerDataChanged { size, .. } => Some(size.sizes.clone()),
            _ => None,
        })
        .expect("the change crossed");
    assert_eq!(sizes, vec![ESTIMATE, 33.0, ESTIMATE]);
}

/// REGRESSION (#2901): the runtime-server proxy dropped a list's anchor
/// and content inset, so an end-anchored chat with a reply-box inset was
/// a start-anchored list with none. Both reach the client's backend, and
/// its anchor edges come back to the author's callbacks.
#[test]
fn regression_a_lists_anchor_and_content_inset_reach_the_client() {
    let mut wire = Wire::mount(items(&[(1, "one")]));
    let log = wire.shared.log.borrow().clone();
    assert!(
        log.iter().any(|l| l.starts_with("virtualizer_anchor ") && l.contains("End start=true") && l.ends_with("at_end=true")),
        "the anchor reaches the client's backend: {log:?}"
    );
    assert!(
        log.iter().any(|l| l.starts_with("virtualizer_content_inset ") && l.ends_with("start=0 end=64")),
        "the inset reaches the client's backend: {log:?}"
    );

    let anchor = wire.shared.virtualizer_anchors.borrow()[0].1.clone();
    (anchor.on_at_end.expect("on_at_end crosses"))(false);
    (anchor.on_start_reached.expect("on_start_reached crosses"))();
    wire.pump();
    assert_eq!(*wire.events.borrow(), vec!["at_end false".to_string(), "start_reached".to_string()]);
}

/// A late-joining client's snapshot carries the anchor and inset too.
#[test]
fn a_fresh_clients_snapshot_carries_the_anchor_and_inset() {
    let wire = Wire::mount(items(&[(1, "one")]));
    let snap = wire.recorder.snapshot();
    assert!(snap.iter().any(|c| matches!(c, Command::ConfigureVirtualizerAnchor { anchor: wire::WireListAnchor::End, .. })));
    assert!(snap.iter().any(|c| matches!(c, Command::SetVirtualizerContentInset { end, .. } if *end == 64.0)));
}

/// Scrolls reach the author's `on_scroll` and the dev-side handle's
/// reads; the handle's commands reach the client's backend.
#[test]
fn scrolls_and_handle_calls_cross_both_ways() {
    let mut wire = Wire::mount(items(&[(1, "one"), (2, "two"), (3, "three")]));
    let cb = wire.callbacks();
    host_mock::take_handle_log();
    (cb.on_scroll.clone().expect("the client always reports scrolls"))(0.0, 120.0);
    wire.pump();
    assert_eq!(*wire.events.borrow(), vec!["scroll 0 120".to_string()]);

    let handle = wire.handle.borrow().clone().expect("on_handle filled at mount");
    assert_eq!(handle.scroll_offset(), (0.0, 120.0));
    assert!(handle.is_at_end(), "the client's is_at_end() rode along");

    handle.scroll_to_index(2);
    handle.scroll_to(0.0, 40.0);
    handle.scroll_to_end();
    handle.hold_leading(2);
    wire.pump();
    let calls: Vec<String> = host_mock::take_handle_log()
        .into_iter()
        .filter(|l| l.starts_with("scroll_to") || l.starts_with("hold_leading"))
        .map(|l| l.rsplit_once(' ').map(|(call, _node)| call.to_string()).unwrap_or(l))
        .collect();
    assert_eq!(calls, vec!["scroll_to_index 2", "scroll_to 0 40", "scroll_to_end", "hold_leading 2"]);
}

/// A list that goes takes its live rows with it on the client, and a
/// request for it still in flight is dropped, not answered.
#[test]
fn a_gone_list_releases_its_rows_and_drops_late_requests() {
    let mut wire = Wire::mount(items(&[(1, "one")]));
    let cb = wire.callbacks();
    let (_, _) = (cb.mount_item)(0);
    let row = wire
        .pump()
        .iter()
        .find_map(|c| match c {
            Command::VirtualizerAttachItem { child, .. } => Some(*child),
            _ => None,
        })
        .expect("the row arrived");
    let virtualizer = wire
        .recorder
        .snapshot()
        .iter()
        .find_map(|c| match c {
            Command::CreateVirtualizer { id, .. } => Some(*id),
            _ => None,
        })
        .expect("the list is in the scene");
    drop(std::mem::replace(&mut wire.session, SceneSession::mount(&wire.recorder, |_r| {}, || text("x").into_element())));
    let teardown = wire.recorder.drain_commands();
    assert!(
        teardown.iter().any(|c| matches!(c, Command::ReleaseSubtree { root, .. } if *root == row)),
        "the list's live row is released with it: {teardown:?}"
    );
    let msg = AppToDev::VirtualizerMountItem { virtualizer, index: 0, key: 1, slot: 0 };
    assert!(wire.recorder.dispatch_virtualizer(&msg), "it is a virtualizer message");
    assert!(
        !wire.recorder.drain_commands().iter().any(|c| matches!(c, Command::VirtualizerAttachItem { .. })),
        "nothing answers for a released list"
    );
}
