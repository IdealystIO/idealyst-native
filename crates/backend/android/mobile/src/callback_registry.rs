//! The holders behind a view's Kotlin listeners: a click handler, a text
//! watcher, a touch handler and the rest. A listener keeps a handle, never
//! a pointer, and passes it back with every event. The holder lives here,
//! owned by the view it serves ([`own`]), and is freed when that view is
//! released ([`release_view`]) or when its maker frees it ([`release`]).
//!
//! A handle, because an event can reach a listener after its view is gone:
//! Android's input dispatcher delivers a touch or a focus change to a view
//! moments after it detaches, and a recycled list row's views linger until
//! the collector runs. A handle whose holder is gone finds nothing and the
//! event is dropped, where a freed pointer would be read. Handles are never
//! 0 (a listener's "none") and never reused, so a stale one cannot reach a
//! later holder.
//!
//! Main thread only, like every view and listener: the holders are `Rc`
//! closures. Un-gated so its tests run on the host.

use std::any::Any;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

/// What a Kotlin listener holds: a `jlong`.
pub(crate) type Handle = i64;

#[derive(Default)]
struct Registry {
    last: Handle,
    holders: HashMap<Handle, Entry>,
    /// Each view's holders.
    owned: HashMap<usize, Vec<Handle>>,
}

struct Entry {
    /// The view that owns it, once owned.
    view: Option<usize>,
    /// The handler it is for, when its view can be given a new one in its
    /// place ([`register_named`]).
    name: Option<&'static str>,
    holder: Rc<dyn Any>,
}

thread_local! {
    static REGISTRY: RefCell<Registry> = RefCell::new(Registry::default());
}

/// Keep `holder` until [`release`], or until its view's release once
/// [`own`]ed.
pub(crate) fn register<T: 'static>(holder: T) -> Handle {
    REGISTRY.with(|r| {
        let mut r = r.borrow_mut();
        r.last += 1;
        let handle = r.last;
        r.holders.insert(handle, Entry { view: None, name: None, holder: Rc::new(holder) });
        handle
    })
}

/// Free `handle`'s holder with `view` (its `node_key`).
pub(crate) fn own(view: usize, handle: Handle) {
    REGISTRY.with(|r| {
        let mut r = r.borrow_mut();
        let Some(entry) = r.holders.get_mut(&handle) else { return };
        entry.view = Some(view);
        r.owned.entry(view).or_default().push(handle);
    })
}

/// [`register`] a holder for a view that exists, and [`own`] it.
pub(crate) fn register_for<T: 'static>(view: usize, holder: T) -> Handle {
    let handle = register(holder);
    own(view, handle);
    handle
}

/// [`register_for`] the holder of `view`'s `name` handler, freeing the one
/// it replaces: a view takes a new touch handler or link handler in place
/// of the last.
pub(crate) fn register_named<T: 'static>(view: usize, name: &'static str, holder: T) -> Handle {
    let replaced = REGISTRY.with(|r| {
        let r = r.borrow();
        r.owned.get(&view).and_then(|handles| {
            handles.iter().copied().find(|h| r.holders.get(h).is_some_and(|e| e.name == Some(name)))
        })
    });
    if let Some(old) = replaced {
        release(old);
    }
    let handle = register_for(view, holder);
    REGISTRY.with(|r| {
        if let Some(entry) = r.borrow_mut().holders.get_mut(&handle) {
            entry.name = Some(name);
        }
    });
    handle
}

/// `handle`'s holder, while it is kept and is a `T`. An `Rc`, so a caller
/// keeps it through a callback that releases it.
pub(crate) fn get<T: 'static>(handle: Handle) -> Option<Rc<T>> {
    let holder = REGISTRY.with(|r| r.borrow().holders.get(&handle).map(|e| e.holder.clone()))?;
    holder.downcast().ok()
}

/// Free `handle`'s holder now.
pub(crate) fn release(handle: Handle) {
    let freed = REGISTRY.with(|r| {
        let mut r = r.borrow_mut();
        let freed = r.holders.remove(&handle);
        if let Some(view) = freed.as_ref().and_then(|e| e.view) {
            if let Some(handles) = r.owned.get_mut(&view) {
                handles.retain(|&h| h != handle);
            }
        }
        freed
    });
    // Dropped after the borrow: a holder's closures may reach back in.
    drop(freed);
}

/// Free every holder `view` owns. How many it owned.
pub(crate) fn release_view(view: usize) -> usize {
    let freed: Vec<_> = REGISTRY.with(|r| {
        let mut r = r.borrow_mut();
        let handles = r.owned.remove(&view).unwrap_or_default();
        handles.iter().filter_map(|h| r.holders.remove(h)).collect()
    });
    // Dropped after the borrow, as in `release`.
    freed.len()
}

/// Holders kept, for leak checks.
#[cfg(test)]
pub(crate) fn live() -> usize {
    REGISTRY.with(|r| r.borrow().holders.len())
}

/// Holders made for a view that has no key yet: a primitive makes its
/// listeners before the global reference that names the view. [`own`](Self::own)
/// hands them all to the view; dropped unowned, they are freed.
#[derive(Default)]
pub(crate) struct Pending(Vec<Handle>);

impl Pending {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn register<T: 'static>(&mut self, holder: T) -> Handle {
        let handle = register(holder);
        self.0.push(handle);
        handle
    }

    pub(crate) fn own(mut self, view: usize) {
        for handle in std::mem::take(&mut self.0) {
            own(view, handle);
        }
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        for handle in std::mem::take(&mut self.0) {
            release(handle);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    /// Counts its live copies.
    struct Tracked(Rc<Cell<usize>>);

    impl Tracked {
        fn new(count: &Rc<Cell<usize>>) -> Self {
            count.set(count.get() + 1);
            Tracked(count.clone())
        }
    }

    impl Drop for Tracked {
        fn drop(&mut self) {
            self.0.set(self.0.get() - 1);
        }
    }

    /// A list row's views each made holders on every bind, and nothing
    /// freed them: scrolling grew them without bound.
    #[test]
    fn regression_binding_and_recycling_rows_keeps_holders_flat() {
        let count = Rc::new(Cell::new(0));
        let before = live();
        for bind in 0..500usize {
            // A fresh row: its button and its touch target.
            let (button, target) = (10_000 + bind * 2, 10_001 + bind * 2);
            let mut pending = Pending::new();
            pending.register(Tracked::new(&count));
            pending.own(button);
            register_for(target, Tracked::new(&count));
            // Recycled: the scene releases the row's views.
            assert_eq!(release_view(button), 1);
            assert_eq!(release_view(target), 1);
        }
        assert_eq!(count.get(), 0, "every holder was freed");
        assert_eq!(live(), before);
    }

    #[test]
    fn a_released_holder_is_gone_to_its_handle() {
        let handle = register_for(1, 7u32);
        assert_eq!(get::<u32>(handle).as_deref(), Some(&7));
        release_view(1);
        assert!(get::<u32>(handle).is_none(), "a late event finds nothing");
    }

    #[test]
    fn handles_are_never_zero_or_reused() {
        let a = register(1u8);
        release(a);
        let b = register(2u8);
        assert!(a != 0 && b != 0 && a != b);
        assert!(get::<u8>(a).is_none());
        release(b);
    }

    #[test]
    fn a_handle_of_another_kind_finds_nothing() {
        let handle = register(1u8);
        assert!(get::<u32>(handle).is_none());
        release(handle);
    }

    #[test]
    fn pending_holders_left_unowned_are_freed() {
        let count = Rc::new(Cell::new(0));
        {
            let mut pending = Pending::new();
            pending.register(Tracked::new(&count));
            pending.register(Tracked::new(&count));
        }
        assert_eq!(count.get(), 0);
    }

    #[test]
    fn releasing_one_holder_leaves_its_views_others() {
        let a = register_for(2, 1u8);
        let b = register_for(2, 2u8);
        release(a);
        assert!(get::<u8>(a).is_none());
        assert_eq!(get::<u8>(b).as_deref(), Some(&2));
        assert_eq!(release_view(2), 1, "the view no longer owns the released one");
    }

    /// A caller holds the holder through a callback that frees it.
    #[test]
    fn a_holder_outlives_its_release_while_held() {
        let handle = register_for(3, String::from("on_click"));
        let held = get::<String>(handle).unwrap();
        release_view(3);
        assert_eq!(*held, "on_click");
    }

    #[test]
    fn a_new_named_handler_frees_the_one_it_replaces() {
        let count = Rc::new(Cell::new(0));
        let first = register_named(6, "touch", Tracked::new(&count));
        let second = register_named(6, "touch", Tracked::new(&count));
        assert_eq!(count.get(), 1, "the replaced holder was freed");
        assert!(get::<Tracked>(first).is_none());
        assert!(get::<Tracked>(second).is_some());
        let link = register_named(6, "link", Tracked::new(&count));
        assert_eq!(count.get(), 2, "another handler is kept beside it");
        assert_eq!(release_view(6), 2);
        assert!(get::<Tracked>(link).is_none());
        assert_eq!(count.get(), 0);
    }

    /// Freeing a holder runs its drops outside the registry, so one that
    /// frees another handle does not find the registry borrowed.
    #[test]
    fn a_holder_that_frees_another_on_drop() {
        struct FreesOnDrop(Handle);
        impl Drop for FreesOnDrop {
            fn drop(&mut self) {
                release(self.0);
            }
        }
        let inner = register(5u8);
        register_for(4, FreesOnDrop(inner));
        release_view(4);
        assert!(get::<u8>(inner).is_none());
    }
}
