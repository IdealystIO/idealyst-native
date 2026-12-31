//! Each block handed to `dispatch_async` on the main queue is freed once
//! it has run: a microtask (`schedule_microtask`) and an async-executor
//! wake leave nothing behind.
//!
//! libdispatch takes its own reference to a queued block and drops it after
//! the block runs. A dispatcher that also keeps its own reference (with
//! `mem::forget`) leaks the heap block and what it captures on every call,
//! and on macOS and iOS that path runs once a frame while anything animates.
//! The test counts live malloc blocks across all zones, runs a few thousand
//! dispatches through the main run loop, and checks the count comes back.
//! Rust's allocator and `_Block_copy` both allocate with malloc, so both
//! the block and the captured state are counted.
//!
//! Run: `cargo test -p backend-apple-core --test main_queue_blocks`, and with
//! `--features async-driver` for the executor half.

use std::cell::Cell;
use std::ffi::c_void;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// Dispatches per round. A leak shows as at least one block per dispatch.
const ROUND: u32 = 2_000;
/// Blocks a round may leave live without counting as a leak: the run loop
/// and libdispatch keep small caches whose size moves a little.
const SLACK: i64 = (ROUND / 10) as i64;

#[repr(C)]
#[derive(Default)]
struct MallocStatistics {
    blocks_in_use: u32,
    size_in_use: usize,
    max_size_in_use: usize,
    size_allocated: usize,
}

extern "C" {
    fn malloc_zone_statistics(zone: *mut c_void, stats: *mut MallocStatistics);
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    static kCFRunLoopDefaultMode: *const c_void;
    fn CFRunLoopRunInMode(mode: *const c_void, seconds: f64, return_after_source_handled: u8) -> i32;
}

/// Live malloc blocks, summed over every zone (`zone = NULL`).
fn live_blocks() -> i64 {
    let mut stats = MallocStatistics::default();
    // SAFETY: `stats` is a valid out-parameter of the documented layout.
    unsafe { malloc_zone_statistics(std::ptr::null_mut(), &mut stats) };
    i64::from(stats.blocks_in_use)
}

/// Run the main run loop, which drains the main dispatch queue, until
/// `done`.
fn run_main_queue_until(done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < deadline, "the main queue did not run the dispatched blocks");
        // SAFETY: called on the main thread (no harness), with the run
        // loop's own mode constant.
        unsafe { CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.01, 0) };
    }
}

/// `n` microtasks, run to the end.
fn microtasks(n: u32) {
    let ran = Rc::new(Cell::new(0u32));
    for _ in 0..n {
        let ran = ran.clone();
        runtime_shared::scheduling::schedule_microtask(move || ran.set(ran.get() + 1));
    }
    run_main_queue_until(|| ran.get() == n);
}

/// One spawned future that wakes itself `n` times, run to the end. Each
/// wake dispatches a poll to the main queue.
#[cfg(feature = "async-driver")]
fn executor_wakes(n: u32) {
    use std::future::Future;
    use std::pin::Pin;
    use std::task::{Context, Poll};

    struct WakeSelf {
        left: u32,
        done: Rc<Cell<bool>>,
    }
    impl Future for WakeSelf {
        type Output = ();
        fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
            if self.left == 0 {
                self.done.set(true);
                return Poll::Ready(());
            }
            self.left -= 1;
            cx.waker().wake_by_ref();
            Poll::Pending
        }
    }
    let done = Rc::new(Cell::new(false));
    runtime_shared::driver::spawn_detached(WakeSelf { left: n, done: done.clone() });
    run_main_queue_until(|| done.get());
}

/// What `round` leaves live, after a first round has filled the caches.
fn left_live(round: impl Fn(u32)) -> i64 {
    round(ROUND / 10);
    let before = live_blocks();
    round(ROUND);
    live_blocks() - before
}

pub fn run() {
    backend_apple_core::scheduler::install_scheduler();

    // Both halves are measured before either is checked, so a failure
    // reports every leak at once.
    let mut leaks = Vec::new();
    let left = left_live(microtasks);
    println!("main_queue_blocks: {ROUND} microtasks left {left} blocks live");
    if left >= SLACK {
        leaks.push(format!(
            "regression_main_queue_microtask_leaks_its_block: {ROUND} microtasks ran and left {left} malloc blocks live"
        ));
    }

    #[cfg(feature = "async-driver")]
    {
        let left = left_live(executor_wakes);
        println!("main_queue_blocks: {ROUND} executor wakes left {left} blocks live");
        if left >= SLACK {
            leaks.push(format!(
                "regression_executor_wake_leaks_its_block: {ROUND} wakes ran and left {left} malloc blocks live"
            ));
        }
    }
    #[cfg(not(feature = "async-driver"))]
    println!("main_queue_blocks: executor half needs --features async-driver — skipped");

    assert!(leaks.is_empty(), "{}", leaks.join("\n"));
    println!("main_queue_blocks: ok");
}
