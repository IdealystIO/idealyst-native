//! Handing the GPU device from the thread that requests it to the main
//! thread that draws with it.
//!
//! A cold `request_adapter` takes seconds on a loaded machine (the iOS
//! Simulator's Metal runs through the Mac's GPU: 2.8–14 s measured). A
//! phone shell that asked for it inside a layout or surface callback held
//! the main thread for all of it, so the app could not mount, take input
//! or answer the system. The shells ask on a worker thread instead and
//! mount at once; only the first pixels wait for the device.
//!
//! [`request`] makes the two ends: the shell keeps the [`Pending`] end
//! and polls it at the start of each frame; the worker sends the device
//! (or the reason there is none) through the [`Deliver`] end and then
//! wakes the frame loop. A shell torn down before the device arrives
//! drops its `Pending`, and the late delivery is refused: the device is
//! dropped on the worker thread, never adopted by a shell that is gone.
//! Rotation and backgrounding need nothing here: the shell keeps its
//! viewport and visibility current while it waits, and sizes the surface
//! from them when the device arrives.

use std::sync::{Arc, Mutex, Weak};

/// The two ends of one device request.
pub fn request<T>() -> (Pending<T>, Deliver<T>) {
    let slot = Arc::new(Mutex::new(None));
    let deliver = Deliver { slot: Arc::downgrade(&slot) };
    (Pending { slot }, deliver)
}

/// The shell's end: where the device turns up.
#[derive(Debug)]
pub struct Pending<T> {
    slot: Arc<Mutex<Option<T>>>,
}

impl<T> Pending<T> {
    /// The device, once, if it has arrived.
    pub fn take(&self) -> Option<T> {
        self.slot.lock().unwrap_or_else(|e| e.into_inner()).take()
    }
}

/// The worker's end.
#[derive(Debug)]
pub struct Deliver<T> {
    slot: Weak<Mutex<Option<T>>>,
}

impl<T> Deliver<T> {
    /// Hand over `value`. False, with `value` dropped here, when the
    /// shell that asked is gone; the worker then has nothing to wake.
    pub fn send(self, value: T) -> bool {
        let Some(slot) = self.slot.upgrade() else { return false };
        *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(value);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn nothing_until_the_device_arrives_then_once() {
        let (pending, deliver) = request::<u32>();
        assert_eq!(pending.take(), None, "frames before the device draw nothing");
        assert!(deliver.send(7));
        assert_eq!(pending.take(), Some(7));
        assert_eq!(pending.take(), None, "adopted once");
    }

    /// Bug (#940): the device was requested on the main thread, inside
    /// the first layout, and a cold adapter request held it for up to
    /// 19 s. The request now runs on its own thread while the main
    /// thread keeps going, and the device crosses back once it is ready.
    #[test]
    fn regression_the_device_arrives_from_another_thread() {
        let (pending, deliver) = request::<String>();
        let worker = std::thread::spawn(move || deliver.send("device".to_string()));
        assert!(worker.join().unwrap());
        assert_eq!(pending.take().as_deref(), Some("device"));
    }

    struct Counted(Arc<AtomicUsize>);
    impl Drop for Counted {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    /// Teardown before the device arrives: the late delivery is refused
    /// and the device is dropped on the worker's side.
    #[test]
    fn a_device_for_a_shell_that_is_gone_is_dropped() {
        let drops = Arc::new(AtomicUsize::new(0));
        let (pending, deliver) = request::<Counted>();
        drop(pending);
        assert!(!deliver.send(Counted(drops.clone())));
        assert_eq!(drops.load(Ordering::SeqCst), 1);
    }

    /// The shell going away after the device arrived but before a frame
    /// took it still drops the device, with the shell.
    #[test]
    fn an_unadopted_device_goes_with_the_shell() {
        let drops = Arc::new(AtomicUsize::new(0));
        let (pending, deliver) = request::<Counted>();
        assert!(deliver.send(Counted(drops.clone())));
        assert_eq!(drops.load(Ordering::SeqCst), 0);
        drop(pending);
        assert_eq!(drops.load(Ordering::SeqCst), 1);
    }
}
