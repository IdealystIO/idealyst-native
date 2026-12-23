# Extending the scene vocabulary

[AGENTS.md §3](../AGENTS.md) reserves builtins for fundamental primitives. Compose existing elements first. When a widget needs its own mounted node, give its SDK a payload type and a handler for each supported host.

## Register at boot

1. Build the element with `runtime_scene::item(payload, children)`. The registry indexes handlers by the concrete type's `TypeId`. Two SDKs can use the same name for distinct types. The scene erases the payload internally and restores its type at dispatch.
2. In the SDK's registration function, call `registry.register::<MyPrim, _>(mount)` on a `&mut Registry<H>`. The handler takes `(&mut MountCx<'_, H>, &Rc<MyPrim>, Vec<Element>)` and returns `H::Node`. Use one generic handler when the hosts expose the same capabilities. For a sequence of siblings, use `register_many` with the corresponding many-node payload.
3. Install through the app's `register_scene_extensions` hook or the backend's boot callback. For example, on web use `backend_web::newcore::start_in("#app", my_sdk::register, app)`. See [WebView](../crates/sdk/client/webview/src/lib.rs).

An unknown payload panics at realization. Check the concrete type, the host registry and the selected builtin set. There is no `Element::External` variant or separate External dispatch table. The [ExternalOps capability](../crates/runtime/vocabulary/src/caps/external.rs) remains available to mount handlers for backend node creation.

## Keep a handler in a lazy Wasm chunk

For a single node, declare `registry.defer::<MyPrim>()` at boot and keep the mount function out of the boot call graph. A deferred node can wait for its handler. Inside the chunk, install it on the live registry, for example via the host-specific queue.

```rust
runtime_scene::defer_registration::<backend_web::WebBackend, _>(|registry| {
    registry.register_deferred::<MyPrim, _>(mount);
});
```

Choose eager registration or deferral at boot. Late registration without a declaration panics for an unknown type. A many-node payload cannot reserve a fixed slot while waiting. See the [registry contract](../crates/runtime/scene/src/registry.rs) and [lazy split fixture](../tests/lazy-payload-split/heavy/src/lib.rs). Compare the eager and lazy `main.wasm` sizes to check that the heavy handler and its data stayed out of the initial bundle.

## Render on the server and hydrate

A server render (`H::OUTPUT == HostOutput::Document`) has no live widget, so the handler writes the static node the browser should show. Hydration then walks the server's DOM with a cursor and adopts each element by tag. A web handler that builds its top node straight from `document` skips the cursor: the server's node stays unclaimed, the cursor stalls on it, and every later sibling fails to match and is rebuilt.

- On the server, create the same top element the web leg builds, through `DocumentOps::create_element`, and write the attributes the first frame needs (for example `src`, `autoplay`, `muted`).
- On the web, create that node with `backend.borrow_mut().create_element(tag)` (the cursor-aware `DocumentOps` path), then configure it. While hydrating this returns the server's node; otherwise it makes a fresh one. Configure it idempotently: an adopted node already carries the server's attributes, so don't reset a `src` that already matches.

The [video SDK](../crates/sdk/client/video/src/lib.rs) is the reference: `mount_video_document` for the server, the web leg for the browser, and `tests/hydration_web.rs` for the check. Canvas, form, svg, webview and maps follow the same shape (their `tests/hydration*.rs`). Run the browser half with `cargo test -p <crate> --target wasm32-unknown-unknown`, or with `scripts/wasm-test-headless.sh -p <crate>` when no chromedriver matches the installed Chrome (`--filter <test name>` before `-p` runs only matching tests, `--skip <name>` leaves some out).

A node whose contents the web leg writes outside the backend (svg's `innerHTML`) must reach the browser childless: the cursor walks into an adopted node's children, so server-rendered children it never builds through the backend would put it out of step with every later sibling. A node that loads something with author callbacks (webview's `<iframe>`) is served without its `src`, so the client sets it after wiring `on_load` and the first load is not missed.
