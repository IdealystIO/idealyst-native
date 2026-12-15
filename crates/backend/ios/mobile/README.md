# backend-ios-mobile

iOS backend (phone form factor). Builds UIKit views via
[`objc2`](https://crates.io/crates/objc2). The `tv` sibling crate is a stub
for tvOS; the shared core (registry, scheduler) lives in
[`../core`](../core) and is reused across mobile/tv variants.

## Keyed editor focus

A same-parent keyed reorder uses UIKit's `insertSubview:atIndex:`. The
`newcore-ios-smoke` keyed-focus test moves row two to the front and checks
the original UITextField objects in native order, first responder identity,
and keyboard visibility. It also observes end-editing and keyboard-hide
notifications so a blur followed by a refocus fails.

From the workspace root, with a dedicated booted simulator's UDID in
`SIM_UDID`, run the following commands and check both lines for
`responder=true keyboard=true interrupted=false` and reversed order.

```sh
BUILD_ONLY=1 bash crates/dev/newcore-ios-smoke/host/run-sim.sh
xcrun simctl install "$SIM_UDID" target/idealyst/newcore-ios-smoke/NewcoreIosSmoke.app
SIMCTL_CHILD_NEWCORE_SMOKE_SELFTEST=keyed-focus xcrun simctl launch --console-pty "$SIM_UDID" com.idealyst.newcore-ios-smoke
```

## Bootstrap: every iOS host must do this

```rust
backend_ios_mobile::install_scheduler();
let backend = IosBackend::new(...);
backend_ios_mobile::install_global_self(&backend); // for AnimatedValue::bind
```

- **`install_scheduler`** wires `runtime_core::scheduling::after_ms` /
  `schedule_microtask` / `raf` to `dispatch_after` / `dispatch_async(main)` /
  `CADisplayLink`.
- **`install_global_self`** stores a `Weak<RefCell<IosBackend>>` so animated
  property writes can find the backend without threading it through
  closures. Without it, `AnimatedValue::bind` silently no-ops.

### Boot

`src/newcore.rs` implements `runtime_scene::Host` + all 31
`runtime_vocabulary::caps` traits directly on `IosBackend` (each method
delegates to the inherent `*_impl` body that owns the UIKit mechanism
code in `src/imp/`) and provides the boot entry,
`backend_ios::newcore::run_in_view(root_view, register, build)` — the
body of the CLI wrapper's `ios_main`. Its flush driver is
dispatch-site glue (author callbacks wrapped at the caps impls) plus
the `backend_apple_core::dispatch_hook` fired after scheduler
timers/frames and async-executor polls — no event monitor, no frame
poll (UIKit has no NSEvent-monitor equivalent and needs none; see the
module docs). `crates/dev/newcore-ios-smoke` is the live smoke app
(`host/run-sim.sh` builds + launches it on the simulator).

## Layout

Layout is driven through [`runtime-layout`](../../../runtime/layout)
(Taffy). Each `IosNode` carries its UIKit view *and* its Taffy `LayoutNode`;
the `finish` hook runs `LayoutTree::compute` against the root and walks the
tree applying frames.

## UIKit quirks the backend works around

These are sharp edges of UIKit that *will* bite you if you copy this
backend's structure but skip the workarounds:

- **`bounds.origin` vs `frame.origin`.** UIKit's `UIScrollView.contentOffset`
  is just `bounds.origin`. A naive `apply_frames` that writes to `frame`
  resets scroll position to 0 on every layout pass. `apply_frames` preserves
  `bounds.origin` for scroll views. See `project_ios_scrollview_bounds_origin`.
- **Intrinsic content size for native controls.** `UISwitch`, `UISlider`,
  `UITextField`, etc. have an intrinsic content size UIKit reports through
  `intrinsicContentSize`. Taffy doesn't know about it. Each control's
  `create_*` registers a Taffy `measure_fn` that returns the platform's
  intrinsic size. Without it, the control gets laid out as `0×0` and fails
  hit-testing. See `project_ios_intrinsic_size_measurer`.
- **`clear_children` + Taffy sync.** `clear_children` must call `remove_child`
  on Taffy and `mark_dirty(parent)` before/after `removeFromSuperview`, or
  stale Taffy child-set + cached parent size produces ghost layout. See
  `project_ios_clear_children_taffy_sync`.
- **`insert` sync-vs-deferred discriminator.** `insert()` decides whether to
  recompute Taffy layout synchronously based on `parent.window != nil`, not
  a `mounted` flag. Inserting into a floating parent and computing layout
  early would corrupt cached sizes. See `project_ios_insert_layout_discriminator`.
- **`UIImageView` tinting under `UINavigationController`.** Colored PNGs
  render as black silhouettes unless `imageWithRenderingMode:Always­Original`
  AND `setTintAdjustmentMode:Normal` are both pinned. See
  `project_ios_uiimageview_tinting`.
- **`cornerRadius` clamping.** UIKit's `CALayer.cornerRadius` renders nothing
  when `cornerRadius > min(width, height) / 2`. The backend clamps using
  `style.width` / `style.height` before writing the layer. See
  `project_ios_cornerradius_unclamped`.
- **Gradient frame sync.** `CAGradientLayer` is added as a sublayer; its
  frame doesn't follow the host view automatically. The layout pass
  synchronizes gradient frames after Taffy computes the host's frame. See
  `project_gradient_native`.
- **Gradient stops mix straight alpha.** `CAGradientLayer` mixes stop
  colours un-premultiplied, so a fade from `transparent` would grey toward
  black. The layer is handed `runtime_shared::gradient::css_stops` of the
  authored stops, which paints CSS's premultiplied mix; `GradientStopColor`
  writes rebuild that list from the authored stops.

If you're patching a primitive on this backend and you find yourself
adding a per-platform hack to the *call site* (in the vocabulary's
handlers or in author code), stop. The fix belongs in this backend. See
`feedback_backend_owns_rendering` in memory and the project CLAUDE.md §7.

## Primitive coverage status

All 31 capability traits are implemented (see `src/newcore.rs`), including
`create_virtualizer` — a `UICollectionView` + flow layout with real cell
recycling (`src/imp/virtualizer.rs`).

The root README's per-backend matrix is the source of truth for parity.

## File layout

- **`src/imp/`**: the real backend. Compiled under `target_os = "ios"`.
- **`src/stub.rs`**: type-checking stub for cross-compile from non-iOS
  hosts. Lets `cargo check` work workspace-wide from a Linux laptop.
- **`runtime_kotlin` is not relevant here**: iOS doesn't need a JVM-side
  runtime the way Android does (Android needs Kotlin trampolines for
  `View.OnClickListener` and `ValueAnimator`; UIKit's blocks + `@selector`
  bridge through objc2 directly).

## Building from Xcode

This repo's iOS examples are built via Xcode, not `cargo build` directly.
See `feedback_build_from_xcode` in memory.

The `runtime_ios_files` metadata in `Cargo.toml` declares the Swift/ObjC
files that need to be copied into the Xcode project; the `idealyst` CLI
reads it via `cargo metadata` when scaffolding / building.

## App situation + app-wide pointer (iPadOS mouse / trackpad)

Mechanism in `src/imp/pointer.rs` and `src/imp/app_state.rs`; pure halves
(host-tested) in `src/pointer_input_policy.rs`. Links GameController
(declared in `[package.metadata.idealyst.ios] frameworks`).

- **Pointer source**: `GCMouse` handlers for buttons (left / right /
  middle / two side buttons) and movement deltas (GameController is y-up;
  negated). Position from a `UIHoverGestureRecognizer` on the host root
  (last known while pressed or locked). Wheel from a scroll-only
  `UIPanGestureRecognizer` (points, web `deltaY` sign) while unlocked, from
  `GCMouseInput.scroll` (treated as lines × 40 px) while locked. Finger
  touches never reach it. An iPhone without a mouse simply never delivers.
- **`PreventDefault` is not honored on iOS**: GameController input and
  simultaneous recognizers are observation-only.
- **Lock**: needs the host root view controller to implement
  `applyPointerLock:` (flip `prefersPointerLocked`, call
  `setNeedsUpdateOfPrefersPointerLocked()`), the same soft-fail protocol as
  `applyFullscreen:`. Without it, or on a scene without `pointerLockState`
  (iPhone), a lock request reports `false`. Grants and platform drops
  arrive through `UIPointerLockStateDidChangeNotification`; a drop clears
  the preference so UIKit does not re-lock on its own. iPadOS only grants
  it to a full-screen, foreground scene with a pointer connected.
- **Cursor hiding**: a `UIPointerInteraction` on the host root returning
  `hiddenPointerStyle` (controls with their own pointer effect still style
  the pointer over themselves).
- **App state**: `applicationState` at boot, then the four
  active/background notifications; `UIAccessibilityIsReduceMotionEnabled`
  + its change notification; primary pointer `Coarse`, `Fine` while a
  `GCMouse` is connected.
- **User activity** (`user_activity()`, `src/imp/activity.rs`): an
  `IdealystActivityRecognizer` on every app window (existing ones at boot,
  later ones via `UIWindowDidBecomeVisibleNotification`; UIKit's private
  keyboard windows skipped by `user_activity_policy`). It reports in
  `touchesBegan:` and sets itself `Failed` at once, so it never delays,
  cancels or competes for a touch. Typing is observed through the
  text-field / text-view change notifications. Installed by both the local
  boot and the runtime-server boot. Checked on the iOS 26.5 simulator with
  `examples/user-activity` driven by `idb` touches: button, scroll, text
  field, typing, overlay content and empty space each tick it, and the
  button still receives its tap. See `docs/user-activity.md`.

There is no simulator/device test harness in this crate; only the pure
policy is tested (`cargo test -p backend-ios-mobile --lib`). The GCMouse
scroll units and the mouse-moved sign are taken from GameController's
documented y-up axis convention and have not been checked on hardware.
