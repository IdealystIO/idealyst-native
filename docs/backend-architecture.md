# Backend architecture

## Where a change belongs

Under `crates/runtime/`, `world` owns reactive state and scopes, `scene` owns elements, realization, Host and Registry, and `vocabulary` supplies capabilities, builtin handlers and author glue. Shared style, animation and input types live in `shared`. Layout lives in `layout`. The author-facing `core` re-exports vocabulary glue and macros. Include [wire](../crates/dev/wire/) when a change crosses the protocol. See [core's manifest](../crates/runtime/core/Cargo.toml) and the [core test matrix](../scripts/test-framework-core.sh).

## §7 Rendering and input

One author tree should produce the same observable behavior on every supported host. [Host](../crates/runtime/scene/src/host.rs) and [capability traits](../crates/runtime/vocabulary/src/caps/) isolate differences. A scale animation can use a UIView transform on iOS, a layer transform on macOS and CSS on web. Keep its authored scale and timing identical.

For a discrepancy, compare trait defaults, style translation, intrinsic measurement and the backend operation. Fix the first incorrect value. If the primitive itself cannot work consistently, redesign it or use a [Registry extension](runtime-extensions.md). Test the observable contract across affected hosts.

Use `runtime_shared::host::Platform` and `runtime_vocabulary::caps::AppEnvOps::platform` for meaningful differences such as Mac keyboard shortcuts or web-specific instructions. Keep simulator detection out of the public API. Gate development markers with `#[cfg(debug_assertions)]`.

## §7a OS services

Native and GPU hosts on one OS should share clipboard, recording, notifications, file picking, permissions, keep-awake and location implementations. Add missing operations to the SDK and select implementations by target, for example `#[cfg(target_os = "macos")]`. See [clipboard](../crates/sdk/client/clipboard/src/lib.rs).

The host owns windows, the event loop, input, layout, drawing and native view hooks. A text field's paste hook belongs to the backend and reads data through the SDK. Reserve SDK `gpu` features for drawing, as in [svg](../crates/sdk/client/svg/Cargo.toml) and [codeblock](../crates/sdk/client/codeblock/Cargo.toml).
