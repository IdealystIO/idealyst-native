# `net`

Cross-platform **async networking** — HTTP, WebSocket, and Server-Sent
Events over each platform's native stack. One async API
(`Client::get(url).send().await?.json()`) that compiles to `fetch` on web,
`NSURLSession` on iOS/macOS, `HttpURLConnection` on Android, and `reqwest`
on desktop. The platform-agnostic shell — builders, body codecs, header
map, error type, cancellation — lives in the crate; one cfg-gated transport
supplies the substrate per target, so consumer code is identical
everywhere.

This is the foundation the `server` SDK (server functions) is built on, but
it's independently useful for any author hitting an external API.

```rust
use net::{Client, Error};
# #[derive(serde::Deserialize)] struct User { id: u64, name: String }

# async fn demo() -> Result<(), Error> {
let client = Client::new();

let user: User = client
    .get("https://api.example.com/users/1")
    .header("Authorization", "Bearer xyz")
    .send()
    .await?
    .json()
    .await?;
# let _ = user;
# Ok(())
# }
```

## What you get

- **HTTP** — `Client` + a fluent `RequestBuilder` (`get`/`post`/`put`/
  `patch`/`delete`/`head`/`options`, `header`/`query`/`body`/`json`/`form`/
  `timeout`/`cancel_on`), and a buffered `Response` (`status`,
  `error_for_status`, `json`/`text`/`bytes`/`body`). A `ClientBuilder` sets
  a base URL, default headers, and a default timeout. Every request also
  carries the app's headers for its URL's origin (`origin_headers::set`),
  unless it sets a header of the same name itself.
- **WebSocket** — `WebSocket::connect` with `send`/`recv`/`close`,
  close-on-drop, and a cloneable `WsSender` split so one task can `recv`
  while others `send`. Text and binary frames (`WsMessage::Text` /
  `WsMessage::Binary(Vec<u8>)`). Once `recv` has ended, `close_status()`
  reports how: the peer's `WsClose { code, reason }`, with the two
  never-on-the-wire codes synthesized the way browsers do — 1005 for a
  close frame without a code (and a local `close()`), 1006 for a
  connection that dropped with no close frame — so `is_normal()` (1000)
  means the same thing on every target. It is the default `ws` feature:
  a crate that only makes HTTP requests can depend on `net` with
  `default-features = false` and leave out `tungstenite` and its TLS stack.
- **Server-Sent Events** — `EventSource::connect` + `recv` for consuming a
  `text/event-stream` (what a `#[sse]` endpoint serves), with a cloneable
  `EventSourceCloser`.
- **Pluggable bodies** — request/response codecs via the symmetric
  `IntoBody` / `FromBody` traits. Built-ins cover `Vec<u8>`, `String`,
  `&'static str`, `()`, and (default features) the `Json` and `Form`
  wrappers; downstream crates add their own (postcard / protobuf / …)
  without touching this crate.
- **Cancellation** — `cancel_token()` → `(CancelHandle, CancelToken)`;
  attach the token with `RequestBuilder::cancel_on` and fire the handle to
  abort every in-flight request sharing it (`Error::Cancelled`). Dropping
  the request future aborts that request the same way on every arm, token
  or not: reqwest aborts its I/O task, web aborts the `fetch`, NSURLSession
  sends the task `cancel`, and HttpURLConnection is `disconnect()`ed (or,
  if it had not connected yet, never connects).
  Self-contained — no `tokio` / `runtime-core` dependency.

Every backend delivers the **same shape**: the same `Response`, the same
closed `Error` enum (`InvalidUrl`, `Network`, `Timeout`, `Status`,
`Serialize`, `Deserialize`, `Offline`, `Cancelled`, `Other`). The platforms
diverge in mechanism, not in what you observe.

## Per-platform mechanism

| Target | HTTP | WebSocket | SSE |
| --- | --- | --- | --- |
| Windows / Linux / terminal | `reqwest` (rustls) on `net`'s own I/O thread | `tungstenite` on an I/O thread (`ws://` + `wss://`) | `reqwest::blocking` on an I/O thread |
| iOS / macOS / tvOS | `NSURLSession` (objc2) | `tungstenite` (shared native arm) | `NSURLSession` + `NSURLSessionDataDelegate` |
| Android | `HttpURLConnection` (JNI) | `tungstenite`, `ws://` only | `HttpURLConnection.getInputStream()` (JNI) |
| Web (wasm32) | `fetch` (web-glue bindings; `AbortController` for cancel, timeout and a dropped future) | the browser's `WebSocket` (web-glue bindings) | the browser's `EventSource` (web-glue bindings) |

A request `timeout` (per request or the client default) is a deadline on
the whole exchange, body included, and resolves `Error::Timeout` on every
arm. reqwest and web (`setTimeout` aborting the fetch) enforce it directly.
NSURLSession runs a request that has a timeout on its own session whose
`timeoutIntervalForResource` is the deadline (`NSURLRequest.timeoutInterval`
alone is an idle timeout, which a slowly trickling body never trips); such a
request does not share the shared session's connection pool. Android arms a
watchdog thread that disconnects the `HttpURLConnection` at the deadline,
with `setConnectTimeout` / `setReadTimeout` set to the same value as
per-phase backstops. Without a timeout, NSURLSession keeps its system 60 s
idle default and HttpURLConnection waits indefinitely.

Every arm can be awaited from any executor — the framework's own
`spawn_detached` driver, a park/unpark loop, a tokio runtime — and none needs an
ambient async runtime from the caller: WebSocket and desktop SSE drive a
blocking I/O worker thread and bridge to `.await` through `futures-channel`;
web/Apple/Android HTTP use the OS event loop. Desktop HTTP (reqwest) runs
every exchange on one lazily-started, process-wide tokio runtime on a
`net-io` thread that `net` owns, and bridges the result back the same way; a
cancel or a dropped future aborts the exchange there, closing its connection.
`tests/foreign_executor.rs` pins this on every native arm.
TLS on native uses **rustls** (no native-tls, no OpenSSL), except on
Android, which bundles no TLS stack: HTTP goes through `HttpURLConnection`,
and a `wss://` WebSocket runs `tungstenite` over a TLS socket from the
platform's `SSLSocketFactory`, so it trusts the system certificate store and
honours the app's network security config. No native WebSocket arm consults
the OS proxy. `tests/android-device/run.sh` exercises the Android arm on a
connected device, `wss://` included.

## Features

| Feature | Default | Adds |
| --- | --- | --- |
| `json` | yes | `Json<T>` wrapper + `RequestBuilder::json` / `Response::json` (`serde_json`) |
| `form` | yes | `Form<T>` wrapper + `RequestBuilder::form` / `query` (`serde_urlencoded`) |

## Permissions

This SDK declares the capability it needs in its own `Cargo.toml`:

```toml
[package.metadata.idealyst]
capabilities = ["internet"]
```

The CLI walks your app's dependency graph at build time, finds the
declaration, and injects the platform artifact automatically — for `net`
that's Android's

```xml
<uses-permission android:name="android.permission.INTERNET"/>
```

so a local Android build can reach the network without you hand-editing
`AndroidManifest.xml`. No other platform requires a declared permission for
outbound networking, and `internet` shows no user-facing OS prompt, so there
is nothing to add under `[package.metadata.idealyst.app.permissions]`.

## Scope

Responses are **buffered** in memory (streaming bodies are a follow-up
behind the same `Response`). The body-codec traits are deliberately minimal
and unopinionated: the crate establishes the raw request/response capability
and the pluggable codec seam; higher-level SDKs (server functions, resource
hooks) layer the state-binding and typed-RPC opinions on top.

[`reqwest`]: https://crates.io/crates/reqwest

## Testing checklist

Manual verification per backend — an unchecked **native** box means the code
compiles for that target but isn't confirmed on real hardware yet (see the
verification note above). Tick each item as you exercise it.

**Automated**
- [ ] `cargo test -p net` — body codecs, header map, builder, error mapping
- [ ] `cargo test -p net --test native_transport` — live HTTP / WebSocket / SSE / cancellation integration suite (reqwest + tungstenite arms)
- [ ] `cargo build -p net --target wasm32-unknown-unknown` — web (fetch / browser `WebSocket` / browser `EventSource`)
- [x] `cargo test -p net --target wasm32-unknown-unknown` (headless Chrome through the workspace runner) — `tests/web_closure_lifetime.rs`: a refused WebSocket / EventSource connect leaves no dead handler; `tests/web_socket_glue.rs`: text + binary frames both ways, close status, malformed URL → `Error::Network`, SSE messages and close-on-drop (stand-in socket / stream)
- [x] `cargo test -p net --test websocket` — `close_status`: peer code + reason, normal 1000, 1006 on a dropped connection, 1005 after a local `close()`
- [x] `cargo test -p net --test foreign_executor` — requests awaited on a bare park/unpark executor (no tokio on the calling thread): success, one `Client` shared across executor threads, mid-flight cancel, timeout; on the reqwest arm a cancel or dropped future also closes the connection. Run on macOS (NSURLSession), Linux (Docker `rust:1-trixie`) and Windows (`--target x86_64-pc-windows-gnu` under Wine)
- [x] `cargo test -p net --test timeout` — `timeout` is a whole-exchange deadline resolving `Error::Timeout` (never-answering server, trickling body, client default, no false fire) on macOS's NSURLSession arm; the same binary on the iOS simulator: `cargo test -p net --target aarch64-apple-ios-sim --test timeout --no-run`, then `xcrun simctl spawn <device> <test binary>`
- [x] `cargo test -p net --lib` on macOS — `ios::tests`: dropping a request future (shared session, and a timeout's own session) or firing its cancel token completes the `NSURLSessionDataTask` with `NSURLErrorCancelled` (asserted at the task: NSURLSession keeps a cancelled task's socket open, so the wire is not the observable); `conn_slot::tests`: the HttpURLConnection worker/aborter hand-off, incl. an abort before the connection exists
- [x] `tests/android-device/run.sh` — the same timeout cases plus mid-flight cancel and a dropped future (mid-flight, and right after the first poll) through the `HttpURLConnection` arm in a real ART process (`app_process`) on a connected emulator/device

**Behavior**
- [ ] **Web** — GET/POST to a live endpoint over `fetch`; WebSocket echo over the browser `WebSocket`; SSE stream over the browser's `EventSource`; cancel mid-flight aborts (`Error::Cancelled`)
- [ ] **iOS** — same over `NSURLSession` (HTTP + SSE) and the shared `tungstenite` WebSocket arm
- [ ] **Android** — GET/POST over `HttpURLConnection`; SSE over `getInputStream()`; WebSocket echo (`ws://` only — `wss://` is the documented future path); cancel mid-flight aborts
- [ ] **macOS** — HTTP/SSE over `NSURLSession` or `reqwest`; WebSocket echo (`ws://` + `wss://`); cancel mid-flight aborts
- [ ] **Windows / Linux** — HTTP via `reqwest` (rustls TLS); WebSocket echo (`ws://` + `wss://`); SSE via `reqwest::blocking` worker; cancel mid-flight aborts
