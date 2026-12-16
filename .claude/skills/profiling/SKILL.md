---
name: profiling
description: Attribute Idealyst web or GPU hot-path costs with PhaseTimer and debug-stats. Use for performance regressions, benchmark instrumentation and comparing implementations.
---

# §6 Profiling the framework

Choose a repeatable workload. Compare the same window before and after the change. Separate formatting, encoding, FFI and application work when an end-to-end duration hides the cause. Check call counts as well as time to see whether work became cheaper or ran less often.

## Instrument one phase

In [backend-web](../../../crates/backend/web/src/phase_timer.rs) or [render-wgpu](../../../crates/gpu-backend/engine/src/phase_timer.rs), bind the guard for the intended scope.

```rust
let _timer = crate::phase_timer::PhaseTimer::start("text_flush_join");
// work under measurement
```

Drop records elapsed microseconds even on early return. Use stable, specific static names such as `apply_styled_states`, `virt_mount_row` and `text_shape_pending`. Each name aggregates on the current thread. Nested timers overlap.

Call the timer directly. Both implementations gate the guard internally and provide an inline no-op when disabled. Gate code that **reads the phase map** with the consuming crate's `#[cfg(feature = "debug-stats")]`. The disabled shim omits those APIs.

[Runtime shared](../../../crates/runtime/shared/src/debug.rs) owns the counters. Vocabulary glue re-exports them through `runtime_core::debug`. Call `clear_phase_counters()` before measuring and `take_phase_counters()` afterwards on the same thread. Taking drains the map of phase name to `call_count`, `total_us` and `max_us`.

## Web

The [benchmark variant](../../../benchmark/idealyst-native/wasm/Cargo.toml) defaults to no features. Declare the variant's own feature so local cfg blocks see it. Enabling a dependency alone only activates that dependency's code.

```toml
[features]
debug-stats = ["runtime-vocabulary/debug-stats", "backend-web/debug-stats"]
```

Both forward to `runtime-shared/debug-stats`. There is no `runtime-core/debug-stats`. The [benchmark entry](../../../benchmark/idealyst-native/wasm/src/lib.rs) calls `backend_web::newcore::start`, which installs the scheduler and time source. A custom boot path bypassing that setup needs `backend_web::install_scheduler()` and `backend_web::install_time_source()`. Without a time source, the clock returns zero and counts can accrue with no elapsed time.

Build from the repo root. For the standard [index page](../../../benchmark/idealyst-native/index.html), build its `wasm/pkg` with instrumentation.

```sh
cargo run -q --release -p bench-pack-web -- benchmark/idealyst-native/wasm -- --features debug-stats
```

In that page's console, `window.benchStats()` parses the Wasm export `bench_stats_json()`. Read its `phases` once per window. The iframe suite wrapper also drains the counters, logs results and posts them to the parent. For separate builds use the [benchmark README](../../../benchmark/idealyst-native/README.md) and `measure.html?pkg=pkg-prof`.

## GPU

```sh
cargo run --release -p render-wgpu --features headless,debug-stats --example scroll_profile
```

The [example](../../../crates/gpu-backend/engine/examples/scroll_profile.rs) scrolls markdown rows headlessly. Compare layout, row mounts, text shaping and frame submission. Verify the targeted phase improved, then rebuild without `debug-stats` for reported numbers. Clock reads and counter updates skew high-frequency operations.
