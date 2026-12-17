//! Cancellation primitives for in-flight requests, re-exported from the
//! `cancel` leaf crate.
//!
//! The types live in `cancel` so the runtime can use the same signal
//! without depending on `net`: a `resource` fetcher's `ResourceCancel`
//! converts into a [`CancelToken`], so
//! `client.get(url).cancel_on(&cancel)` wires it in one argument. See the
//! `cancel` crate for the handle / token shape.

pub use ::cancel::{cancel_token, CancelHandle, CancelToken, Cancelled};
