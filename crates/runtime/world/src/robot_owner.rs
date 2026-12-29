//! Robot-only propagation of the component collector across execution boundaries.
//! A task carries only the identity and activity counters, never the world.
use std::{
    cell::RefCell,
    sync::{
        atomic::{AtomicU64, AtomicUsize, Ordering},
        Arc,
    },
};

#[derive(Clone, Debug)]
pub struct Owner {
    /// Which component build this is; clones of one owner share it.
    pub id: u64,
    activity: Arc<Activity>,
    // Components can return another component directly. Both then own
    // the same mounted root even though only the inner one registers it.
    pub parent: Option<Arc<Owner>>,
}
#[derive(Default, Debug)]
struct Activity {
    live: AtomicUsize,
    starts: AtomicUsize,
}
thread_local! {
    static CURRENT: RefCell<Option<Owner>> = const { RefCell::new(None) };
}
pub fn current() -> Option<Owner> {
    CURRENT.with(|c| c.borrow().clone())
}
pub struct Restore(Option<Owner>);
impl Drop for Restore {
    fn drop(&mut self) {
        CURRENT.with(|c| c.replace(self.0.take()));
    }
}
pub fn enter(owner: Option<Owner>) -> Restore {
    Restore(CURRENT.with(|c| c.replace(owner)))
}
impl Owner {
    /// The identity is this module's own, never the kernel's
    /// `collector_id()`: the bridged engine (a remote bundle, and
    /// `loopback-engine`, which `--features remote-loopback` selects) cannot
    /// see the host's collector stack and answers `None`, which left every
    /// component ownerless and `wait_settled` for one element reporting
    /// settled with its work pending.
    pub fn component() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            activity: Arc::default(),
            parent: current().map(Arc::new),
        }
    }
    /// Children supplied as props are built before their container. The
    /// realization stack gives the actual parent even when that container
    /// mounts the child as its own root (e.g. a table lowered to a grid).
    pub fn mount(&self) -> Restore {
        let mut mounted = self.clone();
        if let Some(parent) = current().filter(|p| !p.same(self)) {
            mounted.parent = Some(Arc::new(parent));
        }
        enter(Some(mounted))
    }

    pub fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.activity, &other.activity)
    }
    pub fn counts(&self) -> (usize, usize) {
        (
            self.activity.live.load(Ordering::Acquire),
            self.activity.starts.load(Ordering::Acquire),
        )
    }
    pub fn hold(&self) -> Hold {
        self.activity.live.fetch_add(1, Ordering::AcqRel);
        self.activity.starts.fetch_add(1, Ordering::AcqRel);
        Hold(self.clone())
    }
}
pub struct Hold(Owner);
impl Drop for Hold {
    fn drop(&mut self) {
        self.0.activity.live.fetch_sub(1, Ordering::AcqRel);
    }
}
