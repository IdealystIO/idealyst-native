# Proposal: plugins (remote bundles from anyone, on every target)

> `design_live::DesignView`, `Palette` and `design-rules`, which this text
> builds on, are removed: design-live draws format-3 definitions
> ([design-live.md](../design-live.md)).

> **Status: approved; phases 1 (the sandbox, #3192), 2 (points, #3191), and
> 0 and 3 (the web table and web loader, #3190) built.** Nicho approved the
> proposal and its §9 answers on 2026-12-14.
> Phase 1 is in `remote_host::remote::{Sandbox, Limits, StopReason}`, phase 2
> in `#[plugin_point]`, `#[implements]` and `RemoteApp::{implementations,
> mount}`, phases 0 and 3 in `runtime_vocabulary::remote::table` and
> `build_web::remote_table`; all are documented in
> `docs/remote-components.md`. Decisions beyond this text are under
> [Phase 1 as built](#phase-1-as-built), [Phase 2 as built](#phase-2-as-built)
> and [Phases 0 and 3 as built](#phases-0-and-3-as-built). Written 2026-12-14 for four wants from Lumicode
> (ade), filed for its approved design
> `ade/docs/design/commands-plugins-artifacts.md` (Lumicode #3187). Nicho
> chose "proposal first" the same day, and answered every question in §9 as
> recommended on 2026-12-14 (see [Decisions](#9-decisions)).

| Want | What | Lumicode slice waiting on it |
|---|---|---|
| [#3190](https://lumitask.app/lumi/idealyst/t/3190) | Remote bundles at runtime on web: one signed bundle mounts on web and host-winit, unchanged | P4 (interface half on web) |
| [#3191](https://lumitask.app/lumi/idealyst/t/3191) | App-defined plugin points that bundles unknown at build time implement | P3 (interface half on the GPU host) |
| [#3192](https://lumitask.app/lumi/idealyst/t/3192) | A sandbox for untrusted bundles: per-bundle host functions, a component allowlist, limits | P3, and P4 on web |
| [#3193](https://lumitask.app/lumi/idealyst/t/3193) | A live design-model renderer apps link (web and GPU), plus the palette's vocabulary as JSON | R3 (live artifacts) |

Read for this: `docs/remote-components.md`, `remote-components-internals.md`,
`crates/streaming/host` (`remote.rs`, `kernel.rs`),
`crates/runtime/vocabulary/src/remote/`, `crates/design/*`,
`docs/proposals/design-mcp.md`, and Lumicode's design.

## In one paragraph

Remote components today are **your own code, shipped later**: the app names
its bundles at build time, every bundle sees every app component and every
`Remote` context, nothing limits how long a bundle runs, and on web `remote`
does nothing. Lumicode wants the opposite case, **someone else's code,
installed at runtime**: the app declares **points** (component signatures in a
shared crate), any bundle implements them under its own names, and each bundle
runs in a **sandbox** the app sets per bundle (the host functions, components,
context and primitives it may reach, and fuel, memory and stack limits), the
same on native and on web. The plan keeps **one runtime**: remote-host and
wasmi, compiled for web too, so a bundle behaves the same everywhere, and one
`Sandbox` type checked in one place. The fourth want is different in kind: a
design model is data, not code, so it needs no sandbox. It needs a live
renderer an app can link (design-host's walker, without SSR) and the same
thing web remote needs: **a table of the app's components that survives a
wasm link**. That table is the one piece all four share.

---

## 1. What exists, and the gaps

| | Today | Gap for plugins |
|---|---|---|
| Engine | wasmi 2, `portable-dispatch`, one `Engine` per loader, no fuel | No fuel, no memory or stack limit |
| Who chooses a bundle | The app's `Cargo.toml` (`[package.metadata.idealyst.remote]`) and `install`/`set` by name | Fine for loading; but mount is **by the app's own component**: a bundle can only fill a `#[component(remote)]` the app compiled |
| What a bundle exports | `__idealyst_remote_<path>::<Name>` mount functions | No way to export "an implementation of point P named `pr`" |
| Which bundle serves a component | The first bundle whose exports include its mount function | An untrusted bundle exporting `__idealyst_remote_myapp::Checkout` would take over the app's own remote component |
| Host functions | `Options::host_fns`, one list per loader | Must be per bundle |
| Trust | `Options::trust`, one policy per loader | Must be per bundle (each plugin pins its author's key) |
| App components | Every `#[component]` registers in `APP_COMPONENTS` (a `linkme` slice); any bundle may build any of them | Needs an allowlist per bundle; and `linkme` has no wasm32, so web has no registry at all |
| Context | Every `#[derive(Remote)]` type is offered to every bundle | Needs an allowlist per bundle |
| Primitives | Every builtin crosses except `graphics` and `lazy` | `link` opens a URL, `image` fetches one, overlays escape the component's box: a sandbox needs a say |
| Panics and faults | The first trap stops the bundle; its components show the message; the app runs on | Good base: a limit becomes one more way to stop |
| App-side cost | A bundle's signals, effects, callbacks and scopes are slots in the **app's** arena | A bundle's linear-memory cap doesn't bound them |
| Web | `#[component(remote)]` compiles its body in; the host side of `remote` is `cfg`'d out on wasm32 | No loader on web |
| Design models | design-host renders over SSR, in a host build with `previews` on, finding components through `inventory` | An app can't link it; `inventory` registrations are pruned from a wasm bundle |

---

## 2. One runtime, one sandbox, one component table

Three shared pieces carry all four wants.

**One runtime: remote-host with wasmi, on every target.** On web the app's
own wasm links wasmi and interprets the bundle, exactly as native does. One
loader (`kernel.rs`), one codec, one fuel meter, one set of traps and faults.
The alternative (the browser's own `WebAssembly`, with fuel counters inserted
into the bundle at load) is faster but is a second loader behind a JS
boundary, with different stack and memory semantics; see question 1.

**One sandbox: `Sandbox`, per bundle.** It holds what a bundle may reach and
its limits. remote-host enforces the engine side (fuel, memory, stack, host
functions); the vocabulary's host side enforces the tree side (components,
context, primitives, quotas), because that is where a bundle's requests are
decoded today. A bundle loaded without one behaves exactly as today.

**One component table: the app's components by name, built so a wasm link
keeps it.** Native builds keep their link-time slices (`linkme`, `inventory`).
On web, `idealyst build`/`dev --web` generates the table from the catalog, as
the docs app already does for previews (each `#[component]` exports a
`#[no_mangle]` symbol; the generated `extern` block names them, which is the
path that survives wasm dead-code removal and wasm-split). Both the remote
loader (to build an app component a bundle asks for) and the design renderer
(to build a model's node) read it. The allowlist of a sandbox and the palette
of a design renderer are the same type, `ComponentSet`: a set of crate or path
prefixes over that table.

```text
            ┌──────────── app (native, host-winit, or web wasm) ────────────┐
 bundle ──▶ │ remote-host (wasmi)  ── Sandbox: fuel, memory, stack, host fns │
  .wasm     │        │ kernel bridge, element codec                          │
            │        ▼                                                       │
            │ vocabulary host side ─ Sandbox: ComponentSet, contexts,        │
            │        │               primitives, quotas                      │
            │        ▼                                                       │
 model ───▶ │ design-live ─────────── ComponentSet (the palette)             │
  .json     │        │                                                       │
            │        ▼                                                       │
            │ component table (linkme natively, generated on web)            │
            │        ▼                                                       │
            │ the app's backend: DOM, wgpu, UIKit, AppKit, Android           │
            └───────────────────────────────────────────────────────────────┘
```

Nothing backend-specific happens above the backend line. A bundle's tree and a
model's tree are both ordinary `Element`s by the time a backend sees them, so
UIKit, AppKit, Android, DOM and wgpu need no change (rule 7).

---

## 3. #3192: the sandbox

Built first: points and web both lean on it, and it closes the takeover hole
in §1.

### 3.1 Author-facing API

```rust
use remote_host::remote::{install_empty, Options, Sandbox, Limits, ComponentSet, Trust, PublicKey};

let plugins = install_empty(Options::default());

let sandbox = Sandbox::new()
    // What it may call: Lumicode's six functions, nothing of idea-ui's.
    .host_fns(lumicode_plugin_ui::host_fns())
    // What it may build: idea-ui and the layout kit, not Lumicode's own.
    .components(ComponentSet::crates(["idea_ui", "idea_ui_layout"]))
    // No `inject` reaches the app's context.
    .contexts(ComponentSet::none())
    // Its author's key, pinned at install (Lumicode's TOFU).
    .trust(Trust::default().key(PublicKey::from_hex(&plugin.key)?).require_signature())
    .limits(Limits::default());           // §3.3; every field can be set

plugins.set_sandboxed("acme.pulls", &ui_wasm, sandbox)?;

plugins.on_stopped(|bundle, reason| {
    // reason: Panic(msg) | OutOfFuel | Memory | Stack | Quota(what) | Fault(msg) | Denied(what)
    lumicode::plugins::mark_stopped(bundle, &reason);
});
```

- `set_sandboxed` is `set` with a per-bundle policy. `Options` keeps its
  meaning as the loader's default for `set`/`install`/`reload`, so trusted
  apps change nothing.
- A sandboxed bundle **never serves the app's `#[component(remote)]`s**. It
  is reached only through points (§4). That closes the takeover in §1.
- `remote_bundle::key_id(wasm)` reads the signer's id before trust, so an app
  can show "signed by acc15dd0…" at install. The public key itself comes with
  the plugin (Lumicode's manifest); the signature section holds only its id.

### 3.2 What a sandboxed bundle can reach

| Reach | Default in a sandbox | How the app opens it |
|---|---|---|
| Host functions | none | `.host_fns(..)`; framework functions (`idea_ui::host_fns()`, theme) only if listed |
| App components | none | `.components(ComponentSet::crates([..]))` or `.paths([..])` |
| Context (`inject`) | none | `.contexts(..)` by type path |
| Navigator handles | only what a point's props pass | a point's props are the app's choice, so the app decides |
| Signals | only those in a point's props | same |
| `link` (opens a URL) | denied | `.open_url(|url| -> bool)`: the app decides per URL (Lumicode shows the address first) |
| `image` / `ImageSource::Url` | `asset:` and `data:` only | `.image_hosts(["avatars.githubusercontent.com"])` |
| Overlays (`overlay`, `anchored_overlay`, a `Modal`) | denied | `.overlays(true)`; a plugin drawing a sign-in dialog over the app is the phishing case |
| Raw key and pointer hooks beyond its own nodes (app-level shortcuts) | denied | not offered |
| `graphics`, `lazy` | never (as today) | — |
| Other bundles' handles | never (as today: the caller is stopped) | — |

A denied request is decided where it is decoded: the component, prop or
primitive shows an error in its place naming what was denied (as a missing
app component does today), and `on_stopped` is **not** called: an older
plugin asking for something the app stopped offering should degrade, not
die. Asking for an unlisted **host function** is refused at load, as today,
because the imports are known before any code runs. A release bundle's
`requires` lists every component it builds, so `check` also refuses at load a
release bundle that names a component outside its `ComponentSet`, with every
problem named.

### 3.3 Limits

| Limit | Default (to be fixed by measurement, §8) | Over it |
|---|---|---|
| Fuel per entry into the bundle | about 200 ms of interpretation on an M3 | stopped: `OutOfFuel` |
| Linear memory | 64 MB | stopped: `Memory` |
| Wasm stack (recursion) | wasmi's limit on the sandbox engine, sized to pass the showcase | stopped: `Stack` |
| Kernel slots it owns (signals, memos, effects, scopes) | 50 000 | stopped: `Quota("signals")` |
| Live callback ids (handlers, getters, row builders) | 50 000 | stopped: `Quota("callbacks")` |
| Elements in one decoded tree | 20 000 | that tree shows an error |
| One reply's bytes | 16 MB | stopped: `Fault` |
| Async host calls in flight | 32 | the call fails with an error the bundle sees |

- **"Per entry"** is every outermost call from the app into the bundle: a
  mount, an effect run, a handler, a getter, a row build, an async
  completion. Nested calls (bundle → app → bundle) share the outer budget. The
  loader refills the fuel at each outermost entry, so a bundle can't save
  fuel up.
- **Fuel, not wall time.** wasmi's fuel is exact and the same on every
  machine and on web, so a test pins it. There is no way to interrupt wasm
  on web by time anyway.
- **Why stopping, not failing the call.** Running out of fuel traps in the
  middle of the bundle's own code, with its internal state half-updated,
  which is exactly why a panic stops a bundle today. Same rule, same path
  (`poison`): kernel frames unwound, its components remount to their error,
  its async tasks cancelled (new: today an async host call's result is
  dropped on a stopped bundle, but the app-side future runs to its end; a
  sandboxed bundle's are aborted with their scope).
- **App-side quotas exist because the bridged kernel puts a bundle's state in
  the app's arena.** A bundle that creates signals in a loop costs app
  memory its 64 MB never sees. The loader already tags every request with
  the bundle id (`KState::bundle`), so counting is one counter per bundle.
- **Fuel only for sandboxed bundles.** wasmi turns fuel on per `Engine`
  (`Config::consume_fuel`), and metering slows every instruction. The loader
  keeps two engines: today's for trusted bundles, a metered one for
  sandboxed ones. Trusted bundles pay nothing.

### 3.4 Security model

- **Trust.** Who may author a bundle is the app's policy, per bundle:
  require a signature from a pinned key (Lumicode: the key pinned at first
  install, rotations signed by the old key; that chain is Lumicode's, the
  framework checks one bundle against one `Trust`). Checked before the
  module is parsed, as today.
- **Signing proves the author, not safety.** A signed plugin from anyone is
  still untrusted code. The sandbox, not the signature, is what keeps it in.
- **Isolation is by construction, not by checks on code.** A bundle is wasm
  in an interpreter with no WASI and three import modules. It reaches the app
  only through those imports: the kernel bridge (scoped to its own slots and
  the signals the app handed it), the element codec (decoded against the
  sandbox), and its listed host functions. It has no ambient access to
  memory, files, network, clipboard or other bundles.
- **What still reaches outside:** whatever its host functions do (the app's
  responsibility; Lumicode's go through its daemon, which checks grants), an
  allowed `image` host (a fetch, so a channel for data out: keep the list
  short), an allowed `open_url`.
- **Denial of service.** Fuel per entry bounds a hang; memory, stack and the
  app-side quotas bound growth. What is not bounded: work the app does on a
  bundle's behalf in its own code (a heavy app component, a host function).
  The app chooses what to offer.
- **Faults.** A bundle that sends garbage, writes a signal it wasn't given,
  or calls another bundle's handle is stopped (today's rule), never panics
  the app (release apps are `panic = "abort"`).

### 3.5 Native, GPU and web

Every rule above is in remote-host and the vocabulary's host side, so it is
the same on UIKit, AppKit, Android, host-winit + wgpu and web. iOS already
needs an interpreter (no JIT); the sandbox adds nothing platform-specific.

---

## 4. #3191: plugin points

### 4.1 Author-facing API

**A point**, in a crate both sides compile:

```rust
// lumicode-plugin-ui/src/lib.rs
use runtime_core::{plugin_point, Remote, ReadSignal, Signal};

#[derive(Clone, Debug, PartialEq, Remote)]
pub struct SessionHead { pub id: String, pub title: String, pub state: String }

/// A tab in the preview pane.
#[plugin_point]
pub fn PreviewTab(session: ReadSignal<SessionHead>, state: Signal<String>, width: ReadSignal<f32>);
```

`#[plugin_point]` takes a body-less signature and generates:

- `PreviewTabProps { session, state, width }`, the props, with the same
  rules as `#[component(remote)]` parameters (values, `#[derive(Remote)]`,
  signals, navigator refs; no callbacks or children);
- `PreviewTab`, a unit type implementing `PluginPoint` (`type Props`, its
  path `lumicode_plugin_ui::PreviewTab`, and its props' shape);
- in a bundle build, what `#[implements]` needs to export against it.

**An implementation**, in a plugin's bundle crate:

```rust
use lumicode_plugin_ui::{PreviewTab, SessionHead};

#[implements(PreviewTab, name = "pr")]
fn PullRequestTab(session: ReadSignal<SessionHead>, state: Signal<String>, width: ReadSignal<f32>) -> Element {
    ui! {
        Card() {
            text() { f"Pull request for {session.get().title}" }
        }
    }
}

#[implements(PreviewTab, name = "checks")]
fn ChecksTab(session: ReadSignal<SessionHead>, state: Signal<String>, width: ReadSignal<f32>) -> Element { … }
```

- `name` defaults to the function's name. Names are the bundle's own: two
  bundles can both implement `PreviewTab` as `"pr"`.
- The macro checks the signature against `PreviewTabProps` at compile time
  (it emits a call taking the props struct apart into the function's
  arguments), so a mismatch is a compile error in the plugin, not a runtime
  surprise.
- In the bundle build it exports
  `__idealyst_point_lumicode_plugin_ui::PreviewTab::pr`, a mount function
  with the same ABI as a remote component's. It is a component like any
  other: `ui!`, signals, idea-ui from the app.

**The app** lists and mounts them:

```rust
// What a loaded bundle offers.
for imp in plugins.implementations("acme.pulls") {
    // imp.point: "lumicode_plugin_ui::PreviewTab", imp.name: "pr", imp.shape: the props' shape
}

// Mount one. An Element: put it anywhere.
let tab: Element = plugins
    .mount::<PreviewTab>("acme.pulls", "pr", PreviewTabProps { session, state, width })
    .fallback(|why| ui! { text() { f"Plugin unavailable: {why}" } });
```

- `mount` returns an `Element` that follows the bundle: replaced bundle →
  remounts (app signals carry over, as today); stopped or removed → the
  fallback, or the standard error place without one. Lumicode's `ChatRow`
  falls back to the plain notice line this way.
- Mounting an implementation the bundle doesn't have, or whose props shape
  differs from the app's point, shows the fallback with the reason.
- The app declares which points it offers in `Options`/`Sandbox`
  (`.points([PreviewTab::def(), …])`): a bundle exporting an implementation
  of a point the app doesn't offer is refused at load (release) or that
  implementation is left out of `implementations` (development bundle).

### 4.2 Requires and provides

A release bundle's `requires` gains `points`: each implementation's point
path, name and props shape (a new `Site` kind recorded by `#[implements]`,
read like the others). `Provides` gains `points: BTreeMap<path, shape>`;
`check` reports a point the app doesn't offer, or offers with another
shape, with every problem named. `provides.id()` covers points, so an OTA
index (Lumicode's `update_url`) can skip a release that needs a newer app.

### 4.3 Points and remote components side by side

`#[component(remote)]` stays what it is: the app's own component, with its
body shipped later, mounted by the app's own call. A point is the reverse:
the app owns the signature, the bundle owns the names. Both use the same
mount ABI, codec, kernel bridge and stop path; only the lookup differs. A
trusted bundle may export both. A sandboxed bundle exports only points (§3.1).

### 4.4 Backends

None. A point's mount is the same Element pipeline as a remote component's.
host-winit, UIKit, AppKit, Android and web (after §5) render it as any tree.

---

## 5. #3190: bundles at runtime on web

### 5.1 Author-facing API

The same calls as native. The bytes come from wherever the app fetches them
(Lumicode: `GET /api/v1/plugins/{id}/ui.wasm?v=<sha>` with its sign-in):

```rust
let bytes = fetch_ui_wasm(&plugin).await?;            // the app's own HTTP client
plugins.set_sandboxed(&plugin.id, &bytes, sandbox)?;   // same call, same checks
let tab = plugins.mount::<PreviewTab>(&plugin.id, "pr", props);
```

One `.wasm`, signed once, mounts unchanged in a web app and a host-winit
app. `remote_host::fetch` (a plain `http://` GET for development) stays
native-only.

**`#[component(remote)]` on web is unchanged**: it still compiles its body
into the web build, since a web app is itself downloaded. Runtime loading on
web is for bundles the app didn't compile: points, and `set`/`install` (see
question 3).

### 5.2 How web implements it

1. **remote-host builds for `wasm32-unknown-unknown` (web).** wasmi,
   `ed25519-dalek` and `sha2` already do; `fetch.rs` is `cfg`'d out. The
   loader's single thread is the browser's main thread, as the app's is.
2. **The vocabulary's host side compiles on web.** Today its `cfg`s read
   `not(target_arch = "wasm32")` for "the app build". They become
   `not(idealyst_stream_guest)` (the bundle flag is a `--cfg`, so it can't
   leak into an app build), and the three `linkme` slices
   (`APP_COMPONENTS`, `KEYED`, `REMOTE_MOUNTS`) read from the component
   table on web (§2).
3. **The component table on web.** `#[component]` (under `remote`) exports a
   `#[no_mangle]` function returning its `AppComponent` entry; `#[derive(Remote)]`
   keyed types and contexts likewise. `idealyst build --web`/`dev --web`,
   when the app has `remote` on, writes the `extern` block from the catalog
   and a table that names each symbol, so the linker keeps exactly the
   components the app links. Same mechanism as the docs app's previews; it
   survives wasm-split because the table is ordinary code, not a
   constructor section.
4. **Async host functions** run on the app's executor, which on web is the
   browser's (`spawn_local` under the driver), as any `spawn_then` does.
5. **Stack.** `portable-dispatch` never grows the native stack, which on web
   is the browser's wasm stack; `regression_bundle_runs_on_a_2mb_thread`'s
   web twin pins it.
6. **Cost on web.** wasmi adds to the app's wasm (measure: expect a few
   hundred KB before compression) and interprets at the speed of a
   browser-compiled interpreter. Measured in phase 3 against the native
   numbers in `remote-components-internals.md`; if it is too slow, the
   `Engine` seam in question 1 is where a browser-`WebAssembly` engine would
   go, behind the same loader API.

### 5.3 host-winit

host-winit + render-wgpu is a native build, so the native loader already
applies; what's missing is proof. Phase 3 adds a headless host-winit test
that mounts the same signed bundle the web test mounts and compares the
scene trees.

---

## 6. #3193: a live design-model renderer, and the vocabulary as JSON

### 6.1 Why no sandbox

A design model is data in a closed vocabulary: components from the palette,
values typed by their `Control`s, state, the closed actions (`set`,
`toggle`, `toast`, `navigate`), handler slots that do nothing, and `code`
nodes that draw their slot's name. It runs no author code, so it needs no
interpreter and no fuel. What it needs from the plugin work is the component
table (§2), and its palette is a `ComponentSet`, the same type as a
sandbox's allowlist. Lumicode's caps (256 KB, 500 nodes) bound its size; the
renderer adds its own (nodes, depth) so a model can't grow a render without
end.

### 6.2 Author-facing API

```rust
use design_live::{DesignView, Palette, Selection};

// Once: the palette the app links.
let palette = Palette::new(ComponentSet::crates(["idea_ui", "idea_ui_layout"]));

// The model: a signal the app updates as revisions arrive.
let model: Signal<design_model::Model> = signal(first_revision);
let selected: Signal<Option<String>> = signal(None);     // a node id

ui! {
    DesignView(
        model = model.read_only(),
        palette = palette,
        on_select = selected.write_only(),   // a press on a node, for the editor later
        state = forced_state,                // optional: hold a dialog open, as the preview tab's switches do
    )
}
```

- **Live**: real signals for the model's `state`; `set` and `toggle` run;
  `toast` calls idea-ui's `push_toast`; `navigate` moves between the model's
  screens (a model with one screen has nowhere to go, and phase 2 of
  design-mcp adds app files with routes); handler slots do nothing.
- **Tagged**: each rendered node carries its model node id through the
  `NodeTag` mechanism `ui!` hot reload uses, so `on_select` and the Robot
  find it.
- **Patched by node id**: a new revision rebuilds only nodes whose own
  component or props changed. State signals are keyed by state name and
  type, so a switch the user flipped stays flipped across an edit that
  doesn't touch it. The walker renders each node in a reactive region keyed
  by its id and its props' hash, and children with keyed `for`.
- **Checked before building**: the model is checked against the palette's
  vocabulary (`design_model::check`) before any node builds. A model that
  doesn't check shows the check's errors in place, because on web a panic in
  a component is the end of the app (there's no thread to catch it on, as
  design-host does natively).

**The vocabulary as JSON, at build time:**

```sh
idealyst design vocabulary --crates idea-ui,idea-ui-layout --out vocabulary.json
```

It builds the same host design-host builds (previews on, native) and writes
`design_model::Vocabulary`, the JSON design-mcp's `vocabulary` tool already
serves. Lumicode's daemon serves it as `artifact_vocabulary` and checks
agents' ops against it. A test in design-live pins that the vocabulary and
the app's live palette list the same components with the same controls, so
the daemon can't accept a model the app can't draw.

### 6.3 How it is built

- **design-live**, a new crate: design-host's walker (`render.rs`'s
  `Builder`: nodes, regions, children, `if`/`for`, state, `read`/`bind`)
  moved out of the SSR wrapper, plus actions, tags and keyed patching. It
  returns an `Element`; any backend draws it.
- **design-host becomes a thin wrapper**: SSR, the probe theme, the outline,
  PNGs, spelling, over design-live's walker. One walker, so a preview in
  design-mcp and a live artifact in Lumicode can't disagree.
- **Building a node needs each component's "props from values" path**
  (`Preview::render_filled`), which today is in `previews`. Turning
  `runtime-core/previews` on in an app turns it on for every crate
  (cargo unifies features) and also compiles catalog docs and control JSON
  the app doesn't need. Proposed: a slimmer `design-live` feature on the
  vocabulary and macros that emits only the builder and its exported symbol;
  `previews` implies it. See question 5.
- **On web**, the builders are reached through the generated component
  table (§2), the docs app's exported-symbol path, not `inventory`.
- **GPU**: nothing extra; a host-winit app links design-live like any crate.

### 6.4 How it relates to the design-model MCP (#2785)

- design-mcp's proposal (§7, phase 3) already plans "a web build of the
  host … renders a model live in the builder, with real signals" and
  node-to-element tags. design-live **is** that piece, built now for
  Lumicode instead of later for the builder. Lumicode's visual editor and
  design-mcp's builder then share it.
- design-mcp keeps owning the model, ops, checks (`design-model`,
  `design-rules`) and code generation. design-live only draws.
- `design-model` must build for wasm32 for this (design-mcp §7 lists it);
  it is serde and data only.
- The crates reach apps through the registry (#3194, I-5, filed separately):
  design-model, design-rules, design-host, and now design-live.
- Decision 6 of design-mcp ("previews are web-only until the builder; long
  term GPU") is met by design-live's GPU path; design-mcp's own previews
  stay SSR + Chromium until it chooses otherwise.

---

## 7. Tests

Every rule above lands with a test that fails without it (rules 1 and 8).
Bundles for tests are built by the spike's existing bundle fixtures.

**Sandbox (#3192)**, in `crates/streaming/spike/tests/` (native) and run again
on web (§ web below):
- `sandbox_stops_a_looping_bundle`: a handler with `loop {}` → `OutOfFuel`,
  its places show the reason, `on_stopped` heard once, the app's own signals
  still flush, a second bundle unaffected.
- `sandbox_stops_unbounded_allocation`: a `Vec` grown each tick → `Memory`.
- `sandbox_stops_deep_recursion` → `Stack`, on a 2 MB thread.
- `sandbox_quota_signals_in_a_loop` → `Quota("signals")`, and the app's arena
  returns to its size before the mount.
- `sandbox_denies_unlisted_component`: a bundle building an app component
  outside its `ComponentSet` shows the denial in that place and keeps
  running; a release bundle naming it is refused at load by `check`.
- `sandbox_denies_unlisted_context`: `inject` returns `None`.
- `sandbox_denies_link_overlay_image`: each denied primitive shows its error;
  allowed by the sandbox, each works.
- `sandbox_bundle_cannot_serve_app_remote_component`: a sandboxed bundle
  exporting an app's `#[component(remote)]` name is never mounted for it.
- `sandbox_host_fns_are_per_bundle`: two bundles, two lists, each refused
  the other's function at load.
- `sandbox_trust_is_per_bundle`: two pinned keys; each bundle loads only
  under its own.
- `sandbox_async_tasks_cancelled_on_stop`: an in-flight async host call's
  app-side future is dropped when its bundle stops.
- `sandbox_fuel_refills_per_entry`: many short handlers never accumulate to
  a stop; nested bundle → app → bundle calls share one budget.
- `trusted_bundles_pay_no_fuel`: `bundle_cost.rs` numbers for an unsandboxed
  bundle unchanged.

**Points (#3191)**:
- `point_mounts_two_implementations_from_an_unseen_bundle` (the want's
  "done when"): the app crate has one point and no knowledge of the bundle.
- `point_implementations_lists_name_and_shape`.
- `point_props_shape_mismatch_falls_back`: a bundle built against an older
  point shape shows the fallback with the reason.
- `point_requires_checked_against_provides`: a release bundle implementing an
  unoffered point is refused at load, naming it.
- `point_reload_keeps_app_signals`: replacing the bundle remounts; the app's
  `Signal` passed in keeps its value.
- `implements_signature_mismatch_fails_to_compile`: a trybuild test.

**Web (#3190)**:
- `web_bundle_mounts_signed` (wasm-bindgen-test, headless Chromium): the
  signed spike bundle mounts through a point and renders its text; a tampered
  copy is refused.
- The sandbox tests above re-run under wasm-bindgen-test (the loader is the
  same code; this proves wasmi's fuel and limits hold in the browser).
- `web_component_table_survives_split`: an app built with wasm-split mounts a
  bundle that builds idea-ui's `Card`.
- `host_winit_and_web_render_the_same_bundle`: the same `.wasm` mounted
  headless on host-winit and on web produces the same scene tree (the want's
  "done when").

**design-live (#3193)**:
- `live_renders_fixture_settings_screen` on the GPU host headless and on web
  (the want's "done when"): the fixture's model, expected text present.
- `live_toggle_action_flips_state` and `live_set_action_sets_state`.
- `live_revision_patch_keeps_untouched_state`: flip a switch, apply an op on
  another node, the switch stays flipped and the untouched node isn't rebuilt
  (counted).
- `live_nodes_tagged_with_model_ids`: `find_element` by node id.
- `live_invalid_model_shows_check_errors`: a model naming a component outside
  the palette renders the check's errors, no panic.
- `vocabulary_json_matches_live_palette`.
- design-host's existing tests pass unchanged over the shared walker.

---

## 8. Phases

| Phase | What | Wants | Size (one worker) | Unblocks |
|---|---|---|---|---|
| 0 | The component table on web: exported symbols per component/keyed type/context, generated table in `idealyst build/dev --web`, vocabulary `cfg`s to `not(idealyst_stream_guest)` | shared | M (1–1.5 d) | 3, 4 on web |
| 1 | The sandbox natively: per-bundle `Sandbox`, `set_sandboxed`, `ComponentSet`, context and primitive policy, second (metered) engine, fuel per entry, `StoreLimits`, stack limit, app-side quotas, async cancel, `on_stopped`, no-serve rule; measure and set the default limits | #3192 | L (2–3 d) | Lumicode P3 |
| 2 | Points: `#[plugin_point]`, `#[implements]`, the export and `Site` kind, `implementations`, `mount::<P>`, fallback, `Provides::points` and `check` | #3191 | M–L (2 d) | Lumicode P3 |
| 3 | Web: remote-host on wasm32, wasm-bindgen-test suite, host-winit twin, size and speed measured and written in `remote-components-internals.md` | #3190 | M (1–1.5 d) | Lumicode P4 |
| 4 | design-live: walker out of design-host, actions, tags, keyed patching, the `design-live` feature, `idealyst design vocabulary`, GPU and web tests | #3193 | M–L (2 d) | Lumicode R3 (also needs #3194) |

Order: 1 and 2 first (they unblock Lumicode's largest slice, P3, on the GPU
host, with no web work). 0 next, then 3 and 4, which can run in parallel
once 0 lands. Docs move with each phase: `remote-components.md` (sandbox,
points, web; its "Limits" section loses "no time or memory limit"),
`remote-components-internals.md`, `ota.md` (points in `provides`),
design-mcp's proposal (§7 points to design-live), and the `idealyst` MCP's
docs for the new macros.

Each phase is additive: new APIs, new optional fields, nothing an existing
app calls changes. Minor bumps of remote-host, remote-bundle,
runtime-vocabulary, runtime-macros and the CLI (`Provides` gains a field:
the codec version doesn't change, `provides.id()` does, which OTA already
treats as a new app build).

---

## 9. Decisions

Nicho answered these on 2026-12-14, each as recommended.

1. **The engine on web: wasmi compiled into the app's wasm.** One loader
   and one fuel meter everywhere. The loader's engine sits behind a seam, so
   the browser's own `WebAssembly` (with fuel counters inserted at load) can
   come later if phase 3's measurements say web is too slow.
2. **The component registry on web: a table generated from the catalog**
   by `idealyst build/dev --web`, the docs app's exported-symbol path, not
   `inventory` in wasm.
3. **`#[component(remote)]` on web is unchanged**: it compiles its body in.
   Runtime loading on web is for points and bundles the app installs by
   name.
4. **Over a limit, the bundle is stopped**, as a panic stops it (its state
   is half-updated). **Limits apply only to sandboxed bundles**, which run
   on a metered engine; trusted bundles pay no fuel cost.
5. **design-live gets a slim `design-live` feature** that compiles only each
   component's build-from-values path; `previews` implies it. Both sizes are
   measured on Lumicode's web build in phase 4.
6. **`link`, image URLs outside a host list, and overlays are denied by
   default** in a sandbox, and opened per bundle (`.open_url`,
   `.image_hosts`, `.overlays`).
7. **Order: sandbox, then points, then the web table and web loader, then
   design-live**, as in §8.

No questions are open.

### Phase 1 as built

Nicho answered three more on 2026-12-14, each as recommended:

- **The link, image and overlay rules reach everything inside a plugin's
  tree**, the app components it builds included: the decoder provides the
  policy as context, and the `image`, `link`, text-link and `portal` mount
  handlers check it. A plugin allowed idea-ui can't open its `Modal` without
  `.overlays(true)`.
- **Over the async-call limit the bundle is stopped** with
  `Quota("async calls")`, rather than failing the call: the async host-function
  ABI has no error channel, and adding one would change the codec.
- **A denied image loads as a failed one**: nothing is fetched and `on_error`
  fires (an avatar falls back to its initials).

Differences from §3 worth knowing:

- `StopReason` has no `Denied` variant: a denial never stops a bundle (§3.2),
  so nothing would produce it. It is `#[non_exhaustive]`.
- The signal quota counts signals, memos, effects and context provisions.
  Scopes have no count of their own: a collecting scope holds only those
  (an empty one takes no table entry).
- Until points land, a sandboxed bundle is mounted only through the hidden
  `RemoteApp::__mount_export`, which points will be built on.
- The tests are in `crates/streaming/spike/tests/sandbox.rs` (native). Their
  web run is phase 3's.

### Phase 2 as built

Differences from §4 worth knowing:

- **Export names follow the implementing function, not the point.** An
  implementation exports `__idealyst_point_mount_<its own path>` and a
  description export, `__idealyst_point_info_<its own path>`, which the loader
  calls once at load for the point's path, the name and the props' shape. An
  attribute macro can't resolve the point's path, and `export_name` takes only
  a literal.
- **Parameter names are checked too**, not only types: two parameters of the
  same type swapped would otherwise compile and cross into each other.
- **`mount` checks the shape at run time** for every bundle, development or
  release: a mismatch falls back before the bundle is called. The fallback is
  given an `Unavailable` (no bundle, not offered, no implementation, shape,
  stopped, failed), whose `Display` is the sentence.
- **`implementations` lists an offered point's implementation even when its
  shape differs**; `mount` then falls back with `Unavailable::Shape`.
- **Points are offered per bundle on `Options` too** (`Options::points`), so
  a trusted bundle's implementations are reached the same way.
- **`remote_bundle::RULE` is 2**: `check` gained point problems, so every
  `Provides::id` changed once. `Provides::points` is left out of the JSON when
  empty.
- `provides(&host_fns)` is unchanged; `provides_with(&host_fns, &points)`
  adds the offered points.
- The tests are in `crates/streaming/spike/tests/points.rs`, against a plugin
  bundle (`spike-plugin`) the test app never links, and
  `runtime-vocabulary`'s `tests/point_compile_fail.rs`.

### Phases 0 and 3 as built

Nicho answered one more on 2026-12-14, as recommended:

- **The web table's names come from the linked module's exports, not the
  catalog** (decision 2 otherwise stands: the table is generated by
  `idealyst build/dev --web`). The catalog is extracted natively, so it lists
  components a web build leaves out (a `cfg`, a native-only feature), each an
  undefined symbol at link; and it would need a native catalog build before
  every web build. A `#[no_mangle]` function in any linked crate stays an
  export of the wasm bin, debug or release with LTO, so the build reads the
  exports it just linked, writes the table, and relinks only when it changed.

Differences from §2 and §5 worth knowing:

- **Each registration is an exported function** returning its entry,
  `__idealyst_table_<kind>__<hash>__<path>` (`<path>` is
  `module_path!()::<Name>`, so the build reads which component an export is
  from its name); the proc macros mint the name (`@table` on `__remote_app_component!`, `__remote_key!`,
  `__remote_context_entry!`, and `runtime_core::__remote_key_table!` for a
  `macro_rules!` like `tone!`). The hash covers the file, not the line, so an
  edit that moves a component doesn't rename it.
- **A stale table** (a registration deleted since the last build) fails the
  link on its undefined symbol; the build drops it, links without it, and
  writes the new one. `dev_events::process::CargoSummary::error_texts` is how
  it tells that failure from others.
- **`table::install` replaces the table and re-offers the contexts** if a
  loader had already offered them.
- **The `cfg`s became `not(idealyst_stream_guest)`** in the vocabulary and
  runtime-world (`bridge`), with the registration mechanism (link-time slice
  or export) chosen by `target_arch`.
- **remote-bundle's key generation is native-only**: `getrandom` on wasm32
  needs its `js` feature, which links wasm-bindgen into an app that has none.
- **No engine trait was added.** The loader uses wasmi directly, as before;
  the measured web costs (load ~2.5×, a press ~4× native, both well inside a
  frame; `remote-components-internals.md`) gave no reason to build a second
  engine, and the seam for one is the loader's `Engine`/`Store` use in
  `kernel.rs`.
- The tests are in `crates/streaming/spike/web`: `tests/web.rs`
  (wasm-bindgen-test, headless Chrome) and `tests/gpu.rs` (render-wgpu
  headless, the backend host-winit drives) mount the same signed bundle
  (byte-identical on both) and compare their Robot trees with
  `tests/panel.tree`; the web suite also reruns the fuel and memory limits,
  the trust check, and the no-table fallback.
- **`web_component_table_survives_split` (§7) was checked by hand**, not by a
  test in the suite: an app on the checkout built by `idealyst build --web`
  (the default build, wasm-split on) and loaded in headless Chrome mounted the
  signed plugin with the generated table. The first build relinked once, the
  next was one pass, and a table naming a deleted registration was retried
  without it and rewritten. The size the web loader adds is in
  `remote-components-internals.md`.

### #3300 as built: trimming the web table

Nicho chose, on 2026-12-14, a list in the app's Cargo.toml over an in-code
macro: `[package.metadata.idealyst.app.web] plugin_components`, the same
entries a `ComponentSet` takes. The table names only the listed components
(every keyed value and context stays). Dropping the registration exports
after the link saved 1% (each entry's function pointers were already in the
function table), so a listed app links through a linker shim
(`build_web::link_shim`) that keeps the registrations from being exported at
all, and the table's references are what keep the listed ones. Measured on
the test app: 5.84 MB → 3.26 MB main wasm (brotli 1.21 → 0.83 MB). The
export names now carry the item's path so the build can match the list.

### Phase 4 as built: design-live

Nicho answered these on 2026-12-14, each as recommended:

- **`Palette::new(ComponentSet, Vocabulary)`.** An app can't build the
  vocabulary itself (the export map comes from crate sources), so the
  palette takes the build-time JSON and the set narrows it.
- **`idealyst design vocabulary --project <dir> [--out <file>]`**, not
  `--crates`: a preview host is built per project, and its vocabulary is
  exactly what that app links.
- **Node ids reach the Robot as `test_id`s**, interned once per distinct
  id, through a new mount-time `robot::with_test_id(element, id)`: `NodeTag`
  is dev-only (`ui-overlay`) and the Robot never read it, and a component's
  built element can't take `.test_id` afterwards.
- **`toast` is `{"toast": "message"}`** (idea-ui's `push_toast`, neutral
  tone), added to the model, its check and codegen. `navigate` waits for
  models with routes.
- **Handlers reach the builder as `ControlValue::HandlerId(id)`**, resolved
  through `previews::with_handlers` while a node builds, so handlers inside
  records (a header's `Action`s) run too. `Action` and `Crumb` gained an
  `on_press` part. A runtime-vocabulary major.

Differences from §6 worth knowing:

- **`on_select` is not built.** Each node carries its id for an editor to
  map an element back; selecting by press needs an edit mode that takes
  presses from the components, which is the visual editor's work.
- **Children are guarded by their id list, not a keyed list.** A host
  without splicing (render-wgpu, SSR, the test host) rebuilds a keyed list
  whole whenever its items re-run, which rebuilt every child on every
  revision.
- **A `bind` on a controlled prop also fills its `on_change`**
  (`PropControl::from_bound` for a one-argument handler, `State::writer`),
  as generated code does: idea-ui's `Switch` and `Field` report edits there.
- **On web**, builders are a fourth kind in the generated table
  (`previews`); `__remote_table!` installs them under `design-live` with or
  without `remote`.
- **Limits:** 2000 nodes and depth 64 per revision.
- **Sizes (decision 5)** were measured on the settings fixture rather than
  Lumicode's build, which belongs to Lumicode: generated code 1.80 MB,
  live with `design-live` 4.92 MB, live with `previews` 6.26 MB (main wasm,
  release; `docs/design-live.md`).
- The tests are in `crates/design/live/tests` (host-mock and render-wgpu
  headless) and `crates/design/live/web` (wasm-bindgen-test, headless
  Chrome, with a committed vocabulary kept in step with the kit).
