# backend-web

Web backend: drives DOM nodes. The reference backend, with the most complete
primitive coverage. Every framework test and example targets it first.

## Its JS boundary: web-glue

Every DOM operation, listener, timer, shim call and dev-tooling entry
point in this crate goes through `web-glue`: `web_glue::dom` classes with
web-sys's method names and signatures, `web_glue::js` for the JS
built-ins. `Host::Node` is `web_glue::dom::Node`. The eight `runtime/js/`
shims ship as `web_glue::js_module!`s (no run-time eval). Design and
measurements: [`docs/proposals/own-web-bindings.md`](../../../docs/proposals/own-web-bindings.md).

No web-sys or wasm-bindgen type crosses this crate's seams, and it depends on
neither (`wasm-bindgen-test` stays as the browser-test harness). A dropped file reaches
the file-picker SDK as a `web_glue::dom::File` (the type its
`picked_from_dropped` downcasts `DroppedFile.source` to), and SDKs return /
downcast `web_glue::dom::Node` as the host node; there is no `web_sys`
bridge.

An app whose linked module carries no wasm-bindgen metadata builds in **own
mode**: `idealyst build --web` / `dev --web` writes `pkg/<lib>.js` from the glue
alone and never runs the wasm-bindgen CLI. A page is **hybrid** while any crate
in it still uses wasm-bindgen (wgpu, an app's own web-sys): the build extracts
the glue before wasm-bindgen runs and writes `pkg/__idealyst_glue.js` after
(`build_web::own_glue`).

A crate that uses web-sys types must enable the web-sys features it uses
itself: this crate no longer enables ~60 of them for everyone, and code
that compiled only because of that unification fails to build alone.

Listener ownership, which the port made uniform:

- a listener a node's teardown must detach → `WebBackend::track_listener`
  (a `web_glue::dom::Listener`: detaches BEFORE its closure drops);
- a `window` / `document` listener → a `Listener` held by its owner;
- a listener that lives exactly as long as its element →
  `glue_dom::listen_for_element_lifetime` (the element owns it; the Rust
  closure is released when JS collects the element). Never a backend-held
  `Vec` of closures — that pinned them for the life of the page.
- a handler that may be re-entered (`scroll` re-fired by its own layout
  write, a focus trap's own `.focus()`) → the `_fn` variants
  (`web_glue::Closure::new_fn`); `FnMut` refuses re-entry loudly.

**Running the browser tests:** `cargo test -p backend-web --target
wasm32-unknown-unknown` with `CHROMEDRIVER` set. The workspace's wasm32
runner (`scripts/wasm-glue-test-runner.sh`, `.cargo/config.toml`) supplies
`__idealyst_glue.js` to the test page; `wasm-pack test` bypasses it and the
tests cannot load.

The suite runs in Chrome. Without `CHROMEDRIVER`, `wasm-bindgen-test-runner`
takes the first driver it finds, which on macOS is `/usr/bin/safaridriver`.
The suite runs in Safari too, with two differences:

- The leak tests collect garbage through `window.gc` (Chrome's
  `--js-flags=--expose-gc`, from `webdriver.json`). Safari has no way to
  expose one, so in WebKit they return early (`tests::skip_in_webkit`),
  report `ok`, and log `skipped in WebKit: …` to the console. A Chrome
  started without the flag still fails them.
- Which traversal wins when the user's Forward races an app's `pop()` is
  the browser's call: Chrome drops the pop's back, WebKit drops the
  Forward. The race test asserts what must hold in both (the screen is
  the one the URL names) and Chrome's landing only in Chrome.

The scrollbar tests force a bar with `::-webkit-scrollbar` and measure the
thickness the browser draws (15px in Chrome; Safari's can measure 14), so
they mean the same in both. Safari runs only what it renders: tests that
wait on `ResizeObserver` or animation frames stall, and the runner kills
the driver, while the Safari window is hidden or the screen is locked.

A chromedriver must match Chrome's major version; one that doesn't refuses to
start unless it is run with `--disable-build-check` (a two-line wrapper
script named by `CHROMEDRIVER` does it).

## Bootstrap: every web host must do this

Before constructing a `WebBackend` or booting a tree, the host **must**
call:

```rust
backend_web::install_scheduler();
backend_web::install_time_source();
```

- **`install_scheduler`** wires `runtime_core::scheduling::after_ms` /
  `schedule_microtask` / `request_animation_frame` to `setTimeout` /
  `queueMicrotask` / `requestAnimationFrame`. Without it, timer-driven
  features (presence animations, anything that calls `after_ms`) fire
  synchronously or never fire at all.
- **`install_time_source`** wires `runtime_core::time::now_micros` to
  `performance.now()`. Without it, `now_micros()` returns 0 on wasm32, which
  means every `PhaseTimer` records duration 0; counts are real but timings
  are useless.

Both are documented as project-memory entries (`project_web_bootstrap_scheduler`)
because the failure mode (animations and `debug-stats` silently no-oping)
is non-obvious. `newcore::start_in(...)` — the standard web boot entry —
performs both installs itself (they are idempotent); a host that wires
the backend up by hand must call them.

## File layout

- **`style.rs`**: CSS converters (`rules_to_css` + per-enum helpers),
  stylesheet rule-index bookkeeping (`insert_rule` / `delete_rule` on
  `WebBackend`), and the register/apply inherent methods that live next to
  the data they mutate (the `caps::StyleOps` impl delegates to them).
- **`defaults.rs`**: global baselines, including the `.ui-default` class,
  spinner keyframes, the JS shims (as web-glue modules), and dynamic-slot
  teardown.
- **`glue_dom.rs`**: listener helpers, element-lifetime callbacks, the shim callback shapes.
- **`primitives/`**: one module per primitive. Each owns its
  create/update functions, any `Ops` impl, and the `make_*_handle` builder.
- **`newcore.rs`**: the `impl Host for WebBackend` block plus all ~30
  `impl caps::*Ops for WebBackend` blocks. A thin delegation layer over
  the inherent `*_impl` methods and the `primitives/` modules.
- **`batch_queue.rs`** + **`animated.rs`**: the JS-side dispatcher pattern
  for reactive bindings. A single FFI call ships a batch of property writes
  rather than one call per property; the JS dispatcher reads capability
  flags to choose the fastest available update path.
- **`dev_transport.rs`** (feature `runtime-server`): WebSocket + rAF
  outbound pump for hot-reload / runtime-server over the wire protocol on web.

## Style architecture

All minted classes live in one shared `<style>` sheet. Two caches map
resolved styles to classes, both keyed by content (the class name is a
hash of the rule content, so equal content always names the same class)
and both refcounted:

1. **Pre-generated cache.** Classes minted via `register_stylesheet`, one
   flat rule each. Lifecycle follows the framework's `register_stylesheet`
   / `unregister_stylesheet` calls.
2. **Dynamic cache.** Classes minted at apply time when a node's resolved
   style matches no pre-generated class. Every node that resolves to the
   same content shares one entry; each styled node holds at most one
   dynamic slot. A class with `state`, `breakpoint` or `container` blocks
   is a **rule group**: the base rule, then `@media (min-width: …)`
   overlays in ascending breakpoint order, then `@container` overlays,
   then state pseudo-class rules, inserted together by
   `insert_rule_group` with ascending physical indices. The overlays have
   the base's specificity and win only by sheet order, so that order is
   the contract.

Rule slots are recycled, not deleted: freeing a rule records its index,
and the next insert replaces it in place (`deleteRule` + `insertRule` at
the same index), so no other index moves. The rules for the class
lifecycle:

- **One copy per class.** When a dynamic entry's refcount reaches zero it
  stays in the cache, rules intact, until the next class flush
  (`flush_pending_classes`, a microtask). A remount in the same turn (a
  screen swap: the old instance unmounts, the new one mounts) revives the
  entry. Without this the new instance minted a second copy of the class
  into lower recycled slots, the two copies' `@media` rules interleaved,
  and a leftover lower-breakpoint rule from the old copy beat the new
  copy's higher one (LumiTask #3671).
- **A group retires as a whole.** At the flush, a retired rule group's
  slots are all overwritten with a never-matching placeholder in one
  synchronous pass before they join the free list. Freed slots otherwise
  keep their old text until recycled, one at a time, and a partly
  recycled group left live overlays that a later re-mint of the same
  class lost to. A single-rule class skips the overwrite: its leftover
  text is identical to any later copy, so it cannot change the cascade.
- **Rules outlive the turn.** A restyled node keeps its old class until
  the batched class swap lands at the flush, so neither the deferred
  dynamic release nor a pre-generated class's quarantined slot is reused
  before then.

## Animation

`AnimatedValue::bind` silently no-ops on the web backend unless the host
also calls:

```rust
backend_web::install_global_self(&backend);
```

after `WebBackend::new`. See `project_web_install_global_self_for_animation`
in memory.

The animated-property write path goes through `WgpuViewOps`/`WgpuTextOps`-style
overrides on the web `Ops` types. The trait defaults are silent no-ops, and
a backend that skips the overrides drops every `AV.bind` write. Same hazard
as the wgpu backend (see `project_wgpu_viewops_animated`).
