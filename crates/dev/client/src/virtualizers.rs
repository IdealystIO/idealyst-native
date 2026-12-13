//! Virtualizer replay: a `flat_list` the dev side renders, shown by the
//! client's REAL virtualizer.
//!
//! The rows live on the dev side, where the list's data and `render_item`
//! are. The client's backend owns the window: it decides which rows are
//! visible and asks for them through `VirtualizerCallbacks::mount_item`,
//! which must answer at once with a node. The row is a round trip away,
//! so `mount_item` answers with an empty **slot** view, sized to the row's
//! known or estimated size, and asks the dev side for the row
//! (`AppToDev::VirtualizerMountItem`). The dev side mounts it and answers
//! `Command::VirtualizerAttachItem`; the row's subtree arrives as ordinary
//! create commands just before, and is inserted into its slot.
//!
//! - **The slot holds its size until the row arrives.** In a Measured list
//!   the backend measures each row; an empty slot would measure 0 and be
//!   reported, and the list would jump. Sized to `item_size` it measures
//!   exactly what the list already uses, so nothing is reported until the
//!   row fills it and its fixed size comes off (`slot_style`). The backend
//!   re-lays out a row whose content changes after mount, the same path a
//!   restyle inside a mounted row takes, and measures it then.
//! - **The client keeps its own copy of the data**: keys and sizes from
//!   `CreateVirtualizer` / `VirtualizerDataChanged`, and sizes its backend
//!   measured (by key, so `item_size` returns them at once and the backend's
//!   measure loop converges as it does in-process). Measured sizes go to the
//!   dev side too, which keeps them for its next data snapshot.
//! - **A row released before it arrives** is released on the dev side as
//!   soon as it does; a row for a slot this client never made (a request
//!   from before a reconnect) likewise.
//! - Scrolls, anchor edges and the handle's commands cross the same way.
//!   Every scroll is reported so the dev-side handle's `scroll_offset()` /
//!   `is_at_end()` answer from the client's real scroller.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::{Rc, Weak};

use runtime_shared::accessibility::AccessibilityProps;
use runtime_shared::primitives::virtualizer::{Axis, VirtualLayout, VirtualizerHandle};
use runtime_shared::{FlexDirection, Length, StyleRules, Tokenized, VirtualizerCallbacks};
use runtime_vocabulary::caps;
#[allow(unused_imports)]
use runtime_vocabulary::caps::{StyleOps, ViewOps, VirtualizerOps};
use wire::{AppToDev, NodeId, ScopeId};

use crate::OutboundSender;

/// One list the client shows.
pub(crate) struct ClientVirtualizer<N: Clone + 'static> {
    pub(crate) node: N,
    shared: Rc<Shared<N>>,
}

/// What the callbacks the backend holds share with the replayer. Holds no
/// backend handle, so the backend owning the callbacks is no cycle.
struct Shared<N> {
    id: NodeId,
    horizontal: bool,
    data: RefCell<Data>,
    slots: RefCell<HashMap<u64, Slot<N>>>,
    next_slot: Cell<u64>,
    /// The client backend's handle, for `is_at_end()` with each scroll.
    handle: RefCell<Option<VirtualizerHandle>>,
    outbound: OutboundSender,
}

#[derive(Default)]
struct Data {
    keys: Vec<u64>,
    sizes: Vec<f32>,
    /// Sizes this client's backend measured, by key.
    measured: HashMap<u64, f32>,
    /// Surviving keys whose live row is stale (`item_changed`). A key
    /// leaves the set when its row is remounted.
    changed: HashSet<u64>,
}

impl Data {
    fn key(&self, idx: usize) -> u64 {
        // An index past the data (a backend mounting past the end while a
        // change is in flight) gets a key no item has.
        self.keys.get(idx).copied().unwrap_or(u64::MAX - idx as u64)
    }

    fn size(&self, idx: usize) -> f32 {
        let key = self.key(idx);
        self.measured.get(&key).copied().unwrap_or_else(|| self.sizes.get(idx).copied().unwrap_or(0.0))
    }
}

struct Slot<N> {
    node: N,
    key: u64,
    /// The dev-side scope of the row in it, once it arrived.
    scope: Option<u64>,
    /// The backend released it before its row arrived.
    released: bool,
}

/// A slot's style: a column (a row for a horizontal list) holding the
/// row, so the row stretches across the cell; with `main` its main-axis
/// size, until the row arrives.
fn slot_style(horizontal: bool, main: Option<f32>) -> Rc<StyleRules> {
    let main = main.map(|m| Tokenized::Literal(Length::Px(m)));
    Rc::new(StyleRules {
        flex_direction: Some(if horizontal { FlexDirection::Row } else { FlexDirection::Column }),
        height: if horizontal { None } else { main.clone() },
        width: if horizontal { main } else { None },
        ..Default::default()
    })
}

impl<N: Clone + 'static> ClientVirtualizer<N> {
    /// Create the backend virtualizer for wire list `id`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn create<B>(
        backend: &Rc<RefCell<B>>,
        outbound: &OutboundSender,
        id: NodeId,
        overscan: f32,
        layout: VirtualLayout,
        size: wire::WireItemSize,
        keys: Vec<u64>,
        a11y: &AccessibilityProps,
        item_diff: bool,
    ) -> Self
    where
        B: caps::AllCaps<Node = N> + 'static,
    {
        let shared = Rc::new(Shared {
            id,
            horizontal: matches!(layout.axis, Axis::Horizontal),
            data: RefCell::new(Data { keys, sizes: size.sizes, ..Default::default() }),
            slots: RefCell::new(HashMap::new()),
            next_slot: Cell::new(0),
            handle: RefCell::new(None),
            outbound: outbound.clone(),
        });
        let weak_backend: Weak<RefCell<B>> = Rc::downgrade(backend);

        let callbacks = VirtualizerCallbacks {
            item_count: {
                let s = shared.clone();
                Rc::new(move || s.data.borrow().keys.len())
            },
            item_key: {
                let s = shared.clone();
                Rc::new(move |i| s.data.borrow().key(i))
            },
            item_size: {
                let s = shared.clone();
                Rc::new(move |i| s.data.borrow().size(i))
            },
            measure_sizes: size.measured,
            // Called by the backend outside its own borrow (the
            // vocabulary's virtualizer contract), so creating the slot
            // through it here is safe.
            mount_item: {
                let s = shared.clone();
                Rc::new(move |i| {
                    let backend = weak_backend.upgrade().expect("a virtualizer outlives its backend");
                    let (key, main) = {
                        let mut data = s.data.borrow_mut();
                        let key = data.key(i);
                        data.changed.remove(&key);
                        (key, data.size(i))
                    };
                    let node = {
                        let mut b = backend.borrow_mut();
                        let node = b.create_view(&AccessibilityProps::default());
                        b.apply_style(&node, &slot_style(s.horizontal, Some(main)));
                        node
                    };
                    let slot = s.next_slot.get();
                    s.next_slot.set(slot.wrapping_add(1));
                    s.slots.borrow_mut().insert(slot, Slot { node: node.clone(), key, scope: None, released: false });
                    let _ = s.outbound.send(AppToDev::VirtualizerMountItem { virtualizer: s.id, index: i, key, slot });
                    (node, slot)
                })
            },
            release_item: {
                let s = shared.clone();
                Rc::new(move |slot| {
                    let mut slots = s.slots.borrow_mut();
                    let Some(entry) = slots.get_mut(&slot) else { return };
                    match entry.scope {
                        Some(scope) => {
                            slots.remove(&slot);
                            drop(slots);
                            let _ = s.outbound.send(AppToDev::VirtualizerReleaseItem {
                                virtualizer: s.id,
                                scope: ScopeId(scope),
                            });
                        }
                        // Released when its row arrives (`attach`).
                        None => entry.released = true,
                    }
                })
            },
            set_measured_size: {
                let s = shared.clone();
                Rc::new(move |slot, size| {
                    // An empty slot measures at the size it was given,
                    // which is the size the list already uses; only a
                    // filled slot's measurement is the row's.
                    let Some((key, scope)) = s.slots.borrow().get(&slot).and_then(|e| Some((e.key, e.scope?))) else {
                        return;
                    };
                    s.data.borrow_mut().measured.insert(key, size);
                    let _ = s.outbound.send(AppToDev::VirtualizerMeasuredSize {
                        virtualizer: s.id,
                        scope: ScopeId(scope),
                        size,
                    });
                })
            },
            on_scroll: Some({
                let s = shared.clone();
                Rc::new(move |x, y| {
                    let at_end = s.handle.borrow().as_ref().map_or(true, |h| h.is_at_end());
                    let _ = s.outbound.send(AppToDev::VirtualizerScrolled { virtualizer: s.id, x, y, at_end });
                })
            }),
            item_changed: item_diff.then(|| {
                let s = shared.clone();
                Rc::new(move |i: usize| {
                    let data = s.data.borrow();
                    data.changed.contains(&data.key(i))
                }) as Rc<dyn Fn(usize) -> bool>
            }),
        };

        let node = backend.borrow_mut().create_virtualizer(callbacks, overscan, layout, a11y);
        *shared.handle.borrow_mut() = Some(backend.borrow().make_virtualizer_handle(&node));
        Self { node, shared }
    }

    /// The list's data changed on the dev side: take the new copy, then
    /// let the backend reconcile.
    pub(crate) fn data_changed<B>(&self, backend: &Rc<RefCell<B>>, keys: Vec<u64>, size: wire::WireItemSize, changed: Vec<u64>)
    where
        B: caps::AllCaps<Node = N> + 'static,
    {
        {
            let mut data = self.shared.data.borrow_mut();
            data.keys = keys;
            data.sizes = size.sizes;
            data.changed = changed.into_iter().collect();
        }
        backend.borrow_mut().virtualizer_data_changed(&self.node);
    }

    /// The row for `slot` arrived: fill the slot, or release the row if
    /// the slot is gone.
    pub(crate) fn attach<B>(&self, backend: &Rc<RefCell<B>>, slot: u64, child: N, scope: u64)
    where
        B: caps::AllCaps<Node = N> + 'static,
    {
        let mut slots = self.shared.slots.borrow_mut();
        let release = match slots.get_mut(&slot) {
            Some(entry) if !entry.released => {
                entry.scope = Some(scope);
                let mut slot_node = entry.node.clone();
                drop(slots);
                let mut b = backend.borrow_mut();
                b.apply_style(&slot_node, &slot_style(self.shared.horizontal, None));
                b.insert(&mut slot_node, child);
                false
            }
            Some(_) => {
                slots.remove(&slot);
                true
            }
            None => true,
        };
        if release {
            let _ = self.shared.outbound.send(AppToDev::VirtualizerReleaseItem {
                virtualizer: self.shared.id,
                scope: ScopeId(scope),
            });
        }
    }

    /// The client backend's handle, for the handle commands.
    pub(crate) fn handle(&self) -> Option<VirtualizerHandle> {
        self.shared.handle.borrow().clone()
    }

    /// Wire list id (for the anchor callbacks).
    pub(crate) fn id(&self) -> NodeId {
        self.shared.id
    }

    pub(crate) fn outbound(&self) -> &OutboundSender {
        &self.shared.outbound
    }
}
