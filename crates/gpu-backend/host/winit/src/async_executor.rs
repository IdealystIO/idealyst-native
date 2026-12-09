//! Cooperative main-thread async executor for the winit GPU host.
//!
//! Without an installed executor `runtime_shared::driver::spawn_detached`
//! falls back to `pollster::block_on`: it drives the future to completion
//! ON THE CALLING THREAD, the winit main thread. A slow request stalls the
//! window until it returns; a future that never completes (a socket's
//! receive loop) owns the main thread for good, and the window stops
//! drawing and answering.
//!
//! This executor polls each spawned future only up to its next `.await`
//! and returns. Its waker may fire from any thread (a socket's reader
//! thread): it posts [`AppEvent::Poll`] through the event loop's proxy, so
//! every continuation, the code that writes signals, runs on the main
//! thread in `user_event`, which is what the reactive world requires.
//!
//! The same design as the GTK host's executor (GLib's main context), the
//! Apple one (libdispatch's main queue), Android's (the main looper) and
//! Win32's (the message pump); here the event loop is winit's.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Wake, Waker};
use std::thread::{self, ThreadId};

use runtime_shared::driver::AsyncExecutor;
use winit::event_loop::EventLoopProxy;

use crate::app::AppEvent;

type Task = Pin<Box<dyn Future<Output = ()> + 'static>>;

/// Schedules `poll_task(id)` on the main thread; callable from any thread.
type Post = Arc<dyn Fn(u64) + Send + Sync>;

thread_local! {
    /// Pending futures by id. Main thread only: `spawn` and `poll_task`
    /// both run there, so the `!Send` futures never cross a thread;
    /// wakers carry only the id.
    static TASKS: RefCell<HashMap<u64, Task>> = RefCell::new(HashMap::new());
    static NEXT_ID: Cell<u64> = const { Cell::new(0) };
}

/// Register the executor (first install wins). Called from
/// [`crate::scheduler::install`] on the main thread, before the event loop
/// runs and the app mounts.
pub(crate) fn install(proxy: EventLoopProxy<AppEvent>) {
    let proxy = Mutex::new(proxy);
    let post: Post = Arc::new(move |id| {
        // A send fails only once the event loop has exited; the task
        // then has nowhere left to run.
        let _ = proxy.lock().unwrap().send_event(AppEvent::Poll(id));
    });
    runtime_shared::driver::install_async_executor(Box::new(WinitAsyncExecutor::new(post)));
}

struct WinitAsyncExecutor {
    /// The thread that owns the task table: the one that installed us.
    main: ThreadId,
    post: Post,
}

impl WinitAsyncExecutor {
    fn new(post: Post) -> Self {
        Self { main: thread::current().id(), post }
    }
}

impl AsyncExecutor for WinitAsyncExecutor {
    /// Polls once now, so the future runs up to its first `.await` before
    /// `spawn` returns, but never to completion.
    fn spawn(&self, future: Task) {
        // The task table is the main thread's; a future spawned on any
        // other thread would be registered where no re-poll ever looks,
        // and lost. Off the main thread, keep the framework's blocking
        // fallback.
        if thread::current().id() != self.main {
            pollster::block_on(future);
            return;
        }
        let id = NEXT_ID.with(|n| {
            let v = n.get();
            n.set(v.wrapping_add(1));
            v
        });
        TASKS.with(|t| t.borrow_mut().insert(id, future));
        poll_task(id, &self.post);
    }
}

/// Poll the task with `id` (the `user_event` handler's [`AppEvent::Poll`]
/// arm): take it out, poll with a re-scheduling waker, reinsert if still
/// pending.
pub(crate) fn poll(id: u64) {
    let Some(post) = POST.with(|p| p.borrow().clone()) else {
        return;
    };
    poll_task(id, &post);
}

thread_local! {
    /// The installed executor's post function, for [`poll`]; set on the
    /// first `poll_task`.
    static POST: RefCell<Option<Post>> = const { RefCell::new(None) };
}

fn poll_task(id: u64, post: &Post) {
    POST.with(|p| {
        if p.borrow().is_none() {
            *p.borrow_mut() = Some(post.clone());
        }
    });
    // Taken OUT while polling, so a poll that spawns, or a wake that
    // lands while this one runs, never double-borrows the table or polls
    // the same future twice; a re-poll for an absent id is a no-op.
    let Some(mut fut) = TASKS.with(|t| t.borrow_mut().remove(&id)) else {
        return;
    };
    let waker = Waker::from(Arc::new(TaskWaker { id, post: post.clone() }));
    let mut cx = Context::from_waker(&waker);
    if fut.as_mut().poll(&mut cx).is_pending() {
        TASKS.with(|t| t.borrow_mut().insert(id, fut));
    }
    // Each poll ran author code up to its next `.await` (a server-call or
    // socket continuation that sets signals). Fire the post-dispatch hook
    // to commit the staged writes, as the other hosts' executors do per
    // poll.
    render_wgpu::dispatch_hook::fire_dispatch_hook();
}

/// Waker carrying only the task id; `wake` may fire from any thread. It
/// always defers through `post`: polling inline would re-enter
/// `poll_task` while the task's slot is empty, and the wake would be lost.
struct TaskWaker {
    id: u64,
    post: Post,
}

impl Wake for TaskWaker {
    fn wake(self: Arc<Self>) {
        (self.post)(self.id);
    }
    fn wake_by_ref(self: &Arc<Self>) {
        (self.post)(self.id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::rc::Rc;
    use std::sync::mpsc;
    use std::time::Duration;

    /// A future that waits for a value sent from another thread.
    struct Recv {
        rx: Arc<Mutex<Option<u32>>>,
        waker: Arc<Mutex<Option<Waker>>>,
    }
    impl Future for Recv {
        type Output = u32;
        fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> std::task::Poll<u32> {
            if let Some(v) = self.rx.lock().unwrap().take() {
                return std::task::Poll::Ready(v);
            }
            *self.waker.lock().unwrap() = Some(cx.waker().clone());
            std::task::Poll::Pending
        }
    }

    /// Bug (#927): host-winit installed no executor, so `spawn_detached`
    /// fell back to `pollster::block_on` on the main thread, and a future
    /// that never ends (a socket receive loop) froze the window for good.
    /// `spawn` must return at the future's first `.await`; a wake from
    /// another thread posts a re-poll, which runs the rest on this thread.
    #[test]
    fn regression_spawn_blocked_the_main_thread_until_done() {
        let (posted_tx, posted) = mpsc::channel::<u64>();
        let posted_tx = Mutex::new(posted_tx);
        let post: Post = Arc::new(move |id| posted_tx.lock().unwrap().send(id).unwrap());
        let executor = WinitAsyncExecutor::new(post);

        let slot = Arc::new(Mutex::new(None));
        let waker = Arc::new(Mutex::new(None));
        let got = Rc::new(Cell::new(None));
        let fut = Recv { rx: slot.clone(), waker: waker.clone() };
        let g = got.clone();
        // Returns although nothing has been sent: the old fallback would
        // block here forever.
        executor.spawn(Box::pin(async move { g.set(Some(fut.await)) }));
        assert_eq!(got.get(), None, "the future waits at its .await");

        let (s, w) = (slot.clone(), waker.clone());
        thread::spawn(move || {
            *s.lock().unwrap() = Some(7);
            w.lock().unwrap().take().expect("polled once").wake();
        })
        .join()
        .unwrap();
        assert_eq!(got.get(), None, "a wake never polls on the waking thread");

        let id = posted.recv_timeout(Duration::from_secs(1)).expect("the wake posted a re-poll");
        poll(id);
        assert_eq!(got.get(), Some(7), "the re-poll finishes the task on the main thread");
    }
}
