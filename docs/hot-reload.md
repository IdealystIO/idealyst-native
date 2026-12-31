# Hot reload — what a save costs

`idealyst dev` sorts every save into one of three outcomes before it
starts any work. They differ by roughly two orders of magnitude each, so
the sorting is worth more than any of the individual mechanisms.

| Tier | What changed | What happens | Order of magnitude |
|---|---|---|---|
| **Overlay patch** | Only literals inside `ui!` bodies | The running app (the sidecar, or the page in `--local`) edits its own mounted tree. No compiler at all. | ~1–10 ms |
| **Hot patch** | Only function BODIES — or, with `--experimental-build` on the web, only NEW items ([Adding items](#adding-items)) | The edited crate is re-emitted (with its dependents, for a library crate of the app's workspace), a patch (a dylib natively, a wasm side module on the web) is linked, a jump table rebinds the patched functions, and the mounted tree is re-run in place. No respawn, no reconnect, no page reload, and app state survives. | ~0.5–2 s on a small app, ~9–10 s on a large one ([measured](#what-a-save-costs-on-the-web)) |
| **Rebuild** | Anything else that moves a file's SHAPE | Wire mode: `cargo build` + SIGKILL + respawn; clients keep their sockets and re-snapshot. `--local`: the bundle is rebuilt and the page reloads, so page state resets. | seconds to minutes |

The last boundary is a safety boundary, not a speed tier. See
[Why a shape change cannot be patched](#why-a-shape-change-cannot-be-patched).

Both live tiers exist in local mode (the default), where the app is
compiled to wasm and runs in the browser: the hot patch is a wasm side
module the page instantiates next to the running one. They exist in wire
mode too (also called runtime-server mode: `idealyst dev
--runtime-server`, or `local = false` in the project's
`[package.metadata.idealyst.dev]`), where the app runs in a native
sidecar. See
[The web save loop](#the-web-save-loop) for how, and
[What a save costs on the web](#what-a-save-costs-on-the-web) for
measured numbers.

## Wire mode

Wire mode is opt-in: pass `--runtime-server`, or set `local = false` in
`[package.metadata.idealyst.dev]` to make it the project's default.

The app runs NATIVELY, in a sidecar process on your machine. The
browser is a thin client: it opens a WebSocket, replays the commands the
sidecar sends, and sends events back. It runs none of your code.

That is what makes hot patching possible at all — there is a live
process holding your reactive tree, and a jump table can be applied to
it. It also means the app is subject to the sidecar's environment, not
the browser's; see [What runs where](#what-runs-where).

### Full-stack projects

A project that declares a server (`server_bin` / `server_manifest`) gets
wire mode too. The two run side by side:

- **the project's own server** keeps serving the bundle and the API
  same-origin, exactly as in `--local`;
- **the sidecar** holds the reactive tree and talks to the browser on
  its own WebSocket port.

Three things differ from `--local` on the same project:

- The bundle is built ONCE, as a thin client (features: just
  `runtime-server`), and is not watched. Source saves are the sidecar's
  business now.
- The sidecar's URL is written into the STAGED `index.html` rather than
  spliced in at serve time — the project's server hands that file out
  verbatim, so there is no serve-time hook.
- No reload/overlay SSE stream: the WebSocket is the push channel.

The SERVER watcher still runs. A `#[server]` fn's signature is a
contract between two binaries, and no jump table spans them — a server
edit that moves a signature or a type rebuilds and restarts the server.
With `--experimental-build` or `--experimental-server-patch`, a body edit
the server's own tier can carry is patched into the running server instead
([The server is patched in place](#the-server-is-patched-in-place)).

### `#[server]` calls come from the sidecar

This is the consequence most worth internalising. In `--local` the
browser makes the call and the browser's cookie jar authenticates it. In
wire mode the SIDECAR makes the call.

- **Base URL.** The dev host is spawned with `IDEALYST_SERVER_URL`, so
  the documented native pattern — `server::dev_base_url()` inside your
  own `configure_server()` — resolves to the project's dev server. An
  app with no native arm in `configure_server` will fall back to whatever
  it hardcodes, or fail with "configure was never called".
- **Credentials.** On macOS the `net` SDK's transport is NSURLSession
  with the process-wide shared `HTTPCookieStorage`, so a login performed
  through the app authenticates every later call from that sidecar. You
  sign in through the browser as usual; the keystrokes travel over the
  wire, the sidecar performs the login, and the sidecar holds the
  session. **The browser never needs the cookie.**

  The jar is PROCESS-wide, not session-wide: two browser tabs on one
  sidecar share one identity. For one developer on their own machine
  that is invisible; it is not a property to rely on. Per-session jars
  need an `NSURLSessionConfiguration` per session thread.

### What runs where

| Thing | In wire mode |
|---|---|
| Your components, signals, effects | Sidecar (native) |
| `#[server]` calls | Sidecar → your dev server |
| DOM, layout, paint, input | Browser |
| `web_sys` / `js_sys` code | **Not run** — the native arm of your `cfg` runs instead |
| `localStorage` | Not available; the native arm runs |
| A file picker / clipboard / camera SDK | The SIDECAR's — i.e. your machine's, not the viewer's |
| `#[component(lazy)]` | No split natively; the body resolves immediately |
| `println!` and other stdout writes | The sidecar's stderr, so `idealyst dev`'s log. The sidecar keeps its own stdout for the frames it sends the host |

An app with a `#[cfg(target_arch = "wasm32")]` / `#[cfg(not(...))]` pair
takes the NATIVE arm. If that arm was written for a phone or for an SSR
prerender, it may be wrong here — a boot probe skipped "because SSR has
no reactor" will also be skipped in the sidecar, which does have one.

### Parity with local mode — what is still different

Wire mode moves the app out of the browser, so anything the browser's
own engine was doing has to be reproduced over the protocol. Most of it
is; some is not yet. Measured against the same app in local mode:

**Fixed (was wrong, now matches):**

| | |
|---|---|
| Window size | The sidecar had no viewport at all, so every breakpoint classified as `Xs` and the app painted its MOBILE layout at any width. |
| Platform identity | The recorder answered `Custom("")`, whose `is_apple()`/`is_mobile()`/`is_tv()` predicates are all `false`. It now reports the CLIENT's platform. |
| Hover / pressed / focus styling, container queries | The recorder answered `handles_states_natively() == false` for every client, so the engine waited for state reports a browser never sends (its `attach_states` is a no-op; CSS does that job) and resolved container overlays at width 0. The browser now says in its `Hello` that it switches states itself; the recorder answers the same and ships every overlay axis (`ApplyStyledVariants`, `MarkContainer`) for its CSS to switch, as under `--local`. A native client keeps the event-driven path. |
| Memory | Every screen left, branch swapped, row removed or grid cell scrolled away stayed alive on the client: its node table held a handle per node, so a web page kept each left screen as detached DOM. The recorder now forwards the scene's `release_subtree` (`ReleaseSubtree`), and the client forgets those nodes and releases them in its backend. |
| Reloads | Every reload, and every reconnect, opens a new session, and the old one was never closed: its copy of the app kept running in the sidecar, every hot patch re-rendered it and a sidecar restart re-created it, so twenty reloads meant twenty-one live copies. A session now closes when its client leaves. The shared session (`IDEALYST_AAS_MULTI_SESSION=0`) stays for the next client. |
| Every style property | The wire carried only part of `StyleRules`: borders, shadows, cursor and leading, then alignment (`align_self`, `align_content`), wrapping, gaps, grid, text decoration and transform, `user_select`, `pointer_events`, caret color and every `*_transition` were dropped. All of them cross now, and a property added to `StyleRules` does not compile until it does. |

**Still different, in rough order of how much you notice:**

| | Why |
|---|---|
| Anchored overlays appear centred | `CreatePortal` collapses an `Anchor` target to viewport-centre — the sidecar cannot hand the client a live anchor node. |
| Closed overlays stay in the DOM | `ReleaseNode` does not call `release_portal`, so backdrops keep swallowing clicks. |
| Virtualized lists render nothing | `apply_create_virtualizer` is a stub; the node is never registered, so every later op about it is skipped. |
| Navigator chrome missing | No header, title, back button or transition — a navigator is a `div` that swaps its child. |
| Canvas / chart surfaces are blank | Nothing populates the client's graphics registry. |
| Dark-mode switch does nothing | `ColorSchemeChanged` is a no-op in the sidecar. |
| No programmatic scroll or focus | Those capability handles resolve to their no-op defaults. |

If one of these is in your way, local mode is the escape hatch for that
session: drop `--runtime-server` (or pass `--local` when the project sets
`local = false`).

### Two sessions of one project

The port sentinel is keyed by the CLI's pid, so two sessions no longer
hand each other's browser tabs to the wrong sidecar. They DO still
share the sidecar/host binaries under the framework's `target/` and the
staged bundle under the project's — so two sessions of the same project
will rebuild over each other. Use one at a time, or different projects.

### Navigation is partly wired

The sidecar has no address bar. What works and what does not:

| | Wire mode |
|---|---|
| In-app navigation (links, pushes) | **Works** — it is ordinary tree mutation over the wire |
| Deep link / initial URL | **Works** — the browser reports it on `Hello` and the session parks it where `resolve_initial` looks |
| A push updating the address bar | **No** — nothing writes `history.pushState` |
| Browser Back / Forward | **No** — no `popstate` listener, and no history entries were pushed, so Back leaves the page |
| Query-param screen state in the URL | **No** — the state changes, the URL does not |

The missing half is a wire message pair (sidecar → browser "the URL is
now X"; browser → sidecar "the user pressed Back"). Until it lands,
wire mode is for iterating on a screen you can reach by clicking, and
local mode is the way to exercise URL-driven behavior.

## What the decision looks at

`dev-overlay` holds it, and it is pure: source text in, decision out, no
compiler and no filesystem. Three digests per file, and a fourth for
premint (below)
(`dev_overlay::archive::FileDigest`):

- **content** — did this file change at all?
- **skeleton** — the file with every `ui!` body blanked, as TEXT.
  Unchanged ⇒ nothing outside the sites moved ⇒ overlay tier.
- **shape** — the file with every function body blanked, as TOKENS
  (`runtime_macros_parse::shape_of`). Unchanged ⇒ only statements inside
  functions moved ⇒ hot-patch tier. A blanked body keeps the `static`s,
  types and consts it declares ([Types inside a
  body](#types-inside-a-body)). An item-level `const`'s initializer is
  blanked too (its name and type are not); the next digest decides it.
- **consts** — every blanked const value as a digest, plus where the
  file reads each const (`runtime_macros_parse::const_facts`). See
  [Const values](#const-values).
- **outline** and **idents** — the file's items as digests, and every
  identifier it mentions (`runtime_macros_parse::{outline, idents}`).
  They decide whether a moved shape moved ONLY by new items. See
  [Adding items](#adding-items).

Tokens rather than text for the shape, so reindenting a function is free
while reformatting a signature is not.

`stylesheet!` is the one macro the shape looks inside. It expands to
items (a builder, one enum per `variant` axis, a setter per axis and per
`override`, a `<name>_style()` fn), but every item comes from the sheet's
signature; the rule values land only inside `<name>_style()`'s body and in
string literals in the builder's methods. So `shape_of` blanks the
contents of every rules block (the brace group right after a
parenthesized binding: `base(t) { … }`, `small(t) { … }`,
`state hovered(t) { … }`) and the whole `transitions { … }` block (its
entries become `*_transition` values in the base rules, with no item per
entry), and keeps the rest. On the running page the
patched `<name>_style()` keys the stylesheet cache by the address of its
own function-local `static`. A patch binds the statics it defines to the
running program's ([Statics are the running program's](#statics-are-the-running-programs)),
but only WRITABLE ones: this key is an immutable `u8`, which keeps a copy
of its own at a fresh address in every patch, so the patched fn misses
the cache and builds the sheet with the new rules instead of reusing the
old one. The key has to stay immutable for that reason.

A premint session is the exception. Its class names were generated at
session start from a hash of the whole invocation, so there a value edit
still rebuilds: the archive keeps a fourth digest, **sheets** (the raw
`stylesheet!` tokens, `runtime_macros_parse::stylesheet_tokens`), and
`decide_with(.., premint = true)` rebuilds when it moves.

### Types inside a body

A `struct`, `enum`, `union`, `type` or `const` written inside a function
body is part of the shape, so editing one rebuilds; the rest of that body
still patches. The patch would compile the new layout correctly, but values
of the old one outlive it: a `signal(Form { … })` carried across, a context
value, a prop handle in a world the page's rebuild keeps. They are found
again by `TypeId`, and rustc builds that from the type's path and its field
and variant names, not from the types of the fields. After
`struct Form { width: u32 }` becomes `struct Form { width: f32 }`, the old
value answers to the new type. A local const is kept because it can size an
array in such a type. In a body that declares a type, its `use` lines and the
associated types and consts of its `impl`s and `trait`s are kept as well.

A type that a macro called in a body expands to is not seen (#4039). See
[What survives a patch](#what-survives-a-patch-and-what-does-not) for the
checks the kernel makes itself.

### Const values

A const's value is copied into every place that reads it. When every
reader is a function body, a value edit is a body edit: the hot patch
re-emits the whole crate, so each body sees the new value. When a reader
is somewhere a patch does not reach, the edit rebuilds
(`Reason::ConstReadAtCompileTime`). Those places are:

- a TYPE or a LAYOUT: an array length or repeat count, a const generic
  argument or default, an enum discriminant, a `const fn`, a `const _`
  assertion. The framework's code compiled against that type is not
  re-emitted.
- a `static` initializer, including `thread_local!` and a `static`
  inside a function. A patch never re-initializes a static: patched code
  uses the running program's storage, which still holds the old value
  ([Statics are the running program's](#statics-are-the-running-programs)).
- a macro whose expansion is unknown. `ui!`, `jsx!` and std's
  formatting and assertion macros are known to expand to plain
  expressions; any other macro might expand to a `static`.
- another const that one of these reads (the check follows const-to-const
  reads and `use … as …` renames).
- in a premint session, a `stylesheet!`'s rules. Premint baked them
  into CSS at session start. Outside premint they run in
  `<name>_style()`, a body.

The check runs across the whole crate, so a `pub const SLOTS: usize` in
`consts.rs` that sizes an array in `grid.rs` rebuilds. It goes by where a
const is read, not by its type: `[u8; PREFIX.len()]` is a legal array
length for a `&str` const, and an integer const read only by bodies
patches like a string does. It matches on names, not resolved paths, so
two consts with the same name in different modules count as one. That
can cost a rebuild a patch could have handled, but it never lets through
a patch that should have rebuilt. A crate with a `#[path]` module or an
`include!` has source the scan cannot read, so in that crate every const
value edit rebuilds.

A const in a LIBRARY crate of the workspace has one more way to go
stale. A patch replays the library's dependents against the base build's
metadata, which still has the old value. So the edit also rebuilds when
the value reaches a dependent (`runtime_macros_parse::library_reach`):

- a crate that depends on the library, directly or not, reads it, by
  path, through a `use` or a glob, or through a re-export (matched by
  name, like the rest of the check);
- a body of the library that dependents compile themselves reads it: a
  generic function or method, a trait's default method, an `#[inline]`,
  `const`, `async` or `impl Trait` function, or a closure inside one;
- another const that one of those reads reads it.

A const read only in the library's plain bodies patches like one in the
app crate: `#[component]` bodies (the macro moves the body into a
non-generic `#[inline(never)]` function), plain `fn`s, and closures in
them. Those are compiled once, in the library, and the patch re-emits
them. CrewForge's landing screen is this case: a private `HEADLINE` read
only by the screen's component. `pub` alone does not force a rebuild;
another crate has to read the const. Only the workspace's crates are
checked, since they are the only ones in the running program. A rebuild
names the const: ``changed the value of `const NAME`, which the crates
depending on it copy into their own code``.

The overlay tier never handles a const edit. A const's literal is not a
`ui!` literal, so no compiled tag points at it.

### Adding items

EXPERIMENTAL, and off unless `idealyst dev --web` (local mode) is started with
`--experimental-build` or `--experimental-web-additive`. Without one of them
every save below that moves a file's shape rebuilds.

With it, a save whose shape moved ONLY because
it added items is a hot patch, not a rebuild: a new helper and the edit
that first calls it, a new `#[component]`, a new type with its impls, a
new `stylesheet!`, a new file with its `mod` line. Nothing outside the edited crate can name the new
items yet — no other crate's source changed — so every dependent's
compiled code, and the base metadata a patch compiles it against, are
still exact. The new code is just more code in the patch, which the
tier already carries (a body edit that instantiates a new generic does
the same). As a rebuild, the same save recompiles every crate above the
edited one: 45 s for a `pub fn` added to `crewforge-core`, 25 s in
`app-kit`, in the 2026-10-21 CrewForge study.

What the decision checks, from source (`runtime_macros_parse::additive`,
`dev_overlay::decide_additive`):

- **Every existing item is unchanged and in order.** Items are compared
  by digest, scoped by inline module; an inherent `impl` block may gain
  members. Imports compare as a set, one per imported name: each the file
  had must still be there, and a name added to an import list
  (`use idealyst::{component, ui}`) is an addition. A changed
  signature, a removed item or import, or a reordered item rebuilds
  (`Reason::NotAdditive`), and the message names each item: `fn display`
  lost its doc comment (an item inserted below a `///` takes it), was
  removed, moved, or changed outside its body. The comparison is with the
  last build, not with git: after a fallback the archive is that rebuild's,
  so undoing an edit and making it again is judged against the rebuild.
- **Each new item is a kind that cannot change existing code.** Accepted:
  `fn`, `struct` / `enum` / `union` / `type`, a named `const`, a trait,
  an inline `mod`, a named `use`, a local `macro_rules!`, `stylesheet!`,
  an inherent `impl`, and a trait `impl` FOR A TYPE THE SAME SAVE ADDS.
  Attributes must be ones the check knows (`derive`, `doc`, `cfg`,
  `inline`, lints, `#[component]`, `#[props]`, …). Refused: a `static`
  (no storage a later patch could keep), a `const _` or an unknown item
  or attribute macro (they can expand to anything), a trait `impl` for an
  EXISTING type (it can change which impl existing code calls),
  `#[server]` and `#[component(lazy)]`, a glob `use`, a `mod` with
  `#[path]`.
- **A new file is a `mod name;` line plus the file.** The file's items are
  checked as an inline `mod`'s are: their names reach nothing that existed,
  so they need not be fresh, but each must be a kind listed above. The
  file may be saved with the line or before it: a file nothing declares is
  not compiled, so its save changes nothing, and the save that adds the
  line reads it. A new file with no `mod` line still rebuilds where it could
  be compiled anyway: `src/main.rs`, `src/lib.rs`, `src/bin/*`, anything
  outside `src/`, and any file in a crate with a `#[path]` or `include!`.
- **Every name a new item introduces is fresh** where it can reach. A
  private name must not be mentioned in its own module — its file and
  its submodules' files; a `pub(crate)` one anywhere in the crate; a
  `pub` one in the crate or in any crate that depends on it
  (`Reason::AddedNameInUse`). Code that mentions a
  name could resolve to the new item instead of what it resolved to
  before — `use other::*` beside a new `struct Bar`, a new `fn drop`
  shadowing the prelude's, a dependent's `use lib::*`. A `#[component]`'s
  or `stylesheet!`'s name counts as a prefix, since the macro derives
  `<Name>Props`, `__<Name>_hot_impl`, `<name>_style` from it. A file that
  defines the name itself does not count as mentioning it, because a local
  item beats a glob: `const PHONE` beside `use super::*` is safe from a new
  `use icons::PHONE` in the parent. This is a recorded list of each file's
  root items, not name resolution, so it stays conservative: a file with
  an inline `mod`, a `cfg`'d item, a mention through a path
  (`super::PHONE`) or a local value against an import that could be a type
  (`fn Vec` and `use elsewhere::Vec`) still rebuilds.
- **No crate uses an item a patch added to another.** Once patched in,
  a library's new `pub fn` is still missing from the base build's
  metadata. A save that starts calling it from another crate — in a
  later save, or the same one — rebuilds at once
  (`Reason::UsesAddedItem`) instead of failing a patch replay first.

What only the compiled patch can show is checked after the replay,
against the base module, before anything is linked
(`build_web::hotpatch_additive`):

- **A renumbered function pairs with its old name, or the patch is
  refused.** A symbol is a path whose anonymous parts are numbered in
  source order (`{impl#3}`, a `const _`). An item inserted ahead of them
  renumbers them: the patch then compiles an unchanged item to a name the
  base does not have, and a dependent's base code, which calls it by the
  old name, would keep the old copy. Grouped by path with the numbers
  erased, a group holding exactly one function in the base and one in the
  patch is that item, renumbered: its objects are rewritten to define the
  base's name before anything reads them, so the save patches and base
  code reaches the new body through the old name. This covers what macros
  cannot scope, derives and author impls included. Closures, shims and
  generic instantiations that name it pair on their whole path. A group
  that grew or holds several functions cannot be told apart and is
  refused, as is a pair whose signature differs from the base's.
- **No new writable state.** A writable `static` the base does not have
  would get a fresh copy in every later patch, losing its value each
  time. A `thread_local!` or `static` inside a new function's body is
  caught here. `inventory::submit!` nodes are exempt for the reason
  above. Source already refuses the certain ones before the replay: a
  `thread_local!`, a `static mut`, or a `static` of a standard
  interior-mutable type in a new body.

A refusal from either half rebuilds, with the reason in the log, so a
save that cannot be patched costs what it always did. A save whose new
code nothing calls yet (a `pub fn` added for a later save) changes no
function the page runs: its patch can redirect nothing, and the page acks
it without loading anything. `wasm_patch_additive.rs` in `build-web`
compiles and runs each of these cases, including the renumbered method's
stale value an unverified patch would have produced;
`wasm_patch_additive_bench.rs` times an additive save against the
rebuild it replaces.

Wire mode does not take additive patches even with the flag: its builder
does not run the post-replay check, so a new item there still rebuilds.

A decision table, by example:

| Edit | Tier |
|---|---|
| `text { "hello" }` → `text { "goodbye" }` | Overlay patch |
| Add / remove / reorder `text` lines in a `ui!` body | Overlay patch |
| `placeholder = Some("Search…".to_string())` → `Some("Find…".to_string())` (also `.into()`, `.to_owned()`, `String::from(…)`), including inside a `ui!` nested in a closure prop | Overlay patch ([details](./ui-layer.md#what-patches-and-what-rebuilds)) |
| Any other change to a prop's expression inside a `ui!` body | Hot patch |
| `count.get() * 2` → `count.get() * 3` | Hot patch |
| Add a statement, a `let`, a closure | Hot patch |
| Add a `signal()` call | Hot patch (that component's state resets — see below) |
| Edit a free function's body | Hot patch |
| Add a comment or blank line outside a body | Hot patch |
| Change a prop's type, or add a prop | Rebuild |
| Add an item — a `fn`, a type and its impls, a `#[component]`, a `stylesheet!`, a method on an existing type — whose names no existing code mentions | Rebuild — a hot patch with `--experimental-build` on the web ([Adding items](#adding-items)) |
| Rename or remove an item, or add one whose name existing code already mentions | Rebuild |
| Change a `const`'s value (`const HEADLINE: &str = "…"`, an `impl`'s associated const, a trait's default), when only function bodies read it | Hot patch |
| Change a `const`'s value when it is read at compile time: an array length, a const generic, an enum discriminant, a `static`, a `const fn`, an unknown macro, or (premint only) a `stylesheet!` | Rebuild ([Const values](#const-values)) |
| Change a `const`'s type or name | Rebuild |
| Add, change or remove a `struct`, `enum`, `union`, `type` or `const` inside a function body | Rebuild ([Types inside a body](#types-inside-a-body)) |
| Change a `static` / `static mut` / `thread_local!` initializer — at item level or inside a function body | Rebuild |
| Add, remove or reorder a `static` / `thread_local!` inside a function body | Rebuild — the patch pairs a body's statics with the running program's by symbol name ([Statics are the running program's](#statics-are-the-running-programs)) |
| Change an attribute or a doc comment | Rebuild |
| A rule VALUE inside `stylesheet! { … }` (a number, a token, a rule added or removed in any block, including `state`/`breakpoint`/`container`/`compound` blocks) | Hot patch |
| Anything in a `stylesheet!`'s `transitions { … }` (a duration, an easing, an entry added or removed) | Hot patch |
| A `stylesheet!` signature: its name or vocabulary, an axis, an arm name, a `#[default]`, an `override`, a `state`/`breakpoint` key, a `container` threshold, a `compound` condition | Rebuild |
| Any `stylesheet!` edit in a premint session (`dev --premint`) | Rebuild |
| A function body in a library crate of the app's cargo workspace (a path dependency that is a member) | Hot patch — the library AND every workspace crate depending on it are re-emitted ([Workspace crates](#workspace-crates)) |
| A literal in a `ui!` body of such a library crate | Overlay patch |
| The body of a generic, `#[inline]`, `const`, `async` or `impl Trait` fn, or a trait's default method, in such a library crate | Rebuild — its dependents compile that body themselves |
| The body of a `#[server]` / `#[channel]` / `#[subscription]` / `#[sse]` fn, or an item under `#[cfg(feature = "server")]` (in any crate) | Nothing for the client — it compiles only the stub generated from the signature. The server's watcher rebuilds and restarts the server; the page keeps its state. The macro counts when it is written `#[server::server]` or imported from the `server` crate in that module. A signature edit still rebuilds |
| A `const`'s value in such a library crate, read only by its own plain bodies (a `#[component]`, a plain `fn`) | Hot patch |
| A `const`'s value in such a library crate that a dependent reads, or that a generic / `#[inline]` body of the library reads | Rebuild — the dependent copies the old value from the base build's metadata |
| A new item in such a library crate | Rebuild — a hot patch with `--experimental-build` on the web, as in the app crate ([Adding items](#adding-items)) |
| With `--experimental-build`, a later save in ANOTHER crate that starts using that new item | Rebuild — the patch would compile that crate against the base build's metadata, which does not have the item |
| Any other shape edit in such a library crate (a new prop on a shared component) | Rebuild |
| Edit a file of a local package outside the app's workspace (a `[patch]` checkout of the framework), or a `Cargo.toml` | Rebuild |

A few rows the table above does not make obvious, each a limitation of
the overlay tier rather than of hot reload as a whole:

| Edit | Tier |
|---|---|
| A `#[component]`'s literal prop (`Typography(content = "Hi")` → `"Hello"`, `Button(label = "Save")`, also the wrapped spellings) | Overlay patch, shown live with the component's own state kept, when the prop is `Reactive` (the `#[component]` default) and the body reads it in a binding (`text(content)`, a style closure, `.bind(…)`). The call site's literal props reach the component as signal-backed "cells" in a dev build, and the patch writes the cell ([details](./ui-layer.md#component-props-live-cells)). A `#[prop(static)]` prop, or one the body reads once while building (`format!("{}", label.get())`), has nothing live to write: it is rebuilt in place when the props are `Clone`; otherwise the page acks the patch with `refused`, and the dev loop sends the same save again as a hot patch (state carried; a rebuild when the tier is not armed or cannot carry it). An edit is never left waiting for a render that may not come — the log says `the page could not show an overlay edit live; carrying it with a hot patch: …` |
| A literal on a primitive with a trailing `.bind(…)`, `.on_handle(…)` or `.on_mount(…)` (`text { "Hi" }.bind(r)`) | Overlay patch: those only hand out the node's handle |
| A literal on a node with any other trailing chain (`text { "Hi" }.a11y_label("…")`), or on a `#[component]` with one; an edit to a chain itself | Hot patch — the chain is compiled code that could override the literal |
| Add, remove or move a child directly inside an `if` / `match` / `for` body, or edit a pattern or guard | Hot patch — control flow has no node of its own to address. A literal inside the body is an overlay patch |
| Insert a sibling that carries a `style` (or any other dynamic prop) into a `ui!` body | Hot patch — the overlay would need to know the new node's expression is the same compiled code as a neighbour's ("slot aliasing"), which is not built |
| Any edit inside a `jsx!` body | Hot patch — `jsx!` is not on the overlay's split pass: its sites have no descriptor and no tags |

A save that carries BOTH a literal edit and a body edit is one hot
patch, not a patch plus a rebuild: the hot patch re-emits the crate from
source, so the literal arrives with it.

When everything outside the `ui!` bodies is the same, a save is answered "no
UI or code change" only if every site's source is too, apart from formatting
and comments. The archive keeps a digest of
each site's tokens next to its descriptor, and a site whose tokens moved
while its descriptor did not goes to the hot-patch tier.

Some `ui!` edits the overlay refuses: a literal becoming a variable or a
closure (`text { "Title" }` → `text { title }`, a static slot turning
dynamic), or a `ui!` nested inside another site's body appearing or
vanishing (a new site has no compiled tag to address). Those are still
edits inside a function body, so they fall to the hot-patch tier when the
file's shape is unchanged, and rebuild only when it moved (or cannot be
computed). A `ui!` body that no longer parses rebuilds: it would not
compile as a patch either. After a hot patch the decision re-derives that
file's sites from the new source, keys included, because the remounted
tree is built by the patched code and carries the keys of the source it
was compiled from; the next literal edit is an overlay patch again.

## The hot-patch pipeline

1. The initial sidecar build is a "fat" build: `RUSTFLAGS` gains
   `-Csave-temps=true -Clink-dead-code` (and, on macOS,
   `-Cforce-unwind-tables=no`), and a rustc wrapper captures each
   crate's exact invocation to disk. Keeping dead code makes the binary
   large enough that rustc's default unwind tables put more than 16 MB
   in `__eh_frame`, the most Apple's linker can index, and it warns. The
   macOS flag keeps the compact unwind entries that panics and
   backtraces use. A debugger or profiler that stops inside a prologue or
   epilogue of the sidecar may show a wrong caller.
2. On a body-only save the host replays the USER crate's captured
   invocation with `--emit=obj`. Framework crates stay cached, so this
   is one crate's codegen, not the graph's.
3. The objects' references to statics and thread-locals the running
   sidecar already has are pointed at the sidecar's storage
   (`hotpatch::bind`; see [Statics are the running program's](#statics-are-the-running-programs)).
   Then a stub object is synthesized: every undefined reference in those
   objects is resolved back into the running sidecar — a function as an
   absolute-address trampoline, a static or a thread-local's descriptor
   as an absolute symbol.
4. `cc -dynamiclib` links tip objects + stub into `libpatch-N.dylib`.
5. Symbols named `__*_hot_impl` — the inner halves of the
   `#[component]` split — are paired between the sidecar binary and the
   dylib into a `JumpTable`, along with the app root (matched by
   ADDRESS; see below).
6. The table crosses the host↔sidecar pipe; the sidecar calls
   `dev_hot::apply_patch` and tells every live session to re-run.

Everything from step 2 lives in
`crates/tools/build/runtime-server/src/hotpatch/`; the runtime side is
`crates/dev/hot`.

### Statics are the running program's

A patch re-emits whole crates, so it DEFINES every `static`,
`static mut` and `thread_local!` of those crates again, function-local
ones included. Linked as compiled, each would get storage of its own in
the patch: patched code would write one copy while the base code still
running read the other. That is the bug this section exists for —
CrewForge's kiosk stored the report sign-in from a patched screen, and
the request headers, built by code the patch had not redirected, read
"Not signed in".

So before the link, a static the running program already has is BOUND
to it: every reference the patch's objects make to it is rewritten to
reach the program's storage, and the patch's own copy goes unused. Only
a static the program does not have gets storage of its own. The pairing
is `build_runtime_server::hotpatch::statics`, shared by both targets:

- **What is bound:** writable statics — a writable data or zero-fill
  section, and thread-locals. An immutable `static` without interior
  mutability holds no state; it keeps a fresh copy per patch, which is
  what `stylesheet!`'s cache key relies on (above).
- **By symbol name, refused when the name could lie.** A static's symbol
  is its path, and two statics of one name in one scope (two blocks of a
  function, or two expansions of a macro that declares one) differ only
  by a disambiguator counting them in source order; one inside a closure
  carries the closure's index. A body edit that adds such a sibling, or
  a closure ahead of the one a static sits in, renames statics, and a
  name could then match a different static of the program — possibly of
  another type. So statics are grouped by demangled path with every
  disambiguator and closure index erased, and a group whose members do
  not all pair by exact name refuses the patch: the dev loop rebuilds.
  One exception on the server: a dead-stripped binary lacks statics nothing
  live used, such as the unused branch of a `thread_local!`'s expansion. A
  group the binary only holds part of still pairs if the crate's rlib, built
  before the binary's link, compiled exactly the patch's members.
- **Declarations are shape.** `shape_of` keeps every `static` and
  `thread_local!` a function body declares, so adding, removing or
  editing one rebuilds before a patch is built. The pairing above is what
  is left for statics a macro expands to inside a body.

How each target points a reference at the program:

- **Native (macOS arm64, `hotpatch::bind`).** Code reaches its own
  crate's static PC-relatively (`adrp` + `add`) and a thread-local
  through a TLV fixup; a dylib can reach neither at the program's
  address, since ld64 rejects a page-relative fixup to an absolute
  address and a thread-local fixup to anything but its own TLV. Both
  become GOT loads (`adrp` + `ldr` from a slot the stub's absolute symbol
  fills), and a thread-local's slot holds the PROGRAM's TLV descriptor, so
  the patch calls the program's own thunk and gets the program's slot
  for the thread. A thread-local the patch only references (an
  `#[inline]` accessor of another crate's `thread_local!`) goes the same
  way. A load or store folded into the address (`ldr w0, [x8,
  S@PAGEOFF]`, what an optimized build emits) has no GOT form without one
  more instruction, so it refuses the patch; the dev profile builds
  workspace crates at `opt-level = 0`, which always materializes the
  address with an `add`.
  dyld runs a dylib's initializers when it loads it, and the patch's
  copy of a constructor the binary already ran (an `inventory::submit!`)
  would act on the binary's statics a second time — pushing a registry
  node onto the list it already heads makes a cycle. Such an entry is
  pointed at an empty function instead; a constructor new to the binary
  still runs.
- **Web (`build_web::hotpatch_statics`).** The patch's definition of the
  static becomes an undefined symbol, so the references wasm-ld resolves
  through the GOT import `GOT.mem.<name>` (filled with the base's
  address, as for any base static). Code that addressed the static
  relative to the patch's own memory (`i32.const S@MBREL`, then
  `+ __memory_base`) becomes `global.get` of an imported
  `idealyst.static.<name>$idealyst_host`, which the page fills with the
  base's address minus the patch's `__memory_base` (import plan tag 6);
  the addition that follows then lands on the base's static. Only the
  page knows `__memory_base`, which is why the page does the
  subtraction. The page never runs a patch's constructors (its
  `__wasm_call_ctors` is not exported), so none runs twice.

`build-runtime-server`'s `tests/hotpatch_statics.rs` and `build-web`'s
`tests/wasm_patch_statics.rs` run a real base, write its statics, apply a
patch for a body edit, and check the patched function reads them.

### On the web the base module has to be prepared first

A wasm patch is a PIC side module: everything it does not define, it
imports, and those imports resolve against the module already running in
the page. Making a function resolvable there is not the same problem as
on a native target.

**Own mode and hybrid mode.** Most of what follows exists because of
wasm-bindgen, and a framework-only app no longer runs it. Every web build
reads the linked module once (`build_web::own_glue::extract_for_build`):
with no wasm-bindgen metadata in it — no `__wbindgen*` import, no
`__wasm_bindgen_unstable` section — the build is in **own mode** and the
glue pass writes `pkg/` itself; otherwise (wgpu, an app's own web-sys) it
is **hybrid** and wasm-bindgen runs over the glue-stripped module as
before. The CLI must be the version the app's `Cargo.lock` pins. When the
`wasm-bindgen` on PATH is another version, the build installs the locked
one once into `~/.idealyst/tools/wasm-bindgen/<version>/` (`cargo install
wasm-bindgen-cli --version <v> --locked --root …`) and runs that, so projects
with different locked versions share a machine; a PATH CLI that already
matches is used as is. The hot-patch tier in each:

| step | own mode | hybrid |
|---|---|---|
| root every local function in the table (`prepare_base_module`) | yes — a patch reaches every base function through a slot | yes, and BEFORE wasm-bindgen, whose GC keeps only what is rooted |
| forwarding bodies for imports (`__idealyst_shim_*`) | `./__wasm_split.js` imports only | every JS-shim import |
| cast forwarders (`wbg_cast`) / descriptor exclusions (`is_bindgen_internal`) | skipped (`hotpatch_base::Flavor::Own`) | yes |
| wasm-bindgen CLI (`--keep-lld-exports --no-demangle`) | not run | yes |
| stranded `__wbindgen_placeholder__` imports (`wasm_carve::strand`) | not run | yes |
| `command_export` neutralize pass | not run | yes |
| command-export wrappers | every export but `main` unwrapped (reactor semantics) | web-glue's `__glue_*` only |

The served base in own mode is the prepared module exactly as written
to `pkg/`, so its function indices are the linked module's plus the
appended forwarders. A patch's own glue imports are compiled by the page
from their names in both modes (`globalThis.__idealystGlue`, which the
own-mode loader publishes too). An edit that makes an own-mode app start
using wasm-bindgen cannot be patched (its `__wbindgen_placeholder__`
imports have nothing to resolve to); it falls back to a rebuild, which
then builds hybrid. `wasm_hot_patch_e2e` and `dev_events_e2e` assert that
their sessions never ran wasm-bindgen.

The rest of this section describes the hybrid pipeline; own mode is the
same minus the wasm-bindgen steps above.

**wasm-bindgen garbage-collects, and it does not care what the linker
kept.** On the probe crate, rustc linked 2993 functions under
`--no-gc-sections`; wasm-bindgen's own pass cut that to 560, keeping only
what the 12 exports and the element segment reach.

**Exporting more does not help.** `--export-dynamic` takes a module from
~70 exports to ~1700 and still exports no `__<Name>_hot_impl`, because a
private Rust `fn` has internal linkage and is not a dynamic symbol.

So the mechanism is the element table, not the export table.
`build_web::hotpatch_base::prepare_base_module` runs between cargo and
wasm-bindgen and appends every local function to
`__indirect_function_table`. A table entry is a GC root, so wasm-bindgen
keeps the function — and a table index is what the patch wants anyway,
since a wasm `fn` pointer IS a table index.

A JS shim (what an `extern "C"` block under `#[wasm_bindgen]` becomes)
is an IMPORT in the base, not a function, so it has no table slot. Base
prep gives each one a small forwarding body named
`__idealyst_shim_<name>`, roots that in the table, and does NOT export it
(see "No alias exports" below). A patch that calls the shim resolves to
that slot.

The prep prints a census, which is the first thing to read when a patch
fails on an unresolved import:

```text
[build-web] hot-patch base: … 26564 local fns = 2077 already in the table
  + 5851 bindgen-internal + 18636 promoted, + 4043 JS-shim trampolines
  → emitted 24756 slots over 30607 local fns; 4060 symbol aliases
```

"bindgen-internal" are wasm-bindgen's descriptor functions, left out on
purpose. The prep only ever ADDS (`wasm_carve::append`): forwarders go
after the last function and new slots after the last active segment's
last entry, so no existing index moves, every original body is copied as
bytes, and "emitted" is exactly the sum. It replaced a walrus pass that
parsed the whole module into IR and re-emitted it (7–11 s of every warm
CrewForge rebuild; 1.6–2.6 s now, same census) and whose emit-time GC
could silently drop the slots it had just added.

The prepared base also leaves out LLD's `linking` and `reloc.*`
sections and any DWARF. Everything that reads `linking` reads it from
the LINKED module first — the alias map and the data-symbol addresses
below — and past this point its indices name other functions anyway. On
CrewForge that was ~150 MB of a ~310 MB served base, which wasm-bindgen,
the later passes and every page reload each paid for (the page now
fetches 156 MB).

The prepared module is written to a sibling file rather than over
cargo's artifact. Cargo's freshness check is on mtime and does not hash
what it produced, so overwriting in place would leave a later
non-hot-patch build reusing a module with thousands of extra table
entries, considering it fresh, and shipping it.

### `-Clink-dead-code` is not available on wasm

It is the flag that would make rustc emit every monomorphization rather
than only the reachable ones, which is what the native pipeline uses. On
wasm it panics wasm-bindgen 0.2.128 outright:

```
wasm-bindgen-cli-support-0.2.128/src/descriptor.rs:324
index out of bounds: the len is 0 but the index is 0
```

Measured both with and without `--export-dynamic`; the flag alone is
enough to trigger it. The consequence is that a patch referencing a
function rustc never codegened fails to link — which is loud, and falls
back to a rebuild.

### What the base module has to survive

Rooting every function in the element table is what makes the tier work,
and in a hybrid build it drags three wasm-bindgen behaviours along with it
(own mode has none of them). Each cost a
non-booting page before it was understood, so each is worth naming.

**wasm-bindgen's descriptor imports.** Keeping every function alive keeps
the descriptor machinery alive, and wasm-bindgen emits no JS binding for
the `__wbindgen_placeholder__.__wbindgen_describe` it calls — the page
dies with "Import #0 __wbindgen_placeholder__: module is not an object or
function". Leaving the functions that reach it unrooted does not work:
transitively that is a third of the module (`Closure::wrap` calls a
`describe` function, so every event handler goes with it) and patches
then fail to link against `<u32 as Display>::fmt`; one hop misses the
survivors. So everything is rooted and the leftover import is given a
local `unreachable` body afterwards. A descriptor function is never
called at run time — wasm-bindgen has already read what it describes — so
the trap is unreachable, and loud if it ever is not.

**No alias exports.** An earlier design exported each `__wbindgen*`
function a second time as `__saved_wbg_<name>` so a patch could import it.
wasm-bindgen deletes the ORIGINAL export and then looks up "the export
name for this function" to generate its JS, found the alias, and emitted
`wasm.__saved_wbg___wbindgen_exn_store.command_export(idx)` — not a
function. Every handled error threw, during boot. The table is the single
mechanism; a patch reaches these through their slot.

**Exception handling.** wasm-bindgen's catch-wrapper transform emits
real exception handling once its machinery is kept alive, and walrus
0.23's parser had no `EXCEPTIONS` feature — the next pass could not read
the module at all. The passes after wasm-bindgen are wasmparser /
wasm-carve streaming passes now, parsing with the default features, which
include exceptions; wasm-bindgen 0.2.128 also imports `WebAssembly.JSTag`
as a tag, which wasm-carve reads and splits.

**One function, several symbol names.** A patch resolves everything it
did not recompile by mangled name, and the base's names come from the
custom `name` section, which keeps ONE name per function. The linker
knew many functions by more than one: 949 of them in the lab's base, 4,060
extra names in all. Two causes, both in every ordinary app:

- `usize` is `u32` on wasm32, so the precompiled `core` defines
  `<usize as Display>::fmt` and `<u32 as Display>::fmt` as one function.
  No opt level changes this.
- LLVM's merge-functions pass folds identical bodies in dependencies
  built at `opt-level = 3`, which is what `--dev-opt optimized` gives
  them. `<Element as IntoElement>::into_element` and
  `<Element as IntoSceneElement>::into_scene_element` are both
  `{ self }`, so they become one function.

Looked up by name-section name alone, both looked absent, and every
ordinary body edit was refused. `build_web::hotpatch_aliases` reads
`alias → canonical` out of the `linking` section's symbol table (this is
what `--emit-relocs` on the base is for) and writes it next to the base as
`<app>.aliases.tsv`. It has to be read from the LINKED module, before base
prep: base prep drops the `linking` section, and in a hybrid build
wasm-bindgen renumbers functions anyway. The map is name to name, so renumbering cannot make it
stale. `BaseIndex` and the jump table both consult it.

The base's statics are read the same way, into `<app>.datasyms.tsv`
(name → address: the symbol's segment offset plus its offset in it). A
patch imports a static as a `GOT.mem` global or, for one it addressed
relative to its own memory, an `idealyst.static` global
([Statics are the running program's](#statics-are-the-running-programs)),
and this file is where its address comes from.

An import that still cannot be resolved is reported with which of the two
opposite fixes applies: "the base HAS this function but it is not in the
table" (a rooting bug) or "the base does not contain this function at
all" (it was never codegened, so no rooting pass could keep it).

**The patch keeps one start function.** wasm-ld makes
`__wasm_apply_global_relocs` the start function of a `--pie` module. It
adds `__table_base` to every `GOT.func.internal.*` global, which is the
address of a function the PATCH defines and can only be written relative
to the patch's own segment. `hotpatch_prepare` drops any other start
function (it would run before the jump table is committed) and exports
the relocations for the loader instead; an earlier resolver used to drop
this one too. Then walrus's GC removed the function, those globals stayed
relative, and the first render against a patch trapped with `null
function` in `core::fmt::write`, where a `format!` argument's formatter
pointer was 0. That start function is kept now, and so is the wrapper
wasm-ld emits instead when the patch has any zero-initialized static:
`__wasm_start`, calling `__wasm_apply_global_relocs` and
`__wasm_init_memory` (which zero-fills the patch's own `.bss`). Any other
start is dropped, and `__wasm_apply_global_relocs` is then exported so the
loader still runs it.

### Each app gets its own web target dir while the tier is armed

Ordinary web builds share one `target/idealyst-web-<config>` directory
across every app of a framework checkout, so sibling apps reuse
dependency builds. With the hot-patch tier armed the key also carries
the project, and each app builds in a directory of its own.

A patch replays the app crate's captured rustc invocation minutes after
the build that captured it, outside cargo's lock, against whatever
`.rlib`/`.rmeta` files are on disk by then. In a shared directory another
app's build rewrites some of them in place: `backend-web` ships a cdylib,
so cargo gives its rlib no hash suffix and every app writes the same
`libbackend_web.rlib`. With the lab and CrewForge sharing a directory,
CrewForge's patches failed with "can't find crate for
`crewforge_ui_shared`" (rustc's locator log: `video -> backend_web:
Rejecting via hash`). The captured invocations live under the same
directory and separate with it. The cost is one cold framework build per
app the first time the tier is armed.

### Same-named apps in a shared web target dir

Sharing is safe for dependencies: cargo hashes a path dependency outside
the app's workspace (every framework crate) by its absolute path. It is
not safe for the app crate itself. Cargo hashes a path package by its path
relative to its own workspace root, so two projects that each sit at their
own workspace root with the same package name and version get identical
unit hashes, and the second one's build finds the first one's units fresh
and ships the first app's code (#3777: two arena calibration apps both
named `design_judgment_0`).

Each web target dir therefore records, per package name, the canonical
path of the project that last built it
(`<dir>/.idealyst-app-owners/<name>`, `build_web::app_owner`). A build
locks that record until its cargo build finishes. When the record names
another project, or is missing, the build first runs `cargo clean -p
<name>` against the dir, which removes only that package's units (lib,
bin, build script, incremental cache). Dependencies stay shared and no new
directory appears. Alternating two same-named projects costs one app-crate
rebuild per switch, and the first build of each app after this change
rebuilds its crate once. A dev session's resume (`build_web::restage`)
refuses when the record does not name its project, and falls back to a
build.

`CARGO_TARGET_DIR` is not consulted for any of this. Honouring it would
not remove the collision, since two same-named apps in one target dir
still collide, and where the CLI puts its builds is decided for every
platform at once (`FrameworkSource::cargo_target_dir`).

### Builds trim their own superseded output

Every rehash of a crate (a framework release, `cargo update`, a feature
change) leaves the old units and a dead `<crate>-<hash>/` incremental cache
behind — cargo never deletes a unit it stopped using, and rustc only cleans
inside the hash it is compiling. After each successful build the web pipeline
records the units the build consisted of under the app's name
(`<target>/wasm32-unknown-unknown/<profile>/.idealyst-live/<app>.json`) and
removes every unit and `incremental/` cache no app's record names
(`build_ios::target_gc`) — in-tree examples share one `idealyst-web-<key>` dir
per config, so the prune keeps the union of their records. A record not
refreshed in 30 days stops counting (`build_web::WEB_RECORD_TTL`). The replay's
`incremental-hotpatch/` can't be recorded (rustc writes it outside cargo, and
the two dirs can't be merged: the replay compiles with different tracked
flags, so each would discard the other's cache), so it keeps its newest cache
per crate (`build_web::WEB_HOTPATCH_INCREMENTAL_KEEP`). A profile whose build
is running is skipped. The dev server's build (`idealyst-dev-server`, shared by
every app of a workspace) and the MCP catalog's (`idealyst-mcp`) record and
prune the same way; a `--shared-target` server build never prunes.

Inside a cache that stays, rustc keeps two sessions from a crate's second
compile on: the one it just wrote and the one that was copied from, which
nothing reads again and which rustc only deletes when that crate next
compiles. Each has its own dependency graph and query cache, so the dead one
is close to half the cache (CrewForge's web build: 2.2 GB of a 4.9 GB
`incremental/`, 2.0 GB of a 4.6 GB `incremental-hotpatch/`). The same prune
removes it, and so does every replay once it finishes, in the incremental dir
it compiled into (`target_gc::prune_superseded_sessions`): under the session's
own rustc lock, never the newest session, never one still `-working`.

Each app's dev and release builds, with and without the tier, record the
key of the `idealyst-web-<key>` dir they last used
(`<target>/idealyst-web-keys/`). When a config change moves a slot to a
new key, the dir it used before is removed, unless another slot still
records it (then only the app's unit record there is dropped) or a build
holds its lock. `idealyst clean --stale` sweeps the web dirs no slot records
(including those built by a CLI from before the records) and legacy dirs, and
prunes every recorded target dir — web, dev server, catalog, the wrappers'
private targets — by its records; a dir built before the records existed
falls back to keeping the newest unit and incremental caches per crate.

Each successful web build also limits the target root to the current
`idealyst-web-<key>` and the most recently used other key. Older keys
held by a running CLI session or Cargo build survive until an idle sweep
on a later build. This limit also applies to keys with slot and configured
records. Returning to an evicted key rebuilds its dependencies.

A dir no build returns to (an isolated session's copy under `target/isolated/<key>/`, a checkout you
stopped working in) is found another way: every recorded build lists its
target dir in `~/.idealyst/build-dirs/` with when it was last used and its
size (`build_ios::build_dirs`), and a dir unused for 30 days is removed the
next time any build on the machine re-measures (hourly at most per dir).
`IDEALYST_BUILD_DIR_TTL_DAYS` sets the age (`0`: never);
`IDEALYST_BUILD_BUDGET_GB` adds a budget over every listed dir together,
taken least recently used first and never from a dir used in the last day,
which may be a running session's. `idealyst clean --builds` prints the list
and `--older-than` / `--budget` apply either rule on demand. A removal holds
every cargo build lock in the dir, and a listed path that is not a cargo
target dir is never deleted.

### The session pins the `idealyst` binary

A hot-patch build sets `RUSTC_WRAPPER` to the running `idealyst`
executable so every crate's rustc invocation is captured. Cargo re-runs
that path for each crate, so rebuilding or deleting the binary while a
session is live breaks the session's next build with

```text
could not execute process /…/target/debug/idealyst
```

Restart the session after rebuilding the CLI. The same applies to
`cargo clean` on a workspace whose `target/` holds both the binary and
the session's web target directory.

### A patch redirects only what differs from the base

A patch re-emits whole crates, but its jump table redirects only the
functions whose code differs from the base's, plus every function that
reaches one of them by a direct call, by taking its address or through a
vtable, up to the component (or the [app root](#the-app-root-is-a-hot-entry))
whose rebuild reaches it. The table is a map only
`dev_hot::call` reads, so every other call in base code runs the base's copy:
without this, a body edit that runs in a closure a component only boxes (a
reactive `text`, an `on_click`) reports a patch and changes nothing. Slots are
not overwritten instead, because a closure built by base code that outlives the
rebuild could then run a new body against captures of an old layout. The link
keeps only the object files those need. A
one-line edit in a crate ~30 others depend on used to redirect 32,195
functions (CrewForge); on `examples/welcome` an app-crate edit that used to
redirect 653 redirects 4.

"Differs" is decided per function, against the background seed's replay
of the crate's base sources (see
[What a save costs on the web](#what-a-save-costs-on-the-web)): each
function's body is digested with every relocation replaced by what it
refers to, data by content. A seed counts as the crate's baseline only when
the crate's sources on disk matched the base both before and after it ran.
A crate the patch only carries whose seed never delivered a baseline (a
save took it off the queue, or landed while it ran) gets one from the
patch's own replay of it, when that replay compiled exactly the base's
sources: the key the base was seeded with, which the disk still holds.
The filter is off for a patch, which then redirects every function as
before, when an EDITED crate in it has no baseline (it was edited before
its seed ran — the log names it, once per base), when an object cannot be
digested, and when the trimmed patch would leave a redirected function
without its table slot or pair nothing. The `[hotpatch]` line's `diff`
step is the digest time.

### The app root is a hot entry

A jump table redirects a function only where the page calls it through
`dev_hot::call`: a component's `__<Name>_hot_impl`, and the app root.
`idealyst::entry!` boots through `glue::__hot_root(app, app)`, which calls
the root through the table, and a patch that changes anything the root
reaches redirects the root too. So a root written as a plain `pub fn app()`,
and the plain functions it calls (an `effect!` or a `spawn_then` callback
set up there), patch like a component's body: the rebuild after the patch
runs the root again, and with it the new code.

Nothing in the patch takes the root's address, so the patch has no table
slot for it. The build exports it instead (`--export=<root>`), lists it in
the plan's entries (plan version 4), and the page puts the export in a
fresh slot and redirects the root's base slot there. `__hot_root` takes the
root twice, once by its own function type: the base's instantiation is then
named after it (`__hot_root::<my_app::app>`, re-exports resolved), which is
how the build finds the root.

A change that the page reaches only through code nothing calls through the
table, such as the root of an app that boots without `entry!`, would leave
the page running its old body there while the patch reported itself as
applied. The build refuses such a patch and the session rebuilds; the log
names the function and where its callers end: ``hot patch: `my_app::boot`
changed, and it runs on a path from `my_app::app`, which nothing re-runs
through the hot patch table``. The check starts from functions the patched
crates' own source defines (a framework generic instantiated there can
digest differently with no edit), and a path counts only when it tops out at
a plain function: not at `scene_app` (the runtime-server seam, never called
on the web), not at a constructor (the page runs a patch's constructors when
it loads it), and not at a trait or inherent method the framework dispatches
to (`<T as BuildElement>::build`), which is macro glue that only a shape
edit changes.

### The page supplies the patch's imports

A patch linked `--pie --experimental-pic` imports everything it does not
define — on a CrewForge screen crate, 3,462 base functions (most of them
private, so not exported), 106 `GOT.func` function addresses, 4
`GOT.mem` data addresses, and a handful of base exports and wasm-bindgen
names. subsecond's loader supplies a patch one namespace, `env` (the
base's exports plus `__memory_base`/`__table_base`), so the dev loop used
to REWRITE the patch until it needed nothing else: every import became a
local stub `call_indirect`ing the base's table slot and every `GOT` import
a constant. Each of those renumbers the module, so walrus parsed and
re-emitted the whole patch — 0.7 s of every save on a Mac, 1.0 s in the
devcontainer, on a 27 MB patch.

Now nothing is rewritten. `build_web::hotpatch_prepare` reads the imports
(milliseconds) and decides where each comes from — a base export, the
function in a base table slot, a `GOT` value, or a function that throws —
and appends that decision to the module as the `idealyst.hotpatch` custom
section, one entry per import in import order. The page's own loader
(`backend_web::hot_patch::load`) pairs it with
`WebAssembly.Module.imports(module)` and hands each import its value:

- a base function goes in as ITSELF (`table.get(slot)`), so a `fn`
  pointer the patch takes compares equal to the base's, and a call into
  the base is a direct call rather than the old stub's `call_indirect`;
- because a function import of the wrong type fails the WHOLE
  instantiation (the stub only trapped when called), `BaseIndex` records
  every slot's signature and a disagreeing import becomes a throwing
  function instead;
- a wasm-bindgen descriptor, which only runs at bindgen time, is a
  throwing function naming what it is;
- a wasm-bindgen intrinsic that run-time code calls and the CLI lowers
  to a constant at every call site (`__wbindgen_externref_statics_end`,
  wasm-bindgen ≥ 0.2.130, inlined from `JsValue`'s `Clone`/`Drop`) is
  NOT a descriptor: base prep gives it a trampoline
  (`hotpatch_base::is_bindgen_constant`), which the CLI lowers like any
  other call to `i32.const <value>`, and the patch imports that slot.
  Planned as a trap, the first `JsValue` drop in patched code threw;
- a **web-glue import** (`./__idealyst_glue.js`; backend-web's own
  bindings, see `docs/proposals/own-web-bindings.md`) carries its JS in
  its import name, so the page compiles it
  (`__idealystGlue.compileImport`, a dev-only `new Function`) — a patch
  may call a binding the base never linked, and nothing is declared
  ahead of time. The patch's `__idealyst_glue` records (the web-glue
  runtime, `js_module!` sources) are registered first; one that CHANGES a
  module the page already has fails the apply, which reloads the page,
  because the old module may already have run. Plan version 2 added this
  tag.

Two edits remain, both byte-level splices that renumber nothing. A
wasm-bindgen cast the patch defines itself (a crate building its own
`Closure`) has its one raw body replaced by a forward to the base's
forwarder for it — the raw body passes its OWN address to
`__wbindgen_describe_cast`, so no import can be bound instead, and
`wasm-ld --wrap` crashes lld under PIC. A start function that does more
than relocate is dropped and `__wasm_apply_global_relocs` exported (see
above).

The loader also reserves only the patch's data — `dylink.0`'s mem-info —
where subsecond grew memory by the whole module's byte length on every
save.

Measured on CrewForge (Mac, arm64), the `resolve` step of the `[hotpatch]`
line: the projects crate's patch (10,155 functions redirected, ~3,600
imports) went from ~700 ms to 41–56 ms; the landing crate's is
5–12 ms. The page applied every patch and rebuilt the tree with state
carried and no reload.

Loading the patch ourselves means committing the jump table ourselves,
and subsecond's commit is private (in 0.7.9 and 0.8.0-alpha.1). So on
wasm `dev_hot` owns the table and the hot-call dispatch (`dev_hot::table`:
look the `fn` pointer up, call the patched one on a hit), and
`dev_hot::commit` installs a loaded patch's table. Native keeps subsecond,
whose dylib patches link against its table.

### The jump table is indices, not addresses

A native entry pairs two addresses. A wasm entry pairs two
`__indirect_function_table` indices, found by composing the custom `name`
section (function index → name) with the element segments (table index →
function index). `build_web::hotpatch_wasm::build_jump_table` does that.

A key is an ABSOLUTE index in the base's table; a value is an index
RELATIVE to the patch's own element segment, because the loader grows
the table and rebases the patch's entries by the grow's return — which is
what the `__table_base` global the patch imports resolves to. Which is
also why a segment whose offset is `global.get` (every PIC patch) folds
to zero rather than being skipped.

### The web save loop

Armed by `idealyst dev --web` in local mode, and only when the splitter is off
(`--split` stands the tier down: it moves functions into lazy chunks and
renumbers the main module's table, so a patch built against the base pairs
with the wrong slots or with nothing). Splitting is off by default in dev,
so the ordinary session has it.

1. The base build sets `RUSTC_WRAPPER` to the `idealyst` binary, so every
   crate's exact rustc invocation is captured to
   `target/…/idealyst-hotpatch/captures/`.
2. A save that `overlay_decide` calls `HotPatch` — a change inside function
   bodies — goes to `build_web::hotpatch_build::WasmPatchBuilder` instead of
   a rebuild.
3. The builder replays the captured invocation of each crate the patch
   re-emits — the edited crate, its workspace dependents, and every crate
   patched since the last rebuild ([Workspace crates](#workspace-crates))
   — with `--emit=obj -Crelocation-model=pic`, concurrently, links those
   objects alone into one module with `wasm-ld --pie --experimental-pic`,
   decides where each import comes from and appends that plan to the
   module ([The page supplies the patch's imports](#the-page-supplies-the-patchs-imports)),
   and pairs the two tables.
4. The patch module is written into the served bundle's
   `pkg/hotpatch/patch-N.wasm`, and the dev loop pushes an SSE `hot-patch`
   event carrying `{url, table}`.
5. The page's livereload script calls `window.__idealyst_hot_patch`, which
   loads the patch — supplying its imports from the plan — commits its
   jump table, and rebuilds the tree against it.

   A page that loads AFTER a patch — a refresh, a second tab, a
   reconnect — loads the base bundle, which no patch rebuilds. The stream
   hands it what the base lacks right after the baseline generation
   (`ReloadSignal::connect_snapshot`): every overlay patch since the base
   was staged, in order, and the newest hot patch only (it re-emits every
   crate patched since the rebuild, so it carries the older ones' code,
   whose modules the builder has deleted). Before, the page silently ran
   the pre-edit code while the session reported the edit applied —
   measured on CrewForge: 26 elements patched in the live tab, 0 after a
   refresh. The script queues patches until the bundle has booted and
   published its appliers (a replay reaches the page before its wasm is
   up; applying at once found no applier and reloaded into the same
   replay, for ever), skips a patch it already took (each carries
   `id: <session>:<seq>`), and reloads when the stream it reconnected to
   belongs to another session — the generation restarts at 1 every
   session, so only the session id can tell a page left open across a
   restart that the bundle it runs may not be the new session's.

   The replay ends with a `replayed` event, and a dev bundle holds its
   first mount until it arrives (`backend_web::hot_patch::before_first_mount`):
   it publishes an applier that only loads and commits, asks the script
   through `window.__idealyst_replay_ready`, and mounts once the replay
   is over and every replayed patch has loaded. The tree is built
   against the patch, so nothing is rebuilt under the user: a rebuild
   remounts every input, and `hot_state` carries only signals from the
   first build walk, so a form behind a navigator lost what was typed
   into it. While the bundle boots (`window.__idealyst_booting`) an
   overlay patch waits for its applier; one queued ahead of a hot patch
   is dropped, since the hot patch is compiled from that edit's source.
   A stream that never sends the marker releases the mount after 2 s.

   Patched code that throws — during that first mount or a later
   rebuild — is caught (`hot_patch::guarded`) and reported where an
   agent looks: the console, the Robot's `get_logs` (source
   `hot-patch`) and a failed `hot_patch` ack. Uncaught, it unwound out
   of the replay's ready callback (which only printed it) or the async
   executor: a blank page the Robot listed as connected with empty logs.
   A failed `hot_patch` ack takes the hot patch out of the replay (`ReloadSignal::page_ack`), so no
   reload — and no later session resuming the base — is handed it
   again, and the session rebuilds once so the source still reaches the
   page.
6. Once the rebuilt tree is mounted, the page reports back — a `POST` to
   `/__idealyst/ack` with how many functions were redirected and how many
   signal values were carried — and the session records it as a
   `page_ack` event. An overlay patch, a reload and a failure are acked
   the same way, so the terminal knows a save LANDED, not only that it was
   sent. See [Watching a session](#watching-a-session).

Every step reports a failure that names what it could not do, and every
failure falls back to the rebuild-and-reload the save would otherwise have
got. A patch that half-applies is worse than no patch: the page keeps
running and dispatches through a table pointing somewhere arbitrary.

### What a save costs on the web

Measured 2026-09-23 on an M-series Mac, `--dev-opt optimized` (the
default), save to the new pixels on screen: the shell timestamp of the
write, against a `MutationObserver` (or a computed-style poll) in the
page that records when the new content appears. "Builder" is the
`[hotpatch]` log line's total: replay, link, resolve, jump table.

Both tables were measured while the watcher still waited out a 400 ms
quiet window before every build. That wait was removed on 2026-09-28
(see **Before the replay starts** below), so each "save → on screen"
figure here is about 400 ms higher than a save costs now. The "Builder"
column is unaffected.

| App | Save | Save → on screen | Builder | Page state |
|---|---|---|---|---|
| Lab (small) | body edit, first of session | 1.57 s | 0.68 s | kept, no reload |
| Lab | body edit, warm | 0.84 – 1.17 s | 0.26 – 0.59 s | kept, no reload |
| Lab | `stylesheet!` value edit | 1.31 – 1.97 s | 0.36 – 0.83 s | kept, no reload |
| Lab | shape edit (add a prop) | 6.0 s (rebuild + reload) | – | reset |
| CrewForge (large) | body edit, first of session | 34 s | 29 s (rustc 26 s, cold replay cache) | kept, no reload |
| CrewForge | body edit, later | 8.6 – 9.8 s | 7.9 – 9.1 s (rustc 5.9 – 6.8 s, resolve 1.4 – 1.6 s, link 0.4 – 0.6 s, jump table 0.09 s, strip + write 0.02 s) | kept, no reload |
| CrewForge | rebuild with the tier armed, after patches | 38.6 s (cargo 15 s) | – | reset |

Workspace crates, measured 2026-09-24 on the same machine under heavier
load (a VM using ~1.4 cores, load average 8–12), so compare rows within
this table rather than with the one above:

| App | Save | Save → on screen | Builder | Page state |
|---|---|---|---|---|
| Lab + `lab-shared` | library body edit, first of session (library and app replayed side by side) | 1.24 s | 0.70 s (lab-shared 0.55 s, app 0.57 s) | kept, no reload |
| Lab + `lab-shared` | library body edit, later (app reused) | 0.93 s | 0.38 s | kept |
| Lab + `lab-shared` | library `stylesheet!` value edit (the app's `view(style = SharedPanel())` too) | 1.08 s | 0.56 s | kept |
| Lab + `lab-shared` | app edit after library patches (library carried, reused) | 0.95 s | 0.44 s | kept |
| Lab + `lab-shared` | literal in a library `ui!` body | 0.49 s | overlay, 2 ms | kept |
| Lab + `lab-shared` | library shape edit (new prop) | 7.7 s (rebuild + reload) | – | reset |
| CrewForge | `crewforge-ui-shared` body edit, first of session | 13.1 – 14.4 s | 12.3 – 13.6 s (ui-shared 2.1 – 3.6 s, app-main 8.8 – 9.5 s, concurrently) | kept, no reload |
| CrewForge | `crewforge-ui-shared` body edit, later (app-main reused) | 4.7 – 11.0 s | 3.9 – 10.0 s (ui-shared 1.3 – 5.6 s, resolve 2.1 – 3.1 s) | kept |
| CrewForge | `crewforge-main` body edit after ui-shared patches (ui-shared reused) | 15.9 – 20.9 s | 14.9 – 19.6 s (app-main 10.1 – 12.9 s, resolve 3.7 – 5.7 s) | kept |
| CrewForge | `crewforge-ui-shared` shape edit (new prop on `TeamAvatar`) | 59.4 s (rebuild + reload; cargo 29 s) | – | reset |
| CrewForge | rebuild after an app-main shape edit | ~40 s (cargo 13–15 s); only `crewforge-main` compiles | – | reset |

A ui-shared save is the cheaper of the two on CrewForge once the app
crate has been replayed once: the library is a third the size, and the
app's objects are reused.
| CrewForge | rebuild, tier not armed (reference) | ~23 s | – | reset |

On the page itself a patch applies in about 0.35 s even on CrewForge
(fetch, instantiate, 21,341 functions redirected, the tree rebuilt).
Most of the rest is the replayed rustc. Its floor is a no-edit replay,
about 5.4 s on CrewForge offline (`-Ztime-passes`): macro expansion 1.95 s
(`ui!` 0.61 s over 2,303 calls, `#[component]` 0.48 s over 213, now about
half that, `stylesheet!` 0.20 s), encoding this crate's metadata 0.9 –
1.25 s (an `rlib` always encodes it, and rustc has no switch to skip it;
a `staticlib` crate type skips it but costs more in codegen), persisting
the incremental cache 0.6 – 1.1 s, mono collection and partitioning
about 0.9 s. Type checking, borrow checking and codegen of the one
changed unit are each under 0.3 s.

The base is indexed once per base build, right after it is built, on a
thread of its own (the next save does not wait for it; the first hot
patch joins it), and the builder keeps the base's slot map rather than
re-reading the module per patch. Preparing the base reads cargo's module
once, and its symbol tables (aliases, data symbols) are read on their own
threads beside the glue extraction and the prep.

**The replay cache is seeded after every base build.** A replay has its
own incremental directory, which the base build never fills, so the
first patch of a session used to compile every crate it re-emits cold:
45.7 s of a 49.4 s first save in a fresh devcontainer for the app crate,
and 30.5–35.0 s for the first patch of a library crate with ~30
dependents (the slowest dependent alone 32.6 s), where later patches took
3.6 s. Right after the base is indexed, every crate of the workspace is
replayed once in the background with no edit, while the page loads: the
app crate first, then the crates the most edits would re-emit (those
depending on the most workspace crates). A rebuild pauses the running seeds before its cargo starts —
left running, they competed with it and read rlibs it was rewriting
(`E0463`) — and a failed rebuild resumes them. One line says when it is
done:

```text
[hotpatch] replay cache seeded for 31 crate(s) in 38412 ms, slowest `crewforge_screen_projects` 32610 ms
```

Each seed's objects are kept under the crate's source digest, so a patch
that only CARRIES a crate (every dependent of an edited library) reuses
them and replays nothing but the edited crate. Seeds run a few at a time
(a quarter of the cores, at most four; `IDEALYST_HOTPATCH_SEED_JOBS=<n>`
overrides it) at the lowest CPU priority, and a save always comes first:
the seeds of crates it carries unchanged are waited for (killing one
would only make the save replay it cold); one of a crate the save EDITED
is killed and not queued again, since it compiled sources that are gone;
the others are killed and seeded again after the patch. Waiting for
seeds is the patch's `seed-wait` step, apart from its `cargo`.
Two replays of one crate never run at once. Measured on CrewForge with
the app crate seeded alone: first save 39.1 s save to screen (rustc
34.4 s) without the seed, 18.3 s (rustc 11.7 s) with it.
`IDEALYST_HOTPATCH_NO_SEED=1` turns seeding off, for A/B timing.

**Before the replay starts** about 70 ms passes: the file watcher's
50 ms debounce, then reading and deciding. There is no quiet window any
more. One used to wait 400 ms for the filesystem to go quiet before
every build, so that a multi-file save (format-on-save writing twice, a
refactor across files, `git checkout`) became one build. That was half
of a small app's whole save: on the lab, save to replay start was
~476 ms and save to a built patch ~621 ms.

Now the work starts as soon as the first batch arrives. If another save
lands while it runs, the watcher starts over on every file changed
since, so a burst still ends in ONE applied result, built from the final
contents. The work in flight is handled per tier:

- **Overlay patch**: decided in milliseconds. It is dropped, and never
  pushed, if a save lands before the push.
- **Hot patch**: its replays are killed (`replay::run_rustc_emit_obj_cancellable`).
  That is safe: rustc only finalizes an incremental session on success,
  the next replay loads the newest finalized one, and rustc deletes the
  dead `-working` directory once it is 10 s old. Each replay's object dir
  is emptied first, the killed crate's cached objects are dropped, and no
  patch file is written. A patch that finished anyway is not pushed. The
  archive scan running beside the replays asks the same question between
  files and stops too, writing nothing
  (`Workspace::scan_read_cancellable`). Before it did, the abandoned
  attempt waited out the whole crate's scan before the restart could
  begin: 1.4 s on CrewForge's projects crate.
- **Rebuild**: not killed. It writes the served bundle in place, and
  killing it mid-packaging would leave a half-written bundle. Killing
  cargo would also orphan its rustc processes. So it runs to the end, no
  page is reloaded onto it, and the restart rebuilds (incrementally) and
  reloads once. Until it does, the save stays on the rebuild tier: a
  patch decided against the new bundle would reach a page still running
  the old one.

Only a batch that changes something is a save. The watcher keeps a
digest of the last bytes it saw of each file (`SeenContent`), and a batch
naming only files whose bytes have not moved is dropped: it supersedes
nothing and starts no work. Some setups report one save as two batches
(CrewForge's devcontainer did, on every save), and the second used to
throw away the hot patch the first had started. Measured there on the
projects crate, a save followed by an identical rewrite 80 ms later went
from "superseded after 1375 ms" and a restart to one patch, 3.9 s save to
patch instead of ~5.2 s. A real second save 300 ms in now restarts after
313 ms. The flip side: rewriting a file with the same bytes (`touch`, a
save with no edits) does nothing; change the file to force work.

Each overtaken attempt emits `superseded` (see
[Watching a session](#watching-a-session)). Supersession only applies
within `MAX_COALESCE_MS` (3 s) of the burst's first batch, judged by when
the newer save arrived. So a steady stream of writes still gets built:
after 3 s, the work in flight is applied, and later writes are the next
save.

Measured on the lab (`dev --web`, local mode, a one-token body edit, seven
saves):

| | before | after |
|---|---|---|
| save → replay start (`decided`) | 476 ms | 70 ms |
| save → patch built | 621 ms | 228 ms |
| two saves 150 ms apart: last save → the one applied patch | ~620 ms | ~210 ms |

The patch itself is linked `--strip-debug`, since the served module
never carried DWARF.

**The served patch has no names.** A patch's `name` section is more than
half of it (33 of 60 MB on CrewForge; it carries no DWARF). The jump
table pairs BY NAME, so it is built first, and then the `name` and any
`.debug_*` sections are cut out of the bytes (3 ms; nothing is parsed
and re-emitted). The page fetches 26.6 MB instead of 59.7 MB: fetch
38 ms instead of 111–228 ms, compile 28 ms instead of 36–45 ms, and the
time from a built patch to the pixels drops from ~0.92 s to ~0.73 s.
Only the newest two served patches are kept (the older ones filled the
staging dir: 228 MB after four CrewForge saves).

What that costs is function names in a stack trace through the patch.
The named module is kept on disk as `last-patch.named.wasm` beside the
build's `idealyst-hotpatch/captures`, and `IDEALYST_HOTPATCH_KEEP_NAMES=1`
serves it instead, for a session where a trace has to be read in the
browser.

**Why the replay is not the whole crate.** rustc forces
`codegen-units=1` when the emit set contains an object-like output and no
count is given. Cargo's build (`--emit=link`) gets the incremental
default of 256, but a replay that just swapped in `--emit=obj` compiled
the crate as ONE unit, so any edit re-codegened all of it: 40–46 s for a
one-token edit, 63 s for one that shifts lines. `replay::replay_args`
passes `-Ccodegen-units=256` (7.4 s and 6.4 s). It also gives replays
their own incremental dir, `<dir>-hotpatch`: the base build and a replay
differ in tracked options, and rustc discards a cache whose options
differ, so a shared directory made each compile cold after the other.
Replay objects go to a private directory emptied first, because with many
units their names are hashed and would otherwise accumulate.

The rebuild with the tier armed costs more than an ordinary one: base
prep, a larger wasm-bindgen run (every function is rooted), the
stranded-import pass and the base index. None of them builds walrus IR
any more. On CrewForge (430 MB linked, 156 MB served) they were, as
walrus passes, base prep 7–11 s, the stranded-import pass 5.4–6.5 s
(19–25 s in the container) and the base index 4–6.5 s in the background;
as streaming passes, base prep 1.6–2.6 s and the stranded-import pass
~1 s (`wasm_carve::strand` renumbers the function index space and
re-encodes the code on every core), base index 1.5 s. wasm-bindgen also ran with
`--keep-debug`, which kept nothing — base prep had already dropped the
DWARF — and cost it 6 s (11.7 s vs 5.7 s, byte-identical output).

**Memory.** On CrewForge the CLI's peak RSS during base prep was about
3.7–5 GB while base prep was a walrus parse of the module; the streaming
passes that replaced it hold the module's bytes and one output instead of
an IR of every body. The default memory cap is 4096 MB, and sessions
exceeded it. So any session with a web target — the
hot-patch tier, `--split`, or neither, since every rebuild parses the
module once in-process — raises its own cap to half of the machine's
memory (the cgroup limit, inside a container that has one), never below
4096 MB, and says so once:

```text
[idealyst] memory cap: 16384 MB RSS for the web build (half of this machine's memory, never below 4096 MB; IDEALYST_MEMORY_LIMIT_MB overrides)
```

`IDEALYST_MEMORY_LIMIT_MB` still wins when set (`0` turns the cap off).
If the cap trips, its message names the stage that was running.

### Workspace crates

Most apps outgrow one crate: shared UI moves into a library crate of the
same cargo workspace (CrewForge's `crewforge-ui-shared` is 37k lines,
57 files with `ui!`). A body edit there is patched like one in the app
crate. The dev loop keeps one descriptor set per crate of the app's
closure of workspace members (`dev_overlay::Workspace`), routes a saved
file to the crate that owns it, and decides it against that crate's
archive. A library's sets live in
`target/idealyst/<app>/overlay/crates/<package>/`, inside the app's
staging tree. The session prints which crates it can patch:

```text
[dev-reload] workspace crates patchable with crewforge-main: crewforge-api, crewforge-core, crewforge-ui-shared
```

**Only crates the web build compiled count.** `cargo metadata` resolves
the whole workspace with features unified across every member, and
keeps every platform's `[target.'cfg(..)'.dependencies]`. When the
project's server binary is a workspace member (CrewForge's
`crewforge-server` turns on its endpoint crates' `server` feature), the
server-only crates it pulls in show up in the app's closure, although
the wasm build, which selects only the app, never compiles them. So the
web loop takes the crate set from the build itself: the local packages
named in its cargo `compiler-artifact` messages (fresh ones included;
`build_web::LocalPackages`). It watches the `src/` and `Cargo.toml` of
each of those, and only the ones compiled FOR `wasm32-unknown-unknown`
can be hot-patched. A proc-macro crate or a build-dependency is
compiled for the host: it is watched, and a save in it rebuilds. A
crate the build never compiled is not watched at all. If one of its
files still reaches the loop, it is dropped before the decision
(`not in the web build, ignored: …`), so a save of server code alone
neither hot-patches nor rebuilds the bundle. The server's own watcher
rebuilds the server. A manifest edit that adds a dependency is a save in
a watched `Cargo.toml`, so it rebuilds, and that build's crate set
replaces the old one. While no build has succeeded yet (the first one failed),
the loop falls back to the `cargo metadata` closure. This fallback and
the native watcher skip dev-only dependencies of non-root packages.
For example, a renderer used only by a UI library's tests cannot trigger
an app rebuild. A normal or build dependency on that same renderer
keeps it in the watch list.

**A library patch re-emits the library's dependents too.** The jump
table only redirects calls that go through a table slot — a
`#[component]` body, reached through `__hot::call`. The app calls a
library's plain functions, its stylesheets' `<name>_style()`, its
builder methods DIRECTLY, and a direct `call` in the base's code cannot
be redirected. A patch of the library alone would change what the
library's own components run and leave every call from the app on the
old body. So a save in a library re-emits it and every workspace crate
depending on it, up to the app, and links all their objects into ONE
patch: the app's calls then resolve inside the patch, to the new bodies.
(`build-web`'s `wasm_patch_roundtrip` shows the difference on a real
two-crate build: the library alone pairs its own component slot and
none of the app's.)

One module rather than one per crate, because a patch REPLACES the
page's jump table: a second module holding only the app would send the
library's functions back to the base. For the same reason every crate
patched since the last rebuild is re-emitted by each later patch, even
when the save touched only the app — otherwise an app-only save would
silently undo the earlier library edit.

**A rebuild re-describes the workspace without holding the reload.** A
rebuild compiles every crate the save touched, so afterwards each
crate's archive must describe the sources it compiled, not the last
patch. The sources are read the moment the build starts and scanned on
a thread beside it. A crate whose sources are byte-identical to the ones
an earlier scan in this session saw takes that scan's set instead of
being scanned again (`dev_overlay::ScanMemo`, keyed by
`CrateSources::build_key`), so after the session's first scan a rebuild
rescans only the crates whose sources moved. The memo holds scans only,
never a live archive: an overlay patch moves an archive's digests to the
new sources but keeps the old build's site keys, which is not what a
scan of those sources says.

**A session start reuses the last session's scans.** Every scan is also
written to disk, under the crate's overlay dir as `<build key>.json`, and
a crate the memo has no set for is looked up there before it is scanned
(`dev_overlay::archive::read_set`). A set is reused only when its format
and split versions, its package, its key and its `scanner` — the running
`idealyst` executable, as `path:len:mtime` — all match, so a rebuilt CLI
rescans. Before, every session start rescanned all 32 of CrewForge's
crates before the hot tier could take a save: the replay cache was
seeded 22–26 s after launch with the page up at 4–17 s, so a save made
right after a restart waited on the scan. Now it is seeded 5.8–6.8 s
after launch (the scan itself ~1 s, from ~15 s).

The page's reload does not wait for that scan. Only the next save's
decision needs it, and the loop takes no save until the scan is
installed. A scan still running when the reload goes out is reported as
an `archive-scan` stage of `web` (`stage_started` / `stage_finished`,
whose `ms` is the time spent waiting for it). Before this, every rebuild
rescanned all 32 of CrewForge's crates (13–15 s) and waited for the scan
before reloading, with no event in between: the page reloaded 13 s
after a save whose build was done in 6 s. Measured on the same machine,
the reload now follows the build's `timing` line by 0.2–0.3 s, where it
trailed it by 4.6–5.6 s.

That is not a full recompile of the dependents' graph, for three
reasons:

- **The replays are concurrent.** Each reads its dependencies' METADATA
  from the base build, never another replay's output (a replay emits
  objects only), so the library and the app compile side by side and a
  save costs the slower one, not the sum.
- **Unchanged dependents are reused.** A crate carried only for
  another's edit, whose sources have not moved since its last replay
  against this base, compiles to the same objects; the builder keys each
  crate's objects by a digest of its sources and skips the replay. So the
  first library save of a session replays the app once; later ones do
  not.
- **Incremental.** A dependent that is replayed has an unchanged source
  and unchanged upstream metadata, so its codegen units come out of the
  cache — it pays the replay's floor (macro expansion, metadata
  encoding), not a compile.

**What a library patch cannot carry.** Because dependents are replayed
against the base's metadata, a body that rustc compiles INTO the
dependent from that metadata stays old there: a generic function (its
instantiations are compiled wherever the concrete types are named), an
`#[inline]`/`#[inline(always)]` function, a `const fn`, an `async fn`, a
function with `impl Trait` in its signature, a trait's default method.
The archive records a digest of each such function per file
(`runtime_macros_parse::downstream_bodies`), and a library save that
moves one rebuilds, naming it:

```text
[dev] rebuilding: crewforge-ui-shared/src/grid.rs changed the body of `fn sort_rows`, which the crates depending on it compile themselves (generic, `#[inline]`, `const`, `async` or `impl Trait`)
```

A `const`'s value is the same case when it reaches a dependent: a
dependent reads it, or one of those bodies does ([Const
values](#const-values)). Then a value edit rebuilds:

```text
[dev] rebuilding: crewforge-ui-shared/src/copy.rs changed the value of `const HEADLINE`, which the crates depending on it copy into their own code
```

The check reads source, so it sees `#[inline]` and generics as written,
not as a macro might emit them. That is sound for the macros that matter
here: `#[component]` splits a body into an `#[inline(never)]`
`__<Name>_hot_impl`, and a generic component is caught by its own
signature; `stylesheet!`'s rule values land in a plain `<name>_style()`
fn. Two things make the rest of the library safe to replay alone
against old metadata:

- the decision already proved the crate's SHAPE unchanged, so its
  metadata (types, signatures, layouts) is still true;
- workspace members build at the dev profile's own `opt-level` — 0
  unless the app's manifest says otherwise; `--dev-opt optimized` raises
  only `package."*"` (registry and other non-member dependencies) to 3 —
  and with incremental compilation on, rustc infers no cross-crate
  inlining for unmarked functions, so a dependent holds no inlined copy
  of a plain function's body.

A local package that is NOT a workspace member — a `[patch]` pointing
the framework at a checkout — is watched but rebuilds: cargo builds it
with the `package."*"` profile, at `opt-level = 3` in the default
`--dev-opt optimized`, where dependents do inline its bodies.

**Statics.** As in the app crate, patched code uses the running
program's statics and `thread_local!`s
([Statics are the running program's](#statics-are-the-running-programs)):
a library's world-lifetime caches (CrewForge's `TEAM_LOGO`) and state the
app installed into a library static at boot are what the patched code
reads.

A body edit in a library costs more than one in the app on the FIRST
save of a session (two crates replay); see the costs in
[What a save costs on the web](#what-a-save-costs-on-the-web). Wire mode
(the native sidecar) still patches the app crate only; a library save
there respawns.

### One session per project

Run one local `idealyst dev --web` session per project at a time. The
staged bundle, and the patches written into it, live in
`target/idealyst/<package name>/web` — keyed by the package NAME, not by
the project's path. Two sessions of one project overwrite each other's
bundle, and so does a copy of a project that kept its package name:
rename the package in the copy. The web target dir is keyed by the
project (above), so that part no longer collides.

Commands:

```sh
# the lab (a copy; any small app)
idealyst dev --web --port 8096

# CrewForge (full-stack; its own server serves the staged bundle)
cd crates/app-main
RUSTUP_TOOLCHAIN=1.97.1-aarch64-apple-darwin \
  PATH=<wasm-bindgen 0.2.126>/bin:$PATH \
  idealyst dev --web --port 3150
```

### A restart resumes the patched base

A hot patch never rebuilds the base, so a session stopped after patches
leaves sources the last built base does not contain. The next session's
start used to compile that difference before the page came up: on
CrewForge, with one screen crate patched, launch → page 11–18 s, where a
start with nothing changed takes 3–7 s. Hot-patching the same edit had
taken 1–3 s, and everything that patch needed — the base, its captured
rustc invocations, the patch module — was still on disk.

So the session keeps a record beside the base's captures
(`<web target>/idealyst-hotpatch/resume.json`, written off the loop's
thread after the base build and after every save): the archives the next
save would be decided against, the crates patched since the base, the
patches a page loading the base is replayed (see step 5 of
[The web save loop](#the-web-save-loop)), and the newest hot patch's
module, hard-linked into `idealyst-hotpatch/resume/` because restaging
clears the served bundle. The next session RESUMES from it — restages
that bundle without running cargo (`build_web::restage`), puts the patch
module back, and replays the patches to every page — when nothing an
uninterrupted session would have had to rebuild for has moved:

- the same `idealyst` executable (path, length, mtime), the same
  `rustc -vV` (run in the project, so `rust-toolchain.toml` and
  `RUSTUP_TOOLCHAIN` count), and the same `CARGO_*` / `RUST*`
  environment, logging variables aside;
- every other file under the watch roots — each crate's `Cargo.toml`,
  non-`.rs` files under a workspace crate's `src/`, every source of a
  path dependency outside the workspace (a `[patch]`ed framework
  included) — and every `Cargo.lock`, `.cargo/config(.toml)` and
  `rust-toolchain(.toml)` from the project up, at the same length and
  modification time;
- the packaged base module unchanged, and cargo's output still the one
  it was packaged from (`restage` refuses otherwise).

A resumed session runs no cargo, so the record also keeps the crate set
the base's build compiled (see [Workspace crates](#workspace-crates)). The
resumed session watches and patches exactly what the session that wrote
the record did.

Anything else builds, as before, with a `[dev-reload] building: the last
session's base cannot be resumed (…)` line naming what moved. Workspace
`.rs` files are compared by CONTENT against the archives instead: the
ones edited while no session ran are handed to the resumed loop as a
save, so they are decided like any save — an overlay patch, a hot patch,
or the rebuild a shape edit needs (the page shows the resumed state until
that rebuild reloads it, as it would during a session). Under `--no-watch`
too: those edits predate the session, so they are decided at startup,
never held for a rebuild request — a cold start would have built them, and
a full-stack server half always does.

A base is only recorded when every one of those inputs is older than
its build's start (and, for a session's first base, whose archives are
scanned after the build, every workspace source too): a file written
mid-build may or may not be in it. The record is cleared before every
rebuild and rewritten once the result is known, so a session killed
mid-build never leaves one describing a base it was overwriting. The
patch numbering continues across a resume
(`WasmPatchBuilder::numbered_after`), so a patch URL a page fetched never
names other code.

Measured on CrewForge (aarch64, scenarios as in
[What a save costs on the web](#what-a-save-costs-on-the-web)), launch →
page connected, and → the page running the patched code:

| Restart scenario | before (HEAD 04fdcb0d) | server and scan fixes only | resumed |
|---|---|---|---|
| nothing changed | 10.1–17.9 | 4.5–7.1 | 3.0–3.7 |
| one body edit made while stopped | 14.7–18.6 | 11.0–15.2 | page 3.1–3.4 (last state), edit on screen 6.4–6.9 |
| one crate hot-patched, then restarted | 12.6–21.4 | 11.8–18.5 | page 3.1–3.3, patch applied 3.7–3.8 |
| three crates hot-patched (eleven re-emitted), then restarted | 14.9–48.1 | 17.8–29.4 | page 3.6–4.0, patch applied 4.2–4.8 |

The machine was shared with other builds, so compare columns rather than
reading single values; the "before" and "fixes only" builds compiled the
patched crates and their dependents (cargo 7–16 s for one crate, 12–40 s
for three, then ~2 s of packaging). The resumed builder also starts with
the replayed objects the last one could reuse
(`WasmPatchBuilder::reusable_objects`), so the first save after resuming that eleven-crate
session took 1.6–2.6 s where it took 6.4 s replaying every carried crate.
A resumed session keeps carrying what was patched since the last REBUILD
— the price of not compiling it into the base — until a shape edit or
`r` rebuilds.

`IDEALYST_DEV_NO_RESUME=1` builds anyway; the record is still kept.

### Rebuilding the tree without losing the page

Applying a patch changes nothing on screen — the DOM in front of the user
was built by the old bodies. So the page re-runs the app root, which is why
`backend_web::newcore::start_in_with` takes `impl Fn() -> Element` rather
than `FnOnce`.

State is carried by `runtime_world::hot_state`, and the order is not a
preference. Values are MOVED out of the tree's slots:

1. `harvest_owned()` while the tree is alive,
2. drop the TREE (`newcore::take_tree`), which frees every slot it owned,
3. `seed()` so each `signal()` call in the rebuild finds its predecessor's
   value, and mount into the SAME world.

Harvest after the drop finds nothing; seed before it seeds a run that has
not started.

**The world is kept.** On a page the world lives as long as the page, and
real apps rely on that: a `thread_local` holding a `Signal` (CrewForge has
several), a framework service published world-wide, the viewport signal
the `resize` listener writes into. The first version of this rebuild
dropped the world too, and the first render after a patch on CrewForge
panicked with "signal read after its World was dropped". So only the
tree is replaced, and only what the tree owned is harvested
(`harvest_owned`): a world-root signal outlives the tree and something may
still hold its handle.

Two consequences worth knowing:

- A signal created at the root level, outside any `#[component]`, is not
  carried. On the web the root has to be a component to be patchable at
  all, so app state lives in components anyway.
- The overlay's per-literal-prop cells are created in the calling
  component's frame but take no carried value and no position
  (`runtime_world::hot_state_exempt`): they exist only while a prop is a
  literal, so a hot patch that turns `label = "Save"` into `label = name`
  would otherwise shift that component's later signals by one.
- A creation inside `runtime_world::unscoped` (a world-lifetime service)
  is not part of any component's state: it takes no carried value and
  does not count toward the position that matches a signal to its
  predecessor. Such a service is usually cached and not created again on
  the second run, and counting it shifted every later signal in the
  component onto its neighbour's value.

The native sidecar's `SessionMsg::Rerender` still drops its session's
world, with `harvest()`: a sidecar world is per session, and nothing
outlives a session there.

The rebuild rides `dev_hot::register_handler` — fired by `dev_hot::commit`
once the patch is in place — rather than following the
`__idealyst_hot_patch` call, because loading finishes asynchronously: it
awaits a fetch, a compile and an instantiate. Rebuilding at the call site would
rebuild against the old code and show nothing changed.

### Why components are split

Subsecond rebinds function ADDRESSES. For an entry to do anything the
running program has to reach that function through an indirect call that
consults the table — a direct `bl` in already-linked code cannot be
redirected. So under `runtime-core/hot-reload`, `#[component]` emits:

```rust
#[doc(hidden)]
#[inline(never)]
fn __Counter_hot_impl(props: &CounterProps) -> Element { /* body */ }

pub fn Counter(props: &CounterProps) -> Element {
    let __idealyst_hot_inner: fn(&CounterProps) -> Element = __Counter_hot_impl;
    ::runtime_core::__hot::call(__idealyst_hot_inner, (props,))
}
```

The outer keeps the author's name, visibility, signature and attributes,
so a component's SHAPE — props struct, `Tag = TagProps` alias,
`BuildElement` impl, every call site — is identical with the feature on
or off. `runtime-macros`' frozen `goldens/component_*.txt` prove the
feature-off emission byte for byte.

A component whose signature has no fn-pointer spelling is emitted
unsplit and is simply not on the fast path: generics, arity above nine
(subsecond's widest `HotFunction` impl), `impl Trait`, a destructuring
parameter, `async` / `unsafe` / `extern`.

### The app root (native sidecar)

`fn app() -> Element` is not a `#[component]`, so it has no
`__*_hot_impl` symbol. The sidecar calls it through a fn pointer and the
host pairs it by ADDRESS instead: the sidecar reports the root's runtime
address on its `Hello` frame, the host subtracts the ASLR slide, and
looks up which symbol sits at that link-time address. Without this, an
app whose whole tree lives in `app()` would apply a patch that rebound
nothing. The web tier finds its root by name instead, from the base's
`__hot_root` instantiation, and slots it through the plan's entries (see
[The app root is a hot entry](#the-app-root-is-a-hot-entry)).

## What survives a patch, and what does not

A patch rebinds functions; it does not re-render. The sidecar therefore
re-runs each mounted session's tree in place. A fresh run would normally
build a fresh world with fresh signals — so the kernel carries the
values across (`runtime_world::hot_state`).

Values MOVE, they are not cloned: `harvest` takes each recorded signal's
boxed payload straight out of the dying arena and `seed` hands it to the
matching `signal()` call in the next run as its initial value. That is
why no `Clone` bound appears on `signal`.

Matching is by POSITION, the only identity the kernel has: the component
path (each `#[component]` body opens a frame; a frame folds its parent's
identity with the component's name and which occurrence of that name it
is under that parent), the ordinal within that frame, and the value's
type: its `TypeId`, size and alignment.

**Preserved:**

- signals created during the mount walk — the app root's own state, and
  every `#[component]` body reached from it, including a region showing when
  the walk runs (an `if` already true, the navigator's current screen). A
  `text_input` bound to one comes back with its text in the DOM.
- everything in a `static` or a `thread_local!`, in any crate: these are
  never moved, because patched code uses the running program's storage
  ([Statics are the running program's](#statics-are-the-running-programs)).
  A static the patch adds starts at its initializer.

**Not preserved, by design:**

- state whose layout changed. The first ordinal whose type disagrees
  with the recording poisons that frame: everything after it in the same
  body gets fresh state. A body that gained or reordered a `signal()`
  therefore RESETS rather than quietly receiving another variable's
  value.

  The size and alignment are there because a patch can change a type and
  keep its `TypeId`: rustc derives it from the type's path and its field and
  variant names, so changing the type of a field (`a: u8` to `a: String`) of a
  struct declared inside a function body leaves it alone. The decision
  rebuilds on an edit to such a type; this catches one it can't see, a type a
  macro expands to, unless the two layouts are the same size.
- signals created after the mount walk — inside an event handler, or
  inside a reactive region (`if` / keyed `for` / a navigator screen)
  that mounts later. Those creations happen in whatever frame is open at
  the time, which for a driver effect is the root frame, so two regions
  building the same component would compete for one ordinal. Handing one
  region another's state is a worse failure than resetting it, and it
  would be invisible.

  So a screen you navigated to since the last mount loses its signals to the
  next patch: a search box on it empties, while the page stays loaded and the
  navigator stays on that screen. That patch's rebuild builds the screen in its
  own walk, so the patches after it carry its state, until you navigate again.

## Why a shape change cannot be patched

A patch dylib is spliced into a process where every other crate is still
the old build. Only the edited crates (and, for a workspace library, the
crates depending on it) are re-emitted. If a save changed a
props struct's fields, the patched code computes one layout while the
framework's own generic instantiations over that type — compiled into an
rlib that is never re-emitted — keep the other. The symptom is memory
corruption, not a stale render.

So a hot patch is attempted ONLY on an explicit body-only decision — or,
with `--experimental-build` on the web, an explicit additive one, which
adds code and changes no existing layout ([Adding items](#adding-items)). A missing or unreadable
descriptor set means "cannot tell", and cannot-tell respawns.

`Reactive` props are the one storage a patch meets again at a new layout:
their slabs belong to the world, and the page's rebuild keeps the world. A
`hot-reload` build therefore gives each compile of a type its own slab
(`SlabKey` in `runtime-world`'s `native.rs`), so patched code never fills
slots laid out by the code before it. A handle made before the patch and read
after it at another size or alignment panics with
`idealyst[hot-patch-layout]`; restart the app.

The archives the decision reads always describe what is RUNNING. After a
patch or a rebuild the dev loop installs archives scanned from the
sources as they were read just before that compile started (the scan
itself runs alongside the compile), so a save made while it compiled is
decided afterwards as the change it is; a failed rebuild leaves them
alone, because the page still runs the build they describe. The save
after a failed build builds rather than being decided: decided from its
own files it could read as unchanged, or take a patch, with the failed
save's other files never built.

A failed FIRST build does not end the session either. The web loop
reports it (`build_finished` with the error, on the page's overlay and in
the panel), starts watching anyway, and builds again on the next save —
or, under `--no-watch`, the next rebuild request — until a build
succeeds. That build is the session's first bundle (generation 1, so a
page left waiting reloads onto it) and a full build, since the hot tiers
need a base to patch; the loop proper starts from it. A full-stack
server beside it keeps running meanwhile, so the API stays up. A server may
decide at startup whether it serves a bundle at all, so one that started
with no `index.html` restarts once when that first bundle lands. Its own
failed first build already waited for the next good one the same way.

## Watching a session

Everything the dev loop does — the change it saw, the tier it chose, each
build stage with cargo's progress, the rustc errors, the patch and its
timings, and the page's report that the save landed — is one typed event
(`dev_events::DevEvent`, crate `crates/dev/events`). The terminal, the
page, the session log and any tool are consumers of that one stream.

- **The terminal** prints plain lines, exactly the ones `idealyst dev`
  always printed: every event that replaced an `eprintln!` renders as that
  line (golden-tested in `crates/dev/events/tests/plain_goldens.rs`), and
  events that never had a line print nothing, so scripts and the MCP
  dev-runner see no change. Cargo's output is captured rather than
  inherited, then printed verbatim (in colour when stderr is a terminal).
- **The session log**, `<project>/target/idealyst/<package>/dev.log`, gets
  every event in every mode, prefixed with its session time — including
  the ones a terminal never showed: page acks (a terminal shows only a
  failed one), stage boundaries, change detection. Nothing is lost when a
  UI hides it.
- **A full-stack server's own output** — its request logs, tracing,
  panics, and the `cargo run` lines that start it — is captured, never
  inherited: each line is an `output` event with `source: "server"`,
  printed on a plain terminal tagged `[server] …`, kept out of the panel's
  default log view, and written to its own file,
  `<project>/target/idealyst/<package>/server.log` (truncated when the
  session starts; the panel's footer names it). Its BUILD is the dev
  loop's: cargo's lines and rustc's diagnostics stay with the session's. A
  panic line is an `error` event on the server's row naming `server.log`.
  The process exiting is a `server_down` event with the cause read from
  the end of its output (`exited (exit status: 1) · Error: Address
  already in use (os error 48)`). The session waits for the server's
  last lines before it reports, so the cause and the panel's quote of the
  output are not cut short. Before starting the server, the session
  checks its port. If something else holds it (a server left over from
  another session), the server is not started, and `server_down` says
  `port 3100 is in use by pid 4821 (crewforge-server)`. Before, the old
  process answered the readiness check in place of the new server: the
  row read "running" and then flipped to a bare "exited". Either way the
  session keeps running, and the next good build of the server's sources
  starts it again, whether or not that build relinked the binary. While
  the server is down, every save is built: the server hot-patch tier's
  patch step is skipped, since a save it finds unchanged from the last
  build would otherwise apply nothing and start nothing. A rebuild
  request (`r`, `dev_session rebuild`) does the same. The MCP status
  drops the server's `server_down` once it answers again.
- **The server's `cargo run` compiles nothing.** The session builds the
  server itself first (`cargo build`, same arguments and target dir), so
  `cargo run` only starts it. In a shared checkout the tree can still
  move between the two, and `cargo run` would then compile the tree as it
  stands: a second build with the port closed, racing the watcher's build
  of the same save, and an exit 101 when that save is half done. So the
  session runs `cargo run` with the CLI as its rustc wrapper in a mode
  that refuses to compile (`cmd::rustc_refuse`, set through
  `IDEALYST_RUSTC_REFUSE_COMPILE`). A run that finds the server fresh
  starts it. One that would compile stops at the first unit, and the
  session builds the server again through its watcher and starts it from
  that build (`the server's sources changed after its build: rebuilding
  it before it starts`). The start right after a refusal may compile, so
  a target dir where cargo finds every build stale (below) still gets a
  server. The wrapper applies only under the session's own runner,
  `idealyst run-linked`, which removes it and its variable from the
  server's environment; a project with its own runner keeps the old
  behaviour. If that compiling start happens, its first `Compiling` line
  becomes a `server_recompiling` event, and the row and the page badge
  read `starting · cargo run is recompiling` until the server answers,
  rather than a bare `starting` with a growing clock. Under `--no-build`
  there is no build of the session's, `cargo run` is the build, nothing
  is refused and nothing is reported.
- **A target dir that rounds file times** is named at the session's start
  (a `warning`), and as the `cause` of `server_recompiling`. Cargo sets
  each unit's dep-info time to the moment rustc started and treats any
  input with a strictly later time as changed. Docker Desktop's bind
  mount of a macOS folder drops the fraction of a second from a time that
  is SET, but keeps it on one a write produces. A build script's output,
  written earlier in that same second, then always looks newer than the
  build: `serde_core` and everything above it compile again on every
  cargo invocation, so the server builds once in the watcher, its first
  `cargo run` is refused, and the retry builds it again in `cargo run`. The session checks each target dir it builds into
  (`build_ios::target_gc::set_mtime_loses_subsecond`: write a file, set
  its time through a fresh handle, read it back). The fix is a target dir
  on a container-local volume. A named volume over `target/` that is
  shadowed by the bind mount does not count, and the check says so too.
- **The page** shows the build state over the running app: a small badge
  in the corner (what the loop is doing, with cargo's progress and the
  current stage, or what it last did: the tier and the time), and, when a
  build fails, a panel with each rustc error — `file:line`, the message,
  the rendered diagnostic. Esc or a click outside dismisses it; the next
  successful build or patch clears it. The events reach the page as
  `dev-state` events on the reload stream, in order with the patches, and
  a page that connects mid-build (or loads after a failed build) is sent
  the current state first. The overlay is plain JS injected by `dev-http`
  (`crates/dev/http/src/status_overlay.js`) because the page's wasm may be
  the thing that failed to compile; a richer overlay can be an idealyst
  component once the bundle is live. In runtime-server mode the web page
  gets the same overlay for the sidecar's saves. In a full-stack session
  the badge follows the project's server too: `building server… 301/512`
  while it builds, `restarting server` until it answers again, then
  `server restarted`. A server that stopped shows the error panel with
  the reason. Above the badge, a line shows the page's own Robot
  connection once the app's robot client reports it:
  `● robot connected`, `◌ robot connecting…`, or `✗ can't reach the
  robot relay: <each URL tried> (close 1006) · retrying in 2.0 s`. The
  client reports this itself (`backend_web::robot_transport`, through
  `window.__idealyst_dev_robot_status`), because the relay cannot tell a
  page that never reached it from no page at all. A browser does not
  explain a failed WebSocket, so the URL and the close code are all
  there is to show.

**How the page reaches the stream.** The reload stream
(`/__idealyst/reload`, with `/__idealyst/ack` for the page's reports and
`/__idealyst/events`) is served by `idealyst dev` itself:

- *`dev --web` in local mode, static*: `dev-http` serves the page and the stream
  on one port; the page uses relative URLs.
- *Full-stack* (the project's own server serves the page): the stream is
  on a port of the session's own, and the injected script tries the
  page's OWN origin first. A server built on the framework's
  `server::router()` proxies `/__idealyst/*` to the session
  (`crates/api/server/src/dev_stream.rs`): the session names the stream in
  `IDEALYST_DEV_STREAM` when it starts the server, and without that
  variable — production — there is no such route. The proxy passes each
  chunk on as it arrives, so the page sees the same snapshot-then-live
  stream. The page's origin is the one address that is reachable wherever
  the page is: a devcontainer forwards the app's port and nothing else,
  and a page pointed only at the session's loopback port retried it
  forever, with no overlay and no patches. When the relative URL answers
  with something that is not the stream (a 404, or the app's `index.html`
  from a catch-all), the script falls back to the session's port. The
  session asks the server once it first answers (`GET
  /__idealyst/stream`) and reports the route as a `stream_route` event
  (`[dev web] page dev stream: same-origin through the app server (…)`).
  For a server that does not proxy, pin the stream's port with
  `stream_port` in `dev.toml` (or `--stream-port`): inside a container it
  binds on every interface, `idealyst configure devcontainer` forwards it
  (labelled), and the session warns `forward port N to reach the page's
  dev stream`. With neither, it is a random loopback port, with a warning
  that a devcontainer will not forward it.
- *Runtime-server mode*: the sidecar's WebSocket is the push channel.

### The panel

`idealyst dev --interactive` (or `IDEALYST_DEV_UI=panel`, which also turns
it off with `=plain` whatever the flag says) shows the session as a live
status view instead of scrolling lines. It is an idealyst app — `#[component]`s,
`ui!` and `stylesheet!` — on the framework's own terminal backend
(`crates/tools/dev-tui`), fed by the same event stream:

```text
idealyst dev · Hotreload Lab · local · http://0.0.0.0:8080 · hot patch armed

  web             ⠸ rebuilding · cargo 212/480 ━━━━━━━━──────────── idea-ui · 12.3s

  saves
  02:30  app.rs                    rebuild            …  src/app.rs changed outside its function bo…
  02:00  app.rs                    hot patch     446 ms  64 fn redirected  ✓ page
  01:30  app.rs                    overlay        12 ms  1 site  ✓ page

r rebuild · l log · e error · c clear · q quit
```

A full-stack session (the project's own server serves the bundle and the
API — CrewForge's shape) has a row for the server from the first frame,
titled with its binary's name:

```text
idealyst dev · CrewForge · local · hot patch armed

  web               ⠙ building · cargo 212/480 ━━━━━━━━──────────── idea-ui · 22.0s
  crewforge-server  ⠙ building · cargo 301/512 ━━━━━━━━━━━───────── sqlx-postgres · 22.0s

  saves
  no saves yet

r rebuild · l log: dev → server → all · e error · c clear · q quit · …lyst/crewforge-main/server.log
```

```text
  web               ✓ hot patched · 38 fn · 9.3s
  crewforge-server  ⠼ rebuilding · cargo 509/512 ━━━━━━━━━━━━━━━━━━━─ crewforge-api-server · 7.8s

  saves
  02:00  crewforge-server  routes.rs             rebuild            …
  01:30  web               mod.rs                hot patch       9.3s  38 fn redirected  ✓ page
```

- The server's row: `queued` → `building` (its own cargo progress, the
  crate in flight, the elapsed time) → `starting` → `running on <url>`
  (from `server_ready`, once its port accepts connections). A save in its
  own sources: `rebuilding` → `restarting` → `✓ running … · restarted`; a
  rebuild whose binary did not change keeps it running; a save only the
  web bundle sees leaves the row as it was; a failed build or a crash
  shows its error (the old server keeps running through a failed build).
- **The two builds run at once.** The bundle compiles in its own keyed
  target dir (`target/idealyst-web-<key>`) and the server in
  `idealyst-dev-server/` under the cargo workspace's target — one dir for
  every app of the workspace, so apps that declare the same server package
  build it once (or, with `--shared-target`, the
  workspace's `target/`), so they take different cargo locks and nothing
  is gained by waiting; the server used to be built by `cargo run` only
  after the bundle was done, with nothing on screen to say it existed. The
  session builds them in turn only when both would compile into one
  target dir (whose lock would serialize them anyway), and says which it
  chose, and starts the server as soon as its build is done (when a
  bundle from an earlier session is staged for it to serve; on a first
  run it waits for the bundle). Measured on CrewForge: see the table
  below.
- **A reload never races the server.** The page is served by the server,
  so a server build holds the page's reloads until the restarted server
  answers: a save in a crate both depend on (CrewForge's `crates/core`)
  shows both rows rebuilding, and the page reloads once, after both are
  ready — onto the new server, not the old one about to be killed.
- **…and follows it within a quarter second.** The page reaches its dev
  stream through the server's same-origin proxy, so the restart drops the
  stream, and the reload the restart releases reaches the page only when
  its `EventSource` reconnects. The stream used to leave that to the
  browser's default reconnection time (3 s in Chrome, 5 s in Firefox): on
  the full-stack e2e the page reloaded 2.3–2.4 s after `server_ready`
  whenever the server was the last half ready (and ~3 ms after when the
  bundle was, because the page had long since reconnected). Every dev
  stream now opens with `retry: 250` (`dev_http::SSE_RETRY`), so the page
  retries every 250 ms while the server is down and reloads 2–140 ms
  after the later of the two (`dev_fullstack_e2e` asserts under 1 s). The
  cost is one refused loopback connect — and a console line — per 250 ms
  while the server is down.

Measured on CrewForge (`crates/app-main`, M-series laptop under a
busy devcontainer VM, load average 7–10), seconds from launch; "server
answering" is the first HTTP response on its port, and the page is
usable at the later of the two columns:

| CrewForge, launch → | web bundle ready | server built | server answering |
|---|---|---|---|
| nothing changed, server after the bundle (before) | 3.3–3.6 | — | 9.9–10.5 |
| nothing changed, both at once | 4.3–4.6 | 3.3–3.6 | 10.0–10.9 |
| `crates/core` touched, server after the bundle (before) | 37.3–42.6 | — | 64.4–72.8 |
| `crates/core` touched, both at once | 40.4–41.9 | 22.1–22.5 | 30.2–30.4 |

With both building at once the server answers ~40 s sooner after a
change both sides see, and before the bundle is done; the bundle's own
build is unchanged within noise.

**The server runs the linker's file, not cargo's copy.** A session start
with nothing to build was dominated by what looked like the server's own
startup: 7.5–10 s for CrewForge between cargo's `Running` line and the
server's first output, where running the binary by hand took 0.14 s. The
process sat at `_dyld_start` while `XprotectService` read it. Cargo
uplifts a binary from `deps/<crate>-<hash>` to `<profile>/<bin>` on every
`cargo build` and `cargo run`, fresh or not, and on macOS it COPIES it
(a clone with a new inode — hard links raced Gatekeeper,
rust-lang/cargo#10060); macOS assesses each new executable file on its
first exec, reading all of it (527 MB here). So `cargo run` is given
`idealyst run-linked` as its runner (`--config target.<host>.runner`):
cargo keeps its environment, and the runner execs the `deps/` file with
the same length and modification time — the linker's output, whose
identity survives every build that does not relink it, as `cargo test`
runs its binaries from `deps/` too. A project that configures its own
runner for the host (`CARGO_TARGET_<HOST>_RUNNER`, or `runner` under a
matching `[target.<host>]` or any `[target.'cfg(…)']` in a cargo config
file) keeps it. Measured on CrewForge, nothing changed, launch → page
connected: 10.1–17.9 s before, 2.9–7.1 s after; the server answers
0.7–1.6 s after its build instead of 7–13 s.

A local-mode session hosts a Robot relay, and on a terminal at least 128
columns wide the panel splits into two columns. The rows and saves stay on
the left. On the right are the apps connected to the relay, each with the
session time it connected; with several, the one Robot requests go to is
marked `active`. The header and the block's title give the relay's bridge
port (the one the MCP server and the Inspector connect to), marked
`(pinned)` when `--robot-port` or `robot_port` set it:

```text
idealyst dev · Hotreload Lab · local · http://0.0.0.0:8080 · robot :4778 (pinned) · hot patch armed

  web             ⠙ rebuilding · cargo 212/480 ━━━━━━━━──────────── idea-ui · 12.3s    │ robot · bridge :4778 (pinned)
                                                                                         │ 00:12  ○ web · Chrome 154
  saves                                                                                  │ 00:42  ● web · Safari 18 · active
  00:50  app.rs                    rebuild            …                                  │
```

On a narrower terminal the robot block goes under the saves. When the relay
could not start, the block says why.

- The header: the app, the mode, where it is served, the Robot relay's
  bridge port, and whether the hot tier is armed (and if not, why).
- A row per target, with its state: watching, a change being decided,
  applying an overlay patch, building a hot patch, building (with the
  stage, cargo's packages compiled of the total, the crate in flight, and
  the elapsed time), then what happened — applied, hot patched (functions
  redirected), rebuilt and reloaded — each with its time, or the first
  rustc error of a failed build. A failure that is not a build shows on
  the row it names, with what happened: a server that stopped
  (`✗ exited (exit status: 1) · Error: Address already in use`) or never
  started (`✗ not started · port 3100 is in use by pid 4821 (…)`), or a
  target whose launch failed. An `error` that names no row still goes to
  the error pane. No failure appears only in the log.
- The last saves: when (session time), the files, the tier, how long it
  took, what it did, and `✓ page` once the page acked it.
- `e` expands the last build error to rustc's full rendering, `l` opens
  the log pane (the raw lines a plain terminal would have shown, cargo's
  included), `r` asks every watcher to rebuild now (under `--no-watch`,
  to apply the saves it queued), `c` clears the saves,
  the log and the error, `q` (or Esc, Ctrl-C) quits the session. In a
  session with a server, the log pane shows the dev loop's lines by
  default — builds, decisions, patches, errors, the server's build — and
  `l` steps it on to the server's own output, then both, then closes it;
  server chatter never appears unless asked for. The footer names
  `server.log`.

It stays minimal on purpose: nothing moves but a busy row's spinner glyph
and elapsed time. The panel needs stderr to be a terminal (piped runs, CI
and the MCP dev-runner keep plain lines, and say why when they asked for
the panel) and does not run beside a `--terminal` app, which needs the
terminal itself. Everything it hides is in the session log.

The default stays plain lines; the panel is opt-in.

### Hooking into a dev session

The stream is an open hook. Four ways in, all carrying the same objects:

1. **In process** — implement `dev_events::Sink` and subscribe it
   (`Reporter::subscribe`; under `idealyst dev` the session reporter is
   `dev_events::global()`). The built-in outputs — terminal lines, session
   log, `--events-file`, the page, the HTTP stream, the panel — are all
   ordinary sinks. The crate docs of `dev-events` have a worked example.
2. **Over HTTP** — `GET /__idealyst/events` streams Server-Sent Events, one
   JSON object per `data:` line. Every session runs it on its own loopback
   port (the URL is written to `<project>/.idealyst/events.url`, so a
   session with no web target is subscribable too), and every dev server
   that serves pages serves it as well, same-origin, with
   `Access-Control-Allow-Origin: *`. A subscriber first receives a
   snapshot of the session as it is now — the session line, each server,
   each watch set, and per target the latest episode (the change, the
   decision, the build or patch with its latest progress and its errors,
   and the page's acks) — then every event live. It never needs history to
   render.
3. **A file or a pipe** — `idealyst dev --events-file <path>` (any UI
   mode) or `--events json` (stdout; not with the panel, which paints
   there): one object per line. A one-off web build writes the same
   objects with `idealyst build --web --events-file <path>` — the way a
   tool driving builds reads compiler diagnostics as data (the fiddle
   server in `examples/fiddle` does).
4. **A command** — `[hooks]` in `dev.toml` maps an event kind to a shell
   command, run in the project directory with the event's JSON on stdin
   and its kind in `IDEALYST_EVENT_KIND`. A kind is an event's `type`, or
   one of the derived `build_failed` and `patched` (any tier). Hooks run in
   the background; a failing one is reported as a warning event.

   ```toml
   [hooks]
   build_failed = "osascript -e 'display notification \"build failed\"'"
   patched = "jq -c '{type, ms}' >> .idealyst/patches.log"
   ```

**The schema is a contract.** `idealyst dev --events-schema` prints the
JSON Schema of the objects (derived from the Rust types, so it cannot
drift). Every object carries `v`, the schema's major version (currently
`1`); within a major version changes are additive only — new event types,
new optional fields, new enum values — so a consumer should ignore types
and fields it does not know. `crates/dev/events/tests/schema.rs` validates
every event type and a recorded session against it.

An object looks like:

```json
{"v":1,"seq":42,"at_ms":18233,"type":"patch_built","target":"web","files":["src/app.rs"],
 "crates":[{"name":"hotreload_lab","ms":402}],"redirected":3,
 "steps":[{"name":"cargo","ms":402},{"name":"link","ms":31}],"skipped":[],"bytes":18433,"ms":446}
```

`seq` is gap-free per session and `at_ms` is milliseconds since the
session started, from a monotonic clock. `target` names the row an event
belongs to: `web` for the browser bundle, `server` for a full-stack
server's build and watcher (`session_started.server` names it — `{"target":
"server", "name": "crewforge-server", "log_file": ".../server.log"}` — so a
view has its row from the first event), `runtime-server` for the sidecar's
saves, `session` for the session's own servers.

`output` lines carry a `source` saying what printed them: `cargo` (a
build's, with `target` saying whose), `server` (the full-stack server
process: request logs, tracing, panics — not the dev loop's; also in
`server.log`), `wasm-bindgen` / `wasm-opt` / `premint-dump` / `hotpatch`
(the bundler's steps), `runtime-server-host`, `lint`, `dev`. Treat an
unknown source as the dev loop's.

The event types, by what they say:

| Type | When |
|---|---|
| `session_started` | once: app, targets, mode, whether the hot tier is armed (and why not) |
| `server_ready` | a server is listening (`livereload`, `runtime_server_bridged`, `full_stack` — once the project's server accepts connections, again after each restart —, `reload_stream`, `events`) |
| `stream_route` | how a full-stack page reaches the stream: `same_origin` (the app server proxies it) or `port` |
| `watching` | the watch set, and again when a save changes the dependency graph |
| `watcher_ready` | the watcher that announced `watching` is taking saves. Between the two the web loop scans the workspace (seconds on a large one), and a save made then is held and reported right after this. Not re-sent on a rewatch |
| `rebuild_requested` | a rebuild was requested (the panel's `r`, `POST /rebuild`): the session's number for it (`request`, from 1) and the `targets` whose watchers took it |
| `check_started` | a target began a check (`idealyst check --session`): its build of what is on disk, with nothing applied. `tests` names the crate whose test harness it compiles, when it does. Opens no episode, and the check's own cargo events stay out of the stream |
| `check_finished` | a check ended: `request` (its own series, apart from rebuild requests), `ok`, `compiled`, `errors`, `failure`, `tests`, `ms` |
| `rebuild_taken` | a target's watcher took request `request` into the work it is starting, so this episode's outcome answers it. Sent before that work's first event, and again by each restart of superseded work. A watcher takes requests in order; one made while a build runs is taken by the next build |
| `change_detected` | files changed, with their crates; `folded` counts the extra batches in the same save |
| `decided` | the tier: `overlay`, `hot_patch`, `rebuild` (with the reason), `unchanged` |
| `overlay_pushed` / `patch_built` / `patch_failed` | a patch was sent (with timings, functions redirected, bytes), or could not be built |
| `patch_step` | one step of a hot patch ended, with its time, as it ends — so a patch that fails or is superseded still says where its time went. In order: `decide` (the decision and reading the edited sources), `base-index` (waiting for the base's index, on a save that beat it), `seed-wait` (waiting for replay-cache seeds of crates the patch carries), `cargo` (the replays), `diff`, `verify-additive`, `link`, `resolve`, `jump-table`, `strip+write`, `scan-wait` (waiting for the edited crates' archive scan), `install`. The waits appear only when the patch waited; a trimmed patch that could not be trusted repeats `link` / `resolve` / `jump-table` for the whole one. A built patch's `patch_built.steps` lists the same steps, and they sum to about its `ms` |
| `superseded` | a newer save arrived while a save's `overlay`, `hot_patch` or `rebuild` was in flight. That work is abandoned and never reaches a page, and a new `change_detected` follows with every file changed since. It ends the episode, so a superseded rebuild has no `build_finished` |
| `build_started` / `stage_started` / `stage_finished` / `build_timed` / `build_finished` | a build: cause, each stage (`cargo`, `hotpatch-base-prep`, `wasm-bindgen`, `wasm-split`, `stage+fingerprint`, …), the summary, the outcome. `stage+fingerprint` copies the build's `pkg/` into the served bundle and hashes it; when the build's `pkg/` and the staged one are both unchanged since the last staging (cargo left the module alone, so the passes were skipped), an uncompressed bundle keeps its staged `pkg/` instead of copying and hashing it again. After a rebuild's `build_finished`, an `archive-scan` stage of `web` covers any wait for the rebuild's archive scan, which the next save's decision needs (see [Workspace crates](#workspace-crates)) |
| `cargo_progress` | packages compiled so far, of the build's total; the crate in flight |
| `unit_built` | cargo recompiled a unit (not a fresh one): its package, version, kind, and the time since its `Compiling` line |
| `unit_dirty` | why cargo recompiled a unit, from its fingerprint log: `file_changed`, `dependency_rebuilt`, `features_changed`, `no_prior_build`, … Only under `--metrics` (see "Build metrics") |
| `diagnostic` | a rustc diagnostic: level, message, code, primary `file:line:column`, rendered text |
| `page_ack` | the page (or, in runtime-server mode, the sidecar) applied something: `connected`, `reloading`, `overlay` (updated / waiting), `hot_patch` (redirected / carried), `failed` |
| `sidecar_applied` | runtime-server mode: the host hot-patched or respawned the sidecar |
| `server_recompiling` | a full-stack server's `cargo run` is compiling after the session's own build of it, so its start waits on a second build; `cause` says why when the session knows (a target dir that rounds file times) |
| `server_down` | a full-stack server stopped: `port_in_use` (with the process holding the port, when it can be found; the server was not started) or `exited` (with its status and the line of its output that says why), and where its full output is |
| `robot_relay` | a `--local` session's Robot relay is `listening` (the URL apps dial, the bridge's TCP port, whether it was `pinned`) or `unavailable` (why) |
| `robot_apps` | the apps connected to the relay, as a whole list on each change (each with an `id`, its `platform`, a `label` such as the browser, and whether it is the `active` one requests go to); empty when none is connected |
| `warning` / `error` | something went wrong, with its source |
| `log` / `output` | a CLI line not typed yet, and a subprocess line verbatim — so nothing is lost |
| `test` | a step of an `idealyst test` run; `event` names the step (see [the test run's events](robot.md#the-test-runs-events)) |

**A save made while the first build runs.** The watches are registered
after the first build, and the workspace the watcher decides against is
scanned after it too. So a save made in that window raises no event, and
the scan reads its new bytes as if the bundle had been built from them.
The web loop looks for watched files modified since the build began and
rebuilds with them (`decided: rebuild — saved while the first build ran`).
A full-stack server's watcher does the same check and rebuilds the server.

**Where the progress total comes from.** Cargo has no unit total on
stable (`--unit-graph` is unstable), so `cargo_progress.total` is the size
of the build's dependency closure from `cargo metadata --filter-platform
wasm32-unknown-unknown` with the build's features, resolved beside the
build and cached until `Cargo.toml` or `Cargo.lock` changes; `compiled`
counts distinct packages in cargo's `compiler-artifact` messages (fresh
ones included), clamped to the total. A package enabled only through a
feature deeper in the graph can make the closure a little short; the
clamp keeps the bar from overflowing.

**What is typed today.** The `--local` web loop (watcher, bundler, patch
builder, page), a full-stack project's server (its build with cargo
progress and diagnostics, each save its watcher sees, its restarts, and
its process output as `server` lines), the dev servers, the CLI's own
lines, the runtime-server host and sidecar builds (with cargo progress and
diagnostics), and the host's save path (decision, overlay push, hot patch, or the respawn
rebuild with its outcome, and the sidecar's report of applying them). The
cargo builds of the native targets (iOS, Android, macOS, Linux, Windows;
first builds and rebuilds) report the same way under their target:
`cargo_progress` (a count with no total), `diagnostic` and `output`, so a
compile error is in the session log and in that build's `errors`. The rest
of those build crates still prints plain lines; they arrive as
`log`/`output` events when they go through the CLI, and anything they
write straight to the terminal while the interactive panel is up lands in
a log file instead — the session log until the panel starts, then the
terminal host's own `.idealyst/terminal.log`.

### Build metrics — `--metrics`

`idealyst dev --metrics` records what every save cost, to answer why one
rebuild takes seconds and the next takes minutes. Each save, and the
initial build, is one record, appended across sessions to
`<project>/target/idealyst/<package>/build-metrics.md` (one section per
save, to read) and `build-metrics.jsonl` (the same records as JSON, to
analyse). A record holds:

- the pid of the session that wrote it (`session` in the JSON): every
  session of the project appends to the same files;
- the files saved, each with its kind (`rust source`, `manifest`,
  `lockfile`, `build script`, `config`, `asset`, `deleted`), and the
  crates the watcher attributed them to;
- the tier the watcher chose and its reason (`rebuild — src/app.rs
  changed outside its function bodies`), and a hot patch that failed;
- how it ended (overlay pushed, hot patch built, rebuilt and reloaded,
  superseded, failed) and the time from detection to that end
  (`total_ms`); under `--no-watch` that time starts at the rebuild request,
  and the wait before it is `queued_ms`;
- how much of that time another target of the session was building or hot
  patching too (`concurrent_ms`);
- each build stage's time; for a hot patch each step's (`patch_step`),
  whether it was built, failed or superseded, and for a built one each
  re-emitted crate's replay time;
- for a cargo build, every crate cargo **recompiled**, slowest first, with
  its compile time and cargo's own reason, plus the **root causes**: the
  reasons other than "a dependency was rebuilt", each with the crates it
  dirtied. A slow rebuild usually traces to one of: `file_changed` in a
  crate low in the graph, `features_changed` / `rustflags_changed` /
  `profile_configuration_changed`, or `no_prior_build`, a unit with no
  fingerprint at its current hash. The last one appears when two builds
  sharing a target dir resolve different features, or when the unit's
  artifacts were removed. It typically means the whole tree is rebuilt.

From `idealyst mcp`, `run_dev` takes `metrics` / `metrics_diffs`, and
`dev_session` with `action: "metrics"` returns the records — one session's (by its
`session_id` or `pid`), or every session's of a project (by its
directory, also once the session has stopped) — ordered by when their
work started: a summary per save by default, each saying what kind of
work it was (`initial build`, `rebuild`, `hot patch`, `rebuild after a
failed hot patch`, …), the full records with `detail`, the answer kept
under 24 000 characters.

`--metrics-diffs` adds each saved file's diff against what it held at the
previous save, or when the session started watching it. That keeps a copy
of every watched text file in memory for the session.

The reasons come from cargo's fingerprint log
(`CARGO_LOG=cargo::core::compiler::fingerprint=info`), which `--metrics`
sets on the session's cargo builds (never when you set `CARGO_LOG`
yourself). `dev_events::cargo::CargoStream` turns it into `unit_dirty`
events and keeps it off the terminal. Every recompiled unit is a
`unit_built` event, timed from cargo's `Compiling` line for its package.
Units build in parallel, so the times do not sum to the build's.
`unit_built` is emitted in every session. `unit_dirty` is emitted only
under `--metrics`, or in a process with `IDEALYST_EXPLAIN_REBUILDS=1`,
which is how the runtime-server host inherits it. Per-crate times cover
the builds the session runs through `dev_events::process::run_cargo`: the
web bundle, a full-stack server and the runtime-server sidecar. Native
targets' builds report their stages only.

### Rebuilding only on request — `--no-watch`

`idealyst dev --no-watch` still watches, but a save only queues: the
session reports it (`change_detected`, and a log line `N file(s) changed
and queued (--no-watch); a rebuild request applies them`) and builds
nothing. A rebuild request — the panel's `r`, or `dev_session` `rebuild` from
`idealyst mcp` (next section) — applies everything queued as one save,
through the same decision a watched save takes, so a body edit still hot
patches. With nothing to apply, the request rebuilds. Only saves made
during the session queue: edits a resumed session finds made while no
session ran are applied at startup (see
[A restart resumes the patched base](#a-restart-resumes-the-patched-base)).

A request applies what is on disk when it arrives, whether or not the watcher
has reported it yet: a watcher's report lags a save by its debounce and the OS,
so the request also stats the watched files and takes any that moved since the
last request (`dev_events::disk_stamps`). A save followed straight away by a
request is decided like one queued long before, and its late event is dropped as
a duplicate. So "no change" means the files on disk at that moment changed
nothing that reaches the program.

The watcher records the files on disk before it starts watching, because
starting a watch can take a while (macOS registers the stream with
`fseventsd`, which has taken over 500 ms on a busy machine) and the stream
never reports a save made before it is registered. A save made while the
watcher is starting is therefore still found by the next request.

Every watcher of the session queues: the web `--local` loop, a full-stack
server's watcher, the icon watcher, and in wire mode the runtime-server host,
which takes
its rebuild requests from the CLI as `rebuild` lines on its stdin, each
after a `rebuild-request <n>` line naming the request (a host that
predates numbering ignores that line and still rebuilds).

Each queued save's `change_detected` names the whole queue so far, and
no decision follows it until a request. The panel shows that as a
target status of `queued: <files> · r applies` and one `queued` row in
the save history, rewritten as the queue grows; the request's decision
turns that row into the save's result. An agent reading `dev_session` `status`
sees the target as `queued: true` — a `change_detected` with nothing
after it in the raw snapshot (`detail`); the session's registry entry
(`no_watch: true`) says why.

### Checking through a session — `idealyst check --session`

`cargo check` and a plain `idealyst check` keep a cache of their own, and
the session compiles the same edit again. A check through the session builds
in the session's cache instead, and applies nothing:

```text
idealyst check --session [DIR]              # exit 0, or non-zero with the errors
```

or `dev_session` `rebuild` with `apply: false` from `idealyst mcp`, or `POST /check` on
the control endpoint, then `GET /check/<n>`.

Each target runs the command its own build runs (same target dir, flags,
features, profile and environment, the hot-patch capture wrapper included)
and stops before anything can be seen: no server restart, no packaging, no
page reload, no change to the page's status badge. The next real rebuild finds
those crates fresh and only links, restarts and reloads. The result is
per target: pass or fail, the compiler's errors with file, line and column,
the units compiled, and the time.

A check runs in the watcher's queue, so it cannot race a rebuild or a patch's
replay; a save that arrives during one waits for it. It is not a rebuild
request. It has its own numbering, and saves a `--no-watch` session holds stay
held for the next real request, which reports them as usual. It takes what is
on disk, held saves included.

- **The running program stays the baseline.** A check relinks the server's
  binary on disk, so a real rebuild that finds nothing to compile compares
  that binary with what is running, not with what the check left, and
  restarts. Web works the same way through the pass stamp: cargo's module no
  longer matches the one the passes last finished over, so the next real build
  packages it. A check moves neither the hot-patch base nor the staged bundle,
  and a further body edit still patches the running program. The rlibs it
  rewrote are the ones the next replay reads, which compile the same symbols.
- **Seeds finish first.** A check right after a rebuild waits for the replay
  cache's background seeds: a crate seeded after a check of an unapplied edit
  would digest that edit's inlined code into its baseline, and later patches
  would diff against what the page never ran.
- **A failed check** moves nothing either, though a dependency it compiled
  stays compiled. A hot patch tried before the error is fixed can then fail
  its replay against the half-rebuilt rlibs; it falls back to a rebuild.
- **Cost.** It is a real build with codegen and a link, so a first compile is
  slower than `cargo check`. What it buys is not doing that compile twice.

What it covers: the web bundle of a `--local` session and a full-stack
server, the builds the session runs in its own loop. The answer's `unchecked`
names other watchers (the runtime-server host); native targets, which have no
such loop, are not checked. Checking one crate with `-p` alone, stopping early,
is not available: selecting a package alone can resolve different features, so
it could pass on a build the session never runs.

**Test modules.** `idealyst check --session --tests -p <crate>` compiles that
crate's test targets in the session's server target dir (`cargo test
--no-run`), and does not run them. Cargo resolves features over the workspace members
selected on its command line, so the server's package stays selected and only
target filters aim the build at the crate; with the same features every
dependency is reused and only the harness compiles. Two things can add to that,
and the units compiled say so: a dev-dependency that turns on a feature of a
shared dependency recompiles that dependency and what is above it, and a server
package with a library of its own gets that library's harness too, since
`--lib` cannot be aimed at one package. The crate must be a local package of
the server's build. A harness goes around the capture wrapper, whose records
are per crate name and would replace what a hot patch replays. It disturbs the
session no more than a check does.

### Configuring dev listeners

Put project-specific listener settings in `dev.toml` beside the app's
`Cargo.toml`. Flags override the corresponding file settings for one run.

| Key | CLI flag | Default |
| --- | --- | --- |
| `port` | `--port` | HTTP port. Web-only: 8080. Full-stack (`server_bin`): `[app].server_port`, 3000 when absent |
| `ssr_port` | `--ssr-port` | Hydrated SSR port 8081 |
| `static_port` | `--static-port` | Static SSR port 8082 |
| `host` | `--host` | `0.0.0.0` for CLI-hosted web, SSR and static servers. Full-stack servers receive `127.0.0.1` on the host and `0.0.0.0` in a container. |

For a full-stack project, set
`[package.metadata.idealyst.app].server_port` in `Cargo.toml` or override
it for one run with `--port`. The CLI passes `HOST` and `PORT` to the
server process. Use `server::bind_host()` in the server entry point to
bind to the configured host.

The other top-level `dev.toml` keys are `bridge_port`, `stream_port`,
`robot_port`, `control_port`, `events_port`, and the tables `[jobs]`,
`[pubsub]`, `[cache]` and `[hooks]`. Unknown fields fail startup and the
error lists the accepted fields. Use snake_case for file keys.

Use `--control-port` and `--events-port` to override `control_port` and
`events_port` for one run. Fixed ports bind to loopback on the host and
all interfaces in a container. Unset or busy ports use ephemeral loopback
listeners. The log reports a busy-port fallback and `.idealyst/events.url`
contains the actual event stream URL.

## Configuring the build — `[package.metadata.idealyst.dev]`

A project can declare its session's build, so that a plain `idealyst dev
crates/app-main` needs no build flags:

```toml
[package.metadata.idealyst.dev]
local = true                # the default; false runs the runtime-server sidecar
features = ["beta"]
debuginfo = "line-tables"   # or cargo's "line-tables-only"; "full", "none"
dev_opt = "optimized"       # or "fast"
premint = false
premint_only = false
premint_report = false
split = false
no_robot = false
experimental_build = false
```

Every key is the flag of its name, and gives the same `idealyst-web-<key>`
directory as that flag does. An unknown key is an error, since a misspelled one
would otherwise mean a different build with no word about it. With no table a
session behaves as it always has: flags and defaults, no warnings, no
protection. In `Cargo.toml` rather than `dev.toml` because these choose the
build and belong to the project, where `dev.toml` holds a machine's ports.

A workspace with several apps can state it once. Cargo has no inheritance for
`package.metadata`, so the CLI reads the table from the workspace root as every
member's default:

```toml
# <workspace root>/Cargo.toml
[workspace.metadata.idealyst.dev]
local = true
features = ["beta"]

# crates/app-main/Cargo.toml
[package.metadata.idealyst.dev]
features = ["kiosk"]    # replaces ["beta"]; `local` is still inherited
```

A member's key replaces the workspace's whole value, so `features` lists do not
add up. The root is the one cargo uses: `package.workspace` if set, else the
nearest ancestor with a `[workspace]` table. A package in the root's `exclude`
inherits nothing.

Platform filters (`--web` selects from `targets`) and behaviour flags (ports,
`--no-watch`, `--no-open`, `--metrics`, `--interactive`, `--experimental-build`)
stay flags and warn about nothing.

A cache-affecting flag (`--features`, `--debuginfo`, `--dev-opt`, `--premint`,
`--premint-only`, `--premint-report`, `--split`, `--no-robot`, `--local`,
`--runtime-server`) still
works and wins, `--features` replacing the configured list, and warns before
anything builds when it differs from the table, naming the cost: a separate
directory, so a full dependency rebuild. `--no-config` turns off what the table
turns on: only the flags on the command line choose the build. An isolated
session (`--isolated`) has its own directories, so its flags cost the project's
build nothing and it does not warn; `idealyst test` runs such a session, which
reads the table like any other, except that its web build is `--lean` (no
hot-patch tier, `debuginfo` none whatever the table says; see "The lean test
build" in docs/robot.md).

`--lean` builds a web session nobody edits: the hot-patch tier stays off (no
`hot-reload` feature, no function promoted into the table, so the linker drops
dead code), the wasm carries no debug info, and the served module goes without
its `name` section. With `--debuginfo none` alone, a session whose hot-patch
tier is off (`--split`) drops the `name` section the same way; a hot-patch base
always keeps it, because base and patch functions are paired by name.

A slot holds one live directory, and a new key retires the previous one. The
directory matching the table is exempt: a session records that key beside the
slot records (`idealyst-web-keys/<slot>.configured`), so a one-off `--debuginfo
full` leaves it for the next plain session within the two-key limit, and
`idealyst clean --stale` keeps it too. The one-off's own directory is retired
when the slot moves back. Changing or removing the table moves or drops that
record, and the old directory retires like any other.

`idealyst check` reads `features` from the table for its `cargo check` of the
app. The other settings choose how a build is cached, which a `cargo check`
does not share.

### Every session is reachable — the session registry

Each `idealyst dev`, whether a person started it in a terminal or
`idealyst mcp`'s `run_dev` did, registers itself in
`~/.idealyst/dev-sessions/<pid>.json` (owner-only; `dev_events::sessions`)
and removes the file when it exits. The entry names the project, the
app, the targets, the flags (`local`, `no_watch`, `experimental_build`),
the session log, the event stream, who started it (`launched_by`: `mcp`,
with the launching server's pid as `launcher_pid`, for `run_dev`; `user`
when the command was typed at a terminal; `unknown` otherwise — a script,
`nohup` or an agent's shell look alike, so such a session is not called a
person's), its isolation key (`isolated`, for `--isolated <key>`), and a
control endpoint on a loopback port that answers

- `GET /status` — the entry (without its token) and the session's state
  as events, the same snapshot `/__idealyst/events` opens with;
- `POST /rebuild` — the panel's `r` (202, or 409 when no watcher is
  running yet), answering `{ accepted, request, targets, no_watch }`:
  `request` is the number its `rebuild_requested` and `rebuild_taken`
  events carry, which is how a wait on this request's outcome finds it.
  `targets` names the watchers that took it. The web watcher takes a
  request during its first build and applies it as its first work; the
  runtime-server host and a full-stack server join `targets` once their
  first build is up.
- `POST /check` (`?tests=<crate>` for a test harness) — build what is on disk
  and apply nothing (202, or 409 when no watcher can), answering `{ request,
  targets, unchecked }`. See "Checking through a session";
- `GET /check/<n>` — that check so far: `{ request, targets, unchecked, done,
  ok, reports }`, with one `check_finished` report per target that has ended.
  `GET /status` lists the newest three under `checks`.

Every request carries `Authorization: Bearer <token>` from the entry. A
web page can reach any loopback port, so the endpoint refuses a request
without the token, and any request carrying an `Origin` header at all.

This is how an agent drives a session it did not start:
`dev_session` `list` lists them all, its `status` and `rebuild` actions go
through the endpoint, and `log` reads the entry's log. Stopping
one goes by pid, not by endpoint, so it works on a session too hung to
answer: `dev_session` `stop` with `include_external: true` sends SIGINT (to the
process group when the session leads one), then SIGKILL after 10 s. The
interactive panel quits on that SIGINT as it does on its own Ctrl-C,
restoring the terminal. A session whose launching `idealyst mcp` has
exited (its `launcher_pid` is gone; an update replaced the server) needs
no `include_external`: the next server stops it as its own. A crashed
session's entry is pruned by the next reader that finds its pid gone.

A project directory runs one session. Its sessions would share the
target directory, `dev.log` and the metrics files, and two cargo builds
racing in one target directory fail in ways that read as a broken
release. So `idealyst dev` refuses to start, naming the running
session's pid and who started it, when the registry has a live session
for its directory, or when another session holds
`target/idealyst/<package>/dev.lock` (taken before the session log is
opened, so two sessions started together cannot both pass; the OS
releases it when the process ends). `run_dev` refuses the same way
before spawning.

### A second session beside it — `--isolated <key>`

A test runner or an agent that needs its own session while the
developer's runs passes `--isolated <key>` (`[A-Za-z0-9_-]`, up to 64
characters). Everything the session writes moves under `isolated/<key>/`:

| what | shared session | `--isolated <key>` |
|---|---|---|
| cargo target dirs and wrappers (web bundle, iOS / Android / desktop wrappers, the runtime-server host) | `<target>/` | `<target>/isolated/<key>/` |
| the server's build | `<workspace target>/idealyst-dev-server/` | `<workspace target>/isolated/<key>/idealyst-dev-server/` |
| `dev.log`, `server.log`, `dev.lock`, metrics | `target/idealyst/<package>/` | `target/isolated/<key>/idealyst/<package>/` |
| staged web bundle | `target/idealyst/dev/dist/web` | `target/isolated/<key>/idealyst/dev/dist/web` |
| `bridge.port`, `robot.json`, `catalog.path`, `events.url`, screenshots, headless-browser profiles | `.idealyst/` | `.idealyst/isolated/<key>/` |

Its builds therefore cannot race the other session's, and the developer's
MCP keeps finding the developer's app. The cost is its own build cache:
the first session of a key builds cold, later sessions of the same key
reuse retained caches (use `idealyst test --keep-build` for native wrappers).
Give a test runner a stable key (`--isolated test`; `idealyst
test` uses `test`, or with `--isolated auto` the first free `test-N`). It
conflicts only with another session of the same key and directory; its
registry entry carries the key, and the MCP's "session of this
directory" stays the one without a key.

What isolation cannot separate, the caller picks: ports (`--port`, and
`--ssr-port` / `--static-port` for those shapes) and the simulator or
emulator (an app keeps its bundle id, so two sessions installing it on one
simulator replace each other — use another platform, `--simulator` on
iOS or `--emulator` on Android).
`--web` on a project without a server (`server_bin` / `server_manifest`)
is refused: that shape serves the project's own `index.html` with the
bundle staged into `<project>/pkg/`, which every session shares.

### One server per session

A full-stack session builds and runs its server once, whatever its
platforms: with a web target the web launcher owns it (it serves the page
and the API same-origin and is rebuilt on a server save); without one the
session builds it once and starts it before the platform launchers. The
iOS, Android and desktop launchers never build or start a server — they
hand their app `IDEALYST_SERVER_URL`, naming the session's one port.

### The server builds at lower CPU priority

A save in a crate the bundle and the server share starts the web build or
hot patch and the server's `cargo build` in the same second. The page
waits on the web side first, so the server's build (its first build and
every rebuild) runs at lower CPU priority: on macOS and Linux under
`nice` +10, inherited by cargo, rustc and the linker; on Windows at
`BELOW_NORMAL_PRIORITY_CLASS`. It keeps cargo's default `-j`, so it uses
every core the web build leaves idle and, with nothing competing, builds
as fast as before. The server process itself (`cargo run`) and the web
build keep the session's priority. A busy machine runs the server's build
after the other work too — an IDE's `cargo check`, another session's
build.

On `examples/login-demo` with a one-line body edit in `idea-ui` (which
both sides compile), on a 14-core M3 Max, 12 warm saves each way: the web
hot patch took 1.88 s median at `nice` +10 against 2.08 s at normal
priority, and the server's build 3.95 s against 4.18 s. More cores than
the two builds want leave little to contend over. The gain grows when
the builds are larger or the machine has fewer cores. The server still
finishes after the web side, so the page's reload still waits on it.

`IDEALYST_SERVER_BUILD_NICE=<n>` sets the increment (1–19; above 19 is
19); `0` builds the server at the session's priority. On Windows any
non-zero value means below-normal.

A server patch's replays ([The server is patched in place](#the-server-is-patched-in-place))
run at the same increment, for the same reason: the web hot patch beside
them is the one on screen. The seeds' `nice` 19 is not used, because someone
is waiting on this patch too.

### The server is patched in place

Experimental: `idealyst dev --experimental-server-patch` turns it on alone,
and `--experimental-build` turns it on with additive web patches. Both work
in local mode and with `--runtime-server`. Without one of them every server save rebuilds and respawns
the server.

A full-stack session's server is the app's own binary — an axum router,
`#[server]` fns registered through `inventory`, middleware, background
tasks — and nothing in it consults a jump table. So on arm64 macOS and
Linux the session patches it the other way round: the running binary's
own functions are redirected. A save the decision below accepts:

1. replays ONLY the edited crates (the captures come from the server's own
   builds, which run through the `idealyst` rustc wrapper; the wrapper does
   not enter cargo's fingerprint, so arming the tier costs no rebuild). A
   library's replay is cargo's own rustc invocation with the output directory
   moved, so it continues the build's incremental session rather than
   compiling cold. On CrewForge's `api-server`, 171K lines, on arm64 Linux, that
   is 8 s for an edit that moves no lines and 24 s for one that does, against
   62 s for a replay with no session to continue. It also leaves its work there
   for the rebuild if the patch is refused;
2. binds the patch's statics and thread-locals to the server's storage
   and neutralizes constructors it already ran, exactly as for the
   sidecar ([Statics are the running program's](#statics-are-the-running-programs));
3. links the objects into a shared library (`ld -dead_strip` on macOS,
   `cc -shared --gc-sections` on Linux), rooted at the functions to
   redirect. The binary was linked dead-stripped too, so a
   re-emitted crate holds code the binary never kept; stripped from the
   patch, it needs nothing the binary lacks. Live code can still need a
   Rust function the binary does not contain, typically a new use of a
   generic instantiation rustc shared from an upstream crate and the
   binary's link stripped. The patch takes that copy from the upstream
   rlib when doing so runs the same code: the object holds only functions a
   patch can never redirect, and no constructor, and the rlib is no newer
   than the binary. Anything else refuses the patch before it loads, and the
   save rebuilds. That rebuild's binary contains the function, so the next
   save patches again;
4. hands the library and the address pairs to the AGENT, a small
   library `idealyst run-linked` loads into the server at exec
   (`DYLD_INSERT_LIBRARIES` on macOS, `LD_PRELOAD` on Linux; it reports
   on a Unix socket, then removes itself from the environment the
   server's children inherit). The agent `dlopen`s the patch and
   rewrites the START of each of the binary's redirected functions into
   a jump to the patch's copy: one `b` when the patch is within branch
   reach, otherwise a 16-byte `ldr x16, #8; br x16; .quad target`.

Every caller then reaches the new body — a direct call from a crate that
was not re-emitted, a function pointer stored at startup, a vtable — which
is why the dependents of the edited crate need no replay, unlike the web.
The rewrite never tears: every other thread is stopped while it is
written (suspended on macOS; on Linux, held in a signal handler), and it
is written only when none of them has its program counter, link register
or a return address inside a rewritten window — otherwise they resume
and the agent tries again a millisecond later. macOS refuses a writable
and executable text mapping, so there each page is rebuilt elsewhere and
mapped over the original in one call (`mach_vm_remap`); Linux allows one
for the moment of the write, so the words are written in place and the
instruction cache cleaned. `build-runtime-server`'s
`tests/server_detour.rs` runs eight threads through every kind of call
while patches land, on both.

On Linux the patch reaches the server's statics through cells of its own
holding their addresses, and its references to the server's
thread-locals are rewritten to their fixed offsets from the thread
pointer, as the linker did when it linked the server
(`build-runtime-server`'s `hotpatch::elf`).

**What is never redirected.** Closures and coroutines (every `async fn`
and `async` block body): a future built by the old code is resumed by
the old code, so an in-flight request finishes on the code it started on
and the next request builds the patch's futures. Generic instantiations
and shims: the decision refuses edits to generic bodies, so they still
run the same code, and what they call is redirected.

**What rebuilds instead** (`dev_overlay::native`, decided from the
sources the running binary was built from, which the session reads when
each server build starts):

- anything the web's decision calls a shape change — a signature, a
  type, an item, an attribute, a `static`;
- a changed `const` value;
- a changed generic, `#[inline]`, `const fn`, `async fn` (so a
  `#[server]` fn's body) or `impl Trait` body, or a trait default
  method: their copies or their futures' layouts live where a redirect
  does not reach;
- an edit inside a closure or an `async` block: one built before the
  patch (a route handler registered at startup, a spawned task) would
  keep its old body while the session reported the edit applied;
- an item declared inside a body, `fn main`, an unmangled
  (`#[no_mangle]`, `extern`) function;
- a new, deleted or unparsable file, a manifest, `build.rs`;
- a save to a crate no server build has compiled since the tier was
  armed (no capture yet — that rebuild captures it);
- anything that fails on the way: the patch link, the agent's `dlopen`,
  a server that is not the last build yet, an edited function shorter than
  the agent's 16-byte jump when the patch loads out of `b` reach;
- a replay past its budget, 60 s by default. It is killed, which leaves the
  incremental session and every build artifact as they were, and the save
  rebuilds. `IDEALYST_SERVER_PATCH_BUDGET_SECS=<seconds>` sets it (fractions
  are fine; `0` is no limit).

The decision is `decided` for target `server`; a patch is `patch_step`s
and a `patch_built` naming the functions redirected (`build-metrics.jsonl`
records `hot patch: N function(s) redirected`), and a failed one a
`patch_failed`, after which the watcher runs the usual `cargo build` and
respawn. A rebuild request (`r`) rebuilds, unless `--no-watch` has saves
to apply: a request that releases them is those saves, and they are decided
like any other, so `--no-watch` patches too. A request with nothing queued and
nothing moved on disk is a forced rebuild.

**Staleness you can still meet.** A patch changes what runs from each
function's next call. State computed when the server started — a router
built in a plain function, a config read in `main`'s callees — is not
recomputed. Request a rebuild when an edit only matters at startup.

arm64 macOS and Linux only (a dev container on an Apple silicon Mac is
arm64 Linux). A project that configures its own cargo `runner` replaces
`idealyst run-linked`, so its server never loads the agent and every
server save rebuilds. So does a target directory on a Docker Desktop bind
mount of a macOS folder: cargo recompiles there on `cargo run`, so the
running server is not the build the session read. The session warns
about that mount; put the target directory on a container-local volume.

### What the app is handed

Everything the session advertises to its apps — `IDEALYST_SERVER_URL`
for a full-stack project, `IDEALYST_TEST_DRIVER` under `idealyst test`,
the robot relay URL in local mode, the bridge port settings, and each
`--app-env KEY=VALUE` (or bare `--app-env KEY`, passing this process's
value; repeatable) — reaches the app on every platform:

| app | how |
|---|---|
| desktop (macOS, Linux, Windows, terminal), the runtime-server sidecar | its process environment |
| iOS simulator | `SIMCTL_CHILD_<name>` on `simctl launch` (simctl forwards only those, prefix stripped), and the dev bundle's `IdealystDevEnv` Info.plist dictionary for a launch without them |
| Android | the APK's `io.idealyst.env` manifest meta-data, replayed into the environment before the app mounts; each loopback URL's port gets an `adb reverse`; a value containing `;` cannot be carried |
| browser | `window.IDEALYST_TEST_DRIVER`, and `window.IDEALYST_APP_ENV` (an object of the `--app-env` strings) |

App code reads an `--app-env` variable the same way everywhere with
`idealyst::app_env("KEY") -> Option<String>`: the process environment
on native, the injected `IDEALYST_APP_ENV` object on web (the web boot
installs that reader before mounting).

**Reopening the app by hand** keeps this environment. An iOS app opened
from the simulator's home screen inherits none, so the dev build carries
it in Info.plist (`IdealystDevEnv`) and the app's `main` sets each variable
the launch did not pass, before UIKit or any thread starts. A variable the
launch did pass wins. A release build has no such key. The values are the
session's that built the app: after a session on other ports, reopen it
from that session's launch. Android reads its manifest meta-data on every
start (an emulator reboot drops the `adb reverse` tunnels until the next
dev launch).

`--emulator <AVD|serial>` picks the Android device the way `--simulator`
picks the iOS one: an online device with that serial or a running
emulator of that AVD is used even when other devices are up, else the AVD
is booted.

## Escape hatches and diagnostics

- `IDEALYST_RUNTIME_SERVER_NO_HOTPATCH=1` forces every save through the
  respawn path. Useful for A/B timing and for isolating a suspected
  patch bug.
- `--split` on a local `dev --web` stands the web hot-patch tier down;
  body edits rebuild and reload.
- `--experimental-build` turns on the experimental tiers, off by
  default: on a local `dev --web` a save that only adds items is hot
  patched instead of rebuilt ([Adding items](#adding-items)), and a
  full-stack session on arm64 macOS or Linux patches its running
  server in place
  ([The server is patched in place](#the-server-is-patched-in-place)).
  `--experimental-web-additive` and `--experimental-server-patch` turn on
  one of the two alone.
- `IDEALYST_HOTPATCH_NO_SEED=1` skips the background replays that warm
  the replay cache after each base build; `IDEALYST_HOTPATCH_SEED_JOBS=<n>`
  sets how many run at once (see
  [What a save costs on the web](#what-a-save-costs-on-the-web)).
- `IDEALYST_SERVER_BUILD_NICE=0` builds a full-stack project's server
  at the session's own CPU priority instead of `nice` +10 (see
  [The server builds at lower CPU priority](#the-server-builds-at-lower-cpu-priority)).
- `IDEALYST_DEV_NO_RESUME=1` makes a web session build its base even
  when the last session's could be resumed (see
  [A restart resumes the patched base](#a-restart-resumes-the-patched-base)).
- `IDEALYST_HOTPATCH_KEEP_NAMES=1` serves the web patch WITH its `name`
  section, so a stack trace through patched code is readable in the
  browser (see [What a save costs on the web](#what-a-save-costs-on-the-web)).
- `idealyst dev --web` turns on framework features with `--features
  idealyst/dev,idealyst/hot-reload,idealyst/robot,idealyst/ui-overlay,idealyst/hydrate`.
  Cargo writes a dependency's feature into `Cargo.lock` only when a feature
  of the app crate names it, so without one every build re-resolves those
  packages from the registry (`Updating crates.io index`, a second or two
  and a network round trip each time). The session warns once when the lock
  misses any, with the line to add; `idealyst new` declares it already:
  `[features] dev-session = ["idealyst/dev", "idealyst/hot-reload",
  "idealyst/hydrate", "idealyst/robot", "idealyst/ui-overlay"]`. Nothing
  needs to enable it.
- Compiler flags for the web build. The CLI passes its flags to cargo as
  `CARGO_ENCODED_RUSTFLAGS`, so it first folds in what cargo would have
  used, in cargo's order: env `CARGO_ENCODED_RUSTFLAGS`, else env
  `RUSTFLAGS` (which also reaches every host build), else
  `[target.wasm32-unknown-unknown]` and matching `[target.'cfg(…)']`
  rustflags from cargo config (plus
  `CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS`), else `[build]
  rustflags`. `IDEALYST_WASM_RUSTFLAGS="-Zthreads=8"` is appended to the
  web build alone, whatever the source. This applies to `idealyst build
  --web` too.
- `IDEALYST_MEMORY_LIMIT_MB=<MB>` sets the CLI's memory cap outright
  (`0` disables it). Without it the cap is 4096 MB, raised automatically
  to half of the machine's memory (never below 4096 MB) in any session
  with a web target — a large app's base prep or split needs more than
  the default.
- `[hotpatch] …` lines from the web dev loop name each step of a patch
  build and, on failure, what it could not resolve; the rebuild it falls
  back to follows.
- `[dev] …` lines name the tier a save took and, on a rebuild, why.
- `[hotpatch] <files> · N function(s) redirected · decide …ms · cargo …ms
  · link …ms · … (total …ms)` breaks a built patch down, step by step
  (see `patch_step` under [Hooking into a dev session](#hooking-into-a-dev-session)); with several crates it
  ends with each one's replay time, or `reused`.
- `[dev-hot] call #N … jt_entries=… jt_hit=…` prints the first few
  dispatches after each patch. `jt_hit=None` on a function you expected
  to change means the table has no entry for it.
- `[runtime-server-app] … carrying N signal value(s) across the patch`
  is the state handoff.

## Turning it off

The whole substrate is behind one cargo feature,
`runtime-core/hot-reload`, which forwards to:

- `runtime-macros/hot-reload` — the emission (the split);
- `runtime-vocabulary/hot-reload` — the dispatch anchor (`glue::__hot`,
  a `dev-hot` re-export) and, through it, `runtime-world/hot-reload` —
  the kernel's state carry.

Off by default. Two things turn it on: `idealyst dev`'s generated
sidecar, and `idealyst dev --web` in local mode (the `hot-reload` framework
feature, which the `idealyst` entry crate forwards to the same crates plus
`backend-web`'s patch applier) unless `--split` is given. A production
build — `idealyst build` — carries none of it, and `runtime-macros`
emits the author's function verbatim.
