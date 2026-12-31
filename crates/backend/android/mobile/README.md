# backend-android

Android backend for the framework. Drives the Android `View` hierarchy
via JNI from Rust.

## Keyed moves

`Host::insert_at` resolves the sibling before unlinking a row. A child
already in the target ViewGroup keeps its layout parameters and focus
through a temporary detach and attach. The layout tree receives the
original reference index and accounts for the old slot independently.

Run `cargo test -p backend-android-mobile` for the placement policy. With
the debug CLI built, run `bash tests/keyed-move/build.sh` from this crate,
then `ANDROID_SERIAL=emulator-… python3 tests/keyed-move/check.py` on
a dedicated emulator to check native order and EditText focus.

## Layout passes

A layout pass computes the layout tree and hands every view's frame to
`RustLayoutApply.applyFrames` in one call. That writes the frame onto the
view's `MarginLayoutParams` only when it differs from what they hold, so
only views whose frame moved ask Android to lay out again. A restyle runs
a pass only when it changed layout: the node's geometry, a text's font
metrics, or the width and height hint its style writes on the view's
`LayoutParams`. A paint-only restyle, such as a press tint or a theme
colour, runs none.

Run `cargo test -p backend-android-mobile --test layout_apply_host` for
the Kotlin side under Android's own views, from the layoutlib Android
Studio ships. `layout_policy::restyle_tests` covers when a restyle runs a
pass.

## Architecture

Two pieces ship together, both inside this crate's directory:

- **`src/`** — the Rust crate. Implements `runtime_scene::Host` plus the
  `runtime_vocabulary::caps` traits (in `src/newcore.rs`) by calling into
  the Android Java view system through JNI.
- **`runtime/kotlin/`** — JVM-side glue the Rust crate calls into.
  Two small classes:
  - `io.idealyst.runtime.RustClickListener` — `View.OnClickListener`
    that trampolines `onClick` to a Rust closure via a cached native
    pointer.
  - `io.idealyst.runtime.Animators` — companion-object helpers for
    `ValueAnimator`-based transitions on properties without an
    `ObjectAnimator`-friendly setter (per-side padding, stroke,
    corner radii).

Both pieces are required at runtime — the Rust crate `find_class`es
the Kotlin classes by name and crashes if they aren't on the
classpath.

## Why the Kotlin runtime exists

Some operations have to live JVM-side:

- `View.OnClickListener` is a Java interface. The Android framework
  invokes `onClick(View?)` by class — Rust can't implement a Java
  interface at compile time without dynamic class generation.
- `ValueAnimator.addUpdateListener { ... }` takes a Kotlin lambda
  invoked from the UI thread on each frame. Rust can't be that lambda
  directly; a JVM-side trampoline class is the conventional approach.

The Rust crate calls into these classes via `find_class` and
`call_static_method` (or constructs `RustClickListener` instances via
`new_object`), and the Kotlin glue calls back into Rust where needed
(`RustClickListener.onClick` → `nativeInvoke` → Rust closure).

## User activity

`runtime_shared::user_activity` (author API `user_activity()`) is fed by
`RustUserActivity` (Kotlin) + `src/imp/user_activity.rs`, installed at boot
unconditionally. A pass-through `Window.Callback` wrapper on the Activity
window reports on touch down / pointer down, key down and generic
`ACTION_SCROLL` / `ACTION_BUTTON_PRESS`, then calls the original callback and
returns its result unchanged. Portals and overlays are views in that window,
so they are covered; the screen-recorder private-layer window (no
`Window.Callback`) reports from `RustOverlayPassthrough`. Soft-keyboard
typing never reaches `dispatchKeyEvent`, so `RustTextWatcher` reports user
edits (not `update_value` / `insert_text`). A mouse event the app-level
pointer sink consumes is reported by `RustPointerWindowCallback`. The flush
is scheduled only when a report ticks (throttled to one tick per frame);
`newcore::tests::{report_user_activity_commits_through_flush,
throttled_user_activity_report_queues_no_flush}` cover that half on the host.

## Using `backend-android` in an Android app

`idealyst-pack gradle` (crate `pack`) does this from the app's manifest
and dependency graph: it builds the app per ABI with the NDK and writes a
Gradle library module holding the Kotlin runtime, every SDK's Kotlin and
Java sources, manifest fragments and resources, the AndroidX dependencies
the runtime is tested against, and the native library. The app's Activity
is `io.idealyst.runtime.IdealystActivity` (in this runtime), which calls
the fixed-package `io.idealyst.runtime.NativeBridge` natives that
`idealyst::android_entry!` emits. `idealyst run android` launches the same
Activity: its generated `MainActivity` subclasses it to add the launch-screen
theme, the keep-alive service and the status-bar color, and its wrapper
exports the same natives. `docs/android-without-cli.md` is the walkthrough.

A source include of `runtime/kotlin` alone is not enough: the runtime
imports AndroidX (fragment, drawerlayout, recyclerview and their
closure), and SDKs add sources, manifest entries and resources of their
own. The tree at `runtime/kotlin` is laid out by package
(`io/idealyst/runtime/...`), so it drops into a Gradle source root as is.

## Versioning

The Kotlin runtime is co-versioned with the Rust crate. The JNI
surface between them is the contract — class names, method
signatures — and changes to it require updates on both sides.
