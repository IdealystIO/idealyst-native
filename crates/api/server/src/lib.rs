//! Server functions SDK. See the crate's `Cargo.toml` header for
//! architecture; see the `#[server]` attribute for the surface.
//!
//! # The 30-second tour
//!
//! ```ignore
//! use server::{server, ServerError};
//!
//! // One function, two compilations.
//! #[server]
//! async fn add(a: i32, b: i32) -> Result<i32, ServerError> {
//!     Ok(a + b)
//! }
//!
//! // ----- server binary -----
//! // cargo build --features server
//! #[tokio::main]
//! async fn main() {
//!     let listener = tokio::net::TcpListener::bind((server::bind_host().as_str(), 3000))
//!         .await.unwrap();
//!     server::axum::serve(listener, server::router()).await.unwrap();
//! }
//!
//! // ----- client binary -----
//! // cargo build  (default features)
//! fn init() {
//!     server::configure(
//!         server::ClientConfig::new("http://localhost:3000")
//!             .with_timeout(std::time::Duration::from_secs(15)),
//!     );
//! }
//!
//! async fn demo() {
//!     // Identical call site on both sides:
//!     let sum = add(2, 3).await.unwrap();
//!     assert_eq!(sum, 5);
//! }
//! ```

mod error;

pub use error::{ServerError, ServerFnReturn, TransportError};

/// The `#[server]` attribute macro. See [`server_macros::server`] for
/// the parsing rules and emitted shape; re-exported here so authors
/// `use server::server;` rather than depending on the macro crate
/// directly.
pub use server_macros::server;

/// The `#[channel]` attribute macro — a WebSocket duplex endpoint, the
/// streaming sibling of `#[server]`. See [`server_macros::channel`].
pub use server_macros::channel;

/// The `#[subscription]` attribute macro — a server→client stream over a
/// WebSocket (`async fn … -> impl Stream<Item = M>`). See
/// [`server_macros::subscription`].
pub use server_macros::subscription;

/// The `#[sse]` attribute macro — a server→client stream over HTTP
/// Server-Sent Events. See [`server_macros::sse`].
pub use server_macros::sse;

// =============================================================================
// Extractor wrappers — present on BOTH builds (they appear in the
// author's shared `#[server]` fn signature). The resolution machinery
// they rely on is server-only (see below).
// =============================================================================

mod extract;
pub use extract::{Cookies, Extension, Headers, State};

// Typed streaming transport (WebSocket). The `Socket<In, Out>` type +
// `SocketError` exist on both builds (client wraps `net::WebSocket`,
// server wraps the axum WS); `accept` is the server-side upgrade helper.
mod socket;
pub use socket::{Socket, SocketError};
#[cfg(feature = "server")]
pub use socket::accept;
// The cloneable sender + the scope-bound `use_socket` (WebSocket) and
// `use_sse` (Server-Sent Events) reactive hooks. Present on every build
// — see the note on the client surface below.
pub use socket::{
    use_socket, use_sse, SocketSender, SocketStatus, SseStatus, UseSocket, UseSse,
};

// =============================================================================
// Client surface: configuration + the `call()` the macro emits.
//
// PRESENT ON EVERY BUILD, including `server`. Do not gate it
// `#[cfg(not(feature = "server"))]`: that makes the feature NON-ADDITIVE
// (turning `server` on would REMOVE `configure`/`ClientConfig`/`use_socket`),
// and since Cargo unifies features across a workspace, any project whose
// server binary and app crates share one — a plain `cargo check
// --workspace`, or rust-analyzer — would see the app's calls to
// `server::configure` fail to resolve, forcing the server into a second
// workspace that compiles every host dependency twice.
//
// Nothing here needs the gate: these modules depend on `net` and
// `runtime_core`, both unconditional deps. The server-side machinery
// below is what the feature ADDS; it takes nothing away.
// =============================================================================

mod batch;
mod cancel;
mod client;
pub mod mock;
pub use batch::{batch, BatchScope};
pub use cancel::{with_cancel, with_cancel_token, WithCancel};
pub use client::{
    base_url, bearer, configure, credentials_from_fn, dev_base_url, reply_observer_from_fn,
    BearerCredentials, ClientConfig, CredentialProvider, FnCredentials, FnReplyObserver,
    ReplyObserver,
};

// =============================================================================
// Server-only surface: axum router + bind/serve.
// =============================================================================

#[cfg(feature = "server")]
pub mod dev_parent;
#[cfg(feature = "server")]
pub mod dev_stream;
#[cfg(feature = "server")]
mod cookie;
#[cfg(feature = "server")]
mod extractors;
#[cfg(feature = "server")]
mod hook;
#[cfg(feature = "server")]
mod response;
#[cfg(feature = "server")]
mod runtime;
#[cfg(feature = "server")]
pub use cookie::{clear_cookie, set_cookie, Cookie, SameSite};
#[cfg(feature = "server")]
pub use extract::{Context, ContextBuilder, FromContext};
#[cfg(feature = "server")]
pub use extractors::{install_state, use_request_header, use_request_headers, use_state};
// The dispatch hook — the primitive's single interception seam. Policy
// layers (middleware chains, guards, auth conventions) are NOT part of
// this crate; they are built on this hook (see the `server-kit` crate
// for the conventional implementation).
#[cfg(feature = "server")]
pub use hook::{install_dispatch_hook, DispatchHook, HookFuture, Next, OpenFuture};
// Response headers (the generalized cookie jar): hooks/middleware append
// via the jar on the Context; handler bodies via the free fn. Drained on
// success AND error paths so a short-circuiting policy layer can
// annotate its rejection (e.g. Retry-After on a 429).
#[cfg(feature = "server")]
pub use response::{append_response_header, ResponseHeaderJar};
#[cfg(feature = "server")]
pub use runtime::{bind_host, router, schema_for, serve};

/// Decode a `#[server]` / `#[channel]` / `#[subscription]` / `#[sse]` args
/// tuple from its JSON bytes.
///
/// Every args tuple with one or more params is a JSON array (`[a]`,
/// `[a, b]`), but serde_json encodes the EMPTY tuple `()` as `null` — and
/// decodes `()` only from `null`. A zero-arg fn would then reject `[]`
/// (`invalid type: sequence, expected unit`), the spelling any hand-written
/// client (curl, a test, a non-Rust caller) naturally sends (#15), so an
/// empty array decodes as `()` too. The framework's own client stub sends
/// `null` (`serde_json::to_vec(&())`), so a new client still talks to an
/// older server.
///
/// The fallback runs only after the direct decode fails AND the body is
/// exactly an empty array, and it only succeeds for a `T` that accepts
/// `null` — the unit tuple. A wrong-arity call (`[1]` to a zero-arg fn,
/// `[]` to a one-arg fn) still fails with the original error.
pub(crate) fn args_from_json<T: serde::de::DeserializeOwned>(
    bytes: &[u8],
) -> Result<T, serde_json::Error> {
    serde_json::from_slice(bytes).or_else(|err| {
        match serde_json::from_slice::<serde_json::Value>(bytes) {
            Ok(serde_json::Value::Array(items)) if items.is_empty() => {
                serde_json::from_value(serde_json::Value::Null).map_err(|_| err)
            }
            _ => Err(err),
        }
    })
}

// =============================================================================
// Macro-facing internals. Not stable surface — re-exports here are
// the only sanctioned coupling between the macro and the SDK.
// =============================================================================

#[doc(hidden)]
pub mod __private {
    pub use inventory;

    use crate::error::TransportError;
    use crate::error::ServerFnReturn;
    use serde::{de::DeserializeOwned, Serialize};
    use std::future::Future;
    use std::pin::Pin;

    /// One registered server function. The macro emits one of these
    /// per `#[server]` fn via `inventory::submit!`; the runtime walks
    /// them at startup to populate the axum router.
    ///
    /// `path` is the wire path under `/_srv/` (e.g. `path: "add"` →
    /// served at `POST /_srv/add`).
    ///
    /// `handler` takes the raw request body, decodes the args tuple,
    /// awaits the function, and encodes the `Result` for the wire. Its
    /// error half is a [`TransportError`] — it fails only when the
    /// input/output codec itself fails (the user's `Err` is encoded into
    /// the success bytes, never surfaced here).
    pub struct ServerFnEntry {
        pub path: &'static str,
        /// Wire schema hash (serialized arg types + return type). Used to
        /// distinguish a version-drift codec failure from a same-version
        /// one, and for `strict_version` pre-decode gating.
        pub schema: u64,
        /// `#[server(strict_version)]`: reject a mismatched client schema
        /// up front, before decoding.
        pub strict: bool,
        /// `#[server(tags(...))]` metadata — `("admin", "")` for a bare
        /// tag, `("limit", "30/min")` for key/value. Carried onto the
        /// request `Context` so a dispatch hook can read the endpoint's
        /// self-description instead of maintaining path lists.
        pub tags: &'static [(&'static str, &'static str)],
        pub handler: fn(
            Vec<u8>,
        )
            -> Pin<Box<dyn Future<Output = Result<Vec<u8>, TransportError>> + Send>>,
    }

    // SAFETY: ServerFnEntry holds only static data + a fn pointer; both
    // are trivially Send + Sync.
    unsafe impl Send for ServerFnEntry {}
    unsafe impl Sync for ServerFnEntry {}

    inventory::collect!(ServerFnEntry);

    /// Decode the args tuple from the request body. Used by the macro's
    /// server-side expansion (and, through it, by every batch entry).
    /// Zero-arg fns accept both `null` and `[]` — see [`crate::args_from_json`].
    pub fn decode_args<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, TransportError> {
        crate::args_from_json(bytes).map_err(|e| TransportError::Codec(e.to_string()))
    }

    /// Encode the function's `Result` for the wire. Used by the macro's
    /// server-side expansion.
    pub fn encode_result<T: Serialize>(value: &T) -> Result<Vec<u8>, TransportError> {
        serde_json::to_vec(value).map_err(|e| TransportError::Codec(e.to_string()))
    }

    /// Clone the current request's [`Context`](crate::extract::Context).
    /// The macro's server-side handler calls this once, then resolves
    /// each `#[ctx]` / reserved-wrapper extractor param against it via
    /// [`FromContext`](crate::extract::FromContext).
    #[cfg(feature = "server")]
    pub fn current_context() -> crate::extract::Context {
        crate::extractors::current_context()
    }

    // ---- #[channel] (WebSocket) macro support ----

    /// Re-exported so the `#[channel]` macro's generated handler/route can
    /// name axum types without the author crate depending on axum.
    #[cfg(feature = "server")]
    pub use axum;

    /// One registered WebSocket channel. The `#[channel]` macro emits one
    /// per endpoint; [`router`](crate::router) folds each `register` over
    /// the axum `Router` to mount `GET /_srv/_ws/<path>`.
    #[cfg(feature = "server")]
    pub struct WsEntry {
        pub path: &'static str,
        pub register: fn(axum::Router) -> axum::Router,
    }
    // SAFETY: a &'static str + a fn pointer, both trivially Send + Sync.
    #[cfg(feature = "server")]
    unsafe impl Send for WsEntry {}
    #[cfg(feature = "server")]
    unsafe impl Sync for WsEntry {}
    #[cfg(feature = "server")]
    inventory::collect!(WsEntry);

    #[cfg(feature = "server")]
    pub use crate::runtime::{
        decode_ws_args, sse_response, ws_error_response, ws_open_context, ws_open_hook,
        WsArgsQuery,
    };

    /// Re-exported so the `#[subscription]` macro's generated handler can
    /// pump the author's `Stream` (`StreamExt::next`) without the author
    /// crate depending on futures-util.
    #[cfg(feature = "server")]
    pub use futures_util;

    /// Build the `ws(s)://…/_srv/_ws/<path>` URL from the configured
    /// client base URL. Used by the `#[channel]` client stub.
    pub fn ws_url(path: &str) -> String {
        crate::client::ws_url(path)
    }

    /// Encode a channel/subscription's open args + append them to the
    /// connect URL. Used by the `#[channel]`/`#[subscription]` client stubs.
    pub fn encode_ws_args<T: serde::Serialize>(args: &T) -> String {
        crate::client::encode_ws_args(args)
    }
    pub fn ws_url_args(path: &str, args_hex: &str) -> String {
        crate::client::ws_url_args(path, args_hex)
    }
    pub fn sse_url_args(path: &str, args_hex: &str) -> String {
        crate::client::sse_url_args(path, args_hex)
    }

    /// The client-side call function. The macro's client-side
    /// expansion emits a single call to this with the args tuple +
    /// the expected return type.
    ///
    /// Returns `Ret` (not `Result<Ret, _>`) — transport / codec
    /// failures are surfaced through `Ret`'s [`ServerFnReturn`] impl,
    /// which is how `Result<T, ServerError>` (and any user type
    /// implementing the trait) folds network errors into its own
    /// error variant.
    pub async fn call<Args, Ret>(path: &str, schema: u64, args: &Args) -> Ret
    where
        Args: Serialize,
        Ret: DeserializeOwned + ServerFnReturn,
    {
        crate::client::call_impl::<Args, Ret>(path, schema, args).await
    }
}

#[cfg(test)]
mod tests {
    use super::__private::decode_args;

    /// The reported bug (#15): `POST /_srv/logout -d '[]'` failed with
    /// `invalid type: sequence, expected unit`. Every other arity's args
    /// tuple is a JSON array (`[a]`, `[a, b]`), so `[]` is what a hand
    /// client (curl, a test, another language) sends for zero args — but
    /// `()` only decoded from `null`, the one spelling serde_json happens
    /// to emit for the unit tuple.
    #[test]
    fn regression_zero_arg_server_fn_accepts_empty_array() {
        let () = decode_args::<()>(b"[]").expect("`[]` is the empty args tuple");
        let () = decode_args::<()>(b" [ ] ").expect("whitespace is still `[]`");
    }

    /// `null` is what the framework's own client stub sends for zero args
    /// (`serde_json::to_vec(&())`) — it must keep decoding, or an older
    /// client talking to a newer server breaks.
    #[test]
    fn zero_arg_server_fn_still_accepts_null() {
        let () = decode_args::<()>(b"null").expect("`null` is the client stub's encoding");
    }

    /// The `[]` allowance is for the EMPTY tuple only: a non-empty array
    /// is still a wrong-arity call for a zero-arg fn, and `[]` is still a
    /// wrong-arity call for a one-arg fn.
    #[test]
    fn empty_array_allowance_does_not_mask_arity_errors() {
        assert!(decode_args::<()>(b"[1]").is_err());
        assert!(decode_args::<()>(b"{}").is_err());
        assert!(decode_args::<(i32,)>(b"[]").is_err());
        assert!(decode_args::<(Option<i32>,)>(b"[]").is_err());
        assert_eq!(decode_args::<(i32, i32)>(b"[2, 3]").unwrap(), (2, 3));
    }
}
