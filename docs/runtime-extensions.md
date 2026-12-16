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
