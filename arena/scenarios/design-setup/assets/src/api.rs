//! The workspace setup backend, as a stand-in: every call answers after a
//! short delay, the way a real request would. Declare it with `mod api;`
//! and call it; don't edit it.
//!
//! - The addresses `acme` and `idealyst` are taken.
//! - `create_workspace` fails the first time it is called and succeeds
//!   the next.

use std::cell::{Cell, RefCell};
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};

/// How long each call takes, in milliseconds.
pub const LATENCY_MS: i32 = 1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Plan {
    Free,
    Team,
}

/// Everything the setup collects.
#[derive(Clone, Debug, PartialEq)]
pub struct Setup {
    pub name: String,
    pub address: String,
    pub teammates: Vec<String>,
    pub plan: Plan,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ApiError {
    pub message: String,
}

thread_local! {
    static CREATES: Cell<u32> = const { Cell::new(0) };
}

/// Whether `address` is free to use, after [`LATENCY_MS`].
pub async fn check_address(address: String) -> Result<bool, ApiError> {
    after(LATENCY_MS).await;
    Ok(!matches!(address.as_str(), "acme" | "idealyst"))
}

/// Create the workspace, after [`LATENCY_MS`]. Fails on the first call.
pub async fn create_workspace(setup: Setup) -> Result<String, ApiError> {
    after(LATENCY_MS).await;
    let n = CREATES.with(|c| {
        c.set(c.get() + 1);
        c.get()
    });
    if n == 1 {
        Err(ApiError { message: "The workspace service didn't answer.".to_string() })
    } else {
        Ok(setup.address)
    }
}

/// A future that is ready `ms` milliseconds after it is first polled.
fn after(ms: i32) -> impl Future<Output = ()> {
    struct After {
        ms: i32,
        state: Option<Rc<RefCell<(bool, Option<Waker>)>>>,
    }
    impl Future for After {
        type Output = ();
        fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
            let ms = self.ms;
            let state = self.state.get_or_insert_with(|| {
                let state = Rc::new(RefCell::new((false, None::<Waker>)));
                let fire = state.clone();
                idealyst::after_ms_detached(ms, move || {
                    let waker = {
                        let mut s = fire.borrow_mut();
                        s.0 = true;
                        s.1.take()
                    };
                    if let Some(w) = waker {
                        w.wake();
                    }
                });
                state
            });
            let mut s = state.borrow_mut();
            if s.0 {
                Poll::Ready(())
            } else {
                s.1 = Some(cx.waker().clone());
                Poll::Pending
            }
        }
    }
    After { ms, state: None }
}
