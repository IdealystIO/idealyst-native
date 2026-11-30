//! Android remote push for the [`notifications`] SDK, through Firebase Cloud
//! Messaging.
//!
//! This crate has no Rust API. Depending on it adds Android build input —
//! the Firebase messaging library, a messaging service and the Firebase
//! configuration strings — with which `notifications::push_token()` returns
//! an FCM token and a push from the `push` server crate shows like a local
//! notification. See the README.
