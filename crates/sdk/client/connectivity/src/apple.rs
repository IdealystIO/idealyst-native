//! iOS / macOS / tvOS reachability via **`NWPathMonitor`** (the Network
//! framework).
//!
//! Exercised by the macOS unit tests (`cargo test -p connectivity`) and on
//! the iOS Simulator; not yet on a device.
//!
//! ## Why the C API, not an Obj-C class
//!
//! `NWPathMonitor` is the Swift name for the C type `nw_path_monitor_t`; there
//! is no Obj-C class to `msg_send` to. The Network framework is a C API of
//! ARC-managed `nw_object`s, so we bind the `nw_path_monitor_*` /
//! `nw_path_*` C functions directly and manage retain/release explicitly.
//!
//! ## `current()` — a synchronous snapshot from an async monitor
//!
//! `NWPathMonitor` has no synchronous "current path" getter; the path is
//! delivered through the update handler after `start(queue:)`. To answer
//! [`current`] cheaply and synchronously we spin up a short-lived monitor on a
//! dedicated serial queue, block on a semaphore until the first path arrives
//! (the handler fires once immediately with the current path), snapshot it,
//! then cancel. This is the documented idiom for a one-shot read and is
//! bounded by the framework delivering the initial path promptly.
//!
//! ## `watch()` — the monitor lives inside the subscription
//!
//! For [`watch`] we keep the monitor running. Its update handler runs on the
//! monitor's queue, a dispatch worker thread, so it only hands each path to
//! the main thread (see [`watch`]). The retained monitor and queue live
//! inside [`Subscription`]; its `Drop` calls `nw_path_monitor_cancel` and
//! releases them, so the OS stops delivering and the handler is freed
//! exactly when the caller drops the guard. No `mem::forget`.

#![allow(non_camel_case_types)]

use std::ffi::c_void;
use std::os::raw::c_int;
use std::ptr::NonNull;
use std::sync::{Arc, Mutex};

use block2::RcBlock;

use crate::{Connectivity, Transport, WatchCallback};

// Opaque `nw_object` handles (all ARC-managed; we retain/release explicitly).
type nw_path_monitor_t = *mut c_void;
type nw_path_t = *mut c_void;
type dispatch_queue_t = *mut c_void;
type dispatch_semaphore_t = *mut c_void;

// `nw_path_status_t` (network/path.h).
const NW_PATH_STATUS_SATISFIED: c_int = 1;

// `nw_interface_type_t` (network/interface.h).
const NW_INTERFACE_TYPE_OTHER: c_int = 0;
const NW_INTERFACE_TYPE_WIFI: c_int = 1;
const NW_INTERFACE_TYPE_CELLULAR: c_int = 2;
const NW_INTERFACE_TYPE_WIRED: c_int = 3;
// (4 = loopback — treated as Other.)

// QOS class for the dispatch queue (dispatch/queue.h). UTILITY is fine for a
// background monitor.
const QOS_CLASS_UTILITY: usize = 0x11;

#[link(name = "Network", kind = "framework")]
extern "C" {
    fn nw_path_monitor_create() -> nw_path_monitor_t;
    fn nw_path_monitor_set_queue(monitor: nw_path_monitor_t, queue: dispatch_queue_t);
    fn nw_path_monitor_set_update_handler(
        monitor: nw_path_monitor_t,
        // nw_path_monitor_update_handler_t = void(^)(nw_path_t)
        handler: *const block2::Block<dyn Fn(nw_path_t)>,
    );
    fn nw_path_monitor_start(monitor: nw_path_monitor_t);
    fn nw_path_monitor_cancel(monitor: nw_path_monitor_t);

    fn nw_path_get_status(path: nw_path_t) -> c_int;
    fn nw_path_uses_interface_type(path: nw_path_t, interface_type: c_int) -> bool;
}

// libdispatch (libSystem — always linked).
extern "C" {
    fn dispatch_queue_attr_make_with_qos_class(
        attr: *const c_void,
        qos_class: usize,
        relative_priority: c_int,
    ) -> *const c_void;
    fn dispatch_queue_create(label: *const i8, attr: *const c_void) -> dispatch_queue_t;
    fn dispatch_semaphore_create(value: isize) -> dispatch_semaphore_t;
    fn dispatch_semaphore_signal(sema: dispatch_semaphore_t) -> isize;
    fn dispatch_semaphore_wait(sema: dispatch_semaphore_t, timeout: u64) -> isize;
    fn dispatch_release(object: *mut c_void);
}

// `nw_object` release. `nw_path_monitor_create` returns an object with a +1
// retain count we own, so we never re-retain — we just `nw_release` it once
// when the subscription drops, balancing the create.
extern "C" {
    fn nw_release(obj: *mut c_void);
}

// `dispatch_time_t` forever.
const DISPATCH_TIME_FOREVER: u64 = u64::MAX;

/// Map an `nw_path_t` to a [`Connectivity`] snapshot. Online iff the path
/// status is `satisfied`; the transport is the first matching interface type,
/// preferring wifi → cellular → wired before [`Transport::Other`].
fn path_to_connectivity(path: nw_path_t) -> Connectivity {
    if path.is_null() {
        return Connectivity::OFFLINE;
    }
    let satisfied = unsafe { nw_path_get_status(path) } == NW_PATH_STATUS_SATISFIED;
    if !satisfied {
        return Connectivity::OFFLINE;
    }
    let transport = unsafe {
        if nw_path_uses_interface_type(path, NW_INTERFACE_TYPE_WIFI) {
            Transport::Wifi
        } else if nw_path_uses_interface_type(path, NW_INTERFACE_TYPE_CELLULAR) {
            Transport::Cellular
        } else if nw_path_uses_interface_type(path, NW_INTERFACE_TYPE_WIRED) {
            Transport::Ethernet
        } else {
            // Connected over loopback / VPN / an interface type we don't
            // categorize — still online.
            let _ = NW_INTERFACE_TYPE_OTHER;
            Transport::Other
        }
    };
    Connectivity {
        online: true,
        transport,
    }
}

/// Build a serial dispatch queue for a monitor. Returns null on failure
/// (callers tolerate a null queue by skipping `set_queue`, leaving the
/// monitor inert rather than crashing).
fn make_queue(label: &[u8]) -> dispatch_queue_t {
    unsafe {
        let attr = dispatch_queue_attr_make_with_qos_class(
            std::ptr::null(),
            QOS_CLASS_UTILITY,
            0,
        );
        dispatch_queue_create(label.as_ptr() as *const i8, attr)
    }
}

/// Synchronous snapshot: a one-shot monitor blocked on the first path.
///
/// See the module docs for why this is the idiom. Bounded by the OS
/// delivering the initial path; if anything is null (allocation failure) we
/// fall back to the SDK's best-effort `ASSUME_ONLINE`.
pub(crate) fn current() -> Connectivity {
    unsafe {
        let monitor = nw_path_monitor_create();
        if monitor.is_null() {
            return Connectivity::ASSUME_ONLINE;
        }
        let queue = make_queue(b"com.idealyst.connectivity.snapshot\0");
        let sema = dispatch_semaphore_create(0);
        if queue.is_null() || sema.is_null() {
            nw_release(monitor);
            if !queue.is_null() {
                dispatch_release(queue);
            }
            if !sema.is_null() {
                dispatch_release(sema);
            }
            return Connectivity::ASSUME_ONLINE;
        }

        // Result slot the (single) update fills before signalling.
        let slot: Arc<Mutex<Option<Connectivity>>> = Arc::new(Mutex::new(None));
        let slot_in = slot.clone();
        let sema_ptr = sema as usize; // move a Copy across the block boundary

        let handler = RcBlock::new(move |path: nw_path_t| {
            // FFI boundary: never unwind into libdispatch.
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let conn = path_to_connectivity(path);
                *slot_in.lock().unwrap() = Some(conn);
                dispatch_semaphore_signal(sema_ptr as dispatch_semaphore_t);
            }));
        });

        // `RcBlock` derefs to `&Block<F>`; the C API wants the block pointer.
        nw_path_monitor_set_update_handler(monitor, &*handler as *const _);
        nw_path_monitor_set_queue(monitor, queue);
        nw_path_monitor_start(monitor);

        // The handler fires once immediately with the current path.
        dispatch_semaphore_wait(sema, DISPATCH_TIME_FOREVER);
        nw_path_monitor_cancel(monitor);

        let result = slot.lock().unwrap().take();

        nw_release(monitor);
        dispatch_release(queue);
        dispatch_release(sema);

        result.unwrap_or(Connectivity::ASSUME_ONLINE)
    }
}

/// Start a long-lived monitor whose every path change reaches `callback`.
///
/// The monitor reports on its own serial queue, a dispatch worker thread.
/// The callback's documented use writes a signal, which panics there
/// (`dead-world-read`: the world lives on the main thread). So with a host
/// executor installed (every Apple host installs one at boot), the update
/// handler only sends the snapshot to a task on the main thread, which runs
/// the callback and is followed by a flush (`ui_thread.rs`). A bare process
/// with no executor (a test, a CLI tool) gets the callback on the queue.
///
/// Either way only changes are delivered: the monitor reports the current
/// path once when it starts, and [`crate::watch`] does not call back with
/// the current state.
pub(crate) fn watch(callback: WatchCallback) -> Subscription {
    let deliver: Box<dyn Fn(Connectivity)> = if runtime_core::driver::async_executor_installed() {
        let tx = crate::ui_thread::ui_thread_sink(callback, None);
        Box::new(move |net| {
            let _ = tx.try_send(net);
        })
    } else {
        // The monitor's queue is serial, so the cell is never entered twice.
        let last = std::cell::Cell::new(None::<Connectivity>);
        Box::new(move |net| {
            if last.replace(Some(net)).is_some_and(|prev| prev != net) {
                callback(net);
            }
        })
    };
    #[cfg(test)]
    let updates = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    #[cfg(test)]
    let updates_in = updates.clone();
    unsafe {
        let monitor = nw_path_monitor_create();
        if monitor.is_null() {
            // Inert subscription: nothing to cancel.
            return Subscription {
                monitor: None,
                queue: None,
                #[cfg(test)]
                updates,
            };
        }
        let queue = make_queue(b"com.idealyst.connectivity.watch\0");

        let handler = RcBlock::new(move |path: nw_path_t| {
            // FFI boundary: catch + swallow; the monitor stays live.
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                deliver(path_to_connectivity(path));
            }));
            #[cfg(test)]
            updates_in.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        });

        nw_path_monitor_set_update_handler(monitor, &*handler as *const _);
        if !queue.is_null() {
            nw_path_monitor_set_queue(monitor, queue);
            nw_path_monitor_start(monitor);
        }

        // `set_update_handler` copies the block, so the monitor owns
        // `deliver` (and through it the callback or the channel sender)
        // until it is cancelled and released; our handle can go. Releasing
        // the monitor drops the sender, which ends the main-thread task.
        drop(handler);

        Subscription {
            monitor: NonNull::new(monitor),
            queue: NonNull::new(queue),
            #[cfg(test)]
            updates,
        }
    }
}

/// Apple subscription: holds the running monitor and its queue. `Drop`
/// cancels the monitor (the OS stops delivering) and releases the retained
/// handles. Cancelling before releasing is required so no in-flight update
/// touches freed state.
pub(crate) struct Subscription {
    monitor: Option<NonNull<c_void>>,
    queue: Option<NonNull<c_void>>,
    /// Path updates the handler has finished handling.
    #[cfg(test)]
    updates: Arc<std::sync::atomic::AtomicUsize>,
}

impl Drop for Subscription {
    fn drop(&mut self) {
        unsafe {
            if let Some(m) = self.monitor {
                nw_path_monitor_cancel(m.as_ptr());
                nw_release(m.as_ptr());
            }
            if let Some(q) = self.queue {
                dispatch_release(q.as_ptr());
            }
        }
    }
}

// The monitor + queue handles are only ever touched from `Drop` (and the OS's
// own serial queue, which we cancel first).

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::Ordering;
    use std::time::{Duration, Instant};

    /// The update handler ran the author's callback on the monitor's
    /// dispatch queue. The callback reads and writes signals, which panic off
    /// the main thread (`dead-world-read`, seen at launch in sdk-gallery on
    /// the iOS GPU shell: the monitor reports the current path as soon as it
    /// starts). Now nothing runs on the queue: the start report seeds the
    /// state without a callback, and changes reach the executor's thread.
    #[test]
    fn regression_watch_never_calls_back_on_the_monitor_queue() {
        crate::ui_thread::test_executor::install();
        let seen: Arc<Mutex<Vec<std::thread::ThreadId>>> = Arc::default();
        let s = seen.clone();
        let sub = watch(Box::new(move |_| s.lock().unwrap().push(std::thread::current().id())));
        assert!(sub.monitor.is_some(), "NWPathMonitor created");

        let deadline = Instant::now() + Duration::from_secs(10);
        while sub.updates.load(Ordering::SeqCst) == 0 {
            assert!(Instant::now() < deadline, "the monitor reports the current path on start");
            std::thread::sleep(Duration::from_millis(10));
        }
        crate::ui_thread::test_executor::poll_all();
        assert_eq!(
            *seen.lock().unwrap(),
            [],
            "the start report is not a change, and no callback runs on the monitor's queue"
        );
        drop(sub);
    }
}
