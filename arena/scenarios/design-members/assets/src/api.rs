//! The team directory's backend, as a stand-in: every call answers after
//! a short delay, the way a real request would. Declare it with
//! `mod api;` and call it; don't edit it.
//!
//! - `Team::Design` has six members.
//! - `Team::Research` has no members yet.
//! - `Team::Ops` fails on its first load and loads on the next try.

use std::cell::{Cell, RefCell};
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};

/// How long each call takes, in milliseconds.
pub const LATENCY_MS: i32 = 1200;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Team {
    Design,
    Research,
    Ops,
}

impl Team {
    pub const ALL: [Team; 3] = [Team::Design, Team::Research, Team::Ops];

    /// The team's name as shown to people.
    pub fn name(self) -> &'static str {
        match self {
            Team::Design => "Design",
            Team::Research => "Research",
            Team::Ops => "Ops",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Member {
    pub id: u32,
    pub name: String,
    pub role: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ApiError {
    pub message: String,
}

thread_local! {
    static OPS_LOADS: Cell<u32> = const { Cell::new(0) };
}

/// The members of `team`, after [`LATENCY_MS`].
pub async fn list_members(team: Team) -> Result<Vec<Member>, ApiError> {
    after(LATENCY_MS).await;
    let member = |id, name: &str, role: &str| Member { id, name: name.to_string(), role: role.to_string() };
    match team {
        Team::Design => Ok(vec![
            member(1, "Ada Lovelace", "Lead designer"),
            member(2, "Grace Hopper", "Product designer"),
            member(3, "Alan Turing", "Design engineer"),
            member(4, "Katherine Johnson", "Researcher"),
            member(5, "Edsger Dijkstra", "Product designer"),
            member(6, "Barbara Liskov", "Design manager"),
        ]),
        Team::Research => Ok(Vec::new()),
        Team::Ops => {
            let loads = OPS_LOADS.with(|n| {
                n.set(n.get() + 1);
                n.get()
            });
            if loads == 1 {
                Err(ApiError { message: "The directory service didn't answer.".to_string() })
            } else {
                Ok(vec![member(7, "Margaret Hamilton", "On-call lead"), member(8, "Linus Torvalds", "Infrastructure")])
            }
        }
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
