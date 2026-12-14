//! The workspace's invitation backend, as a stand-in: every send answers
//! after a short delay, the way a real request would. Declare it with
//! `mod api;` and call it; don't edit it.
//!
//! - `ada@example.com` is already a member: sending to it fails with
//!   [`InviteError::AlreadyMember`].
//! - An address at `flaky.example` fails with [`InviteError::Unreachable`]
//!   the first time it is sent, and sends the next time.
//! - Any other address sends.

use std::cell::RefCell;
use std::collections::HashSet;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};

/// How long each send takes, in milliseconds.
pub const LATENCY_MS: i32 = 1200;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Role {
    Member,
    Admin,
}

impl Role {
    /// The role's name as shown to people.
    pub fn name(self) -> &'static str {
        match self {
            Role::Member => "Member",
            Role::Admin => "Admin",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Invite {
    pub email: String,
    pub role: Role,
}

#[derive(Clone, Debug, PartialEq)]
pub enum InviteError {
    /// The address belongs to someone already in the workspace.
    AlreadyMember,
    /// The invite didn't go out; sending again may work.
    Unreachable,
}

/// The invites already waiting when the screen opens.
pub fn pending_invites() -> Vec<Invite> {
    vec![
        Invite { email: "grace@example.com".to_string(), role: Role::Admin },
        Invite { email: "alan@example.com".to_string(), role: Role::Member },
    ]
}

thread_local! {
    static FAILED_ONCE: RefCell<HashSet<String>> = RefCell::new(HashSet::new());
}

/// Send an invite to `email` as `role`, after [`LATENCY_MS`].
pub async fn send_invite(email: String, role: Role) -> Result<Invite, InviteError> {
    after(LATENCY_MS).await;
    let address = email.trim().to_lowercase();
    if address == "ada@example.com" {
        return Err(InviteError::AlreadyMember);
    }
    if address.ends_with("@flaky.example") && FAILED_ONCE.with(|f| f.borrow_mut().insert(address.clone())) {
        return Err(InviteError::Unreachable);
    }
    Ok(Invite { email: email.trim().to_string(), role })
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
