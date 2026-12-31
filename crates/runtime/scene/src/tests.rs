//! The scene suite: scene-layer behavior tests plus driver-invariant tests
//! that assert the golden-pinned behaviors directly at the unit level —
//! the parity crate (`scene-parity`) then re-asserts them against the
//! shared goldens.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use runtime_world::{effect, signal, World};

use super::*;

// ============================================================================
// Test host + vocabulary
// ============================================================================

/// A recording host. Nodes are creation-order `u32`s; ops mirror the
/// scene-parity recorder's format so sequences read the same everywhere.
///
/// It ALSO keeps a real parent→children model (`tree`). The op log alone
/// cannot answer "did these two mount strategies produce the same tree?",
/// because two different op sequences can converge on the same structure —
/// which is exactly the question the deferred-payload tests must settle.
struct TestHost {
    ops: Rc<RefCell<Vec<String>>>,
    labels: Rc<RefCell<HashMap<u32, String>>>,
    /// Parent → children, in order. Maintained by applying the same op
    /// semantics a real host implements (DOM `insertBefore` for
    /// `insert_at`, including its move-an-existing-child behavior).
    tree: Rc<RefCell<HashMap<u32, Vec<u32>>>>,
    next: u32,
    splice: bool,
}

impl TestHost {
    fn create(&mut self, label: &str) -> u32 {
        let n = self.next;
        self.next += 1;
        self.ops.borrow_mut().push(format!("create n{n} {label}"));
        self.labels.borrow_mut().insert(n, label.to_string());
        n
    }
}

impl Host for TestHost {
    type Node = u32;

    fn insert(&mut self, parent: &mut u32, child: u32) {
        self.ops
            .borrow_mut()
            .push(format!("insert n{parent} <- n{child}"));
        self.tree.borrow_mut().entry(*parent).or_default().push(child);
    }

    fn insert_many(&mut self, parent: &mut u32, children: Vec<u32>) {
        let kids: Vec<String> = children.iter().map(|c| format!("n{c}")).collect();
        self.ops
            .borrow_mut()
            .push(format!("insert_many n{parent} <- [{}]", kids.join(", ")));
        self.tree
            .borrow_mut()
            .entry(*parent)
            .or_default()
            .extend(children);
    }

    fn insert_at(&mut self, parent: &mut u32, child: u32, index: usize) {
        self.ops
            .borrow_mut()
            .push(format!("insert_at n{parent} <- n{child} @ {index}"));
        let mut tree = self.tree.borrow_mut();
        let kids = tree.entry(*parent).or_default();
        // DOM `insertBefore` semantics: the reference child is resolved
        // BEFORE the node is detached from its old position (the keyed
        // reconciler's reorder pass depends on that ordering).
        let reference = kids.get(index).copied();
        if reference == Some(child) {
            return; // inserted before itself: already in place, as in the DOM
        }
        kids.retain(|c| *c != child);
        match reference.and_then(|r| kids.iter().position(|c| *c == r)) {
            Some(pos) => kids.insert(pos, child),
            None => kids.push(child),
        }
    }

    fn remove_child(&mut self, parent: &u32, child: &u32) {
        self.ops
            .borrow_mut()
            .push(format!("remove_child n{parent} -x n{child}"));
        if let Some(kids) = self.tree.borrow_mut().get_mut(parent) {
            kids.retain(|c| c != child);
        }
    }

    fn clear_children(&mut self, node: &u32) {
        self.ops.borrow_mut().push(format!("clear_children n{node}"));
        if let Some(kids) = self.tree.borrow_mut().get_mut(node) {
            kids.clear();
        }
    }

    fn create_anchor(&mut self) -> u32 {
        self.create("anchor")
    }

    fn supports_splice(&self) -> bool {
        self.splice
    }
}

/// Container payload: mounts a node, realizes children into it.
struct V;
/// Leaf payload: mounts a node labeled with its text.
struct T(String);
/// A payload nobody registers (miss diagnostics).
struct Unregistered;
/// Multi-node payload (`Element::Many`): N sibling leaf rows.
struct Rep(usize);
/// A Many payload nobody registers (miss diagnostics).
struct UnregisteredMany;
/// A payload whose handler exercises `MountCx::realize_detached`.
struct Portal {
    content: RefCell<Option<Element>>,
    grabbed: Rc<RefCell<Option<(u32, Realized<u32>)>>>,
}

fn v(children: Vec<Element>) -> Element {
    item(V, children)
}

fn t(label: &str) -> Element {
    item(T(label.to_string()), vec![])
}

struct Rig {
    world: World,
    backend: Rc<RefCell<TestHost>>,
    registry: Rc<Registry<TestHost>>,
    ops: Rc<RefCell<Vec<String>>>,
    labels: Rc<RefCell<HashMap<u32, String>>>,
    tree: Rc<RefCell<HashMap<u32, Vec<u32>>>>,
}

impl Rig {
    fn new(splice: bool) -> Rig {
        Rig::with_registry(splice, |_| {})
    }

    /// [`Rig::new`] plus extra boot registration/declaration — the seam
    /// the deferred-payload tests need.
    fn with_registry(splice: bool, boot: impl FnOnce(&mut Registry<TestHost>)) -> Rig {
        let ops: Rc<RefCell<Vec<String>>> = Rc::default();
        let labels: Rc<RefCell<HashMap<u32, String>>> = Rc::default();
        let tree: Rc<RefCell<HashMap<u32, Vec<u32>>>> = Rc::default();
        let backend = Rc::new(RefCell::new(TestHost {
            ops: ops.clone(),
            labels: labels.clone(),
            tree: tree.clone(),
            next: 0,
            splice,
        }));
        let mut registry: Registry<TestHost> = Registry::new();
        registry.register::<V, _>(|cx, _p, children| {
            let mut node = cx.backend().borrow_mut().create("view");
            cx.realize_children_into(&mut node, children);
            node
        });
        registry.register::<T, _>(|cx, p, _children| cx.backend().borrow_mut().create(&p.0));
        registry.register::<Portal, _>(|cx, p, _children| {
            let content = p.content.borrow_mut().take().expect("portal content");
            let pair = cx.realize_detached(content);
            *p.grabbed.borrow_mut() = Some(pair);
            cx.backend().borrow_mut().create("portal-host")
        });
        // Multi-node payload: `count` leaf rows realized in place
        // (ambient-collector-owned) and attached with ONE insert_many —
        // the vocabulary repeat handler's fallback shape.
        registry.register_many::<Rep, _>(|cx, p, parent| {
            let mut lives = Vec::with_capacity(p.0);
            let mut nodes = Vec::with_capacity(p.0);
            for i in 0..p.0 {
                let live = cx.realize_in_place(t(&format!("row{i}")));
                nodes.extend(live.collect_nodes());
                lives.push(live);
            }
            let count = nodes.len();
            cx.backend().borrow_mut().insert_many(parent, nodes);
            (LiveNode::Fragment(lives), count)
        });
        boot(&mut registry);
        Rig {
            world: World::new(),
            backend,
            registry: Rc::new(registry),
            ops,
            labels,
            tree,
        }
    }

    fn realize(&self, element: Element) -> Realized<u32> {
        self.world
            .enter(|| realize(&self.backend, &self.registry, element))
    }

    /// The live tree under `root`, as nested `label[children]` text. Two
    /// rigs that produce equal strings produced equal trees, regardless of
    /// which ops got them there.
    fn dom(&self, root: u32) -> String {
        fn walk(
            labels: &HashMap<u32, String>,
            tree: &HashMap<u32, Vec<u32>>,
            node: u32,
            out: &mut String,
        ) {
            out.push_str(&labels[&node]);
            let kids = tree.get(&node).map(|k| k.as_slice()).unwrap_or(&[]);
            if kids.is_empty() {
                return;
            }
            out.push('[');
            for (i, kid) in kids.iter().enumerate() {
                if i > 0 {
                    out.push(' ');
                }
                walk(labels, tree, *kid, out);
            }
            out.push(']');
        }
        let mut out = String::new();
        walk(&self.labels.borrow(), &self.tree.borrow(), root, &mut out);
        out
    }

    /// Drain the ops recorded since the last call.
    fn take_ops(&self) -> Vec<String> {
        std::mem::take(&mut self.ops.borrow_mut())
    }

    fn flush(&self) {
        self.world.flush();
    }
}

fn counter() -> Rc<Cell<usize>> {
    Rc::new(Cell::new(0))
}

/// Register a probe effect in the CURRENT build scope whose cleanup bumps
/// `drops` — makes scope teardown observable.
fn drop_probe(drops: &Rc<Cell<usize>>) {
    let drops = drops.clone();
    effect(move || {
        let drops = drops.clone();
        move || drops.set(drops.get() + 1)
    });
}

/// Register a probe effect whose cleanup appends `cleanup <label>` to the
/// shared op log — pins dispose ORDERING relative to structural ops.
fn cleanup_marker(ops: &Rc<RefCell<Vec<String>>>, label: &str) {
    let ops = ops.clone();
    let label = label.to_string();
    effect(move || {
        let ops = ops.clone();
        let label = label.clone();
        move || ops.borrow_mut().push(format!("cleanup {label}"))
    });
}

/// Flatten the live tree into visible labels, in order, following holes and keyed rows through their slots.
/// Anchors are structural, not content, and are skipped.
fn render_labels(rig: &Rig, realized: &Realized<u32>) -> Vec<String> {
    fn walk(labels: &HashMap<u32, String>, node: &LiveNode<u32>, out: &mut Vec<String>) {
        match node {
            LiveNode::Item { node, children, .. } => {
                out.push(labels[node].clone());
                for child in children {
                    walk(labels, child, out);
                }
            }
            LiveNode::Fragment(children) => {
                for child in children {
                    walk(labels, child, out);
                }
            }
            LiveNode::Dyn(dyn_live) => dyn_live.with_current(|current| {
                if let Some(realized) = current {
                    walk(labels, &realized.root, out);
                }
            }),
            LiveNode::Keyed(keyed) => match keyed {
                KeyedLive::Anchored { slot, .. } => {
                    if let Some(realized) = slot.borrow().as_ref() {
                        walk(labels, &realized.root, out);
                    }
                }
                KeyedLive::Spliced { state } => {
                    for entry in &state.borrow().rows {
                        walk(labels, &entry.realized.root, out);
                    }
                }
            },
            // Parked contributes nothing visible (its placeholder is an
            // anchor, and anchors are structure, not content); drained
            // walks the subtree the late handler produced.
            LiveNode::Deferred(deferred) => deferred.with_current(|current| {
                if let Some(realized) = current {
                    walk(labels, &realized.root, out);
                }
            }),
        }
    }
    let mut out = Vec::new();
    walk(&rig.labels.borrow(), &realized.root, &mut out);
    out
}

// ============================================================================
// Scene basics
// ============================================================================

#[test]
fn key_conversions() {
    assert_eq!(Key::from(3i32), Key::Int(3));
    assert_eq!(Key::from(-7i64), Key::Int(-7));
    assert_eq!(Key::from(3u32), Key::UInt(3));
    assert_eq!(Key::from(3usize), Key::UInt(3));
    assert_eq!(Key::from("a"), Key::Str("a".to_string()));
    assert_eq!(Key::from(String::from("b")), Key::Str("b".to_string()));
}

#[test]
fn realize_walks_structure() {
    let rig = Rig::new(true);
    let shell = rig.realize(v(vec![t("a"), fragment(vec![t("b"), t("c")])]));
    assert_eq!(render_labels(&rig, &shell), ["view", "a", "b", "c"]);
    // The walk emitted real structural ops: fragment children splice flat
    // into the view as ordinary inserts.
    assert_eq!(
        rig.take_ops(),
        [
            "create n0 view",
            "create n1 a",
            "insert n0 <- n1",
            "create n2 b",
            "insert n0 <- n2",
            "create n3 c",
            "insert n0 <- n3",
        ]
    );
}

#[test]
fn dyn_holes_swap_and_tear_down() {
    let rig = Rig::new(true);
    let drops = counter();
    let s = rig.world.enter(|| signal(true));
    let drops_b = drops.clone();
    let shell = rig.realize(v(vec![dyn_keyed(
        move || s.get(),
        move |&on| {
            if on {
                drop_probe(&drops_b);
                t("on")
            } else {
                t("off")
            }
        },
    )]));
    assert_eq!(render_labels(&rig, &shell), ["view", "on"]);
    assert_eq!(drops.get(), 0);

    s.set(false);
    rig.flush();
    assert_eq!(render_labels(&rig, &shell), ["view", "off"]);
    assert_eq!(drops.get(), 1, "the replaced subtree's effects were dropped");
}

#[test]
fn dropping_the_realized_tree_retires_its_effects() {
    let rig = Rig::new(true);
    let runs = counter();
    let s = rig.world.enter(|| signal(0));
    let shell = rig.world.enter(|| {
        let runs = runs.clone();
        // A component boundary: the body's effect rides in Element::Owned
        // and is folded into the Realized at mount.
        let element = component_scope(move || {
            effect(move || {
                let _ = s.get();
                runs.set(runs.get() + 1);
            });
            t("x")
        });
        realize(&rig.backend, &rig.registry, element)
    });
    s.set(1);
    rig.flush();
    assert_eq!(runs.get(), 2);
    drop(shell);
    s.set(2);
    rig.flush();
    assert_eq!(runs.get(), 2, "unmounting is dropping");
}

#[test]
fn keyed_lists_reconcile_by_identity() {
    let rig = Rig::new(true);
    let renders = counter();
    let drops = counter();
    let list = rig.world.enter(|| signal(vec![1i32, 2]));
    let renders_b = renders.clone();
    let drops_b = drops.clone();
    let shell = rig.realize(v(vec![keyed(
        move || list.get(),
        |n| *n,
        move |n: i32| {
            renders_b.set(renders_b.get() + 1);
            drop_probe(&drops_b);
            t(&format!("r{n}"))
        },
    )]));
    assert_eq!(render_labels(&rig, &shell), ["view", "r1", "r2"]);
    assert_eq!((renders.get(), drops.get()), (2, 0));

    list.set(vec![2, 1, 3]); // reorder the kept rows, insert one
    rig.flush();
    assert_eq!(render_labels(&rig, &shell), ["view", "r2", "r1", "r3"]);
    assert_eq!(
        (renders.get(), drops.get()),
        (3, 0),
        "kept keys keep their subtrees: one render, zero drops"
    );

    list.set(vec![3]);
    rig.flush();
    assert_eq!(render_labels(&rig, &shell), ["view", "r3"]);
    assert_eq!((renders.get(), drops.get()), (3, 2));

    drop(shell);
    assert_eq!(drops.get(), 3, "unrealizing the list unmounts the remaining rows");
}

#[test]
#[should_panic(expected = "duplicate key")]
fn duplicate_keys_panic() {
    let rig = Rig::new(true);
    let _shell = rig.realize(v(vec![keyed(
        || vec![1, 1],
        |n| *n,
        |n: i32| t(&format!("r{n}")),
    )]));
}

/// Regression: a host without splice support (the anchored rebuild)
/// accepted duplicate keys that a splicing host panics on, so the same
/// app crashed on one backend and rendered on another.
#[test]
#[should_panic(expected = "duplicate key")]
fn regression_anchored_keyed_list_rejects_duplicate_keys_like_spliced() {
    let rig = Rig::new(false);
    let _shell = rig.realize(v(vec![keyed(
        || vec![1, 1],
        |n| *n,
        |n: i32| t(&format!("r{n}")),
    )]));
}

/// The panic message a `catch_unwind` caught, for asserting on it.
fn panic_text(payload: &Box<dyn Any + Send>) -> String {
    payload
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| payload.downcast_ref::<&str>().map(|s| s.to_string()))
        .unwrap_or_default()
}

/// Regression: a duplicate key panicked only once the reconcile had
/// rendered every new row and inserted its nodes, so the unwind dropped
/// row scopes whose nodes stayed in the parent. The check now runs
/// before any row renders, on first mount and on an update alike, and
/// leaves the mounted rows as they were.
#[test]
fn regression_duplicate_key_panics_before_any_row_renders_or_inserts() {
    // First mount.
    let rig = Rig::new(true);
    let renders = counter();
    let renders_b = renders.clone();
    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        rig.realize(v(vec![keyed(
            || vec![1, 2, 2],
            |n| *n,
            move |n: i32| {
                renders_b.set(renders_b.get() + 1);
                t(&format!("r{n}"))
            },
        )]))
    }));
    let payload = caught.err().expect("a duplicate key panics");
    assert!(panic_text(&payload).contains("duplicate key"), "{}", panic_text(&payload));
    assert_eq!(renders.get(), 0, "no row rendered");
    let ops = rig.take_ops();
    assert!(!ops.iter().any(|op| op.starts_with("insert_at")), "no row inserted: {ops:?}");

    // An update to a mounted list.
    let rig = Rig::new(true);
    let renders = counter();
    let drops = counter();
    let list = rig.world.enter(|| signal(vec![1i32, 2]));
    let (renders_b, drops_b) = (renders.clone(), drops.clone());
    let _shell = rig.realize(v(vec![keyed(
        move || list.get(),
        |n| *n,
        move |n: i32| {
            renders_b.set(renders_b.get() + 1);
            drop_probe(&drops_b);
            t(&format!("r{n}"))
        },
    )]));
    rig.take_ops();
    list.set(vec![1, 2, 3, 3]);
    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| rig.flush()));
    let payload = caught.err().expect("a duplicate key panics");
    assert!(panic_text(&payload).contains("duplicate key"), "{}", panic_text(&payload));
    assert_eq!((renders.get(), drops.get()), (2, 0), "nothing rendered, nothing torn down");
    assert_eq!(rig.take_ops(), Vec::<String>::new(), "the parent was not touched");
    assert_eq!(rig.dom(0), "view[r1 r2]");
}

/// A keyed list of `n` one-node rows between a header and a footer.
fn rotation_rig(n: i32) -> (Rig, runtime_world::Signal<Vec<i32>>, Realized<u32>) {
    let rig = Rig::new(true);
    let list = rig.world.enter(|| signal((0..n).collect::<Vec<i32>>()));
    let shell = rig.realize(v(vec![
        t("header"),
        keyed(move || list.get(), |n| *n, |n: i32| t(&format!("r{n}"))),
        t("footer"),
    ]));
    rig.take_ops();
    (rig, list, shell)
}

fn expected_dom(keys: &[i32]) -> String {
    let rows: Vec<String> = keys.iter().map(|k| format!("r{k}")).collect();
    format!("view[header {} footer]", rows.join(" "))
}

/// Regression: any one row out of order re-inserted every node of every
/// row. Rotating one row of a 100-row list is now ONE move, in both
/// directions: up (a backward move) and down (a forward move, which
/// lands before the footer by `insertBefore` semantics).
#[test]
fn regression_keyed_rotation_moves_one_row() {
    let (rig, list, _shell) = rotation_rig(100);

    let mut up: Vec<i32> = (0..100).collect();
    up.rotate_right(1); // the last row moves to the top
    list.set(up.clone());
    rig.flush();
    let ops = rig.take_ops();
    assert_eq!(ops.len(), 1, "{ops:?}");
    assert!(ops[0].starts_with("insert_at"), "{ops:?}");
    assert_eq!(rig.dom(0), expected_dom(&up));

    list.set((0..100).collect()); // and back down to the bottom
    rig.flush();
    let ops = rig.take_ops();
    assert_eq!(ops.len(), 1, "{ops:?}");
    assert!(ops[0].starts_with("insert_at"), "{ops:?}");
    assert_eq!(rig.dom(0), expected_dom(&(0..100).collect::<Vec<i32>>()));
}

/// A deterministic xorshift, so the shuffle test needs no dependency.
struct Shuffle(u64);

impl Shuffle {
    fn next(&mut self, below: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % below as u64) as usize
    }
}

/// Inserts, removals and moves together, with rows of zero, one and two
/// nodes and siblings on both sides of the list: after every update the
/// parent holds exactly the new rows in order, and each kept row is the
/// one first rendered for its key.
#[test]
fn keyed_reconcile_lands_every_mix_of_inserts_removals_and_moves() {
    let rig = Rig::new(true);
    let list = rig.world.enter(|| signal(Vec::<i32>::new()));
    let renders = counter();
    let renders_b = renders.clone();
    let _shell = rig.realize(v(vec![
        t("header"),
        keyed(
            move || list.get(),
            |n| *n,
            move |n: i32| {
                renders_b.set(renders_b.get() + 1);
                fragment((0..n % 3).map(|i| t(&format!("r{n}.{i}"))).collect())
            },
        ),
        t("footer"),
    ]));
    let mut rng = Shuffle(0x9e37_79b9_7f4a_7c15);
    let mut mounted: Vec<i32> = Vec::new();
    let mut rendered = 0;
    for _ in 0..300 {
        // Keep a random subset of the mounted keys, add a few new ones,
        // and shuffle the lot.
        let mut next: Vec<i32> = mounted.iter().copied().filter(|_| rng.next(5) != 0).collect();
        for _ in 0..rng.next(4) {
            let key = rng.next(60) as i32;
            if !next.contains(&key) {
                next.push(key);
            }
        }
        for i in (1..next.len()).rev() {
            if rng.next(3) == 0 {
                next.swap(i, rng.next(i + 1));
            }
        }
        rendered += next.iter().filter(|k| !mounted.contains(k)).count();
        list.set(next.clone());
        rig.flush();
        let rows: Vec<String> = next
            .iter()
            .flat_map(|n| (0..n % 3).map(move |i| format!("r{n}.{i}")))
            .collect();
        let expected = if rows.is_empty() {
            "view[header footer]".to_string()
        } else {
            format!("view[header {} footer]", rows.join(" "))
        };
        assert_eq!(rig.dom(0), expected, "after setting {next:?} over {mounted:?}");
        assert_eq!(renders.get(), rendered, "kept rows are not rendered again");
        mounted = next;
    }
}

// ============================================================================
// Driver invariants (unit-level assertions of the golden-pinned behaviors)
// ============================================================================

#[test]
fn spliced_dispose_order_removes_nodes_before_scope_drop() {
    // The spliced ordering pin (dispose_order_when.spliced.golden):
    // remove_child FIRST, THEN the old scope's cleanup.
    let rig = Rig::new(true);
    let s = rig.world.enter(|| signal(true));
    let ops = rig.ops.clone();
    let _shell = rig.realize(v(vec![dyn_keyed(
        move || s.get(),
        move |&on| {
            cleanup_marker(&ops, if on { "then" } else { "else" });
            if on {
                t("shown")
            } else {
                t("hidden")
            }
        },
    )]));
    rig.take_ops();

    s.set(false);
    rig.flush();
    assert_eq!(
        rig.take_ops(),
        [
            "remove_child n0 -x n1",
            "cleanup then",
            "create n2 hidden",
            "insert_at n0 <- n2 @ 0",
        ]
    );
}

#[test]
fn anchored_dispose_order_drops_scope_before_clear() {
    // The anchored ordering pin (dispose_order_when.anchored.golden):
    // cleanup FIRST, THEN clear_children — the OPPOSITE of spliced.
    let rig = Rig::new(false);
    let s = rig.world.enter(|| signal(true));
    let ops = rig.ops.clone();
    let _shell = rig.realize(v(vec![dyn_keyed(
        move || s.get(),
        move |&on| {
            cleanup_marker(&ops, if on { "then" } else { "else" });
            if on {
                t("shown")
            } else {
                t("hidden")
            }
        },
    )]));
    // Mount: no first-fire clear_children on the virgin anchor (it would
    // be a no-op; scene-parity's divergence #2).
    assert_eq!(
        rig.take_ops(),
        [
            "create n0 view",
            "create n1 anchor",
            "create n2 shown",
            "insert n1 <- n2",
            "insert n0 <- n1",
        ]
    );

    s.set(false);
    rig.flush();
    assert_eq!(
        rig.take_ops(),
        [
            "cleanup then",
            "clear_children n1",
            "create n3 hidden",
            "insert n1 <- n3",
        ]
    );
}

#[test]
fn guarded_dyn_skips_rebuild_when_key_unchanged() {
    // The last_active dedup pin (when_dedup_extra_signal.*.golden): a
    // select() that reads extra signals must not rebuild while its guard
    // value is unchanged.
    let rig = Rig::new(true);
    let (show, version) = rig.world.enter(|| (signal(true), signal(0)));
    let _shell = rig.realize(v(vec![dyn_keyed(
        move || {
            let _tick = version.get();
            show.get()
        },
        |&on| if on { t("on") } else { t("off") },
    )]));
    rig.take_ops();

    version.set(1);
    rig.flush();
    assert!(
        rig.take_ops().is_empty(),
        "guard value unchanged — zero structural ops"
    );

    show.set(false);
    rig.flush();
    assert!(!rig.take_ops().is_empty(), "the driver effect is still live");
}

#[test]
fn plain_dyn_rebuilds_on_every_dependency_change() {
    // The dynamic_swap pin: no guard exists on dyn_element — the closure
    // IS the dependency source, so each fire rebuilds even when the output
    // would be identical.
    let rig = Rig::new(false);
    let s = rig.world.enter(|| signal(0));
    let _shell = rig.realize(v(vec![dyn_element(move || {
        let _ = s.get();
        t("same")
    })]));
    rig.take_ops();

    s.set(1);
    rig.flush();
    assert_eq!(
        rig.take_ops(),
        [
            "clear_children n1",
            "create n3 same",
            "insert n1 <- n3",
        ],
        "identical output still tears down and rebuilds"
    );
}

#[test]
fn retire_hook_intercepts_swapped_out_realized() {
    // The retire hook (plan §4, the presence contract): the swapped-out
    // subtree is handed to the hook as a `Retired` with its nodes STILL
    // ATTACHED — the driver emits NO remove_child/clear_children for it.
    // The hook owns both detachment and drop timing (an exit animation
    // on an already-detached node would be invisible, which is the bug
    // this contract prevents).
    let rig = Rig::new(true);
    let drops = counter();
    let s = rig.world.enter(|| signal(true));
    let retired: Rc<RefCell<Option<Box<dyn Any>>>> = Rc::default();
    let retired_hook = retired.clone();
    let drops_b = drops.clone();
    let _shell = rig.realize(v(vec![dyn_keyed(
        move || s.get(),
        move |&on| {
            if on {
                drop_probe(&drops_b);
            }
            t(if on { "on" } else { "off" })
        },
    )
    .with_retire(move |old| {
        *retired_hook.borrow_mut() = Some(old);
    })]));
    rig.take_ops();

    s.set(false);
    rig.flush();
    // The incoming branch mounted, but the outgoing node was NOT removed
    // — detachment now belongs to the hook.
    assert_eq!(
        rig.take_ops(),
        ["create n2 off", "insert_at n0 <- n2 @ 0"],
        "driver must not detach a retired subtree's nodes"
    );
    // …and the outgoing subtree's scope is alive in the hook's hands.
    assert_eq!(drops.get(), 0, "retired scope not dropped by the driver");
    let held = retired
        .borrow_mut()
        .take()
        .expect("hook received the outgoing subtree");
    let held = held
        .downcast::<Retired<u32>>()
        .expect("retired payload downcasts to Retired<Node>");
    let Retired {
        realized,
        parent,
        nodes,
    } = *held;
    assert_eq!(parent, 0, "retired parent is the node the old subtree hangs off");
    assert_eq!(nodes, [1], "the retired package carries the attached nodes");
    // The hook's teardown: detach first, then drop the scope (the
    // spliced dispose rule, now the hook's responsibility).
    rig.backend.borrow_mut().remove_child(&parent, &nodes[0]);
    assert_eq!(rig.take_ops(), ["remove_child n0 -x n1"]);
    drop(realized);
    assert_eq!(drops.get(), 1, "dropping the retired Realized is the teardown");
}

#[test]
fn retire_hook_anchored_skips_clear_children() {
    // Anchored counterpart: the driver normally clears the anchor after
    // dropping the old branch; with a retire hook the anchor is NOT
    // cleared (the exiting node must keep rendering), and the incoming
    // branch mounts alongside until the hook detaches the old one.
    let rig = Rig::new(false);
    let s = rig.world.enter(|| signal(true));
    let retired: Rc<RefCell<Option<Box<dyn Any>>>> = Rc::default();
    let retired_hook = retired.clone();
    let _shell = rig.realize(v(vec![dyn_keyed(
        move || s.get(),
        |&on| t(if on { "on" } else { "off" }),
    )
    .with_retire(move |old| {
        *retired_hook.borrow_mut() = Some(old);
    })]));
    rig.take_ops();

    s.set(false);
    rig.flush();
    assert_eq!(
        rig.take_ops(),
        ["create n3 off", "insert n1 <- n3"],
        "anchored driver must not clear_children a retired subtree's anchor"
    );
    let held = retired
        .borrow_mut()
        .take()
        .expect("hook received the outgoing subtree")
        .downcast::<Retired<u32>>()
        .expect("retired payload downcasts to Retired<Node>");
    assert_eq!(held.parent, 1, "retired parent is the driver's anchor");
    assert_eq!(held.nodes, [2]);
}

#[test]
fn threaded_base_index_counts_through_variable_size_fragments() {
    // The fragment_base_index pin, with two fragments of different sizes:
    // the threaded `inserted` counter runs THROUGH both, so the hole after
    // them captures the absolute base index — and every re-splice lands
    // there.
    let rig = Rig::new(true);
    let show = rig.world.enter(|| signal(true));
    let _shell = rig.realize(v(vec![
        t("s0"),
        fragment(vec![t("f1")]),
        fragment(vec![t("f2"), t("f3"), t("f4")]),
        dyn_keyed(move || show.get(), |&on| t(if on { "cond-on" } else { "cond-off" })),
        t("tail"),
    ]));
    let mount = rig.take_ops();
    assert!(
        mount.contains(&"insert_at n0 <- n6 @ 5".to_string()),
        "initial splice at base 5 (1 static + 1 + 3 fragment children): {mount:?}"
    );

    show.set(false);
    rig.flush();
    assert_eq!(
        rig.take_ops(),
        [
            "remove_child n0 -x n6",
            "create n8 cond-off",
            "insert_at n0 <- n8 @ 5",
        ],
        "re-splice lands at the same absolute base"
    );
}

#[test]
fn survivors_do_not_move_on_mid_list_insert() {
    // The monotonic-survivor pin (each_insert_middle_survivors): survivor
    // old positions stay strictly increasing → reorder=false → ONLY the
    // new row emits an insert_at; the backend displaces the rest.
    let rig = Rig::new(true);
    let list = rig.world.enter(|| signal(vec![1, 2, 4]));
    let _shell = rig.realize(v(vec![keyed(
        move || list.get(),
        |n| *n,
        |n: i32| t(&format!("r{n}")),
    )]));
    rig.take_ops();

    list.set(vec![1, 2, 3, 4]);
    rig.flush();
    assert_eq!(
        rig.take_ops(),
        ["create n4 r3", "insert_at n0 <- n4 @ 2"],
        "one build + one insert_at; survivors untouched"
    );
}

#[test]
fn real_reorder_moves_only_the_rows_out_of_order() {
    // The each_reverse pin: the rows outside one longest increasing run of
    // old positions move via insert_at in target order; the run (here
    // r1, alone) is not touched. Nothing built or removed.
    let rig = Rig::new(true);
    let list = rig.world.enter(|| signal(vec![1, 2, 3]));
    let _shell = rig.realize(v(vec![keyed(
        move || list.get(),
        |n| *n,
        |n: i32| t(&format!("r{n}")),
    )]));
    rig.take_ops();

    list.set(vec![3, 2, 1]);
    rig.flush();
    assert_eq!(
        rig.take_ops(),
        ["insert_at n0 <- n3 @ 0", "insert_at n0 <- n2 @ 1"]
    );
    assert_eq!(rig.dom(0), "view[r3 r2 r1]");
}

#[test]
fn keyed_unmount_removes_nodes_before_row_scope_drop() {
    // The dispose_order_each pin at unit level.
    let rig = Rig::new(true);
    let list = rig.world.enter(|| signal(vec![1, 2, 3]));
    let ops = rig.ops.clone();
    let _shell = rig.realize(v(vec![keyed(
        move || list.get(),
        |n| *n,
        move |n: i32| {
            cleanup_marker(&ops, &format!("row-{n}"));
            t(&format!("r{n}"))
        },
    )]));
    rig.take_ops();

    list.set(vec![1, 3]);
    rig.flush();
    assert_eq!(
        rig.take_ops(),
        ["remove_child n0 -x n2", "cleanup row-2"],
        "nodes out BEFORE the row scope drops"
    );
}

#[test]
fn collect_nodes_accounts_fragment_rows() {
    // Multi-node rows (each_multi_node_rows): the per-row nodes vec — not
    // one node — is the accounting unit, and collect_nodes sees the
    // current list order through the keyed slot.
    let rig = Rig::new(true);
    let list = rig.world.enter(|| signal(vec![1, 2]));
    let shell = rig.realize(v(vec![keyed(
        move || list.get(),
        |n| *n,
        |n: i32| fragment(vec![t(&format!("r{n}-a")), t(&format!("r{n}-b"))]),
    )]));
    let keyed_live = match &shell.root {
        LiveNode::Item { children, .. } => &children[0],
        _ => panic!("root is the view item"),
    };
    assert_eq!(keyed_live.collect_nodes(), [1, 2, 3, 4], "two nodes per row");
    rig.take_ops();

    list.set(vec![2, 1]);
    rig.flush();
    assert_eq!(
        rig.take_ops(),
        ["insert_at n0 <- n3 @ 0", "insert_at n0 <- n4 @ 1"],
        "a moved row moves every one of its nodes; the row in place stays"
    );
    assert_eq!(
        keyed_live.collect_nodes(),
        [3, 4, 1, 2],
        "collect_nodes reflects the new order"
    );
}

#[test]
fn anchored_keyed_fallback_fully_rebuilds() {
    // The each_append.anchored pin: without splice support the list is a
    // full rebuild — clear + recreate every row (per-row state lost by
    // contract).
    let rig = Rig::new(false);
    let list = rig.world.enter(|| signal(vec![1, 2]));
    let _shell = rig.realize(v(vec![keyed(
        move || list.get(),
        |n| *n,
        |n: i32| t(&format!("r{n}")),
    )]));
    assert_eq!(
        rig.take_ops(),
        [
            "create n0 view",
            "create n1 anchor",
            "create n2 r1",
            "insert n1 <- n2",
            "create n3 r2",
            "insert n1 <- n3",
            "insert n0 <- n1",
        ],
        "mount builds rows into the virgin anchor without a first-fire clear"
    );

    list.set(vec![1, 2, 3]);
    rig.flush();
    assert_eq!(
        rig.take_ops(),
        [
            "clear_children n1",
            "create n4 r1",
            "insert n1 <- n4",
            "create n5 r2",
            "insert n1 <- n5",
            "create n6 r3",
            "insert n1 <- n6",
        ],
        "append rebuilds every row under the anchor"
    );
}

#[test]
fn nested_dyn_in_keyed_row_rebuilds_in_place_and_dies_with_the_row() {
    // The nested_when_in_each_row pin at unit level: a hole inside a kept
    // row swaps in place (no row remount); a removed row's hole dies with
    // the row scope and never fires again.
    let rig = Rig::new(true);
    let (list, flag) = rig.world.enter(|| (signal(vec![1, 2]), signal(true)));
    let row = move |n: i32| {
        v(vec![
            t(&format!("row-{n}")),
            dyn_keyed(move || flag.get(), |&on| t(if on { "inner-on" } else { "inner-off" })),
        ])
    };
    let _shell = rig.realize(v(vec![keyed(move || list.get(), |n| *n, row)]));
    rig.take_ops();

    flag.set(false);
    rig.flush();
    assert_eq!(
        rig.take_ops(),
        [
            "remove_child n1 -x n3",
            "create n7 inner-off",
            "insert_at n1 <- n7 @ 1",
            "remove_child n4 -x n6",
            "create n8 inner-off",
            "insert_at n4 <- n8 @ 1",
        ],
        "both rows rebuild ONLY their hole, in creation order, in place"
    );

    list.set(vec![2]);
    rig.flush();
    assert_eq!(
        rig.take_ops(),
        ["remove_child n0 -x n1"],
        "the removed row detaches as one node; its hole tears down silently"
    );

    flag.set(true);
    rig.flush();
    assert_eq!(
        rig.take_ops(),
        [
            "remove_child n4 -x n8",
            "create n9 inner-on",
            "insert_at n4 <- n9 @ 1",
        ],
        "only the surviving row's hole fires"
    );
}

#[test]
fn dyn_as_row_root_anchors_even_on_splice_hosts() {
    // A hole at a subtree ROOT (here: the entire keyed row body) has no
    // parent to splice into at build time, so it takes the anchored path
    // even on a splice-capable host — only children-list positions splice.
    let rig = Rig::new(true);
    let (list, flag) = rig.world.enter(|| (signal(vec![1]), signal(true)));
    let _shell = rig.realize(v(vec![keyed(
        move || list.get(),
        |n| *n,
        move |_n: i32| dyn_keyed(move || flag.get(), |&on| t(if on { "on" } else { "off" })),
    )]));
    assert_eq!(
        rig.take_ops(),
        [
            "create n0 view",
            "create n1 anchor",
            "create n2 on",
            "insert n1 <- n2",
            "insert_at n0 <- n1 @ 0",
        ],
        "the row contributes its anchor; the hole lives under it"
    );

    flag.set(false);
    rig.flush();
    assert_eq!(
        rig.take_ops(),
        ["clear_children n1", "create n3 off", "insert n1 <- n3"],
        "swaps happen under the row's anchor"
    );
}

// ============================================================================
// Registry + detached realization
// ============================================================================

#[test]
#[should_panic(expected = "no handler registered")]
fn unregistered_payload_panics_loudly() {
    let rig = Rig::new(true);
    let _ = rig.realize(item(Unregistered, vec![]));
}

/// Run `f`, expecting a panic, and return its message.
fn panic_message(f: impl FnOnce()) -> String {
    let err = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f))
        .expect_err("expected a panic");
    err.downcast_ref::<String>()
        .cloned()
        .or_else(|| err.downcast_ref::<&str>().map(|s| s.to_string()))
        .unwrap_or_default()
}

/// A payload from the framework's own crates (these test payloads live in
/// `runtime_scene`) is a builtin left out of the booted builtin set, not
/// an SDK — the advice must not invent a `runtime_scene::register`. (The
/// SDK-crate advice for a payload from another crate is pinned in
/// `tests/registration_advice.rs`, where the payload's path is not
/// `runtime_*`.)
#[test]
fn unregistered_framework_payload_panic_points_at_the_builtin_set() {
    let rig = Rig::new(true);
    let msg = panic_message(|| {
        let _ = rig.realize(item(Unregistered, vec![]));
    });
    assert!(msg.contains("no handler registered"), "{msg}");
    assert!(msg.contains("framework builtin primitive"), "{msg}");
    assert!(msg.contains("primitives"), "{msg}");
    assert!(!msg.contains("runtime_scene::register"), "{msg}");
}

/// An SDK whose handler lives in another crate than its payload records
/// the call with `name_registration`; that hint wins over the type path.
#[test]
fn unregistered_payload_panic_prefers_the_sdks_recorded_call() {
    struct Hinted;
    crate::name_registration::<Hinted>("canvas_native::register(registry)");
    let rig = Rig::new(true);
    let msg = panic_message(|| {
        let _ = rig.realize(item(Hinted, vec![]));
    });
    assert!(msg.contains("the `canvas_native` SDK"), "{msg}");
    assert!(msg.contains("call `canvas_native::register(registry)`"), "{msg}");
    assert!(msg.contains("`register_scene_extensions`"), "{msg}");
}

/// The multi-node miss gives the same advice as the single-node one.
#[test]
fn unregistered_many_panic_gives_the_registration_advice() {
    struct HintedMany;
    crate::name_registration::<HintedMany>("table::register(registry)");
    let rig = Rig::new(true);
    let msg = panic_message(|| {
        let _ = rig.realize(v(vec![many(HintedMany)]));
    });
    assert!(msg.contains("no MANY handler registered"), "{msg}");
    assert!(msg.contains("the `table` SDK: call `table::register(registry)`"), "{msg}");
    assert!(msg.contains("`register_scene_extensions`"), "{msg}");
}

#[test]
fn double_registration_returns_previous_handler() {
    let mut registry: Registry<TestHost> = Registry::new();
    assert!(registry
        .register::<T, _>(|cx, p, _| cx.backend().borrow_mut().create(&p.0))
        .is_none());
    assert!(
        registry
            .register::<T, _>(|cx, p, _| cx.backend().borrow_mut().create(&p.0))
            .is_some(),
        "re-registering the same payload type surfaces the old handler"
    );
    assert!(registry.has::<T>());
    assert!(!registry.has::<V>());
}

#[test]
fn realize_detached_returns_single_root_and_owning_realized() {
    let rig = Rig::new(true);
    let grabbed: Rc<RefCell<Option<(u32, Realized<u32>)>>> = Rc::default();
    let runs = counter();
    let s = rig.world.enter(|| signal(0));
    let runs_b = runs.clone();
    // component_scope creates the effect at ELEMENT BUILD time, so the
    // element must be constructed with the world ambient.
    let portal = rig.world.enter(|| Portal {
        content: RefCell::new(Some(component_scope(move || {
            effect(move || {
                let _ = s.get();
                runs_b.set(runs_b.get() + 1);
            });
            t("screen")
        }))),
        grabbed: grabbed.clone(),
    });
    let _shell = rig.realize(item(portal, vec![]));
    let (node, detached) = grabbed.borrow_mut().take().expect("handler grabbed the pair");
    assert_eq!(rig.labels.borrow()[&node], "screen");
    // The detached Realized owns the screen's reactive scope…
    s.set(1);
    rig.flush();
    assert_eq!(runs.get(), 2);
    // …and dropping it (release_screen) is the teardown.
    drop(detached);
    s.set(2);
    rig.flush();
    assert_eq!(runs.get(), 2, "released screens stop reacting");
}

// ============================================================================
// Many — the multi-node primitive (static-repeat seam)
// ============================================================================

/// A Many in a children list mounts its siblings through the registered
/// many-handler and advances the splice counter by its node count, so a
/// reactive region AFTER it captures the correct absolute base index.
#[test]
fn many_counts_toward_following_region_base_index() {
    let rig = Rig::new(true);
    let s = rig.world.enter(|| signal(0));
    let realized = rig.realize(v(vec![
        many(Rep(2)),
        dyn_keyed(move || s.get(), |_| t("tail")),
    ]));
    assert_eq!(
        rig.take_ops(),
        vec![
            "create n0 view",
            "create n1 row0",
            "create n2 row1",
            "insert_many n0 <- [n1, n2]",
            // The spliced hole after the Many bases at 2, not 0.
            "create n3 tail",
            "insert_at n0 <- n3 @ 2",
        ],
        "many contributes its count to the threaded inserted counter"
    );
    drop(realized);
}

/// In-place rows are owned by the ENCLOSING subtree: dropping the
/// Realized retires their effects/cleanups like per-node children.
#[test]
fn many_rows_die_with_the_enclosing_realized() {
    let rig = Rig::new(true);
    let (realized, ran) = rig.world.enter(|| {
        let ran = counter();
        let ran_c = ran.clone();
        let realized = realize(
            &rig.backend,
            &rig.registry,
            v(vec![many(Rep(1)), {
                // A probe effect collected by the same realization.
                let _ = effect(move || {
                    ran_c.set(ran_c.get() + 1);
                });
                t("static")
            }]),
        );
        (realized, ran)
    });
    assert_eq!(ran.get(), 1);
    drop(realized);
    // Owned dropped — nothing left alive to re-fire (smoke: no panic on
    // world drop; the row LiveNodes were folded into the same tree).
}

/// A Many with no registered many-handler is a loud panic naming the
/// registration seam.
#[test]
#[should_panic(expected = "no MANY handler registered")]
fn many_without_handler_panics() {
    let rig = Rig::new(true);
    let _ = rig.realize(v(vec![many(UnregisteredMany)]));
}

/// A Many as a detached subtree root panics: it stands for N siblings,
/// never a single root.
#[test]
#[should_panic(expected = "standalone subtree root")]
fn many_as_detached_root_panics() {
    let rig = Rig::new(true);
    let _ = rig.realize(many(Rep(2)));
}

// ============================================================================
// Recursion depth budget
// ============================================================================
//
// Two guards against deep trees (see `realize::depth`): a per-level
// frame budget, pinned on a thread constrained to wasm-ld's 1 MiB default
// stack, and a named cap past which realize panics instead of
// overflowing.

/// Build `depth` levels of nested `view(...)` around a leaf `text`,
/// realize them, and tear the tree back down — all on a thread whose
/// stack is constrained to `stack` bytes. Returns normally or aborts the
/// process (a stack overflow is not a catchable panic).
fn realize_nested_on_constrained_stack(depth: usize, stack: usize) {
    let handle = std::thread::Builder::new()
        .name("scene-stack-depth-regression".into())
        .stack_size(stack)
        .spawn(move || {
            // Tree CONSTRUCTION is recursive-free (a loop), but the
            // realize walk and the `Realized`/`Element` drops are all
            // recursive, so every phase runs inside the constrained
            // thread.
            let mut tree: Element = t("leaf");
            for _ in 0..depth {
                tree = v(vec![tree]);
            }
            let rig = Rig::new(true);
            let realized = rig.realize(tree);
            let mut expected: Vec<String> = vec!["view".to_string(); depth];
            expected.push("leaf".to_string());
            assert_eq!(
                render_labels(&rig, &realized),
                expected,
                "every level must have mounted"
            );
            drop(realized);
        })
        .expect("spawn constrained-stack test thread");
    handle
        .join()
        .expect("realize thread aborted — likely a per-level stack-frame regression");
}

/// 30 levels of nesting realize on a wasm-sized 1 MiB stack.
///
/// Pins the website `/demo` overflow, where a ~77 KB per-level frame
/// trapped at ~13 levels of nesting on wasm. Realize currently needs
/// ~1.1 KiB per level.
#[test]
fn deep_nested_items_realize_within_wasm_stack_budget() {
    const WASM_DEFAULT_STACK: usize = 1024 * 1024;
    const DEPTH: usize = 30;
    realize_nested_on_constrained_stack(DEPTH, WASM_DEFAULT_STACK);
}

/// The trend safeguard, at the depth the measured per-level cost
/// actually supports.
///
/// Measured on this tree: ~1.1 KiB of stack per nesting level (1 MiB
/// carries ~900 levels; 1000 aborts). 400 levels is ~440 KiB — a ~2.4×
/// margin, so this passes comfortably today and goes red if one level
/// ever costs more than ~2.6 KiB. Native code-gen is not wasm code-gen,
/// but the two track closely enough for this to be an early warning.
#[test]
fn realize_per_level_stack_cost_stays_within_its_measured_budget() {
    const WASM_DEFAULT_STACK: usize = 1024 * 1024;
    const DEPTH: usize = 400;
    realize_nested_on_constrained_stack(DEPTH, WASM_DEFAULT_STACK);
}

/// Past the cap, realize reports itself instead of overflowing.
///
/// Without the cap an unbounded-recursion component body produces a stack
/// overflow (an opaque `memory access out of bounds` on wasm). The panic
/// message names the likely cause.
#[test]
#[should_panic(expected = "nests more than 512 levels deep")]
fn realize_past_the_depth_cap_panics_by_name_instead_of_overflowing() {
    let mut tree: Element = t("leaf");
    for _ in 0..(realize::MAX_DEPTH + 1) {
        tree = v(vec![tree]);
    }
    let rig = Rig::new(true);
    let _ = rig.realize(tree);
}

/// The depth counter is RAII: a completed realize leaves it at zero, and
/// so does one that panicked partway down. Without this, a single deep
/// tree (or any handler panic) would poison every later realize on the
/// thread with a permanently-inflated depth.
#[test]
fn depth_counter_unwinds_to_zero_after_success_and_after_a_panic() {
    let rig = Rig::new(true);
    let realized = rig.realize(v(vec![v(vec![t("a")])]));
    assert_eq!(realize::depth_for_test(), 0, "counter must unwind on success");
    drop(realized);

    // A handler panic mid-walk (the unregistered-payload diagnostic)
    // unwinds through the guards.
    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = rig.realize(v(vec![v(vec![item(Unregistered, vec![])])]));
    }));
    assert!(caught.is_err(), "expected the no-handler panic");
    assert_eq!(realize::depth_for_test(), 0, "counter must unwind on panic");

    // And the thread is still usable for a normal realize.
    let after = rig.realize(v(vec![t("b")]));
    assert_eq!(render_labels(&rig, &after), vec!["view", "b"]);
}

// ============================================================================
// Deferred (late-bound) payloads — the code-splitting seam
// ============================================================================
//
// What these cover, and why the shape is what it is: an SDK whose mount
// handler ships in a separately loaded wasm chunk cannot register at boot
// without anchoring its whole dependency graph in `main.wasm`. So realize
// must be able to meet a payload whose handler does not exist yet, hold
// its place, and finish the mount later. The bundle-size half of the
// capability is measured for real by `tests/lazy-payload-split`; these
// tests pin the semantics that measurement depends on.

/// A late-bound payload: `Registry::defer::<Heavy>()` at boot, handler
/// later. Carries a label so the drained node is identifiable.
struct Heavy(&'static str);
/// A second late-bound kind, for per-kind drain isolation.
struct Heavy2;

/// The handler `Heavy` eventually gets — deliberately identical whether it
/// arrives at boot or late, so "same handler, different arrival time" is
/// the only variable the identity test changes.
fn mount_heavy(
    cx: &mut MountCx<'_, TestHost>,
    p: &Rc<Heavy>,
    children: Vec<Element>,
) -> u32 {
    let mut node = cx.backend().borrow_mut().create(p.0);
    cx.realize_children_into(&mut node, children);
    node
}

fn heavy(label: &'static str, children: Vec<Element>) -> Element {
    item(Heavy(label), children)
}

/// Guarantee #1: a late handler realizes every parked item of its kind, in
/// document order, at the exact position it reserved — between its real
/// siblings, not appended at the end.
#[test]
fn late_registration_realizes_parked_nodes_in_document_order_and_in_place() {
    let rig = Rig::with_registry(true, |r| r.defer::<Heavy>());
    let shell = rig.realize(v(vec![
        t("before"),
        heavy("H1", vec![t("h1-kid")]),
        t("middle"),
        heavy("H2", vec![]),
        t("after"),
    ]));
    assert_eq!(rig.registry.parked_count::<Heavy>(), 2);
    // Parked: two placeholders hold the two slots, so the parent already
    // has its final child COUNT and every sibling its final index.
    assert_eq!(rig.dom(0), "view[before anchor middle anchor after]");
    assert_eq!(render_labels(&rig, &shell), ["view", "before", "middle", "after"]);

    let _ = rig.take_ops(); // isolate the DRAIN's ops below
    let drained = rig.registry.register_deferred::<Heavy, _>(mount_heavy);
    assert_eq!(drained, 2, "both parked items realized");
    assert_eq!(rig.registry.parked_count::<Heavy>(), 0);

    // Placement: each item landed where its placeholder was, children and
    // all; ordering follows the document, not the registration.
    assert_eq!(rig.dom(0), "view[before H1[h1-kid] middle H2 after]");
    assert_eq!(
        render_labels(&rig, &shell),
        ["view", "before", "H1", "h1-kid", "middle", "H2", "after"]
    );

    // And the drain is a splice, not a remount: the only ops touching the
    // pre-existing siblings are the two placeholder removals.
    let ops = rig.take_ops();
    assert_eq!(
        ops,
        [
            "create n6 H1",
            "create n7 h1-kid",
            "insert n6 <- n7",
            "insert_at n0 <- n6 @ 1",
            "remove_child n0 -x n2",
            "create n8 H2",
            "insert_at n0 <- n8 @ 3",
            "remove_child n0 -x n4",
        ],
        "drain emits one mount + one splice + one placeholder removal per item"
    );
}

/// Guarantee #2 (the one deferral must NOT weaken): a payload kind nobody
/// declared is still a loud panic, even in an app that defers a DIFFERENT
/// kind. Parking is opt-in per kind; a genuine missing registration must
/// keep failing at realize rather than silently rendering nothing.
#[test]
#[should_panic(expected = "no handler registered")]
fn undeclared_unknown_payload_still_panics_in_an_app_that_defers_another_kind() {
    let rig = Rig::with_registry(true, |r| r.defer::<Heavy>());
    let _ = rig.realize(v(vec![heavy("H", vec![]), item(Unregistered, vec![])]));
}

/// Guarantee #3: a handler that arrives BEFORE realize behaves exactly as
/// an ordinary boot handler — no parking, no placeholder, no divergence in
/// the op stream. Pinned against the eagerly-registered op stream directly.
#[test]
fn a_handler_that_arrives_before_realize_mounts_inline_exactly_as_today() {
    let eager = Rig::with_registry(true, |r| {
        r.register::<Heavy, _>(mount_heavy);
    });
    let _ = eager.realize(v(vec![t("before"), heavy("H", vec![t("kid")]), t("after")]));
    let eager_ops = eager.take_ops();

    // Same tree, but the handler arrives through the LATE path — still
    // before realize runs.
    let late = Rig::with_registry(true, |r| r.defer::<Heavy>());
    late.registry.register_deferred::<Heavy, _>(mount_heavy);
    let _ = late.realize(v(vec![t("before"), heavy("H", vec![t("kid")]), t("after")]));

    assert_eq!(
        late.take_ops(),
        eager_ops,
        "an already-installed late handler is indistinguishable from a boot handler"
    );
    assert_eq!(late.registry.parked_count::<Heavy>(), 0, "nothing parked");
}

/// Guarantee #4: parked-then-drained output IS the eagerly-registered
/// output. Asserted against the recorded op streams — both are applied to
/// the same host model, and the resulting trees must be equal.
#[test]
fn parked_then_drained_output_is_identical_to_eagerly_registered_output() {
    fn tree() -> Element {
        v(vec![
            t("before"),
            heavy("H1", vec![t("k1"), v(vec![t("k2")])]),
            v(vec![heavy("H2", vec![t("k3")]), t("nested-after")]),
            t("after"),
        ])
    }

    let eager = Rig::with_registry(true, |r| {
        r.register::<Heavy, _>(mount_heavy);
    });
    let eager_live = eager.realize(tree());

    let deferred = Rig::with_registry(true, |r| r.defer::<Heavy>());
    let deferred_live = deferred.realize(tree());
    assert_eq!(deferred.registry.parked_count::<Heavy>(), 2);
    assert_eq!(
        deferred.registry.register_deferred::<Heavy, _>(mount_heavy),
        2
    );

    // Node ids differ (the deferred run also created placeholders), so
    // compare the LABELLED structure the op streams produced.
    assert_eq!(
        deferred.dom(0),
        eager.dom(0),
        "the drained tree must be byte-identical in structure to the eager one"
    );
    assert_eq!(
        render_labels(&deferred, &deferred_live),
        render_labels(&eager, &eager_live),
        "and the live-node walk must agree too"
    );
    // No placeholder survives the drain.
    let deferred_dom = deferred.dom(0);
    assert!(
        !deferred_dom.contains("anchor"),
        "placeholders are removed on drain, got {deferred_dom}"
    );
}

/// Nested placement: a deferred item inside a reactive hole parks against
/// the hole's own parent (spliced) or anchor (anchored) and drains there.
#[test]
fn deferred_item_inside_a_dyn_hole_realizes_into_the_hole() {
    for splice in [true, false] {
        let rig = Rig::with_registry(splice, |r| r.defer::<Heavy>());
        let show = rig.world.enter(|| signal(true));
        let shell = rig.realize(v(vec![
            t("head"),
            dyn_keyed(
                move || show.get(),
                move |&on| {
                    if on {
                        // A view WRAPS the deferred item: a deferred
                        // payload may not be a region root (see the
                        // subtree-root test below).
                        v(vec![heavy("H", vec![])])
                    } else {
                        t("off")
                    }
                },
            ),
            t("tail"),
        ]));
        assert_eq!(rig.registry.parked_count::<Heavy>(), 1, "splice={splice}");

        assert_eq!(rig.registry.register_deferred::<Heavy, _>(mount_heavy), 1);
        assert_eq!(
            render_labels(&rig, &shell),
            ["view", "head", "view", "H", "tail"],
            "splice={splice}"
        );

        // Swapping the hole tears the drained subtree down with it — the
        // deferred item is owned by the branch, not by the registry.
        show.set(false);
        rig.flush();
        assert_eq!(
            render_labels(&rig, &shell),
            ["view", "head", "off", "tail"],
            "splice={splice}"
        );
    }
}

/// Portal placement: `MountCx::realize_detached` content may contain a
/// deferred item as long as it is not the detached ROOT.
#[test]
fn deferred_item_inside_portal_content_drains_in_place() {
    let rig = Rig::with_registry(true, |r| r.defer::<Heavy>());
    let grabbed: Rc<RefCell<Option<(u32, Realized<u32>)>>> = Rc::default();
    let portal = Portal {
        content: RefCell::new(Some(v(vec![t("screen"), heavy("H", vec![])]))),
        grabbed: grabbed.clone(),
    };
    let _shell = rig.realize(v(vec![item(portal, vec![])]));
    assert_eq!(rig.registry.parked_count::<Heavy>(), 1);

    assert_eq!(rig.registry.register_deferred::<Heavy, _>(mount_heavy), 1);
    let borrowed = grabbed.borrow();
    let (root, realized) = borrowed.as_ref().expect("portal content realized");
    assert_eq!(rig.dom(*root), "view[screen H]");
    assert_eq!(
        render_labels(&rig, realized),
        ["view", "screen", "H"],
        "the detached subtree sees its drained item too"
    );
}

/// A deferred payload as a subtree ROOT is a named panic, not a silent
/// misplacement: the drain places a node with `insert_at(parent, node,
/// index)` and a root has neither, and the enclosing region caches its
/// root node handles. Mirrors the `Element::Many` standalone-root rule.
#[test]
#[should_panic(expected = "appeared as a subtree root")]
fn deferred_payload_as_a_subtree_root_panics_by_name() {
    let rig = Rig::with_registry(true, |r| r.defer::<Heavy>());
    let _ = rig.realize(heavy("H", vec![]));
}

/// Per-kind isolation: registering one deferred kind leaves another's
/// parked items alone.
#[test]
fn draining_one_deferred_kind_leaves_other_kinds_parked() {
    let rig = Rig::with_registry(true, |r| {
        r.defer::<Heavy>();
        r.defer::<Heavy2>();
    });
    let shell = rig.realize(v(vec![heavy("H", vec![]), item(Heavy2, vec![])]));
    assert_eq!(rig.registry.parked_count::<Heavy>(), 1);
    assert_eq!(rig.registry.parked_count::<Heavy2>(), 1);

    assert_eq!(rig.registry.register_deferred::<Heavy, _>(mount_heavy), 1);
    assert_eq!(rig.registry.parked_count::<Heavy2>(), 1, "still waiting");
    assert_eq!(render_labels(&rig, &shell), ["view", "H"]);

    assert_eq!(
        rig.registry
            .register_deferred::<Heavy2, _>(|cx, _p, _c| cx.backend().borrow_mut().create("H2")),
        1
    );
    assert_eq!(render_labels(&rig, &shell), ["view", "H", "H2"]);
    assert_eq!(rig.dom(0), "view[H H2]");
}

/// After the handler lands, a LATER mount of the same kind takes the
/// ordinary inline path — parking is a one-time bridge, not a permanent
/// indirection.
#[test]
fn items_mounted_after_the_drain_take_the_inline_path() {
    let rig = Rig::with_registry(true, |r| r.defer::<Heavy>());
    let _first = rig.realize(v(vec![heavy("H1", vec![])]));
    rig.registry.register_deferred::<Heavy, _>(mount_heavy);
    let _ = rig.take_ops();

    let second = rig.realize(v(vec![heavy("H2", vec![])]));
    assert_eq!(rig.registry.parked_count::<Heavy>(), 0, "nothing parked");
    assert_eq!(render_labels(&rig, &second), ["view", "H2"]);
    let ops = rig.take_ops();
    assert!(
        !ops.iter().any(|op| op.contains("anchor")),
        "no placeholder is created once the handler is resident: {ops:?}"
    );
}

/// A subtree that unmounts while its chunk is still in flight takes its
/// parked items with it: the drain finds a dead weak and skips, rather
/// than realizing into a detached parent.
#[test]
fn parked_items_of_an_unmounted_subtree_are_skipped_by_the_drain() {
    let rig = Rig::with_registry(true, |r| r.defer::<Heavy>());
    let shell = rig.realize(v(vec![heavy("H", vec![])]));
    assert_eq!(rig.registry.parked_count::<Heavy>(), 1);

    drop(shell); // unmount before the handler arrives
    assert_eq!(
        rig.registry.parked_count::<Heavy>(),
        0,
        "a dropped subtree's parked slot is already dead"
    );
    let _ = rig.take_ops();

    assert_eq!(
        rig.registry.register_deferred::<Heavy, _>(mount_heavy),
        0,
        "nothing to realize"
    );
    assert!(rig.take_ops().is_empty(), "and no ops were emitted");
}

/// Declaring a kind that is already registered eagerly is a contradiction
/// and says so.
#[test]
#[should_panic(expected = "already registered as a boot handler")]
fn deferring_an_eagerly_registered_kind_panics() {
    let _ = Rig::with_registry(true, |r| {
        r.register::<Heavy, _>(mount_heavy);
        r.defer::<Heavy>();
    });
}

/// A late registration for a kind nobody declared is a mistake — realize
/// would already have panicked on that payload — so it is rejected rather
/// than silently accepted.
#[test]
#[should_panic(expected = "never declared deferred")]
fn late_registration_for_an_undeclared_kind_panics() {
    let rig = Rig::new(true);
    rig.registry.register_deferred::<Heavy, _>(mount_heavy);
}

/// An SDK that registers eagerly on one platform and late on another can
/// call both paths unconditionally: the boot registration wins and the
/// late one is inert.
#[test]
fn late_registration_is_inert_when_a_boot_handler_already_won() {
    let rig = Rig::with_registry(true, |r| {
        r.register::<Heavy, _>(mount_heavy);
    });
    assert_eq!(
        rig.registry
            .register_deferred::<Heavy, _>(|cx, _p, _c| cx.backend().borrow_mut().create("WRONG")),
        0
    );
    let shell = rig.realize(v(vec![heavy("H", vec![])]));
    assert_eq!(
        render_labels(&rig, &shell),
        ["view", "H"],
        "the boot handler still runs"
    );
}

/// A MANY payload cannot be deferred: a parked `Element::Many` stands for
/// an unknown number of siblings, so it cannot reserve its slice of the
/// parent's index space.
#[test]
#[should_panic(expected = "deferral is single-node only")]
fn deferring_a_many_payload_panics() {
    let _ = Rig::with_registry(true, |r| r.defer::<Rep>());
}

// ---------------------------------------------------------------------------
// The mailbox (`defer_registration`) — the seam a lazy chunk actually uses
// ---------------------------------------------------------------------------

/// A second host type, to prove the mailbox never cross-applies one
/// host's registration to another's registry.
struct OtherHost;
impl Host for OtherHost {
    type Node = ();
    fn insert(&mut self, _parent: &mut (), _child: ()) {}
    fn insert_at(&mut self, _parent: &mut (), _child: (), _index: usize) {}
    fn remove_child(&mut self, _parent: &(), _child: &()) {}
    fn clear_children(&mut self, _node: &()) {}
    fn create_anchor(&mut self) {}
    fn supports_splice(&self) -> bool {
        true
    }
}

/// The end-to-end chunk story: an item parks at first realize; the "chunk"
/// then queues its handler through the mailbox (it has no registry in
/// hand); the very next realization drains the mailbox and the parked item
/// completes — all without the parked item's own tree being re-realized.
#[test]
fn mailbox_registration_drains_at_the_next_realize_and_completes_parked_items() {
    crate::late::clear_pending_registrations();
    let rig = Rig::with_registry(true, |r| r.defer::<Heavy>());
    let shell = rig.realize(v(vec![t("before"), heavy("H", vec![]), t("after")]));
    assert_eq!(rig.registry.parked_count::<Heavy>(), 1);

    // …chunk loads, and its body registers with no registry in hand.
    defer_registration::<TestHost, _>(|registry| {
        registry.register_deferred::<Heavy, _>(mount_heavy);
    });
    assert!(has_pending_registrations());
    // Queuing alone changes nothing — the handler is applied at realize.
    assert_eq!(rig.registry.parked_count::<Heavy>(), 1);

    // The chunk's own element realizing is what drives the drain, exactly
    // as `handlers/lazy.rs` does when it swaps in the loaded body.
    let chunk = rig.realize(v(vec![t("chunk-body")]));
    assert!(!has_pending_registrations(), "mailbox emptied");
    assert_eq!(rig.registry.parked_count::<Heavy>(), 0);

    assert_eq!(
        render_labels(&rig, &shell),
        ["view", "before", "H", "after"],
        "the parked item in the FIRST tree completed"
    );
    assert_eq!(rig.dom(0), "view[before H after]");
    assert_eq!(render_labels(&rig, &chunk), ["view", "chunk-body"]);
}

/// Mailbox entries are keyed by host type: a registration queued for one
/// host survives another host's drain untouched.
#[test]
fn mailbox_only_applies_registrations_queued_for_its_own_host() {
    crate::late::clear_pending_registrations();
    let other_ran = Rc::new(Cell::new(false));
    let flag = other_ran.clone();
    defer_registration::<OtherHost, _>(move |_r| flag.set(true));
    defer_registration::<TestHost, _>(|registry| {
        registry.register_deferred::<Heavy, _>(mount_heavy);
    });

    let rig = Rig::with_registry(true, |r| r.defer::<Heavy>());
    let shell = rig.realize(v(vec![heavy("H", vec![])]));
    assert_eq!(render_labels(&rig, &shell), ["view", "H"]);
    assert!(!other_ran.get(), "the other host's entry did not run");
    assert!(
        has_pending_registrations(),
        "and it is still queued for its own host"
    );

    // It applies when ITS host realizes.
    let other_backend = Rc::new(RefCell::new(OtherHost));
    let other_registry: Rc<Registry<OtherHost>> = Rc::new(Registry::new());
    let n = drain_registrations(&other_registry);
    assert_eq!(n, 1);
    assert!(other_ran.get());
    assert!(!has_pending_registrations());
    drop(other_backend);
    crate::late::clear_pending_registrations();
}

/// The mailbox closure body must not run at queue time — the whole point
/// is that the heavy handler it captures stays unreferenced until the
/// chunk that carries it is live.
#[test]
fn mailbox_closure_body_runs_at_drain_time_not_at_queue_time() {
    crate::late::clear_pending_registrations();
    let ran = Rc::new(Cell::new(false));
    let flag = ran.clone();
    defer_registration::<TestHost, _>(move |registry| {
        flag.set(true);
        registry.register_deferred::<Heavy, _>(mount_heavy);
    });
    assert!(!ran.get(), "closure body must not run at queue time");

    let rig = Rig::with_registry(true, |r| r.defer::<Heavy>());
    let _ = rig.realize(v(vec![t("x")]));
    assert!(ran.get(), "closure body runs at the next realization");
}

/// Counters stay honest: a late handler is NOT counted in the boot
/// handler set, because "not reachable from boot" is exactly what that
/// count measures (`runtime-vocabulary/tests/builtin_surface.rs`).
#[test]
fn late_handlers_are_not_counted_in_the_boot_handler_set() {
    let rig = Rig::with_registry(true, |r| r.defer::<Heavy>());
    let boot = rig.registry.handler_count();
    assert_eq!(rig.registry.late_handler_count(), 0);
    assert_eq!(rig.registry.deferred_kind_count(), 1);

    rig.registry.register_deferred::<Heavy, _>(mount_heavy);
    assert_eq!(
        rig.registry.handler_count(),
        boot,
        "the boot count is the main-module bundle floor and must not move"
    );
    assert_eq!(rig.registry.late_handler_count(), 1);
    assert!(rig.registry.has::<Heavy>(), "but the handler IS resolvable");
}

// ============================================================================
// Realize hooks (`with_realize_hook`) — the tooling bracket that must not
// change what the host sees.
// ============================================================================

/// A hook that records `enter <name>` / `exit <name>` into the rig's op
/// log, so bracket placement reads straight off the same log the host
/// writes into.
fn logging_hook(ops: &Rc<RefCell<Vec<String>>>, name: &'static str) -> RealizeHook {
    let ops = ops.clone();
    Rc::new(move || {
        ops.borrow_mut().push(format!("enter {name}"));
        let ops = ops.clone();
        Box::new(move || ops.borrow_mut().push(format!("exit {name}"))) as Box<dyn FnOnce()>
    })
}

/// Why this exists: the robot registry brackets every component with a
/// hook in dev builds. Wrapping it in a `Dyn` hole would put an anchor
/// node around each component on anchored hosts — a dev tree that no
/// longer matches release. On BOTH host kinds the hooked tree must
/// create exactly the nodes the plain tree creates.
#[test]
fn regression_realize_hook_adds_no_host_node() {
    for splice in [true, false] {
        let plain_rig = Rig::new(splice);
        let _plain = plain_rig.realize(v(vec![t("a"), t("b")]));
        let plain_ops = plain_rig.take_ops();

        let rig = Rig::new(splice);
        let hooked = with_realize_hook(t("a"), logging_hook(&rig.ops, "c"));
        let _live = rig.realize(v(vec![hooked, t("b")]));
        let ops: Vec<String> = rig
            .take_ops()
            .into_iter()
            .filter(|op| !op.starts_with("enter") && !op.starts_with("exit"))
            .collect();
        assert_eq!(ops, plain_ops, "splice={splice}: the hook changed the host ops");
    }
}

#[test]
fn realize_hook_brackets_exactly_its_subtree() {
    let rig = Rig::new(true);
    let hooked = with_realize_hook(v(vec![t("inner")]), logging_hook(&rig.ops, "c"));
    let _live = rig.realize(v(vec![t("before"), hooked, t("after")]));
    let ops = rig.take_ops();
    let pos = |needle: &str| {
        ops.iter()
            .position(|op| op.contains(needle))
            .unwrap_or_else(|| panic!("no op containing {needle:?} in {ops:?}"))
    };
    assert!(pos("before") < pos("enter c"), "{ops:?}");
    assert!(pos("enter c") < pos("create n2 view"), "{ops:?}");
    assert!(pos("inner") < pos("exit c"), "{ops:?}");
    assert!(pos("exit c") < pos("after"), "{ops:?}");
}

/// A detached root (navigator screen, keyed row, the app root) takes the
/// other peel path; the bracket must hold there too.
#[test]
fn realize_hook_brackets_a_detached_root() {
    let rig = Rig::new(false);
    let hooked = with_realize_hook(t("root"), logging_hook(&rig.ops, "c"));
    let _live = rig.realize(hooked);
    assert_eq!(rig.take_ops(), ["enter c", "create n0 root", "exit c"]);
}

/// A component returning another component's element: the later hook is
/// the outer one, so it enters first and exits last.
#[test]
fn nested_realize_hooks_enter_outer_first() {
    let rig = Rig::new(true);
    let inner = with_realize_hook(t("x"), logging_hook(&rig.ops, "inner"));
    let outer = with_realize_hook(inner, logging_hook(&rig.ops, "outer"));
    let _live = rig.realize(outer);
    assert_eq!(
        rig.take_ops(),
        ["enter outer", "enter inner", "create n0 x", "exit inner", "exit outer"]
    );
}

/// A component whose root is a reactive region: the bracket must follow
/// the region's CURRENT branch, so a swap re-enters it around the new
/// contents (otherwise tooling would keep pointing at the torn-down node).
#[test]
fn realize_hook_on_a_region_brackets_every_branch() {
    for splice in [true, false] {
        let rig = Rig::new(splice);
        let on = rig.world.enter(|| signal(false));
        let region = dyn_element(move || if on.get() { t("yes") } else { t("no") });
        let hooked = with_realize_hook(region, logging_hook(&rig.ops, "c"));
        let _live = rig.realize(v(vec![hooked]));
        let first = rig.take_ops();
        let enter = first.iter().position(|op| op == "enter c").expect("entered");
        let no = first.iter().position(|op| op.ends_with(" no")).expect("built no");
        let exit = first.iter().position(|op| op == "exit c").expect("exited");
        assert!(enter < no && no < exit, "splice={splice}: {first:?}");

        rig.world.enter(|| on.set(true));
        rig.flush();
        let swap = rig.take_ops();
        let enter = swap.iter().position(|op| op == "enter c");
        let yes = swap.iter().position(|op| op.ends_with(" yes"));
        let exit = swap.iter().position(|op| op == "exit c");
        assert!(
            matches!((enter, yes, exit), (Some(e), Some(y), Some(x)) if e < y && y < x),
            "splice={splice}: the swap was not re-bracketed: {swap:?}"
        );
    }
}

/// The hook rides the component boundary; the component's own scope must
/// still be folded into the realized tree and die with it.
#[test]
fn realize_hook_keeps_the_component_scope_alive_until_unmount() {
    let rig = Rig::new(true);
    let runs = counter();
    let s = rig.world.enter(|| signal(0));
    let element = rig.world.enter(|| {
        let runs = runs.clone();
        component_scope(move || {
            effect(move || {
                let _ = s.get();
                runs.set(runs.get() + 1);
            });
            t("x")
        })
    });
    let hooked = with_realize_hook(element, logging_hook(&rig.ops, "c"));
    let live = rig.realize(hooked);
    rig.world.enter(|| s.set(1));
    rig.flush();
    assert_eq!(runs.get(), 2, "the component's effect is live while mounted");
    drop(live);
    rig.world.enter(|| s.set(2));
    rig.flush();
    assert_eq!(runs.get(), 2, "and retired with the subtree");
}

/// Published crates (idea-ui 1.12, table 1.6) destructure `Element::Owned`
/// with no `..`. A third field on the variant would break those crates
/// against any newer `runtime-scene` 1.x, so the realize hooks ride in
/// the scope as an attachment instead.
/// This exhaustive pattern is the pin: it stops compiling if the variant
/// grows a field.
#[test]
fn regression_element_owned_keeps_its_published_two_field_shape() {
    let ops = Rc::new(RefCell::new(Vec::new()));
    let hooked = with_realize_hook(fragment(Vec::new()), logging_hook(&ops, "c"));
    match hooked {
        Element::Owned { element, owned } => {
            assert!(matches!(*element, Element::Fragment(_)));
            // The hook is an attachment, not a collected item.
            assert!(owned.is_empty());
        }
        _ => panic!("a hook on a plain subtree is carried by an Owned wrapper"),
    }
}

/// A hole taken apart with `into_parts` and rebuilt with `dyn_guarded`
/// keeps the guarded semantics — a fire whose `changed` says `false`
/// rebuilds nothing — which is what lets a remote component's guarded hole
/// cross as two callbacks.
#[test]
fn guarded_hole_survives_into_parts_and_dyn_guarded() {
    let rig = Rig::new(true);
    let builds = counter();
    let builds_in = builds.clone();
    let (s, tick) = rig.world.enter(|| (signal(true), signal(0u32)));
    let original = dyn_keyed(
        move || {
            let _ = tick.get(); // an extra dep that must NOT rebuild
            s.get()
        },
        move |&on| {
            builds_in.set(builds_in.get() + 1);
            t(if on { "on" } else { "off" })
        },
    );
    let Element::Dyn(spec) = original else { unreachable!() };
    let (kind, retire) = spec.into_parts();
    assert!(retire.is_none());
    let DynKind::Guarded { changed, build } = kind else { panic!("dyn_keyed is guarded") };
    let shell = rig.realize(v(vec![dyn_guarded(changed, build)]));
    assert_eq!(render_labels(&rig, &shell), ["view", "on"]);

    tick.set(1);
    rig.flush();
    assert_eq!(builds.get(), 1, "guard unchanged: no rebuild");

    s.set(false);
    rig.flush();
    assert_eq!(render_labels(&rig, &shell), ["view", "off"]);
    assert_eq!(builds.get(), 2);
}

#[test]
fn registry_kinds_lists_single_and_multi_node_payloads() {
    let rig = Rig::new(true);
    let mut kinds = rig.registry.kinds();
    kinds.sort();
    let mut want = vec![
        std::any::TypeId::of::<V>(),
        std::any::TypeId::of::<T>(),
        std::any::TypeId::of::<Portal>(),
        std::any::TypeId::of::<Rep>(),
    ];
    want.sort();
    assert_eq!(kinds, want);
}

// ============================================================================
// Keyed: a row whose KEY changes but whose POSITION does not
// ============================================================================
//
// Report: in a keyed list, changing one item's key (a digest of the whole
// item) remounts that row one position too high; with two sibling keyed
// lists, a remounted section head landed after the items list. These pin
// the final child order the host holds — the thing the user sees — not
// just the op log.

/// A row keyed on a digest of the WHOLE item, like the reporter's
/// `key = item.digest()`: flipping `required` changes the key.
#[derive(Clone, PartialEq)]
struct Field {
    id: u32,
    required: bool,
}

impl Field {
    fn digest(&self) -> String {
        format!("{}:{}", self.id, self.required)
    }
    fn label(&self) -> String {
        format!("f{}{}", self.id, if self.required { "*" } else { "" })
    }
}

fn fields(n: u32) -> Vec<Field> {
    (1..=n).map(|id| Field { id, required: false }).collect()
}

fn toggled(mut list: Vec<Field>, id: u32) -> Vec<Field> {
    for f in &mut list {
        if f.id == id {
            f.required = !f.required;
        }
    }
    list
}

fn field_list(list: runtime_world::Signal<Vec<Field>>) -> Element {
    keyed(move || list.get(), |f: &Field| f.digest(), |f: Field| t(&f.label()))
}

#[test]
fn keyed_key_change_in_place_keeps_position_middle_row() {
    for n in 3..=5u32 {
        let rig = Rig::new(true);
        let list = rig.world.enter(|| signal(fields(n)));
        let _shell = rig.realize(v(vec![field_list(list)]));
        list.set(toggled(list.peek(), 2));
        rig.flush();
        let want: Vec<String> = (1..=n)
            .map(|id| if id == 2 { "f2*".to_string() } else { format!("f{id}") })
            .collect();
        assert_eq!(rig.dom(0), format!("view[{}]", want.join(" ")), "n = {n}");
    }
}

#[test]
fn keyed_key_change_in_place_keeps_position_first_and_last_rows() {
    let rig = Rig::new(true);
    let list = rig.world.enter(|| signal(fields(4)));
    let _shell = rig.realize(v(vec![field_list(list)]));

    list.set(toggled(list.peek(), 1));
    rig.flush();
    assert_eq!(rig.dom(0), "view[f1* f2 f3 f4]");

    list.set(toggled(list.peek(), 4));
    rig.flush();
    assert_eq!(rig.dom(0), "view[f1* f2 f3 f4*]");

    // Both ends at once, then back.
    list.set(toggled(toggled(list.peek(), 1), 4));
    rig.flush();
    assert_eq!(rig.dom(0), "view[f1 f2 f3 f4]");
}

#[test]
fn keyed_key_change_in_place_with_static_siblings() {
    let rig = Rig::new(true);
    let list = rig.world.enter(|| signal(fields(3)));
    let _shell = rig.realize(v(vec![t("before"), field_list(list), t("after")]));
    for id in [2, 1, 3, 2] {
        list.set(toggled(list.peek(), id));
        rig.flush();
    }
    assert_eq!(rig.dom(0), "view[before f1* f2 f3* after]");
}

#[test]
fn keyed_key_change_in_first_of_two_sibling_lists() {
    // Reporter's shape 2: a section-head list, then an items list, both
    // spliced into the same parent.
    let rig = Rig::new(true);
    let heads = rig.world.enter(|| signal(vec![Field { id: 0, required: false }]));
    let items = rig.world.enter(|| signal(fields(3)));
    let _shell = rig.realize(v(vec![field_list(heads), field_list(items)]));
    assert_eq!(rig.dom(0), "view[f0 f1 f2 f3]");

    heads.set(toggled(heads.peek(), 0));
    rig.flush();
    assert_eq!(rig.dom(0), "view[f0* f1 f2 f3]");

    items.set(toggled(items.peek(), 1));
    rig.flush();
    assert_eq!(rig.dom(0), "view[f0* f1* f2 f3]");
}

/// The bug: a spliced region captured its base index ONCE, at mount, as
/// the number of nodes before it at that moment. A region EARLIER in the
/// same parent that later changes its node count (an `if` that turns on,
/// a sibling keyed list that grows) shifts where this region really
/// starts, but every later splice still used the stale base. A key change
/// then removes the row and re-inserts it at `stale_base + i` — one slot
/// high per node the earlier region gained.
#[test]
fn regression_keyed_key_change_after_earlier_conditional_turns_on() {
    let rig = Rig::new(true);
    let show = rig.world.enter(|| signal(false));
    let list = rig.world.enter(|| signal(fields(3)));
    let _shell = rig.realize(v(vec![
        dyn_keyed(move || show.get(), |&on| {
            if on {
                t("banner")
            } else {
                fragment(vec![])
            }
        }),
        field_list(list),
    ]));
    assert_eq!(rig.dom(0), "view[f1 f2 f3]");

    show.set(true);
    rig.flush();
    assert_eq!(rig.dom(0), "view[banner f1 f2 f3]");

    list.set(toggled(list.peek(), 2));
    rig.flush();
    assert_eq!(
        rig.dom(0),
        "view[banner f1 f2* f3]",
        "the remounted row lands between its unchanged neighbours"
    );
}

#[test]
fn regression_keyed_key_change_after_sibling_list_grows() {
    // Shape 2 as it happens with async data: the head list mounts empty,
    // so the items list bases at 0; heads then load.
    let rig = Rig::new(true);
    let heads = rig.world.enter(|| signal(Vec::<Field>::new()));
    let items = rig.world.enter(|| signal(fields(2)));
    let _shell = rig.realize(v(vec![field_list(heads), field_list(items)]));

    heads.set(vec![Field { id: 0, required: false }]);
    rig.flush();
    assert_eq!(rig.dom(0), "view[f0 f1 f2]");

    items.set(toggled(items.peek(), 1));
    rig.flush();
    assert_eq!(rig.dom(0), "view[f0 f1* f2]");
}

#[test]
fn regression_head_key_change_after_earlier_region_shrinks() {
    // The other direction: an earlier region SHRINKS (a loading row goes
    // away), so the head list's stale base points past where it really
    // is and its remounted node lands after the items list.
    let rig = Rig::new(true);
    let loading = rig.world.enter(|| signal(true));
    let heads = rig.world.enter(|| signal(vec![Field { id: 0, required: false }]));
    let items = rig.world.enter(|| signal(fields(1)));
    let _shell = rig.realize(v(vec![
        dyn_keyed(move || loading.get(), |&on| {
            if on {
                t("loading")
            } else {
                fragment(vec![])
            }
        }),
        field_list(heads),
        field_list(items),
    ]));
    loading.set(false);
    rig.flush();
    assert_eq!(rig.dom(0), "view[f0 f1]");

    heads.set(toggled(heads.peek(), 0));
    rig.flush();
    assert_eq!(rig.dom(0), "view[f0* f1]");
}

#[test]
fn regression_dyn_after_keyed_list_that_changed_length() {
    // Same stale base, Dyn flavour: the hole after a list that grew.
    let rig = Rig::new(true);
    let list = rig.world.enter(|| signal(fields(1)));
    let s = rig.world.enter(|| signal(0));
    let _shell = rig.realize(v(vec![
        field_list(list),
        dyn_keyed(move || s.get(), |&n| t(&format!("tail{n}"))),
        t("end"),
    ]));
    list.set(fields(3));
    rig.flush();
    s.set(1);
    rig.flush();
    assert_eq!(rig.dom(0), "view[f1 f2 f3 tail1 end]");

    list.set(fields(2));
    rig.flush();
    s.set(2);
    rig.flush();
    assert_eq!(rig.dom(0), "view[f1 f2 tail2 end]");
}

#[test]
fn regression_keyed_key_change_with_length_change_and_neighbours_moving() {
    // Key change plus a length change in the same update, across several
    // renders, with dynamic regions on both sides.
    let rig = Rig::new(true);
    let a = rig.world.enter(|| signal(fields(2)));
    let b = rig.world.enter(|| signal(fields(3)));
    let show = rig.world.enter(|| signal(true));
    let _shell = rig.realize(v(vec![
        t("top"),
        field_list(a),
        dyn_keyed(move || show.get(), |&on| {
            if on {
                fragment(vec![t("x"), t("y")])
            } else {
                fragment(vec![])
            }
        }),
        field_list(b),
        t("bottom"),
    ]));
    assert_eq!(rig.dom(0), "view[top f1 f2 x y f1 f2 f3 bottom]");

    a.set(toggled(fields(3), 2));
    rig.flush();
    assert_eq!(rig.dom(0), "view[top f1 f2* f3 x y f1 f2 f3 bottom]");

    show.set(false);
    rig.flush();
    b.set(toggled(fields(4), 3));
    rig.flush();
    assert_eq!(rig.dom(0), "view[top f1 f2* f3 f1 f2 f3* f4 bottom]");

    a.set(vec![]);
    rig.flush();
    show.set(true);
    rig.flush();
    b.set(toggled(toggled(fields(4), 3), 1));
    rig.flush();
    assert_eq!(rig.dom(0), "view[top x y f1* f2 f3* f4 bottom]");
}

#[test]
fn regression_deferred_drain_after_earlier_region_grew() {
    // A parked item recorded its index at park time; a keyed list before
    // it that grew since then used to make the drain splice the real node
    // into the list's rows.
    let rig = Rig::with_registry(true, |r| r.defer::<Heavy>());
    let list = rig.world.enter(|| signal(fields(1)));
    let _shell = rig.realize(v(vec![field_list(list), heavy("H", vec![]), t("end")]));
    list.set(fields(3));
    rig.flush();
    assert_eq!(rig.dom(0), "view[f1 f2 f3 anchor end]");

    rig.registry.register_deferred::<Heavy, _>(mount_heavy);
    assert_eq!(rig.dom(0), "view[f1 f2 f3 H end]");
}

// ============================================================================
// Region context
// ============================================================================

runtime_tls::thread_local! {
    /// Stand-in for a consumer's ambient mount state (the robot's parent
    /// stack): set around the initial mount only, so any LATER realize
    /// sees it only if the region carried it.
    static AMBIENT: Cell<u32> = const { Cell::new(0) };
}

fn install_ambient_capture() {
    install_region_context(|| {
        let captured = AMBIENT.with(|a| a.get());
        Rc::new(move |f: &mut dyn FnMut()| {
            let prev = AMBIENT.with(|a| a.replace(captured));
            f();
            AMBIENT.with(|a| a.set(prev));
        })
    });
}

/// A region's later realizations (branch swap, new keyed row) ran with the
/// mount-time ambient state gone, so the robot registered their elements as
/// detached roots. Every driver now re-enters the context captured when the
/// region was created.
#[test]
fn regression_region_rerealize_reenters_mount_time_context() {
    for splice in [false, true] {
        install_ambient_capture();
        let rig = Rig::new(splice);
        let seen: Rc<RefCell<Vec<(&'static str, u32)>>> = Rc::default();
        let flip = rig.world.enter(|| signal(0));
        let list = rig.world.enter(|| signal(vec![1i32]));
        let (seen_d, seen_k) = (seen.clone(), seen.clone());
        AMBIENT.with(|a| a.set(7));
        let _shell = rig.realize(v(vec![
            dyn_element(move || {
                let _ = flip.get();
                seen_d.borrow_mut().push(("dyn", AMBIENT.with(|a| a.get())));
                t("d")
            }),
            keyed(
                move || list.get(),
                |n| *n,
                move |n: i32| {
                    seen_k.borrow_mut().push(("row", AMBIENT.with(|a| a.get())));
                    t(&format!("r{n}"))
                },
            ),
        ]));
        AMBIENT.with(|a| a.set(0));

        flip.set(1);
        list.set(vec![1, 2]);
        rig.flush();
        // Mount (dyn + row 1), then the swap and the new row. The anchored
        // keyed fallback rebuilds row 1 too — every realization counts.
        let seen = seen.borrow();
        assert!(seen.len() >= 4, "splice={splice}: regions re-ran: {seen:?}");
        assert!(
            seen.iter().all(|&(_, ambient)| ambient == 7),
            "splice={splice}: later realizations must see the mount-time context: {seen:?}"
        );
        // Outside the region the ambient state is untouched.
        assert_eq!(AMBIENT.with(|a| a.get()), 0);
    }
}

/// A keyed row's `use_id`s come from its key: the same key answers the
/// same id wherever the row sits, even when it is unmounted and mounted
/// again, and different keys differ.
#[test]
fn keyed_rows_take_use_ids_from_their_keys() {
    let rig = Rig::new(true);
    let seen: Rc<RefCell<Vec<(i32, String)>>> = Rc::default();
    let list = rig.world.enter(|| signal(vec![1i32, 2]));
    let seen_b = seen.clone();
    let shell = rig.realize(v(vec![keyed(
        move || list.get(),
        |n| *n,
        move |n: i32| {
            seen_b.borrow_mut().push((n, crate::use_id()));
            t(&format!("r{n}"))
        },
    )]));
    let id = |n: i32| seen.borrow().iter().rev().find(|(k, _)| *k == n).unwrap().1.clone();
    let (one, two) = (id(1), id(2));
    assert_ne!(one, two);
    list.set(vec![2]);
    rig.flush();
    list.set(vec![1, 2]); // row 1 mounts again, now in a different render order
    rig.flush();
    assert_eq!(seen.borrow().len(), 3, "row 2 was kept, row 1 rendered twice");
    assert_eq!(id(1), one, "a remounted row's id follows its key");
    drop(shell);
}

/// Each build of a structural hole opens a fresh `use_id` frame, so a
/// rebuilt branch never reuses a previous build's ids — and the first
/// build is the same in every world.
#[test]
fn a_rebuilt_hole_gets_fresh_use_ids() {
    let ids_in_world = || {
        let rig = Rig::new(true);
        let seen: Rc<RefCell<Vec<String>>> = Rc::default();
        let flag = rig.world.enter(|| signal(false));
        let seen_b = seen.clone();
        // Built inside the world, as an app's tree is.
        let element = rig.world.enter(|| {
            v(vec![dyn_keyed(
                move || flag.get(),
                move |_| {
                    seen_b.borrow_mut().push(crate::use_id());
                    t("branch")
                },
            )])
        });
        let shell = rig.realize(element);
        flag.set(true);
        rig.flush();
        drop(shell);
        Rc::try_unwrap(seen).unwrap().into_inner()
    };
    let first = ids_in_world();
    assert_eq!(first.len(), 2);
    assert_ne!(first[0], first[1], "the rebuild got a fresh id");
    assert_eq!(ids_in_world(), first, "the same tree in a new world answers the same ids");
}

// ============================================================================
// Exit holds (`crate::exit`)
// ============================================================================

/// A hand-cranked timer for [`install_exit_defer`]: each pending call sits
/// in a slot its guard empties on drop.
#[derive(Clone, Default)]
struct ExitClock {
    pending: Rc<RefCell<Vec<Rc<RefCell<Option<Box<dyn FnOnce()>>>>>>>,
}

struct ExitGuard(Rc<RefCell<Option<Box<dyn FnOnce()>>>>);

impl Drop for ExitGuard {
    fn drop(&mut self) {
        self.0.borrow_mut().take();
    }
}

impl ExitClock {
    /// Install this clock as the thread's exit timer.
    fn install() -> ExitClock {
        let clock = ExitClock::default();
        let pending = clock.pending.clone();
        install_exit_defer(move |_ms, f| {
            let slot = Rc::new(RefCell::new(Some(f)));
            pending.borrow_mut().push(slot.clone());
            Box::new(ExitGuard(slot)) as Box<dyn Any>
        });
        clock
    }

    /// Fire every pending call that was not cancelled.
    fn fire(&self) {
        let slots: Vec<_> = std::mem::take(&mut *self.pending.borrow_mut());
        for slot in slots {
            let f = slot.borrow_mut().take();
            if let Some(f) = f {
                f();
            }
        }
    }

    fn pending(&self) -> usize {
        self.pending.borrow().iter().filter(|s| s.borrow().is_some()).count()
    }
}

/// `if on { held } else { nothing }` whose `held` branch asks for an exit
/// hold and logs when the exit starts and when its scope is freed.
fn held_branch(s: runtime_world::Signal<bool>, ops: Rc<RefCell<Vec<String>>>) -> Element {
    dyn_keyed(
        move || s.get(),
        move |&on| {
            if on {
                let started = ops.clone();
                hold_on_exit(120, move || started.borrow_mut().push("exit started".into()));
                cleanup_marker(&ops, "held");
                t("held")
            } else {
                fragment(vec![])
            }
        },
    )
}

/// The feature itself, on both mount strategies: the swapped-out subtree
/// is told its exit started, stays attached with its scope alive, and is
/// detached then freed only when the hold runs out. Before exit holds a
/// region tore its old subtree down in the same turn, so nothing inside
/// it could animate away.
#[test]
fn exit_hold_keeps_the_swapped_out_subtree_until_the_timer() {
    for splice in [true, false] {
        let clock = ExitClock::install();
        let rig = Rig::new(splice);
        let s = rig.world.enter(|| signal(true));
        let shell = rig.realize(v(vec![held_branch(s, rig.ops.clone())]));
        let root = shell.collect_nodes()[0];
        rig.take_ops();

        s.set(false);
        rig.flush();
        assert_eq!(rig.take_ops(), ["exit started"], "splice={splice}: started, nothing torn down");
        assert!(rig.dom(root).contains("held"), "splice={splice}: still attached: {}", rig.dom(root));
        assert_eq!(clock.pending(), 1);

        clock.fire();
        let ops = rig.take_ops();
        assert_eq!(ops.len(), 2, "splice={splice}: {ops:?}");
        assert!(ops[0].starts_with("remove_child"), "splice={splice}: detach first: {ops:?}");
        assert_eq!(ops[1], "cleanup held", "splice={splice}: then the scope");
        assert!(!rig.dom(root).contains("held"), "splice={splice}: gone: {}", rig.dom(root));
    }
}

/// A 0 ms hold only asks to be told: `start` runs, and the subtree goes in
/// the same turn. A portal asks this way on every mount (to step off the
/// Escape stack when it starts leaving); deferring its teardown to a timer
/// tick would have delayed every overlay's removal.
#[test]
fn a_zero_ms_exit_hold_is_told_and_torn_down_at_once() {
    let clock = ExitClock::install();
    let rig = Rig::new(true);
    let s = rig.world.enter(|| signal(true));
    let ops = rig.ops.clone();
    let shell = rig.realize(v(vec![dyn_keyed(
        move || s.get(),
        move |&on| {
            if on {
                let started = ops.clone();
                hold_on_exit(0, move || started.borrow_mut().push("exit started".into()));
                cleanup_marker(&ops, "told");
                t("told")
            } else {
                fragment(vec![])
            }
        },
    )]));
    let root = shell.collect_nodes()[0];
    rig.take_ops();

    s.set(false);
    rig.flush();
    let ops = rig.take_ops();
    assert_eq!(ops.first().map(String::as_str), Some("exit started"), "{ops:?}");
    assert!(ops.iter().any(|o| o == "cleanup told"), "torn down in the same turn: {ops:?}");
    assert!(!rig.dom(root).contains("told"), "gone: {}", rig.dom(root));
    assert_eq!(clock.pending(), 0, "no timer");
}

/// A region that follows a holding region in the same parent must still
/// find its own start. The held nodes are in the parent, so the holding
/// region's published count has to include them until they detach — or
/// the next region splices its new content one slot too early, in front
/// of the node that is still animating out.
#[test]
fn regression_exit_hold_keeps_later_sibling_regions_in_place() {
    let clock = ExitClock::install();
    let rig = Rig::new(true);
    let (s, later) = rig.world.enter(|| (signal(true), signal(false)));
    let shell = rig.realize(v(vec![
        t("first"),
        held_branch(s, rig.ops.clone()),
        dyn_keyed(move || later.get(), |&on| t(if on { "later-on" } else { "later-off" })),
        t("last"),
    ]));
    let root = shell.collect_nodes()[0];
    assert_eq!(rig.dom(root), "view[first held later-off last]");

    s.set(false);
    rig.flush();
    later.set(true);
    rig.flush();
    assert_eq!(rig.dom(root), "view[first held later-on last]", "the later region stays after the held node");

    clock.fire();
    assert_eq!(rig.dom(root), "view[first later-on last]");
    later.set(false);
    rig.flush();
    assert_eq!(rig.dom(root), "view[first later-off last]", "and resolves its start again once it is gone");
}

/// Flipping back during the hold mounts the new content at once, AHEAD of
/// the held nodes, and each held subtree still leaves on its own timer.
#[test]
fn exit_hold_reopen_during_the_hold_mounts_new_content_first() {
    for splice in [true, false] {
        let clock = ExitClock::install();
        let rig = Rig::new(splice);
        let s = rig.world.enter(|| signal(true));
        let shell = rig.realize(v(vec![held_branch(s, rig.ops.clone())]));
        let root = shell.collect_nodes()[0];

        s.set(false);
        rig.flush();
        s.set(true);
        rig.flush();
        let dom = rig.dom(root);
        assert_eq!(dom.matches("held").count(), 2, "splice={splice}: old and new coexist: {dom}");

        // Close the new one too: two subtrees held under one region.
        s.set(false);
        rig.flush();
        assert_eq!(rig.dom(root).matches("held").count(), 2, "splice={splice}");
        assert_eq!(clock.pending(), 2);
        clock.fire();
        assert_eq!(rig.dom(root).matches("held").count(), 0, "splice={splice}: {}", rig.dom(root));
    }
}

/// No timer installed: a hold cannot be honoured, so the region behaves
/// exactly as it did before holds existed — and does not claim an exit
/// started that it will not wait for.
#[test]
fn exit_hold_without_a_timer_tears_down_immediately() {
    // A fresh thread has no timer installed; make that explicit.
    let rig = Rig::new(true);
    let s = rig.world.enter(|| signal(true));
    let _shell = rig.realize(v(vec![held_branch(s, rig.ops.clone())]));
    rig.take_ops();
    s.set(false);
    rig.flush();
    assert_eq!(rig.take_ops(), ["remove_child n0 -x n1", "cleanup held"]);
}

/// A hold belongs to the NEAREST region. One requested inside an inner
/// region is that region's: swapping the inner region holds and starts it,
/// and swapping the outer one afterwards starts nothing.
#[test]
fn exit_hold_registers_with_the_nearest_region_only() {
    let clock = ExitClock::install();
    let rig = Rig::new(true);
    let (outer, inner) = rig.world.enter(|| (signal(true), signal(true)));
    let ops = rig.ops.clone();
    let _shell = rig.realize(v(vec![dyn_keyed(
        move || outer.get(),
        move |&on| {
            if !on {
                return fragment(vec![]);
            }
            let ops = ops.clone();
            v(vec![dyn_keyed(
                move || inner.get(),
                move |&show| {
                    if show {
                        let started = ops.clone();
                        hold_on_exit(120, move || started.borrow_mut().push("inner exit started".into()));
                        t("inner")
                    } else {
                        t("inner-gone")
                    }
                },
            )])
        },
    )]));
    rig.take_ops();

    inner.set(false);
    rig.flush();
    assert_eq!(rig.take_ops().iter().filter(|o| *o == "inner exit started").count(), 1);
    clock.fire();
    rig.take_ops();

    outer.set(false);
    rig.flush();
    assert!(!rig.take_ops().iter().any(|o| o == "inner exit started"));
    assert_eq!(clock.pending(), 0);
}

/// A part of the subtree that already left must not be told to start an
/// exit: its animators and signals are freed, and writing to them panics.
/// A keyed row built with the region registers with it; when the row is
/// removed on its own and the region swaps later, only the surviving
/// row's exit starts.
#[test]
fn regression_exit_hold_from_a_part_that_already_left_is_dropped() {
    let clock = ExitClock::install();
    let rig = Rig::new(true);
    let (on, rows) = rig.world.enter(|| (signal(true), signal(vec![1i32, 2])));
    let ops = rig.ops.clone();
    let _shell = rig.realize(v(vec![dyn_keyed(
        move || on.get(),
        move |&show| {
            if !show {
                return fragment(vec![]);
            }
            let ops = ops.clone();
            v(vec![keyed(
                move || rows.get(),
                |n| *n,
                move |n: i32| {
                    let started = ops.clone();
                    hold_on_exit(120, move || started.borrow_mut().push(format!("row {n} exit started")));
                    t(&format!("r{n}"))
                },
            )])
        },
    )]));

    rows.set(vec![2]); // row 1 leaves on its own; its scope is dropped
    rig.flush();
    rig.take_ops();

    on.set(false);
    rig.flush();
    let started: Vec<String> = rig.take_ops().into_iter().filter(|o| o.ends_with("exit started")).collect();
    assert_eq!(started, ["row 2 exit started"]);
    clock.fire();
}

/// Destroying a region while it holds a subtree cancels the timer and
/// frees the held scope at once. The alternative — the timer firing later
/// into a parent that no longer exists — is a use-after-teardown.
#[test]
fn exit_hold_is_released_when_the_region_is_destroyed() {
    let clock = ExitClock::install();
    let rig = Rig::new(true);
    let s = rig.world.enter(|| signal(true));
    let shell = rig.realize(v(vec![held_branch(s, rig.ops.clone())]));
    s.set(false);
    rig.flush();
    rig.take_ops();

    drop(shell);
    assert_eq!(clock.pending(), 0, "the pending teardown was cancelled");
    assert!(rig.take_ops().iter().any(|o| o == "cleanup held"), "the held scope was freed");
    clock.fire();
}

// ---------------------------------------------------------------------------
// Region liveness and teardown brackets
// ---------------------------------------------------------------------------

/// What a branch's build sees as its enclosing region outlives the branch
/// being switched out, and ends when the region itself goes.
#[test]
fn an_enclosing_region_outlives_its_swaps_and_ends_with_its_owner() {
    for splice in [false, true] {
        let rig = Rig::new(splice);
        let seen: Rc<RefCell<Vec<crate::RegionAlive>>> = Rc::new(RefCell::new(Vec::new()));
        let (s, shown) = rig.world.enter(|| (signal(true), signal(true)));
        let seen_b = seen.clone();
        let shell = rig.realize(v(vec![dyn_keyed(
            move || shown.get(),
            move |&on| {
                if !on {
                    return t("gone");
                }
                let seen_b = seen_b.clone();
                dyn_keyed(
                    move || s.get(),
                    move |&on| {
                        seen_b.borrow_mut().push(crate::enclosing_region().expect("built inside a region"));
                        t(if on { "on" } else { "off" })
                    },
                )
            },
        )]));
        s.set(false);
        rig.flush();
        let first = seen.borrow()[0].clone();
        assert!(first.is_alive(), "a swap does not end the region (splice {splice})");
        shown.set(false);
        rig.flush();
        assert!(!first.is_alive(), "dropping the region does (splice {splice})");
        drop(shell);
    }
}

/// An isolated build sees no region around it.
#[test]
fn an_isolated_build_sees_no_enclosing_region() {
    let rig = Rig::new(true);
    let seen: Rc<RefCell<Vec<bool>>> = Rc::new(RefCell::new(Vec::new()));
    let seen_b = seen.clone();
    let _shell = rig.realize(v(vec![dyn_keyed(
        move || (),
        move |_| {
            seen_b.borrow_mut().push(crate::enclosing_region().is_some());
            crate::isolated(|| seen_b.borrow_mut().push(crate::enclosing_region().is_some()));
            seen_b.borrow_mut().push(crate::enclosing_region().is_some());
            t("x")
        },
    )]));
    assert_eq!(*seen.borrow(), [true, false, true]);
}

/// A swap drops the old branch as one teardown: a retention taken by a
/// cleanup in it keeps the branch's signals writable, until released.
#[test]
fn a_swap_drops_its_old_branch_as_one_retainable_teardown() {
    for splice in [false, true] {
        let rig = Rig::new(splice);
        let held: Rc<RefCell<Option<runtime_world::TeardownRetention>>> = Rc::new(RefCell::new(None));
        let branch_state: Rc<RefCell<Option<runtime_world::Signal<u32>>>> = Rc::new(RefCell::new(None));
        let s = rig.world.enter(|| signal(true));
        let (held_b, state_b) = (held.clone(), branch_state.clone());
        let _shell = rig.realize(v(vec![dyn_keyed(
            move || s.get(),
            move |&on| {
                if on {
                    *state_b.borrow_mut() = Some(signal(0));
                    let held_b = held_b.clone();
                    effect(move || {
                        let held_b = held_b.clone();
                        runtime_world::on_cleanup(move || *held_b.borrow_mut() = runtime_world::retain_teardown());
                    });
                }
                t(if on { "on" } else { "off" })
            },
        )]));
        let state = branch_state.borrow().expect("built");
        s.set(false);
        rig.flush();
        assert!(held.borrow().is_some(), "the swap ran as a teardown (splice {splice})");
        assert!(state.is_alive(), "the retained branch keeps its signal (splice {splice})");
        rig.world.enter(|| state.set(1));
        held.borrow_mut().take();
        assert!(!state.is_alive(), "until released (splice {splice})");
    }
}

/// `map_region_builds` reaches every branch a `Dyn` hole builds, on every
/// swap — not only the first one — and leaves the guard alone.
#[test]
fn map_region_builds_wraps_every_dyn_branch() {
    let rig = Rig::new(true);
    let s = rig.world.enter(|| signal(true));
    let region = dyn_keyed(move || s.get(), |&on| t(if on { "on" } else { "off" }));
    assert!(is_region(&region));
    let mapped = map_region_builds(region, |built| v(vec![built]));
    let shell = rig.realize(v(vec![mapped]));
    assert_eq!(render_labels(&rig, &shell), ["view", "view", "on"]);
    s.set(false);
    rig.flush();
    assert_eq!(render_labels(&rig, &shell), ["view", "view", "off"], "the swapped-in branch is mapped too");
}

/// `map_region_builds` passes each row a keyed list renders through `f`,
/// including rows added later, and keeps reconciling by key.
#[test]
fn map_region_builds_wraps_every_keyed_row() {
    let rig = Rig::new(true);
    let list = rig.world.enter(|| signal(vec![1i32]));
    let mapped = map_region_builds(
        keyed(move || list.get(), |n| *n, |n: i32| t(&format!("r{n}"))),
        |built| v(vec![built]),
    );
    let shell = rig.realize(v(vec![mapped]));
    assert_eq!(render_labels(&rig, &shell), ["view", "view", "r1"]);
    list.set(vec![1, 2]);
    rig.flush();
    assert_eq!(render_labels(&rig, &shell), ["view", "view", "r1", "view", "r2"]);
}

/// `f` runs untracked: a signal it reads does not become a dependency of
/// a plain (rebuild-on-every-fire) hole.
#[test]
fn map_region_builds_runs_f_untracked() {
    let rig = Rig::new(true);
    let builds = counter();
    let (deps, read_by_f) = rig.world.enter(|| (signal(0), signal(0)));
    let builds_b = builds.clone();
    let region = dyn_element(move || {
        let _ = deps.get();
        builds_b.set(builds_b.get() + 1);
        t("x")
    });
    let mapped = map_region_builds(region, move |built| {
        let _ = read_by_f.get();
        built
    });
    let _shell = rig.realize(v(vec![mapped]));
    assert_eq!(builds.get(), 1);
    read_by_f.set(1);
    rig.flush();
    assert_eq!(builds.get(), 1, "a read inside `f` must not rebuild the region");
    deps.set(1);
    rig.flush();
    assert_eq!(builds.get(), 2);
}

/// A non-region element passes through unchanged, and `Owned` wrappers
/// are seen through.
#[test]
fn map_region_builds_leaves_non_regions_alone() {
    assert!(!is_region(&t("x")));
    let mapped = map_region_builds(t("x"), |_| panic!("not a region"));
    assert!(matches!(mapped, Element::Item { .. }));
    let world = World::new();
    world.enter(|| {
        let owned = component_scope(|| {
            let _ = signal(0);
            dyn_element(|| t("x"))
        });
        assert!(matches!(owned, Element::Owned { .. }));
        assert!(is_region(&owned));
    });
}
