# Server functions

Write your backend as ordinary `async fn`s next to your app code. The same
function compiles two ways: the **server build** keeps the body and registers
an HTTP handler for it; the **client build** (web, iOS, Android, macOS,
terminal — every UI target) replaces the body with a typed RPC stub that
POSTs the arguments and decodes the result. The call site is identical on
both sides.

```rust
use server::{server, ServerError};

#[server]
async fn add(a: i32, b: i32) -> Result<i32, ServerError> {
    Ok(a + b)
}

// Anywhere in the app — same line of code on client and server:
let sum = add(2, 3).await?;
```

The system lives in [`crates/api/server`](../crates/api/server) (the
primitive: runtime SDK + the `DispatchHook` policy seam),
[`crates/api/server-macros`](../crates/api/server-macros) (the attribute
macros), and [`crates/api/server-kit`](../crates/api/server-kit) (the
conventional policy layer — middleware chain, `Auth`, guards — built on the
seam; see §5). The architecture rationale is
[`crates/api/server/DESIGN.md`](../crates/api/server/DESIGN.md); this document
is the author-facing guide.

Working examples:

- [`crates/api/server/examples/server-fn-demo`](../crates/api/server/examples/server-fn-demo)
  — full stack: wasm UI + API from one process, plus `#[sse]` streaming.
- [`examples/login-demo`](../examples/login-demo) — auth end to end: httpOnly
  session cookie (web BFF), bearer token in the OS keystore (native),
  auth-guard middleware, CSRF defense.

---

## 1. The split: one function, two compilations

`#[server]` expands an `async fn` into **three items**:

```rust
// 1. Server half — the original body, untouched.
#[cfg(feature = "server")]
pub async fn add(a: i32, b: i32) -> Result<i32, ServerError> { Ok(a + b) }

// 2. Server registration — an inventory entry the router collects at boot.
#[cfg(feature = "server")]
mod __server_fn_add { /* decode args → call add → encode result */ }

// 3. Client stub — same name, wire-args-only signature, body = one RPC call.
#[cfg(not(feature = "server"))]
pub async fn add(a: i32, b: i32) -> Result<i32, ServerError> {
    server::__private::call("add", SCHEMA_HASH, &(a, b)).await
}
```

A fn with extractors (`async fn me(user: Auth<Principal>)`) differs on the
server half only: the body is emitted as a private `__server_impl_me(user)`,
and `me()` — the wire signature — resolves `user` from the current request
and calls it. So `me()` is the name on both builds (see "Calls need no gate"
below).

The cfg key is a Cargo feature literally named `server` **on the crate that
contains the `#[server]` fn**. The server binary builds with
`--features server`; every client target builds with default features.

### The body never reaches the client

`#[cfg]`-stripped items are removed *before name resolution*. A server fn
body can therefore reference server-only crates — a db pool, `tokio`,
filesystem APIs — and the client build will neither compile nor ship any of
it, **as long as those references live inside the body**:

```rust
#[server]
async fn lookup(id: u64) -> Result<Record, ServerError> {
    use my_db::Query;                    // body-local: stripped with the body
    my_db::connect().find(Query::by_id(id)).await
        .map_err(|e| ServerError::failed(e.to_string()))
}
```

This is the rule that keeps colocated code cfg-free: **imports used only by
server bodies belong inside the bodies** (or fully qualified). A module-level
`use my_db::…` must resolve on *both* builds and is what forces hand-written
gates.

### What still needs a gate, and why

The macro can only see the item it is attached to. Two things sit outside
its reach:

| What | Why | Fix |
|---|---|---|
| Server-only helper fns / modules (session stores, db setup, `install_*` calls) | module-level items, invisible to the macro | wrap in `#[cfg(feature = "server")]` (see login-demo's `srv` module) — or put them in a server-only crate |
| Server-only dependencies in `Cargo.toml` | a proc macro cannot declare features or mark deps optional | `optional = true` + list them in the `server` feature (§2) |

The layered project shape makes the first disappear; the second is
one-time-per-crate plumbing.

Calls need no gate. A `#[server]` fn has its **wire signature on every
build** — `me()`, never `me(user: Auth<…>)` — so client code compiles even
when Cargo's feature unification turns `server` on for it (a
`cargo check --workspace` that builds the UI crate and the server binary
together, or rust-analyzer). On the server build that call runs the body
in-process: the extractors resolve from the current request (an `Auth` with
no session in scope fails the call as `401`, a missing `State` as `500`, the
same errors a remote caller gets), and the dispatch hook / middleware does
not run again — the request that is already executing passed it. A
`#[channel]` / `#[subscription]` / `#[sse]` name is the client hook on every
build; its body is only reachable through its route.

---

## 2. Project shapes

### Layered (recommended)

```
api/         #[server] fns + shared DTOs + the domain error enum.
             Deps: server, serde, and (behind its `server` feature) db/tokio/…
             No UI deps → a body *cannot* name Signal/Element — compile error.
ui/          The app. Depends on api with default features → sees stubs only.
             Zero cfg(feature = "server") anywhere in this crate.
server-bin/  Depends on api with features = ["server"]; calls server::router().
```

Besides killing the cfg noise, layering is the **enforcement boundary**
(DESIGN.md §0): the api crate doesn't link the UI runtime, so server bodies
can't touch client state even by accident.

### Colocated (single crate)

Supported — the demos use it for compactness — but you opt into the gates
described in §1. The Cargo.toml plumbing is the same either way:

```toml
[features]
default = []
# Forward `server-kit/server` too if you use the kit's middleware/guards.
server = ["server/server", "server-kit/server", "dep:axum", "dep:tokio", "dep:tower-http"]

[dependencies]
server = { workspace = true }
axum = { version = "0.7", optional = true }
tokio = { version = "1", features = ["macros", "rt-multi-thread"], optional = true }
tower-http = { version = "0.6", features = ["fs"], optional = true }

[[bin]]
name = "server"
path = "src/bin/server.rs"
required-features = ["server"]
```

### Rules of intent

1. **Server functions are top-level free functions.** The macro rejects a
   `self` receiver, and they should not be *defined* inside components —
   define them in an `api` module or crate and **reference** them from
   components.
2. **Server-only support code is separated** — a gated module in colocated
   crates, or simply "the api crate" in the layered shape.
3. **Imports used only by server bodies live inside the bodies.**

### CLI integration

The server bin is an ordinary cargo binary and needs no CLI in production
(§9). For development, declare it in the app metadata and `idealyst dev`
runs the whole stack:

```toml
[package.metadata.idealyst.app]
server_bin = "server"    # → cargo run --bin server --features server
```

- `idealyst dev --web` runs your server bin instead of the static-only dev
  server, so `/_srv/*` works during development.
- That one server binds `[app].server_port` (default `3000`) and serves the
  bundle and the API same-origin. `idealyst dev --port <N>` overrides it —
  the flag moves the whole session, including the `IDEALYST_SERVER_URL`
  handed to native clients and the jobs worker, so client and API never
  disagree about the address. Without the flag the manifest value stands.
- A native-only session (no `--web`) builds and starts the server too. When it
  already runs elsewhere, in a container or another terminal, say so with
  `--no-server` (apps call `--port` / `server_port` on this machine) or
  `--server-url <URL>`. A server that exits is reported, and the session, its
  apps and the Robot relay go on without it.
- For native targets the CLI hands `IDEALYST_SERVER_URL` to the app;
  read it with `server::dev_base_url()`. A desktop app inherits it; a
  simulator app gets it as `SIMCTL_CHILD_IDEALYST_SERVER_URL` on `simctl
  launch`, and carries it in the dev bundle's Info.plist so reopening it
  from the home screen keeps it; an Android app gets it through the APK's `io.idealyst.env`
  manifest meta-data (set before the app mounts), with an `adb reverse`
  of the port so the device's `127.0.0.1` reaches the host. The same
  route carries every variable the session advertises
  (`IDEALYST_TEST_DRIVER`, the robot relay URL, …):

```rust
let base = server::dev_base_url()
    .unwrap_or_else(|| "http://127.0.0.1:3000".into());
server::configure(server::ClientConfig::new(base));
```

#### What a save actually rebuilds

The dev loop runs two independent watchers and they do different things:

| what changed | what happens | is the port down? |
|---|---|---|
| client bundle only | bundle restaged into the dev staging dir, "refresh the browser" | no |
| server sources | server rebuilt, **then** the process is restarted | only for the rebind |
| a crate they share | both — rebuild, restage, restart; the page reloads once, after the restarted server answers | only for the rebind |

Both watchers ignore a batch that names only an editor's scratch files
(the temp half of a temp-then-rename save, `sed -i`'s `sedXXXXXX`, `.swp`)
and one that repeats bytes they have already seen, so one save is one
build.

A save that only moves server code — the body of a `#[server]` fn, or an
item under `#[cfg(feature = "server")]` — is not a client change, even in a
crate the bundle shares: the client build compiles only the stub generated
from the signature. The bundle is left alone and only the server rebuilds
and restarts, so the page keeps its state. Editing the signature changes the
stub, which rebuilds the bundle too.

Two properties are load-bearing:

- **A bundle-only rebuild never restarts the server.** Both server shapes
  serve the directory the CLI hands them as `WEB_DIST` through a runtime
  `ServeDir` — resolved once at startup, never the contents — so the
  running process already serves the new files.
- **`idealyst dev` never writes `dist/web`.** The dev session stages its
  (debug, dev-reload-wired) bundle at `target/idealyst/dev/dist/web` and
  exports that path as `WEB_DIST`; `dist/web` is written only by
  `idealyst build --web` and `idealyst run server`, so a deploy script can
  snapshot it while a dev session is running in the same tree. A server
  that ignores `WEB_DIST` and serves a baked `dist/web` will 404 under
  dev — resolve the variable first, as every in-tree example does.
- **The server is rebuilt before it is killed, never after.** A save that
  doesn't compile leaves the running server up and costs a log line. The
  restart itself only happens once a build has succeeded *and* actually
  relinked the binary, so the downtime is a rebind rather than a compile.

- **The server is a target of the session.** Its first build runs beside
  the bundle's (they compile into different target directories), its
  progress and errors are events (`target: "server"`) the panel shows as
  its own row, and it starts as soon as its build is done. Its process
  output is captured into `target/idealyst/<package>/server.log` and
  tagged `[server]` on a plain terminal. A crash is reported on its row
  and the next good build starts it again. See `docs/hot-reload.md`, "The
  panel".
- **`server::router()` proxies the page's dev stream** (`/__idealyst/*`)
  when `idealyst dev` starts the server with `IDEALYST_DEV_STREAM` set, so
  the page gets livereload and patches on its own origin — the one a
  devcontainer forwards. Without the variable there is no such route. A
  server not built on the router can pin the stream to a port instead
  (`stream_port` in `dev.toml`).
- **`server::router()` also proxies the Robot relay** at
  `/__idealyst/relay` when `idealyst dev` sets `IDEALYST_DEV_RELAY`. It
  is a WebSocket spliced byte for byte to the session's relay, so the
  page's robot bridge connects on its own origin too. See
  `docs/devcontainer.md`, "The Robot relay".
- **The server does not outlive its dev session.** `idealyst dev` kills
  its server on every restart and at teardown, and two covers handle a
  dev process that dies without its teardown (SIGKILLed, by the OOM
  killer for one). A server on `server::router()` exits by itself: dev
  sets `IDEALYST_DEV_PARENT=stdin` and gives it a stdin pipe it never
  writes to, and the server exits when that pipe closes. Any server is
  recorded in `target/idealyst/<package>/server.pid` (pid and start
  time), and the next session stops one still running before it binds
  the port. Without the variable stdin means nothing, so a production
  server with a closed stdin is unaffected.

The dev server also builds into its own target directory rather than the
workspace's `target/`. Cargo locks a build directory exclusively for the
duration of a build, so sharing it lets any concurrent `cargo check` in the
tree — rust-analyzer, CI, a second person or agent — block the server's
rebuild and hold the port down with it.

---

## 3. Parameters: wire args vs. injected extractors

Every parameter is classified one of two ways:

- **Wire arg** — serialized into the request body, present in the client
  stub's signature. The default.
- **Injected extractor** — resolved server-side from the request `Context`,
  and *dropped* from the client stub.

A parameter is an extractor if it is annotated `#[ctx]` **or** its type names
one of the reserved wrappers `State` / `Headers` / `Extension` / `Auth` /
`Cookies` (matched on the last path segment, so `server::State<T>` counts).

```rust
#[server]
async fn create_todo(
    input: NewTodo,          // wire arg
    db: State<Db>,           // injected — absent from the client stub
    user: Auth<Principal>,   // injected by the auth guard (401 when missing)
) -> Result<Todo, ServerError<TodoError>> {
    db.insert(user.id, input).await     // wrappers Deref to their inner T
}

// Client-side, the stub is exactly:
//   async fn create_todo(input: NewTodo) -> Result<Todo, ServerError<TodoError>>
```

Built-in extractors:

| Type | Resolves from | On failure |
|---|---|---|
| `State<T>` | process-wide state registry (`server::install_state(t)` at boot) | 500 |
| `Headers` | the request's `HeaderMap` | — |
| `Extension<T>` | `ctx.get::<T>()`, set by middleware | 500 |
| `Auth<T>` (from `server-kit`) | like `Extension<T>`, set by an auth guard | **401** |
| `Role<M>` (from `server-kit`) | a capability marker set by an auth guard | **401** anonymous / **403** signed-in without it |
| `Cookies` | parsed request cookies (`cookies.0` is the map) | — |

`FromContext` is an open trait — implement it on your own type and annotate
the param `#[ctx]` to inject it. For the common "app resource as a named
extractor" case (a db pool, a mail client), `server_kit::context!` writes
the wrapper for you:

```rust
server_kit::context! {
    /// The app's database pool.
    pub struct Db(sqlx::PgPool);
}

// boot: server::install_state(pool);
#[server]
async fn list_todos(filter: Filter, #[ctx] db: Db) -> Result<Vec<Todo>, ServerError> {
    db.query("…").fetch_all().await          // Db derefs to the pool
}
```

The fn names its dependency as a domain type instead of `State<PgPool>`,
and a missing resource fails with a clear 500 naming the type and the fix.

Note: a type used inside a wrapper (`Principal` above) appears in the
*shared* signature, so it must be defined on both builds — the client names
it but never constructs one. Keep such types plain data.

Ambient alternatives, callable anywhere inside a handler's request scope:
`server::use_state::<T>()`, `server::use_request_header(name)`,
`server::use_request_headers()`.

---

## 4. Errors

The unified error is `ServerError<E>`
([`error.rs`](../crates/api/server/src/error.rs)), generic over your domain
error and defaulting to `String`:

```rust
pub enum ServerError<E = String> {
    Failed(E),                // your body returned Err(e) — typed, over the wire
    Network(String),          // DNS/TCP/TLS/timeout (client-side only)
    Codec(String),            // same-version (de)serialization bug
    Server { status: u16, message: String },   // dispatcher-level rejection
    Cancelled,                // aborted via a cancel token
    IncompatibleVersion { .. } // schema drift — "your app is outdated" (§8)
}
```

Stringly errors: `Err(ServerError::failed("invalid password"))`. Typed
errors: define the enum in the shared crate and spell the return type —
nothing else changes:

```rust
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub enum TodoError { NotFound, Forbidden }

#[server]
async fn get_todo(id: u64) -> Result<Todo, ServerError<TodoError>> {
    find(id).await.ok_or(ServerError::Failed(TodoError::NotFound))
}
```

Transport failures fold into the same return type via the `ServerFnReturn`
trait, so the client always matches on one error enum — `Failed(domain)` vs.
the infrastructure variants.

---

## 5. Policy: the dispatch hook, and server-kit

The primitive holds **no policy**. Its single interception surface is the
[`DispatchHook`](../crates/api/server/src/hook.rs) slot — one hook, installed
once at boot, that wraps every entry point into author code:

- `around(ctx, next)` wraps each **unary** invocation — the single
  `POST /_srv/<path>` dispatch and *each entry* of a batched request. Mutate
  `ctx` (insert principals/extensions), call `next.run(ctx)` to proceed, or
  return `Err(TransportError::Server { status, .. })` without running `next`
  to short-circuit with that status.
- `on_open(ctx)` gates each **stream** before it is accepted (`#[channel]` /
  `#[subscription]` upgrades, `#[sse]` requests).

The slot is deliberately singular — a list with ordering semantics *is* a
middleware system, which is exactly the opinion the primitive refuses to
hold. Composition belongs to the layer above; two claimants panic loudly at
boot instead of silently ordering themselves. With no hook installed,
handlers run directly.

```rust
struct ApiKeyGate;
impl server::DispatchHook for ApiKeyGate {
    fn around<'a>(&'a self, ctx: &'a mut server::Context, next: server::Next)
        -> server::HookFuture<'a>
    {
        Box::pin(async move {
            match verify(ctx.headers().get("x-api-key")) {
                Some(caller) => { ctx.insert(caller); next.run(ctx).await }
                None => Err(server::TransportError::Server {
                    status: 401, message: "bad api key".into(),
                }),
            }
        })
    }
}
server::install_dispatch_hook(ApiKeyGate);   // once, at boot
```

### server-kit: the conventional layer

Most apps don't write a hook — they use
[`server-kit`](../crates/api/server-kit/), the conventional policy crate
built entirely on that seam (proof the seam is sufficient: the kit uses only
public `server` APIs). It provides the ordered **middleware chain**, and its
first `install_middleware` claims the hook slot for the chain:

```rust
server_kit::install_middleware(server_kit::from_fn(|ctx| {
    let session = ctx.headers().get("cookie") /* … extract session id … */;
    Box::pin(async move {
        if let Some(user) = lookup(session) {
            ctx.insert(Principal { username: user });   // Auth<Principal> now resolves
        }
        Ok(())        // Err(e) short-circuits with e's HTTP status
    })
}));
```

Middleware runs in registration order before every handler — single calls,
each batch entry, and stream opens. Two roles fall out of one trait:
**context-producing** (the auth guard above) and **short-circuiting** (rate
limits, `server_kit::csrf_guard`). The kit also owns `Auth<T>` — the
401-on-missing extractor — the `require::<T>(prefix)` perimeter guard, its
declarative sibling `require_tag::<T>(tag)`, and the `context!` resource
macro (§3).

### Endpoint tags

Every `#[server]` / `#[channel]` / `#[subscription]` / `#[sse]` accepts
`tags(...)` — static metadata carried on the registration entry and copied
onto the request `Context`, readable by any hook or middleware via
`ctx.has_tag(name)` / `ctx.tag(name)` / `ctx.route_tags()`:

```rust
#[server(tags(admin))]                     // bare tag → ("admin", "")
async fn rotate_keys(admin: Auth<Admin>) -> Result<(), ServerError> { … }

#[server(tags(limit = "30/min"))]          // valued tag → ("limit", "30/min")
async fn send_message(msg: NewMessage) -> Result<(), ServerError> { … }
```

The primitive attaches **no meaning** to any tag — it just carries the
endpoint's self-description to the policy layer. That's what makes guards
declarative: `require_tag::<Admin>("admin")` protects everything that says
it's admin, with no path list to maintain, and a renamed route can't
silently fall out of the guarded set.

Because the slot is singular, "my custom `DispatchHook` + the kit's chain"
panics at boot: pick one policy owner. A custom hook that wants the kit's
guards can call `server_kit::run_chain(ctx)` inside itself instead.

### Protecting a set of routes with a guard

Two mechanisms compose; use both for defense in depth.

**1. The extractor defines the protected set (opt-in per fn).** The guard
middleware only *validates and inserts* — it never rejects, so public fns
keep working for anonymous requests. Any fn that declares `Auth<T>` is
protected automatically: when no guard inserted a `T`, extraction fails with
**401 before the body runs**. To protect a *privileged* subset, insert a
marker type only for qualifying sessions — the type system becomes the ACL:

```rust
use server_kit::Auth;

// Shared types — plain data, defined on both builds (they appear in
// extractor positions of shared signatures; the client names them but
// never constructs one).
#[derive(Clone)]
pub struct Principal { pub username: String }
#[derive(Clone)]
pub struct Admin(pub Principal);   // present in ctx only for admin sessions

// Server boot — the session guard: validate, insert, NEVER reject.
server_kit::install_middleware(server_kit::from_fn(|ctx| {
    // Read headers synchronously, then move owned data into the future.
    let session = ctx.headers().get("cookie")
        .and_then(|v| v.to_str().ok())
        .and_then(session_from_cookie);          // or the bearer header
    Box::pin(async move {
        if let Some(user) = lookup(session).await {
            if user.is_admin {
                ctx.insert(Admin(Principal { username: user.name.clone() }));
            }
            ctx.insert(Principal { username: user.name });
        }
        Ok(())    // anonymous requests continue — public fns must still work
    })
}));
```

```rust
#[server]                       // public: no Auth param, no protection
async fn list_public() -> Result<Vec<Post>, ServerError> { … }

#[server]                       // any signed-in user; 401 otherwise
async fn my_profile(user: Auth<Principal>) -> Result<Profile, ServerError> { … }

#[server]                       // admins only; non-admins get 401
async fn delete_user(id: u64, admin: Auth<Admin>) -> Result<(), ServerError> { … }
```

**2. A path perimeter makes a whole group deny-by-default.** The extractor
pattern is opt-in — a fn whose author forgets the `Auth` param is silently
public. For a route *set* that must never be reachable without privilege,
give the group a shared wire-path prefix and enforce it centrally: the guard
reads `ctx.path()` (the matched wire path) and short-circuits.

```rust
#[server(path = "admin/delete_user")]
async fn delete_user(id: u64, admin: Auth<Admin>) -> Result<(), ServerError> { … }

#[server(path = "admin/rotate_keys")]
async fn rotate_keys(admin: Auth<Admin>) -> Result<(), ServerError> { … }

// Server boot, AFTER the session guard (registration order = run order).
// 403: authenticated-or-not, this caller may not enter the group.
// (Missing Auth<T> yields 401 — unauthenticated — by contrast.)
server_kit::install_middleware(server_kit::require::<Admin>("admin/"));
```

Now the perimeter rejects *every* `admin/*` call from a non-admin — including
a future fn someone adds to the group without an `Auth<Admin>` param — and
the extractor still gives each body typed access to the principal.

Notes that make this robust:

- **Order matters.** Middleware runs in registration order; install the
  context-*producing* session guard before any context-*checking* perimeter.
- **Coverage is total.** The same chain runs for single calls, for each
  entry of a batched request, and at `#[channel]` / `#[subscription]` /
  `#[sse]` upgrade time — one guard protects every transport.
- **Client-side surface.** A short-circuit arrives as
  `ServerError::Server { status: 401 | 403, .. }` — infrastructure, distinct
  from the body's domain `Failed`, so the app can route it to a login screen
  generically.
- **Reusable guards.** `require` and `csrf_guard` are values returning
  `impl Middleware` — package your own parameterized guards the same way:

  ```rust
  server_kit::install_middleware(server_kit::require::<Admin>("admin/"));
  server_kit::install_middleware(server_kit::require::<Principal>("account/"));
  ```

Prefer `require_tag` + `tags(admin)` over the path-prefix form when the
group is a *capability* — membership then lives on each endpoint's own
declaration instead of a naming convention. The prefix form remains useful
when the URL structure itself is the contract (e.g. everything under
`internal/` is VPN-only at the load balancer too).

### Roles: capabilities as facts

The full role model rests on one principle: **the session guard translates
"how you logged in" into facts; routes declare which facts they need.**
Capabilities are plain `Clone` types; hierarchy (and unions) are encoded
once, at insertion — every downstream check is set-membership.

```rust
#[derive(Clone)] pub struct Employee(pub Person);
#[derive(Clone)] pub struct Employer(pub Person);
#[derive(Clone)] pub struct Member(pub Person);    // the named union

// The session guard — whichever login flow validated, insert the facts
// that session satisfies, plus the kit's domain-free Authenticated:
server_kit::install_middleware(server_kit::from_fn(|ctx| {
    let session = read_session(ctx.headers());
    Box::pin(async move {
        match lookup(session).await {
            Some(Login::Employee(p)) => {
                ctx.insert(server_kit::Authenticated);
                ctx.insert(Employee(p.clone()));
                ctx.insert(Member(p));
            }
            Some(Login::Employer(p)) => {
                ctx.insert(server_kit::Authenticated);
                ctx.insert(Employer(p.clone()));
                ctx.insert(Member(p));
            }
            None => {}          // anonymous continues — guest routes work
        }
        Ok(())
    })
}));
```

`server_kit::Authenticated` is the kit's one domain-free fact — "a session
was established," whatever the scheme. It's what makes failures
status-accurate: `Role<M>` resolves `M` from the context and answers
**401** when there's no session at all, **403** when there's a session
without that capability (`Auth<T>` by contrast always 401s).

Routes then come in exactly the shapes you'd expect:

```rust
#[server]                                   // guest = the ABSENCE of a
async fn browse(q: Query) -> …              // requirement, not a role

#[server(tags(role = "member"))]            // either class (the union fact)
async fn lobby(who: Role<Member>) -> …

#[server(tags(role = "employer"))]          // one class only
async fn payroll(who: Role<Employer>) -> …
```

The deny-by-default net is `role_guard` — the kit owns enforcement, the
app registers its vocabulary (this registration is the kit/user seam made
explicit):

```rust
server_kit::install_middleware(
    server_kit::role_guard()
        .role::<Employer>("employer")
        .role::<Employee>("employee")
        .role::<Member>("member"),
);
```

Per request (unary, each batch entry, stream opens): no `role` tag →
pass; registered value → require the mapped capability (present → pass,
`Authenticated` without it → 403, anonymous → 401); **unregistered value
→ 500, fail closed** — a typo'd role must never silently open a route.

When a route serves multiple classes but *branches* on which, put the sum
type in the signature instead of a union marker: `Auth<Identity>` where
`Identity` is an enum — adding a class later is then a compile error at
every branching route.

### Rate limiting

Same declaration/enforcement/vocabulary split as roles: the endpoint
declares its limit as a valued tag, the kit enforces, the app registers
what "one caller" means:

```rust
#[server(tags(limit = "30/min"))]      // token bucket: burst 30, refill 30/min
async fn send_message(msg: NewMessage, who: Role<Member>) -> Result<(), ServerError> { … }

server_kit::install_middleware(
    server_kit::rate_limit()
        // First matching key_by wins; register after your session guard
        // so the principal is available. Fallbacks: x-forwarded-for,
        // then one shared per-route bucket.
        .key_by(|ctx| ctx.get::<Principal>().map(|p| format!("user:{}", p.username)))
        // Optional: also limit routes with no `limit` tag.
        .default_limit("300/min"),
);
```

Semantics worth knowing:

- Buckets are per `(route, caller)`; grammar is `"<count>/<sec|min|hour|day>"`.
- A rejection is **429 with `Retry-After: <secs>`** — on unary calls, per
  batch entry, and refused stream opens alike. The header rides the
  primitive's *response-header jar* (`server::ResponseHeaderJar` on the
  `Context` for hooks/middleware, `server::append_response_header` inside
  handler bodies — the generalized cookie jar, drained on success AND
  error paths).
- A **malformed `limit` tag fails closed** (500 naming the grammar) —
  a typo never means "unlimited".
- **Where buckets live is a seam** (`LimitStore`). The default
  `MemoryLimitStore` is in-process (N instances ≈ N× the nominal limit).
  For shared limits, provide a Redis connection **as app context — the
  same way a database is provided** — and point the store at it
  (feature `redis` on `server-kit`):

  ```rust
  let client = redis::Client::open(cfg.redis_url)?;
  server::install_state(client.clone());        // fns can use it as context too
  server_kit::install_middleware(
      server_kit::rate_limit()
          .key_by(…)
          .store(server_kit::RedisLimitStore::from_installed()),
  );
  ```

  One connection, many consumers, none owning it. The Redis store runs
  the same token-bucket algorithm as one atomic Lua script per admit, so
  concurrent instances can't double-spend. **Failure policy**: a store
  *outage* fails **open** (with a loud stderr warning) — the limiter
  protects capacity, and its own dependency going down must not become a
  total outage; contrast with config errors, which fail closed. Wrap the
  store if your threat model needs fail-closed limiting.

### Sessions

The cookie/bearer session recipe, productized — and deliberately **built
on the cache abstraction, not a database**: a session store is a
KV-with-TTL, which is exactly the `Cache` contract (below), so sessions
ride whatever store the app provides.

```rust
// boot
let sessions = server_kit::Sessions::new(cache::MemoryCache::new());
//            …or ::new(cache::RedisCache::from_installed()) for multi-instance
server::install_state(sessions.clone());
server_kit::install_middleware(sessions.guard::<Principal>());

// the app's half of login is ONLY the credential check:
#[server]
async fn login(creds: Credentials, sessions: State<Sessions>) -> Result<LoginOk, ServerError> {
    let user = verify(&creds).await.ok_or(ServerError::failed("bad credentials"))?;
    let ticket = sessions.start(&Principal { username: user.name }).await
        .map_err(|e| ServerError::failed(e.to_string()))?;
    Ok(LoginOk { token: ticket.token })   // web: None (cookie set); native: Some(bearer)
}

#[server] async fn me(user: Auth<Principal>) -> Result<String, ServerError> { … }
#[server] async fn logout(sessions: State<Sessions>) -> Result<(), ServerError> {
    sessions.end().await.map_err(|e| ServerError::failed(e.to_string()))
}
```

Everything mechanical lives in the kit: CSPRNG tokens, the httpOnly/
Secure/SameSite=Lax cookie for web + bearer for native (one server, both
transports — `start` branches on the `x-idealyst-client: native` header),
the guard that resolves either transport and inserts `Authenticated` +
your serde principal (so `Auth<P>` / `Role<M>` compose unchanged), TTL /
sliding expiration, and logout. The cookie's attributes are adjustable
with `.cookie(|c| c.domain("example.com"))` (or `.secure(false)` for a
plain-`http://` deployment); login sets that cookie and `end` deletes that
same cookie, so logout's deletion always matches. The guard never rejects — an invalid
session is simply anonymous, and the route's own requirements answer. A
session-store outage inserts nothing (protected routes fail closed) with
a stderr warning. `examples/login-demo` runs on this.

### The cache

`crates/sdk/server/cache` is the shared KV-with-TTL provider: a
`Cache` trait (`get`/`set`+TTL/`delete`, byte-oriented, with
`get_json`/`set_json` typed helpers), `MemoryCache`, and `RedisCache`
(feature `redis`) over the **app-provided client** — the same
`install_state`'d `redis::Client` the rate limiter and your server fns
use. Deliberately minimal: anything needing atomic read-modify-write
(rate-limit buckets) is *not* a cache and keeps its purpose-built store
(`LimitStore`); the two share the provided connection, not the trait.
Response-caching is done in fn bodies with `get_json`/`set_json` — an
automatic response-cache middleware is intentionally absent (safe keying
across authenticated callers is app knowledge).

### Observability

The chain's hook wraps every invocation, so the kit reports one
`RequestRecord` per call/open — path, tags, transport outcome, duration —
to any installed observer:

```rust
server_kit::install_observer(server_kit::stderr_logger());
// → [srv] payroll 403 0.4ms (call) [role=employer]

server_kit::install_observer(|r| {
    metrics::histogram!("srv_ms", r.duration, "path" => r.path.to_string());
});
```

Records are transport-level: chain rejections (401/403/429), handler
transport failures, and successful replies with size. A domain
`Err(Failed)` rides a 200 and reports as `Ok` — observing domain errors
is the app's business. Observers run synchronously on the request path;
keep them cheap.

### Kit scope, and extending who/what to guard

The scoping rule: **the kit ships policy machinery whose correctness is
protocol-shaped (401/403, ordering, batch + stream coverage, fail-closed
— where a subtle bug is a silent security hole); the app ships policy
vocabulary, which is domain-shaped.** The kit never names your roles;
your code never re-implements enforcement. Extension surfaces, in
increasing depth:

1. **New capability**: define a `Clone` type, insert it from your guard.
   `Auth<T>` / `Role<M>` / `require_tag::<T>` are generic over it — zero
   kit code.
2. **New credential source** (API keys, webhook HMACs, mTLS): another
   fact-producing middleware inserting the *same* fact types. Routes
   never learn how the caller authenticated.
3. **New policy dimension** (tenancy, feature flags, business hours): a
   middleware reading headers, facts, and your own invented tags — the
   primitive gave tags no meaning precisely so you can.
4. **New requirement semantics** (composite requirements, custom
   statuses): implement `FromContext` on your own wrapper; `#[ctx]`
   wires it into any signature. `Role<M>` itself is nothing more.
5. **A different policy model entirely**: install your own
   `DispatchHook`; borrow the kit's pieces via `server_kit::run_chain`.

### Cookies and the auth patterns

Handlers set response cookies imperatively — the dispatcher drains a
per-request jar:

```rust
server::set_cookie(server::Cookie::new("session", id));  // httpOnly+Secure+Lax by default
server::set_cookie(server::clear_cookie("session"));     // deletes a cookie set with those defaults
```

A browser only deletes a cookie when the deletion matches its `Path` and
`Domain`, and it rejects a `Secure` deletion for a cookie set without
`Secure` over `http://`. So for a cookie with any non-default attribute,
build it in one place and delete it with `.clearing()` — the same name,
`Path`, `Domain`, `Secure`, `HttpOnly` and `SameSite`, an empty value,
`Max-Age=0` and a past `Expires`:

```rust
fn session_cookie(value: impl Into<String>) -> server::Cookie {
    server::Cookie::new("session", value).path("/app").secure(false)
}
server::set_cookie(session_cookie(id));                // login
server::set_cookie(session_cookie("").clearing());     // logout
```

`server_kit::Sessions` does this for you: `.cookie(|c| c.domain("example.com"))`
adjusts the session cookie, and `Sessions::end` clears exactly that cookie.

The blessed shapes, both implemented end-to-end in
[`login-demo`](../examples/login-demo/src/lib.rs):

- **Web — BFF/cookie**: `login` sets an httpOnly session cookie; the browser
  attaches it to same-origin `/_srv/*` calls automatically; the secret never
  enters JS. Pair with `server_kit::csrf_guard([origins])` + SameSite.
- **Native — bearer**: no cookie jar, so `login` returns a token the client
  stores in the `credentials` SDK (Keychain / Android Keystore) and replays
  via a credential provider (§6). One server, one guard, accepts either.

---

## 6. The client side

Configure once at app start:

```rust
server::configure(
    server::ClientConfig::new("https://api.example.com")
        // optional: headers attached to every call — read per request,
        // so a rotated token is picked up automatically
        .with_credentials(server::bearer(|| creds.get("token").ok().flatten()))
        // optional: fail a call whose HTTP exchange takes longer than this
        .with_timeout(std::time::Duration::from_secs(15))
        // optional: told about every failed call, in one place
        .with_reply_observer(server::reply_observer_from_fn(|path, error| {
            if matches!(error, server::ServerError::Server { status: 401, .. }) {
                show_sign_in();
            }
        })),
);
```

**Timeout.** There is no default: without `with_timeout` a call waits as
long as the platform transport does — on a link that drops packets that is
Apple's 60 s idle timeout, or no limit at all on desktop and Android. With
it, a call whose exchange (connect, request, response head and body) runs
past the deadline fails with `ServerError::Network("timeout")`. `net`
enforces it on every target, web included. Calls coalesced by
`server::batch` share one request and so one deadline; `#[channel]`,
`#[subscription]` and `#[sse]` streams are long-lived and are not bounded
by it. Pick a value longer than your slowest legitimate call (uploads,
report generation); a per-call deadline is still available through
`server::with_cancel_token` and a timer.

**Reply observer.** The response-side counterpart of the credential
provider: a `ReplyObserver` (or a closure through `reply_observer_from_fn`)
is called with the fn's path and the error for every call that ends in
`Err` — a domain error the body returned, a non-2xx status, a timeout or
other transport failure, a decode failure or schema drift — on the calling
task, before the caller sees the result. A call cancelled through a cancel
token got no reply and is not reported. The error is always a plain
`ServerError` (`String` domain): a typed `Failed(E)` arrives as `Failed`
of `E`'s JSON, or the bare string when `E` serializes as one, so
`ServerError::failed("Not signed in")` is observed as
`Failed("Not signed in")`.

On web, point at the page origin so calls are same-origin (that's what makes
the browser send the httpOnly cookie).

`server::base_url()` reads the configured base back (trailing `/` dropped;
`None` before `configure`) — for URLs to your server that don't go through a
server fn, like a download link or a file the OS should open:

```rust
let href = format!("{}/files/{id}/download", server::base_url().unwrap_or_default());
```

### Calling from UI code

Stubs are plain futures — drive them with `spawn_then`: the call goes in the
future, every signal touch goes in the callback.

```rust
let on_click = move || {
    idealyst::spawn_then(
        async move { create_todo(input).await },
        move |result| match result {
            Ok(todo) => todos.update(|t| t.push(todo)),
            Err(e) => status.set(format!("failed: {e}")),
        },
    );
};
```

Writing those signals inside the future instead would be a teardown race:
every `.await` is a flush boundary, so navigating away on success (or any
other unmount) frees the component's slots before the continuation resumes,
and the write aborts with `idealyst[stale-signal-handle]`. The callback runs
inside a turn or not at all, so the whole update applies or none of it does.
The `signal-across-await` lint flags the raw form.

**Loads go in a `resource`, not an effect.** For data the screen shows,
keyed on state, call the stub from a `resource` fetcher and use `refetch()`
for a reload button:

```rust
let todos = resource(filter, move |f, _| list_todos(f));
// todos.data(), todos.loading(), todos.error(); Reload: todos.refetch()
```

When `filter` changes, `refetch()` runs or the screen closes, the resource
drops the in-flight call, which aborts its request, and it writes only the
latest answer. An `effect!` that reads signals and calls a stub through
`spawn_then` has neither property: a re-run starts another request without
stopping the one already out, and an older answer can land last. The
`load-in-effect` lint flags that shape. For repeated user actions
(submit, load more, a filter applied by a press) use `mutation` with a
`Concurrency` policy; see
[Migrating to request cancellation](migrating-to-request-cancellation.md)
for each shape.

**One trap in the handler case.** A call spawned from a handler is anchored
to the node that mounted the handler — so if the handler's own first write
destroys that node, the completion is dropped with no error anywhere
(request sent, reply discarded, spinner forever). That is the busy-control
shape: `busy.set(true)` then `spawn_then(save(…), done)`, with `busy` also
driving the control's own structure. `idea-ui`'s `Button` re-anchors its
`on_click` to the component's scope, so `loading = busy` is safe there; a
control you build out of primitives must do the same — take
`ScopeAlive::current()` in the component body and spawn with
`spawn_then_in(&alive, call, done)` (or wrap the whole handler with
`alive.wrap0(…)`, which publishes that scope for anything spawned inside).
The `spawn-then-handler-anchor` lint flags the unanchored shape. A press
that closes its own dialog, menu or popover is covered without either:
idea-ui's overlays call `mark_overlay`, which keeps the reply while
whatever opened the overlay stays mounted. See `idealyst::spawn_then`'s
module docs.

### Batching (opt-in)

Each call is a direct `POST` by default. Concurrent calls coalesce into one
HTTP request only inside an explicit scope:

```rust
let (todos, me) = server::batch(async {
    futures::join!(list_todos(), whoami())    // one POST /_srv/_batch
}).await;
```

### Cancellation

A call stops when its future is dropped: the request aborts and the
server's answer is never read. So inside a `resource()` fetcher nothing
needs wiring. A dep change, `refetch()` or unmount drops the fetch, and
the call with it:

```rust
let r = resource(deps, |args, _| search(args));
```

The same holds for a `mutation` whose policy drops runs
(`Concurrency::Latest`). Calls coalesced by `server::batch` share one HTTP
request, so dropping one does not stop that request: the call still goes
out with its batch and its answer is discarded. A call made inside
`server::with_cancel` (below) whose token fired before the batch went out
is left out of it.

The batch goes out from the future of its first call. Dropped before the
batch is sent, that call is left out and the rest of the batch goes out
without it. Dropped while the request is in flight, it takes the request
with it, and the other calls in the batch resolve `ServerError::Network`:
the request may have reached the server, so it is not sent again.

A cancel token is for a call the dropping future does not own, or a
cancel decided somewhere else (a Stop button, a deadline). Every
`#[server]` call made inside `server::with_cancel(token, fut)` sees the
token and resolves `ServerError::Cancelled` when it fires:

```rust
let (stop, token) = net::cancel_token();
spawn_then(server::with_cancel(token, export_report(id)), move |r| …);
// a Stop button calls stop.cancel()
```

`with_cancel` takes anything that converts into a `net::CancelToken`,
including a fetcher's `ResourceCancel` (`server::with_cancel(&cancel, …)`),
which holds the same token type. `server::with_cancel_token(token, fut)` is
the same call with a token only.

### Mocking calls (`server::mock`)

Client code can run with no server: a docs preview, a component test, a
design-time story. `server::mock` answers a `#[server]` call in place of
the network.

```rust
server::mock::on("get_user", |(id,): (u32,)| -> Result<User, ServerError> {
    Ok(User { id, name: "Ada".into() })
});
server::mock::pending("slow_report");   // never resolves: the loading state
```

- A mock is keyed by the function's wire path: its name, or the
  `#[server(path = "…")]` override.
- The handler takes the wire arguments as a tuple (`()` for none) and
  returns the function's return type. An `Err(ServerError::…)` return is
  how the error branch is shown.
- The stub's future resolves with the handler's value, so `resource`,
  `mutation` and `spawn_then` above it behave as against a real server.
- Handler types are checked when a call arrives. A mismatch resolves the
  call with `ServerError::Codec("mock for `<path>`: …")`.
- Mocks are process-wide (a call usually runs in an async task, outside
  any reactive scope). Installing one for a path replaces the last;
  `server::mock::remove(path)` and `server::mock::clear()` take them away.
- Only `#[server]` calls are answered. `#[channel]`, `#[subscription]` and
  `#[sse]` still open real connections.
- With the `server` feature a `#[server]` fn is called in-process, so no
  mock applies there.

A client that installs no mock pays one atomic load per call. For docs
previews, install mocks from `#[component(preview_setup = …)]` (the
`component-previews` guide).

---

## 7. Streaming: `#[subscription]`, `#[channel]`, `#[sse]`

Same cfg-split, same extractors/middleware/errors — only the transport and
return shape differ.

### `#[subscription]` — server → client over WebSocket

```rust
#[subscription]
async fn ticks(rate_ms: u64, db: State<Clock>) -> impl Stream<Item = Tick> {
    db.stream(rate_ms)
}
```

Server: mounts `GET /_srv/_ws/ticks`, resolves extractors at upgrade, pumps
each yielded item to the socket. Non-extractor params are **open args**,
encoded into the connect URL. Client stub: `fn ticks(rate_ms: u64) ->
UseSocket<Tick, ()>` — a scope-bound reactive handle:

```rust
let sub = ticks(250);                       // connects on mount
let line = text(move || format!("{:?}", sub.latest()));
// sub.incoming() is a Signal<Option<Tick>>; the socket closes on unmount.
```

### `#[channel]` — full duplex

First param is `Socket<In, Out>` (In = what the server receives):

```rust
#[channel]
async fn chat(mut ch: Socket<ClientMsg, ServerMsg>, user: Auth<Principal>)
    -> Result<(), ServerError>
{
    while let Some(Ok(m)) = ch.recv().await {
        ch.send(reply(&user, m)).await.ok();
    }
    Ok(())
}
```

Client stub returns the mirrored `UseSocket<ServerMsg, ClientMsg>` —
`send(msg)` up, `incoming()` down, closes on unmount. Unmounting while
connected (or still connecting) is safe at any moment: the hook's
driving task guards its writes with the calling scope's liveness token,
so the close teardown itself performs reports nothing back into freed
slots. A socket whose URL carries a value that can change — a
credential read from storage, a room id — can therefore live under a
`switch` keyed on it.

### `#[sse]` — server → client over plain HTTP

Same authoring shape as `#[subscription]`, but the transport is
`text/event-stream` (`GET /_srv/_sse/<path>`): survives WS-blocking proxies,
and browsers reconnect natively. The client stub returns the **URL**; consume
it with the typed hook:

```rust
let sse = server::use_sse::<Note>(notifications());
```

A stream that has nothing to send writes a `:` comment line every 15 seconds,
so proxies that close idle responses
(CloudFront after 30 s, an AWS load balancer after 60 s) keep it open.
EventSource clients and `use_sse` skip comments.

Prefer SSE for one-way streams (progress, notifications, LLM tokens); reach
for `#[channel]` only when the client→server direction is real.

The stream stubs exist on every build, `server` included (`use_socket` /
`use_sse` and their handle types are part of the always-present client
surface), so code consuming them compiles under the server feature too; the
endpoint's body is emitted under a private name only its route reaches.

---

## 8. Versioning and schema drift

At expansion time the macro hashes the *spellings* of the wire arg types +
return type (fixed-seed, stable across compilations) and embeds the hash on
both sides.

- **The hash is a diagnostic, not a gate.** Interop is decided by whether the
  bytes actually (de)serialize — additive, serde-tolerant changes
  (`#[serde(default)]` fields, widened enums) keep working across versions.
  Only when a decode **fails** are hashes compared: differing →
  `ServerError::IncompatibleVersion` (actionable "please update"); matching →
  a genuine `Codec` bug.
- **Opt-in strictness** for endpoints where "it happened to deserialize"
  isn't good enough:

  ```rust
  #[server(strict_version)]
  async fn charge_card(req: ChargeRequest) -> Result<Receipt, ServerError<PayError>> { … }
  ```

  rejects any hash mismatch up front, before decoding, without running the body.
- **Collisions fail at boot**: `router()` builds the dispatch map eagerly and
  panics on a duplicate path, so a collision can't silently shadow a handler.
- `#[server(path = "…")]` overrides the wire path (default: the fn name).

---

## 9. Serving

```rust
#[tokio::main]
async fn main() {
    server::install_state(Arc::new(AppState::new()));   // State<T> source
    install_auth_guard();                               // middleware (§5)

    // Composed form — API + the static wasm bundle from one process:
    let app = server::router()                          // /_srv/* + WS + SSE
        .fallback_service(ServeDir::new("dist/web"));
    let port = std::env::var("PORT").ok().and_then(|port| port.parse().ok()).unwrap_or(3000);
    let host = server::bind_host();
    let listener = tokio::net::TcpListener::bind((host.as_str(), port)).await.unwrap();
    axum::serve(listener, app).await.unwrap();
}
```

`server::router()` mounts `POST /_srv/_batch`, every `#[channel]` /
`#[subscription]` / `#[sse]` route, then the catch-all `POST /_srv/*path`.

This bin is the production server, built with plain cargo (`cargo build
--release --bin server --features server`): the CLI adds only dev wiring
(`HOST`, `PORT`, `WEB_DIST`, the dev stream and relay variables, hot patching).
`server::bind_host()` reads `HOST` and defaults to `127.0.0.1` on the host
or `0.0.0.0` in a container. Set `HOST` in the deployment environment to
choose an interface when running the binary directly.

### With server-side rendering

To serve server-rendered pages from the same process, put backend-ssr's
axum adapter (`backend-ssr` with `features = ["axum"]`) in the fallback
instead of `ServeDir`. It serves the bundle's files from `static_dir` and
renders every other GET path, each on its own thread:

```rust
use backend_ssr::{resolve_bundle_module, ServeConfig};

let dist = std::path::PathBuf::from("dist/web");           // `idealyst build --web`, or the packaging tool
let pages = backend_ssr::axum::router(
    ServeConfig {
        bundle_module: resolve_bundle_module(&dist, "my_app"), // the hashed entry, to hydrate
        static_dir: Some(dist),
        extra_head: None,
        premint_css: None,
    },
    my_app::register_scene_extensions,
    my_app::app,
);
let app = server::router().fallback_service(pages);        // /_srv/* first, then pages
axum::serve(tokio::net::TcpListener::bind(addr).await?, app).await?;
```

Build the client with `idealyst/hydrate` so it adopts the server's DOM.
`crates/api/server/tests/ssr_beside_router.rs` pins one process answering
a page, a bundle file and a server function.

> **The dead-strip trap.** Handler registration rides `inventory` statics in
> the app lib. If the server bin references *nothing* from that lib, the
> linker strips them and `router()` mounts **zero** routes — every call 404s
> with no build error. Keep at least one real reference into the lib (the
> demo's `install_state(AppState::new())` doubles as this); `router()` also
> warns loudly at startup when it finds an empty inventory. See the comment
> in
> [`server-fn-demo/src/bin/server.rs`](../crates/api/server/examples/server-fn-demo/src/bin/server.rs).

### Wire protocol at a glance

| Route | Transport | Body |
|---|---|---|
| `POST /_srv/<path>` | request/response | JSON args tuple in (`[a, b]`; a zero-arg fn accepts `null` — what the Rust stub sends — or `[]`) → JSON `Result<T, E>` out |
| `POST /_srv/_batch` | coalesced calls | array of entries, per-entry middleware |
| `GET /_srv/_ws/<path>` | WebSocket | JSON frames; open args as hex JSON in `?args=` |
| `GET /_srv/_sse/<path>` | Server-Sent Events | each item as a `data:` JSON event |

Schema hashes ride an `x-srv-schema` header (request + response) for the
drift diagnostic.

---

## 10. Known rough edges (current state)

Honest limitations of today's implementation, in priority order:

1. **No module-level attributes.** Server-only helper modules are gated with
   raw `#[cfg(feature = "server")]`; letting `#[server]` annotate `mod`/`use`
   items would keep authors inside one vocabulary. Per-fn `tags(...)` +
   `require_tag` (§5) now cover declarative group *membership*, but a
   module-level `#[api(prefix = …, guard = …)]` that applies a prefix/tags
   to everything inside still doesn't exist — each fn declares its own.
2. **No CLI scaffolding for the layered shape** (DESIGN.md Phase 6). The
   recommended api/ui/server-bin split and the Cargo feature plumbing are
   hand-assembled today, which is why the examples are colocated.
3. **Cargo plumbing is irreducible.** A proc macro can't declare features or
   optional deps, and Cargo doesn't evaluate custom cfgs for dependency
   gating — the `server` feature block in §2 will remain, whatever else
   improves; scaffolding can stamp it out, syntax can't.
